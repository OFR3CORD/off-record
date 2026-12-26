// The see-through layer's Gaussian blur: CS_AlphaTransmissionBlurGaussianX (3d002bca51069e01) and, with
// BLUR_VERTICAL, CS_AlphaTransmissionBlurGaussianY (f753697c1c03772b). The two programs are one source: the
// second is the first with x and y exchanged, instruction for instruction.
//
// What the pass computes. For each pixel of the target, 13 texels of the source along the blur's axis (the
// pixel's own and six to either side, held inside the image), each weighted against fireflies as the bloom
// weights its taps: the colour times an exposure, w = 1 / (1 + k * luma), colour * w * a scale. A texel
// whose scaled colour is zero in all three channels counts no weight. The 13 are summed with a Gaussian's
// weights (0.1825 at the centre, a literal at 0x380, down to 0.0042 six texels away, from a table after
// the code, 0x590; together 0.997), colour and
// weight alike, and the colour's sum is divided by the weights' sum, held above a small value. Alpha is 1.
// The sums are made in half floats.
//
// How the console does it: a group of 8 x 8 threads, one console wave, covers 8 x 8 pixels. Along the axis
// it needs 20 texels a row: every thread loads two of them (its pixel's less 6 and plus 2), the first four
// a third (plus 10), and stores each as four halves (r, g | b, w) in group memory, 20 columns of 8
// (0x98-0x2ec). Then every thread inside the target reads its 13 from there (0x344-0x53c). The console has
// no barrier between the two: its group is one wave, whose lanes step together. A host wave is 32 lanes,
// so the translation makes each console wave of two host waves that meet at barriers around the group
// memory; here one barrier after the stores does it.
//
// This file does it the console's way, with one barrier, and keeps each stored half widened to 32 bits
// (the value a reader's f16tof32 would give it), so that the 13 texels a pixel reads are widened once, by
// the thread that stores them, and not by each of their readers. The sums stay the console's: every
// product and sum in 32 bits, narrowed to the nearest half and widened again (half_rounded).
// The other way was written and timed as well: every thread loading and weighting its own 13 texels,
// with no group memory and no barrier. It gave the same bits at 1.7 times the translation's time.
//
// Card time a dispatch, RTX 4080 SUPER, half-float source and target, translation -> this file, either
// program (crates/larp-gpu/tests/alpha_transmission_blur_replacement.rs, LARP_REPL_TIME=1): 2560 x 1440
// 0.309 -> 0.273 ms, 1280 x 720 0.0786 -> 0.0693, 640 x 360 0.0211 -> 0.0187, 320 x 180 0.0066 -> 0.0060.
// What is left is the console's arithmetic: 55 results a pixel narrowed to halves.
//
// Float order: the console's, operation for operation (console_float.hlsli).
//
// The interface is the translation's: user data b0 space0, 8 dwords (4: table 0, 5: table 1, 6: the title's
// root constant, the entry of this pass in the sizes' buffer); t252, t253 space1; views from the heap:
//   table 0 +0x4c0   a buffer: dword 0 the exposure, dword 1 the scale (0x6c)
//   table 0 +0x13e0  a texture whose texel (0, 0).x is the weights' k, read only if the flag is set (0x88-0x98)
//   table 1 +0x00    a buffer of 32-byte entries: dwords 0 and 1 the target's width and height (0x64)
//   table 1 +0x20    the source
//   table 1 +0x40    the target
//   table 1 +0x60    constants (a constant view): the dword at +0x38 is the flag (0x74). The main files name
//                    it LARP_DIRECT_VIEW(128, ..): the direct form reads it at t128 space1.

#include "view_heap_layout.hlsli"
#include "console_float.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };   // ud[1].x table 0, .y table 1, .z the pass's entry

ByteAddressBuffer table_lists : register(t252, space1);
ByteAddressBuffer view_shifts : register(t253, space1);

static const uint MAX_BYTE = 2147483584u;

uint list_word(uint table, uint b) { return table_lists.Load(((table + b) >> 5u) << 2u); }
uint view_shift(uint slot) { return view_shifts.Load(min(slot, 2097151u) << 2u); }
// Byte `offset` of the raw view at `slot`, which begins `shift` bytes before the title's view.
uint raw_offset(uint shift, uint offset)
{
    uint x = offset + shift;
    return min(x < shift ? offset : x, MAX_BYTE);
}

