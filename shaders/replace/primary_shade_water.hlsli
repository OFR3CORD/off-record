#ifndef PRIMARY_SHADE_WATER_INCLUDED
#define PRIMARY_SHADE_WATER_INCLUDED

// The water's part of a ray: what the piece of the ray under the water's plane adds and takes, and the light its surface
// mirrors. The probe is under the plane, or its ray goes down through it.

struct WaterColour
{
    float3 scatter;
    float3 extinction;
};
// Its colour: one for the whole sea, or by two windows of maps around the camera, the near one fading into the wide one.
WaterColour water_colour(float2 p)
{
    const uint4 tint = u4(frame, 1840u);                // the scatter's colour, the switches
    const float3 murk = c3(frame, 1856u);
    const uint switches = tint.w;
    WaterColour water;
    water.scatter = asfloat(tint.xyz);
    water.extinction = murk;
    [branch]
    if ((switches & 8u) != 0u)
    {
        const float4 near_window = c4(water_maps, 0u);  // a corner and the size
        const float4 wide_window = c4(water_maps, 16u);
        const float2 wide_uv = float2(lmul(fsub(p.x, wide_window.x), rcp_(wide_window.z)), fmad(fneg(fsub(p.y, wide_window.y)), rcp_(wide_window.w), 1.0f));
        const float2 near_uv = float2(lmul(fsub(p.x, near_window.x), rcp_(near_window.z)), fmad(fneg(fsub(p.y, near_window.y)), rcp_(near_window.w), 1.0f));
        const float4 tint_wide = water_tint_wide.SampleLevel(clamp_sampler, wide_uv, 0.0f);
        const float4 tint_near = water_tint_near.SampleLevel(clamp_sampler, near_uv, 0.0f);
        const float4 murk_wide = water_murk_wide.SampleLevel(clamp_sampler, wide_uv, 0.0f);
        const float4 murk_near = water_murk_near.SampleLevel(clamp_sampler, near_uv, 0.0f);
        const float out_x = fmul(abs(fsub(fmad(-0.5f, wide_window.z, p.x), wide_window.x)), rcp_(lmulk(wide_window.z, 0.5f)));
        const float out_y = fmul(abs(fsub(fmad(-0.5f, wide_window.w, p.y), wide_window.y)), rcp_(lmulk(wide_window.w, 0.5f)));
        const float ramp = clamp01(fmul(5.0000005f, fadd(-0.8f, hmax(clamp01(out_x), clamp01(out_y)))));
        const float mix = fmul(fmul(ramp, ramp), fadd(fmul(-2.0f, ramp), 3.0f));
        const float tint_share = fmad(mix, fsub(tint_near.w, tint_wide.w), tint_wide.w);
        const float murk_share = fmad(mix, fsub(murk_near.w, murk_wide.w), murk_wide.w);
        water.scatter = float3(lmul(fmad(mix, fsub(tint_near.x, tint_wide.x), tint_wide.x), tint_share), lmul(fmad(mix, fsub(tint_near.y, tint_wide.y), tint_wide.y), tint_share),
                               lmul(fmad(mix, fsub(tint_near.z, tint_wide.z), tint_wide.z), tint_share));
        water.extinction = float3(lmul(fmad(mix, fsub(murk_near.x, murk_wide.x), murk_wide.x), murk_share), lmul(fmad(mix, fsub(murk_near.y, murk_wide.y), murk_wide.y), murk_share),
                                  lmul(fmad(mix, fsub(murk_near.z, murk_wide.z), murk_wide.z), murk_share));
    }
    [branch]
    if ((switches & 40u) == 40u)
    {
        water.scatter = float3(lmul(asfloat(tint.x), water.scatter.x), lmul(asfloat(tint.y), water.scatter.y), lmul(asfloat(tint.z), water.scatter.z));
        water.extinction = float3(lmul(murk.x, water.extinction.x), lmul(murk.y, water.extinction.y), lmul(murk.z, water.extinction.z));
    }
    [branch]
    if ((switches & 16u) != 0u)
    {
        const float4 to_tint = c4(frame, 1792u);        // another colour and how much of it
        const float3 to_murk = c3(frame, 1808u);
        water.scatter = float3(fmad(to_tint.w, fsub(to_tint.x, water.scatter.x), water.scatter.x), fmad(to_tint.w, fsub(to_tint.y, water.scatter.y), water.scatter.y),
                               fmad(to_tint.w, fsub(to_tint.z, water.scatter.z), water.scatter.z));
        water.extinction = float3(fmad(to_tint.w, fsub(to_murk.x, water.extinction.x), water.extinction.x), fmad(to_tint.w, fsub(to_murk.y, water.extinction.y), water.extinction.y),
                                  fmad(to_tint.w, fsub(to_murk.z, water.extinction.z), water.extinction.z));
    }
    return water;
}

