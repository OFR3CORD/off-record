// ef05293f6107fc99, compute: the cloud shell marched along one fixed direction, for a square map (1536 x
// 1536 in the measured frames), every second pixel of a checkerboard.
//
// What the pass computes. The map's pixels lie on a plane through a centre point, spanned by two vectors of
// the pass's constants; all rays have one direction (a light's, not a camera's). The cloud shell is the
// space between two spheres about the planet's centre. For its pixel a thread
//   - finds where the ray enters the outer sphere (nothing there: the pixel is 0, 0, 0);
//   - moves the start back along the ray by a jittered length (a 64 x 64 noise tile, repeated over the map);
//   - gives up below a floor height (the pixel is: entry distance, 1, 10000);
//   - marches to the inner sphere, or to the far side of the outer one, or to the floor, or a longest
//     length, whichever comes first, in max(2, length / jitter length) equal steps. A step takes the
//     layers' density there (cloud_layers.hlsli) times an extinction colour, and multiplies the
//     transmittance by the largest of the three colours' exp(-step * extinction). The march ends when
//     the transmittance is 0.01 or less;
//   - writes x: the mean extinction (mean of the colours, mean over the steps from the first step that
//     darkened by more than 1 %) times that step's distance, y: that mean extinction, z: the last step's
//     distance times its mean extinction.
// The 8 x 8 threads of a group march the pixels of one colour of the checkerboard (x doubled, plus the row's
// parity). Each thread also writes the pixel of the other colour beside its own: the mean of its own result
// and those of its three neighbours in the group that touch that pixel (held to the group at its edges),
// which it reads from group memory after a barrier (0xaa0-0xbe0).
//
// The console code is 32-lane code with no cross-lane operation but the barrier; its scalars parked in the
// lanes of v53 (v_writelane, v_readlane) are plain constants. This file is that code, instruction for
// instruction where a float is made (console_float.hlsli: the translation's operations on this card), so
// that it leaves the translation's bits; what it does differently is the order of things that make no
// float: the views are opened and the tables' lists read once, before the march, not at every step, and
// the march's constants are read at the steps that use them, not all before it (the layers' above all).
// Addresses in comments are the console listing's.
//
// Card time a dispatch, RTX 4080 SUPER, on the pass's inputs captured from the game at three moments
// (crates/larp-gpu/tests/cloud_shell_march_replacement.rs, LARP_REPL_TIME=1; 25 interleaved rounds, median):
//   translation, its constants on root views (what the game runs)   0.1253  0.1261  0.1323 ms
//   this file, direct constants                                     0.0727  0.0739  0.0786      0.58 to 0.59
//   this file, constants by the lists                               0.1314  0.1351  0.1403      1.05 to 1.07
//   translation with lists (what stands beside the lists form)      0.1446  0.1455  0.1518
//   this file with every constant read before the march             0.1088  0.1120  0.1149      0.87 to 0.89
// Same bits in every form: each word of the 1536 x 1536 map as the translation writes it and as the game
// wrote it, and 240 made-up scenes.
//
// The translation gives the march at most 4,096 steps and ends the thread with nothing written when they
// are not enough (a guard of the translator's for loops it cannot bound); so does this file.
//
// The interface is the translation's: user data b0 space0, 8 dwords (4: table 0, 5: table 1); t252, t253
// space1; two immediate samplers; from the heap:
//   table 0 +0x100  a constant view: +0x258 the planet's centre, x and y
//   table 0 +0x120  a buffer: +0x6d0 the floor height
//   table 0 +0x300  the detail volume (3-D, two channels), sampled at level 2 with s1
//   table 0 +0x340  the coverage map (3-D, a channel a layer), sampled with s0
//   table 0 +0x960  the jitter noise (a 2-D array; layer 0, 64 x 64 texels of it)
//   table 0 +0xca0  the frame's constants (entry 101; a root view in the direct form)
//   table 1 +0x00   the map
//   table 1 +0x20   the pass's constants (entry 1; a root view in the direct form)

