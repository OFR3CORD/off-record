#ifndef PRIMARY_SHADE_SURFACE_INCLUDED
#define PRIMARY_SHADE_SURFACE_INCLUDED

// The light that a hit's surface sends back to the probe: the probes around it, the sun, the lamps, the lamps of the wide cells,
// the night's glow.

struct Surface
{
    float3 place;
    float3 from_camera;         // the same less the camera's place
    float3 camera_place;
    float3 normal;
    uint room;
    bool in_room;               // a known one
    float thin;                 // how much light comes through it
    float back_share;           // of the light from behind
    float front_share;          // and from before, for a thin surface
    float size;                 // the least size of what it can show: from the ray's width
    float near_by;              // less of the lamps close to the probe
    float depth;                // under the water's plane, 0 above it
    float ceiling;              // how open the sky is over it
    float reach;                // the ray's length
    bool under_water;           // the probe is
    bool any_room_behind;       // light through it may come from any room
    uint flags;
};

float signed_root(float x) { const float root = sqrt_(abs(x)); return select(0.0f > x, fneg(root), root); }
// The lobes of a lamp of some size: x before the surface, y through it.
float2 area_lobes(float cosine, float size_row)
{
    return area_table.SampleLevel(clamp_sampler, float2(fmad(signed_root(cosine), 0.5f, 0.5f), size_row), 0.0f).xy;
}
float size_row(float size) { return sqrt_(clamp01(fmad(0.01010101f, rsq_(size), -0.01010101f))); }
float lobes_joined(Surface s, float before, float through)
{
    const bool thin = 0.0f < s.back_share;
    return fmad(select(thin, lmulk(s.front_share, 0.31830987f), 0.31830987f), before, lmul(select(thin, lmulk(s.back_share, 0.95492953f), 0.0f), through));
}

// What the water at a place takes from light on a unit of its way: the powers of two, less than 0.
float3 water_thickness(float3 from_camera)
{
    const WaterColour water = water_colour(from_camera.xy);
    return float3(lmul_minus_k(hmax(water.extinction.x, water.scatter.x), 1.442695f), lmul_minus_k(hmax(water.extinction.y, water.scatter.y), 1.442695f),
                  lmul_minus_k(hmax(water.extinction.z, water.scatter.z), 1.442695f));
}

