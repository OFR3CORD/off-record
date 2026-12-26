// CS_ScreenProbes_PrefilterRadianceMips (17e736204a05a105): the screen probes' radiance, filtered into three
// smaller mips and into spherical harmonics.
//
// What the pass computes. A screen probe holds its radiance as 8 x 8 texels of an atlas, mapped onto the sphere
// by an equal-area octahedral map (256 probes a row). For each probe the pass writes
//   - three filtered mips of it, 4 x 4, 2 x 2 and 1 x 1 texels: each texel is a GGX lobe around the texel's own
//     direction, 8 Hammersley samples, each sample one texel of the 8 x 8 weighted by N.L and by a firefly
//     weight 1 / (1 + k luma), the sum over the weights' sum; the lobe widens with the mip. Stored as floats
//     or, by a flag of the constants, as shared-exponent words (9 bits a channel, 5 of exponent) in another
//     target;
//   - the nine second-order spherical harmonics of the 64 texels for each of red, green and blue, in the frame
//     of the probe's normal, as 27 half floats.
//
// How the console does it (the listing's addresses are in the comments below). A group is 32 threads, two
// probes of 4 x 4 threads. Every thread gathers its 2 x 2 texels of the 8 x 8 and puts them in group memory
// (0x90-0x1f8); the mips' samples read whichever texel their direction falls into from there (0x630,
// 0xd48, ...). Then every thread sums the harmonics of its own four texels (0x17c0-0x1cc0), narrows them to
// halves into group memory (0x1ce0-0x1fb0), and the 16 threads of a probe add theirs up pairwise in four
// steps, 8 apart, 4, 2, 1, each sum held to the halves' range and narrowed to a half again (0x1fbc-0x30ac);
// the first thread stores the 27 (0x30bc-0x30f4). The console code has no barrier anywhere: its group is one
// wave whose lanes step together. The translation keeps that (it takes the lane's index in the host wave as
// the thread). This file is the same exchange with a barrier where threads read what others wrote.
//
// What this file does with less work, for the same bits:
//   - A mip texel's eight sample directions depend on nothing but the thread's place in the probe and the
//     sample's number: the console (and the translation) work them out for every thread of every probe in
//     every frame, about 90 instructions a sample with a sine, a cosine, four square roots and a 7-term
//     polynomial, for 24 samples a wave. Here they are two tables after the code: the texel each sample
//     reads and its N.L (PREFILTER_SAMPLE_TEXEL, PREFILTER_SAMPLE_NOL). The same holds for the directions
//     of the 64 texels the harmonics are taken at (PREFILTER_TEXEL_DIRECTION).
//     The tables are not typed in: `PREFILTER_COMPUTED` builds the form that computes them as the console
//     does (the listing's operations one for one: `oct_direction`, `lobe_frame`, `lobe_sample`), and the test
//     (crates/larp-gpu/tests/prefilter_radiance_replacement.rs) reads that form's values back from the card,
//     prints the tables and checks on every run that the tables here are what the card computes
//     (`PREFILTER_DUMP`). sin and cos are the card's own, so the tables hold this card's results; the
//     test's notes say how far each sample's texel is from the next texel's boundary.
//   - The firefly weight of a texel is computed once, by the thread that gathers the texel, and kept beside
//     it; the console computes it at every sample that reads the texel.
//   - The halves of the harmonics stay floats in group memory: a sum that is held inside the halves' range is
//     rounded to a half by one add and one subtract (`half_held`), where the console narrows to the half's
//     bits and widens again.
//
// Float order: the console's, operation for operation (console_float.hlsli), wherever a value depends on the
// frame's data.
//
// The interface is the translation's: user data b0 space0 (dword 4 table 0, 5 table 1, 6 the first group's
// number); t252, t253 space1; one immediate sampler (point, clamp); views from the heap:
//   table 0 +0x2e0   raw buffer: dword 0 scales the radiance read (0x158-0x1c4), dword 1 what is written
//   table 0 +0x380   raw buffer: +0x704, +0x708 the probes' counts along x and y (0x48); +0x714, +0x718 one
//                    over the atlas' width and height (0x94)
//   table 0 +0x460   raw buffer, 12 bytes a probe: +4 a float, the probe is skipped unless 0 <= it (0x7c);
//                    +8 the probe's normal, three bytes (0x20c)
//   table 0 +0xa00   texture: texel (0, 0).x times the constants' +0x1d0 is the firefly weight's k (0x204)
//   table 1 +0x20    the atlas of radiance
//   table 1 +0x40    raw buffer written: 56 bytes a probe, the harmonics
//   table 1 +0xc0, +0x60, +0x80     the mips' targets 4 x 4, 2 x 2, 1 x 1 as floats (flag clear)
//   table 1 +0xe0, +0xa0, +0x100    the same as shared-exponent words (flag set)
//   table 1 +0x140   constants (a constant view): +0x2c the flag, +0x1d0 k's factor, +0x1f4 a factor of the
//                    probes' count. The main file names it LARP_DIRECT_VIEW(128, ..).

#include "view_heap_layout.hlsli"
#include "console_float.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };   // ud[1].x table 0, .y table 1, .z the first group

SamplerState point_clamp : register(s0, space0);
ByteAddressBuffer table_lists : register(t252, space1);
ByteAddressBuffer view_shifts : register(t253, space1);

static const uint MAX_BYTE = 2147483584u;

// The list's word for byte `b` of a table (its user-data dword's value).
uint list_word(uint table, uint b) { return table_lists.Load(((table + b) >> 5u) << 2u); }

// A raw buffer of a table as the translation reads it: the view's heap slot and the byte its bytes begin at
// (the title's bytes in place in the heap view where the word's top bit is set, else the view's shift).
struct RawView
{
    uint slot;
    uint base;
};

RawView raw_view(uint word)
{
    bool placed = (word >> 31u) != 0u;
    RawView v;
    v.slot = min(placed ? HEAP_VIEW_SLOT : word, NULL_SLOT);
    v.base = placed ? ((word << 4u) | ((word >> 26u) & 12u)) : view_shifts.Load(min(word, 2097151u) << 2u);
    return v;
}

// Byte `offset` of a raw view that begins at `base`.
uint raw_at(uint base, uint offset)
{
    uint x = offset + base;
    return min(x < base ? offset : x, MAX_BYTE);
}

// The dword at `offset` of the pass's constants (table 1 +0x140).
uint pass_constant(uint table1, uint offset)
{
#ifdef LARP_DIRECT_CONSTANTS
    return larp_direct_128.Load(offset);
#else
    uint entry = list_word(table1, 0x140u);
    bool placed = (entry >> 31u) != 0u;
    ByteAddressBuffer bytes = ResourceDescriptorHeap[min(placed ? HEAP_VIEW_SLOT : entry, NULL_SLOT)];
    return bytes.Load(placed ? min((entry << 4u) + offset, MAX_BYTE) : offset);
#endif
}

