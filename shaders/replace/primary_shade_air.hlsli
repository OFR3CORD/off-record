#ifndef PRIMARY_SHADE_AIR_INCLUDED
#define PRIMARY_SHADE_AIR_INCLUDED

// The air between a probe and what its ray meets: a march of one or two steps through the haze below the clouds.

// What a unit of length of the air does to light, at one point.
struct Air
{
    float3 extinction;
    float3 molecules;           // the part that scatters evenly
    float3 haze;                // the part that scatters forward
    float forward;              // the haze's share of the total, weighted: its asymmetry times `total`
    float total;
    float total_plain;          // the same before the volumes; only their ratio is used
    float darkness;             // 1 less what the volumes leave of the light
    float lit;                  // 0 under the ground's height map
    float3 glow;                // the table's light of its own
};

// The curve that spreads or gathers the haze over the distance: two hyperbolas that meet at k.
float haze_curve(float x, float k, float slope)
{
    const float bend = lmul(slope, fsub(k, x));
    const float below = lmul(lmul(k, x), rcp_(fadd(bend, x)));
    const float above = fmad(lmul(fadd(-1.0f, x), fsub(1.0f, k)), rcp_(fsub(fsub(1.000001f, x), bend)), 1.0f);
    return select(k > x, below, above);
}

float cubed(float x) { return fmul(fmul(x, x), x); }
float largest(float3 v) { return hmax(hmax(v.x, v.y), v.z); }

