// The bloom's downsampling step: CS_BloomDownsampleKaris (93cbd0fbe56c13e3) and, with BLOOM_OPTICAL_MASK,
// CS_BloomDownsampleKarisWithOpticalMask (84cab312955c0693). One source for both: the second program is the
// first, instruction for instruction up to the clamp of the result (0x1d0-0x4f0 there, 0x1d0-0x4e8 here), with
// a tint from the lens' optical mask after it.
//
// Both are installed. The pass's constants (table 1 +0x80) can be read two ways (table_constants.hlsli): plain,
// through the table's list and the view heap, and direct, through a root view of their own as the translation
// reads them. Card time a dispatch, RTX 4080 SUPER, half-float source and target, translation -> plain form,
// direct form (crates/larp-gpu/tests/bloom_karis_replacement.rs, LARP_REPL_TIME=1; 15 interleaved rounds):
//   93cbd0fb  1280 x 720 0.0362 -> 0.0258, 0.0273 ms; 640 x 360 0.0103 -> 0.0082, 0.0085; 320 x 180 0.0038 ->
//             0.0030, 0.0030; 160 x 90 0.0025 -> 0.0021, 0.0021; 80 x 45 0.0020 -> 0.0018, 0.0017.
//             Two rows of constants a thread: the direct form is no faster (5 % slower at the large sizes), so
//             its main file names no direct view and only the plain form is built.
//   84cab312  1280 x 720 0.0455 -> 0.0475, 0.0395 ms; 640 x 360 0.0125 -> 0.0136, 0.0113; 320 x 180 0.0045 ->
//             0.0047, 0.0039. The mask reads 11 rows of constants a thread: through the lists that costs more
//             than the rest of the file saves (plain 1.04 to 1.09 of the translation), on the root view the
//             file takes 0.87 to 0.90. Its main file names the view, so the direct form is what runs; the plain
//             form runs only where the layer cannot give the direct one (LARP_REPLACE_DIRECT=0, no room in the
//             root signature), and is then that 4 to 9 % slower than the translation.
//
// What the pass computes. The target is half the size of the source. For target pixel p (centre c = p + 0.5 in
// target pixels) it takes the 13 taps of the usual wide downsample, each a bilinear sample of the source:
//
//     A(-1,-1)   A(0,-1)   A(1,-1)          A(dx, dy) at c + (dx, dy): the centres of the 3 x 3 pixels around p
//          B(0,0)     B(1,0)                B(dx, dy) at p + (dx, dy): the corners of p
//     A(-1, 0)   A(0, 0)   A(1, 0)
//          B(0,1)     B(1,1)
//     A(-1, 1)   A(0, 1)   A(1, 1)
//
// Each tap is weighted against fireflies by its brightness (Karis): w = 1 / (1 + k * luma(exposure * colour)).
// The four taps of each of five boxes are averaged with those weights: the centre box (the four B) counts a
// half, the four corner boxes (A(0,0) with its three neighbours towards a corner) an eighth each. The result,
// 0 if not finite and else held to 0..65535, is scaled by a colour and stored with a constant alpha.
//
// How the console does it: a group of 16 x 16 threads covers 14 x 14 target pixels and a border of one. Every
// thread takes the two taps of its own pixel, A(0,0) and B(0,0), and puts colour * w and w into group memory
// (0x18-0x1b8); after a barrier (0x1c4) the 14 x 14 inner threads read their neighbours' (0x1d0-0x4a0). So a
// tap is sampled once, not once per pixel that uses it.
//
// This file does it the console's way, in the console's group, with one thing left out: the corner tap of
// the group's first row and column, which no thread reads, is not sampled. The other way was written and
// timed as well: every thread of a group of 14 x 14 sampling its own 13 taps, with no group memory, no
// barrier and no border threads. It gave the same bits and was slower: 0.95 of the translation's time for
// 93cbd0fb where this form takes 0.74 to 0.90, and 1.16 for 84cab312.
//
// Float order: every sum and product is the console's, in its order and fusion (console_float.hlsli).
//
// The interface is the translation's: user data b0 space0, 8 dwords (4: table 0, 5: table 1); t252, t253
// space1; one immediate sampler s0 space0 (bilinear, clamped); views from the heap:
//   table 0 +0x80   a buffer; its first dword is the exposure the weights see (0xb8)
//   table 1 +0x00   BLOOM_OPTICAL_MASK: the mask's parameters, a texture read at texels (2, 0) and (3, 0)
//   table 1 +0x20   the source
//   table 1 +0x40   the target
//   table 1 +0x80   the pass's constants (a constant view): +0x00 the colour scale and alpha, +0x10 the source
//                   texel in target pixels' uv (1 / target size), +0x1c the weight's k; the mask's from +0x20