// ---------------------------------------------------------------------------------------------------------
// The console's operations on three channels at once (each channel as console_float.hlsli's scalar form).

float3 mul_legacy3(float a, float3 b)
{
    precise float3 p = a * b;
    return select(or(a == 0.0f, b == 0.0f), 0.0f, p);
}

float3 fmad3(float a, float3 b, float3 c) { precise float3 r = mad(a, b, c); return r; }
// A value with its sign bit set: the console's -abs(x) operand.
float minus_abs(float a) { return asfloat(asuint(a) | 0x80000000u); }

// A value held to the halves' range and rounded to the nearest half, ties to even, as a float: what
// v_med3_f32(x, -65504, 65504), v_cvt_f16_f32 and the next reader's widening make of it (0x1ce0-0x1ee4,
// 0x2144-0x2338, ...). Held (a NaN to -65504, as the translation's max then min), the magnitude is at most the
// largest half, so console_float.hlsli's `f16_bits` needs neither its overflow nor its NaN branch, and the
// float sum it rounds with, less the power of two it added, is the rounded value itself: an exact
// subtraction. Halves below the least normal half come out as multiples of 2^-24, as the halves' denormals.
float4 half_held(float4 x)
{
    precise float4 held = min(max(x, -65504.0f), 65504.0f);
#ifdef PREFILTER_CONSOLE_HALVES
    // (the console's way, for comparison: the half's bits, widened again)
    return float4(half_rounded(held.x), half_rounded(held.y), half_rounded(held.z), half_rounded(held.w));
#endif
    uint4 bits = asuint(held);
    uint4 magnitude = bits & 0x7fffffffu;
    float4 power = asfloat((max(magnitude >> 23u, 113u) + 13u) << 23u);
    precise float4 sum = asfloat(magnitude) + power;
    precise float4 rounded = sum - power;
    return asfloat(asuint(rounded) | (bits & 0x80000000u));
}

static const float LUMA_R = asfloat(0x3e59999au);   // 0.2125
static const float LUMA_G = asfloat(0x3f372474u);   // 0.7154
static const float LUMA_B = asfloat(0x3d93a92au);   // 0.0721

// A texel's firefly weight 1 / (1 + k luma) (0x644-0x668).
float firefly_weight(float3 colour, float k)
{
    float luma = mul_legacy(LUMA_G, colour.g);
    luma = fmad(LUMA_R, colour.r, luma);
    luma = fmad(LUMA_B, colour.b, luma);
    return rcp_(fmad(luma, k, 1.0f));
}

// ---------------------------------------------------------------------------------------------------------
// The tables, and the code that computes what they hold.

#if defined(PREFILTER_COMPUTED) || defined(PREFILTER_DUMP)


// v_sin_f32, v_cos_f32: of an angle in turns, as the translation makes them.


// The direction of the point (u, v), each -1..1, of the equal-area octahedral map (0x27c-0x3a8; again at
// 0x9e4, 0x10f0 for the smaller mips and at 0x1888, 0x19c4 for the harmonics' texels).
float3 oct_direction(float u, float v)
{
    float a = fmul(fadd(u, v), 0.5f);                       // v27
    float b = fmul(fsub(u, v), 0.5f);                       // v25
    float c = fsub(fsub(1.0f, abs(a)), abs(b));             // v26: the height before its sign
    float radius = fsub(1.0f, abs(c));                      // v28
    float angle = 0.0f;                                     // v24: pi/4 (1 + (|b| - |a|) / radius)
    if (0.0f < radius || 0.0f > radius)
        angle = mul_legacy(asfloat(0x3f490fdbu), fmad(fsub(abs(b), abs(a)), rcp_(radius), 1.0f));
    float turns = fmad(angle, 0.15915494f, fneg(trunc_(mul_legacy(0.15915494f, angle))));
    float planar = mul_legacy(sqrt_(fmad(fneg(radius), radius, 2.0f)), radius);     // v7
    float cosine = cos_turns(turns);
    float sine = sin_turns(turns);
    float height = fmad(fneg(radius), radius, 1.0f);
    float3 d;
    d.x = mul_legacy((0.0f > a) ? minus_abs(cosine) : abs(cosine), planar);
    d.y = mul_legacy((0.0f > b) ? minus_abs(sine) : abs(sine), planar);
    d.z = (0.0f > c) ? minus_abs(height) : abs(height);
    return d;
}

// The frame of a mip texel's lobe: its direction and two tangents (0x3b4-0x434).
struct LobeFrame
{
    float3 normal;      // v55, v25, v26
    float3 away;        // 0 - normal: v35, v37, v51
    float3 tangent;     // v28, v29, v30
    float3 bitangent;   // v31, v32, v59
};

LobeFrame lobe_frame(float u, float v)
{
    LobeFrame f;
    float3 n = oct_direction(u, v);
    f.normal = n;
    f.away = float3(fsub(0.0f, n.x), fsub(0.0f, n.y), fsub(0.0f, n.z));
    bool upright = asfloat(0x3f7d70a4u) > abs(n.z);         // the axis crossed with: z, or x near the poles
    float axis_x = upright ? 0.0f : 1.0f;
    float axis_z = upright ? 1.0f : 0.0f;
    float tx = mul_legacy(n.y, axis_z);
    float tz = mul_legacy(axis_x, n.y);
    float ty = fmad(axis_z, n.x, fneg(mul_legacy(axis_x, n.z)));
    float inverse = rsq_(fmad(tz, tz, fmad(ty, ty, mul_legacy(tx, tx))));
    f.tangent = float3(mul_legacy(inverse, fneg(tx)), mul_legacy(ty, inverse), mul_legacy(tz, inverse));
    f.bitangent.z = fmad(f.tangent.y, n.x, fneg(mul_legacy(f.tangent.x, n.y)));
    f.bitangent.y = fmad(f.tangent.x, n.z, fneg(mul_legacy(f.tangent.z, n.x)));
    f.bitangent.x = fmad(f.tangent.z, n.y, fneg(mul_legacy(f.tangent.y, n.z)));
    return f;
}

// A zero the compiler does not know (the thread's z): added to a sample's number, it keeps the compiler from
// working the samples' sines and cosines out itself, with its own sin and cos and not the card's.
static uint unknown_zero = 0u;

struct LobeSample
{
    float nol;      // N.L, held to 0..1: the sample counts where 0 < it
    uint texel;     // the texel of the 8 x 8 it reads: x * 8 + y
    float2 at;      // (the texel's position before it is cut to whole numbers: for the test's margins)
};

