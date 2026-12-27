#ifndef PRIMARY_SHADE_COMMON_INCLUDED
#define PRIMARY_SHADE_COMMON_INCLUDED

// A ray of the probe and what it met.
struct ProbeRay
{
    float3 from;                // the probe's place
    float3 dir;
    float3 place;               // the hit's
    float3 camera_place;
    float reach;                // to the hit; for a ray that met nothing twice the far distance
    float to_water;             // along the ray, to the water's plane
    float ceiling;              // how open the sky is over the hit: what of the air and the water counts
    uint flags;                 // the pass's switches
    bool under_water;           // the probe is
    bool crosses;               // the hit is on the other side of the plane, below it
    bool missed;
    uint kind;                  // of hit: 0 a surface, 1 by the probes around it, 2 none. The console has a march for each
};

// The console's cube coordinates (v_cubema, v_cubesc, v_cubetc, v_cubeid and the scaling after them), as a direction again: the
// translation samples a cube so, and the rounding on the way decides the last bits of the sample.
float3 cube_direction(float3 d)
{
    const bool along_z = and(abs(d.z) >= abs(d.x), abs(d.z) >= abs(d.y));
    const bool along_y = abs(d.y) >= abs(d.x);
    const float inv = rcp_(abs(fmul(select(along_z, d.z, select(along_y, d.y, d.x)), 2.0f)));
    const float side = select(along_z, select(d.z < 0.0f, fneg(d.x), d.x), select(along_y, d.x, select(d.x < 0.0f, d.z, fneg(d.z))));
    const float up = select(along_z, fneg(d.y), select(along_y, select(d.y < 0.0f, fneg(d.z), d.z), fneg(d.y)));
    const float s = fsub(fmul(fadd(fmul(side, inv), 1.5f), 2.0f), 3.0f);
    const float t = fsub(fmul(fadd(fmul(up, inv), 1.5f), 2.0f), 3.0f);
    const float3 on_z = select(d.z < 0.0f, float3(fneg(s), fneg(t), -1.0f), float3(s, fneg(t), 1.0f));
    const float3 on_y = select(d.y < 0.0f, float3(s, -1.0f, fneg(t)), float3(s, 1.0f, t));
    const float3 on_x = select(d.x < 0.0f, float3(-1.0f, fneg(t), s), float3(1.0f, fneg(t), fneg(s)));
    return select(along_z, on_z, select(along_y, on_y, on_x));
}

// What the clouds and the far hills let through of the sun, by a map over the whole world (its levels hold a depth, a slope and
// a floor). Off the map, and toward its edge, `beyond` holds.
float sun_seen(float3 world, float added, float beyond)
{
    const float4 row_x = c4(shadow_view, 528u);
    const float4 row_y = c4(shadow_view, 544u);
    const float4 row_z = c4(shadow_view, 560u);
    const float u = fadd(row_x.w, fmad(row_x.z, world.z, fmad(row_x.y, world.y, lmul(row_x.x, world.x))));
    const float v = fadd(row_y.w, fmad(row_y.z, world.z, fmad(row_y.y, world.y, lmul(row_y.x, world.x))));
    const float depth = fadd(row_z.w, fmad(row_z.z, world.z, fmad(row_z.y, world.y, lmul(row_z.x, world.x))));
    const float off_u = abs(fmad(u, 2.0f, -1.0f));
    const float off_v = abs(fmad(v, 2.0f, -1.0f));
    float edge = 1.0f;
    float3 map = 0.0f;
    [branch]
    if (!(off_u > 1.0f || off_v > 1.0f))
    {
        map = sun_wide.SampleLevel(clamp_sampler, float2(u, v), 1.0f).xyz;
        edge = clamp01(fmul(10.0f, fadd(-0.9f, hmax(off_u, off_v))));
    }
    const float lit = clamp01(fadd(exp2_(fmul(-1.442695f, hmin(map.z, hmax(0.0f, fmad(map.y, depth, fneg(map.x)))))), added));
    return fmad(fsub(beyond, lit), edge, lit);
}