#include "view_heap_layout.hlsli"
#include "console_float.hlsli"
#include "cloud_layers.hlsli"
#include "table_constants.hlsli"

// The constant views the translation reads through root views of their own: register, the table's root
// parameter, the entry, the end of the bytes read.
LARP_DIRECT_VIEW(128, 0, 101, 3412);    // table 0 +0xca0: the frame's constants
LARP_DIRECT_VIEW(129, 1, 1, 576);       // table 1 +0x20: the pass's constants

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };   // ud[1].x table 0 (dword 4), .y table 1 (dword 5)

SamplerState coverage_sampler : register(s0, space0);
SamplerState detail_sampler : register(s1, space0);
ByteAddressBuffer table_lists : register(t252, space1);
ByteAddressBuffer view_shifts : register(t253, space1);

static const uint MAX_SHIFT_SLOT = 2097151u;

// The list's dword for the descriptor at byte b of a table (README "Descriptors").
uint list_word(uint table, uint b) { return table_lists.Load(((table + b) >> 5u) << 2u); }

// A buffer view, or a constant view the translation reads as one: placed in the heap view (top bit) at
// 16 bytes a unit with the bytes below 16 in bits 28 and 29, else the raw view at the slot, begun up to
// 12 bytes early (t253).
Bytes open_bytes(uint word)
{
    bool placed = (word >> 31u) != 0u;
    ByteAddressBuffer view = ResourceDescriptorHeap[min(placed ? HEAP_VIEW_SLOT : word, NULL_SLOT)];
    Bytes b;
    b.view = view;
    b.first = placed ? ((word << 4u) | ((word >> 26u) & 12u)) : view_shifts.Load(min(word, MAX_SHIFT_SLOT) << 2u);
    return b;
}

#ifndef LARP_DIRECT_CONSTANTS
// A table's constant view through the list: in the heap view at 16 bytes a unit, else byte 0 of the raw
// view at the slot.
Bytes open_constants(uint word)
{
    bool placed = (word >> 31u) != 0u;
    ByteAddressBuffer view = ResourceDescriptorHeap[min(placed ? HEAP_VIEW_SLOT : word, NULL_SLOT)];
    Bytes b;
    b.view = view;
    b.first = placed ? (word << 4u) : 0u;
    return b;
}
#endif

static const float MISS = -1.0f;
static const float JITTER_SHARE = 0.25f;                    // of the direction, 0x25c-0x29c
static const float LOG2_E = asfloat(0x3fb8aa3bu);           // the console multiplies by -1.442695 (0x4dc)
static const float THIRD = asfloat(0x3ea8f5c3u);            // 0.33: the three colours' mean (0xa08)
static const float DARKENED = asfloat(0x3f7d70a4u);         // 0.99 (0xa18)
static const float OPAQUE = asfloat(0x3c23d70au);           // 0.01 (0xa4c)
static const float SLOWEST_FALL = asfloat(0x358637bdu);     // 1e-6 (0x3a8)
static const float NOT_MARCHED_FAR = asfloat(0x461c4000u);  // 10000 (0x360)

struct Sphere
{
    float2 centre;          // x, y; z is -planet_radius
    float planet_radius;
    float3 direction;
    float direction_sq;     // a of the quadratic
    float four_a;
    float inv_two_a;
};