// Sample `i` of 8 of the lobe whose width is `spread` (a^2 - 1 of the GGX lobe; the three mips' are after
// the code): 0x440-0x61c.
LobeSample lobe_sample(LobeFrame f, float spread, uint i)
{
    // The Hammersley point: (i / 8, i's bits reversed), the first held off 0 and 1.
    float e = vmin(asfloat(0x3f7fffefu), vmax(asfloat(0x358637bdu), mul_legacy(0.125f, float(i))));
    float reversed = float(reversebits(i));
    float phi = fmad(asfloat(0x2f800000u), reversed, fneg(trunc_(mul_legacy(asfloat(0x2f800000u), reversed))));
    // The GGX half vector's angles.
    float inverse = rcp_(fmad(spread, e, 1.0f));
    float one_less = fsub(1.0f, e);
    float sin_theta = sqrt_(clamp01(fadd(fmul(fneg(one_less), inverse), 1.0f)));
    float cos_theta = sqrt_(clamp01(fmul(one_less, inverse)));
    float along_b = mul_legacy(sin_theta, sin_turns(phi));  // v42
    float along_t = mul_legacy(sin_theta, cos_turns(phi));  // v7
    float3 h;
    h.x = fmad(cos_theta, f.normal.x, fmad(along_t, f.tangent.x, mul_legacy(along_b, f.bitangent.x)));
    h.y = fmad(cos_theta, f.normal.y, fmad(along_t, f.tangent.y, mul_legacy(along_b, f.bitangent.y)));
    h.z = fmad(cos_theta, f.normal.z, fmad(along_t, f.tangent.z, mul_legacy(along_b, f.bitangent.z)));
    // The light's direction: the view's (the normal's own) mirrored at the half vector.
    float twice = fmul(fmad(f.away.z, h.z, fmad(f.away.x, h.x, mul_legacy(f.away.y, h.y))), 2.0f);
    float3 l;
    l.x = fmad(twice, fneg(h.x), f.away.x);
    l.y = fmad(twice, fneg(h.y), f.away.y);
    l.z = fmad(twice, fneg(h.z), f.away.z);
    LobeSample s;
    s.nol = clamp01(fmad(f.normal.z, l.z, fmad(f.normal.x, l.x, mul_legacy(f.normal.y, l.y))));
    s.texel = 0u;
    s.at = 0.0f;
    if (0.0f < s.nol)
    {
        // The direction back into the octahedral map (0x520-0x5f8): the angle about z by a polynomial of the
        // smaller over the larger of |x| and |y|.
        float ax = abs(l.x), ay = abs(l.y);
        float ratio = mul_legacy(min(ax, ay), rcp_(fadd(asfloat(0x1f800000u), max(ax, ay))));
        float p = fmad(asfloat(0xbccdf082u), ratio, asfloat(0x3d2ba368u));
        p = fmad(p, ratio, asfloat(0x3db4962eu));
        p = fmad(p, ratio, asfloat(0xbe7d450eu));
        p = fmad(p, ratio, asfloat(0x3bc9c25au));
        p = fmad(p, ratio, asfloat(0x3f22dfbeu));
        float share = (ax < ay) ? fmad(fneg(p), ratio, asfloat(0x3f7fffbcu)) : fmad(p, ratio, asfloat(0x36887c4bu));
        float radius = sqrt_(fsub(1.0f, abs(l.z)));
        float rest = fmad(radius, fneg(share), radius);
        bool below = 0.0f > l.z;
        float a = below ? fmad(fneg(share), radius, 1.0f) : rest;
        float b = below ? fsub(1.0f, rest) : mul_legacy(share, radius);
        a = asfloat(asuint(a) ^ (asuint(l.x) & 0x80000000u));
        b = asfloat(asuint(b) ^ (asuint(l.y) & 0x80000000u));
        s.at = float2(fmad(fadd(b, a), 4.0f, 4.0f), fmad(fsub(a, b), 4.0f, 4.0f));
        s.texel = (uint(clamp(int(s.at.x), 0, 7)) << 3u) + uint(clamp(int(s.at.y), 0, 7));
    }
    return s;
}

#endif

// The lobes' widths (0x480, 0xb98, 0x12b0).
static const float SPREAD_4 = asfloat(0xbf7c0000u);
static const float SPREAD_2 = asfloat(0xbf5c0000u);
static const float SPREAD_1 = asfloat(0xbe700000u);

// The octahedral position of the mip texel a thread makes: 4 x 4 (0x244-0x268), 2 x 2 (0x9cc), 1 x 1 (0x10cc).
float2 mip_position_4(uint2 t) { return float2(fmad(fadd(0.5f, float(t.x)), 0.5f, -1.0f), fmad(fadd(0.5f, float(t.y)), 0.5f, -1.0f)); }
float2 mip_position_2(uint2 t) { return float2(fadd(-0.5f, float(t.x)), fadd(-0.5f, float(t.y))); }
float2 mip_position_1(uint2 t) { return float2(fmad(fadd(0.5f, float(t.x)), 2.0f, -1.0f), fmad(fadd(0.5f, float(t.y)), 2.0f, -1.0f)); }
// The octahedral position of texel `i` of 8 along an axis (0x1874-0x187c).
float texel_position(uint i) { return fmad(0.25f, fadd(0.5f, float(i)), -1.0f); }

// The tables' rows: the 4 x 4 mip's texels (y * 4 + x), then the 2 x 2 mip's (y * 2 + x), then the 1 x 1's;
// eight samples a row.
static const uint ROWS_4 = 0u;
static const uint ROWS_2 = 16u;
static const uint ROWS_1 = 20u;