// ---- The probes around the camera: boxes in boxes, each a grid of n.x * n.x * n.y places, twice as wide from one to the next.
struct GridPlace
{
    float3 at;                  // in the box: -1 to 1
    uint level;
    float edge;                 // in the last box: how far out, 1 at its side; else 0
};
// `inside_only`: a place that is no number goes to the last box; else it stays in the first. The console asks both ways, by the caller.
GridPlace grid_place(float3 world, bool inside_only)
{
    const uint last = u1(scene, 1840u) - 1u;
    GridPlace place;
    place.level = 0u;
    [loop]
    for (;;)
    {
        const float4 box = c4(scene, 1588u + place.level * 16u);
        const float tall = c1(scene, 1680u + place.level * 16u);
        place.at = float3(fmad(box.w, world.x, box.x), fmad(box.w, world.y, box.y), fmad(tall, world.z, box.z));
        [branch]
        if ((inside_only ? all(abs(place.at) < 1.0f) : !any(abs(place.at) >= 1.0f)) || last <= place.level)
        {
            break;
        }
        place.level += 1u;
    }
    place.edge = select(last == place.level, hmax(hmax(abs(place.at.x), abs(place.at.y)), abs(place.at.z)), 0.0f);
    return place;
}

// The eight places around a point of a box: the lowest, how far to the next, and the box's size.
struct GridCell
{
    int3 low;
    float3 part;
    uint3 size;
    uint first;                 // of the box, in the buffers
};
GridCell grid_cell(GridPlace place)
{
    GridCell cell;
    cell.size = u2(scene, 1420u).xxy;
    const float across = float(cell.size.x);
    const float3 at = float3(hmax(0.0f, fmad(across, fmad(place.at.x, 0.5f, 0.5f), -0.5f)), hmax(0.0f, fmad(across, fmad(place.at.y, 0.5f, 0.5f), -0.5f)),
                             hmax(0.0f, fmad(float(cell.size.z), fmad(place.at.z, 0.5f, 0.5f), -0.5f)));
    cell.low = int3(int(floor_(at.x)), int(floor_(at.y)), int(floor_(at.z)));
    cell.part = float3(fract_(at.x), fract_(at.y), fract_(at.z));
    cell.first = cell.size.x * cell.size.x * cell.size.z * place.level;
    return cell;
}
uint grid_index(GridCell cell, uint3 corner)
{
    const uint3 at = uint3(clamp(cell.low + int3(corner), 0, int3(cell.size - 1u)));
    return min((at.x * cell.size.x + at.y) * cell.size.z + at.z + cell.first, ELEMENT_INDEX_MAX);
}

// One corner of the eight, picked by three random numbers so that on average the eight are blended, and then moved until it lies
// in front of the surface: first over one axis, then over two.
float corner_front(float3 corner, float3 part, float3 normal)
{
    return fmad(fsub(corner.z, part.z), normal.z, fmad(fsub(corner.x, part.x), normal.x, lmul(fsub(corner.y, part.y), normal.y)));
}
uint3 grid_corner(float3 part, float3 random, float3 normal)
{
    const uint3 pick = uint3(random < part);
    const uint3 over = 1u - pick;
    uint3 corner = pick;
    corner = 0.0f > corner_front(float3(corner), part, normal) ? uint3(over.x, pick.yz) : corner;
    corner = 0.0f > corner_front(float3(corner), part, normal) ? uint3(pick.x, over.y, pick.z) : corner;
    corner = 0.0f > corner_front(float3(corner), part, normal) ? uint3(pick.xy, over.z) : corner;
    corner = 0.0f > corner_front(float3(corner), part, normal) ? uint3(over.xy, pick.z) : corner;
    corner = 0.0f > corner_front(float3(corner), part, normal) ? uint3(over.x, pick.y, over.z) : corner;
    corner = 0.0f > corner_front(float3(corner), part, normal) ? uint3(pick.x, over.yz) : corner;
    return corner;
}