// ---- The probes' light: what the surface scatters of it, and what its gloss sends back.
struct Indirect
{
    float3 light;
    float3 gloss;
    float3 kept;                // what the cover of the land leaves of the light
    float sun_before;           // how much of the sun the places before and behind it see
    float sun_behind;
};
Indirect probes_light(Surface s, float3 dir)
{
    Indirect result;
    const float3 n = s.normal;
    const bool outside = s.room == 0u;
    // The place, a little off the surface toward the probe's side.
    const float3 off = float3(fsub(n.x, dir.x), fsub(n.y, dir.y), fsub(n.z, dir.z));
    const float inv = rsq_(fmad(off.z, off.z, fmad(off.x, off.x, fmul(off.y, off.y))));
    const float step = hmin(fmad(clamp01(fmul(s.reach, 4.0f)), 0.2f, 0.05f), s.reach);
    const float3 place = float3(fmad(lmul(step, off.x), inv, s.place.x), fmad(lmul(step, off.y), inv, s.place.y), fmad(lmul(step, off.z), inv, s.place.z));
    const float3 random = random3(uint3(asuint(fsub(0.0f, dir.x)), asuint(fsub(0.0f, dir.y)), asuint(fsub(0.0f, dir.z))));

    const GridPlace grid = grid_place(place, false);
    float3 light = 0.0f;
    ProbeFound found = (ProbeFound)0;
    const Harmonics around = harmonics(n);
    const float brightness = c1(exposure, 8u);
    [branch]
    if (1.0f > grid.edge)
    {
        ProbeSearch search;
        search.seen_from = place;
        search.faced_from = place;
        search.normal = n;
        search.random = random;
        search.room = s.room;
        search.least = 0.0f;
        search.by_depth = true;
        found = find_probe(search, grid, true);
        [branch]
        if (found.found)
        {
            const float3 root = probe_light_root(found.probe, around, brightness);
            light = float3(fmul(root.x, root.x), fmul(root.y, root.y), fmul(root.z, root.z));
        }
    }
    const float beyond = clamp01(fmul(19.999996f, fadd(-0.95f, grid.edge)));
    [branch]
    if (0.0f < beyond && outside && !s.under_water)
    {
        const float3 far_light = map_light(place.xy, around);
        light = float3(fmad(fmad(s.ceiling, far_light.x, fneg(light.x)), beyond, light.x), fmad(fmad(s.ceiling, far_light.y, fneg(light.y)), beyond, light.y),
                       fmad(fmad(s.ceiling, far_light.z, fneg(light.z)), beyond, light.z));
    }
    light = float3(lmulk(light.x, 0.31830987f), lmulk(light.y, 0.31830987f), lmulk(light.z, 0.31830987f));
    result.sun_before = probe_sun(found, grid, s.ceiling, s.room != ROOM_UNKNOWN, beyond);
    result.sun_behind = 0.0f;
    result.light = 0.0f;
    result.gloss = 0.0f;
    result.kept = 1.0f;
    [branch]
    if ((s.flags & 4u) == 0u)
    {
        return result;
    }

    const float facing = hmin(hmax(fmad(fneg(dir.z), n.z, fmad(fneg(dir.x), n.x, fneg(lmul(dir.y, n.y)))), 0.0001f), 1.0f);
    const float3 layer = layer_table.SampleLevel(texel_sampler, float2(facing, 0.5f), 0.0f).xyz;
    const float mirror = lmulk(fsub(layer.y, layer.x), 0.04f);
    float3 scattered = float3(lmul(layer.z, light.x), lmul(layer.z, light.y), lmul(layer.z, light.z));

    // A thin surface: the light from behind it as well.
    [branch]
    if (0.0f < s.thin && c1(scene, 2012u) < s.thin)
    {
        const float3 back = float3(fneg(n.x), fneg(n.y), fsub(0.0f, n.z));
        const float3 behind = float3(fmad(0.25f, fsub(dir.x, n.x), s.place.x), fmad(0.25f, fsub(dir.y, n.y), s.place.y), fmad(0.25f, fsub(dir.z, n.z), s.place.z));
        const GridPlace back_grid = grid_place(behind, true);
        const uint room = s.any_room_behind ? ROOM_ANY : s.room;
        Harmonics h = harmonics(float3(fsub(0.0f, n.x), fsub(0.0f, n.y), fsub(0.0f, n.z)));
        h.xy = lmul(lmulk(n.x, 0.8580852f), n.y);
        h.zz = lmulk(fmad(fmul(back.z, 0.946176f), back.z, -0.315392f), 0.7853982f);
        float3 back_light = 0.0f;
        ProbeFound back_found = (ProbeFound)0;
        [branch]
        if (1.0f > back_grid.edge)
        {
            ProbeSearch search;
            search.seen_from = behind;
            search.faced_from = s.place;
            search.normal = back;
            search.random = random;
            search.room = room;
            search.least = 0.001f;
            search.by_depth = false;
            back_found = find_probe(search, back_grid, false);
            [branch]
            if (back_found.found)
            {
                const float3 root = probe_light_root(back_found.probe, h, brightness);
                back_light = float3(fmul(root.x, root.x), fmul(root.y, root.y), fmul(root.z, root.z));
            }
        }
        const float back_beyond = clamp01(fmul(19.999996f, fadd(-0.95f, back_grid.edge)));
        [branch]
        if (0.0f < back_beyond && room == 0u && !s.under_water)
        {
            const float3 far_light = map_light(s.place.xy, h);
            back_light = float3(fmad(fmad(s.ceiling, far_light.x, fneg(back_light.x)), back_beyond, back_light.x), fmad(fmad(s.ceiling, far_light.y, fneg(back_light.y)), back_beyond, back_light.y),
                                fmad(fmad(s.ceiling, far_light.z, fneg(back_light.z)), back_beyond, back_light.z));
        }
        const float share = lmulk(s.back_share, 0.07599088f);
        scattered = float3(fmad(share, back_light.x, scattered.x), fmad(share, back_light.y, scattered.y), fmad(share, back_light.z, scattered.z));
        result.sun_behind = probe_sun(back_found, back_grid, s.ceiling, room != ROOM_UNKNOWN, back_beyond);
    }

    // What stands on the land around (by two maps: the ground's height, the cover's) takes light from what lies low in it: the light
    // gets the cover's colour, less in rooms and far away, and none of it over the cover's top.
    const float3 map_scale = c3(planet_view, 1756u);
    const float2 map_offset = c2(planet_view, 1772u);
    const float2 uv = float2(fmad(map_scale.y, s.from_camera.x, map_offset.x), fmad(map_scale.z, s.from_camera.y, map_offset.y));
    const float ground = land_heights.SampleLevel(clamp_sampler, uv, 0.0f).x;
    const float cover = land_cover.SampleLevel(clamp_sampler, uv, 0.0f).x;
    const float3 range = c3(scene, 1944u);
    const float4 colours = c4(scene, 1960u);              // the cover's, inside and (from w on) in the open
    const float4 more = c4(scene, 1976u);                 // y, z of the second; how much a cover counts; the height it starts at
    const float from_origin = sqrt_(fmad(s.place.z, s.place.z, fmad(s.place.x, s.place.x, fmul(s.place.y, s.place.y))));
    const float open = hmax(0.0f, fsub(fsub(1.0f, select(s.in_room, 1.0f, 0.0f)), clamp01(fmad(range.x, from_origin, range.y))));
    const float3 under = float3(fmad(fsub(colours.w, colours.x), open, colours.x), fmad(fsub(more.x, colours.y), open, colours.y), fmad(fsub(more.y, colours.z), open, colours.z));
    const float low = c1(planet_view, 1744u);
    const float over = clamp01(fmul(rcp_inf_up(range.z), fmad(fneg(range.z), cover, fsub(fmad(fneg(fsub(map_scale.x, low)), ground, fsub(s.from_camera.z, low)), more.w))));
    const float amount = clamp01(lmul(cover, more.z));
    const float strength = c1(scene, 1768u);
    result.kept = float3(lmul(strength, fmad(fmad(fsub(1.0f, under.x), over, fadd(-1.0f, under.x)), amount, 1.0f)),
                         lmul(strength, fmad(fmad(fsub(1.0f, under.y), over, fadd(-1.0f, under.y)), amount, 1.0f)),
                         lmul(strength, fmad(fmad(fsub(1.0f, under.z), over, fadd(-1.0f, under.z)), amount, 1.0f)));
    const float rest = fsub(1.0f, mirror);
    result.light = float3(lmul(lmul(scattered.x, rest), result.kept.x), lmul(lmul(scattered.y, rest), result.kept.y), lmul(lmul(scattered.z, rest), result.kept.z));
    result.gloss = float3(lmul(lmul(light.x, mirror), result.kept.x), lmul(lmul(light.y, mirror), result.kept.y), lmul(lmul(light.z, mirror), result.kept.z));
    return result;
}