#ifndef PREFILTER_COMPUTED
// @tables-begin (printed by the test with LARP_PREFILTER_TABLES=<file>: the computed form's values on the card)
static const uint PREFILTER_SAMPLE_NOL[168] = {
    0x3f7ffff8u, 0x3f7edc0du, 0x3f7d58d6u, 0x3f7b3e92u, 0x3f781f78u, 0x3f730145u, 0x3f691311u, 0x3f4d8563u,
    0x3f7ffff0u, 0x3f7edc06u, 0x3f7d58ccu, 0x3f7b3e8cu, 0x3f781f72u, 0x3f73013fu, 0x3f69130bu, 0x3f4d855bu,
    0x3f7ffff1u, 0x3f7edc06u, 0x3f7d58d0u, 0x3f7b3e8cu, 0x3f781f71u, 0x3f73013fu, 0x3f69130cu, 0x3f4d855eu,
    0x3f7ffff8u, 0x3f7edc0du, 0x3f7d58d6u, 0x3f7b3e92u, 0x3f781f78u, 0x3f730145u, 0x3f691311u, 0x3f4d8563u,
    0x3f7ffff0u, 0x3f7edc06u, 0x3f7d58ccu, 0x3f7b3e8cu, 0x3f781f71u, 0x3f73013cu, 0x3f69130cu, 0x3f4d855eu,
    0x3f800000u, 0x3f7edc15u, 0x3f7d58dfu, 0x3f7b3e9cu, 0x3f781f80u, 0x3f73014au, 0x3f69131au, 0x3f4d856au,
    0x3f800000u, 0x3f7edc15u, 0x3f7d58dfu, 0x3f7b3e9cu, 0x3f781f80u, 0x3f73014au, 0x3f69131au, 0x3f4d856au,
    0x3f7ffff1u, 0x3f7edc06u, 0x3f7d58d0u, 0x3f7b3e8cu, 0x3f781f72u, 0x3f73013fu, 0x3f69130bu, 0x3f4d855cu,
    0x3f7ffff1u, 0x3f7edc06u, 0x3f7d58d0u, 0x3f7b3e8cu, 0x3f781f72u, 0x3f73013fu, 0x3f69130bu, 0x3f4d855cu,
    0x3f800000u, 0x3f7edc15u, 0x3f7d58dfu, 0x3f7b3e9cu, 0x3f781f80u, 0x3f73014au, 0x3f69131au, 0x3f4d856au,
    0x3f800000u, 0x3f7edc15u, 0x3f7d58dfu, 0x3f7b3e9cu, 0x3f781f80u, 0x3f73014au, 0x3f69131au, 0x3f4d856au,
    0x3f7ffff0u, 0x3f7edc06u, 0x3f7d58ccu, 0x3f7b3e8cu, 0x3f781f71u, 0x3f73013cu, 0x3f69130cu, 0x3f4d855eu,
    0x3f7ffff8u, 0x3f7edc0du, 0x3f7d58d6u, 0x3f7b3e92u, 0x3f781f78u, 0x3f730145u, 0x3f691311u, 0x3f4d8563u,
    0x3f7ffff1u, 0x3f7edc06u, 0x3f7d58d0u, 0x3f7b3e8cu, 0x3f781f71u, 0x3f73013fu, 0x3f69130cu, 0x3f4d855eu,
    0x3f7ffff0u, 0x3f7edc06u, 0x3f7d58ccu, 0x3f7b3e8cu, 0x3f781f72u, 0x3f73013fu, 0x3f69130bu, 0x3f4d855bu,
    0x3f7ffff8u, 0x3f7edc0du, 0x3f7d58d6u, 0x3f7b3e92u, 0x3f781f78u, 0x3f730145u, 0x3f691311u, 0x3f4d8563u,
    0x3f7ffff7u, 0x3f75eabau, 0x3f691317u, 0x3f582951u, 0x3f40e071u, 0x3f1ec8e8u, 0x3ed02d05u, 0x3c0101a8u,
    0x3f7ffff7u, 0x3f75eabau, 0x3f691317u, 0x3f582951u, 0x3f40e071u, 0x3f1ec8e8u, 0x3ed02d05u, 0x3c0101a8u,
    0x3f7ffff7u, 0x3f75eabau, 0x3f691317u, 0x3f582951u, 0x3f40e071u, 0x3f1ec8e8u, 0x3ed02d05u, 0x3c0101a8u,
    0x3f7ffff7u, 0x3f75eabau, 0x3f691317u, 0x3f582951u, 0x3f40e071u, 0x3f1ec8e8u, 0x3ed02d05u, 0x3c0101a8u,
    0x3f7fffe4u, 0x3f4d8569u, 0x3f17e685u, 0x3ebdab97u, 0x3e07ede3u, 0x00000000u, 0x00000000u, 0x00000000u
};
static const uint PREFILTER_SAMPLE_TEXEL[168] = {
    8u, 8u, 9u, 0u, 10u, 8u, 17u, 2u,
    24u, 24u, 25u, 16u, 17u, 24u, 33u, 0u,
    32u, 40u, 33u, 40u, 33u, 48u, 41u, 24u,
    57u, 57u, 49u, 56u, 41u, 57u, 50u, 40u,
    3u, 2u, 11u, 2u, 11u, 1u, 10u, 4u,
    27u, 26u, 27u, 18u, 27u, 26u, 35u, 11u,
    43u, 43u, 35u, 42u, 35u, 43u, 36u, 33u,
    59u, 59u, 51u, 58u, 50u, 59u, 52u, 56u,
    4u, 4u, 12u, 5u, 13u, 4u, 11u, 7u,
    29u, 20u, 28u, 21u, 28u, 20u, 27u, 30u,
    44u, 37u, 36u, 45u, 36u, 37u, 28u, 52u,
    60u, 61u, 52u, 61u, 52u, 62u, 53u, 59u,
    15u, 6u, 14u, 7u, 22u, 6u, 13u, 23u,
    31u, 23u, 30u, 23u, 30u, 15u, 22u, 39u,
    39u, 39u, 38u, 47u, 46u, 39u, 30u, 63u,
    62u, 55u, 54u, 63u, 53u, 55u, 46u, 61u,
    10u, 17u, 27u, 0u, 20u, 24u, 50u, 4u,
    41u, 50u, 35u, 56u, 26u, 59u, 46u, 24u,
    22u, 13u, 28u, 7u, 37u, 4u, 17u, 39u,
    53u, 46u, 36u, 63u, 43u, 39u, 13u, 59u,
    28u, 42u, 54u, 0u, 39u, 0u, 0u, 0u
};
static const uint PREFILTER_TEXEL_DIRECTION[192] = {
    0xbf78de93u, 0x00000000u, 0x3e700000u, 0xbf72a138u, 0xbe5d83bdu, 0x3e700000u,
    0xbf60393eu, 0xbed7f5f2u, 0x3e700000u, 0xbf4292eeu, 0xbf1b2ae4u, 0x3e700000u,
    0xbf1b2ae4u, 0xbf4292eeu, 0x3e700000u, 0xbed7f5f2u, 0xbf60393eu, 0x3e700000u,
    0xbe5d83bdu, 0xbf72a138u, 0x3e700000u, 0x00000000u, 0xbf78de93u, 0x3e700000u,
    0xbf72a138u, 0x3e5d83bdu, 0x3e700000u, 0xbf4afa53u, 0x00000000u, 0x3f1c0000u,
    0xbf410b1bu, 0xbe7ae4ecu, 0x3f1c0000u, 0xbf243667u, 0xbeee9d5du, 0x3f1c0000u,
    0xbeee9d58u, 0xbf243668u, 0x3f1c0000u, 0xbe7ae4ecu, 0xbf410b1bu, 0x3f1c0000u,
    0x00000000u, 0xbf4afa53u, 0x3f1c0000u, 0x3e5d83bdu, 0xbf72a138u, 0x3e700000u,
    0xbf60393eu, 0x3ed7f5f2u, 0x3e700000u, 0xbf410b1bu, 0x3e7ae4ecu, 0x3f1c0000u,
    0xbf02e790u, 0x00000000u, 0x3f5c0000u, 0xbee2bbb9u, 0xbe82e78fu, 0x3f5c0000u,
    0xbe82e78fu, 0xbee2bbb9u, 0x3f5c0000u, 0x00000000u, 0xbf02e790u, 0x3f5c0000u,
    0x3e7ae4ecu, 0xbf410b1bu, 0x3f1c0000u, 0x3ed7f5f2u, 0xbf60393eu, 0x3e700000u,
    0xbf4292eeu, 0x3f1b2ae4u, 0x3e700000u, 0xbf243667u, 0x3eee9d5du, 0x3f1c0000u,
    0xbee2bbb9u, 0x3e82e78fu, 0x3f5c0000u, 0xbe344f93u, 0x00000000u, 0x3f7c0000u,
    0x00000000u, 0xbe344f93u, 0x3f7c0000u, 0x3e82e78fu, 0xbee2bbb9u, 0x3f5c0000u,
    0x3eee9d58u, 0xbf243668u, 0x3f1c0000u, 0x3f1b2ae4u, 0xbf4292eeu, 0x3e700000u,
    0xbf1b2ae4u, 0x3f4292eeu, 0x3e700000u, 0xbeee9d58u, 0x3f243668u, 0x3f1c0000u,
    0xbe82e78fu, 0x3ee2bbb9u, 0x3f5c0000u, 0x00000000u, 0x3e344f93u, 0x3f7c0000u,
    0x3e344f93u, 0x00000000u, 0x3f7c0000u, 0x3ee2bbb9u, 0xbe82e78fu, 0x3f5c0000u,
    0x3f243667u, 0xbeee9d5du, 0x3f1c0000u, 0x3f4292eeu, 0xbf1b2ae4u, 0x3e700000u,
    0xbed7f5f2u, 0x3f60393eu, 0x3e700000u, 0xbe7ae4ecu, 0x3f410b1bu, 0x3f1c0000u,
    0x00000000u, 0x3f02e790u, 0x3f5c0000u, 0x3e82e78fu, 0x3ee2bbb9u, 0x3f5c0000u,
    0x3ee2bbb9u, 0x3e82e78fu, 0x3f5c0000u, 0x3f02e790u, 0x00000000u, 0x3f5c0000u,
    0x3f410b1bu, 0xbe7ae4ecu, 0x3f1c0000u, 0x3f60393eu, 0xbed7f5f2u, 0x3e700000u,
    0xbe5d83bdu, 0x3f72a138u, 0x3e700000u, 0x00000000u, 0x3f4afa53u, 0x3f1c0000u,
    0x3e7ae4ecu, 0x3f410b1bu, 0x3f1c0000u, 0x3eee9d58u, 0x3f243668u, 0x3f1c0000u,
    0x3f243667u, 0x3eee9d5du, 0x3f1c0000u, 0x3f410b1bu, 0x3e7ae4ecu, 0x3f1c0000u,
    0x3f4afa53u, 0x00000000u, 0x3f1c0000u, 0x3f72a138u, 0xbe5d83bdu, 0x3e700000u,
    0x00000000u, 0x3f78de93u, 0x3e700000u, 0x3e5d83bdu, 0x3f72a138u, 0x3e700000u,
    0x3ed7f5f2u, 0x3f60393eu, 0x3e700000u, 0x3f1b2ae4u, 0x3f4292eeu, 0x3e700000u,
    0x3f4292eeu, 0x3f1b2ae4u, 0x3e700000u, 0x3f60393eu, 0x3ed7f5f2u, 0x3e700000u,
    0x3f72a138u, 0x3e5d83bdu, 0x3e700000u, 0x3f78de93u, 0x00000000u, 0x3e700000u
};
// @tables-end
#endif