// The distances along the ray from p at which it crosses the sphere of `radius` about the planet's centre
// (near side, far side), or MISS twice (0x154-0x1e0, and 0x2d4-0x350 for the inner sphere).
float2 sphere_crossings(Sphere s, float3 p, float radius)
{
    float rel_y = fsub(p.y, s.centre.y);
    float rel_x = fsub(p.x, s.centre.x);
    float rel_z = fadd(s.planet_radius, p.z);
    float c = fmul(rel_y, rel_y);
    float half_b = mul_legacy(s.direction.y, rel_y);
    c = fmad(rel_x, rel_x, c);
    half_b = fmad(s.direction.x, rel_x, half_b);
    c = fmad(rel_z, rel_z, c);
    float b = fmul(fmad(rel_z, s.direction.z, half_b), 2.0f);
    c = fmad(fneg(radius), radius, c);
    float disc = fmad(b, b, fneg(mul_legacy(s.four_a, c)));
    bool crosses = !(0.0f > disc) && !(0.0f == s.direction_sq);
    float root = sqrt_(disc);
    float near = mul_legacy(fsub(fneg(b), root), s.inv_two_a);
    float far = mul_legacy(fsub(root, b), s.inv_two_a);
    return crosses ? float2(near, far) : float2(MISS, MISS);
}

// The threads' results, thread x * 8 + y (0xab4-0xae8: 12 bytes each).
groupshared float3 marched[64];