// ---- The sun: its four shadow cascades side by side in one picture (a quarter of its width each), the clouds, the water.
float3 sun_light(Surface s, Indirect around, float3 water, bool sun_enters)
{
    const float strength = c1(scene, 1808u);
    [branch]
    if (!(sun_enters && 0.0f < strength) || (s.flags & 0x800u) == 0u)
    {
        return 0.0f;
    }
    const uint switches = u1(planet_view, 1804u);
    [branch]
    if ((switches & 64u) == 0u)
    {
        return 0.0f;
    }
    const float3 n = s.normal;
    const float3 sun_dir = c3(room_view, 272u);
    const float facing = dot3(sun_dir, n);
    const bool from_behind = 0.0f < s.thin && 0.0f < facing;
    const float by_probes = from_behind ? around.sun_behind : around.sun_before;
    float shadow = by_probes;
    float3 tint = 1.0f;
    const float cascades = c1(shadow_view, 60u);
    [branch]
    if (asuint(cascades) != 0u && (s.flags & 0x10000000u) == 0u && (switches & 32u) != 0u)
    {
        // The place in the light's space, a little off the surface and toward the light.
        const float from_origin = sqrt_(square_sum(s.place));
        const float off = lmul(c1(pass_view, 12u), clamp01(fmul(0.25f, from_origin)));
        const float3 side = from_behind ? float3(fneg(n.x), fneg(n.y), fneg(n.z)) : n;
        const float3 at = float3(fmad(fneg(sun_dir.x), off, fmad(off, side.x, s.place.x)), fmad(fneg(sun_dir.y), off, fmad(off, side.y, s.place.y)),
                                 fmad(fneg(sun_dir.z), off, fmad(off, side.z, s.place.z)));
        bool steeper = false;
        bool fades = false;
        [branch]
        if (0.0f < s.thin)
        {
            const uint record = u1(light_records, ((u1(lists, 12u) >> 16u) << 5u) | 24u);
            steeper = (record & 0x300000u) == 0x200000u;
            fades = (record >> 20u & 1u) != 0u;
        }
        const float3 row_x = c3(shadow_view, 0u);
        const float3 row_y = c3(shadow_view, 16u);
        const float3 row_z = c3(shadow_view, 32u);
        const float3 in_light = float3(fmad(row_z.x, at.z, fmad(row_y.x, at.y, lmul(row_x.x, at.x))), fmad(row_z.y, at.z, fmad(row_y.y, at.y, lmul(row_x.y, at.x))),
                                       fmad(row_z.z, at.z, fmad(row_y.z, at.y, lmul(row_x.z, at.x))));
        const float edge = fsub(0.5f, fmul(c1(shadow_view, 376u), 0.5f));
        float3 places[4];
        float reach[4];
        [unroll]
        for (uint i = 0u; i < 4u; i += 1u)
        {
            const float3 scale = c3(shadow_view, 144u + i * 16u);
            const float3 shift = c3(shadow_view, 208u + i * 16u);
            places[i] = float3(fmad(scale.x, in_light.x, shift.x), fmad(scale.y, in_light.y, shift.y), fmad(scale.z, in_light.z, shift.z));
            reach[i] = hmax(abs(places[i].x), abs(places[i].y));
        }
        uint holds = 8u;
        [branch]
        if (reach[0] < edge)
        {
            holds |= select(c1(planet_view, 1324u) == 1.0f, 1u, 0u);
        }
        holds |= select(reach[1] < edge, 2u, 0u) | select(reach[2] < edge, 4u, 0u);
        const float4 box = c4(shadow_view, 640u);       // a box outside of which only the widest cascade counts
        [branch]
        if (asuint(box.w) != 0u)     // (its bits: a zero with a sign counts as a box)
        {
            const float4 box_x = c4(shadow_view, 592u);
            const float4 box_y = c4(shadow_view, 608u);
            const float4 box_z = c4(shadow_view, 624u);
            const float w = fadd(box.w, fmad(box_z.w, at.z, fmad(box_y.w, at.y, lmul(box_x.w, at.x))));
            const bool inside = abs(fadd(box.x, fmad(box_z.x, at.z, fmad(box_y.x, at.y, lmul(box_x.x, at.x))))) < w &&
                                abs(fadd(box.y, fmad(box_z.y, at.z, fmad(box_y.y, at.y, lmul(box_x.y, at.x))))) < w &&
                                0.0f <= fadd(box.z, fmad(box_z.z, at.z, fmad(box_y.z, at.y, lmul(box_x.z, at.x))));
            holds = inside ? holds : 8u;
        }
        const uint k = firstbitlow(holds);
        const float2 uv = float2(fadd(0.5f, places[k].x), lmulk(fadd(fadd(0.5f, float(int(k))), places[k].y), 0.25f));

        // The depth the map is compared with: moved by the slope to the light, more for light from behind where the sun's record says
        // so, less for a hit in no known room.
        float bias = c1(shadow_view, 272u + k * 4u);
        float slope = c1(shadow_view, 288u + k * 4u);
        const float most = c1(shadow_view, 304u + k * 4u);
        [branch]
        if (s.room != 0u)
        {
            const float inside = c1(shadow_view, 320u + k * 4u);
            bias = lmul(inside, bias);
            slope = lmul(inside, slope);
        }
        const float less = select(s.room == ROOM_UNKNOWN, 0.25f, 1.0f);
        bias = lmulk(bias, less);
        const float turned = clamp01(fadd(facing, 1.0f));
        const float flat_on = fsub(1.0f, abs(facing));
        const bool more = 0.0f < facing && k == 0u && steeper;
        const float moved = hmin(fmad(lmulk(slope, less), lmul(turned, rcp_(c1(shadow_view, 336u))), bias), most);
        const float reference = fmad(fneg(moved), select(more, fmad(flat_on, 7.0f, 2.25f), 0.25f), fsub(places[k].z, select(more, lmul(fmad(7.0f, flat_on, 2.0f), bias), bias)));
        const float nearest = sun_nearest.SampleLevel(depth_sampler, uv, 0.0f).x;
        float lit = sun_depths.SampleCmpLevelZero(compare_sampler, uv, reference).x;
        [branch]
        if (nearest < reference)
        {
            tint = sun_tints.SampleLevel(clamp_sampler, uv, 0.0f).xyz;
        }
        [branch]
        if (fades)
        {
            const float ramp = clamp01(fmul(5.0f, facing));
            lit = lmul(clamp01(fmad(fneg(fmul(ramp, ramp)), fadd(fmul(-2.0f, ramp), 3.0f), 1.0f)), lit);
        }
        // Beyond the last cascade the probes' word for it; in rooms and far away the lesser of the two.
        [branch]
        if (!(float(int(k)) == fadd(cascades, -1.0f) && 0.5f < reach[k]))
        {
            const bool joined = k == 3u && (u1(shadow_view, 456u) & 1u) == 1u;
            const float mixed = hmin(1.0f, fmad(select(16.0f < from_origin, 1.0f, 0.0f), select(s.in_room, 1.0f, 0.0f), select(joined, 1.0f, 0.0f)));
            shadow = hmin(lit, fmad(mixed, fsub(by_probes, lit), lit));
        }
    }

    const float2 cloud_rules = c2(scene, 580u);
    float sun = lmul(lmul(sun_seen(s.place, cloud_rules.y, cloud_rules.x), s.ceiling), shadow);
    sun = (s.flags & 0x80u) != 0u ? sun : lmul(sun, fsub(1.0f, select(s.in_room, 1.0f, 0.0f)));
    [branch]
    if (sun == 0.0f)
    {
        return 0.0f;
    }
    const float3 lobe_dir = c3(room_view, 288u);
    const float2 lobes = area_lobes(fmad(fneg(lobe_dir.z), n.z, fmad(fneg(lobe_dir.x), n.x, fneg(lmul(lobe_dir.y, n.y)))), 1.0f);
    const float3 colour = c3(room_view, 316u);
    const float3 room_tint = c3(room_view, 328u);
    const float brightness = c1(sun_view, 180u);
    const float3 low_sun = height_light.SampleLevel(clamp_sampler, exp2_(fmul(0.25f, log2_(lmulk(s.from_camera.z, 0.000125f)))), 0.0f).xyz;
    const float inside = select(s.in_room, 1.0f, 0.0f);
    float3 light = float3(lmul(lmul(lmul(colour.x, lmul(brightness, lmul(lmul(tint.x, sun), strength))), low_sun.x), fmad(fadd(room_tint.x, -1.0f), inside, 1.0f)),
                          lmul(lmul(lmul(colour.y, lmul(brightness, lmul(lmul(tint.y, sun), strength))), low_sun.y), fmad(fadd(room_tint.y, -1.0f), inside, 1.0f)),
                          lmul(lmul(lmul(colour.z, lmul(brightness, lmul(lmul(tint.z, sun), strength))), low_sun.z), fmad(fadd(room_tint.z, -1.0f), inside, 1.0f)));
    [branch]
    if (0.0f < s.depth)
    {
        // Through the water: its way down, and what the surface lets in (Schlick).
        const float down = hmax(0.0001f, fneg(lobe_dir.z));
        const float way = hmax(0.0f, lmul(rcp_(down), s.depth));
        const float rest = fsub(1.0f, hmin(down, 1.0f));
        const float rest_sq = fmul(rest, rest);
        const float let_in = fmad(fmul(fmul(rest_sq, rest_sq), rest), -0.98f, 0.98f);
        light = float3(lmulk(lmul(exp2_(lmul(water.x, way)), light.x), let_in), lmulk(lmul(exp2_(lmul(water.y, way)), light.y), let_in),
                       lmulk(lmul(exp2_(lmul(water.z, way)), light.z), let_in));
    }
    return scaled(lobes_joined(s, lobes.x, lobes.y), light);
}