// The direction of texel (x, y) of the 8 x 8.
float3 texel_direction(uint x, uint y)
{
#ifdef PREFILTER_COMPUTED
    return oct_direction(texel_position(x), texel_position(y));
#else
    uint at = (x * 8u + y) * 3u;
    return asfloat(uint3(PREFILTER_TEXEL_DIRECTION[at], PREFILTER_TEXEL_DIRECTION[at + 1u], PREFILTER_TEXEL_DIRECTION[at + 2u]));
#endif
}

// ---------------------------------------------------------------------------------------------------------
// Group memory: two probes.

// The 8 x 8 texels of each probe, x * 8 + y, scaled as read: rgb and the firefly weight.
groupshared float4 probe_texels[128];
// The harmonics of each thread, 16 a probe: 28 halves kept as floats, in the order they are stored in.
groupshared float4 thread_harmonics[32 * 7];

// The zero the console's sums start from, as a value neither the compiler nor the driver can know: the thread's
// column times 1e-30, squared, which lies far below the smallest float. Set at the top of main. (The thread's z,
// 0 in a group one layer deep, does not do: the driver knows the group's size and folds it.) The console clears its sums' registers and then adds every
// term with a fused multiply-add, the first one too (0x17c8-0x1860, 0x1a54; the mips' 0x670), and the
// translation's sums are loop values, so its first term is `a * b + sum` with a sum it cannot see through.
// Written with a literal 0 here, the first term's `mad(a, b, 0.0)` came out of the card as the bare
// product: a product of -0 stayed -0, where -0 + 0 is +0. That is seen where a probe is black and a
// harmonic's factor is negative at all of its 64 texels (a linear term, the normal near an axis: the
// texels' directions are a hemisphere): the half stored was 0x8000 and not 0. In 20 of 330 runs of the test.
static float runtime_zero = 0.0f;

// One sample added to a mip texel's sums (0x66c-0x67c).
void add_sample(inout float weights, inout float3 colour, float4 texel, float nol)
{
    float weighted = mul_legacy(texel.w, nol);
    weights = fmad(texel.w, nol, weights);
    colour = fmad3(weighted, texel.rgb, colour);
}

// A mip texel: its eight samples summed, over the weights' sum, times the scale written (0x440-0x8f8).
// `position` and `spread` say which lobe (the computed form), `row` which row of the tables.
float3 mip_texel(uint first_texel, float2 position, float spread, uint row, float written_scale)
{
    float weights = runtime_zero;
    float3 colour = runtime_zero;
#ifdef PREFILTER_COMPUTED
    LobeFrame frame = lobe_frame(position.x, position.y);
#endif
    [unroll]
    for (uint i = 0u; i < 8u; i += 1u)
    {
#ifdef PREFILTER_COMPUTED
        LobeSample s = lobe_sample(frame, spread, i + unknown_zero);
        float nol = s.nol;
        uint texel = s.texel;
#else
        float nol = asfloat(PREFILTER_SAMPLE_NOL[row * 8u + i]);
        uint texel = PREFILTER_SAMPLE_TEXEL[row * 8u + i];
#endif
        if (0.0f < nol)
            add_sample(weights, colour, probe_texels[first_texel + texel], nol);
    }
    return mul_legacy3(written_scale, mul_legacy3(rcp_(weights), colour));
}