#include "view_heap_layout.hlsli"
#include "console_float.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };   // ud[1].x table 0 (dword 4), .y table 1 (dword 5)

SamplerState bilinear_clamp : register(s0, space0);
ByteAddressBuffer table_lists : register(t252, space1);
ByteAddressBuffer view_shifts : register(t253, space1);

static const uint MAX_BYTE = 2147483584u;

// The heap slot of the list entry for byte b of a table (its user-data dword's value).
uint list_word(uint table, uint b) { return table_lists.Load(((table + b) >> 5u) << 2u); }

// The luma weights the console multiplies by (0xf0-0x130).
static const float LUMA_R = asfloat(0x3e59999au);   // 0.2125
static const float LUMA_G = asfloat(0x3f372474u);   // 0.7154
static const float LUMA_B = asfloat(0x3d93a92au);   // 0.0721
// The largest value stored (0x4b8).
static const float BLOOM_MAX = asfloat(0x477fff00u); // 65535

struct Pass
{
    Texture2D<float4> source;
    float2 texel;       // +0x10, +0x14
    float karis;        // +0x1c
    float exposure;     // table 0 +0x80, dword 0
};

// One tap: the bilinear sample at target-pixel position `at` (0x94-0xac), as (colour * w, w) (0xd8-0x19c).
float4 weighted_tap(Pass pass, float2 at)
{
    float2 uv = float2(mul_legacy(pass.texel.x, at.x), mul_legacy(pass.texel.y, at.y));
    float3 colour = pass.source.SampleLevel(bilinear_clamp, uv, 0.0f).rgb;
    float luma = mul_legacy(LUMA_G, mul_legacy(pass.exposure, colour.g));
    luma = fmad(LUMA_R, mul_legacy(pass.exposure, colour.r), luma);
    luma = fmad(LUMA_B, mul_legacy(pass.exposure, colour.b), luma);
    float w = rcp_(fmad(pass.karis, luma, 1.0f));
    return float4(mul_legacy(w, colour.r), mul_legacy(w, colour.g), mul_legacy(w, colour.b), w);
}

// The sum of a box's four taps in the console's order, ((first + own) + third) + fourth, then the weighted
// colours over the weights' sum.
float4 box_sum(float4 first, float4 own, float4 third, float4 fourth)
{
    precise float4 s = first + own;
    s = s + third;
    s = s + fourth;
    return s;
}

// The 13 taps into the pixel's colour (0x254-0x4f8): a[(dy + 1) * 3 + dx + 1] = A(dx, dy), b[dy * 2 + dx] =
// B(dx, dy).
float3 downsample(float4 a[9], float4 b[4])
{
    float4 own = a[4];
    float4 centre = box_sum(b[2], b[0], b[1], b[3]);
    float4 up_left = box_sum(a[0], own, a[1], a[3]);
    float4 up_right = box_sum(a[1], own, a[2], a[5]);
    float4 down_left = box_sum(a[3], own, a[6], a[7]);
    float4 down_right = box_sum(a[5], own, a[7], a[8]);
    float centre_w = rcp_(centre.w);
    float up_left_w = rcp_(up_left.w);
    float up_right_w = rcp_(up_right.w);
    float down_left_w = rcp_(down_left.w);
    float down_right_w = rcp_(down_right.w);
    float3 colour;
    [unroll]
    for (uint c = 0u; c < 3u; c += 1u)
    {
        // (0x3d8, 0x3e0, 0x478: the product, halved)
        float half_centre = fmul(mul_legacy(centre[c], centre_w), 0.5f);
        float corners = mul_legacy(up_left[c], up_left_w);
        corners = fmad(up_right[c], up_right_w, corners);
        corners = fmad(down_left[c], down_left_w, corners);
        corners = fmad(down_right[c], down_right_w, corners);
        colour[c] = fmad(0.125f, corners, half_centre);
    }
    // 0x4a0-0x4f8: nothing unless all three are finite; held to 0..65535.
    bool finite = is_finite(colour.r) && is_finite(colour.g) && is_finite(colour.b);
    float3 held = float3(med3_f32(colour.r, 0.0f, BLOOM_MAX), med3_f32(colour.g, 0.0f, BLOOM_MAX), med3_f32(colour.b, 0.0f, BLOOM_MAX));
    return finite ? held : float3(0.0f, 0.0f, 0.0f);
}

// The pass's constants: a constant view of table 1, read as raw bytes (README "Descriptors").
struct Constants
{
    ByteAddressBuffer bytes;
    uint entry;         // the list's dword for the view
};