// ---- The lamps, with their shadows and pictures.
bool lamp_touches(uint record, uint kind_word, uint4 rules, Surface s)
{
    // Lamps belong to rooms (0: outside) and shine into others only where their shadow map keeps the walls.
    const uint room = rules.z >> 16u;
    const bool loose = room == 0u || room == ROOM_UNKNOWN || room == ROOM_ANY_INSIDE;
    [branch]
    if (s.room == ROOM_ANY || room == s.room || (loose && s.room == ROOM_UNKNOWN))
    {
        return true;
    }
    const uint shadow = kind_word >> 9u & 511u;
    [branch]
    if (shadow == 511u || (rules.w & 0x2000000u) != 0u || 0.99f >= byte_high(rules.x))
    {
        return false;
    }
    return (u1(shadow_records, shadow * 136u) >> 7u & 1u) != 0u;
}

// What a shadow leaves of the lamp, by the strength in the word's upper byte. The console applies it twice. The two programs
// differ in the order of the products, so in the last bit.
float shadow_held(uint word, float seen)
{
#ifdef PRIMARY_SHADE_AGAIN
    return fmad(lmulk(fadd(-1.0f, seen), 0.003921569f), float(word >> 24u), 1.0f);
#else
    return fmad(byte_high(word), fadd(-1.0f, seen), 1.0f);
#endif
}

float lamp_shadow(uint shadow, float3 place, bool facing_away)
{
    const uint at = shadow * 136u;
    const uint2 kind = u2(shadow_records, at);
    const float4 m0 = c4(shadow_records, at + 16u);
    const float4 m1 = c4(shadow_records, at + 32u);
    const float4 m2 = c4(shadow_records, at + 48u);
    const float scale = c1(shadow_records, at + 92u);
    const float shift = c1(shadow_records, at + 100u);
    const float3 eye = c3(scene, 220u);
    const float3 p = float3(fadd(eye.x, fadd(m2.y, place.x)), fadd(eye.y, fadd(m2.z, place.y)), fadd(eye.z, fadd(m2.w, place.z)));
    const float x = fmad(m0.z, p.z, fmad(m0.x, p.x, lmul(m0.y, p.y)));
    const float y = fmad(m1.y, p.z, fmad(m0.w, p.x, lmul(m1.x, p.y)));
    const float z = fmad(m2.x, p.z, fmad(m1.z, p.x, lmul(m1.w, p.y)));
    const float nearer = select(facing_away, 0.075f, 0.0f);
    [branch]
    if ((kind.x & 3u) == 3u)
    {
        const float inv = rcp_(z);
        Texture2D<float4> map = ResourceDescriptorHeap[NonUniformResourceIndex(kind.y & 0x7ffffffu)];
        return map.SampleCmpLevelZero(compare_sampler, float2(fmad(lmul(x, inv), -0.5f, 0.5f), fmad(lmul(y, inv), 0.5f, 0.5f)), fmad(scale, fsub(sqrt_(square_sum(p)), nearer), fneg(shift))).x;
    }
    // Six pictures side by side: the face and the place on it as the console's cube operations find them.
    const float length_sq = fmad(z, z, fmad(y, y, fmul(x, x)));
    const float inv = rsq_(length_sq);
    const float3 d = float3(lmul(fneg(x), inv), lmul(fneg(y), inv), lmul(fneg(z), inv));
    const bool along_z = and(abs(d.z) >= abs(d.x), abs(d.z) >= abs(d.y));
    const bool along_y = abs(d.y) >= abs(d.x);
    const uint face = select(along_z, select(d.z < 0.0f, 5u, 4u), select(along_y, select(d.y < 0.0f, 3u, 2u), select(d.x < 0.0f, 1u, 0u)));
    const float side = select(along_z, select(d.z < 0.0f, fneg(d.x), d.x), select(along_y, d.x, select(d.x < 0.0f, d.z, fneg(d.z))));
    const float up = select(along_z, fneg(d.y), select(along_y, select(d.y < 0.0f, fneg(d.z), d.z), fneg(d.y)));
    const float inv_long = rcp_(abs(fmul(select(along_z, d.z, select(along_y, d.y, d.x)), 2.0f)));
    Texture2DArray<float4> faces = ResourceDescriptorHeap[NonUniformResourceIndex(kind.y & 0x7ffffffu)];
    return faces.SampleCmpLevelZero(compare_sampler, float3(fmad(inv_long, side, 0.5f), fmad(inv_long, up, 0.5f), float(face >> (kind.x >> 6u & 1u))),
                                    fmad(scale, fsub(sqrt_(length_sq), nearer), fneg(shift))).x;
}