// The local fog volumes of the point's cell of the volumes' grid: 64 bits a cell, a bit a volume. A volume is an ellipsoid or a
// box in a tapered space. One that does not hold the point has the weight 0 and changes nothing: its colour is not read.
// As on the console (and in gather_classified.hlsli) a wave's threads walk the volumes of all their cells, and each adds every
// one that holds its point, its own cell's or not: that is seen where a cell leaves out a volume that reaches into it. The
// threads are those of one kind of hit: the console has the march three times, once behind each (`kind`), and here they march
// together.
uint cells_together(uint own, uint kind)
{
    const uint surfaces = WaveActiveBitOr(kind == 0u ? own : 0u);
    const uint by_probes = WaveActiveBitOr(kind == 1u ? own : 0u);
    const uint misses = WaveActiveBitOr(kind == 2u ? own : 0u);
    return kind == 0u ? surfaces : kind == 1u ? by_probes : misses;
}
void fog_volumes(float3 world, uint kind, inout Air air)
{
    const float2 grid = c2(volumes, 23072u);            // cells a side, the grid's size
    const float inv_half = rcp_(lmulk(grid.y, 0.5f));
    const float3 at = float3(clamp01(fmad(lmul(world.x, inv_half), 0.5f, 0.5f)), clamp01(fmad(lmul(world.y, inv_half), 0.5f, 0.5f)),
                             clamp01(fmad(lmul(world.z, inv_half), 0.5f, 0.5f)));
    [branch]
    if (!(all(0.0f < at) && all(1.0f > at)))
    {
        return;
    }
    const float last = fadd(grid.x, -1.0f);
    const uint3 cell = uint3(uint(hmin(last, float(uint(lmul(grid.x, at.x))))), uint(hmin(last, float(uint(lmul(grid.x, at.y))))),
                             uint(hmin(last, float(uint(lmul(grid.x, at.z))))));
    [loop]
    for (uint half_of = 0u; half_of < 2u; half_of += 1u)
    {
        uint left = cells_together(volume_cells.Load(int4(cell.xy, cell.z * 2u + half_of, 0)).x, kind);
        [loop]
        while (left != 0u)
        {
            const uint bit = firstbitlow(left);
            left &= left - 1u;
            const uint index = half_of * 32u + bit;
            const uint record = 23088u + index * 144u;
            const float3 centre = c3(volumes, record);
            const uint marks = u1(volumes, record + 28u);
            const uint strength = u1(volumes, record + 76u) & 255u;
            const float4 row_a = c4(volumes, record + 80u);
            const float4 row_b = c4(volumes, record + 96u);
            const float4 row_c = c4(volumes, record + 112u);
            const float4 taper = c4(volumes, record + 128u);
            const float3 from_centre = float3(fsub(world.x, centre.x), fsub(world.y, centre.y), fsub(world.z, centre.z));
            const float a = fmad(row_c.x, from_centre.z, fmad(row_b.x, from_centre.y, lmul(row_a.x, from_centre.x)));
            const float b = fmad(row_c.y, from_centre.z, fmad(row_b.y, from_centre.y, lmul(row_a.y, from_centre.x)));
            const float c = fmad(row_c.z, from_centre.z, fmad(row_b.z, from_centre.y, lmul(row_a.z, from_centre.x)));
            // The taper undone: the place along it from a square equation, then the two across it.
            const float half_b = fmad(fneg(taper.z), b, fmad(taper.y, c, 1.0f));
            const float narrowing = select(or(taper.z < 0.0f, taper.z > 0.0f), taper.z, 0.0001f);
            const float root = fsub(sqrt_(fmad(lmulk(b, 4.0f), narrowing, fmul(half_b, half_b))), half_b);
            const float along = lmul(root, rcp_(fadd(narrowing, narrowing)));
            const float up = lmul(c, rcp_(fmad(along, taper.z, 1.0f)));
            const float side = lmul(a, rcp_(fmad(taper.x, up, fmad(along, taper.w, 1.0f))));
            const bool ball = bits(marks, 2u, 1u) != 1u;
            const bool in_ball = 1.0f > sqrt_(fmad(side, side, fmad(up, up, fmul(along, along))));
            const bool in_box = and(and(abs(up) < 1.0f, abs(along) < 1.0f), abs(side) < 1.0f);
            [branch]
            if (select(ball, in_ball, in_box) && strength != 0u)
            {
                const float weight = lmulk(float(strength), 0.003921569f);
                const float3 colour = volume_colours[index * 2u + 1u].xyz;
                float3 more = float3(lmul(weight, colour.x), lmul(weight, colour.y), lmul(weight, colour.z));
                [branch]
                if ((marks & 3u) != 0u)
                {
                    // It takes the place of the air there.
                    const float rest = fsub(1.0f, weight);
                    more = float3(lmul(fsub(more.x, air.extinction.x), weight), lmul(fsub(more.y, air.extinction.y), weight),
                                  lmul(fsub(more.z, air.extinction.z), weight));
                    air.molecules = float3(lmul(rest, air.molecules.x), lmul(rest, air.molecules.y), lmul(rest, air.molecules.z));
                    air.haze = float3(fmad(fneg(weight), air.haze.x, air.haze.x), fmad(fneg(weight), air.haze.y, air.haze.y),
                                      fmad(fneg(weight), air.haze.z, air.haze.z));
                    air.total_plain = fadd(air.total_plain, lmul(fsub(0.0f, air.total_plain), weight));
                    air.forward = fadd(air.forward, lmul(fsub(0.0f, air.forward), weight));
                    air.total = fadd(lmul(fsub(0.0f, air.total), weight), air.total);
                }
                air.extinction = float3(fadd(air.extinction.x, more.x), fadd(air.extinction.y, more.y), fadd(air.extinction.z, more.z));
                const float shade = fmad(lmulk(fadd(-1.0f, air.darkness), 0.032258064f), float(bits(marks, 8u, 5u)), fsub(1.0f, air.darkness));
                air.darkness = fmad(shade, weight, air.darkness);
            }
        }
    }
}

