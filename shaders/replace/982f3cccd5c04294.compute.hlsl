// 982f3cccd5c04294, compute: CS_ReconstructRaymarchClassifiedNoAlpha. The fog's raymarch is made for one pixel of each 2 x 2 a frame:
// here every pixel gets its light and what it lets through, from the marched ones around it and from its own history, and the pixels of the
// sky get the air and the clouds' haze behind the fog.
//
// Written from the translation. A group is a tile of 8 x 8 pixels out of a list, a thread a pixel. A thread:
//   - puts one of the 8 x 8 marched pixels of the tile and its border into group memory;
//   - goes through 17 of the 25 marched pixels around its own (a chequerboard that changes with the frame; the other 8 only for
//     a pixel of the sky that found none): the best one, the mean by distance and depth, mean and variance for the history, and the
//     motion of the one that moved most;
//   - reads the history where the pixel was, 5 places of a Catmull-Rom filter with a bilinear one each, each texel only if its
//     depth fits (or if it lets nothing through); holds it to the variance and mixes it with the new value by its age;
//   - pixel of the sky: the air and the high clouds behind the fog, lit by sun and sky;
//   - a pixel beyond the far bound that is not the sky: the water's far surface, with the sky's mirror and the sun's glint;
//   - stores the light with and without what lies behind, what is let through, and the history.
//
// What it does differently: the motion of the marched pixels goes through group memory with their light (the translation loads it
// again for each of the 17 neighbours of each pixel), and so does the place of the marched pixel. The history's middle place and the bilinear
// place at the end have the same four texels nearly always: they are gathered once (gathers stay where they differ).
// Products of finite numbers leave out the console's rule for a zero, where it can only change a zero's sign.
//
// Compared: every texel of the six targets is the translation's, in both forms, on five recorded moments (the frame's constants of a
// later recording, on four with the pictures' own planet radius put in), on four with shaken constants and on nine with switches and
// inputs changed (targets not packed, no history, a history that moves, lights below the horizon, water in the shadow map, its flags).
// Faults planted in the branches are found there, but for two parts, which have been read against the listing only: the glint and the
// light of a direct sun on the far water (the recordings have none), and a pixel of the sky without a marched neighbour.
// Outside the game, RTX 4080 SUPER, ms a dispatch: the translation 0.062 to 0.073, direct 0.039 to 0.046, plain 0.044 to 0.052.
//
// Interface (the translation's): user data b0 space0 (dword 4 table 0, 5 table 1, 7 the first group); t252, t253 space1; four samplers.
#include "view_heap_layout.hlsli"
#include "table_constants.hlsli"

// The constant views the translation reads through root views of their own: register, the table's root parameter, the
// entry, the end of the bytes read.
LARP_DIRECT_VIEW(128, 0, 101, 2976);    // table 0 +0xca0: the frame's constants
LARP_DIRECT_VIEW(129, 1, 26, 576);      // table 1 +0x340: the shadow map's
LARP_DIRECT_VIEW(130, 1, 27, 208);      // table 1 +0x360: the camera's
LARP_DIRECT_VIEW(131, 0, 99, 176);      // table 0 +0xc60: the sky's
LARP_DIRECT_VIEW(132, 0, 103, 32);      // table 0 +0xce0: the two maps of the water

#include "table_views.hlsli"
#include "console_float.hlsli"
#include "view_bytes.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };

SamplerState texel_sampler : register(s0, space0);
SamplerState cloud_sampler : register(s1, space0);
SamplerState linear_sampler : register(s2, space0);
SamplerState table_sampler : register(s3, space0);

#define lmul mul_legacy_flat
#define lmulk mul_legacy_k
#define lmul_minus_k mul_legacy_minus_k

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

uint bits(uint x, uint first, uint count) { return (x >> first) & ((1u << count) - 1u); }
// 1 / x, an infinity without its sign (v_cmp_class 0x204 and a select).
float rcp_inf_up(float x)
{
    const float r = rcp_(x);
    return select((asuint(r) & 0x7fffffffu) == 0x7f800000u, abs(r), r);
}

float3 c3(Bytes b, uint offset) { return asfloat(b.view.Load3(at_byte(b, offset))); }
uint u1(Bytes b, uint offset) { return b.view.Load(at_byte(b, offset)); }
// v_max_f32 of 0 and a value: of the two zeros +0, of a NaN 0.
float max_zero(float x) { precise float r = max(0.0f, x); return select((asuint(x) & 0x7fffffffu) == 0u, 0.0f, r); }
float3 max_zero3(float3 x) { return float3(max_zero(x.x), max_zero(x.y), max_zero(x.z)); }
float quiet(float x) { precise float r = max(x, x); return select((asuint(x) & 0x7fffffffu) == 0u, x, r); }

// Where the marched pixel of a 2 x 2 lies in it, by the frame's step.
static const int2 STEP_PLACE[4] = { int2(0, 0), int2(1, 0), int2(1, 1), int2(0, 1) };
// The 25 marched pixels around, by the frame's parity: 17 of them, and the 8 others.
static const int2 HALF_OF_THEM[34] = {
    int2(-1, -2), int2(1, -2), int2(-2, -1), int2(-1, -1), int2(0, -1), int2(1, -1), int2(2, -1), int2(-1, 0), int2(0, 0),
    int2(1, 0), int2(-2, 1), int2(-1, 1), int2(0, 1), int2(1, 1), int2(2, 1), int2(-1, 2), int2(1, 2),
    int2(-2, -2), int2(0, -2), int2(2, -2), int2(-1, -1), int2(0, -1), int2(1, -1), int2(-2, 0), int2(-1, 0), int2(0, 0),
    int2(1, 0), int2(2, 0), int2(-1, 1), int2(0, 1), int2(1, 1), int2(-2, 2), int2(0, 2), int2(2, 2)
};
static const int2 OTHER_HALF[16] = {
    int2(-2, -2), int2(0, -2), int2(2, -2), int2(-2, 0), int2(2, 0), int2(-2, 2), int2(0, 2), int2(2, 2),
    int2(-1, -2), int2(1, -2), int2(-2, -1), int2(2, -1), int2(-2, 1), int2(2, 1), int2(-1, 2), int2(1, 2)
};

// The marched pixels of the tile and two around it, 8 x 8.
groupshared float4 cell_through[64];                    // what is let through; w the depth
groupshared float4 cell_light[64];                      // the light; w the pixel's column
groupshared float4 cell_motion[64];                     // xy the motion, z its weight; w the pixel's row, below 0 outside the picture

struct Around
{
    float3 best_through;
    float3 best_light;
    float best;
    float3 through;                                     // the mean by distance and depth
    float3 light;
    float weight;
    float3 sum_through;                                 // for the history's bounds
    float3 sum_light;
    float3 square_through;
    float3 square_light;
    float sum;
    float3 motion;                                      // z the weight
};

