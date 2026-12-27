#ifndef PRIMARY_SHADE_PROBES_INCLUDED
#define PRIMARY_SHADE_PROBES_INCLUDED

// The light of the probes around a hit: one of the eight probes around a place, picked at random, if the place sees it; else the
// first of the others that it sees.

// The rooms: 0 outside, 8189 none known, 8190 and 8191 any (8191: any room).
static const uint ROOM_UNKNOWN = 8189u;
static const uint ROOM_ANY = 8190u;
static const uint ROOM_ANY_INSIDE = 8191u;

float3 probe_place(GridPlace place, GridCell cell, uint3 corner)
{
    const float4 box = c4(scene, 1428u + place.level * 16u);
    const float tall = c1(scene, 1520u + place.level * 16u);
    const float inv_across = rcp_(float(cell.size.x));
    const int3 at = clamp(cell.low + int3(corner), 0, int3(cell.size - 1u));
    return float3(fmad(box.w, fmad(fmul(inv_across, fadd(0.5f, float(uint(at.x)))), 2.0f, -1.0f), box.x),
                  fmad(box.w, fmad(fmul(inv_across, fadd(0.5f, float(uint(at.y)))), 2.0f, -1.0f), box.y),
                  fmad(tall, fmad(fmul(rcp_(float(cell.size.z)), fadd(0.5f, float(uint(at.z)))), 2.0f, -1.0f), box.z));
}

struct ProbeSearch
{
    float3 seen_from;           // the place that must see the probe
    float3 faced_from;          // the place whose surface must face it, and
    float3 normal;              // the surface's direction
    float3 random;
    uint room;                  // the hit's
    float least;                // the least that a hidden probe counts
    bool by_depth;              // blend the four distances and compare then (else compare each and blend)
};
struct ProbeFound
{
    uint probe;
    float weight;               // 0: none
    bool found;
    bool waiting;               // it has no light of its own yet
    float sun;                  // whether the probe looked at last sees the sun
};

// The corner's side of the surface, in the order of the console's sums (they differ in the last bit).
uint3 probe_corner(float3 part, ProbeSearch search, bool across_first)
{
    [branch]
    if (across_first)
    {
        return grid_corner(part, search.random, search.normal);
    }
    const uint3 pick = uint3(search.random < part);
    const uint3 over = 1u - pick;
    uint3 tries[7] = { pick, uint3(over.x, pick.yz), uint3(pick.x, over.y, pick.z), uint3(pick.xy, over.z), uint3(over.xy, pick.z), uint3(over.x, pick.y, over.z), uint3(pick.x, over.yz) };
    uint3 corner = tries[0];
    [unroll]
    for (uint i = 1u; i < 7u; i += 1u)
    {
        const float3 off = float3(fsub(float(corner.x), part.x), fsub(float(corner.y), part.y), fsub(float(corner.z), part.z));
        const float front = fmad(off.z, search.normal.z, fmad(off.y, search.normal.y, lmul(off.x, search.normal.x)));
        corner = 0.0f > front ? tries[i] : corner;
    }
    return corner;
}

