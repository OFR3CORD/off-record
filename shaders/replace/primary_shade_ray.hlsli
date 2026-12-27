#ifndef PRIMARY_SHADE_RAY_INCLUDED
#define PRIMARY_SHADE_RAY_INCLUDED

// A probe's ray: its direction, its record, and the light that it brings.

// A probe's place: the middle of its cell of the grid that the rays start from. `centres` is where the levels' middles are read.
float3 probe_from(uint level, uint place_of, uint centres)
{
    const uint2 grid = u2(scene, 1032u);                // the grid's size across and up
    const float inv_across = rcp_(float(grid.x));
    const float3 centre = c3(scene, centres + level * 16u);
    const float wide = c1(scene, 1052u + level * 16u);
    const float tall = c1(scene, 1132u + level * 16u);
    return float3(fmad(wide, fmad(fmul(inv_across, fadd(0.5f, float(place_of / (grid.x * grid.y)))), 2.0f, -1.0f), centre.x),
                  fmad(wide, fmad(fmul(inv_across, fadd(0.5f, float(place_of / grid.y % grid.x))), 2.0f, -1.0f), centre.y),
                  fmad(tall, fmad(fmul(rcp_(float(grid.y)), fadd(0.5f, float(place_of % grid.y))), 2.0f, -1.0f), centre.z));
}

// The direction of a texel of the probe's square, moved a little within the texel by a number that hangs on the probe's place and
// the texel.
float3 texel_direction(float3 from, float3 camera_place, uint square, uint2 texel)
{
    const float2 moved = ray_offset(uint3(asuint(floor_(fsub(fadd(-0.25f, from.x), camera_place.x))), asuint(floor_(fsub(fadd(-0.25f, from.y), camera_place.y))),
                                          asuint(floor_(fsub(fadd(-0.25f, from.z), camera_place.z)))), square * texel.x + texel.y);
    const float move = c1(pass_view, 8u);
    const float inv_square = rcp_(float(square));
    return ray_direction(float2(fmad(lmul(fmad(move, moved.x, fadd(0.5f, float(texel.x))), inv_square), 2.0f, -1.0f),
                                fmad(lmul(fmad(move, moved.y, fadd(0.5f, float(texel.y))), inv_square), 2.0f, -1.0f)));
}

// Six bytes a ray: a light, or a surface with its colour, its normal and its room; and the ray's length in a picture of its own.
struct RayRecord
{
    float way;                  // to the hit
    uint room;
    bool in_room;               // a known one
    float3 emitted;             // the light of a record without a surface
    float3 albedo;
    float3 normal;
    float thinness;             // how much light comes through the surface
    bool by_probes;             // the light of the probes around the hit stands for the hit's own
    bool any_room;              // the light from behind a thin surface may come from any room
    bool wet_hint;              // the hit counts as under the water though the probe is not
    bool counted;               // a hit that asks for more rays
    bool usable;
};
RayRecord read_record(uint square, uint tile, uint2 texel)
{
    RayRecord r;
    const uint record = (square * square * tile + texel.x + square * texel.y) * 6u;
    const uint byte_0 = asuint(ray_records[min(record, ELEMENT_INDEX_MAX)].x);
    const uint low_bytes = asuint(ray_records[min(record + 1u, ELEMENT_INDEX_MAX)].x) << 8u | byte_0;
    const uint more_bytes = asuint(ray_records[min(record + 2u, ELEMENT_INDEX_MAX)].x) << 16u | low_bytes;
    const uint all_bytes = asuint(ray_records[min(record + 3u, ELEMENT_INDEX_MAX)].x) << 24u | more_bytes;
    const uint byte_4 = asuint(ray_records[min(record + 4u, ELEMENT_INDEX_MAX)].x);
    const uint byte_5 = asuint(ray_records[min(record + 5u, ELEMENT_INDEX_MAX)].x);
    const uint row = square + 2u;
    r.way = hmax(0.0f, ray_distances.Load(int3(texel.x + row * (tile & 127u) + 1u, texel.y + row * (tile >> 7u) + 1u, 0)).x);
    r.room = (byte_5 << 6u & 0x1fc0u) | (byte_4 & 63u);
    r.in_room = r.room != 0u && r.room != ROOM_UNKNOWN;
    r.wet_hint = (byte_4 >> 6u & 1u) != 0u;
    r.counted = (byte_5 >> 7u & 1u) != 0u;
    r.emitted = 0.0f;
    r.albedo = 0.0f;
    r.normal = 0.0f;
    r.thinness = 0.0f;
    r.by_probes = false;
    r.any_room = false;
    [branch]
    if ((byte_0 & 1u) == 0u)
    {
        const float2 folded = float2(fmad(0.06451613f, float(low_bytes >> 11u & 31u), -1.0f), fmad(0.06451613f, float(low_bytes >> 6u & 31u), -1.0f));
        const float up = fsub(fsub(1.0f, abs(folded.x)), abs(folded.y));
        const float under = clamp01(hmax(fneg(up), fneg(up)));
        const float2 across = float2(fadd(select(0.0f <= folded.x, fneg(under), under), folded.x), fadd(select(0.0f <= folded.y, fneg(under), under), folded.y));
        const float inv = rsq_(fmad(up, up, fmad(across.x, across.x, fmul(across.y, across.y))));
        r.normal = float3(lmul(across.x, inv), lmul(across.y, inv), lmul(inv, up));
        r.albedo = float3(fmul(0.032258064f, float(more_bytes >> 16u & 31u)), fmul(0.032258064f, float(all_bytes >> 21u & 31u)), fmul(0.032258064f, float(all_bytes >> 26u & 31u)));
        r.thinness = fmul(0.14285715f, float(byte_0 >> 3u & 7u));
        r.any_room = (byte_0 >> 1u & 1u) != 0u;
        r.by_probes = (byte_0 >> 2u & 1u) != 0u && !r.in_room;
        r.usable = (all_bytes >> 31u) != 0u;
    }
    else
    {
        const float brightness = c1(exposure, 8u);
        const float scale = c1(scene, 1828u);
        r.emitted = float3(lmul(scale, fmad(brightness, f16tof32(all_bytes >> 17u & 0x7fe0u), 0.0f)), lmul(scale, fmad(brightness, f16tof32(more_bytes >> 7u & 0x7fe0u), 0.0f)),
                         lmul(scale, fmad(brightness, f16tof32(low_bytes << 3u & 0x7fe0u), 0.0f)));
        r.usable = any(or(0.0f < r.emitted, 0.0f > r.emitted));
    }
    return r;
}