#ifdef LARP_DIRECT_CONSTANTS
// The direct form: the constants on a root view of their own (t128 space1, named with LARP_DIRECT_VIEW in the
// program's main file), as the translation reads them.
float4 constants_row(Constants k, uint offset) { return asfloat(larp_direct_128.Load4(offset)); }
float constants_float(Constants k, uint offset) { return asfloat(larp_direct_128.Load(offset)); }
#else
float constants_float(Constants k, uint offset)
{
    bool placed = (k.entry >> 31u) != 0u;
    return asfloat(k.bytes.Load(placed ? min((k.entry << 4u) + offset, MAX_BYTE) : offset));
}
float4 constants_row(Constants k, uint offset)
{
    bool placed = (k.entry >> 31u) != 0u;
    return asfloat(k.bytes.Load4(placed ? min((k.entry << 4u) + offset, MAX_BYTE) : offset));
}
#endif

#ifdef BLOOM_OPTICAL_MASK
// One of the mask's two colour ramps along a screen axis, at coordinate `at` (0..1 over the target):
// three colours, each a parameter texel's channel scaled and offset and held above a floor (0x500-0x570); the
// middle one pulled towards the mean of the outer two (0x578-0x5c4); then low -> middle over a first stretch
// of the axis, middle -> high over a second one, and low -> that along the whole axis (0x5d8-0x768).
struct Ramp
{
    float3 scale;       // per colour: low, middle, high
    float3 low, middle, high;   // the offsets
    float pull;
    float first_scale, first_offset;            // the first stretch: saturate(offset + saturate(scale * at))
    float second_start, second_scale, second_cut; // the second: saturate(saturate(scale * saturate(at - start)) - cut)
};

float3 ramp_at(Ramp ramp, float3 texel, float floor_, float at)
{
    float first = clamp01(fadd(ramp.first_offset, clamp01(mul_legacy(ramp.first_scale, at))));
    float second = clamp01(fsub(clamp01(mul_legacy(ramp.second_scale, clamp01(fsub(at, ramp.second_start)))), ramp.second_cut));
    float3 tint;
    [unroll]
    for (uint c = 0u; c < 3u; c += 1u)
    {
        float low = vmax(floor_, fmad(ramp.scale.x, texel.r, ramp.low[c]));
        float middle = vmax(floor_, fmad(ramp.scale.y, texel.g, ramp.middle[c]));
        float high = vmax(floor_, fmad(ramp.scale.z, texel.b, ramp.high[c]));
        middle = fmad(ramp.pull, fmad(fadd(high, low), 0.5f, fneg(middle)), middle);
        low = fmad(fsub(middle, low), first, low);
        middle = fmad(fsub(high, middle), second, middle);
        tint[c] = fmad(fsub(middle, low), at, low);
    }
    return tint;
}

// The lens' tint at the pixel's centre `uv` (0x4b0-0x780): the product of a ramp down the screen (parameter
// texel (2, 0)) and one across it (texel (3, 0)).
void optical_mask(Constants k, Texture2D<float4> parameters, float2 uv, out float3 down, out float3 across)
{
    float4 k20 = constants_row(k, 0x20u), k30 = constants_row(k, 0x30u), k40 = constants_row(k, 0x40u), k50 = constants_row(k, 0x50u);
    float4 k60 = constants_row(k, 0x60u), k70 = constants_row(k, 0x70u), k80 = constants_row(k, 0x80u), k90 = constants_row(k, 0x90u);
    float4 ka0 = constants_row(k, 0xa0u);
    float floor_ = constants_float(k, 0xb0u);   // (the last constant read: the view's bytes end at +0xb4)
    Ramp v;
    v.scale = float3(k50.z, k50.w, k60.x);
    v.low = k20.xyz;
    v.middle = k30.xyz;
    v.high = k40.xyz;
    v.pull = ka0.z;
    v.first_scale = k50.y;
    v.first_offset = k20.w;
    v.second_start = k30.w;
    v.second_scale = k50.x;
    v.second_cut = k40.w;
    Ramp u;
    u.scale = float3(k90.w, ka0.x, ka0.y);
    u.low = k60.yzw;
    u.middle = k70.yzw;
    u.high = k80.yzw;
    u.pull = ka0.w;
    u.first_scale = k90.z;
    u.first_offset = k70.x;
    u.second_start = k80.x;
    u.second_scale = k90.y;
    u.second_cut = k90.x;
    down = ramp_at(v, parameters.Load(int3(2, 0, 0)).rgb, floor_, uv.y);
    across = ramp_at(u, parameters.Load(int3(3, 0, 0)).rgb, floor_, uv.x);
}
#endif