float3 lamps_light(Surface s, LampCell cell, float3 water, float strength, float3 sum)
{
    const float close = fmul(0.00005f, s.size);
    const float softness = lmulk(s.size, 0.25f);
    const float in_room = select(s.in_room, 1.0f, 0.0f);
    const bool in_water = 0.0f < s.depth;
    [loop]
    for (uint i = 0u; i < 8u; i += 1u)
    {
        uint left = lamp_word(cell, i);
        [loop]
        while (left != 0u)
        {
            const uint bit = firstbitlow(left);
            left &= left - 1u;
            const uint record = (i * 32u - 8u + bit) << 9u;
            Lamp lamp;
            lamp.place = u4(lights, record);
            lamp.kind = u4(lights, record + 16u);
            lamp.across = u4(lights, record + 32u);
            lamp.fade = u4(lights, record + 48u);
            const uint4 rules = u4(lights, record + 96u);   // the shadow's strength; the picture's fade; the room; switches
            [branch]
            if ((lamp.kind.z & 0x20000u) != 0u || (rules.w & 0x1000000u) != 0u || !lamp_touches(record, lamp.kind.x, rules, s))
            {
                continue;
            }
            const float3 to_lamp = float3(fsub(asfloat(lamp.place.x), s.place.x), fsub(asfloat(lamp.place.y), s.place.y), fsub(asfloat(lamp.place.z), s.place.z));
            const float by_room = select((lamp.kind.z & 0x100000u) != 0u, in_room, 1.0f);
            const float on = select((lamp.kind.z & 0x200000u) != 0u, lmul(by_room, fsub(1.0f, in_room)), by_room);
            const float bare = lamp_strength(record, lamp.kind.xz, lamp.fade.w, lamp.across.w, to_lamp, on, close, true);
            [branch]
            if (!or(0.0f < bare, 0.0f > bare))
            {
                continue;
            }
            const float distance_sq = square_sum(to_lamp);
            const float inv = rsq_(distance_sq);
            const float3 toward = float3(lmul(inv, to_lamp.x), lmul(inv, to_lamp.y), lmul(inv, to_lamp.z));
            const float facing = dot3(s.normal, toward);
            const uint shadow = lamp.kind.x >> 9u & 511u;
            float lit_share = 1.0f;
            [branch]
            if (shadow != 511u)
            {
                lit_share = shadow_held(rules.x, lamp_shadow(shadow, s.place, 0.0f >= facing && 0.0f < s.thin));
            }
            const float power = lmul(shadow_held(rules.x, lit_share), bare);
            [branch]
            if (!or(0.0f < power, 0.0f > power))
            {
                continue;
            }
            lamp.tint = u4(lights, record + 64u);
            lamp.power = u4(lights, record + 80u);
            const uint3 pictures = u3(lights, record + 112u);
            const float3 axis = lamp_axis(lamp.kind.y, lamp.kind.z);
            const float3 up_axis = lamp_axis(lamp.across.x, lamp.across.y);
            const float3 side_axis = crossed(up_axis, axis);
            const float along = dot3(to_lamp, axis);
            const uint shape = lamp.kind.z >> 30u;
            const uint picture = lamp.fade.x & 0xffffffu;
            const uint second = lamp.tint.w & 0xffffffu;
            float lit = 0.0f;
            float2 lobes = 0.0f;
            float3 seen = 1.0f;                         // the picture: x its light, y how much of the tint
            float3 seen_second = 1.0f;
            float nearest_sq = distance_sq;
            [branch]
            if (shape == 1u)
            {
                const float sits_back = byte_high(lamp.tint.x);
                const float3 back = float3(fmad(sits_back, axis.x, to_lamp.x), fmad(sits_back, axis.y, to_lamp.y), fmad(sits_back, axis.z, to_lamp.z));
                const LampShape cone = cone_lamp(lamp, axis, to_lamp, toward, distance_sq, along, back, power, softness);
                lit = cone.lit;
                lobes = area_lobes(facing, size_row(cone.size));
                [branch]
                if (picture != 0u)
                {
                    const float scale = half_low(lamp.across.z);
                    const float inv_along = rcp_(fmad(half_high(lamp.across.z), dot3(axis, toward), 0.0f));
                    const float across = fmad(scale, dot3(side_axis, toward), 0.0f);
                    const float up = fmad(dot3(up_axis, toward), scale, 0.0f);
                    Texture2D<float4> map = ResourceDescriptorHeap[NonUniformResourceIndex(picture)];
                    seen = map.SampleLevel(map_sampler, float2(fmad(fmad(half_low(pictures.x), 0.5f, 0.0f), lmul(across, inv_along), 0.5f),
                                                               fmad(fneg(fmad(half_high(pictures.x), 0.5f, 0.0f)), lmul(up, inv_along), 0.5f)), 0.0f).xyz;
                }
                [branch]
                if (second != 0u)
                {
                    const float before = fmad(-0.003921569f, float(lamp.tint.x >> 24u), fsub(0.0f, along));
                    const float up = fmad(fneg(back.z), up_axis.z, fmad(fneg(back.x), up_axis.x, fneg(lmul(back.y, up_axis.y))));
                    const float across = fmad(fneg(back.z), side_axis.z, fmad(fneg(back.x), side_axis.x, fneg(lmul(back.y, side_axis.y))));
                    const float inv_before = rcp_(fadd(1.0f, before));
                    Texture2D<float4> map = ResourceDescriptorHeap[NonUniformResourceIndex(second)];
                    seen_second = map.SampleLevel(texel_sampler, float2(fmad(fmad(across, half_low(pictures.y), 0.0f), inv_before, half_low(pictures.z)),
                                                                       fmad(fneg(fmad(up, half_high(pictures.y), 0.0f)), inv_before, half_high(pictures.z))),
                                                  lmul(float(lamp.kind.x >> 18u & 15u), clamp01(fmad(half_low(lamp.power.x), before, 0.0f)))).xyz;
                }
            }
            else if (shape == 3u)
            {
                [branch]
                if (-0.0f > along)
                {
                    const RectLamp rect = rect_lamp(lamp, up_axis, side_axis, to_lamp, distance_sq, power);
                    lit = rect.lit;
                    const float4 corners = float4(dot3(s.normal, rect.corner[0]), dot3(s.normal, rect.corner[1]), dot3(s.normal, rect.corner[2]), dot3(s.normal, rect.corner[3]));
                    const float before = fmad(4.0f, clamp01(facing), fadd(fadd(fadd(clamp01(corners.x), clamp01(corners.y)), clamp01(corners.z)), clamp01(corners.w)));
                    const float through = fadd(fadd(fadd(clamp01(fneg(corners.x)), clamp01(fneg(corners.y))), clamp01(fneg(corners.z))), clamp01(fneg(corners.w)));
                    lobes = float2(lmul(lmulk(lit, 0.039788734f), before), lmul(lmulk(lit, 0.07957747f), through));
                    [branch]
                    if (picture != 0u)
                    {
                        const float half_inv = fmul(rcp_(fsub(1.0f, along)), 0.5f);
                        Texture2D<float4> map = ResourceDescriptorHeap[NonUniformResourceIndex(picture)];
                        seen = map.SampleLevel(clamp_sampler, float2(fmad(fmad(fmad(rect.side, half_high(lamp.power.x), 0.0f), half_low(pictures.x), 0.0f), half_inv, 0.5f),
                                                                     fmad(fneg(fmad(fmad(rect.up, half_low(lamp.power.x), 0.0f), half_high(pictures.x), 0.0f)), half_inv, 0.5f)), 0.0f).xyz;
                    }
                    [branch]
                    if (second != 0u)
                    {
                        const float inv_before = rcp_(fsub(1.0f, along));
                        const float level = lmul(float(lamp.kind.x >> 18u & 15u), clamp01(fmul(lmul_minus_k(along, 0.5f), fmad(half_high(lamp.power.x), 1.0f, half_low(lamp.power.x)))));
                        Texture2D<float4> map = ResourceDescriptorHeap[NonUniformResourceIndex(second)];
                        seen_second = map.SampleLevel(texel_sampler, float2(fmad(fmad(rect.side, half_low(pictures.y), 0.0f), inv_before, half_low(pictures.z)),
                                                                           fmad(fneg(fmad(rect.up, half_high(pictures.y), 0.0f)), inv_before, half_high(pictures.z))), level).xyz;
                    }
                }
            }
            else
            {
                float3 at_lamp = toward;                // toward the lamp, for its cubes
                float lobe_cosine = facing;
                [branch]
                if (shape == 2u)
                {
                    const float length_of = half_high(lamp.across.w);
                    const float back_half = fneg(lmulk(length_of, 0.5f));
                    const float3 tube = float3(fmad(length_of, axis.x, 0.0f), fmad(length_of, axis.y, 0.0f), fmad(length_of, axis.z, 0.0f));
                    const float3 begin = float3(fmad(axis.x, back_half, asfloat(lamp.place.x)), fmad(axis.y, back_half, asfloat(lamp.place.y)), fmad(axis.z, back_half, asfloat(lamp.place.z)));
                    const float3 from_begin = float3(fsub(s.place.x, begin.x), fsub(s.place.y, begin.y), fsub(s.place.z, begin.z));
                    const float share = clamp01(fmul(dot3(from_begin, tube), rcp_(square_sum(tube))));
                    const float3 on_tube = float3(fmad(share, tube.x, begin.x), fmad(share, tube.y, begin.y), fmad(share, tube.z, begin.z));
                    const float3 nearest = float3(fsub(on_tube.x, s.place.x), fsub(on_tube.y, s.place.y), fsub(on_tube.z, s.place.z));
                    nearest_sq = square_sum(nearest);
                    const float inv_nearest = rsq_(nearest_sq);
                    lobe_cosine = dot3(s.normal, float3(lmul(nearest.x, inv_nearest), lmul(nearest.y, inv_nearest), lmul(nearest.z, inv_nearest)));
                    const float pulled = byte_high(lamp.fade.x);
                    at_lamp = float3(fmad(fsub(asfloat(lamp.place.x), on_tube.x), pulled, nearest.x), fmad(fsub(asfloat(lamp.place.y), on_tube.y), pulled, nearest.y),
                                     fmad(fsub(asfloat(lamp.place.z), on_tube.z), pulled, nearest.z));
                }
                const LampShape round_shape = round_lamp(lamp, nearest_sq, power, softness);
                lit = round_shape.lit;
                lobes = area_lobes(lobe_cosine, size_row(round_shape.size));
                [branch]
                if ((picture | second) != 0u)
                {
                    const float3 cube_dir = cube_direction(float3(dot3(side_axis, at_lamp),
                        fmad(fneg(up_axis.z), at_lamp.z, fneg(fmad(up_axis.x, at_lamp.x, lmul(up_axis.y, at_lamp.y)))), dot3(axis, at_lamp)));
                    [branch]
                    if (picture != 0u)
                    {
                        TextureCube<float4> map = ResourceDescriptorHeap[NonUniformResourceIndex(picture)];
                        seen = map.SampleLevel(clamp_sampler, cube_dir, 0.0f).xyz;
                    }
                    [branch]
                    if (second != 0u)
                    {
                        TextureCube<float4> map = ResourceDescriptorHeap[NonUniformResourceIndex(second)];
                        seen_second = map.SampleLevel(lamp_sampler, cube_dir, fmad(40.0f, half_low(lamp.across.w), 0.0f)).xyz;
                    }
                }
            }
            [branch]
            if (!(0.0f < lit))
            {
                continue;
            }
            [branch]
            if (shape != 3u)
            {
                lobes = float2(lmul(lit, lobes.x), lmul(lit, lobes.y));
            }
            float3 colour = lamp_colour(lamp.kind.x);
            [branch]
            if (picture != 0u)
            {
                const uint tint = lamp.tint.x & 0xffffffu;
                [branch]
                if (tint != 0u)
                {
                    const float untinted = fsub(1.0f, seen.y);
                    seen = float3(lmul(clamp01(fmad(0.003921569f, float(tint & 255u), untinted)), seen.x), lmul(clamp01(fmad(0.003921569f, float(tint >> 8u & 255u), untinted)), seen.x),
                                  lmul(clamp01(fmad(0.003921569f, float(tint >> 16u), untinted)), seen.x));
                }
                const float faded = clamp01(fmad(half_low(lamp.fade.y), nearest_sq, asfloat(rules.y)));
                colour = float3(lmul(fmad(faded, fsub(1.0f, seen.x), seen.x), colour.x), lmul(fmad(faded, fsub(1.0f, seen.y), seen.y), colour.y),
                                lmul(fmad(faded, fsub(1.0f, seen.z), seen.z), colour.z));
            }
            // A lamp or a surface in the water: what it leaves on the way, and what the surface lets through.
            const bool lamp_in_water = (lamp.kind.z & 0x40000u) != 0u;
            float3 kept = 1.0f;
            [branch]
            if (lamp_in_water || in_water)
            {
                const float distance = sqrt_(distance_sq);
                const float way = select(in_water, hmin(hmax(0.1f, fmul(rcp_(hmax(0.0001f, toward.z)), s.depth)), distance), distance);
                kept = float3(exp2_(lmul(water.x, way)), exp2_(lmul(water.y, way)), exp2_(lmul(water.z, way)));
                [branch]
                if (lamp_in_water != in_water)
                {
                    const float steep = hmax(0.0f, lmul(select(lamp_in_water, -1.0f, 1.0f), toward.z));
                    const float rest = fsub(1.0f, steep);
                    const float rest_sq = fmul(rest, rest);
                    const float let_through = lamp_in_water ? lmul(fmul(steep, steep), steep) : fmad(lmul(fmul(rest_sq, rest_sq), rest), -0.98f, 0.98f);
                    kept = scaled(let_through, kept);
                }
            }
            float3 light = float3(lmul(kept.x, colour.x), lmul(kept.y, colour.y), lmul(kept.z, colour.z));
            [branch]
            if (second != 0u)
            {
                const float share = fmul(0.003921569f, float(lamp.power.y >> 9u & 255u));
                light = float3(lmul(light.x, fmad(fadd(-1.0f, seen_second.x), share, 1.0f)), lmul(light.y, fmad(fadd(-1.0f, seen_second.y), share, 1.0f)),
                               lmul(light.z, fmad(fadd(-1.0f, seen_second.z), share, 1.0f)));
            }
            const float joined = lobes_joined(s, lobes.x, lmul(lmulk(lobes.y, 0.003921569f), float(lamp.fade.w >> 16u & 255u)));
            sum = float3(fmad(joined, lmul(light.x, strength), sum.x), fmad(joined, lmul(light.y, strength), sum.y), fmad(joined, lmul(light.z, strength), sum.z));
        }
    }
    return sum;
}