// Three random numbers from the bits of three others (a hash in 24-bit products).
uint mul24(uint a, uint b) { return (a & 0xffffffu) * (b & 0xffffffu); }
float3 random3(uint3 seed)
{
    uint3 h = uint3(mul24(seed.x, 0xc083c5u), mul24(seed.y, 0xc083c5u), mul24(seed.z, 0xc083c5u)) + 0x3c6ef35fu;
    h.x += mul24(h.y, h.z);
    h.y += mul24(h.x, h.z);
    h.z += mul24(h.x, h.y);
    h ^= h >> 12u;
    h.x += mul24(h.y, h.z);
    h.y += mul24(h.x, h.z);
    h.z += mul24(h.x, h.y);
    return float3(fmul(5.9604645e-08f, float(h.x & 0xffffffu)), fmul(5.9604645e-08f, float(h.y & 0xffffffu)), fmul(5.9604645e-08f, float(h.z & 0xffffffu)));
}

// The size of x with the sign of s (a zero counts as positive).
float with_sign_of(float s, float x) { return select(0.0f > s, fneg(abs(x)), abs(x)); }

// How far a ray is moved from the middle of its texel, less a half to a half: the same hash over four numbers.
float2 ray_offset(uint3 place, uint texel)
{
    uint4 h = uint4(mul24(place.x, 0xc083c5u), mul24(place.y, 0xc083c5u), mul24(place.z, 0xc083c5u), mul24(texel, 0xc083c5u)) + 0x3c6ef35fu;
    h.x += mul24(h.y, h.w);
    h.y += mul24(h.z, h.x);
    h.z += mul24(h.x, h.y);
    h.w += mul24(h.y, h.z);
    h ^= h >> 12u;
    h.x += mul24(h.y, h.w);
    h.y += mul24(h.z, h.x);
    return float2(fmad(5.9604645e-08f, float(h.x & 0xffffffu), -0.5f), fmad(5.9604645e-08f, float(h.y & 0xffffffu), -0.5f));
}

// A place of a square, -1 to 1, as a direction (equal areas; tile_place is its other way round).
float3 ray_direction(float2 at)
{
    const float up = fsub(fsub(1.0f, abs(at.x)), abs(at.y));
    const float r = fsub(1.0f, abs(up));
    const float eighth = select(or(0.0f < r, 0.0f > r), lmulk(fmad(fsub(abs(at.y), abs(at.x)), rcp_(r), 1.0f), 0.7853982f), 0.0f);
    const float turns = fmad(eighth, 0.15915494f, fneg(trunc_(lmulk(eighth, 0.15915494f))));
    const float across = lmul(sqrt_(fmad(fneg(r), r, 2.0f)), r);
    const float z = fmad(fneg(r), r, 1.0f);
    return float3(lmul(with_sign_of(at.x, cos_turns(turns)), across), lmul(with_sign_of(at.y, sin_turns(turns)), across), with_sign_of(up, z));
}

// A direction as a place of the square of a probe's tile, -1 to 1 (equal areas; the arc tangent is a polynomial).
float with_sign(float x, float sign_of) { return asfloat(asuint(x) ^ (asuint(sign_of) & 0x80000000u)); }
float2 tile_place(float3 d)
{
    const float ax = abs(d.x);
    const float ay = abs(d.y);
    const float slope = lmul(hmin(ax, ay), rcp_(fadd(5.421011e-20f, hmax(ax, ay))));
    const float arc = fmad(fmad(fmad(fmad(fmad(slope, -0.025139097f, 0.041903883f), slope, 0.08817707f), slope, -0.24733374f), slope, 0.0061572017f), slope, 0.63622653f);
    const float angle = select(ax < ay, fmad(fneg(arc), slope, 0.99999595f), fmad(arc, slope, 4.0675855e-06f));
    const float radius = sqrt_(fsub(1.0f, abs(d.z)));
    const float inner = fmad(radius, fneg(angle), radius);
    const bool below = 0.0f > d.z;
    return float2(with_sign(select(below, fmad(fneg(angle), radius, 1.0f), inner), d.x), with_sign(select(below, fsub(1.0f, inner), lmul(angle, radius)), d.y));
}

// A place in a tile of the probes' pictures: 8 texels and a border of one, 128 tiles a row.
float2 tile_uv(uint probe, float2 at)
{
    const float2 texel = c2(scene, 1748u);
    return float2(lmul(texel.x, fadd(fmad(at.x, 4.0f, 4.0f), float(1u | (10u * (probe & 127u))))),
                  lmul(texel.y, fadd(fmad(at.y, 4.0f, 4.0f), float(1u | (10u * (probe >> 7u))))));
}

