// cb6adcc6da2613ff, compute: CS_ScreenProbes_EvaluateRayRequests_RayBinning. The rays the screen probes ask for, 128 a probe:
// first along the depth picture, and what the picture cannot answer is counted for the ray tracing, by place and direction.
//
// Written from the translation. A group is 32 rays of one probe (four groups a probe), one ray a thread. A thread:
//   - takes the ray's word: a direction (two times 13 bits), its bin (3 bits). The first 32 rays of a probe are always
//     asked for, the others up to the tile's budget;
//   - marches a few steps along the depth picture; a depth within the ray's thickness is a hit, and the nearest of four
//     depths there has to agree;
//   - a hit takes the light of the last frame's picture, if that place was seen then and faces the ray: the light goes to
//     the ray's record, and what moved by itself is added up for the probe;
//   - any other ray gets the distance it may start from, and its bin counts one more.
//
// What it does differently: a wave is the group, and all of its rays are one probe's, so the probe's words, its place and
// its budget are read and made once for the wave (the translation does so for every ray); a probe without rays leaves as
// one. The two counters' additions are one atomic a wave and one a bin that has rays, where the translation has one a ray. The
// picture's four depths are read for a hit only, and the motion, the last depths and all behind them for a hit that holds:
// the translation reads the first three for every ray.
//
// Compared: every word of the five buffers is the translation's, in both forms, on four recorded moments (the probes' constants of a
// later recording: the first ones were lost; the last frame's camera is the pass's own with a small step), on six with shaken constants
// and on eight with random classes, materials and switches. In none of these does the picture answer a ray (nor in the game's own output
// of seven recorded frames: the recordings have an atlas where a hit is confirmed). So on ten more with the full depth picture in its
// place: there hits hold, and a fault planted in the part behind them is found.
// Outside the game, RTX 4080 SUPER, ms a dispatch: the translation 0.042 to 0.052, direct 0.021 to 0.023, plain 0.024 to 0.026; with
// hits 0.045 and 0.052, direct 0.025 and 0.024, plain 0.028 and 0.027.
//
// Interface (the translation's): user data b0 space0 (dword 4 table 0, 5 table 1, 6 the first group); t252, t253 space1; two samplers.
#include "view_heap_layout.hlsli"
#include "table_constants.hlsli"

// The constant views the translation reads through root views of their own: register, the table's root parameter, the
// entry, the end of the bytes read.
LARP_DIRECT_VIEW(128, 1, 16, 512);      // table 1 +0x200: the probes' constants
LARP_DIRECT_VIEW(129, 1, 15, 480);      // table 1 +0x1e0: the camera's

#include "table_views.hlsli"
#include "console_float.hlsli"
#include "view_bytes.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };

SamplerState point_sampler : register(s0, space0);
SamplerState light_sampler : register(s1, space0);

#define lmul mul_legacy_flat
#define lmulk mul_legacy_k

static const uint RAYS_A_PROBE_LOG = 7u;
static const uint RAYS_ALWAYS = 32u;                    // the first rays of a probe are outside the budget
static const uint RAYS_SHORT_PROBE = 120u;              // a probe with the flag has no rays from here on
static const uint RAY_HIT = 0x40000000u;
static const uint RAY_OVER_BUDGET = 0x80000000u;