// A probe near the place, picked at random among the eight around it, or the first of the others that is alive.
struct WaterProbe
{
    float3 sum;                 // its light from all sides
    float3 tile;                // its light from the mirrored direction
    uint probe;
    float sun;                  // how much of the sun its place sees
};
WaterProbe water_probe(float3 world, float side, float2 at_tile, GridPlace place)
{
    WaterProbe result;
    result.sum = 0.0f;
    result.tile = 0.0f;
    result.probe = 0u;
    result.sun = 0.0f;
    float seen = 0.0f;          // the state of the probe looked at last: its place sees the sun
    bool waiting = false;       // ..: it has no light of its own yet
    bool alive = false;
    [branch]
    if (1.0f > place.edge)
    {
        const GridCell cell = grid_cell(place);
        const uint3 picked = grid_corner(cell.part, random3(asuint(world)), float3(0.0f, 0.0f, side));
        uint3 corner = picked;
        uint next = 0u;
        [loop]
        for (;;)
        {
            const uint index = grid_index(cell, corner);
            const uint word = asuint(probe_words[index].x);
            const float state = probe_states[index].x;
            seen = select(0.0f < state, 1.0f, 0.0f);
            waiting = (word >> 29u & 1u) == 0u && 1.0f > state;
            alive = !((word >> 29u & 1u) == 1u || word == 0xffffffffu);
            result.probe = 0u;
            [branch]
            if (alive)
            {
                result.probe = word & 0x1ffffu;
                break;
            }
            [branch]
            if (next < 8u && all(uint3(next >> 2u, next >> 1u & 1u, next & 1u) == picked))
            {
                next += 1u;
            }
            [branch]
            if (next >= 8u)
            {
                break;
            }
            corner = uint3(next >> 2u, next >> 1u & 1u, next & 1u);
            next += 1u;
        }
        [branch]
        if (alive)
        {
            const float brightness = c1(exposure, 8u);
            result.sum = probe_sum(result.probe, brightness);
            result.tile = scaled(brightness, probe_colours.SampleLevel(texel_sampler, tile_uv(result.probe, at_tile), 0.0f).xyz);
        }
    }
    result.sun = waiting ? seen : (1.0f < place.edge ? clamp01(fmul(19.999996f, fadd(-0.95f, place.edge))) : 0.0f);
    return result;
}

// The phase function of the water: three lobes (Henyey and Greenstein) of g, g / 2 and g / 4 with the weights 4, 2 and 1.
float water_lobe(float g, float cosine_twice)
{
    const float spread = fmad(fneg(cosine_twice), g, fmad(g, g, 1.0f));
    return lmul(fmad(fneg(g), g, 1.0f), rcp_(exp2_(fmul(1.5f, log2_(spread)))));
}
float water_phase(float g, float cosine_twice)
{
    return fmad(0.019894367f, water_lobe(lmulk(g, 0.25f), cosine_twice), fmad(0.039788734f, water_lobe(lmulk(g, 0.5f), cosine_twice),
                lmulk(water_lobe(g, cosine_twice), 0.07957747f)));
}