// The air at a point (`p` from the camera's place). `begin` is where its step begins, on the ray.
Air air_at(float3 p, float begin, float3 camera_place, float2 centre, float shell, float3 layer, uint kind)
{
    Air air;
    const float3 spread = c3(sky, 180u);                // the curve's gain, its middle, its slope
    const float2 amounts = c2(sky, 192u);
    const float3 ramps = c3(sky, 224u);
    const float2 across = float2(fsub(p.x, centre.x), fsub(p.y, centre.y));
    const float down = fadd(shell, p.z);
    const float radius = sqrt_(fmad(down, down, fmad(across.x, across.x, fmul(across.y, across.y))));
    const float height = fsub(radius, shell);

    // The table over the height: what scatters forward, what glows, what scatters evenly.
    const float curve = haze_curve(clamp01(fmul(ramps.x, begin)), spread.y, spread.z);
    const float amount = lmul(fmad(fsub(amounts.y, amounts.x), clamp01(fmad(radius, ramps.y, ramps.z)), amounts.x),
                              fmad(fadd(spread.x, -1.0f), clamp01(curve), 1.0f));
    const float up = exp2_(fmul(log2_(clamp01(fmul(0.00025f, height))), 0.5f));
    const float3 even = air_table.SampleLevel(clamp_sampler, float2(up, 0.375f), 0.0f).xyz;
    const float3 glow = air_table.SampleLevel(clamp_sampler, float2(up, 0.125f), 0.0f).xyz;
    const float3 taken = air_table.SampleLevel(clamp_sampler, float2(up, 0.625f), 0.0f).xyz;
    air.molecules = float3(lmul(even.x, amount), lmul(even.y, amount), lmul(even.z, amount));
    air.glow = float3(lmul(glow.x, amount), lmul(glow.y, amount), lmul(glow.z, amount));
    float3 extinction = float3(lmul(taken.x, amount), lmul(taken.y, amount), lmul(taken.z, amount));
    float3 haze = 0.0f;
    float haze_most = 0.0f;
    air.lit = 1.0f;

    // The fog that lies on the ground, by a map of its top.
    [branch]
    if (c1(planet_view, 1756u) > p.z)
    {
        const float2 map_scale = c2(frame, 528u);
        const float2 map_offset = c2(frame, 544u);
        const float3 map = ground_fog.SampleLevel(map_sampler, float2(fmad(map_scale.x, p.x, map_offset.x),
                                                  fmad(fneg(map_scale.y), p.y, fsub(1.0f, map_offset.y))), 0.0f).xyz;
        const float thick = lmul(clamp01(fmul(fsub(map.x, p.z), rcp_(fadd(1e-07f, c1(frame, 2684u))))), map.z);
        air.lit = select(p.z < fsub(map.y, c1(frame, 2864u)), 0.0f, 1.0f);
        [branch]
        if (0.0f < thick)
        {
            const float3 scatter = c3(frame, 816u);
            const float3 take = c3(frame, 912u);
            haze = float3(lmul(scatter.x, thick), lmul(scatter.y, thick), lmul(scatter.z, thick));
            haze_most = largest(haze);
            extinction = float3(fmad(take.x, thick, extinction.x), fmad(take.y, thick, extinction.y), fmad(take.z, thick, extinction.z));
        }
    }

    // Two layers by height, and patches that the wind moves.
    const float3 layer_a = c3(frame, 1056u);
    const float3 layer_b = c3(frame, 1072u);
    const float fall_a = clamp01(fadd(lmul(fneg(fsub(height, layer_a.x)), layer_a.y), 1.0f));
    const float fall_b = clamp01(fadd(lmul(fneg(fsub(height, layer_b.x)), layer_b.y), 1.0f));
    const float layers = fmad(layer_b.z, cubed(fall_b), lmul(layer_a.z, cubed(fall_a)));
    const float3 layer_scatter = c3(frame, 800u);
    const float3 layer_take = c3(frame, 896u);
    const float layers_most = largest(float3(lmul(layer_scatter.x, layers), lmul(layer_scatter.y, layers), lmul(layer_scatter.z, layers)));

    const float2 wind = c2(frame, 2120u);
    const float patch_scale = c1(frame, 1008u);
    const float drift = clamp01(fadd(lmul(fneg(height), rcp_(layer.x)), 1.0f));
    const float seen = patches.SampleLevel(wrap_sampler, float2(fmad(fmad(wind.x, drift, p.x), patch_scale, 0.5f),
                                                                 fmad(fmad(wind.y, drift, p.y), patch_scale, 0.5f)), 0.0f).x;
    float patch_amount = 0.0f;
    [branch]
    if (or(0.0f < seen, 0.0f > seen))
    {
        const float over = fneg(fsub(clamp01(fmul(fsub(height, layer.x), layer.z)), fadd(-0.05f, c1(frame, 2108u))));
        patch_amount = lmul(c1(frame, 2716u), lmul(clamp01(fadd(fmul(20.0f, over), 1.0f)), seen));
    }
    const float3 patch_scatter = c3(frame, 832u);
    const float3 patch_take = c3(frame, 928u);
    const float patch_most = largest(float3(lmul(patch_scatter.x, patch_amount), lmul(patch_scatter.y, patch_amount), lmul(patch_scatter.z, patch_amount)));

    air.haze = float3(fmad(patch_scatter.x, patch_amount, fmad(layer_scatter.x, layers, haze.x)),
                      fmad(patch_scatter.y, patch_amount, fmad(layer_scatter.y, layers, haze.y)),
                      fmad(patch_scatter.z, patch_amount, fmad(layer_scatter.z, layers, haze.z)));
    air.extinction = float3(fmad(patch_take.x, patch_amount, fmad(layer_take.x, layers, extinction.x)),
                            fmad(patch_take.y, patch_amount, fmad(layer_take.y, layers, extinction.y)),
                            fmad(patch_take.z, patch_amount, fmad(layer_take.z, layers, extinction.z)));
    const float haze_total = fadd(fadd(layers_most, haze_most), patch_most);
    const float even_most = largest(air.molecules);
    const float2 asymmetry = c2(frame, 1152u);          // of what scatters evenly, of the haze
    air.total = fadd(haze_total, even_most);
    air.total_plain = air.total;
    air.forward = fmad(asymmetry.y, haze_total, lmul(asymmetry.x, even_most));
    air.darkness = 0.0f;
    fog_volumes(float3(fadd(camera_place.x, p.x), fadd(camera_place.y, p.y), fadd(camera_place.z, p.z)), kind, air);
    return air;
}