// ---- The lamps of the wide cells: 30 x 30 x 15 cells of 16 units around the camera, some lamps a cell, of which the one that
// gives the most counts. A lamp is a record of 92 bytes.
float cone_curve(float x)
{
    const float sq = fmul(x, x);
    return fmad(fmul(sq, sq), fmad(fneg(x), x, fmad(fneg(x), x, 3.0f)), fmad(x, fneg(x), x));
}
float3 cell_lamp_light(Surface s, float strength, uint lane)
{
    const float2 whole = float2(float(int(lmul_minus_k(s.camera_place.x, 0.0625f))), float(int(lmul_minus_k(s.camera_place.y, 0.0625f))));
    const int3 at = int3(15 + int(ceil(lmulk(fmad(-16.0f, whole.x, fsub(fadd(-8.0f, s.place.x), s.camera_place.x)), 0.0625f))),
                         15 + int(ceil(lmulk(fmad(-16.0f, whole.y, fsub(fadd(-8.0f, s.place.y), s.camera_place.y)), 0.0625f))),
                         1 + int(ceil(lmulk(s.from_camera.z, 0.0625f))));
    [branch]
    if (!(all(at >= 0) && all(at < int3(30, 30, 15))))
    {
        return 0.0f;
    }
    const uint cell = uint(at.y * 30 + at.x + 900 * at.z) * 20u;
    const uint count = u1(lamp_cells, cell + 16u);
    uint best = 0xffffffffu;
    float best_power = 0.0f;
    float best_score = 0.0f;
    [loop]
    for (uint i = 0u; i < count; i += 1u)
    {
        const uint id = u1(lamp_cells, cell + ((i << 1u) & 0xfffffffcu)) >> ((i & 1u) << 4u) & 2047u;
        const uint record = id * 92u;
        const float4 place = c4(cell_lamps, record);        // and its range
        const float3 axis = c3(cell_lamps, record + 16u);
        const float inside = c1(cell_lamps, record + 44u);
        const float2 cone = c2(cell_lamps, record + 52u);   // 1 / width, its weight
        const float4 plane = c4(cell_lamps, record + 64u);
        const float3 to_lamp = float3(fsub(place.x, s.place.x), fsub(place.y, s.place.y), fsub(place.z, s.place.z));
        const float distance_sq = square_sum(to_lamp);
        const float inv = rsq_(distance_sq);
        const float cosine = clamp01(fmad(fneg(axis.z), lmul(to_lamp.z, inv), fmad(axis.x, fneg(lmul(to_lamp.x, inv)), fneg(lmul(axis.y, lmul(to_lamp.y, inv))))));
        const float in_cone = clamp01(fmul(fsub(cosine, inside), cone.x));
        const float range = lmul(rcp_(fmul(abs(place.w), abs(place.w))), distance_sq);
        const float fall = clamp01(fmad(fneg(range), range, 1.0f));
        const float side = clamp01(fadd(fmad(fneg(plane.z), to_lamp.z, fmad(plane.x, fneg(to_lamp.x), fneg(lmul(plane.y, to_lamp.y)))), plane.w));
        const float cut = select(any(or(0.0f < plane.xyz, 0.0f > plane.xyz)), fmul(side, side), 1.0f);
        const float power = lmul(lmul(fmul(fmul(fall, fall), in_cone), cone_curve(in_cone)), cut);
        const float score = lmul(power, cone.y);
        [branch]
        if (score > best_score)
        {
            best = id;
            best_power = power;
            best_score = score;
        }
    }
    [branch]
    if (best == 0xffffffffu || !or(0.0f < best_power, 0.0f > best_power))
    {
        return 0.0f;
    }

    const uint record = best * 92u;
    const float3 place = c3(cell_lamps, record);
    const uint mask = u1(cell_lamps, record + 28u) & 255u;
    const float lamp_strength_of = c1(cell_lamps, record + 56u);
    const uint3 look = u3(cell_lamps, record + 80u);        // its colour, a place of the moving pictures
    const float3 to_lamp = float3(fsub(place.x, s.place.x), fsub(place.y, s.place.y), fsub(place.z, s.place.z));
    const float distance_sq = square_sum(to_lamp);
    const float inv = rsq_(distance_sq);
    const float3 toward = float3(lmul(inv, to_lamp.x), lmul(inv, to_lamp.y), lmul(inv, to_lamp.z));
    const float size = hmax(1e-05f, hmin(5.0f, s.size));
    const float size_sq = fmul(size, size);
    const float solid = fmul(rcp_(fmad(size, size, fadd(distance_sq, s.size))), size_sq);
    const float2 lobes = area_lobes(dot3(s.normal, toward), size_row(solid));
    const float power = lmul(fmul(best_power, rcp_(size_sq)), solid);
    float3 colour = float3(fmul(0.003921569f, float(look.x & 255u)), fmul(0.003921569f, float(look.x >> 8u & 255u)), fmul(0.003921569f, float(look.x >> 16u & 255u)));
    [branch]
    if (mask != 255u)
    {
        // A picture in front of the lamp.
        const float3 axis = c3(cell_lamps, record + 16u);
        const float3 up_axis = c3(cell_lamps, record + 32u);
        const float2 scales = c2(cell_lamps, record + 44u);
        const float up = lmul(scales.x, dot3(up_axis, toward));
        const float across = lmul(dot3(crossed(up_axis, axis), toward), scales.x);
        const float inv_along = rcp_(lmul(dot3(axis, toward), scales.y));
        const float3 seen = lamp_masks.SampleLevel(clamp_sampler, float3(fmad(lmul(across, inv_along), 0.5f, 0.5f), fmad(lmul(up, inv_along), -0.5f, 0.5f), float(mask)), 0.0f).xyz;
        colour = float3(lmul(seen.x, colour.x), lmul(seen.y, colour.y), lmul(seen.z, colour.z));
    }
    [branch]
    if ((look.y | look.z) != 0u)
    {
        // The moving pictures. The console takes their level from the differences to the places its lanes 1 and 2 of four hold,
        // which are other rays with other lamps.
        const uint first = lane & 0xfffffffcu;
        const uint2 place_0 = uint2(WaveReadLaneAt(look.y, first), WaveReadLaneAt(look.z, first));
        const uint2 place_1 = uint2(WaveReadLaneAt(look.y, first | 1u), WaveReadLaneAt(look.z, first | 1u));
        const uint2 place_2 = uint2(WaveReadLaneAt(look.y, first | 2u), WaveReadLaneAt(look.z, first | 2u));
        const float2 across = float2(fsub(asfloat(place_1.x), asfloat(place_0.x)), fsub(asfloat(place_1.y), asfloat(place_0.y)));
        const float2 down = float2(fsub(asfloat(place_2.x), asfloat(place_0.x)), fsub(asfloat(place_2.y), asfloat(place_0.y)));
        const float2 uv = asfloat(look.yz);
        const float3 picture = lamp_pictures.SampleGrad(wrap_sampler, uv, across, down).xyz;
        const float shade = lamp_shades.SampleGrad(wrap_sampler, uv, across, down).x;
        colour = float3(lmul(lmul(picture.x, colour.x), shade), lmul(lmul(picture.y, colour.y), shade), lmul(lmul(picture.z, colour.z), shade));
    }
    const float all = lmul(lamp_strength_of, strength);
    const float joined = lobes_joined(s, lmul(power, lobes.x), lmul(power, lobes.y));
    return float3(lmul(lmul(colour.x, all), joined), lmul(lmul(colour.y, all), joined), lmul(lmul(colour.z, all), joined));
}