// The march for the pixel (x, y) of the map. False: the translation's guard ended the thread.
bool march(int x, int y, out float3 result)
{
    result = float3(0.0f, 0.0f, 0.0f);
    uint table0 = ud[1u].x;

#ifdef LARP_DIRECT_CONSTANTS
    Bytes frame;
    frame.view = larp_direct_128;
    frame.first = 0u;
    Bytes pass;
    pass.view = larp_direct_129;
    pass.first = 0u;
#else
    Bytes frame = open_constants(list_word(table0, 0xca0u));
    Bytes pass = open_constants(list_word(ud[1u].y, 0x20u));
#endif

    // 0x54-0xb0: the plane's two vectors, the direction, the planet, the shell.
    float3 plane_u = row_at(pass, 0x210u).xyz;
    float3 plane_v = row_at(pass, 0x220u).xyz;
    float3 direction = row_at(pass, 0x230u).xyz;
    float2 planet_centre = row_at(open_bytes(list_word(table0, 0x100u)), 0x258u).xy;
    float4 map = row_at(frame, 0x440u);         // x: 1 / the map's size, w: the longest march
    float3 plane_centre = row_at(frame, 0x4e0u).xyz;
    float planet_radius = row_at(frame, 0x910u).z;
    float4 shell = row_at(frame, 0x3e0u);       // x: the inner sphere's height, z: 1 / thickness, w: the outer radius

    // 0x80-0x14c: the pixel's place on the plane, -1..1 across the map, and the ray's origin.
    float u_sq = fmad(plane_u.z, plane_u.z, fmad(plane_u.x, plane_u.x, fmul(plane_u.y, plane_u.y)));
    float inv_u = rsq_(u_sq);
    float across = fmad(fmul(fadd(float(x), 0.5f), 2.0f), map.x, -1.0f);
    float down = fmad(fmul(fadd(float(y), 0.5f), 2.0f), map.x, -1.0f);
    float3 unit_u = float3(mul_legacy(plane_u.x, inv_u), mul_legacy(plane_u.y, inv_u), mul_legacy(plane_u.z, inv_u));
    float3 scaled_v = float3(mul_legacy(plane_v.x, inv_u), mul_legacy(plane_v.y, inv_u), mul_legacy(plane_v.z, inv_u));
    float3 origin;
    origin.y = fmad(fmul(fmad(scaled_v.y, down, mul_legacy(unit_u.y, across)), 0.5f), inv_u, plane_centre.y);
    origin.x = fmad(fmul(fmad(scaled_v.x, down, mul_legacy(unit_u.x, across)), 0.5f), inv_u, plane_centre.x);
    origin.z = fmad(fmul(fmad(scaled_v.z, down, mul_legacy(unit_u.z, across)), 0.5f), inv_u, plane_centre.z);
    float map_size = rcp_rounded(map.x);        // 0x130

    // 0x120-0x1fc: the outer sphere.
    Sphere sphere;
    sphere.centre = planet_centre;
    sphere.planet_radius = planet_radius;
    sphere.direction = direction;
    sphere.direction_sq = fmad(direction.z, direction.z, fmad(direction.x, direction.x, fmul(direction.y, direction.y)));
    sphere.four_a = mul_legacy_k(sphere.direction_sq, 4.0f);
    sphere.inv_two_a = rcp_(fadd(sphere.direction_sq, sphere.direction_sq));
    float2 outer = sphere_crossings(sphere, origin, shell.w);
    precise float entry = min(outer.x, outer.y);
    if (!((MISS < entry) || (MISS > entry)))
    {
        return true;
    }

    // 0x204-0x2d8: the entry point; the start is moved back from it by the noise's share of the jitter.
    float u_length = rcp_(inv_u);
    float3 start;
    start.x = fmad(direction.x, entry, origin.x);
    start.y = fmad(direction.y, entry, origin.y);
    start.z = fmad(direction.z, entry, origin.z);
    float inv_map_size = rcp_rounded(map_size); // 0x220
    // The noise's texel: the point in map pixels, modulo the map's size, modulo 64.
    float tile_x = mul_legacy(mul_legacy(start.x, u_length), map_size);
    float tile_y = mul_legacy(mul_legacy(start.y, u_length), map_size);
    tile_x = mac_(tile_x, map_size, fneg(trunc_(fmul(tile_x, inv_map_size))));
    tile_y = mac_(tile_y, map_size, fneg(trunc_(fmul(tile_y, inv_map_size))));
    Texture2DArray<float4> jitter_noise = ResourceDescriptorHeap[min(list_word(table0, 0x960u), NULL_SLOT)];
    float noise = fract_(jitter_noise.Load(int4(int(tile_x) & 63, int(tile_y) & 63, 0, 0)).x);
    float jitter_length = fmad(abs(direction.z), -100.0f, 300.0f);
    float3 jitter;
    jitter.y = mul_legacy(mul_legacy_k(direction.y, JITTER_SHARE), jitter_length);
    jitter.x = mul_legacy(mul_legacy_k(direction.x, JITTER_SHARE), jitter_length);
    jitter.z = mul_legacy(mul_legacy_k(direction.z, JITTER_SHARE), jitter_length);
    start.y = fmad(fneg(jitter.y), noise, start.y);
    start.x = fmad(fneg(jitter.x), noise, start.x);
    start.z = fmad(fneg(jitter.z), noise, start.z);

    // 0x2cc-0x384: the inner sphere from the start, and the floor.
    float2 inner = sphere_crossings(sphere, start, fadd(shell.x, planet_radius));
    float floor_height = row_at(open_bytes(list_word(table0, 0x120u)), 0x6d0u).x;
    if (!(floor_height <= start.z))
    {
        result = float3(entry, 1.0f, NOT_MARCHED_FAR);
        return true;
    }

    // 0x388-0x4dc: where the march ends, its steps.
    precise float inner_near = min(inner.x, inner.y);
    precise float outer_far = max(outer.x, outer.y);
    precise float end = (MISS == inner_near) ? outer_far : inner_near;
    if (!(direction.z >= 0.0f))
    {
        precise float fall = max(SLOWEST_FALL, fneg(direction.z));
        precise float to_floor = mul_legacy(fsub(start.z, floor_height), rcp_(fall));
        end = min(end, to_floor);
    }
    float inv_jitter_length = rcp_rounded(jitter_length);   // 0x3c4
    precise float length = min(map.w, end);
    float steps = float(max(2, int(mul_legacy(length, inv_jitter_length))));
    float step = mul_legacy(length, rcp_(steps));
    float3 step_vector = float3(mul_legacy(direction.x, step), mul_legacy(direction.y, step), mul_legacy(direction.z, step));
    float exponent_scale = mul_legacy_minus_k(step, LOG2_E);

    // The console loads the march's constants here, once (0x3cc-0x5a0: extinction, scales, offsets, the
    // layers). This file reads each where a step uses it: fewer values to hold across the loop, which is
    // what the march's time on the card goes by (cloud_layers.hlsli has the numbers).
    Texture3D<float4> coverage_map = ResourceDescriptorHeap[min(list_word(table0, 0x340u), NULL_SLOT)];
    Texture3D<float4> detail_volume = ResourceDescriptorHeap[min(list_word(table0, 0x300u), NULL_SLOT)];

    // 0x5b0-0xa74: the march.
    float at_step = 0.0f;           // the step's number, a float (v9)
    float first_dark = MISS;        // the distance of the first step that darkened (v12)
    float counted = 0.0f;           // steps from that one on (v17)
    float extinction_sum = 0.0f;    // their mean extinctions (v18)
    float transmittance = 1.0f;     // v19
    float travelled = 0.0f;         // the last step's distance from the start (v38)
    float mean_extinction = 0.0f;   // and the mean of its three extinctions (v37)
    bool ended = false;
    // (The count is the translation's guard: 4,096 steps at most.)
    [loop]
    for (uint guard = 0u; guard < 4096u && !ended; guard += 1u)
    {
        float3 at;
        at.y = fmad(step_vector.y, at_step, start.y);
        at.x = fmad(step_vector.x, at_step, start.x);
        float rel_y = fsub(at.y, planet_centre.y);
        float rel_x = fsub(at.x, planet_centre.x);
        float from_centre_sq = fmul(rel_y, rel_y);
        at.z = fmad(step_vector.z, at_step, start.z);
        from_centre_sq = fmad(rel_x, rel_x, from_centre_sq);
        float rel_z = fadd(planet_radius, at.z);
        from_centre_sq = fmad(rel_z, rel_z, from_centre_sq);
        // The height in the shell, 0..1 (0x5f0-0x600).
        float h = clamp01(fmul(fsub(fsub(sqrt_(from_centre_sq), planet_radius), shell.x), shell.z));

        float3 step_extinction = float3(0.0f, 0.0f, 0.0f);
        if ((0.0f < h) && (1.0f > h))
        {
            float coverage_scale = row_at(frame, 0x3f0u).x;     // the coverage map's uv per unit of x, y
            float3 map_at = float3(fmad(coverage_scale, at.x, 0.5f), fmad(coverage_scale, at.y, 0.5f), h);
            float4 coverage = coverage_map.SampleLevel(coverage_sampler, map_at, 0.0f);
            precise float density = 0.0f;
            if ((0.0f < coverage.x) || (0.0f < coverage.y) || (0.0f < coverage.z) || (0.0f < coverage.w))
            {
                float2 detail_scale = row_at(frame, 0x960u).xy;
                float3 detail_offset_a = row_at(frame, 0x7b0u).xyz;
                float3 detail_offset_b = row_at(frame, 0x7c0u).xyz;
                float3 a_at = float3(fmad(detail_scale.x, at.x, detail_offset_a.x), fmad(detail_scale.x, at.y, detail_offset_a.y),
                                     fmad(detail_scale.x, at.z, detail_offset_a.z));
                float3 b_at = float3(fmad(detail_scale.y, at.x, detail_offset_b.x), fmad(detail_scale.y, at.y, detail_offset_b.y),
                                     fmad(detail_scale.y, at.z, detail_offset_b.z));
                float2 detail_a = detail_volume.SampleLevel(detail_sampler, a_at, 2.0f).xy;
                float2 detail_b = detail_volume.SampleLevel(detail_sampler, b_at, 2.0f).xy;
                // The coverage fades in over the shell's lowest 1/32 (0x70c-0x724). The console's four
                // products are legacy ones; here they are plain. A layer's product is read only after the
                // test 0 < product (cloud_density). Where the legacy rule's zero guard fires (the fade or
                // the coverage is a zero) it gives +0, and the plain product is then a zero of either sign
                // or a NaN (zero times infinity): all three fail that test alike, so the layer is left out
                // either way and nothing else sees the value. Where the guard does not fire the two
                // products are the same operation.
                float fade = clamp01(fmul(32.0f, h));
                float4 faded = float4(fmul(fade, coverage.x), fmul(fade, coverage.y), fmul(fade, coverage.z), fmul(fade, coverage.w));
                float2 signed_a = float2(fmad(detail_a.x, 2.0f, -1.0f), fmad(detail_a.y, 2.0f, -1.0f));
                float2 signed_b = float2(fmad(detail_b.x, 2.0f, -1.0f), fmad(detail_b.y, 2.0f, -1.0f));
                density = cloud_density(frame, h, faded, signed_a, signed_b);
            }
            density = clamp01(max(density, density));       // 0x9c4
            float3 extinction = row_at(frame, 0x3b0u).xyz;
            step_extinction = float3(mul_legacy(extinction.x, density), mul_legacy(extinction.y, density), mul_legacy(extinction.z, density));
        }

        // 0x9dc-0xa74: the step's transmittance and the sums.
        float3 exponent = float3(mul_legacy(exponent_scale, step_extinction.x), mul_legacy(exponent_scale, step_extinction.y),
                                 mul_legacy(exponent_scale, step_extinction.z));
        float distance = fmad(at_step, step, entry);
        float clearest = max3_(exp2_(exponent.x), exp2_(exponent.y), exp2_(exponent.z));
        mean_extinction = mul_legacy_k(step_extinction.y, THIRD);
        travelled = mul_legacy(at_step, step);
        at_step = fadd(1.0f, at_step);
        mean_extinction = fmad(THIRD, step_extinction.x, mean_extinction);
        transmittance = mul_legacy(clearest, transmittance);
        mean_extinction = fmad(THIRD, step_extinction.z, mean_extinction);
        if ((DARKENED > clearest) && (0.0f > first_dark))
        {
            first_dark = distance;
        }
        if ((0.0f < first_dark) || (0.0f > first_dark))
        {
            counted = fadd(1.0f, counted);
            extinction_sum = fadd(mean_extinction, extinction_sum);
        }
        ended = (OPAQUE >= transmittance) || (at_step >= steps);
    }
    if (!ended)
    {
        return false;
    }

    // 0xa7c-0xa98.
    float mean = mul_legacy(extinction_sum, rcp_(counted));
    result.z = mul_legacy(travelled, mean_extinction);
    result.y = (0.0f < counted) ? mean : extinction_sum;
    result.x = mul_legacy(result.y, first_dark);
    return true;
}