// A colour as a shared-exponent word (0x910-0x988): each channel held to 0..65408, the largest (at least
// 2^-16) picks the exponent, and a float sum with that power of two lines the channels' bits up.
uint shared_exponent(float3 colour)
{
    precise float3 held = min(max(colour, 0.0f), 65408.0f);
    precise float largest = max(max(max(asfloat(0x37800000u), held.r), held.g), held.b);
    uint power = (asuint(largest) + 0x07804000u) & 0x7f800000u;
    precise float3 lined = asfloat(power) + held;
    return ((asuint(lined.b) << 18u) | ((power << 4u) + 0x10000000u)) | (asuint(lined.g) << 9u) | (asuint(lined.r) & 0x1ffu);
}

// Stores a mip texel: floats in `plain_at` of table 1, or the shared-exponent word in `packed_at`.
void store_mip(uint table1, bool packed, uint plain_at, uint packed_at, uint2 at, float3 colour)
{
    RWTexture2D<float4> target = ResourceDescriptorHeap[min(list_word(table1, packed ? packed_at : plain_at), NULL_SLOT)];
    target[at] = packed ? asfloat(shared_exponent(colour)).xxxx : float4(colour, 0.0f);
}

// Row `i` of two threads' harmonics added: each sum held to the halves' range and rounded to a half
// (0x2060-0x2338).
float4 harmonics_sum(uint to, uint from, uint i)
{
    precise float4 sum = thread_harmonics[from * 7u + i] + thread_harmonics[to * 7u + i];
    return half_held(sum);
}

// Thread `to`'s harmonics with thread `from`'s added.
void add_harmonics(uint to, uint from)
{
    [unroll]
    for (uint i = 0u; i < 7u; i += 1u)
        thread_harmonics[to * 7u + i] = harmonics_sum(to, from, i);
}

// Two of the tree's steps at once, for PREFILTER_TREE_TWO: row `i` of (to + from) + (to2 + from2).
float4 harmonics_sum_of_sums(uint to, uint from, uint to2, uint from2, uint i)
{
    precise float4 sum = harmonics_sum(to2, from2, i) + harmonics_sum(to, from, i);
    return half_held(sum);
}

// The second-order harmonics' factors (0x19b4-0x1a3c).
static const float SH_FLAT = asfloat(0x3ce2dfcfu);          // the constant term times a texel's weight
static const float SH_TEXEL = asfloat(0x3dc90fdbu);         // a texel's weight, pi / 32
static const float SH_LINEAR = asfloat(0x3efa2a2cu);        // 0.4886
static const float SH_CROSS = asfloat(0x3f8bd89du);         // 1.0925
static const float SH_SQUARE = asfloat(0x3f723897u);        // 0.9462
static const float SH_SQUARE_LESS = asfloat(0xbea17b0fu);   // -0.3154
static const float SH_DIFFERENCE = asfloat(0x3f0bd89du);    // 0.5463