static const float LUMA_R = asfloat(0x3e59999au);
static const float LUMA_G = asfloat(0x3f372474u);
static const float LUMA_B = asfloat(0x3d93a92au);

// The Gaussian's weights, halves in the console's code, as the floats they widen to: the centre's (0x31d7,
// 0x380) and those of the texels 1 to 6 away (0x3143, 0x2fb0, 0x2c8e, 0x2861, 0x22d4, 0x1c52: the table
// after the code, read at 0x3c0-0x400).
static const float CENTRE_WEIGHT = asfloat(0x3e3ae000u);
static const float SIDE_WEIGHTS[6] = { asfloat(0x3e286000u), asfloat(0x3df60000u), asfloat(0x3d91c000u), asfloat(0x3d0c2000u), asfloat(0x3c5a8000u), asfloat(0x3b8a4000u) };
// The least sum of weights the colour is divided by (the half 0x068e, 0x540).
static const float LEAST_WEIGHT = asfloat(0x38d1c000u);

struct Pass
{
    Texture2D<float4> source;
    int2 last;          // the target's size less one: texels are held inside it (0xa8, 0xc0)
    float exposure;     // s30
    float scale;        // s31
    float k;            // v19
};

// The texel at `at` as the console's four halves (r, g, b, w), each widened to a float: 0x100-0x230.
float4 weighted_texel(Pass pass, int2 at)
{
    int2 held = int2(med3_i32(at.x, 0, pass.last.x), med3_i32(at.y, 0, pass.last.y));
    float3 colour = pass.source.Load(int3(held, 0)).rgb;
    float r = mul_legacy(pass.exposure, colour.r);
    float g = mul_legacy(pass.exposure, colour.g);
    float b = mul_legacy(pass.exposure, colour.b);
    float luma = mul_legacy(LUMA_G, g);
    luma = fmad(LUMA_R, r, luma);
    luma = fmad(LUMA_B, b, luma);
    // v_cmp_lg_f32: less or greater, so false for a NaN.
    bool some = (0.0f < r || 0.0f > r) || (0.0f < g || 0.0f > g) || (0.0f < b || 0.0f > b);
    float w = rcp_(fmad(luma, pass.k, 1.0f));
    // v_fma_mixlo_f16 / v_fma_mixhi_f16: colour * w * scale + 0, narrowed; v_cvt_f16_f32 for the weight, which
    // is the half 0 where the texel has no colour.
    return float4(
        half_rounded(fmad(mul_legacy(r, w), pass.scale, 0.0f)),
        half_rounded(fmad(mul_legacy(g, w), pass.scale, 0.0f)),
        half_rounded(fmad(mul_legacy(b, w), pass.scale, 0.0f)),
        some ? half_rounded(w) : 0.0f);
}

// acc + tap * weight, the four halves each (v_pk_fma_f16, 0x4c8-0x534).
float4 add_weighted(float4 acc, float4 tap, float weight)
{
    return float4(
        half_rounded(fmad(tap.r, weight, acc.r)),
        half_rounded(fmad(tap.g, weight, acc.g)),
        half_rounded(fmad(tap.b, weight, acc.b)),
        half_rounded(fmad(tap.a, weight, acc.a)));
}

#ifdef BLUR_VERTICAL
#define ALONG y
#define ACROSS x
#else
#define ALONG x
#define ACROSS y
#endif

// 20 columns (along the axis) of 8 rows: entry column * 8 + row. (The console's entry is 8 bytes of halves.)
groupshared float4 strip[160];