// A(0,0) and B(0,0) of the group's 16 x 16 pixels, thread y * 16 + x: (colour * w, w). (The console keeps the
// weights at bytes 0 and 0x400 and the colours at 0x800 and 0x1400 of its group memory.)
groupshared float4 centre_taps[256];
groupshared float4 corner_taps[256];

[numthreads(16, 16, 1)]
void main(uint3 group : SV_GroupID, uint3 thread : SV_GroupThreadID)
{
    uint table0 = ud[1u].x;
    uint table1 = ud[1u].y;

    Constants k;
#ifdef LARP_DIRECT_CONSTANTS
    k.entry = 0u;
    k.bytes = larp_direct_128;
#else
    k.entry = list_word(table1, 0x80u);
    ByteAddressBuffer k_bytes = ResourceDescriptorHeap[min((k.entry >> 31u) != 0u ? HEAP_VIEW_SLOT : k.entry, NULL_SLOT)];
    k.bytes = k_bytes;
#endif
    float4 k10 = constants_row(k, 0x10u);

    Pass pass;
    Texture2D<float4> source = ResourceDescriptorHeap[min(list_word(table1, 0x20u), NULL_SLOT)];
    pass.source = source;
    pass.texel = k10.xy;
    pass.karis = k10.w;
    uint exposure_slot = list_word(table0, 0x80u);
    ByteAddressBuffer exposure_view = ResourceDescriptorHeap[min(exposure_slot, NULL_SLOT)];
    pass.exposure = asfloat(exposure_view.Load(view_shifts.Load(min(exposure_slot, 2097151u) << 2u)));

    float4 a[9];
    float4 b[4];
    // 0x24-0x40: the group's pixels begin one before its 14 x 14 (v_add3_u32 .., -1).
    int2 pixel = int2(group.xy * 14u + thread.xy) - 1;
    uint own = thread.y * 16u + thread.x;       // 0x11c
    float2 corner = float2(float(pixel.x), float(pixel.y));
    float4 tap_a = weighted_tap(pass, float2(fadd(0.5f, corner.x), fadd(0.5f, corner.y)));
    centre_taps[own] = tap_a;
    // The corner tap of the group's first row and column is read by no thread (a pixel reads its own, its
    // right and lower neighbours' and the one diagonally below): the console samples and stores it all the
    // same (0xac, 0x1a8-0x1b8); here those 31 threads leave it out.
    float4 tap_b = 0.0f;
    if (thread.x != 0u && thread.y != 0u)
    {
        tap_b = weighted_tap(pass, corner);
        corner_taps[own] = tap_b;
    }
    GroupMemoryBarrierWithGroupSync();          // 0x1c4
    // 0x80, 0xc0-0xd0, 0x104-0x164: the border's threads end here.
    if (thread.x == 0u || thread.y == 0u || thread.x > 14u || thread.y > 14u)
        return;
    [unroll]
    for (int dy = -1; dy <= 1; dy += 1)
    {
        [unroll]
        for (int dx = -1; dx <= 1; dx += 1)
            a[(dy + 1) * 3 + dx + 1] = (dx == 0 && dy == 0) ? tap_a : centre_taps[int(own) + dy * 16 + dx];
    }
    b[0] = tap_b;
    b[1] = corner_taps[own + 1u];
    b[2] = corner_taps[own + 16u];
    b[3] = corner_taps[own + 17u];

    float3 colour = downsample(a, b);
    float4 scale = constants_row(k, 0x0u);
    float3 scaled = float3(mul_legacy(scale.r, colour.r), mul_legacy(scale.g, colour.g), mul_legacy(scale.b, colour.b));
#ifdef BLOOM_OPTICAL_MASK
    // The mask is taken at the pixel's centre, A(0,0)'s coordinates (0x9c, 0xa0).
    float2 uv = float2(mul_legacy(pass.texel.x, fadd(0.5f, float(pixel.x))), mul_legacy(pass.texel.y, fadd(0.5f, float(pixel.y))));
    Texture2D<float4> parameters = ResourceDescriptorHeap[min(list_word(table1, 0x0u), NULL_SLOT)];
    float3 down, across;
    optical_mask(k, parameters, uv, down, across);
    // 0x764-0x780: colour * scale, * the ramp down the screen, * the ramp across it.
    scaled = float3(mul_legacy(mul_legacy(scaled.r, down.r), across.r), mul_legacy(mul_legacy(scaled.g, down.g), across.g), mul_legacy(mul_legacy(scaled.b, down.b), across.b));
#endif
    RWTexture2D<float4> target = ResourceDescriptorHeap[min(list_word(table1, 0x40u), NULL_SLOT)];
    target[uint2(pixel)] = float4(scaled, scale.a);
}