[numthreads(8, 4, 1)]
void main(uint3 group : SV_GroupID, uint3 thread_id : SV_GroupThreadID)
{
#ifndef PREFILTER_EMPTY
    uint table0 = ud[1u].x;
    uint table1 = ud[1u].y;
#if defined(PREFILTER_COMPUTED) || defined(PREFILTER_DUMP)
    unknown_zero = thread_id.z;
#endif
#ifndef PREFILTER_LITERAL_ZERO
    precise float below_all = float(thread_id.x) * 1e-30f;
    precise float unseen = below_all * below_all;
    runtime_zero = unseen;
#endif
    // 0x38, 0x90: the group's two probes are its threads' left and right halves, 4 x 4 threads each.
    uint2 t = uint2(thread_id.x & 3u, thread_id.y);
    uint half_ = thread_id.x >> 2u;
    uint lane = (t.y << 2u) | t.x;                          // 0x1cc8
    uint probe = ((group.x + ud[1u].z) << 1u) + half_;      // 0x3c
    uint2 cell = uint2(probe & 255u, probe >> 8u);          // 0xa0, 0xa4: the probe's place in the atlas
    uint own = half_ * 16u + lane;                          // the thread's harmonics
    uint first_texel = half_ * 64u;                         // the probe's texels

    // 0x28-0x64: the probe exists.
    RawView frame = raw_view(list_word(table0, 0x380u));
    ByteAddressBuffer frame_bytes = ResourceDescriptorHeap[frame.slot];
    uint2 counts = frame_bytes.Load2(raw_at(frame.base, 0x704u));
    bool valid = (counts.y * counts.x * pass_constant(table1, 0x1f4u)) > probe;
    uint normal_word = 0u;
    if (valid)
    {
        // 0x6c-0x88: and it is in use.
        RawView probes = raw_view(list_word(table0, 0x460u));
        ByteAddressBuffer probe_bytes = ResourceDescriptorHeap[probes.slot];
        uint2 record = probe_bytes.Load2(raw_at(probes.base, probe * 12u + 4u));
        valid = 0.0f <= asfloat(record.x);
        normal_word = record.y;
    }

    float written_scale = 0.0f;
    bool packed = false;
    if (valid)
    {
        // 0x94-0x110: the thread's 2 x 2 texels of the probe's 8 x 8, gathered at their shared corner.
        float2 texel_size = asfloat(frame_bytes.Load2(raw_at(frame.base, 0x714u)));
        float2 corner;
        corner.x = mul_legacy(texel_size.x, fadd(1.0f, float((cell.x << 3u) | (t.x << 1u))));
        corner.y = mul_legacy(texel_size.y, fadd(1.0f, float((cell.y << 3u) + (t.y << 1u))));
        Texture2D<float4> atlas = ResourceDescriptorHeap[min(list_word(table1, 0x20u), NULL_SLOT)];
        float4 reds = atlas.GatherRed(point_clamp, corner);
        float4 greens = atlas.GatherGreen(point_clamp, corner);
        float4 blues = atlas.GatherBlue(point_clamp, corner);

        // 0x11c, 0x158: the scales.
        RawView levels = raw_view(list_word(table0, 0x2e0u));
        ByteAddressBuffer level_bytes = ResourceDescriptorHeap[levels.slot];
        float2 scales = asfloat(level_bytes.Load2(raw_at(levels.base, 0u)));
        written_scale = scales.y;
        packed = pass_constant(table1, 0x2cu) != 0u;        // 0x8d8, 0x900

#ifdef PREFILTER_FLOOR
        // (a timing aid: the pass's reads and writes with nothing computed between them)
        Texture2D<float4> k_only = ResourceDescriptorHeap[min(list_word(table0, 0xa00u), NULL_SLOT)];
        float3 any = float3(reds.x + reds.y + reds.z + reds.w, greens.x + greens.y + greens.z + greens.w, blues.x + blues.y + blues.z + blues.w) * scales.x + k_only.Load(int3(0, 0, 0)).x;
        store_mip(table1, packed, 0xc0u, 0xe0u, (cell << 2u) + t, any);
        if ((t.x | t.y) < 2u)
            store_mip(table1, packed, 0x60u, 0xa0u, (cell << 1u) + t, any);
        if ((t.x | t.y) == 0u)
        {
            store_mip(table1, packed, 0x80u, 0x100u, cell, any);
            RawView floor_out = raw_view(list_word(table1, 0x40u));
            RWByteAddressBuffer floor_bytes = ResourceDescriptorHeap[min(list_word(table1, 0x40u), NULL_SLOT)];
            floor_bytes.Store4(raw_at(floor_out.base, probe * 56u), asuint(any.xyzx));
            floor_bytes.Store4(raw_at(floor_out.base, probe * 56u + 16u), asuint(any.xyzx));
            floor_bytes.Store4(raw_at(floor_out.base, probe * 56u + 32u), asuint(any.xyzx));
            floor_bytes.Store2(raw_at(floor_out.base, probe * 56u + 48u), asuint(any.xy));
        }
    }
#else
        // 0x204, 0x250, 0x308: the firefly weight's k.
        Texture2D<float4> k_texture = ResourceDescriptorHeap[min(list_word(table0, 0xa00u), NULL_SLOT)];
        float k = mul_legacy(asfloat(pass_constant(table1, 0x1d0u)), k_texture.Load(int3(0, 0, 0)).x);

        // 0x190-0x1f8: the four texels, scaled, into group memory with their weights. A gather's x is the
        // texel below the corner's left, y below its right, z above its right, w above its left.
        float3 colours[4];
        colours[0] = mul_legacy3(scales.x, float3(reds.w, greens.w, blues.w));      // (2x, 2y)
        colours[1] = mul_legacy3(scales.x, float3(reds.x, greens.x, blues.x));      // (2x, 2y + 1)
        colours[2] = mul_legacy3(scales.x, float3(reds.z, greens.z, blues.z));      // (2x + 1, 2y)
        colours[3] = mul_legacy3(scales.x, float3(reds.y, greens.y, blues.y));      // (2x + 1, 2y + 1)
        uint first_own = first_texel + ((t.x << 1u) << 3u) + (t.y << 1u);
        probe_texels[first_own] = float4(colours[0], firefly_weight(colours[0], k));
        probe_texels[first_own + 1u] = float4(colours[1], firefly_weight(colours[1], k));
        probe_texels[first_own + 8u] = float4(colours[2], firefly_weight(colours[2], k));
        probe_texels[first_own + 9u] = float4(colours[3], firefly_weight(colours[3], k));

        // 0x20c-0x300: the probe's normal from its three bytes, and the frame the harmonics are taken in.
        float n0 = fmad(asfloat(0x3c008081u), float(normal_word & 255u), -1.0f);
        float n1 = fmad(asfloat(0x3c008081u), float((normal_word >> 8u) & 255u), -1.0f);
        float n2 = fmad(asfloat(0x3c008081u), float((normal_word >> 16u) & 255u), -1.0f);
        float inverse = rsq_(fmad(n2, n2, fmad(n0, n0, mul_legacy(n1, n1))));
        float nz = mul_legacy(n2, inverse);                                         // v60
        float ny = mul_legacy(inverse, n1);                                         // v8
        float nx = mul_legacy(inverse, n0);                                         // v9
        float side = (0.0f <= nz) ? 1.0f : -1.0f;                                   // v14
        float over = rcp_(fmad(n2, inverse, side));                                 // 1 / (side + z)
        float y_over = mul_legacy(ny, over);                                        // v7
        float x_over = mul_legacy(over, nx);                                        // v31
        float side_x = mul_legacy(side, nx);                                        // v10
        float xy_over = mul_legacy(y_over, nx);                                     // v11
        float yy_less = fmad(y_over, ny, fneg(side));                               // v12
        float xx_less = fmad(x_over, side_x, -1.0f);                                // v66
        float side_xy = mul_legacy(side, xy_over);                                  // v14 from 0x300 on

        // 0x17c0-0x1cc0: the harmonics of the thread's own four texels: the constant term, three linear and
        // five quadratic ones, each of red, green and blue.
        // (every sum starts from the zero the driver cannot fold away: see `runtime_zero`)
        float3 flat = runtime_zero, lin_q = runtime_zero, lin_p = runtime_zero, lin_s = runtime_zero;
        float3 sq_sp = runtime_zero, sq_qp = runtime_zero, sq_sq = runtime_zero, sq_pp = runtime_zero, sq_ss_qq = runtime_zero;
        [unroll]
        for (uint j = 0u; j < 4u; j += 1u)
        {
            float3 d = texel_direction((t.x << 1u) + (j >> 1u), (t.y << 1u) + (j & 1u));
            // The direction in the normal's frame.
            float p = fmad(d.z, nz, fmad(d.y, ny, mul_legacy(d.x, side_x)));
            float q = fmad(d.z, ny, fmad(d.y, yy_less, mul_legacy(side_xy, d.x)));
            float s = fmad(d.z, nx, fmad(d.y, xy_over, mul_legacy(d.x, xx_less)));
            float3 colour = mul_legacy3(written_scale, colours[j]);
            float3 weighted = mul_legacy3(SH_TEXEL, colour);
            flat = fmad3(SH_FLAT, colour, flat);
            float cross_s = mul_legacy(SH_CROSS, s);
            float cross_q = mul_legacy(SH_CROSS, q);
            lin_q = fmad3(mul_legacy(SH_LINEAR, q), weighted, lin_q);
            lin_p = fmad3(mul_legacy(SH_LINEAR, p), weighted, lin_p);
            lin_s = fmad3(mul_legacy(SH_LINEAR, s), weighted, lin_s);
            sq_sp = fmad3(mul_legacy(cross_s, p), weighted, sq_sp);
            sq_qp = fmad3(mul_legacy(cross_q, p), weighted, sq_qp);
            sq_sq = fmad3(mul_legacy(cross_s, q), weighted, sq_sq);
            sq_pp = fmad3(fmad(SH_SQUARE, mul_legacy(p, p), SH_SQUARE_LESS), weighted, sq_pp);
            sq_ss_qq = fmad3(mul_legacy(SH_DIFFERENCE, fmad(s, s, fneg(mul_legacy(q, q)))), weighted, sq_ss_qq);
        }
        // 0x1ce0-0x1fb0: held, as halves, in the order of the 56 bytes stored: a low and a high half a dword.
        thread_harmonics[own * 7u] = half_held(float4(flat, lin_s.r));
        thread_harmonics[own * 7u + 1u] = half_held(float4(lin_q, lin_s.g));
        thread_harmonics[own * 7u + 2u] = half_held(float4(lin_p, lin_s.b));
        thread_harmonics[own * 7u + 3u] = half_held(float4(sq_sp, sq_ss_qq.r));
        thread_harmonics[own * 7u + 4u] = half_held(float4(sq_qp, sq_ss_qq.g));
        thread_harmonics[own * 7u + 5u] = half_held(float4(sq_sq, sq_ss_qq.b));
        thread_harmonics[own * 7u + 6u] = half_held(float4(sq_pp, 0.0f));
    }

    // (the console has none of these barriers: its group is one wave)
    GroupMemoryBarrierWithGroupSync();

    if (valid)
    {
        // 0x244-0x9b4: the 4 x 4 mip, a texel a thread.
        store_mip(table1, packed, 0xc0u, 0xe0u, (cell << 2u) + t,
            mip_texel(first_texel, mip_position_4(t), SPREAD_4, ROWS_4 + lane, written_scale));
        // 0x9bc-0x10b4: the 2 x 2 mip, by the threads of the probe's first 2 x 2.
        if ((t.x | t.y) < 2u)
            store_mip(table1, packed, 0x60u, 0xa0u, (cell << 1u) + t,
                mip_texel(first_texel, mip_position_2(t), SPREAD_2, ROWS_2 + (t.y << 1u) + t.x, written_scale));
        // 0x10c4-0x17b4: the 1 x 1 mip, by the probe's first thread.
        if ((t.x | t.y) == 0u)
            store_mip(table1, packed, 0x80u, 0x100u, cell + t,
                mip_texel(first_texel, mip_position_1(t), SPREAD_1, ROWS_1, written_scale));

#ifdef PREFILTER_TREE_TWO
        // (the tree's four steps as two: threads 0 to 3 each add the four threads 4 apart, in the tree's
        // order, then the first thread adds those four. Two barriers less, the same sums.)
        if (lane < 4u)
        {
            [unroll]
            for (uint i = 0u; i < 7u; i += 1u)
                thread_harmonics[own * 7u + i] = harmonics_sum_of_sums(own, own + 8u, own + 4u, own + 12u, i);
        }
    }