Bytes constants_view(uint word)
{
    ByteAddressBuffer view = ResourceDescriptorHeap[constants_slot(word)];
    Bytes b;
    b.view = view;
    b.first = constants_base(word);
    return b;
}
Bytes buffer_view(uint word)
{
    ByteAddressBuffer view = ResourceDescriptorHeap[raw_view_slot(word)];
    Bytes b;
    b.view = view;
    b.first = raw_view_base(word);
    return b;
}
#ifdef LARP_DIRECT_CONSTANTS
Bytes direct_view(ByteAddressBuffer view)
{
    Bytes b;
    b.view = view;
    b.first = 0u;
    return b;
}
#define CONSTANTS(register_, table_, at_) direct_view(larp_direct_##register_)
#else
#define CONSTANTS(register_, table_, at_) constants_view(table_word(table_, at_))
#endif
uint at_byte(Bytes b, uint offset)
{
    const uint at = b.first + offset;
    return min(at < b.first ? offset : at, VIEW_MAX_BYTE);
}
float  c1(Bytes b, uint offset) { return asfloat(b.view.Load(at_byte(b, offset))); }
float2 c2(Bytes b, uint offset) { return asfloat(b.view.Load2(at_byte(b, offset))); }
float4 c4(Bytes b, uint offset) { return asfloat(b.view.Load4(at_byte(b, offset))); }
uint   u1(Bytes b, uint offset) { return b.view.Load(at_byte(b, offset)); }
uint3  u3(Bytes b, uint offset) { return b.view.Load3(at_byte(b, offset)); }

uint bits(uint x, uint first, uint count) { return (x >> first) & ((1u << count) - 1u); }
// v_mul_u24: the product of two numbers' low 24 bits.
uint mul24(uint a, uint b) { return (a & 0xffffffu) * (b & 0xffffffu); }
// v_max_f32 of 0 and a value: of the two zeros +0, of a NaN 0.
float max_zero(float x) { precise float r = max(0.0f, x); return select((asuint(x) & 0x7fffffffu) == 0u, 0.0f, r); }
// An operation that only quiets a NaN: v_max_f32 of a value with itself.
float quiet(float x) { precise float r = max(x, x); return select((asuint(x) & 0x7fffffffu) == 0u, x, r); }
// The size of `x` with the sign of `by`.
float with_sign(float x, float by) { return select(0.0f > by, fneg(abs(x)), abs(x)); }
// a.xyz over (x, y, 1): a row of the view times a place of the picture.
float row_dot(float3 row, float2 at) { return fmad(row.x, at.x, fmad(row.y, at.y, row.z)); }
float2 along(float2 from, float2 by, float t) { return float2(fadd(fmul(by.x, t), from.x), fadd(fmul(by.y, t), from.y)); }

// A number from 0 to 1 for the ray's first step, another one each frame.
float step_noise(uint frame, uint ray)
{
    const uint a = 1013904223u + mul24(frame, 12616645u);
    const uint b = mul24(a, 3110692u) + (mul24(ray, 12616645u) + 1013904223u);
    const uint c = mul24(b, 3110692u) + a;
    const uint d = mul24(b, c) + 1026520868u;
    const uint mixed = mul24((c >> 12u) ^ c, (d >> 12u) ^ d) + ((b >> 12u) ^ b);
    return fmul(asfloat(0x33800000u), float(mixed & 0xffffffu));
}