void add_neighbour(inout Around a, uint at, float2 pixel, float depth, float limit, bool far, bool marched, float narrow)
{
    const float4 through = cell_through[at];
    const float4 light = cell_light[at];
    const float4 motion = cell_motion[at];
    [branch]
    if (0.0f <= motion.w)
    {
        const float2 apart = float2(fsub(pixel.x, light.w), fsub(pixel.y, motion.w));
        float distance2 = fmad(apart.y, apart.y, fmul(apart.x, apart.x));
        float off = abs(fsub(through.w, depth));
        float share = lmul(off, rcp_(through.w));  // the depths' difference in parts of the neighbour's
        float by_distance = rcp_(fmad(distance2, distance2, 1.0f));
        if (!marched)
        {
            float by_depth = clamp01(fadd(lmul(fneg(narrow), share), 1.0f));
            float weight = lmul(by_depth, by_distance);
            a.weight = fmad(by_depth, by_distance, a.weight);
            a.light = float3(fmad(weight, light.x, a.light.x), fmad(weight, light.y, a.light.y), fmad(weight, light.z, a.light.z));
            a.through = float3(fmad(weight, through.x, a.through.x), fmad(weight, through.y, a.through.y), fmad(weight, through.z, a.through.z));
        }
        // For the bounds: at about the same depth, or both beyond the far bound.
        const bool counts = or(0.0f < clamp01(fadd(fmul(share, -2.0f), 1.0f)), and(far, limit < through.w));
        // (A branch and no weight of 0: that would make of an infinity something that is no number.)
        [branch]
        if (counts)
        {
            const float w = rcp_(fmad(distance2, 2.0f, 1.0f));
            a.sum = fadd(w, a.sum);
            a.sum_light = float3(fmad(w, light.x, a.sum_light.x), fmad(w, light.y, a.sum_light.y), fmad(w, light.z, a.sum_light.z));
            a.sum_through = float3(fmad(w, through.x, a.sum_through.x), fmad(w, through.y, a.sum_through.y), fmad(w, through.z, a.sum_through.z));
            a.square_light = float3(fmad(fmul(light.x, light.x), w, a.square_light.x), fmad(fmul(light.y, light.y), w, a.square_light.y),
                                    fmad(fmul(light.z, light.z), w, a.square_light.z));
            a.square_through = float3(fmad(fmul(through.x, through.x), w, a.square_through.x), fmad(fmul(through.y, through.y), w, a.square_through.y),
                                      fmad(fmul(through.z, through.z), w, a.square_through.z));
        }
        // The nearest one in both.
        const float fit = fmul(by_distance, rcp_(fadd(1.0f, asfloat(0x7fffffffu & asuint(fsub(through.w, depth))))));
        const bool better = fit > a.best;
        a.best = hmax(fit, a.best);
        a.best_light = select(better, light.xyz, a.best_light);
        a.best_through = select(better, through.xyz, a.best_through);
        a.motion = select(motion.z > a.motion.z, motion.xyz, a.motion);
    }
}

// ---- The history.
struct Axis
{
    float corner;                                       // where the four texels of a place meet, in parts of the picture
    float part;                                         // the place's part toward the second texel
};
Axis axis_at(float place, float size, float over_size)
{
    float texel = fmad(fmul(place, over_size), size, -0.5f);
    Axis a;
    a.corner = fmul(fadd(1.0f, floor_(texel)), over_size);
    a.part = select(frac(texel) >= 1.0f, 0.99999994f, frac(texel));
    return a;
}

// The weights of four texels: bilinear, and none for a texel whose depth is another one, unless it lets nothing through. A gather's order:
// x below left, y below right, z above right, w above left.
float4 texel_weights(float4 depths, float4 r, float4 g, float4 b, float2 part, float depth, float limit, bool far, float tolerance)
{
    const float2 rest = float2(fsub(1.0f, part.x), fsub(1.0f, part.y));
    const float4 bilinear = float4(fmul(rest.x, part.y), fmul(part.y, part.x), fmul(rest.y, part.x), fmul(rest.y, rest.x));
    const bool4 fits = bool4(abs(fsub(depths.x, depth)) < fmul(tolerance, depths.x), abs(fsub(depths.y, depth)) < fmul(tolerance, depths.y),
                             abs(fsub(depths.z, depth)) < fmul(tolerance, depths.z), abs(fsub(depths.w, depth)) < fmul(tolerance, depths.w));
    const bool4 also_far = and(far, !(limit >= depths));
    const bool4 dark = and(and(0.05f > r, 0.05f > g), 0.05f > b);
    return select(or(or(fits, also_far), dark), bilinear, 0.0f);
}
float4 normalized(float4 w)
{
    const float over = rcp_(fadd(fadd(w.x, w.y), fadd(w.z, w.w)));
    return float4(fmul(w.x, over), fmul(w.y, over), fmul(w.z, over), fmul(w.w, over));
}
float mix_texels(float4 four, float4 w) { return fmad(four.z, w.z, fmad(four.w, w.w, fmad(four.x, w.x, lmul(four.y, w.y)))); }

struct Texels                                           // four texels of the history's depth and of what was let through
{
    float4 depths;
    float4 r;
    float4 g;
    float4 b;
};
struct History
{
    Texture2D<float4> depths;
    Texture2D<float4> through;
    Texture2D<float4> light;
};
Texels gather_texels(History history, float2 corner)
{
    Texels t;
    t.depths = history.depths.GatherRed(texel_sampler, corner);
    t.r = history.through.GatherRed(texel_sampler, corner);
    t.g = history.through.GatherGreen(texel_sampler, corner);
    t.b = history.through.GatherBlue(texel_sampler, corner);
    return t;
}

struct Filtered
{
    float3 through;
    float3 light;
    float weight;
};
// One place of the filter, added with its weight.
void add_place(inout Filtered f, History history, Texels t, float2 corner, float2 part, float weight, float depth, float limit, bool far, float tolerance)
{
    const float4 w = texel_weights(t.depths, t.r, t.g, t.b, part, depth, limit, far, tolerance);
    [branch]
    if (any(0.0f < w))
    {
        const float4 r = history.light.GatherRed(texel_sampler, corner);
        const float4 g = history.light.GatherGreen(texel_sampler, corner);
        const float4 b = history.light.GatherBlue(texel_sampler, corner);
        const float4 n = normalized(w);
        const float3 light = float3(mix_texels(r, n), mix_texels(g, n), mix_texels(b, n));
        const float3 through = float3(mix_texels(t.r, n), mix_texels(t.g, n), mix_texels(t.b, n));
        f.light = float3(fmad(light.x, weight, f.light.x), fmad(light.y, weight, f.light.y), fmad(light.z, weight, f.light.z));
        f.through = float3(fmad(through.x, weight, f.through.x), fmad(through.y, weight, f.through.y), fmad(through.z, weight, f.through.z));
        f.weight = fadd(f.weight, weight);
    }
}

// The history's value held to two deviations around the mean.
struct Bounded
{
    float3 value;
    float3 deviation;
};
Bounded bounded(float3 value, float3 sum, float3 square, float over)
{
    const float3 mean = float3(fmul(over, sum.x), fmul(over, sum.y), fmul(over, sum.z));
    Bounded r;
    r.deviation = float3(sqrt_(abs(fmad(over, square.x, fneg(fmul(mean.x, mean.x))))), sqrt_(abs(fmad(over, square.y, fneg(fmul(mean.y, mean.y))))),
                         sqrt_(abs(fmad(over, square.z, fneg(fmul(mean.z, mean.z))))));
    const float3 d = r.deviation;
    r.value = float3(med3_flat(value.x, fmad(over, sum.x, fneg(fadd(d.x, d.x))), fmad(2.0f, d.x, mean.x)),
                     med3_flat(value.y, fmad(over, sum.y, fneg(fadd(d.y, d.y))), fmad(2.0f, d.y, mean.y)),
                     med3_flat(value.z, fmad(over, sum.z, fneg(fadd(d.z, d.z))), fmad(2.0f, d.z, mean.z)));
    return r;
}
float brightness(float3 c) { return fmad(0.0721f, c.z, fmad(0.2125f, c.x, fmul(c.y, 0.7154f))); }

// ---- The sky.
// The clouds' scattering tables along one light: a row by the light's height for each layer's two lobes.
struct Light
{
    float row_near;
    float row_far;
    bool above;
};
Light light_at(float cosine)
{
    const float size = abs(cosine);
    float root = sqrt_(fsub(1.0f, size));
    float poly = fmad(size, fmad(size, fmad(size, -0.0187293f, 0.074261f), -0.2121144f), 1.5707288f);
    const float angle = fmul(root, poly);
    const float other = fmad(fneg(root), poly, asfloat(0x40490fdbu));
    Light l;
    l.above = 0.0f < cosine;
    l.row_near = clamp01(fmul(asfloat(0x403758b4u), angle));
    l.row_far = clamp01(fmul(asfloat(0x3ff47645u), fadd(asfloat(0xbf060a92u), select(!(-0.0f >= cosine), other, angle))));
    return l;
}
// (`second`: for the second light a lobe that is no number is left out, for the first it is not.)
float3 two_lobes(Texture2D<float4> scattering, float4 lobes, Light l, float3 near_, float2 near_share, bool second)
{
    float3 sum = 0.0f;
    [branch]
    if (second ? lobes.x > 0.0f : !(lobes.x <= 0.0f))
    {
        const float3 far_ = scattering.SampleLevel(linear_sampler, float2(fmul(lobes.y, 0.3125f), l.row_far), 0.0f).xyz;
        sum = float3(fmul(lobes.x, far_.x), fmul(lobes.x, far_.y), fmul(lobes.x, far_.z));
    }
    [branch]
    if (second ? lobes.z > 0.0f : !(lobes.z <= 0.0f))
    {
        const float share = l.above ? near_share.x : near_share.y;
        sum = float3(fmad(fmul(lobes.z, near_.x), share, sum.x), fmad(fmul(lobes.z, near_.y), share, sum.y), fmad(fmul(lobes.z, near_.z), share, sum.z));
    }
    return sum;
}

