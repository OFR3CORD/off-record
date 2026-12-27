// 2fe078146e7045ff, compute: CS_Primary_Shade. The light that comes along the rays of the light probes ("global illumination"):
// the rays were traced before, and here what each has met is lit, together with the air and the water between the probe and it.
//
// Written from the console listing. A group is 32 rays of one probe, a thread a ray, one wave of 32 lanes. A thread:
//   - finds its probe, its direction and the ray's record: six bytes, a surface or a light (primary_shade_ray.hlsli);
//   - lights what the ray has met: by the light that the probes around it already have, either as it is (surfaces marked so) or as
//     the indirect light of a surface that also gets the sun with its shadows, the lamps of its cell with theirs, the lamps of the
//     wide cells and the night's glow (primary_shade_probes.hlsli, primary_shade_surface.hlsli, primary_shade_lamps.hlsli);
//     or, for a ray that has met nothing, by the ground from above, the sky and the sea beyond the land;
//   - adds what the air and the water on the way scatter, and takes what they swallow (primary_shade_air.hlsli, primary_shade_water.hlsli);
//   - stores the light, in 9 bits a colour with one exponent or as it is, and counts what makes the probe worth more rays.
// Threads exchange two things: the lamps' moving pictures take their level from lanes 0 to 2 of each four, and the fog volumes'
// cells are put together.
//
// What it does differently from the translation makes no float another way:
//   - the translation has the march through the air and the water three times, once behind each kind of hit (its console code was
//     made so); here each stands once, after the light is known, and a thread runs through it once;
//   - the lamps are walked by each thread over its own cell's bits. The console walks the bits of all its lanes together, and a
//     lane skips what is not its own. (The fog volumes are walked together here too, by the threads of one kind of hit: there
//     no lane skips any);
//   - constants are read once, before the loops; a probe's light is read only for the corner that is taken (the translation reads
//     it for each it tries); a lamp's planes, pictures and corners only where they are needed;
//   - the light of the mirrored direction, which the translation reads and gives the weight 0 (a roughness of 0.04, fixed), is not
//     read, and the group-shared stores, which nobody reads, are gone.
//
// Compared on two recorded moments of a frame by day, in both forms: every word of the target and of the counters is the
// translation's. What those do not reach (rays that miss, the sun's cascades, water over the probes, lamps of all shapes with
// pictures and shadows, the wide cells) was compared off the card: the DXIL of both programs evaluated thread by thread over the
// recorded buffers with changed records and constants and with made-up textures, 469,336 rays in 24 variations, the colours as
// whole floats: no difference. That does not show what threads read of each other (the lamps' moving pictures).
// Outside the game, RTX 4080 SUPER, ms a dispatch: the translation 0.1328 and 0.0818, direct 0.0507 and 0.0377, plain 0.0674
// and 0.0419.
//
// Interface (the translation's): user data b0 space0 (dword 4 table 0, 5 table 1, 7 the first group); t252, t253 space1; seven samplers.
#include "view_heap_layout.hlsli"
#include "table_constants.hlsli"

// The constant views the translation reads through root views of their own: register, the table's root parameter, the
// entry, the end of the bytes read.
LARP_DIRECT_VIEW(128, 0, 94, 2944);     // table 0 +0xbc0: the frame's
LARP_DIRECT_VIEW(129, 1, 15, 656);      // table 1 +0x1e0: the sun's shadows
LARP_DIRECT_VIEW(130, 0, 92, 240);      // table 0 +0xb80: the sky's
LARP_DIRECT_VIEW(131, 1, 17, 536);      // table 1 +0x220: the pass's
LARP_DIRECT_VIEW(132, 0, 96, 32);       // table 0 +0xc00: the water's maps
LARP_DIRECT_VIEW(133, 1, 16, 208);      // table 1 +0x200: the camera's