// The light that a unit of length of the air sends down the ray: the sun's and the sky's. None in a volume that darkens.
float3 air_glow(Air air, float3 p, float3 camera_place, float cosine)
{
    const float3 world = float3(fadd(camera_place.x, p.x), fadd(camera_place.y, p.y), fadd(camera_place.z, p.z));
    const float3 sun_rules = c3(frame, 1088u);     // y what is added to the shadow map's light, z the light beyond it
    const float sun = sun_seen(world, sun_rules.y, sun_rules.z);
    const float3 low_sun = height_light.SampleLevel(clamp_sampler, exp2_(fmul(0.25f, log2_(lmulk(p.z, 0.000125f)))), 0.0f).xyz;

    // The sky's light, low and high.
    const float3 place = c3(scene, 1996u);
    const float2 on_map = float2(fmad(place.z, world.x, place.x), fmad(place.z, world.y, place.y));
    const float3 low = ambient_low.SampleLevel(clamp_sampler, float3(on_map, 0.0f), 0.0f).xyz;
    const float3 high = ambient_high.SampleLevel(clamp_sampler, float3(on_map, 0.0f), 0.0f).xyz;
    const float lift = clamp01(fmul(c1(frame, 2156u), p.z));
    const float brightness = c1(exposure, 8u);
    const float ambient_scale = lmul(c1(frame, 2584u), air.lit);
    const float even_scale = c1(frame, 2604u);

    const bool any_left = 0.0f < air.total;
    const float inv_total = rcp_(air.total);
    const float share = select(any_left, lmul(inv_total, air.total_plain), 1.0f);
    float3 ambient = float3(fmad(lmul(brightness, lmulk(fsub(high.x, low.x), 0.88622755f)), lift, lmul(brightness, lmulk(low.x, 0.88622755f))),
                            fmad(lmul(brightness, lmulk(fsub(high.y, low.y), 0.88622755f)), lift, lmul(brightness, lmulk(low.y, 0.88622755f))),
                            fmad(lmul(brightness, lmulk(fsub(high.z, low.z), 0.88622755f)), lift, lmul(brightness, lmulk(low.z, 0.88622755f))));
    ambient = float3(lmul(lmul(ambient.x, share), ambient_scale), lmul(lmul(ambient.y, share), ambient_scale), lmul(lmul(ambient.z, share), ambient_scale));

    // The haze's phase function (Henyey and Greenstein), flatter where the haze is thick.
    const float g = lmul(clamp01(fmul(fmad(c1(frame, 2376u), largest(air.haze), -1.0f), -2.0f)),
                         select(any_left, lmul(inv_total, air.forward), air.forward));
    const float spread = exp2_(fmul(1.5f, log2_(fmad(fneg(fadd(cosine, cosine)), g, fmad(g, g, 1.0f)))));
    const float phase = lmulk(lmul(fmad(fneg(g), g, 1.0f), rcp_(spread)), 0.07957747f);
    const float sun_lit = lmul(sun, air.lit);
    const float3 sun_colour = c3(frame, 1104u);
    const float sun_scale = c1(sun_view, 240u);
    const float3 direct = float3(fmad(lmul(sun_scale, lmul(lmul(sun_colour.x, sun_lit), low_sun.x)), phase, ambient.x),
                                 fmad(lmul(sun_scale, lmul(lmul(sun_colour.y, sun_lit), low_sun.y)), phase, ambient.y),
                                 fmad(lmul(sun_scale, lmul(lmul(sun_colour.z, sun_lit), low_sun.z)), phase, ambient.z));

    // What the table's row of its own light gives, held to a largest value.
    const float day = clamp01(fmul(1.3333334f, fadd(-0.25f, sun)));
    const float most = c1(planet_view, 1224u);
    const float glow_share = select(u1(shadow_view, 60u) == 0u, share, 1.0f);
    return float3(fmad(lmul(med3_flat(lmul(air.glow.x, day), 0.0f, most), air.lit), glow_share,
                       fmad(direct.x, air.haze.x, lmul(lmul(even_scale, air.molecules.x), ambient.x))),
                  fmad(lmul(med3_flat(lmul(air.glow.y, day), 0.0f, most), air.lit), glow_share,
                       fmad(direct.y, air.haze.y, lmul(lmul(even_scale, air.molecules.y), ambient.y))),
                  fmad(lmul(med3_flat(lmul(air.glow.z, day), 0.0f, most), air.lit), glow_share,
                       fmad(direct.z, air.haze.z, lmul(lmul(even_scale, air.molecules.z), ambient.z))));
}