// What a probe has gathered in all: three halves.
float3 probe_sum(uint probe, float brightness)
{
    const uint2 halves = u2(probe_data, probe * 56u);
    return float3(lmul(brightness, fmad(f16tof32(halves.x), 0.88622755f, 0.0f)), lmul(brightness, fmad(f16tof32(halves.x >> 16u), 0.88622755f, 0.0f)),
                  lmul(brightness, fmad(f16tof32(halves.y), 0.88622755f, 0.0f)));
}

float3 scaled(float s, float3 v) { return float3(lmul(s, v.x), lmul(s, v.y), lmul(s, v.z)); }

// An infinity without its sign (v_cmp_class 0x204 and a select).
float inf_up(float x) { return select((asuint(x) & 0x7fffffffu) == 0x7f800000u, abs(x), x); }
float rcp_inf_up(float x) { return inf_up(rcp_(x)); }

// How open the sky is over a place (from the camera's): by a map of the roofs, over the depth of one.
float open_sky(float3 p, uint map)
{
    const float2 map_scale = c2(frame, 528u);
    const float2 map_offset = c2(frame, 544u);
    const float depth = c1(frame, 2864u);
    Texture2D<float4> roofs = ResourceDescriptorHeap[map & 0x7ffffffu];
    const float roof = roofs.SampleLevel(map_sampler, float2(fmad(map_scale.x, p.x, map_offset.x), fmad(fneg(p.y), map_scale.y, fsub(1.0f, map_offset.y))), 0.0f).x;
    return clamp01(fmul(inf_up(fmul(rcp_(depth), 2.0f)), fadd(depth, fsub(p.z, roof))));
}

// How far a place (from the camera's) lies over the haze's floor: 0 below it, 1 at its top.
float over_haze(float3 p)
{
    const float2 centre = c2(scene, 600u);
    const float3 layer = c3(frame, 992u);
    const float shell = c1(frame, 2328u);
    const float2 across = float2(fsub(p.x, centre.x), fsub(p.y, centre.y));
    const float down = fadd(shell, p.z);
    return clamp01(fmul(fsub(fsub(sqrt_(fmad(across.x, across.x, fmad(across.y, across.y, fmul(down, down)))), shell), layer.x), layer.z));
}