#include "primary_shade_views.hlsli"
#include "primary_shade_common.hlsli"
#include "primary_shade_air.hlsli"
#include "primary_shade_lamps.hlsli"
#include "primary_shade_water.hlsli"
#include "primary_shade_probes.hlsli"
#include "primary_shade_surface.hlsli"
#include "primary_shade_ray.hlsli"

[WaveSize(32)]
[numthreads(32, 1, 1)]
void main(uint3 group : SV_GroupID)
{
    open_views();

    // ---- The ray. A group is one probe: 8 x 4 of the directions of its square, which is `square` a side. The list names the
    // probe (its place of the grid, its tile), and the group does 32 of its rays.
    const uint lane = WaveGetLaneIndex();               // one wave a group, the console's 32 lanes: the lamps' pictures go by it
    const uint square = u1(scene, 1416u);
    const uint number = group.x + ud[1].w;
    const uint groups = square * square / 32u;          // a probe
    const uint2 entry = asuint(probe_list[min(number / groups, ELEMENT_INDEX_MAX)].xy);
    const uint level = entry.x >> 29u;
    const uint place_of = entry.x & 0xfffffffu;
    const uint tile = entry.y;
    const uint part = number % groups;
    const uint2 texel = uint2(part % (square / 8u) * 8u + lane % 8u, part / (square / 8u) * 4u + lane / 8u);
    const uint probe_room = asuint(probe_rooms[min(level * u1(pass_view, 16u) + place_of, ELEMENT_INDEX_MAX)].x) >> 17u & 4095u;

    const float3 from = probe_from(level, place_of, 1040u);
    const float3 camera_place = c3(camera, 192u);
    const float3 dir = texel_direction(from, camera_place, square, texel);
    const RayRecord r = read_record(square, tile, texel);
    const float3 brought = shade_ray(from, camera_place, dir, probe_room, tile, r, lane);

    // ---- Out: in the stores' brightness, as it is or packed into 9 bits a colour with one exponent.
    const float3 light = scaled(c1(exposure, 12u), brought);
    const uint2 at = texel + square * uint2(tile & 127u, tile >> 7u);
    const bool packed = u1(pass_view, 312u) != 0u;
    float4 stored = float4(light, 0.0f);
    [branch]
    if (packed)
    {
        const float3 held = float3(hmin(hmax(light.x, 0.0f), 65408.0f), hmin(hmax(light.y, 0.0f), 65408.0f), hmin(hmax(light.z, 0.0f), 65408.0f));
        const uint shift = asuint(hmax(hmax(hmax(0.000015258789f, held.x), held.y), held.z)) + 0x7804000u & 0x7f800000u;
        stored = asfloat(asuint(fadd(asfloat(shift), held.z)) << 18u | (shift << 4u) + 0x10000000u | asuint(fadd(asfloat(shift), held.y)) << 9u | (asuint(fadd(asfloat(shift), held.x)) & 511u));
    }
    RWTexture2D<float4> rw_light = ResourceDescriptorHeap[table_slot(ud[1].y, packed ? 0x1c0u : 0x1a0u)];
    rw_light[at] = stored;

    // ---- What makes the probe worth more rays: hits in another room, bright records.
    [branch]
    if (r.usable)
    {
        const float now = exposure_now.Load(int3(0, 0, 0)).x;
        const float bright = fmad(0.0721f, lmul(now, r.emitted.z), fmad(0.2125f, lmul(now, r.emitted.x), lmulk(lmul(now, r.emitted.y), 0.7154f)));
        const uint worth = (probe_room != r.room ? 1u : 0u) + (r.counted ? 1u : 0u) + (0.25f < bright ? 1u : 0u);
        [branch]
        if (worth != 0u)
        {
            const uint word = table_word(ud[1].y, 0x180u);
            RWByteAddressBuffer rw_worth = ResourceDescriptorHeap[raw_rw_view_slot(word)];
            rw_worth.InterlockedAdd(raw_at(raw_view_base(word), tile * 4u), worth);
        }
    }
}
