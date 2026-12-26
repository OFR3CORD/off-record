#ifndef LARP_CLOUD_LAYERS_INCLUDED
#define LARP_CLOUD_LAYERS_INCLUDED

// The title's cloud layers: what a march through the cloud shell takes at one point. Read from
// ef05293f6107fc99 (0x5b8-0x9d4; the layers' constants 0x3cc-0x5a0), whose bits this file gives when it is
// used in the console's order (console_float.hlsli). The same block is in cf7a9d328289d2a8.
//
// The shell lies between two spheres about the planet's centre. A point's height h is 0 at the inner
// sphere and 1 at the outer one. The coverage map (a 3-D texture over x, y and h) holds four channels, one
// per layer: how much of that layer is at the point. Two samples of a small detail volume, at two scales,
// erode each layer's coverage; what is left of the densest layer is the point's density.
//
// A layer's constants are 0x70 bytes of the frame's constants, four layers from +0xba0:
//   +0x00  at the profile's bottom: x, y the weights of the two detail terms, w the erosion's gain
//   +0x10  at the profile's top: the same three
//   +0x20  x the coverage's scale (the gain counts in full once scale * coverage reaches 1),
//          z, w the profile: saturate(h * w + z)
//   +0x30  x, y the weights of the first channel of detail samples A and B, w the erosion's base at no coverage
//   +0x40  x, y the weights of their second channel, w the base at full coverage
//   +0x60  x how much of the eroded amount leaves the coverage
// and for all layers, +0x950 of the frame's constants: x, y the remainder's ramp, saturate(|left| * y + x),
// z, w the factor at the ramp's ends.
//
// The constants are read where a layer is used, in every step that has coverage of it, and not once before
// the march. That is the faster way on the card measured (RTX 4080 SUPER, ef05293f6107fc99 on captured
// frames): a march that holds the four layers' 56 constants across its loop takes 0.109 to 0.115 ms a
// dispatch, one that reads them again where it needs them 0.073 to 0.079 ms, with the same bits. Loading a
// layer's rows at its first use and keeping them gains nothing (0.110 to 0.117): it is the values kept alive
// across the loop that cost, not the loads. The console keeps them in scalar registers, which cost a wave
// nothing; a host thread's registers are its own.

#include "console_float.hlsli"
#include "view_bytes.hlsli"

static const uint CLOUD_LAYERS_AT = 0xba0u;
static const uint CLOUD_LAYER_BYTES = 0x70u;
static const uint CLOUD_REMAINDER_AT = 0x950u;

struct CloudLayer
{
    float3 bottom;          // +0x00 x, y, w
    float3 top_less_bottom; // +0x10 less +0x00
    float coverage_scale;   // +0x20 x
    float profile_offset;   // +0x20 z
    float profile_scale;    // +0x20 w
    float2 first_channel;   // +0x30 x, y
    float2 second_channel;  // +0x40 x, y
    float base_empty;       // +0x30 w
    float base_span;        // +0x40 w less +0x30 w
    float eroded_share;     // +0x60 x
};

struct CloudRemainder
{
    float offset, scale;    // +0x950 x, y
    float low, span;        // z, and w less z
};

// Layer `index` (0 to 3) of the frame's constants.
CloudLayer cloud_layer(Bytes frame, uint index)
{
    uint at = CLOUD_LAYERS_AT + index * CLOUD_LAYER_BYTES;
    float4 row0 = row_at(frame, at);
    float4 row1 = row_at(frame, at + 0x10u);
    float4 row2 = row_at(frame, at + 0x20u);
    float4 row3 = row_at(frame, at + 0x30u);
    float4 row4 = row_at(frame, at + 0x40u);
    float4 row6 = row_at(frame, at + 0x60u);
    CloudLayer l;
    l.bottom = row0.xyw;
    l.top_less_bottom = float3(fsub(row1.x, row0.x), fsub(row1.y, row0.y), fsub(row1.w, row0.w));
    l.coverage_scale = row2.x;
    l.profile_offset = row2.z;
    l.profile_scale = row2.w;
    l.first_channel = row3.xy;
    l.second_channel = row4.xy;
    l.base_empty = row3.w;
    l.base_span = fsub(row4.w, row3.w);
    l.eroded_share = row6.x;
    return l;
}

CloudRemainder cloud_remainder(Bytes frame)
{
    float4 row = row_at(frame, CLOUD_REMAINDER_AT);
    CloudRemainder r;
    r.offset = row.x;
    r.scale = row.y;
    r.low = row.z;
    r.span = fsub(row.w, row.z);
    return r;
}

// One layer's density at a point of height h where its coverage is `coverage` (> 0), with the two detail
// samples as signed pairs (2 s - 1). The console's order, 0x760-0x7f8 for the first layer.
float cloud_layer_density(CloudLayer l, CloudRemainder left, float h, float coverage, float2 detail_a, float2 detail_b)
{
    float profile = clamp01(fmad(h, l.profile_scale, l.profile_offset));
    float term_b = mul_legacy(l.first_channel.y, detail_b.x);
    float term_a = mul_legacy(l.first_channel.x, detail_a.x);
    float base = fmad(l.base_span, coverage, l.base_empty);
    float weight_b = fmad(l.top_less_bottom.y, profile, l.bottom.y);
    float full = clamp01(fmul(l.coverage_scale, coverage));
    term_b = fmad(l.second_channel.y, detail_b.y, term_b);
    float weight_a = fmad(l.top_less_bottom.x, profile, l.bottom.x);
    term_a = fmad(l.second_channel.x, detail_a.y, term_a);
    float shape = fmad(term_b, weight_b, base);
    float gain = fmad(l.top_less_bottom.z, profile, l.bottom.z);
    shape = fmad(term_a, weight_a, shape);
    float amount = mul_legacy(gain, full);
    precise float eroded = max(0.0f, mul_legacy(amount, shape));
    float remains = fmad(fneg(eroded), l.eroded_share, coverage);
    float taken = mul_legacy(l.eroded_share, eroded);
    float ramp = clamp01(fmad(abs(remains), left.scale, left.offset));
    return mul_legacy(fmad(left.span, ramp, left.low), taken);
}

// The densest layer's density from the coverage map's sample (already faded in at the shell's inner edge)
// and the detail samples: only layers with coverage count (0x754-0x9bc).
float cloud_density(Bytes frame, float h, float4 coverage, float2 detail_a, float2 detail_b)
{
    CloudRemainder left = cloud_remainder(frame);
    precise float density = 0.0f;
    [unroll]
    for (uint i = 0u; i < 4u; i += 1u)
    {
        if (0.0f < coverage[i])
        {
            density = max(density, cloud_layer_density(cloud_layer(frame, i), left, h, coverage[i], detail_a, detail_b));
        }
    }
    return density;
}

#endif