// ---- The night's light from above: a flat part in rooms, and a map of the city's glow over the open ground.
float3 night_light(Surface s, float3 kept, float3 light)
{
    const float from_origin = sqrt_(square_sum(s.place));
    const float4 fades = c4(scene, 1896u);
    const float fade = fmul(clamp01(fmad(from_origin, fades.z, fades.w)), clamp01(fmad(from_origin, fades.x, fades.y)));
    const float in_room = fmul(fade, select(s.in_room, 1.0f, 0.0f));
    const float3 flat_light = c3(scene, 2016u);
    light = float3(fmad(flat_light.x, in_room, light.x), fmad(flat_light.y, in_room, light.y), fmad(flat_light.z, in_room, light.z));
    const float2 glow_rules = c2(scene, 1864u);         // its strength, the power over the height
    [branch]
    if (glow_rules.x > 0.0f && s.room == 0u)
    {
        const float4 map = c4(frame, 2224u);
        const float3 floor_light = c3(frame, 2884u);
        const float2 heights = c2(scene, 1888u);
        const float3 seen = night_map.SampleLevel(map_sampler, float2(fmad(map.z, s.from_camera.x, map.x), fmad(map.w, s.from_camera.y, map.y)), 0.0f).xyz;
        const float amount = lmul(glow_rules.x, fade);
        const float by_height = exp2_(lmul(glow_rules.y, log2_(clamp01(fmad(s.from_camera.z, heights.x, heights.y)))));
        const float up = lmul(clamp01(s.normal.z), by_height);
        float round_edge = 1.0f;
        const float4 ring = c4(frame, 2256u);
        [branch]
        if (!(ring.z == -1.0f))
        {
            const float dx = fsub(s.from_camera.x, ring.x);
            const float dy = fsub(s.from_camera.y, ring.y);
            const float t = clamp01(fmul(fmad(ring.z, sqrt_(fmad(dx, dx, fmul(dy, dy))), fneg(ring.w)), rcp_(fsub(1.0f, ring.w))));
            round_edge = fmad(fmul(t, t), fadd(fmul(-2.0f, t), 3.0f), 0.0001f);
        }
        const float3 colour = c3(planet_view, 1276u);
        const float3 glow = float3(lmul(colour.x, lmul(fmad(seen.x, amount, floor_light.x), kept.x)), lmul(colour.y, lmul(fmad(seen.y, amount, floor_light.y), kept.y)),
                                   lmul(colour.z, lmul(fmad(seen.z, amount, floor_light.z), kept.z)));
        light = float3(fmad(lmul(glow.x, up), round_edge, light.x), fmad(lmul(glow.y, up), round_edge, light.y), fmad(lmul(glow.z, up), round_edge, light.z));
    }
    return light;
}

#endif