// The light of the ray, before the stores' brightness; none for a record that is not usable.
float3 shade_ray(float3 from, float3 camera_place, float3 dir, uint probe_room, uint tile, RayRecord r, uint lane)
{
    [branch]
    if (!r.usable)
    {
        return 0.0f;
    }
    const float3 from_camera = float3(fsub(from.x, camera_place.x), fsub(from.y, camera_place.y), fsub(from.z, camera_place.z));
    // The water's plane over or under the probe.
    float water_level = f16tof32(water_levels[min(tile, ELEMENT_INDEX_MAX)].x & 0xffffu);
    [branch]
    if (!or(-1000.0f < water_level, -1000.0f > water_level))
    {
        water_level = c1(pass_view, 316u);
    }
    const bool has_water = or(-1000.0f < water_level, -1000.0f > water_level);
    const uint roof_map = u1(scene, 2028u);

    ProbeRay ray;
    ray.from = from;
    ray.dir = dir;
    ray.camera_place = camera_place;
    ray.flags = u1(pass_view, 84u);
    ray.under_water = has_water && from_camera.z < water_level;
    const float way = r.way;
    ray.missed = !(10000.0f > way);
    ray.kind = ray.missed ? 2u : r.by_probes ? 1u : 0u;
    const float inv_down = select(or(0.0f < dir.z, 0.0f > dir.z), rcp_(dir.z), 0.0f);
    float3 light = 0.0f;
    float sky_open = 1.0f;
    [branch]
    if (!ray.missed)
    {
        // ==== The ray met something.
        ray.reach = way;
        ray.place = float3(fmad(way, dir.x, from.x), fmad(way, dir.y, from.y), fmad(way, dir.z, from.z));
        const float3 place_camera = float3(fsub(ray.place.x, camera_place.x), fsub(ray.place.y, camera_place.y), fsub(ray.place.z, camera_place.z));
        const bool wet = has_water && (ray.under_water || r.wet_hint);
        const float depth = select(wet, hmax(0.0f, fsub(water_level, place_camera.z)), 0.0f);
        ray.crosses = 0.0f < depth;
        ray.to_water = hmax(0.0001f, fmul(fsub(water_level, from_camera.z), inv_down));
        ray.ceiling = 1.0f;
        [branch]
        if (roof_map != 0u && !(r.by_probes ? ray.crosses : ray.under_water))
        {
            ray.ceiling = open_sky(place_camera, roof_map);
        }
        [branch]
        if (r.by_probes)
        {
            // The probes around the hit have its light: what they send back along the ray, brighter than its colour by a share.
            const float off = c1(scene, 1000u);
            ProbeSearch search;
            search.seen_from = float3(fmad(off, dir.x, ray.place.x), fmad(off, dir.y, ray.place.y), fmad(off, dir.z, ray.place.z));
            search.faced_from = ray.place;
            search.normal = dir;
            search.random = 0.0f;
            search.room = r.room;
            search.least = 0.0f;
            search.by_depth = false;
            const GridPlace place = grid_place(search.seen_from, false);
            [branch]
            if (1.0f > place.edge)
            {
                search.random = random3(asuint(dir));
                const ProbeFound found = find_probe(search, place, true);
                [branch]
                if (found.found)
                {
                    const float3 seen = scaled(c1(exposure, 8u), probe_colours.SampleLevel(texel_sampler, tile_uv(found.probe, tile_place(dir)), 0.0f).xyz);
                    const float share = c1(pass_view, 36u);
                    light = float3(lmul(seen.x, fmad(share, fsub(1.0f, r.albedo.x), r.albedo.x)), lmul(seen.y, fmad(share, fsub(1.0f, r.albedo.y), r.albedo.y)),
                                   lmul(seen.z, fadd(mul_legacy_left(share, fsub(1.0f, r.albedo.z)), r.albedo.z)));
                }
            }
        }
        else
        {
            Surface s;
            s.place = ray.place;
            s.from_camera = place_camera;
            s.camera_place = camera_place;
            s.normal = r.normal;
            s.room = r.room;
            s.in_room = r.in_room;
            s.depth = depth;
            s.ceiling = ray.ceiling;
            s.reach = way;
            s.under_water = ray.under_water;
            s.flags = ray.flags;
            s.any_room_behind = r.any_room;
            s.size = 0.0f;
            [branch]
            if ((ray.flags & 0x100000u) != 0u)
            {
                s.size = hmax(c1(pass_view, 532u), lmul(c1(pass_view, 100u), way));
            }
            s.thin = 0.0f;
            s.back_share = 0.0f;
            s.front_share = 1.0f;
            [branch]
            if (0.0f < r.thinness)
            {
                s.thin = clamp01(hmax(r.thinness, r.thinness));
                const float fifth = fmul(0.2f, s.thin);
                const float twice_thin = clamp01(fadd(s.thin, s.thin));
                const float e = exp2_(fmul(rcp_(hmax(0.0001f, fifth)), fmad(fmul(twice_thin, twice_thin), 0.09137069f, -0.09617967f)));
                s.back_share = select(0.0f < fifth, fmul(fmul(0.25f, e), fmad(e, e, 3.0f)), 0.0f);
                s.front_share = fmad(-0.6f, twice_thin, 1.0f);
                s.size = hmax(s.size, lmulk(way, 0.5f));
            }
            const float cell_way = c1(pass_view, 48u);  // lamps closer to the probe than half of this do not count
            s.near_by = clamp01(fadd(lmul(fneg(inf_up(fmul(rcp_(cell_way), 2.0f))), fmad(-0.5f, cell_way, way)), 1.0f));

            const Indirect around = probes_light(s, dir);
            float3 direct = around.light;
            [branch]
            if ((ray.flags & 1u) != 0u)
            {
                const LampCell cell = lamp_cell(s.place);
                const float strength = lmul(c1(scene, 1788u), s.near_by);
                const bool any_lamps = cell.any && (ray.flags & 2u) != 0u && 0.0f < strength;
                float3 water = 0.0f;
                [branch]
                if (0.0f < depth || any_lamps)
                {
                    water = water_thickness(place_camera);
                }
                float3 lit = sun_light(s, around, water, cell.sun || !r.in_room);
                [branch]
                if (any_lamps)
                {
                    lit = lamps_light(s, cell, water, strength, lit);
                }
                direct = float3(fadd(lit.x, direct.x), fadd(lit.y, direct.y), fadd(lit.z, direct.z));
                [branch]
                if ((ray.flags & 2u) != 0u && (u1(planet_view, 1804u) & 16u) != 0u && !r.in_room)
                {
                    const float3 far_lamp = cell_lamp_light(s, strength, lane);
                    direct = float3(fadd(far_lamp.x, direct.x), fadd(far_lamp.y, direct.y), fadd(far_lamp.z, direct.z));
                }
            }
            direct = night_light(s, around.kept, direct);
            light = float3(fmad(direct.x, r.albedo.x, around.gloss.x), fmad(direct.y, r.albedo.y, around.gloss.y), fmad(direct.z, r.albedo.z, around.gloss.z));
        }
    }
    else
    {
        // ==== The ray met nothing: what lies beyond the world.
        ray.reach = fadd(c1(frame, 2332u), c1(frame, 2332u));
        ray.place = 0.0f;
        ray.crosses = 0.0f > dir.z;
        ray.to_water = hmax(0.0001f, fmul(fsub(fadd(camera_place.z, water_level), from.z), inv_down));
        ray.ceiling = 1.0f;
        [branch]
        if (roof_map != 0u && !ray.under_water)
        {
            sky_open = open_sky(from_camera, roof_map);
        }
        light = light_beyond(from_camera, from.xy, sqrt_(fmad(from.z, from.z, fmad(from.y, from.y, fmul(from.x, from.x)))), dir);
    }

    // ---- The air and the water between the probe and there.
    [branch]
    if ((ray.flags & 0x400020u) != 0u)
    {
        float3 air, air_left, water, water_left;
        air_between(ray, air, air_left);
        water_between(ray, water_level, water, water_left);
        float3 between = ray.under_water
            ? float3(fmad(water_left.x, air.x, water.x), fmad(water_left.y, air.y, water.y), fmad(water_left.z, air.z, water.z))
            : float3(fmad(water.x, air_left.x, air.x), fmad(water.y, air_left.y, air.y), fmad(water.z, air_left.z, air.z));
        [branch]
        if (!ray.missed)
        {
            light = float3(fmad(lmul(air_left.x, light.x), water_left.x, between.x), fmad(lmul(air_left.y, light.y), water_left.y, between.y),
                           fmad(lmul(air_left.z, light.z), water_left.z, between.z));
        }
        else
        {
            float3 left = float3(lmul(water_left.x, air_left.x), lmul(water_left.y, air_left.y), lmul(water_left.z, air_left.z));
            [branch]
            if (0.0f > dir.z && 0.0f < over_haze(from_camera))
            {
                const float brightness = c1(exposure, 8u);
                const float3 face_dir = cube_direction(dir);
                const float3 cloud_light = clouds_light.SampleLevel(clamp_sampler, face_dir, 0.0f).xyz;
                const float3 cloud_left = clouds_left.SampleLevel(clamp_sampler, face_dir, 0.0f).xyz;
                between = float3(fmad(cloud_left.x, between.x, lmul(brightness, cloud_light.x)), fmad(cloud_left.y, between.y, lmul(brightness, cloud_light.y)),
                                 fmad(cloud_left.z, between.z, lmul(brightness, cloud_light.z)));
                left = float3(lmul(cloud_left.x, left.x), lmul(cloud_left.y, left.y), lmul(cloud_left.z, left.z));
            }
            light = float3(fmad(left.x, light.x, between.x), fmad(left.y, light.y, between.y), fmad(left.z, light.z, between.z));
        }
    }

    // ---- A probe in a room sees the outside through the room's tint.
    const float3 room_tint = c3(room_view, 328u);
    [branch]
    if (!ray.missed)
    {
        [branch]
        if (!r.by_probes && probe_room != 0u)
        {
            const float outside = fsub(1.0f, select(r.in_room, 1.0f, 0.0f));
            light = float3(lmul(fmad(fadd(room_tint.x, -1.0f), outside, 1.0f), light.x), lmul(fmad(fadd(room_tint.y, -1.0f), outside, 1.0f), light.y),
                           lmul(fmad(fadd(room_tint.z, -1.0f), outside, 1.0f), light.z));
        }
        [branch]
        if ((ray.flags & 64u) != 0u && any(or(0.0f < r.emitted, 0.0f > r.emitted)))
        {
            light = r.emitted;
        }
    }
    else
    {
        const float inside = select(probe_room != 0u, 1.0f, 0.0f);
        light = float3(lmul(fmad(fadd(room_tint.x, -1.0f), inside, 1.0f), light.x), lmul(fmad(fadd(room_tint.y, -1.0f), inside, 1.0f), light.y),
                       lmul(fmad(fadd(room_tint.z, -1.0f), inside, 1.0f), light.z));
        [branch]
        if (0.0f > dir.z && !ray.under_water)
        {
            // The far sea: it mirrors the sky over a place 10,000 units away, more the flatter the ray (Schlick).
            const float3 sea = light_beyond(float3(fsub(10000.0f, camera_place.x), fsub(10000.0f, camera_place.y), fsub(10000.0f, camera_place.z)), 10000.0f, 17320.508f,
                                            float3(dir.xy, fneg(dir.z)));
            const float rest = fsub(1.0f, hmin(hmax(fneg(dir.z), 0.0001f), 1.0f));
            const float rest_sq = fmul(rest, rest);
            const float mirror = fmad(fmul(fmul(rest_sq, rest_sq), rest), 0.98f, 0.02f);
            light = float3(fmad(mirror, fsub(sea.x, light.x), light.x), fmad(mirror, fsub(sea.y, light.y), light.y), fmad(mirror, fsub(sea.z, light.z), light.z));
        }
        light = float3(lmul(lmul(sky_open, r.albedo.x), light.x), lmul(lmul(sky_open, r.albedo.y), light.y), lmul(lmul(sky_open, r.albedo.z), light.z));
    }
    return light;
}

#endif