#else
        // 0x1fbc-0x23dc: the harmonics of the threads 8 apart added.
        if (lane < 8u)
            add_harmonics(own, own + 8u);
    }
    GroupMemoryBarrierWithGroupSync();
    if (valid && lane < 4u)                                 // 0x23f0
        add_harmonics(own, own + 4u);
    GroupMemoryBarrierWithGroupSync();
    if (valid && lane < 2u)                                 // 0x2830
        add_harmonics(own, own + 2u);
#endif
    GroupMemoryBarrierWithGroupSync();
    if (valid && lane == 0u)                                // 0x2c6c-0x30f4
    {
        uint dwords[14];
        [unroll]
        for (uint i = 0u; i < 7u; i += 1u)
        {
#ifdef PREFILTER_TREE_TWO
            float4 total = harmonics_sum_of_sums(own, own + 2u, own + 1u, own + 3u, i);
#else
            float4 total = harmonics_sum(own, own + 1u, i);
#endif
            // (every value is a half's already: the narrowing is exact)
            uint4 halves = f32tof16(total);
            dwords[i * 2u] = halves.x | (halves.y << 16u);
            dwords[i * 2u + 1u] = halves.z | (halves.w << 16u);
        }
        uint word = list_word(table1, 0x40u);
        RawView out_view = raw_view(word);
        RWByteAddressBuffer harmonics = ResourceDescriptorHeap[min(word, NULL_SLOT)];
        uint at = probe * 56u;
        harmonics.Store4(raw_at(out_view.base, at + 32u), uint4(dwords[8], dwords[9], dwords[10], dwords[11]));
        harmonics.Store4(raw_at(out_view.base, at + 16u), uint4(dwords[4], dwords[5], dwords[6], dwords[7]));
        harmonics.Store4(raw_at(out_view.base, at), uint4(dwords[0], dwords[1], dwords[2], dwords[3]));
        harmonics.Store2(raw_at(out_view.base, at + 48u), uint2(dwords[12], dwords[13]));
    }

#ifdef PREFILTER_DUMP
    // (for the test: the tables' values, as this form has them, behind the first probe's 56 bytes. The
    // computed form's are the card's own results; the test prints the tables from them and compares.)
    if (valid && probe == 0u)
    {
        RawView dump_view = raw_view(list_word(table1, 0x40u));
        RWByteAddressBuffer dump = ResourceDescriptorHeap[min(list_word(table1, 0x40u), NULL_SLOT)];
        uint dump_at = raw_at(dump_view.base, 4096u);
        [unroll]
        for (uint mip = 0u; mip < 3u; mip += 1u)
        {
            uint row = mip == 0u ? ROWS_4 + lane : mip == 1u ? ROWS_2 + (t.y << 1u) + t.x : ROWS_1;
            bool mine = mip == 0u || (mip == 1u ? (t.x | t.y) < 2u : (t.x | t.y) == 0u);
#ifdef PREFILTER_COMPUTED
            float2 position = mip == 0u ? mip_position_4(t) : mip == 1u ? mip_position_2(t) : mip_position_1(t);
            LobeFrame lobe = lobe_frame(position.x, position.y);
#endif
            [unroll]
            for (uint i = 0u; i < 8u; i += 1u)
            {
#ifdef PREFILTER_COMPUTED
                LobeSample s = lobe_sample(lobe, mip == 0u ? SPREAD_4 : mip == 1u ? SPREAD_2 : SPREAD_1, i + unknown_zero);
                uint4 entry = uint4(asuint(s.nol), s.texel, asuint(s.at));
#else
                uint4 entry = uint4(PREFILTER_SAMPLE_NOL[row * 8u + i], PREFILTER_SAMPLE_TEXEL[row * 8u + i], 0u, 0u);
#endif
                if (mine)
                    dump.Store4(dump_at + (row * 8u + i) * 16u, entry);
            }
        }
        [unroll]
        for (uint j = 0u; j < 4u; j += 1u)
        {
            uint2 texel = (t << 1u) + uint2(j >> 1u, j & 1u);
            dump.Store3(dump_at + 168u * 16u + (texel.x * 8u + texel.y) * 12u, asuint(texel_direction(texel.x, texel.y)));
        }
    }
#endif
#endif
#endif
}