uint pack_light(float3 c)
{
    const float r = med3_flat(c.x, 0.0f, 65408.0f);
    const float g = med3_flat(c.y, 0.0f, 65408.0f);
    const float b = med3_flat(c.z, 0.0f, 65408.0f);
    const float most = vmax(vmax(hmax(asfloat(0x37800000u), r), g), b);
    const uint exponent = 0x7f800000u & (0x7804000u + asuint(most));    // three times 9 bits and 5 bits of exponent
    return ((asuint(fadd(asfloat(exponent), b)) << 18u) | ((exponent << 4u) + 0x10000000u)) | (asuint(fadd(asfloat(exponent), g)) << 9u) | (511u & asuint(fadd(asfloat(exponent), r)));
}

[numthreads(8, 8, 1)]
void main(uint3 group : SV_GroupID, uint3 thread : SV_GroupThreadID, uint index : SV_GroupIndex)
{
    const uint table0 = ud[1].x;
    const uint table1 = ud[1].y;
    const Bytes frame = CONSTANTS(128, table0, 0xca0u);
    const Bytes shadow = CONSTANTS(129, table1, 0x340u);
    const Bytes camera = CONSTANTS(130, table1, 0x360u);
    const Bytes sky = CONSTANTS(131, table0, 0xc60u);
    const Bytes maps = CONSTANTS(132, table0, 0xce0u);
    const Bytes view = buffer_view(table_word(table1, 0x40u));
    const Bytes exposures = buffer_view(table_word(table0, 0xc0u));
    float4 size = c4(frame, 432u);  // xy one over the picture's size, zw the size
    const float2 marched_size = c4(frame, 0x1c0u).zw;
    const uint2 tiles = asuint(c4(frame, 0xb90u).xy);
    Buffer<float4> tile_list = ResourceDescriptorHeap[table_slot(table1, 0x20u)];
    const uint word = asuint(tile_list[min(tiles.y * tiles.x + (group.x + ud[1].w), ELEMENT_INDEX_MAX)].x);
    const uint2 tile = uint2(word >> 16u, word & 0xffffu);

    // ---- One marched pixel for the group.
    Texture2D<float4> marched_depths = ResourceDescriptorHeap[table_slot(table1, 0x140u)];  // x which of the 2 x 2, y its depth
    {
        const int2 cell = int2(index & 7u, index >> 3u);
        const int2 from = int2(tile << 2u) - 2 + cell;
        float4 through = 0.0f;
        float4 light = 0.0f;
        float4 motion = float4(0.0f, 0.0f, 0.0f, -1.0f);
        [branch]
        if (from.x >= 0 && from.y >= 0 && marched_size.x > float(from.x) && marched_size.y > float(from.y))
        {
            Texture2D<float4> marched_light = ResourceDescriptorHeap[table_slot(table1, 0x180u)];
            Texture2D<float4> marched_through = ResourceDescriptorHeap[table_slot(table1, 0x60u)];
            Texture2D<float4> marched_motion = ResourceDescriptorHeap[table_slot(table1, 0x120u)];
            const float2 which = marched_depths.Load(int3(from, 0)).xy;
            const float3 stored = marched_light.Load(int3(from, 0)).xyz;
            const float exposure = c1(exposures, 0u);
            const int2 pixel_of = (from << 1) + STEP_PLACE[uint(which.x) & 3u];
            through = float4(marched_through.Load(int3(from, 0)).xyz, which.y);
            light = float4(lmul(exposure, stored.x), lmul(exposure, stored.y), lmul(exposure, stored.z), float(pixel_of.x));
            motion = float4(marched_motion.Load(int3(from, 0)).xyw, float(pixel_of.y));
        }
        cell_through[index] = through;
        cell_light[index] = light;
        cell_motion[index] = motion;
    }

    // ---- The pixel: one of the four of its 2 x 2, all four in the order of the steps.
    const uint2 spot = (tile << 3u) + thread.xy;
    const uint2 quarter = spot >> 1u;
    const uint step_ = ((spot.y & 1u) << 1u) | (spot.x & 1u);
    const int2 pixel = int2(quarter << 1u) + STEP_PLACE[step_];
    const float2 at = float2(pixel);
    Texture2D<float4> pixel_depths = ResourceDescriptorHeap[table_slot(table1, 0x1e0u)];
    const float depth = pixel_depths.Load(int3(pixel, 0)).x;
    const float limit = c1(view, 0x38u);                // beyond it: the sky, or the water's far surface
    const bool far = limit < depth;
    const bool marched = step_ == uint(marched_depths.Load(int3(quarter, 0)).x);
    const float4 rules = c4(frame, 0x4f0u);

    GroupMemoryBarrierWithGroupSync();

    // ---- The marched pixels around.
    Around a = (Around)0;
    {
        const uint parity = uint(c4(frame, 0x180u).x) & 1u;
        const int2 own = int2(thread.xy >> 1u) + 2;
        [unroll]
        for (uint i = 0u; i < 17u; i += 1u)
        {
            const int2 c = own + HALF_OF_THEM[parity * 17u + i];
            add_neighbour(a, uint(c.y * 8 + c.x), at, depth, limit, far, marched, rules.z);
        }
        [branch]
        if (!(0.0f < a.weight) && !marched && far)
        {
            for (uint k = 0u; k < 8u; k += 1u)
            {
                const int2 c = own + OTHER_HALF[parity * 8u + k];
                add_neighbour(a, uint(c.y * 8 + c.x), at, depth, limit, far, marched, rules.z);
            }
        }
    }
    float3 through = a.best_through;
    float3 light = a.best_light;
    [flatten]
    if (!marched && 0.0f < a.weight)
    {
        const float over = rcp_(a.weight);
        light = float3(lmul(a.light.x, over), lmul(a.light.y, over), lmul(a.light.z, over));
        through = float3(lmul(a.through.x, over), lmul(a.through.y, over), lmul(a.through.z, over));
    }

    // ---- The history.
    float2 middle = float2(fadd(0.5f, at.x), fadd(0.5f, at.y));
    float2 uv = float2(lmul(size.x, middle.x), lmul(size.y, middle.y));
    const float2 last = float2(fadd(a.motion.x, uv.x), fadd(a.motion.y, uv.y));
    float age = 0.0f;
    [branch]
    if (1.0f > last.x && 1.0f > last.y && 0.0f < last.x && 0.0f < last.y && 0.0f < a.sum && !(c4(frame, 0x1d0u).w <= 0.0f))
    {
        History history;
        history.depths = ResourceDescriptorHeap[table_slot(table1, 0x1a0u)];
        history.through = ResourceDescriptorHeap[table_slot(table1, 0x160u)];
        history.light = ResourceDescriptorHeap[table_slot(table1, 0xe0u)];
        const float2 over_size = float2(rcp_(size.z), rcp_(size.w));
        // The Catmull-Rom filter's weights; the two middle ones of each axis are one place between the texels.
        float2 texel = float2(fmad(size.z, last.x, -0.5f), fmad(size.w, last.y, -0.5f));
        float2 whole = float2(floor_(texel.x), floor_(texel.y));
        float2 center = float2(fadd(0.5f, whole.x), fadd(0.5f, whole.y));
        float2 x = float2(fmad(size.z, last.x, fneg(center.x)), fmad(size.w, last.y, fneg(center.y)));
        float2 x2 = float2(fmul(x.x, x.x), fmul(x.y, x.y));
        float2 half_x = float2(fmul(x.x, 0.5f), fmul(x.y, 0.5f));
        float2 bend = float2(fmad(x.x, x.x, fneg(x.x)), fmad(x.y, x.y, fneg(x.y)));
        float2 weight3 = float2(fmul(half_x.x, bend.x), fmul(half_x.y, bend.y));
        float2 weight0 = float2(fmad(x.x, x.x, fneg(fmul(fmad(x.x, x2.x, x.x), 0.5f))), fmad(x.y, x.y, fneg(fmul(fmad(x.y, x2.y, x.y), 0.5f))));
        float2 weight12 = float2(fsub(fmad(fneg(half_x.x), bend.x, 1.0f), weight0.x), fsub(fmad(fneg(half_x.y), bend.y, 1.0f), weight0.y));
        float2 between = float2(
            fmad(fsub(weight12.x, fadd(1.0f, fmad(1.5f, fmul(x2.x, x.x), fneg(fmul(x2.x, 2.5f))))), rcp_(weight12.x), center.x),
            fmad(fsub(weight12.y, fadd(1.0f, fmad(1.5f, fmul(x2.y, x.y), fneg(fmul(x2.y, 2.5f))))), rcp_(weight12.y), center.y));
        const Axis x12 = axis_at(between.x, size.z, over_size.x);
        const Axis y12 = axis_at(between.y, size.w, over_size.y);
        const Axis x0 = axis_at(fadd(-0.5f, whole.x), size.z, over_size.x);
        const Axis y0 = axis_at(fadd(-0.5f, whole.y), size.w, over_size.y);
        const Axis x3 = axis_at(fadd(2.5f, whole.x), size.z, over_size.x);
        const Axis y3 = axis_at(fadd(2.5f, whole.y), size.w, over_size.y);
        const float2 middle_corner = float2(x12.corner, y12.corner);
        const float2 corner_a = float2(x12.corner, y0.corner);
        const float2 corner_b = float2(x0.corner, y12.corner);
        const float2 corner_d = float2(x3.corner, y12.corner);
        const float2 corner_e = float2(x12.corner, y3.corner);
        const Texels texels_a = gather_texels(history, corner_a);
        const Texels texels_b = gather_texels(history, corner_b);
        const Texels texels_c = gather_texels(history, middle_corner);
        const Texels texels_d = gather_texels(history, corner_d);
        const Texels texels_e = gather_texels(history, corner_e);
        Filtered f = (Filtered)0;
        add_place(f, history, texels_a, corner_a, float2(x12.part, y0.part), fmul(weight12.x, weight0.y), depth, limit, far, rules.w);
        add_place(f, history, texels_b, corner_b, float2(x0.part, y12.part), fmul(weight12.y, weight0.x), depth, limit, far, rules.w);
        add_place(f, history, texels_c, middle_corner, float2(x12.part, y12.part), fmul(weight12.y, weight12.x), depth, limit, far, rules.w);
        add_place(f, history, texels_d, corner_d, float2(x3.part, y12.part), fmul(weight12.y, weight3.x), depth, limit, far, rules.w);
        add_place(f, history, texels_e, corner_e, float2(x12.part, y3.part), fmul(weight12.x, weight3.y), depth, limit, far, rules.w);

        // How old the history is there, bilinear.
        float2 corner = float2(fmul(fadd(1.0f, whole.x), over_size.x), fmul(fadd(1.0f, whole.y), over_size.y));
        float2 part = float2(fsub(texel.x, whole.x), fsub(texel.y, whole.y));
        Texels texels_f = texels_c;
        [branch]
        if (any(corner != middle_corner))
        {
            texels_f = gather_texels(history, corner);
        }
        const float4 w = texel_weights(texels_f.depths, texels_f.r, texels_f.g, texels_f.b, part, depth, limit, far, rules.w);
        [branch]
        if (any(0.0f < w))
        {
            const float frames = fmad(3.0f, mix_texels(history.through.GatherAlpha(texel_sampler, corner), normalized(w)), 1.0f);
            [branch]
            if (0.0f < frames)
            {
                const int count = min(int(ceil(frames)) + (marched ? 1 : 0), 4);
                [flatten]
                if (or(0.0f < f.weight, 0.0f > f.weight))
                {
                    const float over = rcp_(f.weight);
                    f.light = float3(fmul(f.light.x, over), fmul(f.light.y, over), fmul(f.light.z, over));
                    f.through = float3(fmul(f.through.x, over), fmul(f.through.y, over), fmul(f.through.z, over));
                }
                const float last_exposure = c1(buffer_view(table_word(table0, 0x1a0u)), 0u);
                const float3 old = max_zero3(f.light);
                const float3 old_light = float3(lmul(last_exposure, old.x), lmul(last_exposure, old.y), lmul(last_exposure, old.z));
                const float over_sum = rcp_(a.sum);
                const Bounded b = bounded(old_light, a.sum_light, a.square_light, over_sum);
                const Bounded c = bounded(max_zero3(f.through), a.sum_through, a.square_through, over_sum);
                // The new value's share by the age; more of it where the history had to be held.
                const float spread = fmad(asfloat(0x3e13a92au), b.deviation.z, fmad(asfloat(0x3ed9999au), b.deviation.x, fmul(b.deviation.y, asfloat(0x3fb72474u))));
                const float share = marched ? fsub(1.0f, rcp_(float(count))) : 1.0f;
                const float held = fsub(abs(fsub(brightness(old_light), brightness(b.value))), spread);
                const float keep = fmad(clamp01(fmul(rcp_(spread), held)), fsub(0.2f, share), share);
                light = float3(
                    fmad(keep, fsub(b.value.x, light.x), light.x),
                    fmad(keep, fsub(b.value.y, light.y), light.y),
                    fmad(keep, fsub(b.value.z, light.z), light.z));
                through = float3(
                    fmad(fsub(c.value.x, through.x), keep, through.x),
                    fmad(fsub(c.value.y, through.y), keep, through.y),
                    fmad(fsub(c.value.z, through.z), keep, through.z));
                age = fmul(asfloat(0x3eaaaaabu), float(count - 1));
            }
        }
    }

    // ---- What lies behind the fog.
    float3 light_all = light;
    float3 through_all = through;
    [branch]
    if (far && (0.0f < through.x || 0.0f < through.y || 0.0f < through.z))
    {
        // The pixel's direction.
        float2 ndc = float2(fmad(uv.x, 2.0f, -1.0f), fmad(uv.y, -2.0f, 1.0f));
        float3 ray = float3(
            fmad(c4(view, 16u).x, ndc.x, fmad(ndc.y, c4(view, 16u).y, c4(view, 16u).z)),
            fmad(c4(view, 28u).x, ndc.x, fmad(ndc.y, c4(view, 28u).y, c4(view, 28u).z)),
            fmad(c4(view, 40u).x, ndc.x, fmad(ndc.y, c4(view, 40u).y, c4(view, 40u).z)));
        float over_ray = rsq_(fmad(ray.z, ray.z, fmad(ray.x, ray.x, fmul(ray.y, ray.y))));
        float3 toward = float3(lmul(over_ray, ray.x), lmul(over_ray, ray.y), lmul(over_ray, ray.z));
        const float4 planet = c4(frame, 0x910u);
        const bool is_sky = depth == fadd(planet.w, planet.w);
        const Bytes suns = buffer_view(table_word(table0, 0x120u));
        const Bytes weather = buffer_view(table_word(table0, 0x100u));
        const Bytes sky_light = buffer_view(table_word(table0, 0x160u));
        const float3 eye = c4(camera, 0xc0u).xyz;
        [branch]
        if (is_sky)
        {
            // The high clouds: a shell around the planet, their picture sampled twice with a little noise.
            const float up = max_zero(toward.z);
            Texture2DArray<float4> noises = ResourceDescriptorHeap[table_slot(table0, 0x960u)];
            const uint2 noise_at = uint2(int2(at)) & 63u;
            const float2 noise = float2(noises.Load(int4(noise_at, 0, 0)).x, noises.Load(int4(noise_at.yx, 0, 0)).x);
            const float turn = float(u1(suns, 0x5f0u) & 15u);
            const float2 shift = c2(weather, 0x258u);
            const float4 shell = c4(frame, 0x520u);
            const float shell_radius = shell.z;
            const float4 cloud = c4(frame, 0x530u);
            const float4 cloud_scale = c4(frame, 0x510u);
            float3 from_planet = float3(fsub(fneg(shift.x), eye.x), fsub(fneg(shift.y), eye.y), fsub(planet.z, eye.z));
            float along = fmad(from_planet.z, toward.z, fmad(from_planet.x, toward.x, fmul(from_planet.y, toward.y)));
            float reach = fsub(sqrt_(fmad(along, along, fsub(shell_radius, fmad(from_planet.z, from_planet.z, fmad(from_planet.x, from_planet.x, fmul(from_planet.y, from_planet.y)))))), along);
            float2 place = float2(fmad(reach, toward.x, fneg(eye.x)), fmad(reach, toward.y, fneg(eye.y)));
            float2 jitter = float2(
                fmad(0.0015f, select(frac(fmad(0.618034f, turn, noise.x)) >= 1.0f, 0.99999994f, frac(fmad(0.618034f, turn, noise.x))), -0.00075f),
                fmad(0.0015f, select(frac(fmad(0.618034f, turn, noise.y)) >= 1.0f, 0.99999994f, frac(fmad(0.618034f, turn, noise.y))), -0.00075f));
            Texture2D<float4> clouds = ResourceDescriptorHeap[table_slot(table0, 0x580u)];
            float cloud_mip = fmul(4.0f, clamp01(fmul(5.0000005f, fsub(0.19999999f, up))));
            const float2 cloud_a = clouds.SampleLevel(cloud_sampler, float2(fmad(2.0f, fmad(cloud_scale.w, place.x, shell.x), jitter.x), fmad(2.0f, fmad(cloud_scale.w, place.y, shell.y), jitter.y)), cloud_mip).xy;
            const float cloud_b = clouds.SampleLevel(cloud_sampler, float2(fmad(cloud_scale.z, place.x, fadd(shell.x, jitter.x)), fmad(cloud_scale.z, place.y, fadd(shell.y, jitter.y))), cloud_mip).z;
            float cover = clamp01(fmad(fmul(cloud_a.y, fsub(1.0f, cloud_b)), cloud.y, fmul(cloud.x, fmul(cloud_a.x, cloud_b))));
            float dense = fmul(cover, cover);

            // Two lights, sun and moon: how the clouds scatter each.
            const float3 light_a = c4(sky, 0x90u).xyz;
            const float3 light_b = c4(sky, 0xa0u).xyz;
            float2 cosine = float2(
                fmad(light_a.z, toward.z, fmad(light_a.x, toward.x, fmul(light_a.y, toward.y))),
                fmad(light_b.z, toward.z, fmad(light_b.x, toward.x, fmul(light_b.y, toward.y))));
            const float2 near_share = c4(frame, 0x470u).xy;
            const float4 lobes = c4(frame, 0x2a0u);
            const float4 air_lobes = c4(frame, 0x2b0u);
            Texture2D<float4> scattering = ResourceDescriptorHeap[table_slot(table0, 0x440u)];
            const Light a_row = light_at(cosine.x);
            const Light b_row = light_at(cosine.y);
            const float3 near_a = scattering.SampleLevel(linear_sampler, float2(a_row.above ? 0.4375f : 0.5625f, a_row.row_near), 0.0f).xyz;
            const float3 near_b = scattering.SampleLevel(linear_sampler, float2(b_row.above ? 0.4375f : 0.5625f, b_row.row_near), 0.0f).xyz;
            const float3 cloud_scatter_a = two_lobes(scattering, lobes, a_row, near_a, near_share, false);
            const float3 cloud_scatter_b = two_lobes(scattering, lobes, b_row, near_b, near_share, true);
            const float3 air_scatter_a = two_lobes(scattering, air_lobes, a_row, near_a, near_share, false);
            const float3 air_scatter_b = two_lobes(scattering, air_lobes, b_row, near_b, near_share, true);
            const float ambient_share = c4(frame, 0x230u).w;
            const float3 sky_color = c4(sky_light, 0x48u).xyz;
            float3 ambient = float3(fmul(sky_color.x, ambient_share), fmul(sky_color.y, ambient_share), fmul(sky_color.z, ambient_share));
            // The forward lobe of the clouds' water, for both lights.
            float wide = fmul(cloud.z, 0.6666667f);
            float rest = fmad(fneg(cloud.z), cloud.z, 1.0f);
            float wide_rest = fmad(fneg(wide), wide, 1.0f);
            float forward_a = fmul(rest, rcp_(exp2_(fmul(1.5f, log2_(fmad(cloud.z, lmul_minus_k(cosine.x, 2.0f), fmad(cloud.z, cloud.z, 1.0f)))))));
            float lobe_a = fmul(fmad(fmul(wide_rest, rcp_(exp2_(fmul(1.5f, log2_(fmad(cloud.z, fneg(fmul(cosine.x, 1.3333334f)), fmad(wide, wide, 1.0f))))))), dense, forward_a), 0.07957747f);
            float lobe_b = fmul(fmad(fmul(wide_rest, rcp_(exp2_(fmul(1.5f, log2_(fmad(fneg(fmul(cosine.y, 1.3333334f)), cloud.z, fmad(wide, wide, 1.0f))))))), dense, fmul(rest, rcp_(exp2_(fmul(1.5f, log2_(fmad(fneg(fadd(cosine.y, cosine.y)), cloud.z, fmad(cloud.z, cloud.z, 1.0f)))))))), 0.07957747f);
            const float floor_ = c4(frame, 0x870u).w;
            const float2 lobe = float2(vmax(floor_, lobe_a), vmax(floor_, lobe_b));

            // What reaches the clouds of both lights.
            Texture1D<float4> air = ResourceDescriptorHeap[table_slot(table0, 0xb20u)];
            const float height = c4(frame, 0x540u).w;
            const float3 air_there = air.SampleLevel(linear_sampler, exp2_(fmul(0.25f, log2_(fmul(height, 0.000125f)))), 0.0f).xyz;
            const float3 sun_color = c4(frame, 0x450u).xyz;
            const float3 tint_a = c4(suns, 0x4d8u).xyz;
            const float3 tint_b = c4(suns, 0x4f0u).xyz;
            const float2 power = c2(suns, 0x4e4u);
            float3 sun = float3(fmul(sun_color.x, air_there.x), fmul(sun_color.y, air_there.y), fmul(sun_color.z, air_there.z));
            float3 sun_a = float3(fmul(tint_a.x, sun.x), fmul(tint_a.y, sun.y), fmul(tint_a.z, sun.z));
            float3 sun_b = float3(fmul(tint_b.x, sun.x), fmul(tint_b.y, sun.y), fmul(tint_b.z, sun.z));

            // The clouds: what they give and what they take.
            const float3 taken = c4(frame, 0x3c0u).xyz;
            const float3 given = c4(frame, 0x360u).xyz;
            float3 cloud_light = float3(
                fmad(power.y, fmul(sun_b.x, fadd(lobe.y, cloud_scatter_b.x)), fmad(power.x, fmul(sun_a.x, fadd(lobe.x, cloud_scatter_a.x)), ambient.x)),
                fmad(power.y, fmul(sun_b.y, fadd(lobe.y, cloud_scatter_b.y)), fmad(power.x, fmul(sun_a.y, fadd(lobe.x, cloud_scatter_a.y)), ambient.y)),
                fmad(power.y, fmul(sun_b.z, fadd(lobe.y, cloud_scatter_b.z)), fmad(power.x, fmul(sun_a.z, fadd(lobe.x, cloud_scatter_a.z)), ambient.z)));
            float3 cloud_taken = float3(fmul(taken.x, dense), fmul(taken.y, dense), fmul(taken.z, dense));
            float3 cloud_given = float3(fmul(fmul(given.x, dense), cloud_light.x), fmul(fmul(given.y, dense), cloud_light.y), fmul(fmul(given.z, dense), cloud_light.z));
            float3 cloud_through = float3(exp2_(fmul(-1.442695f, cloud_taken.x)), exp2_(fmul(-1.442695f, cloud_taken.y)), exp2_(fmul(-1.442695f, cloud_taken.z)));
            float3 behind = float3(fmul(cloud_through.x, through.x), fmul(cloud_through.y, through.y), fmul(cloud_through.z, through.z));
            float3 cloud_sum = float3(
                fmul(cloud_given.x, fsub(1.0f, cloud_through.x)),
                fmul(cloud_given.y, fsub(1.0f, cloud_through.y)),
                fmul(cloud_given.z, fsub(1.0f, cloud_through.z)));
            float3 cloud_over = float3(rcp_(hmax(1e-06f, cloud_taken.x)), rcp_(hmax(1e-06f, cloud_taken.y)), rcp_(hmax(1e-06f, cloud_taken.z)));

            // The air below them, thicker toward the horizon.
            const float4 horizon = c4(frame, 0x4d0u);
            const float3 air_taken_by = c4(frame, 0x3d0u).xyz;
            const float3 air_given_by = c4(frame, 0x370u).xyz;
            float air_lobe = hmax(0.1f, fmul(forward_a, 0.07957747f));
            float thick = fmul(horizon.z, exp2_(lmul(horizon.w, log2_(fsub(1.0f, up)))));
            float3 air_light = float3(
                fmad(power.y, fmul(sun_b.x, fadd(air_lobe, air_scatter_b.x)), fmad(power.x, fmul(sun_a.x, fadd(air_lobe, air_scatter_a.x)), ambient.x)),
                fmad(power.y, fmul(sun_b.y, fadd(air_lobe, air_scatter_b.y)), fmad(power.x, fmul(sun_a.y, fadd(air_lobe, air_scatter_a.y)), ambient.y)),
                fmad(power.y, fmul(sun_b.z, fadd(air_lobe, air_scatter_b.z)), fmad(power.x, fmul(sun_a.z, fadd(air_lobe, air_scatter_a.z)), ambient.z)));
            float3 air_taken = float3(fmul(air_taken_by.x, thick), fmul(air_taken_by.y, thick), fmul(air_taken_by.z, thick));
            float3 air_through = float3(exp2_(fmul(-1.442695f, air_taken.x)), exp2_(fmul(-1.442695f, air_taken.y)), exp2_(fmul(-1.442695f, air_taken.z)));
            float3 air_sum = float3(
                fmul(fmul(fmul(air_given_by.x, fmul(thick, air_light.x)), fsub(1.0f, air_through.x)), rcp_(hmax(1e-06f, air_taken.x))),
                fmul(fmul(fmul(air_given_by.y, fmul(thick, air_light.y)), fsub(1.0f, air_through.y)), rcp_(hmax(1e-06f, air_taken.y))),
                fmul(fmul(fmul(air_given_by.z, fmul(thick, air_light.z)), fsub(1.0f, air_through.z)), rcp_(hmax(1e-06f, air_taken.z))));
            light_all = float3(
                fmad(air_sum.x, behind.x, fmad(fmul(cloud_sum.x, cloud_over.x), through.x, light.x)),
                fmad(air_sum.y, behind.y, fmad(fmul(cloud_sum.y, cloud_over.y), through.y, light.y)),
                fmad(air_sum.z, behind.z, fmad(fmul(cloud_sum.z, cloud_over.z), through.z, light.z)));
            through_all = float3(fmul(air_through.x, behind.x), fmul(air_through.y, behind.y), fmul(air_through.z, behind.z));
        }
        else
        {
            // The water's far surface.
            float3 from_eye = float3(lmul(ray.x, depth), lmul(ray.y, depth), lmul(ray.z, depth));  // the place
            const float over_limit = rcp_(limit);
            const float doubled = fadd(over_limit, over_limit);
            // (an infinity without its sign)
            const float over_limit_up = select((asuint(over_limit) & 0x7fffffffu) == 0x7f800000u, abs(over_limit), over_limit);
            const float doubled_up = select((asuint(doubled) & 0x7fffffffu) == 0x7f800000u, abs(doubled), doubled);
            // from the near water to this one, for the mirror and for the water itself
            float2 fade = float2(
                clamp01(fmul(over_limit_up, depth)),
                clamp01(fmul(doubled_up, fmad(-0.5f, limit, depth))));
            const float2 open = c2(weather, 0x244u);
            const float down = med3_flat(fneg(toward.z), asfloat(0x38d1b717u), 1.0f);

            // The sun's shadow map there.
            const float4 shadow_x = c4(shadow, 0x210u);
            const float4 shadow_y = c4(shadow, 0x220u);
            const float4 shadow_z = c4(shadow, 0x230u);
            float3 in_map = float3(
                fadd(shadow_x.w, fmad(shadow_x.z, from_eye.z, fmad(shadow_x.y, from_eye.y, lmul(shadow_x.x, from_eye.x)))),
                fadd(shadow_y.w, fmad(shadow_y.z, from_eye.z, fmad(shadow_y.y, from_eye.y, lmul(shadow_y.x, from_eye.x)))),
                fadd(shadow_z.w, fmad(shadow_z.z, from_eye.z, fmad(shadow_z.y, from_eye.y, lmul(shadow_z.x, from_eye.x)))));
            float2 from_middle = float2(fmad(in_map.x, 2.0f, -1.0f), fmad(in_map.y, 2.0f, -1.0f));
            float outside = 1.0f;
            float3 moments = 0.0f;
            [branch]
            if (!or(abs(from_middle.y) > 1.0f, abs(from_middle.x) > 1.0f))
            {
                Texture2D<float4> shadow_map = ResourceDescriptorHeap[table_slot(table0, 0x800u)];
                outside = clamp01(fmul(10.0f, fadd(-0.9f, vmax(asfloat(0x7fffffffu & asuint(from_middle.x)), asfloat(0x7fffffffu & asuint(from_middle.y))))));
                moments = shadow_map.SampleLevel(linear_sampler, in_map.xy, 1.0f).xyz;
            }
            float behind_by = max_zero(fmad(moments.y, in_map.z, fneg(moments.x)));
            float lit_there = clamp01(fadd(exp2_(fmul(-1.442695f, vmin(moments.z, behind_by))), open.y));
            float lit = fmad(fsub(open.x, lit_there), outside, lit_there);
            const float rough = c4(frame, 0x920u).w;

            float3 glint = 0.0f;
            float3 spread_light = 0.0f;
            [branch]
            if (0.0f < lit)
            {
                // The light through the clouds: the sun's, and the sky's out of nine terms on a grid.
                const float4 mix_by = c4(weather, 0x108u);
                const float3 grid = c4(weather, 0x7ccu).xyz;
                const float3 axis = c4(weather, 0xecu).xyz;
                const float cloud_exposure = c1(exposures, 8u);
                float2 grid_at = float2(fmad(grid.z, from_eye.x, grid.x), fmad(grid.z, from_eye.y, grid.y));
                Texture2DArray<float4> terms = ResourceDescriptorHeap[table_slot(table0, 0x480u)];
                const float4 t0 = terms.SampleLevel(linear_sampler, float3(grid_at, 0.0f), 0.0f);
                const float4 t1 = terms.SampleLevel(linear_sampler, float3(grid_at, 1.0f), 0.0f);
                const float4 t2 = terms.SampleLevel(linear_sampler, float3(grid_at, 2.0f), 0.0f);
                const float4 t3 = terms.SampleLevel(linear_sampler, float3(grid_at, 3.0f), 0.0f);
                const float4 t4 = terms.SampleLevel(linear_sampler, float3(grid_at, 4.0f), 0.0f);
                const float4 t5 = terms.SampleLevel(linear_sampler, float3(grid_at, 5.0f), 0.0f);
                const float4 t6 = terms.SampleLevel(linear_sampler, float3(grid_at, 6.0f), 0.0f);
                Texture1D<float4> air = ResourceDescriptorHeap[table_slot(table0, 0xb20u)];
                const float3 air_there = air.SampleLevel(linear_sampler, exp2_(fmul(0.25f, log2_(lmulk(fsub(from_eye.z, eye.z), 0.000125f)))), 0.0f).xyz;
                const float sun_share = c1(sky_light, 0x54u);
                const Bytes sun = buffer_view(table_word(table1, 0x00u));
                const float3 sun_at = c4(sun, 0x110u).xyz;
                const float3 sun_color = c4(sun, 0x12cu).xyz;
                float rough2 = hmax(0.001f, fmul(rough, rough));
                float down2 = fmul(down, down);
                float over_lit = rcp_(hmax(0.001f, lit));
                float direct = lmul(mix_by.w, fsub(1.0f, lit));
                float clouded = fmad(fsub(mix_by.x, mix_by.y), lit, mix_by.y);
                float3 clouds_sum = float3(
                    fmad(lmulk(fmad(axis.x, axis.x, fneg(fmul(axis.y, axis.y))), 0.4290426f), t3.w, fmad(fmad(fmul(axis.z, axis.z), 0.7431249f, -0.24770829f), t6.x, fmad(lmul(axis.x, lmulk(axis.y, 0.8580852f)), t5.x, fmad(lmul(axis.z, lmulk(axis.x, 0.8580852f)), t3.x, fmad(lmul(axis.z, lmulk(axis.y, 0.8580852f)), t4.x, fmad(lmulk(axis.x, 1.0233277f), t0.w, fmad(lmulk(axis.y, 1.0233277f), t1.x, fmad(lmulk(axis.z, 1.0233277f), t2.x, lmulk(t0.x, 0.88622755f))))))))),
                    fmad(lmulk(fmad(axis.x, axis.x, fneg(fmul(axis.y, axis.y))), 0.4290426f), t4.w, fmad(fmad(fmul(axis.z, axis.z), 0.7431249f, -0.24770829f), t6.y, fmad(lmul(axis.x, lmulk(axis.y, 0.8580852f)), t5.y, fmad(lmul(axis.z, lmulk(axis.x, 0.8580852f)), t3.y, fmad(lmul(axis.z, lmulk(axis.y, 0.8580852f)), t4.y, fmad(lmulk(axis.x, 1.0233277f), t1.w, fmad(lmulk(axis.y, 1.0233277f), t1.y, fmad(lmulk(axis.z, 1.0233277f), t2.y, lmulk(t0.y, 0.88622755f))))))))),
                    fmad(lmulk(fmad(axis.x, axis.x, fneg(fmul(axis.y, axis.y))), 0.4290426f), t5.w, fmad(fmad(fmul(axis.z, axis.z), 0.7431249f, -0.24770829f), t6.z, fmad(lmul(axis.x, lmulk(axis.y, 0.8580852f)), t5.z, fmad(lmul(axis.z, lmulk(axis.x, 0.8580852f)), t3.z, fmad(lmul(axis.z, lmulk(axis.y, 0.8580852f)), t4.z, fmad(lmulk(axis.x, 1.0233277f), t2.w, fmad(lmulk(axis.y, 1.0233277f), t1.z, fmad(lmulk(axis.z, 1.0233277f), t2.z, lmulk(t0.z, 0.88622755f))))))))));
                float3 half_way = float3(fsub(fneg(toward.x), sun_at.x), fsub(fneg(toward.y), sun_at.y), fsub(fneg(toward.z), sun_at.z));  // from the sun and the eye
                float over_half = rsq_(fmad(half_way.z, half_way.z, fmad(half_way.x, half_way.x, fmul(half_way.y, half_way.y))));
                float3 sun_light = float3(lmul(sun_share, sun_color.x), lmul(sun_share, sun_color.y), lmul(sun_share, sun_color.z));
                float3 sky_part = float3(
                    lmul(mix_by.z, max_zero(lmul(cloud_exposure, clouds_sum.x))),
                    lmul(mix_by.z, max_zero(lmul(cloud_exposure, clouds_sum.y))),
                    lmul(mix_by.z, max_zero(lmul(cloud_exposure, clouds_sum.z))));
                float sun_up = clamp01(fneg(sun_at.z));
                float3 falls = float3(
                    fmad(direct, fmad(fneg(sun_light.x), air_there.x, lmul(sky_part.x, over_lit)), lmul(sun_light.x, air_there.x)),
                    fmad(direct, fmad(fneg(sun_light.y), air_there.y, lmul(sky_part.y, over_lit)), lmul(sun_light.y, air_there.y)),
                    fmad(direct, fmad(fneg(sun_light.z), air_there.z, lmul(sky_part.z, over_lit)), lmul(sun_light.z, air_there.z)));
                float half_down = lmul(over_half, half_way.z);
                float half_up = clamp01(half_down);
                float wide = rough2;
                float masked = 0.0f;
                [branch]
                if (0.0f < clouded)
                {
                    const float widened = hmax(0.01f, fmul(fmad(clouded, fsub(1.0f, rough), rough), fmad(clouded, fsub(1.0f, rough), rough)));
                    float slant = lmul(down, lmul(rsq_(fsub(1.0f, down2)), rcp_(widened)));
                    float fit = fmad(fmad(slant, 0.598172f, 0.812993f), slant, 1.46523f);
                    masked = select(1.6f > slant, lmul(fmad(fmad(slant, 0.160632f, -0.502758f), slant, 0.413333f), rcp_(lmul(fit, slant))), 0.0f);
                    wide = widened;
                }
                else
                {
                    masked = sqrt_(fmad(down2, fmad(fneg(rough2), rough2, 1.0f), fmul(rough2, rough2)));
                }
                float wide2 = fmul(wide, wide);
                float half2 = fmul(half_up, half_up);
                float over_wide2 = rcp_(hmax(0.0001f, wide2));
                float over_half2 = rcp_(hmax(0.0001f, half2));
                float slant_sun = lmul(sun_up, lmul(rsq_(fmad(fneg(sun_up), sun_up, 1.0f)), rcp_(wide)));
                float bump = exp2_(fmul(1.442695f, fmad(over_wide2, fneg(over_half2), over_wide2)));
                float fit_sun = fmad(fmad(slant_sun, 0.598172f, 0.812993f), slant_sun, 1.46523f);
                float facing = fsub(1.0f, clamp01(fmad(fneg(sun_at.z), half_down, fmad(fneg(sun_at.x), lmul(over_half, half_way.x), fneg(lmul(sun_at.y, lmul(over_half, half_way.y)))))));
                float shadowing = fadd(fadd(1.0f, masked), select(1.6f > slant_sun, lmul(fmad(fmad(slant_sun, 0.160632f, -0.502758f), slant_sun, 0.413333f), rcp_(lmul(fit_sun, slant_sun))), 0.0f));
                float below = lmul(lmul(lmulk(down, 4.0f), sun_up), shadowing);
                float spread = lmul(fmul(fadd(lmul(fmul(0.31830987f, sun_up), over_wide2), 0.0f), fmul(over_half2, over_half2)), bump);
                float mirror = fmad(fmul(fmul(fmul(facing, facing), fmul(facing, facing)), facing), 0.98f, 0.02f);
                float3 arriving = float3(fadd(lmul(falls.x, lit), 0.0f), fadd(lmul(falls.y, lit), 0.0f), fadd(lmul(falls.z, lit), 0.0f));
                float strength = lmul(spread, rcp_(hmax(0.0001f, below)));
                glint = float3(lmul(fmul(arriving.x, mirror), strength), lmul(fmul(arriving.y, mirror), strength), lmul(fmul(arriving.z, mirror), strength));
                spread_light = float3(fmul(arriving.x, 0.07957747f), fmul(arriving.y, 0.07957747f), fmul(arriving.z, 0.07957747f));
            }
            // The sky's mirror.
            Texture2D<float4> mirror_table = ResourceDescriptorHeap[table_slot(table0, 0x660u)];
            const float2 mirror_terms = mirror_table.SampleLevel(table_sampler, float2(down, rough), 0.0f).xy;
            Texture2D<float4> sky_picture = ResourceDescriptorHeap[table_slot(table0, 0x4e0u)];
            float over_view = rsq_(fmad(abs(toward.z), abs(toward.z), fmad(toward.x, toward.x, fmul(toward.y, toward.y))));
            float over_fold = rcp_(fmad(abs(toward.z), over_view, 1.0f));
            float fold = lmul(over_view, over_fold);
            const float3 mirrored = sky_picture.SampleLevel(cloud_sampler, float2(fmad(lmul(toward.x, fold), 0.5f, 0.5f), fmad(lmul(toward.y, fold), 0.5f, 0.5f)), 0.0f).xyz;
            const float mirror_exposure = c1(exposures, 8u);
            float mirror_share = fmad(0.98f, mirror_terms.x, lmulk(mirror_terms.y, 0.02f));
            const float3 mirror_light = float3(
                fmad(mirror_exposure, mirrored.x, glint.x),
                fmad(mirror_exposure, mirrored.y, glint.y),
                fmad(mirror_exposure, mirrored.z, glint.z));

            // What the water takes and gives, out of two maps: a near one laid over the wide one.
            const float4 water = c4(frame, 0x730u);
            const uint water_flags = asuint(water.w);
            const float3 water_given = c4(frame, 0x740u).xyz;
            float3 takes = water.xyz;
            float3 gives = water_given;
            [branch]
            if ((water_flags & 8u) != 0u)
            {
                const float4 wide_map = c4(maps, 0x00u);
                const float4 near_map = c4(maps, 0x10u);
                const float2 near_at = float2(
                    lmul(fsub(fmad(ray.x, depth, fneg(eye.x)), near_map.x), rcp_(near_map.z)),
                    fmad(fneg(fsub(fmad(ray.y, depth, fneg(eye.y)), near_map.y)), rcp_(near_map.w), 1.0f));
                const float2 wide_at = float2(
                    lmul(fsub(fmad(ray.x, depth, fneg(eye.x)), wide_map.x), rcp_(wide_map.z)),
                    fmad(fneg(fsub(fmad(ray.y, depth, fneg(eye.y)), wide_map.y)), rcp_(wide_map.w), 1.0f));
                Texture2D<float4> near_takes = ResourceDescriptorHeap[table_slot(table0, 0x7e0u)];
                Texture2D<float4> wide_takes = ResourceDescriptorHeap[table_slot(table0, 0x360u)];
                Texture2D<float4> near_gives = ResourceDescriptorHeap[table_slot(table0, 0xba0u)];
                Texture2D<float4> wide_gives = ResourceDescriptorHeap[table_slot(table0, 0x2a0u)];
                const float4 takes_near = near_takes.SampleLevel(linear_sampler, near_at, 0.0f);
                const float4 takes_wide = wide_takes.SampleLevel(linear_sampler, wide_at, 0.0f);
                const float4 gives_near = near_gives.SampleLevel(linear_sampler, near_at, 0.0f);
                const float4 gives_wide = wide_gives.SampleLevel(linear_sampler, wide_at, 0.0f);
                float edge = clamp01(fmul(5.0000005f, fadd(-0.8f, vmax(clamp01(fmul(abs(fsub(fmad(near_map.z, -0.5f, fmad(ray.x, depth, fneg(eye.x))), near_map.x)), rcp_(lmulk(near_map.z, 0.5f)))), clamp01(fmul(abs(fsub(fmad(near_map.w, -0.5f, fmad(ray.y, depth, fneg(eye.y))), near_map.y)), rcp_(lmulk(near_map.w, 0.5f))))))));
                float to_wide = fmul(fmul(edge, edge), fadd(fmul(-2.0f, edge), 3.0f));
                takes = float3(
                    lmul(fmad(to_wide, fsub(takes_wide.x, takes_near.x), takes_near.x), fmad(to_wide, fsub(takes_wide.w, takes_near.w), takes_near.w)),
                    lmul(fmad(to_wide, fsub(takes_wide.y, takes_near.y), takes_near.y), fmad(to_wide, fsub(takes_wide.w, takes_near.w), takes_near.w)),
                    lmul(fmad(to_wide, fsub(takes_wide.z, takes_near.z), takes_near.z), fmad(to_wide, fsub(takes_wide.w, takes_near.w), takes_near.w)));
                gives = float3(
                    lmul(fmad(to_wide, fsub(gives_wide.x, gives_near.x), gives_near.x), fmad(to_wide, fsub(gives_wide.w, gives_near.w), gives_near.w)),
                    lmul(fmad(to_wide, fsub(gives_wide.y, gives_near.y), gives_near.y), fmad(to_wide, fsub(gives_wide.w, gives_near.w), gives_near.w)),
                    lmul(fmad(to_wide, fsub(gives_wide.z, gives_near.z), gives_near.z), fmad(to_wide, fsub(gives_wide.w, gives_near.w), gives_near.w)));
            }
            [flatten]
            if ((water_flags & 40u) == 40u)
            {
                takes = float3(lmul(water.x, takes.x), lmul(water.y, takes.y), lmul(water.z, takes.z));
                gives = float3(lmul(water_given.x, gives.x), lmul(water_given.y, gives.y), lmul(water_given.z, gives.z));
            }
            [branch]
            if ((water_flags & 16u) != 0u)
            {
                const float4 deep = c4(frame, 0x700u);
                const float3 deep_given = c4(frame, 0x710u).xyz;
                takes = float3(fmad(deep.w, fsub(deep.x, takes.x), takes.x), fmad(deep.w, fsub(deep.y, takes.y), takes.y), fmad(deep.w, fsub(deep.z, takes.z), takes.z));
                gives = float3(
                    fmad(deep.w, fsub(deep_given.x, gives.x), gives.x),
                    fmad(deep.w, fsub(deep_given.y, gives.y), gives.y),
                    fmad(deep.w, fsub(deep_given.z, gives.z), gives.z));
            }
            const float3 sky_color = c4(sky_light, 0x48u).xyz;
            const float2 fog = c4(frame, 0xa10u).xy;
            float3 densest = float3(vmax(gives.x, takes.x), vmax(gives.y, takes.y), vmax(gives.z, takes.z));
            float2 parts = float2(lmul(mirror_share, fade.x), lmul(fsub(1.0f, mirror_share), fade.y));  // the mirror's and the water's
            float3 lit_water = float3(
                fmad(0.07957747f, sky_color.x, spread_light.x),
                fmad(0.07957747f, sky_color.y, spread_light.y),
                fmad(0.07957747f, sky_color.z, spread_light.z));
            float3 filled = float3(lmul(fsub(1.0f, exp2_(fmul(-1442.6951f, densest.x))), takes.x), lmul(lit_water.y, takes.y), lmul(lit_water.z, takes.z));
            float3 water_light = float3(
                lmul(lmul(filled.x, lit_water.x), rcp_(hmax(1e-06f, densest.x))),
                lmul(lmul(filled.y, fsub(1.0f, exp2_(fmul(-1442.6951f, densest.y)))), rcp_(hmax(1e-06f, densest.y))),
                lmul(lmul(filled.z, fsub(1.0f, exp2_(fmul(-1442.6951f, densest.z)))), rcp_(hmax(1e-06f, densest.z))));
            float fogged = hmax(0.05f, clamp01(fmad(depth, fog.x, fog.y)));
            light_all = float3(
                fmad(lmul(fmad(parts.y, water_light.x, lmul(parts.x, mirror_light.x)), through.x), fogged, light.x),
                fmad(lmul(fmad(parts.y, water_light.y, lmul(parts.x, mirror_light.y)), through.y), fogged, light.y),
                fmad(lmul(fmad(parts.y, water_light.z, lmul(parts.x, mirror_light.z)), through.z), fogged, light.z));
            through_all = 0.0f;
        }
    }

    // ---- The targets.
    const float store_exposure = c1(exposures, 4u);
    const float3 stored_light = float3(lmul(store_exposure, light.x), lmul(store_exposure, light.y), lmul(store_exposure, light.z));
    const float3 stored_all = float3(lmul(store_exposure, light_all.x), lmul(store_exposure, light_all.y), lmul(store_exposure, light_all.z));
    const bool packed = (asuint(c4(frame, 0x960u).w) & 32u) != 0u;
    [branch]
    if (packed)
    {
        RWTexture2D<float4> light_target = ResourceDescriptorHeap[table_slot(table1, 0x300u)];
        RWTexture2D<float4> all_target = ResourceDescriptorHeap[table_slot(table1, 0x2c0u)];
        light_target[pixel] = asfloat(pack_light(stored_light)).xxxx;
        all_target[pixel] = asfloat(pack_light(stored_all)).xxxx;
    }
    else
    {
        RWTexture2D<float4> light_target = ResourceDescriptorHeap[table_slot(table1, 0x2e0u)];
        RWTexture2D<float4> all_target = ResourceDescriptorHeap[table_slot(table1, 0x260u)];
        light_target[pixel] = float4(stored_light, 0.0f);
        all_target[pixel] = float4(stored_all, 0.0f);
    }
    RWTexture2D<float4> nothing_target = ResourceDescriptorHeap[table_slot(table1, packed ? 0x240u : 0x2a0u)];
    RWTexture2D<float4> through_target = ResourceDescriptorHeap[table_slot(table1, 0x220u)];
    RWTexture2D<float4> through_all_target = ResourceDescriptorHeap[table_slot(table1, 0x320u)];
    RWTexture2D<float4> whole_target = ResourceDescriptorHeap[table_slot(table1, 0x280u)];
    nothing_target[pixel] = 0.0f;
    through_target[pixel] = float4(through, age);
    through_all_target[pixel] = float4(through_all, age);
    whole_target[pixel] = 1.0f;
}