// Where a ray meets a ball: near and far, -1 where it does not.
float2 ball_roots(float a, float b, float c, float inv_two_a)
{
    const float disc = fmad(b, b, fneg(lmul(lmulk(a, 4.0f), c)));
    const float root = sqrt_(disc);
    const bool meets = and(!(0.0f > disc), !(0.0f == a));
    return float2(select(meets, lmul(fsub(fneg(b), root), inv_two_a), -1.0f), select(meets, lmul(fsub(root, b), inv_two_a), -1.0f));
}

// The march. `ray.reach` is the distance to the hit, or twice the far distance for a ray that met nothing.
void air_between(ProbeRay ray, inout float3 light, inout float3 left)
{
    light = 0.0f;
    left = 1.0f;
    [branch]
    if ((ray.flags & 32u) == 0u)
    {
        return;
    }
    const float4 weights = c4(frame, 2928u);
    const float from_origin = sqrt_(fmad(ray.from.z, ray.from.z, fmad(ray.from.x, ray.from.x, fmul(ray.from.y, ray.from.y))));
    const float weight = fmul(clamp01(fmad(from_origin, weights.z, weights.w)), clamp01(fmad(ray.reach, weights.x, weights.y)));
    const float3 dir = ray.dir;
    const float2 centre = c2(scene, 600u);              // of the planet under the camera
    const float2 shell_far = c2(frame, 2328u);          // the planet's radius, the far distance
    const float3 layer = c3(frame, 992u);               // the haze: its floor, its top, 1 / thickness
    const float shell = shell_far.x;
    // The probe's height over the haze's floor.
    const float3 from_camera = float3(fsub(ray.from.x, ray.camera_place.x), fsub(ray.from.y, ray.camera_place.y), fsub(ray.from.z, ray.camera_place.z));
    const float3 to_probe = float3(fsub(from_camera.x, centre.x), fsub(from_camera.y, centre.y), fadd(shell, from_camera.z));
    const float to_probe_sq = select(ray.missed,
        fmad(to_probe.x, to_probe.x, fmad(to_probe.y, to_probe.y, fmul(to_probe.z, to_probe.z))),
        fmad(to_probe.z, to_probe.z, fmad(to_probe.x, to_probe.x, fmul(to_probe.y, to_probe.y))));
    const float probe_over = clamp01(fmul(fsub(fsub(sqrt_(to_probe_sq), shell), layer.x), layer.z));

    [branch]
    if (!(0.0f == weight) && !(ray.crosses && ray.under_water))
    {
        // The stretch: in front of the water, below the haze's floor or behind the point where the ray sinks under it.
        const float a = fmad(dir.z, dir.z, fmad(dir.x, dir.x, fmul(dir.y, dir.y)));
        const float inv_two_a = rcp_(fadd(a, a));
        const float stretch = select(and(!ray.under_water, ray.crosses), ray.to_water, ray.reach);
        const float floor_radius = fadd(layer.x, shell);
        const float2 floor_at = ball_roots(a, fmul(fmad(to_probe.z, dir.z, fmad(to_probe.x, dir.x, lmul(to_probe.y, dir.y))), 2.0f),
                                           fmad(fneg(floor_radius), floor_radius, to_probe_sq), inv_two_a);
        const bool above = 0.0f < probe_over;
        const float first = hmin(floor_at.x, floor_at.y);
        const float begin = select(above, hmin(select(0.0f > first, fadd(shell_far.y, shell_far.y), first), stretch), 0.0f);
        const float finish = select(above, stretch, hmin(hmax(floor_at.x, floor_at.y), stretch));
        [branch]
        if (begin < finish)
        {
            float3 origin = from_camera;
            [branch]
            if (ray.under_water)
            {
                origin = float3(fsub(fmad(ray.to_water, dir.x, ray.from.x), ray.camera_place.x), fsub(fmad(ray.to_water, dir.y, ray.from.y), ray.camera_place.y),
                                fsub(fmad(ray.to_water, dir.z, ray.from.z), ray.camera_place.z));
            }
            // The ground, in thousands: it ends the march where both its places lie ahead.
            const float4 planet = c4(sky, 32u);
            const float3 to_ground = float3(fmad(0.001f, origin.x, fneg(planet.y)), fmad(0.001f, origin.y, fneg(planet.z)),
                                            fadd(planet.x, fmad(0.001f, origin.z, fneg(planet.w))));
            const float2 ground_km = ball_roots(a, fmul(fmad(to_ground.z, dir.z, fmad(to_ground.x, dir.x, lmul(to_ground.y, dir.y))), 2.0f),
                fmad(fneg(planet.x), planet.x, fmad(to_ground.z, to_ground.z, fmad(to_ground.x, to_ground.x, fmul(to_ground.y, to_ground.y)))), inv_two_a);
            const float2 ground_at = float2(lmulk(ground_km.x, 1000.0f), lmulk(ground_km.y, 1000.0f));
            // The haze's top.
            const float top_radius = fadd(layer.y, shell);
            const float3 to_top = float3(fsub(origin.x, centre.x), fsub(origin.y, centre.y), fadd(shell, origin.z));
            const float2 top_at = ball_roots(a, fmul(fmad(to_top.z, dir.z, fmad(to_top.x, dir.x, lmul(to_top.y, dir.y))), 2.0f),
                fmad(fneg(top_radius), top_radius, fmad(to_top.z, to_top.z, fmad(to_top.x, to_top.x, fmul(to_top.y, to_top.y)))), inv_two_a);
            const bool to_the_ground = 0.0f < ground_at.x && 0.0f < ground_at.y && c1(ray_bounds, 56u) < finish;
            const float at_ground = hmin(hmin(finish, ground_at.x), ground_at.y);
            const float at_top = select(or(0.0f < top_at.x, 0.0f < top_at.y), hmin(finish, hmax(top_at.x, top_at.y)), 0.0f);
            const float end = hmin(c1(frame, 2056u), select(to_the_ground, at_ground, at_top));

            const float3 sun_dir = c3(frame, 1168u);
            const float inv_length = rsq_(a);
            const float cosine = hmin(hmax(fmad(sun_dir.z, lmul(inv_length, dir.z), fmad(sun_dir.x, lmul(inv_length, dir.x),
                                      lmul(sun_dir.y, lmul(inv_length, dir.y)))), -1.0f), 1.0f);

            // One step of about 200 units, and one for all the rest.
            const float span = fsub(end, begin);
            float step_begin = begin;
            float step_length = hmin(hmax(1e-06f, fmul(span, rcp_(hmax(1.0f, rndne_(lmulk(span, 0.005f)))))), hmax(0.01f, span));
            const float behind = fadd(-200.0f, fsub(finish, begin));
            float3 through = 1.0f;
            float3 gathered = 0.0f;
            [loop]
            for (uint i = 0u; i < 2u; i += 1u)
            {
                const float along = hmin(fmad(0.5f, step_length, step_begin), end);
                const float3 p = float3(fmad(along, dir.x, origin.x), fmad(along, dir.y, origin.y), fmad(along, dir.z, origin.z));
                const Air air = air_at(p, step_begin, ray.camera_place, centre, shell, layer, ray.kind);
                float3 glow = 0.0f;
                [branch]
                if (0.0f == air.darkness)
                {
                    glow = air_glow(air, p, ray.camera_place, cosine);
                }
                const float thickness = fmul(-1.442695f, step_length);
                const float3 kept = float3(exp2_(lmul(thickness, air.extinction.x)), exp2_(lmul(thickness, air.extinction.y)), exp2_(lmul(thickness, air.extinction.z)));
                gathered = float3(fmad(lmul(lmul(fsub(1.0f, kept.x), glow.x), rcp_(hmax(1e-06f, air.extinction.x))), through.x, gathered.x),
                                  fmad(lmul(lmul(fsub(1.0f, kept.y), glow.y), rcp_(hmax(1e-06f, air.extinction.y))), through.y, gathered.y),
                                  fmad(lmul(lmul(fsub(1.0f, kept.z), glow.z), rcp_(hmax(1e-06f, air.extinction.z))), through.z, gathered.z));
                through = float3(lmul(kept.x, through.x), lmul(kept.y, through.y), lmul(kept.z, through.z));
                [branch]
                if (!(0.0f < behind))
                {
                    break;
                }
                step_begin = fadd(200.0f, begin);
                step_length = hmin(behind, hmax(0.01f, fsub(end, step_begin)));
            }
            light = float3(lmul(gathered.x, weight), lmul(gathered.y, weight), lmul(gathered.z, weight));
            left = float3(fmad(fadd(-1.0f, through.x), weight, 1.0f), fmad(fadd(-1.0f, through.y), weight, 1.0f), fmad(fadd(-1.0f, through.z), weight, 1.0f));
        }
    }

    [branch]
    if (!(10000.0f <= ray.reach))                       // (a reach that is no number fades as well)
    {
        const float2 fade = c2(frame, 2576u);
        const float near_by = hmax(0.05f, clamp01(fmad(ray.reach, fade.x, fade.y)));
        left = float3(lmulk(left.x, near_by), lmulk(left.y, near_by), lmulk(left.z, near_by));
    }
    [branch]
    if (ray.missed)
    {
        return;                                         // the sky's own light has the clouds already
    }
    // The clouds between a probe on the one side of the haze's floor and a hit on the other.
    [branch]
    if (!(from_origin >= abs(c1(frame, 2160u))))
    {
        const float3 to_place = float3(fsub(fsub(ray.place.x, ray.camera_place.x), centre.x), fsub(fsub(ray.place.y, ray.camera_place.y), centre.y),
                                       fadd(shell, fsub(ray.place.z, ray.camera_place.z)));
        const float place_over = clamp01(fmul(fsub(fsub(sqrt_(fmad(to_place.z, to_place.z, fmad(to_place.x, to_place.x, fmul(to_place.y, to_place.y)))), shell), layer.x), layer.z));
        const bool probe_above = 0.0f < probe_over;
        [branch]
        if ((0.0f < place_over) != probe_above)
        {
            const float3 face_dir = cube_direction(dir);
            const float3 cloud_light = clouds_light.SampleLevel(clamp_sampler, face_dir, 0.0f).xyz;
            const float3 cloud_left = clouds_left.SampleLevel(clamp_sampler, face_dir, 0.0f).xyz;
            const float brightness = c1(exposure, 8u);
            const float3 bright = float3(lmul(brightness, cloud_light.x), lmul(brightness, cloud_light.y), lmul(brightness, cloud_light.z));
            const float3 before = float3(fmad(cloud_left.x, light.x, bright.x), fmad(cloud_left.y, light.y, bright.y), fmad(cloud_left.z, light.z, bright.z));
            const float3 after = float3(fmad(bright.x, left.x, light.x), fmad(bright.y, left.y, light.y), fmad(bright.z, left.z, light.z));
            light = probe_above ? before : after;
            left = float3(lmul(cloud_left.x, left.x), lmul(cloud_left.y, left.y), lmul(cloud_left.z, left.z));
        }
    }
    light = float3(lmul(light.x, ray.ceiling), lmul(light.y, ray.ceiling), lmul(light.z, ray.ceiling));
    left = float3(fmad(fadd(-1.0f, left.x), ray.ceiling, 1.0f), fmad(fadd(-1.0f, left.y), ray.ceiling, 1.0f), fmad(fadd(-1.0f, left.z), ray.ceiling, 1.0f));
}

#endif