[numthreads(8, 8, 1)]
void main(uint3 group : SV_GroupID, uint3 thread : SV_GroupThreadID)
{
    // 0x30-0x44: the thread's pixel, of its row's colour of the checkerboard.
    int y = int(group.y * 8u + thread.y);
    int odd = y & 1;
    int x = (int(group.x * 8u + thread.x) << 1) | odd;

    float3 own;
    if (!march(x, y, own))
    {
        return;
    }

    RWTexture2D<float4> target = ResourceDescriptorHeap[min(list_word(ud[1u].y, 0u), NULL_SLOT)];
    int tx = int(thread.x);
    int ty = int(thread.y);
    marched[tx * 8 + ty] = own;
    target[int2(x, y)] = float4(own, 0.0f);
    GroupMemoryBarrierWithGroupSync();

    // 0xafc-0xbe0: the pixel of the other colour, left of an odd row's pixel and right of an even row's,
    // lies between this thread's pixel, the neighbour's on that side and the two above and below.
    float3 beside = marched[((odd == 1) ? max(tx - 1, 0) : min(tx + 1, 7)) * 8 + ty];
    float3 above = marched[tx * 8 + max(ty - 1, 0)];
    float3 below = marched[tx * 8 + min(ty + 1, 7)];
    precise float3 sum = beside + own;
    sum = sum + above;
    sum = sum + below;
    float3 between = float3(mul_legacy_k(sum.x, 0.25f), mul_legacy_k(sum.y, 0.25f), mul_legacy_k(sum.z, 0.25f));
    target[int2(x + ((odd << 1) ^ 2) - 1, y)] = float4(between, 0.0f);
}