ProbeFound find_probe(ProbeSearch search, GridPlace place, bool across_first)
{
    ProbeFound found;
    found.probe = 0u;
    found.weight = 0.0f;
    found.waiting = false;
    found.sun = 0.0f;
    const GridCell cell = grid_cell(place);
    const float2 texel = c2(scene, 1748u);
    const float widest = lmul(lmulk(c1(scene, 1440u + place.level * 16u), 3.4641016f), rcp_(float(cell.size.x)));   // the box's cell, corner to corner
    const uint3 picked = probe_corner(cell.part, search, across_first);
    uint3 corner = picked;
    uint next = 0u;
    [loop]
    for (;;)
    {
        const uint index = grid_index(cell, corner);
        const uint word = asuint(probe_words[index].x);
        const float state = probe_states[index].x;
        found.weight = 0.0f;
        found.sun = select(0.0f < state, 1.0f, 0.0f);
        [branch]
        if ((word >> 29u & 1u) == 0u)
        {
            found.probe = word & 0x1ffffu;
            found.waiting = 1.0f > state;
            const float3 at = probe_place(place, cell, corner);
            // Does the place see the probe? The probe's picture of distances, four texels around the direction from it.
            const float3 to_probe = float3(fsub(at.x, search.seen_from.x), fsub(at.y, search.seen_from.y), fsub(at.z, search.seen_from.z));
            const float distance_sq = fmad(to_probe.z, to_probe.z, fmad(to_probe.x, to_probe.x, fmul(to_probe.y, to_probe.y)));
            const float inv = rsq_(distance_sq);
            const float distance = sqrt_(distance_sq);
            const float2 in_tile = tile_place(float3(lmul(to_probe.x, fneg(inv)), lmul(to_probe.y, fneg(inv)), fneg(lmul(to_probe.z, inv))));
            const float2 uv = float2(lmul(texel.x, fmad(4.0f, in_tile.x, fadd(4.0f, float(1u | (10u * (word & 127u)))))),
                                     lmul(texel.y, fmad(4.0f, in_tile.y, fadd(4.0f, float(1u | (10u * (word >> 7u & 1023u)))))));
            const float4 depths = abs(probe_distances.GatherRed(texel_sampler, uv));
            const float2 part = float2(fract_(fmad(in_tile.x, 4.0f, 3.5f)), fract_(fmad(in_tile.y, 4.0f, 3.5f)));
            float4 seen;
            [branch]
            if (search.by_depth)
            {
                seen = float4(hmin(depths.x, widest), hmin(depths.y, widest), hmin(depths.z, widest), hmin(depths.w, widest));
            }
            else
            {
                seen = float4(depths >= distance);
            }
            const float low = fmad(fsub(seen.z, seen.w), part.x, seen.w);
            const float high = fmad(fsub(seen.y, seen.x), part.x, seen.x);
            float open = fmad(fsub(high, low), part.y, low);
            open = search.by_depth ? select(open >= distance, 1.0f, 0.0f) : hmax(search.least, open);
            // Does the surface face it?
            const float3 toward = float3(fsub(at.x, search.faced_from.x), fsub(at.y, search.faced_from.y), fsub(at.z, search.faced_from.z));
            const float inv_toward = rsq_(fmad(toward.z, toward.z, fmad(toward.x, toward.x, fmul(toward.y, toward.y))));
            const float facing = hmax(0.0f, fmad(lmul(inv_toward, toward.z), search.normal.z, fmad(lmul(inv_toward, toward.x), search.normal.x, lmul(lmul(inv_toward, toward.y), search.normal.y))));
            // Is it in the same room?
            const uint room = select((word >> 31u) == 0u, word >> 17u & 4095u, ROOM_UNKNOWN);
            const bool same = search.room == ROOM_ANY_INSIDE ? (room != 0u && room != ROOM_UNKNOWN) : (search.room == ROOM_ANY || search.room == room);
            const float weight = same ? lmul(open, facing) : 0.0f;
            found.weight = select(0.2f > weight, lmul(lmulk(fmul(weight, weight), 24.999998f), weight), weight);
        }
        [branch]
        if (0.01f <= found.weight)
        {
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
    found.found = 0.01f < found.weight;
    found.waiting = found.waiting && found.found;
    return found;
}

// Nine numbers a colour: the light of a probe, or of a place of the map beyond the probes, over all directions, for one of them.
struct Harmonics
{
    float x, y, z, xz, yz, xy, xx_yy, zz;
};
Harmonics harmonics(float3 n)
{
    Harmonics h;
    h.x = lmulk(n.x, 1.0233277f);
    h.y = lmulk(n.y, 1.0233277f);
    h.z = lmulk(n.z, 1.0233277f);
    h.xz = lmul(lmulk(n.x, 0.8580852f), n.z);
    h.yz = lmul(lmulk(n.y, 0.8580852f), n.z);
    h.xy = lmul(lmulk(n.x, 0.8580852f), n.y);
    h.xx_yy = lmulk(fmad(n.x, n.x, fneg(lmul(n.y, n.y))), 0.4290426f);
    h.zz = fmad(fmul(n.z, n.z), 0.7431249f, -0.24770829f);
    return h;
}

// The square root of a probe's light from the side of the surface.
float3 probe_light_root(uint probe, Harmonics h, float brightness)
{
    const uint at = probe * 56u;
    const uint4 a = u4(probe_data, at);
    const uint4 b = u4(probe_data, at + 16u);
    const uint4 c = u4(probe_data, at + 32u);
    const uint2 d = u2(probe_data, at + 48u);
    const float r = fmad(f16tof32(d.x), h.zz, fmad(f16tof32(c.z), h.xy, fmad(f16tof32(c.x), h.yz, fmad(f16tof32(b.w >> 16u), h.xx_yy, fmad(f16tof32(b.z), h.xz,
                    fmad(f16tof32(b.x), h.z, fmad(f16tof32(a.z), h.y, fmad(f16tof32(a.y >> 16u), h.x, fmad(f16tof32(a.x), 0.88622755f, 0.0f)))))))));
    const float g = fmad(f16tof32(d.x >> 16u), h.zz, fmad(f16tof32(c.z >> 16u), h.xy, fmad(f16tof32(c.y >> 16u), h.xx_yy, fmad(f16tof32(c.x >> 16u), h.yz, fmad(f16tof32(b.z >> 16u), h.xz,
                    fmad(f16tof32(b.x >> 16u), h.z, fmad(f16tof32(a.w >> 16u), h.x, fmad(f16tof32(a.z >> 16u), h.y, fmad(f16tof32(a.x >> 16u), 0.88622755f, 0.0f)))))))));
    const float bl = fmad(f16tof32(d.y), h.zz, fmad(f16tof32(c.w >> 16u), h.xx_yy, fmad(f16tof32(c.w), h.xy, fmad(f16tof32(c.y), h.yz, fmad(f16tof32(b.w), h.xz,
                    fmad(f16tof32(b.y >> 16u), h.x, fmad(f16tof32(b.y), h.z, fmad(f16tof32(a.w), h.y, fmad(f16tof32(a.y), 0.88622755f, 0.0f)))))))));
    return float3(exp2_(fmul(log2_(lmul(brightness, hmax(0.0f, r))), 0.5f)), exp2_(fmul(log2_(lmul(brightness, hmax(0.0f, g))), 0.5f)), exp2_(fmul(log2_(lmul(brightness, hmax(0.0f, bl))), 0.5f)));
}

// The same from the map of the whole world, for places beyond the probes.
float3 map_light(float2 world, Harmonics h)
{
    const float3 rules = c3(scene, 1996u);
    const float2 uv = float2(fmad(rules.z, world.x, rules.x), fmad(rules.z, world.y, rules.y));
    const float4 l0 = ambient_low.SampleLevel(clamp_sampler, float3(uv, 0.0f), 0.0f);
    const float4 l1 = ambient_low.SampleLevel(clamp_sampler, float3(uv, 1.0f), 0.0f);
    const float4 l2 = ambient_low.SampleLevel(clamp_sampler, float3(uv, 2.0f), 0.0f);
    const float4 l3 = ambient_low.SampleLevel(clamp_sampler, float3(uv, 3.0f), 0.0f);
    const float4 l4 = ambient_low.SampleLevel(clamp_sampler, float3(uv, 4.0f), 0.0f);
    const float4 l5 = ambient_low.SampleLevel(clamp_sampler, float3(uv, 5.0f), 0.0f);
    const float4 l6 = ambient_low.SampleLevel(clamp_sampler, float3(uv, 6.0f), 0.0f);
    const float r = fmad(l6.x, h.zz, fmad(l5.x, h.xy, fmad(l4.x, h.yz, fmad(l3.w, h.xx_yy, fmad(l3.x, h.xz, fmad(l2.x, h.z, fmad(l1.x, h.y, fmad(0.88622755f, l0.x, lmul(l0.w, h.x)))))))));
    const float g = fmad(l6.y, h.zz, fmad(l5.y, h.xy, fmad(l4.w, h.xx_yy, fmad(l4.y, h.yz, fmad(l3.y, h.xz, fmad(l2.y, h.z, fmad(l1.w, h.x, fmad(l1.y, h.y, lmulk(l0.y, 0.88622755f)))))))));
    const float b = fmad(l6.z, h.zz, fmad(l5.w, h.xx_yy, fmad(l5.z, h.xy, fmad(l4.z, h.yz, fmad(l3.z, h.xz, fmad(l2.w, h.x, fmad(l2.z, h.z, fmad(l1.z, h.y, lmulk(l0.z, 0.88622755f)))))))));
    const float brightness = c1(exposure, 8u);
    return float3(hmax(0.0f, lmul(brightness, r)), hmax(0.0f, lmul(brightness, g)), hmax(0.0f, lmul(brightness, b)));
}

// How much of the sun a place without its own shadow sees, by the probe found, or beyond the probes by how open the sky is.
float probe_sun(ProbeFound found, GridPlace place, float ceiling, bool known_room, float beyond)
{
    [branch]
    if (found.waiting)
    {
        return found.sun;
    }
    return 1.0f < place.edge ? fmul(fmul(ceiling, select(known_room, 1.0f, 0.0f)), beyond) : 0.0f;
}

#endif