[numthreads(8, 8, 1)]
void main(uint3 group : SV_GroupID, uint3 thread : SV_GroupThreadID)
{
    uint table0 = ud[1u].x;
    uint table1 = ud[1u].y;
    uint entry = ud[1u].z;

    // 0x28, 0x48, 0x64: the target's size.
    uint sizes_slot = list_word(table1, 0x0u);
    ByteAddressBuffer sizes = ResourceDescriptorHeap[min(sizes_slot, NULL_SLOT)];
    uint2 size = sizes.Load2(raw_offset(view_shift(sizes_slot), entry << 5u));
    // 0x38, 0x6c: the exposure and the scale.
    uint levels_slot = list_word(table0, 0x4c0u);
    ByteAddressBuffer levels = ResourceDescriptorHeap[min(levels_slot, NULL_SLOT)];
    float2 level = asfloat(levels.Load2(view_shift(levels_slot)));
    // 0x40, 0x74-0x98: k, from a texture if the constants' flag is set, else 0.
#ifdef LARP_DIRECT_CONSTANTS
    // (the direct form: the constants on a root view of their own, named in the program's main file)
    uint flag = larp_direct_128.Load(0x38u);
#else
    uint k_entry = list_word(table1, 0x60u);
    bool k_placed = (k_entry >> 31u) != 0u;
    ByteAddressBuffer k_bytes = ResourceDescriptorHeap[min(k_placed ? HEAP_VIEW_SLOT : k_entry, NULL_SLOT)];
    uint flag = k_bytes.Load(k_placed ? min((k_entry << 4u) + 0x38u, MAX_BYTE) : 0x38u);
#endif

    Pass pass;
    Texture2D<float4> source = ResourceDescriptorHeap[min(list_word(table1, 0x20u), NULL_SLOT)];
    pass.source = source;
    pass.last = int2(size) - 1;
    pass.exposure = level.x;
    pass.scale = level.y;
    pass.k = 0.0f;
    if (flag != 0u)
    {
        Texture2D<float4> k_texture = ResourceDescriptorHeap[min(list_word(table0, 0x13e0u), NULL_SLOT)];
        pass.k = k_texture.Load(int3(0, 0, 0)).x;
    }

    uint2 pixel = group.xy * 8u + thread.xy;                // 0x4c, 0x54
    // 0xa0-0xdc: the group's first texel along the axis, six before its first pixel (through floats, as the
    // console makes it), and this thread's column of the strip.
    int first = int(fadd(asfloat(0xc0c00000u), float(int(group.ALONG << 3u))));
    int across = int(float(int(group.ACROSS << 3u))) + int(thread.ACROSS);
    int along = first + int(thread.ALONG);
    uint row = thread.ACROSS;

    int2 at;
    at.ACROSS = across;
    uint own = thread.ALONG * 8u + row;                     // 0xb4
    at.ALONG = along;
    strip[own] = weighted_texel(pass, at);                  // 0x238
    at.ALONG = along + 8;
    strip[own + 64u] = weighted_texel(pass, at);            // 0x240
    if (thread.ALONG < 4u)                                  // 0x248
    {
        at.ALONG = along + 16;
        strip[own + 128u] = weighted_texel(pass, at);       // 0x2ec
    }
    // (the console has none: its group is one wave)
    GroupMemoryBarrierWithGroupSync();
    if (!(size.x > pixel.x && size.y > pixel.y))            // 0x2f8-0x310
        return;

    // 0x314-0x344: the pixel's own column, 6 on; 0x380: its texel times the centre's weight.
    float centre = float(int(fadd(asfloat(0x40c00000u), float(thread.ALONG))));
    float4 own_texel = strip[(uint(int(centre)) << 3u) + row];
    float4 sum = float4(
        half_rounded(fmul(CENTRE_WEIGHT, own_texel.r)),
        half_rounded(fmul(CENTRE_WEIGHT, own_texel.g)),
        half_rounded(fmul(CENTRE_WEIGHT, own_texel.b)),
        half_rounded(fmul(CENTRE_WEIGHT, own_texel.a)));
    // 0x398-0x53c: for each distance the texel after, then the texel before.
    [unroll]
    for (int d = 1; d <= 6; d += 1)
    {
        sum = add_weighted(sum, strip[(uint(int(fadd(float(d), centre))) << 3u) + row], SIDE_WEIGHTS[d - 1]);
        sum = add_weighted(sum, strip[(uint(int(fadd(float(-d), centre))) << 3u) + row], SIDE_WEIGHTS[d - 1]);
    }

    // 0x54c-0x570: the colour's sum over the weights' sum, which is held above the least weight. Red and green
    // as halves; blue is left in 32 bits (v_fma_mix_f32).
    float held = half_rounded(vmax(sum.a, LEAST_WEIGHT));
    float inverse = half_rounded(rcp_(held));
    float red = half_rounded(fmul(sum.r, inverse));
    float green = half_rounded(fmul(sum.g, inverse));
    float blue = fmad(sum.b, inverse, 0.0f);
    RWTexture2D<float4> target = ResourceDescriptorHeap[min(list_word(table1, 0x40u), NULL_SLOT)];
    target[pixel] = float4(red, green, blue, 1.0f);
}