[WaveSize(32)]
[numthreads(32, 1, 1)]
void main(uint3 group : SV_GroupID, uint lane : SV_GroupThreadID)
{
    const uint table0 = ud[1].x;
    const uint table1 = ud[1].y;
    const Bytes probes = CONSTANTS(128, table1, 0x200u);
    const Bytes camera = CONSTANTS(129, table1, 0x1e0u);

    // ---- The probe, one for the wave.
    const uint first_ray = (group.x + ud[1].z) << 5u;
    const uint probe = first_ray >> RAYS_A_PROBE_LOG;
    const Bytes scene = buffer_view(table_word(table0, 0x380u));
    const uint2 tiles = uint2(u1(scene, 0x704u), u1(scene, 0x708u));
    if (tiles.y * tiles.x * u1(probes, 0x1f4u) <= probe)
    {
        return;
    }
    const uint3 record = u3(buffer_view(table_word(table1, 0x80u)), probe * 12u);   // x its pixel and a flag, y its depth, z its class from bit 24
    const float depth = asfloat(record.y);
    if (!(0.0f <= depth))
    {
        return;
    }
    const Bytes view = buffer_view(table_word(table1, 0x60u));
    const float2 lens = c2(view, 8u);
    const float4 row_x = c4(view, 16u);                  // a place of the picture to a direction from the camera
    const float4 row_y = c4(view, 28u);
    const float4 row_z = c4(view, 40u);
    const float4 size = c4(view, 68u);                   // the picture's size, and one over it
    const uint2 pixel = uint2(record.x & 8191u, bits(record.x, 13u, 13u));
    const bool short_probe = bits(record.x, 26u, 1u) == 1u;
    // the probe's, from the camera
    float3 place = float3(
        fmul(depth, fadd(row_x.z, fadd(fmul(row_x.x, fadd(fmul(fmul(size.z, fadd(0.5f, float(pixel.x))), 2.0f), -1.0f)), fmul(row_x.y, fadd(fmul(fmul(size.w, fadd(0.5f, float(pixel.y))), -2.0f), 1.0f))))),
        fmul(depth, fadd(row_y.z, fadd(fmul(row_y.x, fadd(fmul(fmul(size.z, fadd(0.5f, float(pixel.x))), 2.0f), -1.0f)), fmul(row_y.y, fadd(fmul(fmul(size.w, fadd(0.5f, float(pixel.y))), -2.0f), 1.0f))))),
        fmul(depth, fadd(row_z.z, fadd(fmul(row_z.x, fadd(fmul(fmul(size.z, fadd(0.5f, float(pixel.x))), 2.0f), -1.0f)), fmul(row_z.y, fadd(fmul(fmul(size.w, fadd(0.5f, float(pixel.y))), -2.0f), 1.0f))))));

    // Its budget: the tile's count of rays times the probe's share of it.
    Buffer<float4> tile_of_probe = ResourceDescriptorHeap[table_slot(table1, 0x00u)];
    Buffer<float4> tile_counts = ResourceDescriptorHeap[table_slot(table1, 0x40u)];
    const uint share = asuint(tile_of_probe[probe].x);
    const uint tile_count = asuint(tile_counts[share >> 8u].x);
    const uint budget_limit = u1(probes, 0x1c0u);
    const uint budget = uint(fmul(select(0u != tile_count, fmul(float(share & 255u), rcp_(float(tile_count))), 1.0f), float(select(budget_limit < tile_count, budget_limit, tile_count))));

    // ---- The ray.
    const uint number = (first_ray + lane) & 127u;
    const uint ray_at = min(first_ray + lane, ELEMENT_INDEX_MAX);
    RWBuffer<float4> rays = ResourceDescriptorHeap[table_slot(table1, 0x1a0u)];
    const uint ray = asuint(rays[ray_at].x);
    uint moved = 0u;                                    // what the ray adds to the probe's sum of motion
    bool counted = false;                               // the ray goes to the ray tracing
    [branch]
    if (int(ray) >= 0)
    {
        const bool optional = number >= RAYS_ALWAYS && !(short_probe && number >= RAYS_SHORT_PROBE);
        const bool over = optional && number - RAYS_ALWAYS > budget;
        float3 reached = place;                         // where the ray tracing may start
        bool taken = false;                             // the picture has answered
        [branch]
        if (!over && !(short_probe && number >= RAYS_SHORT_PROBE))
        {
            // The direction: a square of 8191 x 8191 folded onto the sphere, equal areas for equal areas.
            float2 square = float2(
                fadd(fmul(fmul(0.00012208521f, float(8191u & ray)), 2.0f), -1.0f),
                fadd(fmul(fmul(0.00012208521f, float(bits(ray, 13u, 13u))), 2.0f), -1.0f));
            float upper = fsub(1.0f, fadd(abs(square.x), abs(square.y)));  // below 0: the lower half
            float radius = fsub(1.0f, abs(upper));
            float turns = fmul(0.15915494f, select(0.0f != radius, fmul(0.7853982f, fadd(fmul(fsub(asfloat(0x7fffffffu & asuint(square.y)), asfloat(0x7fffffffu & asuint(square.x))), rcp_(radius)), 1.0f)), 0.0f));
            const float z = fadd(fmul(fneg(radius), radius), 1.0f);
            const float flat = fmul(radius, sqrt_(fadd(fmul(fneg(radius), radius), 2.0f)));
            const float3 toward = float3(fmul(flat, with_sign(cos_of_turns(turns), square.x)),
                                         fmul(flat, with_sign(sin_of_turns(turns), square.y)),
                                         with_sign(z, upper));

            // Its end: a share of the depth, at least that of a pixel's width, held to a length; then both ends on the picture.
            const float4 reach = c4(probes, 0xa0u);
            const float4 march = c4(probes, 0x130u);    // z the thickness, w how many steps
            const int steps = asint(march.w);
            const float width = c1(probes, 0x1e0u);
            const float lens_y = c4(camera, 0x50u).y;
            const float4 clip_x = c4(camera, 0x160u);
            const float4 clip_y = c4(camera, 0x170u);
            const float4 clip_z = c4(camera, 0x180u);
            const float4 clip_w = c4(camera, 0x190u);
            float wanted = fmul(reach.z, hmax(1.0f, fmul(fmul(width, depth), rcp_(lens_y))));
            float held = vmin(depth, wanted);
            float length_ = vmin(held, reach.w);
            float3 end = float3(fadd(fmul(toward.x, length_), place.x), fadd(fmul(toward.y, length_), place.y), fadd(fmul(toward.z, length_), place.z));
            float over_w = rcp_(fadd(clip_w.w, fadd(fmul(clip_z.w, place.z), fadd(fmul(clip_y.w, place.y), fmul(clip_x.w, place.x)))));
            float2 start_ndc = float2(
                fmul(fadd(clip_w.x, fadd(fmul(clip_z.x, place.z), fadd(fmul(clip_y.x, place.y), fmul(clip_x.x, place.x)))), over_w),
                fmul(fadd(clip_w.y, fadd(fmul(clip_z.y, place.z), fadd(fmul(clip_y.y, place.y), fmul(clip_x.y, place.x)))), over_w));
            float end_over_w = rcp_(fadd(clip_w.w, fadd(fmul(clip_z.w, end.z), fadd(fmul(clip_y.w, end.y), fmul(clip_x.w, end.x)))));
            float2 start = float2(fadd(fmul(start_ndc.x, 0.5f), 0.5f), fadd(fmul(fneg(start_ndc.y), 0.5f), 0.5f));
            float start_z = fmul(fadd(clip_w.z, fadd(fmul(clip_z.z, place.z), fadd(fmul(clip_y.z, place.y), fmul(clip_x.z, place.x)))), over_w);
            float2 delta = float2(
                fadd(fmul(fadd(clip_w.x, fadd(fmul(clip_z.x, end.z), fadd(fmul(clip_y.x, end.y), fmul(clip_x.x, end.x)))), end_over_w), fneg(start_ndc.x)),
                fadd(fmul(fadd(clip_w.y, fadd(fmul(clip_z.y, end.z), fadd(fmul(clip_y.y, end.y), fmul(clip_x.y, end.x)))), end_over_w), fneg(start_ndc.y)));
            float widest = vmax(abs(delta.x), abs(delta.y));
            float inside = hmin(1.0f, fmul(fsub(1.0f, abs(select(widest == abs(delta.x), start_ndc.x, start_ndc.y))), rcp_(widest)));  // the part of it that lies in the picture
            float step_ = rcp_(float(int(steps)));
            float2 by = float2(fmul(0.5f, fmul(delta.x, inside)), fmul(-0.5f, fmul(delta.y, inside)));
            float by_z = fmul(fadd(fmul(fadd(clip_w.z, fadd(fmul(clip_z.z, end.z), fadd(fmul(clip_y.z, end.y), fmul(clip_x.z, end.x)))), end_over_w), fneg(start_z)), inside);
            float thickness = fmul(step_, fmul(march.z, abs(by_z)));

            // The march. A place within the thickness behind the depth is a hit; of the others the first behind it is kept.
            Texture2D<float4> depths = ResourceDescriptorHeap[table_slot(table1, 0xe0u)];
            float t = fadd(fmul(step_noise(asuint(c4(probes, 0x20u).z), number), step_), step_);
            float stop = 1.0f;
            float behind = 0.0f;
            float before = 0.0f;
            bool hit = false;
            for (int i = 1; i < steps; i += 1)
            {
                const float scene_z = depths.SampleLevel(point_sampler, along(start, by, t), 0.0f).x;
                const float gap = fsub(fadd(fmul(by_z, t), start_z), scene_z);
                behind = select(and(0.0f > gap, behind == 0.0f), t, behind);
                if (abs(fadd(thickness, gap)) < thickness)
                {
                    const float past = clamp01(fmul(fneg(gap), rcp_(hmax(asfloat(0x38d1b717u), fsub(before, gap)))));
                    stop = fadd(fmul(past, fneg(step_)), t);
                    hit = true;
                    break;
                }
                before = gap;
                t = fadd(step_, t);
            }

            // The hit has to agree with the nearest of the four depths of the full picture.
            stop = clamp01(quiet(stop));
            float2 at = along(start, by, stop);
            float at_z = fadd(fmul(by_z, stop), start_z);
            bool holds = false;
            [branch]
            if (hit)
            {
                Texture2D<float4> full_depths = ResourceDescriptorHeap[table_slot(table1, 0x120u)];
                const float4 four = full_depths.GatherRed(point_sampler, at);
                const float nearest = vmin(vmin(vmin(four.x, four.y), four.z), four.w);
                holds = abs(fsub(nearest, at_z)) < thickness;
                at_z = holds ? nearest : at_z;
            }
            // Two steps before the first place behind the depth, where the ray was in front for sure.
            [flatten]
            if (!holds && 0.0f < behind)
            {
                const float back = max_zero(fadd(fmul(-2.0f, step_), behind));
                at = along(start, by, back);
                at_z = fadd(fmul(by_z, back), start_z);
            }
            const float at_depth = fmul(lens.x, rcp_(fsub(fadd(lens.y, 1.0f), at_z)));

            [branch]
            if (!holds)
            {
                float2 ndc = float2(fmad(at.x, 2.0f, -1.0f), fmad(fsub(1.0f, at.y), 2.0f, -1.0f));
                reached = float3(
                    lmul(fmad(row_x.x, ndc.x, fmad(row_x.y, ndc.y, row_x.z)), at_depth),
                    lmul(fmad(row_y.x, ndc.x, fmad(row_y.y, ndc.y, row_y.z)), at_depth),
                    lmul(fmad(row_z.x, ndc.x, fmad(row_z.y, ndc.y, row_z.z)), at_depth));
            }
            else if (asuint(c4(probes, 0x20u).x) != 0u)
            {
                // ---- Was the place in the last frame's picture, and is it the same one?
                Texture2D<float4> motions = ResourceDescriptorHeap[table_slot(table0, 0x820u)];
                const float4 motion = motions.SampleLevel(point_sampler, at, 0.0f);
                float2 moved_by = float2(fmul(size.z, motion.x), fmul(size.w, motion.y));
                float2 last_at = float2(fadd(moved_by.x, at.x), fadd(moved_by.y, at.y));
                bool same = false;
                [branch]
                if (0.0f <= last_at.x && 0.0f <= last_at.y && 1.0f >= last_at.x && 1.0f >= last_at.y)
                {
                    Texture2D<float4> last_depths = ResourceDescriptorHeap[table_slot(table1, 0xa0u)];
                    const float4 last_four = abs(last_depths.GatherRed(point_sampler, last_at));
                    const float farthest = vmax(vmax(vmax(last_four.x, last_four.y), last_four.z), last_four.w);
                    const float4 last_x = c4(probes, 0x150u);
                    const float4 last_y = c4(probes, 0x160u);
                    const float4 last_z = c4(probes, 0x170u);
                    const float4 camera_step = c4(probes, 0x180u);
                    float2 last_ndc = float2(fadd(fmul(last_at.x, 2.0f), -1.0f), fadd(fmul(last_at.y, -2.0f), 1.0f));
                    // from the probe to the place the last frame saw there
                    float3 away = float3(
                        fadd(camera_step.x, fadd(fmul(fneg(farthest), fadd(last_x.z, fadd(fmul(last_x.x, last_ndc.x), fmul(last_x.y, last_ndc.y)))), place.x)),
                        fadd(camera_step.y, fadd(fmul(fneg(farthest), fadd(last_y.z, fadd(fmul(last_y.x, last_ndc.x), fmul(last_y.y, last_ndc.y)))), place.y)),
                        fadd(camera_step.z, fadd(fmul(fneg(farthest), fadd(last_z.z, fadd(fmul(last_z.x, last_ndc.x), fmul(last_z.y, last_ndc.y)))), place.z)));
                    float distance_ = sqrt_(fadd(fmul(away.z, away.z), fadd(fmul(away.x, away.x), fmul(away.y, away.y))));
                    float depth_off = clamp01(fmul(8.0f, fmul(abs(fsub(farthest, at_depth)), rcp_(hmax(1e-05f, farthest)))));
                    same = 0.5f > vmin(vmin(max_zero(distance_), 1.0f), depth_off);
                }
                const int2 texel = int2(int(fmul(size.x, at.x)), int(fmul(size.y, at.y)));
                [branch]
                if (same)
                {
                    // It has to face the ray: the normal, two times 12 bits.
                    Texture2D<float4> normals = ResourceDescriptorHeap[table_slot(table1, 0xc0u)];
                    const float4 packed = normals.Load(int3(texel, 0));
                    uint low_bits = (uint(fmul(255.0f, packed.y)) << 8u) | uint(fmul(255.0f, packed.x));
                    float2 folded = float2(
                        fadd(fmul(fmul(0.00024420026f, float(4095u & low_bits)), 2.0f), -1.0f),
                        fadd(fmul(fmul(0.00024420026f, float(bits((uint(fmul(255.0f, packed.z)) << 16u) | low_bits, 12u, 12u))), 2.0f), -1.0f));
                    float normal_z = fsub(fsub(1.0f, abs(folded.x)), abs(folded.y));
                    float fold = clamp01(fneg(normal_z));
                    float2 normal_xy = float2(fadd(folded.x, select(0.0f <= folded.x, fneg(fold), fold)), fadd(folded.y, select(0.0f <= folded.y, fneg(fold), fold)));
                    float over_length = rsq_(fadd(fmul(normal_z, normal_z), fadd(fmul(normal_xy.x, normal_xy.x), fmul(normal_xy.y, normal_xy.y))));
                    taken = !(0.0f < fadd(fmul(fmul(normal_z, over_length), toward.z), fadd(fmul(fmul(normal_xy.x, over_length), toward.x), fmul(fmul(normal_xy.y, over_length), toward.y))));
                }
                [branch]
                if (taken)
                {
                    // ---- The light the last frame's picture has there.
                    Texture2D<float4> last_light = ResourceDescriptorHeap[table_slot(table1, 0x100u)];
                    const float exposure = c1(buffer_view(table_word(table0, 0x4c0u)), 0u);
                    const float4 light = last_light.SampleLevel(light_sampler, last_at, 0.0f);
                    const float now_exposure = c1(buffer_view(table_word(table0, 0x2e0u)), 4u);
                    const float r = med3_flat(lmul(now_exposure, lmul(exposure, light.x)), 0.0f, 65408.0f);
                    const float g = med3_flat(lmul(now_exposure, lmul(exposure, light.y)), 0.0f, 65408.0f);
                    const float b = med3_flat(lmul(now_exposure, lmul(exposure, light.z)), 0.0f, 65408.0f);
                    float most_rg = vmax(hmax(0.000015258789f, r), g);
                    uint exponent = 0x7f800000u & (0x7804000u + asuint(vmax(most_rg, b)));  // three times 9 bits and 5 bits of exponent
                    RWBuffer<float4> ray_light = ResourceDescriptorHeap[table_slot(table1, 0x180u)];
                    ray_light[ray_at] = float4(
                        asfloat((((asuint(fadd(asfloat(exponent), b)) << 18u) | ((exponent << 4u) + 0x10000000u)) | (asuint(fadd(asfloat(exponent), g)) << 9u)) | (511u & asuint(fadd(asfloat(exponent), r)))),
                        0.0f,
                        0.0f,
                        0.0f);

                    // ---- Did the place move by itself? The class of what is there against the probe's.
                    Texture2D<float4> classes = ResourceDescriptorHeap[table_slot(table0, 0x740u)];
                    const uint kind = asuint(classes.Load(int3(texel, 0)).y) & 7u;
                    float mark = 0.0f;                  // the material's own
                    [branch]
                    if ((u1(buffer_view(table_word(table0, 0x3e0u)), 0x70cu) & 0x200000u) != 0u)
                    {
                        [branch]
                        if (kind == 2u)
                        {
                            Texture2D<float4> shades = ResourceDescriptorHeap[table_slot(table0, 0x8c0u)];
                            mark = float(bits(uint(lmulk(shades.Load(int3(texel, 0)).w, 255.0f)), 7u, 1u));
                        }
                        else if (kind == 0u || (kind & 3u) == 1u)
                        {
                            Texture2D<float4> materials = ResourceDescriptorHeap[table_slot(table0, 0xbe0u)];
                            const float4 material = materials.Load(int3(texel, 0));
                            const uint number_ = (uint(lmulk(material.w, 255.0f)) << 8u) | uint(lmulk(material.z, 255.0f));
                            const uint kind_of = u1(buffer_view(table_word(table0, 0x620u)), number_ * 48u + 12u) >> 16u;
                            const uint word = u1(buffer_view(table_word(table0, 0x100u)), kind_of * 32u + 24u);
                            mark = fmul(asfloat(0x3b808081u), float(word & 255u));
                        }
                    }
                    [branch]
                    if ((record.z >> 24u) != (0.0f >= mark ? kind : 2u))
                    {
                        // Where a place that stands still would have been, against where it was.
                        float scene_depth;
                        [branch]
                        if ((asuint(c4(probes, 0x140u).y) & 1u) == 0u)
                        {
                            Texture2D<float4> depth_picture = ResourceDescriptorHeap[table_slot(table0, 0xac0u)];
                            scene_depth = depth_picture.Load(int3(texel, 0)).x;
                        }
                        else
                        {
                            Texture2D<float4> depth_picture = ResourceDescriptorHeap[table_slot(table0, 0xbc0u)];
                            scene_depth = asfloat(asuint(depth_picture.Load(int3(texel, 0)).x) & 0x7fffffffu);
                        }
                        const float4 still_x = c4(camera, 0x1a0u);
                        const float4 still_y = c4(camera, 0x1b0u);
                        const float4 still_z = c4(camera, 0x1c0u);
                        const float4 still_w = c4(camera, 0x1d0u);
                        float2 texel_ndc = float2(
                            fmad(fadd(size.z, size.z), fadd(0.5f, float(uint(texel.x))), -1.0f),
                            fmad(fneg(fadd(size.w, size.w)), fadd(0.5f, float(uint(texel.y))), 1.0f));
                        float texel_depth = lmul(lens.x, rcp_(fsub(fadd(lens.y, 1.0f), scene_depth)));
                        float3 still = float3(
                            lmul(texel_depth, fmad(row_x.x, texel_ndc.x, fmad(row_x.y, texel_ndc.y, row_x.z))),
                            lmul(texel_depth, fmad(row_y.x, texel_ndc.x, fmad(row_y.y, texel_ndc.y, row_y.z))),
                            lmul(texel_depth, fmad(row_z.x, texel_ndc.x, fmad(row_z.y, texel_ndc.y, row_z.z))));
                        float still_over_w = rcp_(fadd(still_w.w, fmad(still_z.w, still.z, fmad(still_y.w, still.y, lmul(still_x.w, still.x)))));
                        float2 off = float2(
                            abs(fadd(fmad(-0.5f, lmul(fadd(still_w.x, fmad(still_z.x, still.z, fmad(still_y.x, still.y, lmul(still_x.x, still.x)))), still_over_w), fadd(-0.5f, at.x)), moved_by.x)),
                            abs(fadd(fmad(0.5f, lmul(fadd(still_w.y, fmad(still_z.y, still.z, fmad(still_y.y, still.y, lmul(still_x.y, still.x)))), still_over_w), fadd(-0.5f, at.y)), moved_by.y)));
                        moved = uint(fmul(255.0f, clamp01(fmul(16.0f, sqrt_(fmad(off.y, off.y, fmul(off.x, off.x)))))));
                    }
                }
            }
        }

        // ---- The ray's record.
        const float3 way = float3(fsub(reached.x, place.x), fsub(reached.y, place.y), fsub(reached.z, place.z));
        const float traced = sqrt_(fmad(way.z, way.z, fmad(way.y, way.y, fmul(way.x, way.x))));
        RWBuffer<float4> distances = ResourceDescriptorHeap[table_slot(table1, 0x160u)];
        distances[ray_at] = traced.xxxx;
        rays[ray_at] = asfloat((ray & 0x1fffffffu) | (taken ? RAY_HIT : 0u) | (over ? RAY_OVER_BUDGET : 0u)).xxxx;
        counted = !taken && !over;
    }

    // ---- The probe's sum of motion: one addition for the wave.
    const uint moved_all = WaveActiveSum(moved);
    const uint bin = bits(ray, 26u, 3u);
    // The lanes that count in the same bin: of each such set the first lane adds their number.
    const uint lanes_counted = WaveActiveBallot(counted).x;
    const uint3 lanes_bit = uint3(WaveActiveBallot((bin & 1u) != 0u).x, WaveActiveBallot((bin & 2u) != 0u).x, WaveActiveBallot((bin & 4u) != 0u).x);
    const uint lanes_same = lanes_counted & ((bin & 1u) != 0u ? lanes_bit.x : ~lanes_bit.x)
                                          & ((bin & 2u) != 0u ? lanes_bit.y : ~lanes_bit.y)
                                          & ((bin & 4u) != 0u ? lanes_bit.z : ~lanes_bit.z);
    if (WaveIsFirstLane() && moved_all != 0u)
    {
        const uint word = table_word(table1, 0x1c0u);
        RWByteAddressBuffer motion_sums = ResourceDescriptorHeap[raw_rw_view_slot(word)];
        motion_sums.InterlockedAdd(raw_at(raw_view_base(word), probe * 4u), moved_all);
    }
    if (counted && firstbitlow(lanes_same) == WaveGetLaneIndex())
    {
        // Bins of 16 x 16 probe tiles, eight directions each.
        const uint tile_size = asuint(c4(probes, 0x40u).z);
        const uint tiles_a_row = asuint(c4(probes, 0x90u).x);
        const uint2 bin_tile = (pixel / tile_size) >> 4u;
        const uint word = table_word(table1, 0x140u);
        RWByteAddressBuffer bin_counts = ResourceDescriptorHeap[raw_rw_view_slot(word)];
        bin_counts.InterlockedAdd(raw_at(raw_view_base(word), ((((tiles_a_row * bin_tile.y) + bin_tile.x) << 3u) | bin) * 4u), countbits(lanes_same));
    }
}