void water_between(ProbeRay ray, float water_level, inout float3 light, inout float3 left)
{
    light = 0.0f;
    left = 1.0f;
    [branch]
    if ((ray.flags & 0x400000u) == 0u || !(ray.crosses || ray.under_water))
    {
        return;
    }
    const float3 dir = ray.dir;
    const float3 from_camera = float3(fsub(ray.from.x, ray.camera_place.x), fsub(ray.from.y, ray.camera_place.y), fsub(ray.from.z, ray.camera_place.z));
    // The piece under the water.
    const bool from_above = ray.crosses && !ray.under_water;
    const float begin = select(from_above, ray.to_water, 0.0f);
    const float way = from_above ? hmax(0.0001f, fsub(ray.reach, ray.to_water)) : (0.0f < dir.z ? hmin(ray.reach, ray.to_water) : ray.reach);
    const float3 p = float3(fmad(begin, dir.x, from_camera.x), fmad(begin, dir.y, from_camera.y), fmad(begin, dir.z, from_camera.z));
    const float3 world = float3(fadd(ray.camera_place.x, p.x), fadd(ray.camera_place.y, p.y), fadd(ray.camera_place.z, p.z));
    const WaterColour water = water_colour(p.xy);
    const float side = select(ray.under_water, -1.0f, 1.0f);

    // The ray mirrored by the surface, and the direction in which it looks for light, a little away from the surface.
    const float slant_sq = fmad(dir.x, dir.x, fmul(dir.y, dir.y));
    const float mirrored_z = fmad(lmul_minus_k(side, 2.0f), lmul(dir.z, side), dir.z);
    const float bent_z = fadd(mirrored_z, select(ray.under_water, -0.3f, 0.3f));
    const float inv_bent = rsq_(fmad(bent_z, bent_z, slant_sq));
    const float2 at_tile = tile_place(float3(lmul(inv_bent, dir.x), lmul(inv_bent, dir.y), lmul(inv_bent, bent_z)));
    const GridPlace place = grid_place(world, ray.kind == 0u);
    const WaterProbe probe = water_probe(world, side, at_tile, place);

    float3 mirrored = 0.0f;
    [branch]
    if (!ray.under_water)
    {
        // How open the probe is in the mirrored direction: there the sky, else the probe's own light.
        const float open_way = probe_distances.SampleLevel(clamp_sampler, tile_uv(probe.probe, at_tile), 0.0f).x;
        const float open = select(1.0f > place.edge, clamp01(fmul(0.001f, fadd(-1000.0f, open_way))), 1.0f);
        const float from_origin = sqrt_(square_sum(world));
        [branch]
        if (1.0f > open)
        {
            mirrored = scaled(fsub(1.0f, open), probe.tile);
        }
        [branch]
        if (0.0f < open)
        {
            const float3 beyond = light_beyond(p, world.xy, from_origin, float3(dir.xy, mirrored_z));
            mirrored = float3(fmad(beyond.x, open, mirrored.x), fmad(beyond.y, open, mirrored.y), fmad(beyond.z, open, mirrored.z));
        }
        mirrored = scaled(clamp01(fmul(0.05f, fadd(-20.0f, from_origin))), mirrored);
    }

    // The lamps in the water, for a probe that is in it.
    float3 lamps = 0.0f;
    [branch]
    if (!from_above)
    {
        lamps = lamps_in_water(world, ray.kind);
    }

    // What the water leaves along the piece, and past the critical angle of the surface nothing.
    const float3 most = float3(hmax(water.extinction.x, water.scatter.x), hmax(water.extinction.y, water.scatter.y), hmax(water.extinction.z, water.scatter.z));
    const float3 thick = float3(lmul_minus_k(most.x, 1.442695f), lmul_minus_k(most.y, 1.442695f), lmul_minus_k(most.z, 1.442695f));
    const float held_way = hmin(150.0f, way);
    const float3 kept = float3(exp2_(lmul(thick.x, held_way)), exp2_(lmul(thick.y, held_way)), exp2_(lmul(thick.z, held_way)));
    const float down = fsub(0.0f, dir.z);
    left = kept;
    [branch]
    if (!ray.crosses && ray.under_water)
    {
        const float cosine = lmul(down, fneg(side));
        const float inside = fmad(-1.3225f, fmad(fneg(cosine), cosine, 1.0f), 1.0f);
        const float bent = select(0.0f <= inside, fmad(-1.15f, dir.z, lmul(fmad(1.15f, cosine, sqrt_(inside)), side)), 0.0f);
        left = scaled(select(or(0.0f < bent, 0.0f > bent), 1.0f, 0.0f), kept);
    }

    // The sun through the water: its light at the surface, the phase function, and the light's way down and along the ray.
    const float2 sun_rules = c2(scene, 580u);
    const float sun_share = lmul(sun_seen(p, sun_rules.y, sun_rules.x), probe.sun);
    const float3 sun_tint = c3(room_view, 300u);
    const float sun_scale = c1(sun_view, 84u);
    const float3 low_sun = height_light.SampleLevel(clamp_sampler, exp2_(fmul(0.25f, log2_(lmul_minus_k(ray.camera_place.z, 0.000125f)))), 0.0f).xyz;
    const float3 sun_dir = c3(scene, 236u);
    const float inv_length = rsq_(fmad(dir.z, dir.z, slant_sq));
    const float cosine_twice = fmul(dot3(sun_dir, float3(lmul(inv_length, dir.x), lmul(inv_length, dir.y), lmul(inv_length, dir.z))), 2.0f);
    const float3 g = c3(frame, 1872u);
    const float3 sun = float3(lmul(lmul(lmul(sun_scale, lmul(sun_tint.x, sun_share)), low_sun.x), water_phase(g.x, cosine_twice)),
                              lmul(lmul(lmul(sun_scale, lmul(sun_tint.y, sun_share)), low_sun.y), water_phase(g.y, cosine_twice)),
                              lmul(lmul(lmul(sun_scale, lmul(sun_tint.z, sun_share)), low_sun.z), water_phase(g.z, cosine_twice)));
    const float depth = hmax(0.0f, fsub(water_level, p.z));
    const float inv_sun = rcp_(hmax(0.0001f, sun_dir.z));
    const float sun_slant = fmad(down, inv_sun, 1.0f);
    const float inv_sun_slant = rcp_(sun_slant);
    const float sun_depth = lmul(depth, inv_sun);
    const float sun_way = lmul(sun_slant, held_way);
    const float up_slant = fsub(1.0f, dir.z);
    const float inv_up_slant = rcp_(up_slant);
    const float up_way = lmul(held_way, up_slant);
    float3 scattered;
    [unroll]
    for (uint i = 0u; i < 3u; i += 1u)
    {
        const float by_sun = clamp01(fmul(lmul(exp2_(lmul(thick[i], sun_depth)), fsub(1.0f, exp2_(lmul(thick[i], sun_way)))), inv_sun_slant));
        const float by_sky = clamp01(fmul(lmul(exp2_(lmul(thick[i], depth)), fsub(1.0f, exp2_(lmul(thick[i], up_way)))), inv_up_slant));
        const float by_lamps = clamp01(fsub(1.0f, kept[i]));
        scattered[i] = lmul(fmad(lmulk(probe.sum[i], 0.044328015f), by_sky, fmad(by_lamps, lamps[i], lmul(sun[i], by_sun))), lmul(water.scatter[i], rcp_(most[i])));
    }
    light = scattered;
    [branch]
    if (!ray.under_water)
    {
        // The surface mirrors more the flatter the ray meets it (Schlick).
        const float rest = fsub(1.0f, hmax(0.0001f, fmul(side, down)));
        const float rest_sq = fmul(rest, rest);
        const float flat_share = lmul(fmul(rest_sq, rest_sq), rest);
        const float mirror = fmad(flat_share, 0.98f, 0.02f);
        const float through = fmad(-0.98f, flat_share, 0.98f);
        light = float3(fmad(through, scattered.x, lmul(mirror, mirrored.x)), fmad(through, scattered.y, lmul(mirror, mirrored.y)), fmad(through, scattered.z, lmul(mirror, mirrored.z)));
    }
}

#endif