// The light that comes from where a ray leaves the world, at the place `p` (from the camera's; `world` and `world_length` are the
// place itself and its distance from the world's middle). Down: the ground's light by a map. Up: CS_SkyRadianceCache's square of the place (four places blended),
// and what the cache does not cover from the sky's cube.
float3 light_beyond(float3 p, float2 world, float world_length, float3 dir)
{
    const float brightness = c1(exposure, 8u);
    const float over = over_haze(p);
    [branch]
    if (0.0f > dir.z)
    {
        const float2 map_scale = c2(planet_view, 1760u);
        const float2 map_offset = c2(planet_view, 1772u);
        const float along = lmul(hmax(0.0f, p.z), rcp_(fneg(dir.z)));
        const float2 uv = float2(fmad(map_scale.x, fmad(along, dir.x, p.x), map_offset.x), fmad(map_scale.y, fmad(along, dir.y, p.y), map_offset.y));
        float3 ground = scaled(brightness, ground_light.SampleLevel(clamp_sampler, uv, 0.0f).xyz);
        [branch]
        if (0.0f < over)
        {
            const float3 face_dir = cube_direction(dir);
            const float3 cloud_light = clouds_light.SampleLevel(clamp_sampler, face_dir, 0.0f).xyz;
            const float3 cloud_left = clouds_left.SampleLevel(clamp_sampler, face_dir, 0.0f).xyz;
            ground = float3(fmad(cloud_left.x, ground.x, lmul(brightness, cloud_light.x)), fmad(cloud_left.y, ground.y, lmul(brightness, cloud_light.y)),
                            fmad(cloud_left.z, ground.z, lmul(brightness, cloud_light.z)));
        }
        return ground;
    }
    float share = select(0.0f >= over, clamp01(fmul(0.02f, fadd(-100.0f, world_length))), 0.0f);
    float3 light = 0.0f;
    [branch]
    if (0.0f < share)
    {
        const uint places = u1(frame, 2780u);           // a side of the cache's grid
        const float reach = c1(frame, 2784u);           // half its width
        const float side = float(places);
        const float limit = lmul(reach, fmad(rcp_(side), 0.5f, 1.0f));
        [branch]
        if (!(abs(world.y) > limit || abs(world.x) > limit))
        {
            const uint square = u1(frame, 2832u);       // texels a side of a place's square
            const float texels = float(square);
            const float inv_reach = rcp_(reach);
            const float2 at = float2(fmad(side, fmad(p.x, inv_reach, 1.0f), -0.5f), fmad(side, fmad(p.y, inv_reach, 1.0f), -0.5f));
            const float2 part = float2(fract_(at.x), fract_(at.y));
            const float2 rest = float2(fsub(1.0f, part.x), fsub(1.0f, part.y));
            const uint2 low = uint2(int2(at));
            const uint2 place_a = low % places;
            const uint2 place_b = (low + 1u) % places;
            const float inv_size = rcp_(float(square * places));
            const float inv_sum = rcp_(fadd(fadd(abs(dir.x), dir.z), abs(dir.y)));
            const float last = fadd(-0.5f, texels);
            const float2 in_square = float2(med3_flat(lmul(fmad(fmul(fadd(dir.y, dir.x), 0.5f), inv_sum, 0.5f), texels), 0.5f, last),
                                            med3_flat(lmul(fmad(fmul(fsub(dir.x, dir.y), 0.5f), inv_sum, 0.5f), texels), 0.5f, last));
            const float2 uv_a = float2(lmul(fmad(texels, float(int(place_a.x)), in_square.x), inv_size), lmul(fmad(texels, float(int(place_a.y)), in_square.y), inv_size));
            const float2 uv_b = float2(lmul(fmad(texels, float(int(place_b.x)), in_square.x), inv_size), lmul(fmad(texels, float(int(place_b.y)), in_square.y), inv_size));
            const float3 aa = sky_cache.SampleLevel(clamp_sampler, uv_a, 0.0f).xyz;
            const float3 ba = sky_cache.SampleLevel(clamp_sampler, float2(uv_b.x, uv_a.y), 0.0f).xyz;
            const float3 ab = sky_cache.SampleLevel(clamp_sampler, float2(uv_a.x, uv_b.y), 0.0f).xyz;
            const float3 bb = sky_cache.SampleLevel(clamp_sampler, uv_b, 0.0f).xyz;
            const float w_aa = lmul(rest.y, rest.x);
            const float w_ba = lmul(rest.y, part.x);
            const float w_ab = lmul(rest.x, part.y);
            const float w_bb = lmul(part.y, part.x);
            const float3 blended = float3(fmad(bb.x, w_bb, fmad(ab.x, w_ab, fmad(ba.x, w_ba, lmul(aa.x, w_aa)))),
                                          fmad(bb.y, w_bb, fmad(ab.y, w_ab, fmad(ba.y, w_ba, lmul(aa.y, w_aa)))),
                                          fmad(bb.z, w_bb, fmad(ab.z, w_ab, fmad(ba.z, w_ba, lmul(aa.z, w_aa)))));
            light = scaled(share, scaled(brightness, blended));
        }
    }
    share = select(all(0.0f == light), 0.0f, share);
    [branch]
    if (1.0f > share)
    {
        const float3 cube = sky_cube.SampleLevel(clamp_sampler, cube_direction(dir), 0.0f).xyz;
        const float rest = fsub(1.0f, share);
        light = float3(fmad(brightness, lmul(cube.x, rest), light.x), fmad(brightness, lmul(cube.y, rest), light.y), fmad(brightness, lmul(cube.z, rest), light.z));
    }
    // Darker near the world's middle.
    const float2 near_by = c2(scene, 1820u);
    const float far_share = fmad(clamp01(fmul(rcp_inf_up(near_by.y), world_length)), fsub(1.0f, near_by.x), near_by.x);
    return scaled(c1(scene, 1832u), scaled(far_share, light));
}

#endif
