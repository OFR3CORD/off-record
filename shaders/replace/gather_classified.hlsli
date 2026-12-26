// gather_classified.hlsli: Gather_Classified, the march of the sky, the fog and the clouds along the ray of
// every pixel of the classified 8 x 4 tiles. One source for four console programs:
//   8bbcbda6008eaa37   class 2
//   776d835da5ffa646   class 18
//   915ed81ea580a276   class 3, with the local fog volumes   (GATHER_LOCAL_VOLUMES)
//   87df99711607dd60   class 19, with the local fog volumes  (GATHER_LOCAL_VOLUMES)
// The two of a pair differ in one instruction (0xac: the class whose tile list the group reads).
//
// Written from the console listing. What is compared on recorded frames stands in each program's own file.
// The second variant keeps the wave's union of volumes: "the pixel's own volumes" is control 4 below, a
// form that must FAIL the comparison wherever a tile straddles two cluster cells.
//
// What a thread does (addresses are those of 8bbcbda6's listing):
//   0x1c-0x33c    its pixel from the group's tile; the pixel's class picks one of the four pixels of the full
//                 picture under it; the farthest depth of its 3 x 3 block of the depth pyramid; the ray; where
//                 the march starts (behind the nearest depth, where the tile's mask says so)
//   0x340-0x59c   where the ray leaves the atmosphere's shell or enters the planet: where the march ends
//   0x5a0-0x71c   the jitter, the opaque depth, the gate (nothing to march: straight to the outputs)
//   0x720-0xab0   once a pixel: the phase functions of the angle between the ray and the sun
//   0xab8-0x40c4  the march, 10,000 steps at most (5 to 32 in the game). A step:
//     0xac8-0xbbc     its place, the height above the ground, the height in the cloud shell
//     0xbc4-0xe40     the five fog volumes at the place, the planet's shadow, the fog's amount
//     0xe44-0x158c    the cloud shell: coverage, three detail samples, four layers
//     0x1590-0x1804   the low layer under its height map
//     0x1808-0x1a8c   the shares of the step's scattering, the low layer's noise
//     0x1a90-0x1c38   the clouds' shadow map
//     0x1c40-0x2bf4   the sun's cascades: `count` compare samples along the step
//     0x2c00-0x3114   the sky's ambient light, the sun's colour, the phase of the step
//     0x3118-0x39dc   in cloud: a second march of 4 or more steps toward the light, the cloud's light
//     0x39e0-0x3c88   the light map over the ground, the step's light
//     0x3c8c-0x3df0   the state at the opaque depth, the integration
//     0x3df4-0x3f88   the next step's length
//     0x3f8c-0x4064   the step's slices of the two 3-D targets (pixels that are their block's farthest)
//     0x4068-0x40c4   whether the march ends
//   0x40d0-0x41bc the slices past the march's end
//   0x41c0-0x461c the seven 2-D outputs
//
// Without the local volumes the console code is 32-lane code with no operation across lanes: every scalar
// it reads from a lane (`v_readfirstlane`) is the same in all lanes. With them a step takes the volumes of
// ALL the wave's lanes that still march (two ORs over the wave, 0x18ec and 0x19a8 of 915ed81e), and every
// lane adds every one of them: local_volumes below keeps that, with WaveActiveBitOr, and so needs the
// group's 32 threads to be one wave, as the translation does. This file is that code instruction for
// instruction where a float is made (console_float.hlsli), so that it leaves the translation's bits. What
// it does differently makes no float: the views are opened and the tables' lists read once a thread, the
// cascades are one function and not four copies, and what does not change along the ray is not made again at
// every step: that goes for the constants too (below, "read once").
//
// The march takes as long as its longest ray, a step after the other, so what counts is how long a step waits.
//   - The constants of a step are read ONCE, before the march. Neither dxc nor the driver does that: of the 167
//     buffer reads in 915ed81e's loop 154 fetched the same bytes in every step. No step can write them: every
//     output of these programs is a texture. The cloud layers' rows and what only a step in cloud reads stay in
//     the step (cloud_layers.hlsli has a march that is slower when it holds them; here they give nothing in
//     the direct form, and no frame with many rays in cloud has been timed).
//   - The reads of a step that need only its place go out TOGETHER at its beginning, the two that give the
//     next step's length with them (they need where the step ends, which is known by then).
// The two are ONE change. Do not take one without the other: with the reads sent together and the constants still
// read in the step, the plain form is slower than the translation. Outside the game (examples/replay.rs --with),
// RTX 4080 SUPER, 915ed81e and 87df9971 of one recorded frame without a wait between them, ms, direct and plain form:
//   the translation 0.70; neither 0.65, 0.68; the reads together alone 0.60, 0.88; both 0.46, 0.50.
//
// The translation gives every loop at most 4,097 turns (a guard of the translator's); so does this file.
//
// Interface (the translation's): user data b0 space0, 8 dwords (4: table 0, 5: table 1, 7: the first group of
// this part of the dispatch); t252, t253 space1; eight immediate samplers.

#ifndef LARP_GATHER_CLASSIFIED_INCLUDED
#define LARP_GATHER_CLASSIFIED_INCLUDED

#include "view_heap_layout.hlsli"
#include "table_views.hlsli"
#include "console_float.hlsli"
#include "view_bytes.hlsli"
#include "cloud_layers.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };

// The console's sampler words, in the order the translation meets them.
SamplerState sampler_0 : register(s0, space0);              // 0x92, 0x14500000
SamplerState sampler_1 : register(s1, space0);              // 0x92, 0x18500000: the fog volumes
SamplerState sampler_2 : register(s2, space0);              // 0x180, 0x14500000: the cloud coverage
SamplerState sampler_3 : register(s3, space0);              // 0x0, 0x14500000
SamplerState sampler_4 : register(s4, space0);              // 0x0, 0x18500000: the detail volumes
SamplerState sampler_5 : register(s5, space0);              // 0x1b6, 0x18500000
SamplerState sampler_6 : register(s6, space0);              // 0x92, 0x14000000
SamplerComparisonState shadow_sampler : register(s7, space0); // 0x3092, 0x18500000

// GATHER_CONTROL: forms that are WRONG on purpose, for the tests: a comparison that passes them compared
// nothing. Never set in a build.
//   1  the cloud layers lose their third detail sample
//   2  the first cascade is taken whether or not the title allows it
//   3  the opaque depth's state is taken from the whole step
//   4  (with the local volumes) a lane takes only its own volumes, not the wave's
//   5  the sky's light from above is the coordinates it is read at
#ifndef GATHER_CONTROL
#define GATHER_CONTROL 0
#endif

#define lmul mul_legacy_flat
#define lmulk mul_legacy_k
#define lmul_minus_k mul_legacy_minus_k

static const uint LOOP_GUARD = 4096u;
static const float LOG2_E = asfloat(0x3fb8aa3bu);       // the console multiplies by -1.442695
static const float INV_4_PI = asfloat(0x3da2f983u);
static const float INV_PI = asfloat(0x3ea2f983u);
static const float METRE_TO_KM = asfloat(0x3a83126fu);  // 0.001
static const float SH_BAND = asfloat(0x3f62dfcfu);      // 0.886227

// The dwords that follow the code (0x4628): the four jitter phases, then eight offsets of half a texel.
static const uint CODE_WORDS[70] = {
    0x00000000u, 0x00000002u, 0x00000001u, 0x00000003u,
    0x00000000u, 0x00000000u, 0x00000000u, 0x3f000000u, 0x00000000u, 0x00000000u,
    0x00000000u, 0x3f000000u, 0x00000000u, 0x00000000u, 0x00000000u, 0x3f000000u,
    0x3f000000u, 0x3f000000u, 0x00000000u, 0x3f000000u, 0x00000000u, 0x3f000000u,
    0x00000000u, 0x3f000000u, 0x3f000000u, 0x3f000000u, 0x3f000000u, 0x3f000000u,
    0x00000000u, 0x00000000u, 0x00000000u, 0xbf810000u,
    0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u,
    0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u,
    0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u,
    0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u,
    0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u, 0xbf9f0000u
};
// Dword `index` of them, as the translation bounds the console's address.
uint code_word(int index) { return CODE_WORDS[min(uint(index) & 0x3fffffffu, 69u)]; }

// ---------------------------------------------------------------------------------------------------
// Views of bytes: a table's constant view, or a buffer view read as constants.

Bytes direct_view(ByteAddressBuffer view)
{
    Bytes b;
    b.view = view;
    b.first = 0u;
    return b;
}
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
uint byte_at(Bytes b, uint offset)
{
    uint at = b.first + offset;
    return min(at < b.first ? offset : at, VIEW_MAX_BYTE);
}
float  c1(Bytes b, uint offset) { return asfloat(b.view.Load(byte_at(b, offset))); }
float2 c2(Bytes b, uint offset) { return asfloat(b.view.Load2(byte_at(b, offset))); }
float3 c3(Bytes b, uint offset) { return asfloat(b.view.Load3(byte_at(b, offset))); }
float4 c4(Bytes b, uint offset) { return asfloat(b.view.Load4(byte_at(b, offset))); }
uint   cu(Bytes b, uint offset) { return b.view.Load(byte_at(b, offset)); }

// ---------------------------------------------------------------------------------------------------
// A layer of the cloud shell as the march's own steps take it: three detail samples, and the eroded amount
// leaves the coverage in full (0x1168-0x121c for the first layer). The march toward the light takes the
// two-sample form of cloud_layers.hlsli. A layer's constants are 0x70 bytes from +0xba0 of the frame's:
//   +0x00 x, y, z  the three detail terms' weights at the profile's bottom, w the gain there
//   +0x10          the same at its top
//   +0x20 x        the coverage's scale, z, w the profile
//   +0x30 x, y, z  the weights of the three samples' first channel, w the base at no coverage
//   +0x40 x, y, z  of their second channel, w the base at full coverage
float cloud_layer_density_3(Bytes frame, uint layer, float h, float coverage, float2 detail_a, float2 detail_b, float2 detail_c)
{
    const uint at = CLOUD_LAYERS_AT + layer * CLOUD_LAYER_BYTES;
    const float4 remainder = c4(frame, CLOUD_REMAINDER_AT);
    const float4 bottom = c4(frame, at);
    const float4 top = c4(frame, at + 0x10u);
    const float4 shape_row = c4(frame, at + 0x20u);
    const float4 first = c4(frame, at + 0x30u);
    const float4 second = c4(frame, at + 0x40u);

    float term_b = lmul(first.y, detail_b.x);
    float profile = clamp01(fmad(h, shape_row.w, shape_row.z));
    float term_a = lmul(first.x, detail_a.x);
    term_b = fmad(second.y, detail_b.y, term_b);
    float term_c = lmul(first.z, detail_c.x);
    float weight_b = fmad(fsub(top.y, bottom.y), profile, bottom.y);
    float weight_a = fmad(fsub(top.x, bottom.x), profile, bottom.x);
    term_a = fmad(second.x, detail_a.y, term_a);
    float sum = lmul(term_b, weight_b);
    float weight_c = fmad(fsub(top.z, bottom.z), profile, bottom.z);
    term_c = fmad(second.z, detail_c.y, term_c);
    float base = fmad(fsub(second.w, first.w), coverage, first.w);
    sum = fmad(term_a, weight_a, sum);
    float full = clamp01(lmul(shape_row.x, coverage));
    float gain = fmad(fsub(top.w, bottom.w), profile, bottom.w);
#if GATHER_CONTROL != 1
    sum = fmad(term_c, weight_c, sum);
#endif
    float amount = lmul(gain, full);
    float eroded = hmax(0.0f, lmul(amount, fadd(base, sum)));
    float ramp = clamp01(fmad(abs(fsub(coverage, eroded)), remainder.y, remainder.x));
    return lmul(fmad(fsub(remainder.w, remainder.z), ramp, remainder.z), eroded);
}

// The densest of the four layers with coverage (0x1130-0x14ec).
float cloud_density_3(Bytes frame, float h, float4 coverage, float2 detail_a, float2 detail_b, float2 detail_c)
{
    float density = 0.0f;
    [branch] if (0.0f < coverage.x)
    {
        density = hmax(0.0f, cloud_layer_density_3(frame, 0u, h, coverage.x, detail_a, detail_b, detail_c));
    }
    [branch] if (0.0f < coverage.y)
    {
        density = hmax(density, cloud_layer_density_3(frame, 1u, h, coverage.y, detail_a, detail_b, detail_c));
    }
    [branch] if (0.0f < coverage.z)
    {
        density = hmax(density, cloud_layer_density_3(frame, 2u, h, coverage.z, detail_a, detail_b, detail_c));
    }
    [branch] if (0.0f < coverage.w)
    {
        density = hmax(density, cloud_layer_density_3(frame, 3u, h, coverage.w, detail_a, detail_b, detail_c));
    }
    return density;
}

// ---------------------------------------------------------------------------------------------------
// The sun's four cascades.

// The rows of the pass's constants that place a point in them.
struct ShadowRows
{
    float3 by_x, by_y, by_z;    // +0x00, +0x10, +0x20: world to the shadow's space
    float3 scale[4];            // +0x90, a row a cascade
    float3 offset[4];           // +0xd0
};
ShadowRows shadow_rows(Bytes shadow_constants)
{
    ShadowRows rows;
    rows.by_x = c3(shadow_constants, 0x00u);
    rows.by_y = c3(shadow_constants, 0x10u);
    rows.by_z = c3(shadow_constants, 0x20u);
    [unroll]
    for (uint i = 0u; i < 4u; i += 1u)
    {
        rows.scale[i] = c3(shadow_constants, 0x90u + i * 16u);
        rows.offset[i] = c3(shadow_constants, 0xd0u + i * 16u);
    }
    return rows;
}

// World to the shadow's space (0x1d24-0x1d68).
float3 shadow_space(ShadowRows rows, float3 world)
{
    return float3(fmad(rows.by_z.x, world.z, fmad(rows.by_y.x, world.y, lmul(rows.by_x.x, world.x))),
                  fmad(rows.by_z.y, world.z, fmad(rows.by_y.y, world.y, lmul(rows.by_x.y, world.x))),
                  fmad(rows.by_z.z, world.z, fmad(rows.by_y.z, world.y, lmul(rows.by_x.z, world.x))));
}

struct CascadeRules
{
    bool depth_counts;      // the pass's +0x1c4: a place's depth in a cascade narrows it too
    bool first_allowed;     // +0x52c of the buffer at table 0 +0x120 is 1.0
    float half_width;       // 0.5 less twice the pass's +0x178
};

struct CascadePlace
{
    float2 atlas;           // where the place lies in the atlas of four cascades, one above the other
    float depth;
    float row;              // atlas.y before the quarter: the cascade's number and a half, plus the place's y
    float reach;            // how far from the cascade's middle, 0.5 at its edge
    uint cascade;
};

// How far a place lies from a cascade's middle (0x1d94-0x1dbc).
float cascade_reach(float3 place, bool depth_counts)
{
    float reach = hmax(abs(place.x), abs(place.y));
    if (depth_counts)
    {
        float deep = hmax(0.0f, fadd(asfloat(0xbecccccdu), abs(fadd(-0.5f, place.z))));
        reach = hmax(lmulk(deep, asfloat(0x40a00001u)), reach);
    }
    return reach;
}

// The nearest cascade that holds the place, the last one if none does (0x1d7c-0x1fc8, and three more times).
CascadePlace cascade_place(ShadowRows rows, CascadeRules rules, float3 shadow)
{
    float3 place[4];
    float reach[4];
    [unroll]
    for (uint i = 0u; i < 4u; i += 1u)
    {
        const float3 scale = rows.scale[i];
        const float3 offset = rows.offset[i];
        place[i] = float3(fmad(scale.x, shadow.x, offset.x), fmad(scale.y, shadow.y, offset.y), fmad(scale.z, shadow.z, offset.z));
        reach[i] = cascade_reach(place[i], rules.depth_counts);
    }
    uint holds = 8u;
    holds |= (rules.half_width > reach[0] && rules.first_allowed) ? 1u : 0u;
    holds |= (rules.half_width > reach[1]) ? 2u : 0u;
    holds |= (rules.half_width > reach[2]) ? 4u : 0u;

    CascadePlace p;
    p.cascade = firstbitlow(holds);
    const float3 own = place[p.cascade];
    p.reach = reach[p.cascade];
    p.row = fadd(fadd(0.5f, float(int(p.cascade))), own.y);
    p.atlas = float2(fadd(0.5f, own.x), lmulk(p.row, 0.25f));
    p.depth = own.z;
    return p;
}

// Whether a place may be looked up at all: inside the depth range and its cascade (0x2484-0x2558).
bool cascade_usable(CascadePlace p)
{
    return !(0.0f > p.depth || 1.0f < p.depth) && (abs(p.reach) <= 0.5f);
}

// ---------------------------------------------------------------------------------------------------

// The two distances along a ray at which it crosses a sphere, from the quadratic's terms: near side in x,
// far side in y. False, and nothing set, where it does not (0x40c-0x444).
bool sphere_crossings(float b, float c, float direction_sq, inout float2 crossings)
{
    float disc = fmad(b, b, fneg(lmul(c, lmulk(direction_sq, 4.0f))));
    if ((0.0f > disc) || (0.0f == direction_sq))
    {
        return false;
    }
    float root = sqrt_(disc);
    float inv_two_a = rcp_(fadd(direction_sq, direction_sq));
    crossings.x = lmul(fsub(fneg(b), root), inv_two_a);
    crossings.y = lmul(fsub(root, b), inv_two_a);
    return true;
}

// What the march needs of the angle between the ray and the sun, made once a pixel (0x738-0xaac).
struct Phases
{
    float two_cos;          // v44
    float rayleigh;         // v45: 3 / (16 pi) (1 + cos^2)
    float droplets;         // v46: two lobes fitted to the droplets' size
    float ramp;             // v47: the angle from 30 degrees on, 0..1 over 30 degrees
    float haze;             // v48: Cornette-Shanks with the sky's g
    float forward;          // v49: Henyey-Greenstein with the frame's g, times its weight
    float3 glow;            // v50-v52: the sun's glow from its table, by the side of the sky
};

Phases ray_phases(Bytes frame, Bytes sky, Texture2D<float4> glow_table, float cos_raw)
{
    const float cosine = clamp_lit(cos_raw, -1.0f, 1.0f);       // v32
    const float size = c1(frame, 0x7ecu);                        // s79
    const float2 forward_g = c2(frame, 0xa00u);                  // s84, s85
    const float haze_g = c1(sky, 0x6cu);                         // s6
    const float2 glow_scale = c2(frame, 0x470u);                 // s2, s3

    float lobe_a_exp = rcp_(fadd(asfloat(0xbfd5f506u), size));
    float span_exp = rcp_(fadd(asfloat(0x40b0e76du), size));
    float forward_g2 = lmul(forward_g.x, forward_g.x);
    float mix_exp = fadd(asfloat(0xbf243ec9u), size);
    float haze_g2 = lmul(haze_g, haze_g);
    float forward_top = fsub(1.0f, forward_g2);
    float forward_base = fadd(1.0f, forward_g2);
    float haze_norm = rcp_(fadd(2.0f, haze_g2));
    float haze_top = fsub(1.0f, haze_g2);
    float haze_base = fadd(1.0f, haze_g2);
    lobe_a_exp = lmul_minus_k(lobe_a_exp, asfloat(0x3e1256a2u));
    haze_top = lmulk(haze_top, asfloat(0x3df47645u));

    // The angle from its cosine: sqrt(1 - |c|) times a cubic in |c| (0x88c-0x928).
    const float size_c = abs(cosine);
    float cubic = fmad(size_c, asfloat(0xbc996e30u), asfloat(0x3d981627u));
    float root = fsub(1.0f, size_c);
    const bool unordered = !(size_c >= 0.0f);
    const bool toward = 0.0f < cosine;
    float lobe_a = exp2_(lobe_a_exp);
    cubic = fmad(size_c, cubic, asfloat(0xbe593484u));
    span_exp = lmulk(span_exp, asfloat(0x413f6cf1u));
    haze_top = lmul(haze_top, haze_norm);
    float one_cos2 = fmad(cosine, cosine, 1.0f);
    root = sqrt_(root);
    cubic = fmad(size_c, cubic, asfloat(0x3fc90da4u));
    span_exp = fsub(asfloat(0x40a758f9u), span_exp);
    const float glow_side = toward ? glow_scale.x : glow_scale.y;
    float lobe_a2 = fmul(lobe_a, lobe_a);
    mix_exp = rcp_(mix_exp);
    float acute = fmul(root, cubic);
    float obtuse = fmad(fneg(root), cubic, asfloat(0x40490fdbu));
    const float glow_u = toward ? asfloat(0x3ee00000u) : asfloat(0x3f100000u);
    float lobe_b_exp = fadd(asfloat(0x407a4231u), size);
    float lobe_a_base = fadd(1.0f, lobe_a2);
    float span = exp2_(span_exp);
    const float folded = unordered ? obtuse : acute;
    mix_exp = lmulk(mix_exp, asfloat(0x3f5d4290u));
    float lobe_a_top = fsub(1.0f, lobe_a2);
    float cos2 = fmul(cosine, cosine);
    lobe_b_exp = rcp_(lobe_b_exp);
    const float glow_v = clamp01(lmulk(folded, asfloat(0x403758b4u)));
    mix_exp = fsub(asfloat(0xbf75eeb0u), mix_exp);
    lobe_a_top = lmulk(lobe_a_top, INV_4_PI);
    const bool positive = !(-0.0f >= cosine);

    const float3 glow = glow_table.SampleLevel(sampler_0, float2(glow_u, glow_v), 0.0f).rgb;    // 0x970

    Phases p;
    lobe_b_exp = lmulk(lobe_b_exp, asfloat(0x404bc226u));
    p.rayleigh = lmulk(one_cos2, asfloat(0x3d747645u));
    lobe_b_exp = fsub(asfloat(0xbf1e6b0du), lobe_b_exp);
    float lobe_b = exp2_(lobe_b_exp);
    p.two_cos = fadd(cosine, cosine);
    float angle = positive ? obtuse : acute;
    float lobe_a_den = fmad(fneg(p.two_cos), lobe_a, lobe_a_base);
    forward_base = fmad(forward_g.x, fneg(p.two_cos), forward_base);
    haze_base = fmad(haze_g, fneg(p.two_cos), haze_base);
    float span_third = lmulk(span, asfloat(0x3eaaaaabu));
    float lobe_b2 = fmul(lobe_b, lobe_b);
    lobe_a_den = log2_(lobe_a_den);
    angle = fadd(asfloat(0xbf060a92u), angle);
    float lobe_b_base = fadd(1.0f, lobe_b2);
    forward_base = log2_(forward_base);
    float twice_b2 = fadd(lobe_b2, lobe_b2);
    float lobe_b_top = fsub(1.0f, lobe_b2);
    float lobe_b_den = fmad(fneg(p.two_cos), lobe_b, lobe_b_base);
    haze_base = log2_(haze_base);
    lobe_a_den = lmulk(lobe_a_den, 1.5f);
    float norm_b = fadd(1.0f, twice_b2);
    lobe_b_top = lmulk(lobe_b_top, INV_4_PI);
    lobe_b_den = log2_(lobe_b_den);
    forward_base = lmulk(forward_base, 1.5f);
    norm_b = lmul(norm_b, span_third);
    lobe_a_den = exp2_(lobe_a_den);
    haze_base = lmulk(haze_base, 1.5f);
    norm_b = fadd(1.0f, norm_b);
    lobe_b_den = lmulk(lobe_b_den, 1.5f);
    forward_base = exp2_(forward_base);
    lobe_b_den = exp2_(lobe_b_den);
    haze_base = exp2_(haze_base);
    lobe_b_den = rcp_(lobe_b_den);
    forward_base = rcp_(forward_base);
    lobe_a_den = rcp_(lobe_a_den);
    float lobe_b_part = lmul(lobe_b_top, lobe_b_den);
    float mix = exp2_(mix_exp);
    float shaped = fmad(cos2, span, 1.0f);
    float forward = lmul(forward_top, forward_base);
    float haze = lmul(haze_top, one_cos2);
    norm_b = rcp_(norm_b);
    float lobe_a_part = lmul(lobe_a_top, lobe_a_den);
    shaped = lmul(lobe_b_part, shaped);
    forward = lmulk(forward, INV_4_PI);
    p.ramp = clamp01(lmulk(angle, asfloat(0x3ff47645u)));
    haze_base = rcp_(haze_base);
    float lobe_gap = fmad(shaped, norm_b, fneg(lobe_a_part));
    p.forward = lmul(forward_g.y, forward);
    p.haze = lmul(haze, haze_base);
    p.droplets = fmad(mix, lobe_gap, lobe_a_part);
    p.glow = float3(lmul(glow_side, glow.r), lmul(glow_side, glow.g), lmul(glow_side, glow.b));
    return p;
}

#ifdef GATHER_LOCAL_VOLUMES
// ---------------------------------------------------------------------------------------------------
// One local fog volume at a step (0x1a08-0x1ec4 of 915ed81e). A volume is 9 rows of 16 bytes of the view
// at table 0 +0xc80, from row 9 v + 2:
//   row 0  x, y, z its middle; w two halves: the powers of the first and the second falloff
//   row 1  x low half: its share of the evening sum; y two halves: the noise's offset and scale;
//          z bytes 0 and 1: two phase shares / 255, high half: the forward share;
//          w bits 0-1: 0 adds, else blends; bit 2: a box; bits 3-7 and 8-12: the sun tint's two ends / 31;
//          high half: the power of the third falloff
//   row 2  halves: the noise's scale and offset along the three axes; z low half: the low layer's motion
//   row 3  w two halves: the low layer's two shapes
//   row 4  w byte 0: the strength
//   rows 5 to 8  into the volume's space, and what bends it into a cone (as in 7ddd1b511732d145)
// and two rows of the buffer at table 0 +0xa0: 2 v its scattering, 2 v + 1 its extinction.
float half_low(uint word) { return f16tof32(word & 0xffffu); }
float half_high(uint word) { return f16tof32(word >> 16u); }

void local_volume(Bytes volumes, Buffer<float4> colours, Texture3D<float4> noise, uint volume, float3 seen_at,
                  inout float3 low_scatter, inout float3 extinction, inout float3 cloud_scatter, inout float3 fog_scatter, inout float3 shares,
                  inout float2 low_shape, inout float low_move, inout float forward_g, inout float even_sum, inout float scattering,
                  inout float volume_mix)
{
    const uint first = (volume * 9u + 2u) << 4u;
    const float3 scatter_colour = colours[min(volume * 2u, ELEMENT_INDEX_MAX)].xyz;         // v104-v106
    const float3 extinction_colour = colours[min(volume * 2u + 1u, ELEMENT_INDEX_MAX)].xyz; // v101-v103
    const uint4 row_0 = asuint(c4(volumes, first));
    const uint4 row_1 = asuint(c4(volumes, first + 0x10u));
    const float4 into_x = c4(volumes, first + 0x50u);                           // s8-s11
    const float4 into_y = c4(volumes, first + 0x60u);                           // s12-s15
    const float4 into_z = c4(volumes, first + 0x70u);                           // s16-s19
    const float4 cone = c4(volumes, first + 0x80u);                             // s20-s23

    // The place in the volume's space, and on which of the cone's round slices it lies (0x1a80-0x1b20).
    const float from_x = fsub(seen_at.x, asfloat(row_0.x));
    const float from_y = fsub(seen_at.y, asfloat(row_0.y));
    const float from_z = fsub(seen_at.z, asfloat(row_0.z));
    const float bend = ((cone.z < 0.0f) || (cone.z > 0.0f)) ? cone.z : asfloat(0x38d1b717u);
    const float z = fmad(into_z.z, from_z, fmad(into_y.z, from_y, lmul(into_x.z, from_x)));     // v110
    const float y = fmad(into_z.y, from_z, fmad(into_y.y, from_y, lmul(into_x.y, from_x)));     // v111
    const float x = fmad(into_z.x, from_z, fmad(into_y.x, from_y, lmul(into_x.x, from_x)));     // v100
    const float b = fmad(fneg(cone.z), y, fmad(cone.y, z, 1.0f));
    const float under_root = fmad(bend, lmulk(y, 4.0f), fmul(b, b));
    const float slice = lmul(fsub(sqrt_(under_root), b), rcp_(fadd(bend, bend)));           // v107
    const float across = lmul(z, rcp_(fmad(slice, cone.z, 1.0f)));                          // v108
    const float side = lmul(x, rcp_(fmad(cone.x, across, fmad(slice, cone.w, 1.0f))));      // v109
    float3 out_by;                                                              // v111, v110, v100
    if (((row_1.w >> 2u) & 1u) == 1u)
    {
        out_by = float3(abs(side), abs(slice), abs(across));
    }
    else
    {
        const float distance = sqrt_(fmad(side, side, fmad(across, across, fmul(slice, slice))));
        out_by = float3(distance, distance, distance);
    }

    // Three falloffs, each to its power (0x1b84-0x1c38).
    const float fall_0 = clamp01(exp2_(lmul(half_high(row_0.w), log2_(clamp01(fmad(into_x.w, fneg(out_by.x), into_x.w))))));
    const float fall_1 = clamp01(exp2_(lmul(half_low(row_0.w), log2_(clamp01(fmad(into_y.w, fneg(out_by.y), into_y.w))))));
    const float fall_2 = clamp01(exp2_(lmul(half_high(row_1.w), log2_(clamp01(fmad(into_z.w, fneg(out_by.z), into_z.w))))));
    const float strength = float(cu(volumes, first + 0x4cu) & 0xffu);
    const float weight = lmul(strength, lmul(lmul(lmulk(fall_0, asfloat(0x3b808081u)), fall_1), fall_2));    // v100

    // Noise eats into it from its edge (0x1c48-0x1cf8).
    const float noise_offset = half_low(row_1.y);
    const float noise_scale = half_high(row_1.y);
    float eaten = weight;                                                       // v112
    [branch] if (!((0.0f == noise_offset) || (asfloat(0x461c4000u) <= noise_scale)))
    {
        const uint4 row_2 = asuint(c4(volumes, first + 0x20u));
        const float3 noise_at = float3(fmad(half_high(row_2.x), side, half_low(row_2.x)), fmad(half_high(row_2.w), slice, half_high(row_2.y)),
                                       fmad(half_low(row_2.w), across, half_low(row_2.y)));
        const float grain = clamp01(fmad(noise.SampleLevel(sampler_4, noise_at, 0.0f).x, noise_scale, noise_offset));
        const float inv_raw = rcp_(grain);
        const float inv_grain = ((asuint(inv_raw) & 0x7fffffffu) == 0x7f800000u) ? abs(inv_raw) : inv_raw;
        eaten = clamp01(lmul(inv_grain, fadd(fadd(-1.0f, weight), grain)));
    }

    // What the volume gives (0x1d24-0x1de4).
    float3 scatter = float3(lmul(scatter_colour.x, eaten), lmul(scatter_colour.y, eaten), lmul(scatter_colour.z, eaten));          // v107, v105, v106
    float3 thicker = float3(lmul(extinction_colour.x, eaten), lmul(extinction_colour.y, eaten), lmul(extinction_colour.z, eaten)); // v101-v103
    float brightest = max3_(scatter.x, scatter.y, scatter.z);                   // v104
    const uint low_shapes = cu(volumes, first + 0x3cu);
    float to_even = lmul(half_low(row_1.x), brightest);                         // v110
    float to_forward = lmul(half_high(row_1.z), brightest);                     // v111
    float to_share_y = lmul(lmulk(float((row_1.z >> 8u) & 0xffu), asfloat(0x3b808081u)), brightest);    // v112
    float to_share_x = lmul(lmulk(float(row_1.z & 0xffu), asfloat(0x3b808081u)), brightest);            // v113
    const float tint_from = lmulk(float((row_1.w >> 3u) & 31u), asfloat(0x3d042108u));                  // v109
    const float tint_to = lmulk(float((row_1.w >> 8u) & 31u), asfloat(0x3d042108u));                    // v108
    float to_shape_y = lmul(half_low(low_shapes), brightest);                   // v114
    float to_shape_x = lmul(half_high(low_shapes), brightest);                  // v115
    float to_move = lmul(half_low(cu(volumes, first + 0x28u)), brightest);      // v116

    // 0x1df0-0x1e7c: a volume that blends takes the place of what is there, by its weight before the noise.
    if ((row_1.w & 3u) != 0u)
    {
        const float rest = fsub(1.0f, weight);
        scatter = float3(lmul(fsub(scatter.x, low_scatter.x), weight), lmul(fsub(scatter.y, low_scatter.y), weight), lmul(fsub(scatter.z, low_scatter.z), weight));
        thicker = float3(lmul(fsub(thicker.x, extinction.x), weight), lmul(fsub(thicker.y, extinction.y), weight), lmul(fsub(thicker.z, extinction.z), weight));
        to_even = lmul(fsub(to_even, even_sum), weight);
        to_forward = lmul(fsub(to_forward, forward_g), weight);
        to_share_y = lmul(fsub(to_share_y, shares.y), weight);
        to_share_x = lmul(fsub(to_share_x, shares.x), weight);
        to_shape_x = lmul(fsub(to_shape_x, low_shape.x), weight);
        to_shape_y = lmul(fsub(to_shape_y, low_shape.y), weight);
        to_move = lmul(fsub(to_move, low_move), weight);
        brightest = lmul(fsub(brightest, scattering), weight);
        cloud_scatter = float3(lmul(rest, cloud_scatter.x), lmul(rest, cloud_scatter.y), lmul(rest, cloud_scatter.z));
        fog_scatter = float3(lmul(rest, fog_scatter.x), lmul(rest, fog_scatter.y), lmul(rest, fog_scatter.z));
        shares.z = lmul(rest, shares.z);
    }

    // 0x1e80-0x1ec4.
    low_scatter = float3(fadd(low_scatter.x, scatter.x), fadd(low_scatter.y, scatter.y), fadd(low_scatter.z, scatter.z));
    const float tint_step = fmad(tint_to, fsub(volume_mix, tint_from), fsub(tint_from, volume_mix));
    low_shape = float2(fadd(low_shape.x, to_shape_x), fadd(low_shape.y, to_shape_y));
    low_move = fadd(low_move, to_move);
    shares.y = fadd(shares.y, to_share_y);
    shares.x = fadd(shares.x, to_share_x);
    even_sum = fadd(even_sum, to_even);
    forward_g = fadd(forward_g, to_forward);
    extinction = float3(fadd(extinction.x, thicker.x), fadd(extinction.y, thicker.y), fadd(extinction.z, thicker.z));
    scattering = fadd(brightest, scattering);
    volume_mix = fmad(tint_step, weight, volume_mix);
}
#endif

// ---------------------------------------------------------------------------------------------------

[numthreads(8, 4, 1)]
void main(uint3 group : SV_GroupID, uint3 thread : SV_GroupThreadID)
{
    const uint table0 = ud[1].x;
    const uint table1 = ud[1].y;

#ifdef LARP_DIRECT_CONSTANTS
    const Bytes frame = direct_view(larp_direct_128);
    const Bytes sky = direct_view(larp_direct_129);
#ifdef GATHER_LOCAL_VOLUMES
    // (The volumes' constants are in this view, read by the volume's number: the translation has it in
    // the list, not on a root view.)
    const Bytes scale = constants_view(table_word(table0, 0xc80u));
#else
    const Bytes scale = direct_view(larp_direct_130);
#endif
    const Bytes shadow_constants = direct_view(larp_direct_131);
    const Bytes view = direct_view(larp_direct_132);
#else
    const Bytes frame = constants_view(table_word(table0, 0xca0u));
    const Bytes sky = constants_view(table_word(table0, 0xc60u));
    const Bytes scale = constants_view(table_word(table0, 0xc80u));
    const Bytes shadow_constants = constants_view(table_word(table1, 0x260u));
    const Bytes view = constants_view(table_word(table1, 0x280u));
#endif
    const Bytes rays = buffer_view(table_word(table1, 0x40u));
    const Bytes planet = buffer_view(table_word(table0, 0x100u));
    const Bytes misc = buffer_view(table_word(table0, 0x120u));
    const Bytes exposure = buffer_view(table_word(table0, 0xc0u));
    const Bytes sun = buffer_view(table_word(table0, 0x160u));

    // ---- 0x1c-0xf0: the group's tile, the thread's pixel of the classified picture.
    const uint2 tiles = asuint(c2(frame, 0x970u));
    Buffer<float4> tile_list = ResourceDescriptorHeap[table_slot(table1, 0x20u)];
    const uint tile = asuint(tile_list[min(tiles.x * tiles.y * GATHER_CLASS + group.x + ud[1].w, ELEMENT_INDEX_MAX)].x);
    const uint2 pixel = uint2(((tile << 3u) & 0x7f8u) + thread.x, (((tile >> 8u) & 0xffu) << 2u) + thread.y);

    // ---- 0xf4-0x294: the pixel's class and depth; the farthest depth of its 3 x 3 block.
    Texture2D<float4> classified = ResourceDescriptorHeap[table_slot(table1, 0xa0u)];
    const float2 own = classified.Load(int3(pixel, 0)).xy;
    const float depth = own.y;                                                  // v4
    const uint2 block = pixel / 3u;                                             // v9, v10
    const int3 corner = int3(block * 3u, 0);
    float farthest = hmax(0.0f, classified.Load(corner).y);
    farthest = max3_(farthest, classified.Load(corner, int2(1, 0)).y, classified.Load(corner, int2(2, 0)).y);
    farthest = max3_(farthest, classified.Load(corner, int2(0, 1)).y, classified.Load(corner, int2(1, 1)).y);
    farthest = max3_(farthest, classified.Load(corner, int2(2, 1)).y, classified.Load(corner, int2(0, 2)).y);
    farthest = max3_(farthest, classified.Load(corner, int2(1, 2)).y, classified.Load(corner, int2(2, 2)).y);
    const bool is_farthest = depth == farthest;                                 // s0: it writes the 3-D targets

    // The class says which of the four full-size pixels under the pixel is marched.
    const uint which = uint(own.x);
    const uint2 full = uint2((pixel.x << 1u) | ((which == 1u || which == 2u) ? 1u : 0u),
                             (pixel.y << 1u) | ((which == 2u || which == 3u) ? 1u : 0u));
    const float2 texel = c2(frame, 0x1b0u);
    const float u = fmul(texel.x, fadd(0.5f, float(full.x)));                   // v3
    const float v = fmul(texel.y, fadd(0.5f, float(full.y)));                   // v2

    // ---- 0x224-0x2a4: the ray.
    const float ndc_x = fmad(u, 2.0f, -1.0f);
    const float ndc_y = fmad(v, -2.0f, 1.0f);
    const float3 ray_x = c3(rays, 0x10u);
    const float3 ray_y = c3(rays, 0x1cu);
    const float3 ray_z = c3(rays, 0x28u);
    const float dx = fmad(ray_x.x, ndc_x, fmad(ndc_y, ray_x.y, ray_x.z));       // v6
    const float dy = fmad(ray_y.x, ndc_x, fmad(ndc_y, ray_y.y, ray_y.z));       // v7
    const float dz = fmad(ray_z.x, ndc_x, fmad(ndc_y, ray_z.y, ray_z.z));       // v5

    // ---- 0x224-0x338: where the march starts. A mask of 16 rows a word says where something near may
    // stand in front; there it starts behind the nearest of four depths.
    float start = 0.0f;                                                         // v8
    {
        const float2 mask_scale = c2(rays, 0x44u);
        const uint2 mask_size = asuint(c2(misc, 0x384u));
        const uint mask_row = uint(fmul(mask_scale.y, v));
        const uint2 mask_at = uint2(min(mask_size.x - 1u, uint(fmul(mask_scale.x, u))), min(mask_size.y - 1u, mask_row >> 4u));
        Texture2D<uint4> near_mask = ResourceDescriptorHeap[table_slot(table0, 0x8e0u)];
        [branch] if ((near_mask.Load(int3(mask_at, 0)).x & (1u << (mask_row & 15u))) != 0u)
        {
            Texture2D<float4> near_depth = ResourceDescriptorHeap[table_slot(table1, 0x80u)];
            const float4 four = near_depth.Gather(sampler_0, float2(u, v));
            const float nearest = hmin(min3_(four.x, four.y, four.z), four.w);
            if (0.0f < nearest)
            {
                const float2 to_distance = c2(rays, 0x08u);
                start = hmax(0.0f, lmul(to_distance.x, rcp_(fsub(fadd(to_distance.y, 1.0f), nearest))));
            }
        }
    }

    // ---- 0x340-0x518: the atmosphere's shell (metres) and the planet (kilometres) along the ray.
    const float3 camera = c3(view, 0xc0u);                                      // s64-s66
    const float2 centre = c2(planet, 0x258u);                                   // s54, s55
    const float4 shell = c4(frame, 0x3e0u);                                     // s56-s59: floor, thickness, 1 / thickness
    const float3 ground = c3(frame, 0x914u);                                    // s48-s50: .y the planet's radius
    const float km_radius = c1(sky, 0x20u);                                     // s60
    const float from_x = fsub(0.0f, camera.x);                                  // v140
    const float from_y = fsub(0.0f, camera.y);                                  // v137
    const float from_z = fsub(0.0f, camera.z);                                  // v138
    const float direction_sq = fmad(dz, dz, fmad(dx, dx, fmul(dy, dy)));        // v15

    float2 shell_crossings = float2(-1.0f, -1.0f);                              // v14, v13
    {
        const float rel_y = fsub(fneg(camera.y), centre.y);
        const float rel_x = fsub(fneg(camera.x), centre.x);
        const float rel_z = fadd(ground.y, fneg(camera.z));
        const float radius = fadd(shell.y, ground.y);
        float c = fadd(fmul(rel_y, rel_y), fmul(rel_x, rel_x));
        float b = lmul(rel_y, dy);
        c = fadd(fmul(rel_z, rel_z), c);
        b = fmad(rel_x, dx, b);
        b = twice(fmad(rel_z, dz, b));
        c = fsub(c, fmul(radius, radius));
        sphere_crossings(b, c, direction_sq, shell_crossings);
    }
    float planet_near = asfloat(0xc47a0000u);                                   // v17: -1000
    float planet_far = asfloat(0xc47a0000u);                                    // v27
    {
        const float3 km_centre = c3(sky, 0x24u);                                // s61-s63
        const float rel_z = fadd(km_radius, fsub(lmulk(from_z, METRE_TO_KM), km_centre.z));
        const float rel_x = fsub(lmulk(from_x, METRE_TO_KM), km_centre.x);
        const float rel_y = fsub(lmulk(from_y, METRE_TO_KM), km_centre.y);
        float c = fadd(fmul(rel_y, rel_y), fmul(rel_x, rel_x));
        float b = lmul(rel_y, dy);
        c = fadd(fmul(rel_z, rel_z), c);
        b = fmad(rel_x, dx, b);
        b = twice(fmad(rel_z, dz, b));
        c = fsub(c, lmul(km_radius, km_radius));
        float2 km = float2(0.0f, 0.0f);
        if (sphere_crossings(b, c, direction_sq, km))
        {
            planet_far = fmul(asfloat(0x447a0000u), km.y);
            planet_near = fmul(asfloat(0x447a0000u), km.x);
        }
    }

    // ---- 0x51c-0x5e4: where the march ends.
    float end;                                                                  // v26
    if ((0.0f < planet_near) && (0.0f < planet_far) && (c1(rays, 0x38u) < depth))
    {
        end = min3_(depth, planet_near, planet_far);
    }
    else
    {
        const float leaves = hmin(depth, hmax(shell_crossings.x, shell_crossings.y));
        end = ((0.0f < shell_crossings.x) || (0.0f < shell_crossings.y)) ? leaves : 0.0f;
    }
    const float4 limits = c4(frame, 0x804u);                                    // s68-s71
    end = hmin(limits.y, end);

    // ---- 0x5a0-0x688: the jitter, the limit of the brightest scattering, the opaque depth.
    Texture2DArray<float4> noise = ResourceDescriptorHeap[table_slot(table0, 0x960u)];
    const float phase = lmulk(float(int(code_word(int(c1(frame, 0x4b0u))))), 0.25f);
    const float jitter = fract_(fadd(phase, noise.Load(int4(full & 63u, 0, 0)).x));     // v35
    const float2 limit_scale = c2(scale, 0x08u);
    Texture2D<float4> peak_limits = ResourceDescriptorHeap[table_slot(table1, 0xc0u)];
    const int3 limit_at = int3(int(uint(lmul(limit_scale.x, u))), int(uint(lmul(limit_scale.y, v))), 0);
    const float peak_limit = peak_limits.Load(limit_at).x;                      // v34
    float opaque = asfloat(0xffffffffu);                                        // v11
    bool has_opaque = false;                                                    // v17
    [branch] if ((asuint(c1(frame, 0x96cu)) & 0x200u) != 0u)
    {
        Texture2D<float4> opaque_depth = ResourceDescriptorHeap[table_slot(table1, 0x100u)];
        opaque = opaque_depth.Load(int3(pixel, 0)).x;
        has_opaque = asuint(opaque) != 0xffffffffu;
    }

    // ---- The march's state, as it stands for a pixel with nothing to march (0x68c-0x704).
    const float2 opaque_enough = c2(frame, 0x418u);                             // s62, s63
    float3 radiance = float3(0.0f, 0.0f, 0.0f);                                 // v12-v14
    float3 trans = float3(1.0f, 1.0f, 1.0f);                                    // v29-v31
    float3 held_radiance = float3(0.0f, 0.0f, 0.0f);                            // v33, v28, v27: at the opaque depth
    float3 held_trans = float3(1.0f, 1.0f, 1.0f);                               // v38, v39, v37
    bool held = false;                                                          // v25
    float clear_depth = start;                                                  // v24: where the ray stops being clear
    float peak = 0.0f;                                                          // v16
    float low_hit = 0.0f;                                                       // v36
    float weight_sum = 0.0f;                                                    // v18
    float weighted_distance = 0.0f;                                             // v19
    float3 drift = float3(0.0f, 0.0f, 0.0f);                                    // v22, v21, v20
    float drift_weight = 0.0f;                                                  // v23
    float steps = 0.0f;                                                         // v139, v54
    float last_next = 0.0f;                                                     // v55
    float reached = start;                                                      // v41

    RWTexture3D<float4> radiance_slices = ResourceDescriptorHeap[table_slot(table1, 0x180u)];
    RWTexture3D<float4> trans_slices = ResourceDescriptorHeap[table_slot(table1, 0x160u)];
    const int2 block_at = int2(block);

    [branch] if ((start <= end) && (opaque_enough.x < 1.0f))
    {
        // ---- 0x720-0xab0: once a pixel.
        const float inv_length = rsq_(direction_sq);
        const float3 toward = float3(lmul(inv_length, dx), lmul(inv_length, dy), lmul(inv_length, dz));  // v41, v40, v42
        const float3 sun_direction = c3(frame, 0x490u);                         // s72-s74
        Texture2D<float4> glow_table = ResourceDescriptorHeap[table_slot(table0, 0x440u)];
        const Phases phases = ray_phases(frame, sky, glow_table,
            fmad(sun_direction.z, toward.z, fmad(sun_direction.x, toward.x, lmul(sun_direction.y, toward.y))));

        Texture3D<float4> fog_rayleigh = ResourceDescriptorHeap[table_slot(table0, 0xae0u)];
        Texture3D<float4> fog_haze = ResourceDescriptorHeap[table_slot(table0, 0x500u)];
        Texture3D<float4> fog_scattering = ResourceDescriptorHeap[table_slot(table0, 0xa00u)];
        Texture3D<float4> fog_extinction = ResourceDescriptorHeap[table_slot(table0, 0xb80u)];
        Texture3D<float4> fog_ambient = ResourceDescriptorHeap[table_slot(table0, 0xa60u)];
        Texture3D<float4> coverage_map = ResourceDescriptorHeap[table_slot(table0, 0x340u)];
        Texture3D<float4> detail_volume = ResourceDescriptorHeap[table_slot(table0, 0x300u)];
        Texture2D<float4> low_layer = ResourceDescriptorHeap[table_slot(table0, 0x320u)];
        Texture3D<float4> low_noise = ResourceDescriptorHeap[table_slot(table0, 0x560u)];
        Texture2D<float4> cloud_shadow_map = ResourceDescriptorHeap[table_slot(table0, 0x800u)];
        Texture2D<float4> shadow_tint_depth = ResourceDescriptorHeap[table_slot(table0, 0x640u)];
        Texture2D<float4> shadow_tint = ResourceDescriptorHeap[table_slot(table0, 0x540u)];
        Texture2D<float4> shadow_map = ResourceDescriptorHeap[table_slot(table0, 0x280u)];
        Texture2D<float4> shadow_range = ResourceDescriptorHeap[table_slot(table0, 0x860u)];
        Texture2DArray<float4> sky_high = ResourceDescriptorHeap[table_slot(table0, 0x3e0u)];
        Texture2DArray<float4> sky_low = ResourceDescriptorHeap[table_slot(table0, 0x480u)];
        Texture1D<float4> sun_colours = ResourceDescriptorHeap[table_slot(table0, 0xb20u)];
        Texture3D<float4> probes = ResourceDescriptorHeap[table_slot(table0, 0x9e0u)];
        Texture3D<float4> cloud_ambient_map = ResourceDescriptorHeap[table_slot(table0, 0xc20u)];
        Texture2D<float4> light_map = ResourceDescriptorHeap[table_slot(table0, 0x840u)];
        Texture3D<float4> step_smoothing = ResourceDescriptorHeap[table_slot(table0, 0x460u)];
        Texture3D<float4> step_cells = ResourceDescriptorHeap[table_slot(table0, 0x6a0u)];

#ifdef GATHER_LOCAL_VOLUMES
        // 0x738-0xae0 of 915ed81e: the depth range of the pixel's column of volume clusters.
        Texture2D<float4> cluster_ends = ResourceDescriptorHeap[table_slot(table0, 0x6c0u)];
        Texture3D<uint4> clusters = ResourceDescriptorHeap[table_slot(table0, 0x740u)];
        Buffer<float4> volume_colours = ResourceDescriptorHeap[table_slot(table0, 0xa0u)];
        const float2 cluster_range = c2(scale, 0x10u);
        const float cluster_end = med3_flat(cluster_ends.Load(limit_at).y, c1(rays, 0x34u), cluster_range.y);
        const float inv_cluster_depth = rcp_(fsub(cluster_end, cluster_range.x));
        const float3 volume_sun = c3(buffer_view(table_word(table1, 0x00u)), 0x148u);
#endif
        // ---- The constants of the march, read once (see the header before moving one of them back).
        const float sky_top = c1(sky, 0x50u);
        const float3 curve = c3(sky, 0xb4u);                                // s8-s10
        const float3 far_fade = c3(sky, 0xe0u);                             // s12-s14
        const float2 fog_range = c2(sky, 0xc0u);
        const float4 fog_tint = c4(frame, 0xa20u);                          // s44-s47
        const float2 forward_share = c2(frame, 0x480u);                     // s6, s7
        const float map_scale = c1(frame, 0x3f0u);
        // The low layer, its noise.
        const float low_layer_top = c1(misc, 0x6dcu);
        const float surface_from = c1(rays, 0x38u);
        const float low_push = c1(frame, 0x7bcu);
        const float2 low_map_scale = c2(frame, 0x210u);
        const float2 low_map_offset = c2(frame, 0x220u);
        const float low_thickness = c1(frame, 0xa7cu);
        const float low_floor_drop = c1(frame, 0xb30u);
        const float2 push_fade = c2(frame, 0xa40u);
        const float3 push_offset = c3(frame, 0x7f0u);
        const float push_scale = c1(frame, 0xa58u);
        const float3 low_shares = c3(frame, 0x270u);
        const float2 low_shapes = c2(frame, 0x2d0u);
        const float3 low_colour = c3(frame, 0x330u);
        const float3 low_extinction = c3(frame, 0x390u);
        const float4 low_noise_set = c4(frame, 0x1f0u);                     // s8-s11: fade scale and offset, the set, the blend
        const float4 low_noise_move = c4(frame, 0x200u);                    // s12-s15
        const float2 noise_scale = c2(frame, 0x1e8u);
        // The clouds' shadow map, the sun's cascades.
        const float4 map_u_row = c4(shadow_constants, 0x210u);
        const float4 map_v_row = c4(shadow_constants, 0x220u);
        const float4 map_w_row = c4(shadow_constants, 0x230u);
        const float2 shadow_floor = c2(frame, 0x444u);
        const float2 far_ramp = c2(frame, 0xb98u);
        const bool cascades = cu(shadow_constants, 0x3cu) != 0u;
        const float cascades_end = c1(frame, 0xa08u);
        const ShadowRows cascade_rows = shadow_rows(shadow_constants);
        const float3 light = c3(buffer_view(table_word(table1, 0x00u)), 0x110u);
        CascadeRules rules;
        rules.depth_counts = cu(shadow_constants, 0x1c4u) != 0u;
#if GATHER_CONTROL == 2
        rules.first_allowed = true;
#else
        rules.first_allowed = cu(misc, 0x52cu) == 0x3f800000u;
#endif
        const float margin = c1(shadow_constants, 0x178u);
        rules.half_width = fsub(0.5f, fadd(margin, margin));
        const float most = fadd(c1(frame, 0xb24u), -2.0f);
        // The light at a step: the sky, the sun, the probes, the ground's glow.
        const float3 sky_map = c3(planet, 0x7ccu);
        const float exposed = c1(exposure, 0x08u);                          // s6
        const float4 sun_scale = c4(frame, 0x450u);                         // s24-s27
        const float4 sun_power = c4(sun, 0x90u);                            // s16-s19
        const float sun_gain = c1(sun, 0xf0u);                              // s1
        const float sun_blend = c1(frame, 0xa0cu);                          // s87
        const float2 slices = c2(planet, 0x400u);
        const float probe_share = c1(exposure, 0x00u);
        const float2 forward_low = c2(frame, 0x948u);                       // s6, s7
        const float sky_height_scale = c1(frame, 0x86cu);
        const float probe_slice_back = rcp_(float(cu(planet, 0x3f4u)));
        const float low_ambient_scale = c1(frame, 0xa18u);
        const float4 glow_gain = c4(frame, 0x880u);                         // s24-s26
        const float4 glow_height = c4(frame, 0x894u);                       // s20-s22
        const float4 glow_map = c4(frame, 0x8b0u);                          // s8-s11
        const float4 glow_far = c4(frame, 0x8c0u);                          // s12-s15
        const float4 glow_spot = c4(frame, 0x8d0u);                         // s8-s11
        const float3 glow_floor = c3(frame, 0xb44u);                        // s16-s18
        const float glow_lod_height = c1(frame, 0x8a8u);
        const float fog_cap = c1(misc, 0x4c8u);
        // The next step's length, the slices of the 3-D targets.
        const float4 lengths = c4(frame, 0x990u);                       // s80-s83
        const float4 length_curve = c4(frame, 0x9a0u);                  // s8-s11
        const uint3 cells = asuint(c3(frame, 0x9b0u));                  // s12-s14
        const float cell_curve = c1(frame, 0x9bcu);                     // s3
        const float cell_scale = c1(frame, 0x9c8u);                     // s6
        const float cell_back = c1(frame, 0x9d0u);                      // s2
        const float3 step_slice_curve = c3(planet, 0x250u);                     // s52, s53: count / 68, curve
        const float step_inv_far = rcp_(c1(planet, 0x240u));

        float t = start;                                                        // v15
        float step = asfloat(0x3dcccccdu);                                      // v53: 0.1
        float previous_next = 0.0f;                                             // v32
        float carry = ground.x;                                                 // v43
        uint turn = 0u;                                                         // s75
        [loop]
        for (;;)
        {
            // ---- 0xac8-0xbbc: the step's place.
            step = hmin(step, hmax(asfloat(0x3c23d70au), fsub(end, t)));
            const float sample_t = fmad(step, jitter, t);                       // v73
            // The two reads that give the next step's length need where this one ends: they go out first (0x3df4-0x3f00).
            const float next_t = fadd(step, t);                                 // v55
            const float cell_w = lmul(length_curve.w, log2_(fmad(length_curve.z, next_t, 1.0f)));
            const float cells_x = float(cells.x);
            const float cells_y = float(cells.y);
            const float cells_z = float(cells.z);
            const float cell_y = hmin(fadd(-1.0f, cells_y), floor_(lmul(cells_y, v)));
            const float cell_x = hmin(fadd(-1.0f, cells_x), floor_(lmul(cells_x, u)));
            const float cell_z = hmin(fadd(-1.0f, cells_z), floor_(lmul(cells_z, cell_w)));
            const float smoothing = step_smoothing.SampleLevel(sampler_0, float3(u, v, cell_w), 0.0f).x;
            const float cell_edge = step_cells.Load(int4(int(cell_x), int(cell_y), int(cell_z), 0)).x;
            const float at_t = hmin(sample_t, end);                             // v79
            const float3 at = float3(fmad(at_t, dx, from_x), fmad(at_t, dy, from_y), fmad(at_t, dz, from_z));   // v54-v56
            const float out_y = fsub(at.y, centre.y);
            const float out_x = fsub(at.x, centre.x);
            const float out_z = fadd(ground.y, at.z);
            float3 km = float3(lmulk(at.x, METRE_TO_KM), lmulk(at.y, METRE_TO_KM), fmad(METRE_TO_KM, at.z, km_radius));   // v62, v66, v58
            const float from_centre = sqrt_(fmad(out_z, out_z, fmad(out_x, out_x, fmul(out_y, out_y))));    // v57
            const float km_from_centre = sqrt_(fmad(km.z, km.z, fmad(km.x, km.x, fmul(km.y, km.y))));       // v59
            // The height in the cloud shell, 0..1 (v78).
            const float h = clamp01(lmul(fsub(fsub(from_centre, ground.y), shell.x), shell.z));
            if (fadd(asfloat(0x3d4ccccdu), km_radius) >= km_from_centre)
            {
                // Within 50 m of the ground or below it: the place is lifted for the planet's shadow.
                const float above = fsub(km_from_centre, km_radius);
                const float inv = rcp_(km_from_centre);
                const float up_y = lmul(km.y, inv);
                const float up_z = lmul(km.z, inv);
                const float lifted = fadd(km_radius, med3_flat(above, asfloat(0x3d4ccccdu), fsub(sky_top, km_radius)));
                const float up_x = lmul(km.x, inv);
                km = float3(lmul(lifted, up_x), lmul(lifted, up_y), lmul(lifted, up_z));
            }

            // ---- 0xbc4-0xe40: the fog volumes, the planet's shadow, the fog's amount.
            const float3 froxel = float3(u, v, sqrt_(lmul(limits.z, at_t)));
            const float sunward = fmad(sun_direction.z, km.z, fmad(sun_direction.x, km.x, lmul(sun_direction.y, km.y)));  // v74
            const float3 rayleigh = fog_rayleigh.SampleLevel(sampler_1, froxel, 0.0f).rgb;
            const float3 haze = fog_haze.SampleLevel(sampler_1, froxel, 0.0f).rgb;
            const float3 fog_colour = fog_scattering.SampleLevel(sampler_1, froxel, 0.0f).rgb;
            const float3 fog_density = fog_extinction.SampleLevel(sampler_1, froxel, 0.0f).rgb;
            const float3 fog_base = fog_ambient.SampleLevel(sampler_1, froxel, 0.0f).rgb;
            // The other reads that need only the step's place, sent with the fog's. The ones the console reads under a
            // condition are used under the same condition below.
            const float3 seen_at = float3(fadd(camera.x, at.x), fadd(camera.y, at.y), fadd(camera.z, at.z));   // v81, v83, v82
            const float cloud_u = fadd(map_u_row.w, fmad(map_u_row.z, seen_at.z, fmad(map_u_row.y, seen_at.y, lmul(map_u_row.x, seen_at.x))));
            const float cloud_v = fadd(map_v_row.w, fmad(map_v_row.z, seen_at.z, fmad(map_v_row.y, seen_at.y, lmul(map_v_row.x, seen_at.x))));
            const float sun_u = exp2_(lmulk(log2_(lmulk(at.z, asfloat(0x3903126fu))), 0.25f));
            const float3 sky_uv = float3(fmad(sky_map.z, seen_at.x, sky_map.x), fmad(sky_map.z, seen_at.y, sky_map.y), 0.0f);
            const float slice = lmul(slices.x, log2_(fmad(slices.y, sample_t, 1.0f)));    // v97
            const float probe_slice = hmax(0.0f, fsub(slice, probe_slice_back));
            const float glow_lod = hmax(0.0f, fadd(forward_low.y, fadd(1.0f, log2_(lmul(at.z, rcp_(glow_lod_height))))));
            const float3 cloud_map_there = cloud_shadow_map.SampleLevel(sampler_0, float2(cloud_u, cloud_v), 1.0f).rgb;
#if GATHER_CONTROL == 5
            const float3 above = sky_uv;
#else
            const float3 above = sky_high.SampleLevel(sampler_0, sky_uv, 0.0f).rgb;
#endif
            const float3 below = sky_low.SampleLevel(sampler_0, sky_uv, 0.0f).rgb;
            const float3 sun_tint = sun_colours.SampleLevel(sampler_0, sun_u, 0.0f).rgb;
            const float3 probe = probes.SampleLevel(sampler_0, float3(u, v, probe_slice), 0.0f).rgb;
            const float3 glowing = light_map.SampleLevel(sampler_5, float2(fmad(glow_map.z, at.x, glow_map.x), fmad(glow_map.w, at.y, glow_map.y)), glow_lod).rgb;
            const float off_y = fmad(fneg(sunward), sun_direction.y, km.y);
            const float off_x = fmad(fneg(sunward), sun_direction.x, km.x);
            const float off_z = fmad(fneg(sunward), sun_direction.z, km.z);
            const float off_axis = sqrt_(fmad(off_z, off_z, fmad(off_x, off_x, fmul(off_y, off_y))));
            const float sunlit = hmax((0.0f < sunward) ? 1.0f : 0.0f, clamp01(fadd(fsub(1.0f, km_radius), off_axis)));  // v58

            float along = clamp01(lmul(far_fade.x, at_t));                      // v75
            float bend = lmul(curve.z, fsub(curve.y, along));                   // v76
            if (curve.y > along)
            {
                bend = fadd(bend, along);
                along = lmul(lmul(curve.y, along), rcp_(bend));
            }
            else
            {
                const float over = fsub(asfloat(0x3f800008u), along);
                const float rest = fsub(1.0f, curve.y);
                const float past = fadd(-1.0f, along);
                bend = fsub(over, bend);
                along = fmad(lmul(rest, past), rcp_(bend), 1.0f);
            }
            const float inscatter_r = fadd(lmul(haze.r, phases.haze), lmul(rayleigh.r, phases.rayleigh));
            const float inscatter_b = fadd(lmul(haze.b, phases.haze), lmul(rayleigh.b, phases.rayleigh));
            const float inscatter_g = fadd(lmul(haze.g, phases.haze), lmul(rayleigh.g, phases.rayleigh));
            along = clamp01(hmax(along, along));
            const float distant = clamp01(fmad(from_centre, far_fade.y, far_fade.z));       // v57
            const float lit_r = fmad(inscatter_r, sunlit, fog_base.r);
            const float lit_g = fmad(inscatter_g, sunlit, fog_base.g);
            const float lit_b = fmad(inscatter_b, sunlit, fog_base.b);
            const float fog_amount = lmul(lmulk(fmad(fadd(curve.x, -1.0f), along, 1.0f), asfloat(0x38d1b717u)),
                                          fmad(fsub(fog_range.y, fog_range.x), distant, fog_range.x));      // v75
            float3 fog_scatter = float3(lmul(fog_amount, fog_colour.r), lmul(fog_amount, fog_colour.g), lmul(fog_amount, fog_colour.b));   // v62, v60, v61
            float3 extinction = float3(lmul(fog_amount, fog_density.r), lmul(fog_amount, fog_density.g), lmul(fog_amount, fog_density.b));      // v58, v57, v59
            const float3 fog_lit = float3(lmul(lmul(fog_tint.x, lit_r), fog_amount), lmul(lmul(fog_tint.y, lit_g), fog_amount),
                                          lmul(lmul(fog_tint.z, lit_b), fog_amount));       // v63-v65
            float scatter_sum = max3_(fog_scatter.r, fog_scatter.g, fog_scatter.b);         // v81
            float forward_g = lmul(forward_share.x, scatter_sum);               // v80

            // ---- 0xe44-0x158c: the cloud shell.
            float3 cloud_scatter = float3(0.0f, 0.0f, 0.0f);                    // v72, v71, v70
            float3 shares = float3(0.0f, 0.0f, 0.0f);                           // v88, v89, v87
            float3 drift_step = float3(0.0f, 0.0f, 0.0f);                       // v69, v68, v66
            float drift_length = 0.0f;                                          // v67
            float density = 0.0f;                                               // v90
            [branch] if ((0.0f < h) && (c1(frame, 0xb20u) > h))
            {
                const float4 covered = coverage_map.SampleLevel(sampler_2, float3(fmad(map_scale, at.x, 0.5f), fmad(map_scale, at.y, 0.5f), h), 0.0f);
                float densest = 0.0f;                                           // v72
                [branch] if ((0.0f < covered.x) || (0.0f < covered.y) || (0.0f < covered.z) || (0.0f < covered.w))
                {
                    const float seen_y = fadd(camera.y, at.y);
                    const float seen_x = fadd(camera.x, at.x);
                    const float seen_z = fadd(camera.z, at.z);
                    const float seen = sqrt_(fmad(seen_z, seen_z, fmad(seen_x, seen_x, fmul(seen_y, seen_y))));    // v69
                    const float fade = clamp01(lmulk(h, 32.0f));
                    const float4 faded = float4(lmul(fade, covered.x), lmul(fade, covered.y), lmul(fade, covered.z), lmul(fade, covered.w));
                    const float4 curl = c4(frame, 0xa40u);                      // s16-s19
                    const float curl_reach = clamp01(fmad(seen, curl.x, curl.y));
                    float2 pushed = float2(0.0f, 0.0f);                         // v72, v71
                    [branch] if (0.0f < curl_reach)
                    {
                        const float3 curl_offset = c3(frame, 0x7e0u);
                        const float2 curled = detail_volume.SampleLevel(sampler_3,
                            float3(fmad(curl.z, at.x, curl_offset.x), fmad(curl.z, at.y, curl_offset.y), fmad(curl.z, at.z, curl_offset.z)), 0.0f).xy;
                        const float all_layers = fadd(fadd(faded.x, faded.y), fadd(faded.z, faded.w));
                        const float4 layer_curl = c4(frame, 0xa30u);
                        const float weighted = fmad(layer_curl.z, faded.z, fmad(layer_curl.w, faded.w, fmad(layer_curl.x, faded.x, lmul(layer_curl.y, faded.y))));
                        const float push = lmul(lmul(weighted, rcp_(all_layers)), curl_reach);
                        pushed = float2(lmul(fadd(-0.5f, curled.x), push), lmul(fadd(-0.5f, curled.y), push));
                    }
                    // (The console adds the push along x to z as well.)
                    const float3 detail_at = float3(fadd(pushed.x, at.x), fadd(pushed.y, at.y), fadd(pushed.x, at.z));    // v72, v71, v70
                    const float3 detail_scale = c3(frame, 0x960u);
                    const float3 offset_a = c3(frame, 0x7b0u);
                    const float3 offset_b = c3(frame, 0x7c0u);
                    const float2 detail_b = detail_volume.SampleLevel(sampler_4, float3(fmad(detail_scale.y, detail_at.x, offset_b.x),
                        fmad(detail_scale.y, detail_at.y, offset_b.y), fmad(detail_scale.y, detail_at.z, offset_b.z)), 0.0f).xy;
                    const float2 detail_a = detail_volume.SampleLevel(sampler_4, float3(fmad(detail_scale.x, detail_at.x, offset_a.x),
                        fmad(detail_scale.x, detail_at.y, offset_a.y), fmad(detail_scale.x, detail_at.z, offset_a.z)), 0.0f).xy;
                    float2 detail_c = float2(0.5f, 0.5f);
                    [branch] if (seen < abs(limits.x))
                    {
                        const float3 offset_c = c3(frame, 0x7d0u);
                        detail_c = detail_volume.SampleLevel(sampler_4, float3(fmad(detail_scale.z, detail_at.x, offset_c.x),
                            fmad(detail_scale.z, detail_at.y, offset_c.y), fmad(detail_scale.z, detail_at.z, offset_c.z)), 0.0f).xy;
                    }
                    densest = cloud_density_3(frame, h, faded,
                        float2(fmad(detail_a.x, 2.0f, -1.0f), fmad(detail_a.y, 2.0f, -1.0f)),
                        float2(fmad(detail_b.x, 2.0f, -1.0f), fmad(detail_b.y, 2.0f, -1.0f)),
                        float2(fmad(detail_c.x, 2.0f, -1.0f), fmad(detail_c.y, 2.0f, -1.0f)));
                }
                density = clamp01(hmax(densest, densest));
                const float3 share_weights = c3(frame, 0x290u);
                const float3 cloud_colour = c3(frame, 0x350u);
                const float3 cloud_extinction = c3(frame, 0x3b0u);
                const float3 wind = c3(frame, 0x7a0u);
                cloud_scatter = float3(lmul(cloud_colour.x, density), lmul(cloud_colour.y, density), lmul(cloud_colour.z, density));
                extinction = float3(fmad(cloud_extinction.x, density, extinction.x), fmad(cloud_extinction.y, density, extinction.y),
                                    fmad(cloud_extinction.z, density, extinction.z));
                const float brightest = max3_(cloud_scatter.x, cloud_scatter.y, cloud_scatter.z);  // v66
                const float by_g = lmul(cloud_extinction.y, brightest);
                const float by_r = lmul(cloud_extinction.x, brightest);
                const float by_b = lmul(cloud_extinction.z, brightest);
                shares = float3(lmul(share_weights.x, brightest), lmul(share_weights.y, brightest), lmul(share_weights.z, brightest));
                scatter_sum = fadd(brightest, scatter_sum);
                drift_length = sqrt_(fmad(by_b, by_b, fmad(by_r, by_r, fmul(by_g, by_g))));
                drift_step = float3(lmul(drift_length, fneg(wind.x)), lmul(drift_length, fneg(wind.y)), lmul(drift_length, fneg(wind.z)));
            }

            // ---- 0x1590-0x1804: the low layer, under its height map.
            float low_brightest = 0.0f;                                         // v84
            float above_low = 1.0f;                                             // v75
            float2 low_shape = float2(0.0f, 0.0f);                              // v83, v82
            float3 low_scatter = float3(0.0f, 0.0f, 0.0f);                      // v77, v76, v74
            [branch] if (low_layer_top > at.z)
            {
                float2 pushed = float2(0.0f, 0.0f);                             // v75, v76
                const float push = lmul(low_push, clamp01(fmad(at_t, push_fade.x, push_fade.y)));
                [branch] if (0.0f < push)
                {
                    const float2 curled = detail_volume.SampleLevel(sampler_3,
                        float3(fmad(push_scale, at.x, push_offset.x), fmad(push_scale, at.y, push_offset.y), fmad(push_scale, at.z, push_offset.z)), 0.0f).xy;
                    pushed = float2(lmul(fadd(-0.5f, curled.x), push), lmul(fadd(-0.5f, curled.y), push));
                }
                const float low_x = fadd(pushed.x, at.x);
                const float low_y = fadd(pushed.y, at.y);
                const float low_z = fadd(pushed.x, at.z);                       // v79
                const float map_v = fmad(low_y, fneg(low_map_scale.y), fsub(1.0f, low_map_offset.y));
                const float map_u = fmad(low_map_scale.x, low_x, low_map_offset.x);
                const float inv_thickness = rcp_(fadd(asfloat(0x33d6bf95u), low_thickness));
                const float3 layer = low_layer.SampleLevel(sampler_5, float2(map_u, map_v), 0.0f).rgb;  // top, floor, density
                const bool inside = (0.0f < layer.g) && (low_z < layer.g);
                const float low_amount = lmul(clamp01(lmul(fsub(layer.r, low_z), inv_thickness)), layer.b);    // v79
                above_low = (at.z < fsub(layer.g, low_floor_drop)) ? 0.0f : 1.0f;
                if (surface_from < t)
                {
                    low_hit = inside ? 1.0f : 0.0f;
                }
                [branch] if (0.0f < low_amount)
                {
                    low_scatter = float3(lmul(low_colour.x, low_amount), lmul(low_colour.y, low_amount), lmul(low_colour.z, low_amount));
                    extinction = float3(fmad(low_extinction.x, low_amount, extinction.x), fmad(low_extinction.y, low_amount, extinction.y),
                                        fmad(low_extinction.z, low_amount, extinction.z));
                    low_brightest = max3_(low_scatter.x, low_scatter.y, low_scatter.z);
                    shares = float3(fmad(low_shares.x, low_brightest, shares.x), fmad(low_shares.y, low_brightest, shares.y),
                                    fmad(low_shares.z, low_brightest, shares.z));
                    low_shape = float2(lmul(low_shapes.x, low_brightest), lmul(low_shapes.y, low_brightest));
                }
            }

            // ---- 0x1808-0x1864: the shares, over all that scatters at the step.
            float scattering = fadd(low_brightest, scatter_sum);                // v85
            float even = 1.0f;                                                  // v79
            forward_g = fmad(forward_share.y, low_brightest, forward_g);
            float low_move = lmul(low_noise_move.w, low_brightest);             // v81
            float even_sum = scattering;                                        // v98 of 915ed81e
#ifdef GATHER_LOCAL_VOLUMES
            float volume_mix = 0.0f;                                            // v96 of 915ed81e
            {
                // ---- 0x1870-0x1ee4 of 915ed81e: the local fog volumes of the step's cluster cell.
                const float cluster_depth = clamp01(lmul(fsub(at_t, cluster_range.x), inv_cluster_depth));
                [branch] if (asfloat(0x3f800001u) > cluster_depth)
                {
                    const uint cell = uint(lmulk(cluster_depth, 32.0f)) * 6u;
#if GATHER_CONTROL == 4
                    const uint words = clusters.Load(int4(limit_at.xy, int(cell + 5u), 0)).x;
#else
                    const uint words = WaveActiveBitOr(clusters.Load(int4(limit_at.xy, int(cell + 5u), 0)).x);
#endif
                    [branch] if (words != 0u)
                    {
                        const uint last_word = firstbithigh(words);
                        uint guard = 0u;
                        [loop]
                        for (uint word = firstbitlow(words); word <= last_word; word += 1u)
                        {
#if GATHER_CONTROL == 4
                            uint left_bits = clusters.Load(int4(limit_at.xy, int(word + cell), 0)).x;
#else
                            uint left_bits = WaveActiveBitOr(clusters.Load(int4(limit_at.xy, int(word + cell), 0)).x);
#endif
                            [loop]
                            while (left_bits != 0u)
                            {
                                const uint volume = firstbitlow(left_bits) + (word << 5u);
                                left_bits &= left_bits - 1u;
                                local_volume(scale, volume_colours, low_noise, volume, seen_at, low_scatter, extinction, cloud_scatter, fog_scatter, shares,
                                             low_shape, low_move, forward_g, even_sum, scattering, volume_mix);
                                guard += 1u;
                                if (guard > LOOP_GUARD)
                                {
                                    break;
                                }
                            }
                        }
                    }
                }
            }
#endif
            if (0.0f < scattering)
            {
                const float inv = rcp_(scattering);
                forward_g = lmul(inv, forward_g);
                even = lmul(inv, even_sum);
                low_move = lmul(inv, low_move);
                low_shape = float2(lmul(inv, low_shape.x), lmul(inv, low_shape.y));
                shares = float3(lmul(inv, shares.x), lmul(inv, shares.y), lmul(inv, shares.z));
            }

            // ---- 0x186c-0x1a8c: the low layer's noise, near the camera.
            const float noise_fade = clamp01(fmad(low_noise_set.x, t, low_noise_set.y));    // v84
            [branch] if ((1.0f > noise_fade) && ((0.0f < low_shape.x) || (0.0f > low_shape.x)) && ((0.0f < low_shape.y) || (0.0f > low_shape.y)))
            {
                const float inv_span = rcp_(low_shape.y);
                const float noise_x = lmul(noise_scale.x, at.x);
                const float noise_y = lmul(noise_scale.x, at.y);
                const float noise_z = lmul(noise_scale.y, at.z);
                const int set = asint(low_noise_set.z) * 3 + 4;
                const float moved_x = lmul(low_noise_move.x, low_move);
                const float moved_y = lmul(low_noise_move.y, low_move);
                const float moved_z = lmul(low_noise_move.z, low_move);
                const float before = fadd(low_noise_set.w, -1.0f);
                float3 second = float3(fmad(noise_x, 4.0f, fneg(lmul(before, moved_x))), fmad(noise_y, 4.0f, fneg(lmul(before, moved_y))),
                                       fmad(noise_z, 4.0f, fneg(lmul(before, moved_z))));
                float3 first = float3(fmad(noise_x, 4.0f, fneg(lmul(low_noise_set.w, moved_x))), fmad(noise_y, 4.0f, fneg(lmul(low_noise_set.w, moved_y))),
                                      fmad(noise_z, 4.0f, fneg(lmul(low_noise_set.w, moved_z))));
                first = float3(fmad(asfloat(code_word(set)), low_move, first.x), fmad(asfloat(code_word(set + 1)), low_move, first.y),
                               fmad(asfloat(code_word(set + 2)), low_move, first.z));
                second = float3(fmad(asfloat(code_word(set + 3)), low_move, second.x), fmad(asfloat(code_word(set + 4)), low_move, second.y),
                                fmad(asfloat(code_word(set + 5)), low_move, second.z));
                const float noise_1 = low_noise.SampleLevel(sampler_4, first, 0.0f).x;
                const float noise_2 = low_noise.SampleLevel(sampler_4, second, 0.0f).x;
                const float cut = clamp01(lmul(fmad(low_noise_set.w, fsub(noise_2, noise_1), fsub(noise_1, low_shape.x)), inv_span));
                const float cut_2 = fmul(cut, cut);
                const float smooth = fadd(fmul(-2.0f, cut), 3.0f);
                const float kept = fmad(fmad(fneg(cut_2), smooth, 1.0f), noise_fade, lmul(cut_2, smooth));     // v83
                low_scatter = float3(lmul(kept, low_scatter.x), lmul(kept, low_scatter.y), lmul(kept, low_scatter.z));
                extinction = float3(lmul(kept, extinction.x), lmul(kept, extinction.y), lmul(kept, extinction.z));
            }

            // ---- 0x1a90-0x1c38: the clouds' shadow map, over the place as the camera sees it.
            const float cloud_w = fadd(map_w_row.w, fmad(map_w_row.z, seen_at.z, fmad(map_w_row.y, seen_at.y, lmul(map_w_row.x, seen_at.x))));
            const float edge_u = fmad(cloud_u, 2.0f, -1.0f);
            const float edge_v = fmad(cloud_v, 2.0f, -1.0f);
            float map_edge = 1.0f;                                              // v84
            float3 cloud_map = float3(0.0f, 0.0f, 0.0f);                        // v91-v93
            [branch] if (!((abs(edge_u) > 1.0f) || (abs(edge_v) > 1.0f)))
            {
                cloud_map = cloud_map_there;
                map_edge = clamp01(lmulk(fadd(asfloat(0xbf666666u), hmax(abs(edge_u), abs(edge_v))), 10.0f));
            }
            const float occluded = exp2_(lmul_minus_k(hmin(cloud_map.b, hmax(0.0f, fmad(cloud_map.g, cloud_w, fneg(cloud_map.r)))), LOG2_E));
            const float shadow_raw = fadd(shadow_floor.x, occluded);            // v86
            const float far_light = lmul(clamp01(fmad(t, far_ramp.x, far_ramp.y)), even);  // v91
            const float shadow_low = clamp01(hmax(shadow_raw, shadow_raw));     // v85
            const float shadow_gap = lmul(clamp01(fsub(1.0f, shadow_raw)), map_edge);       // v86
            const float cloud_shadow = fmad(fsub(shadow_floor.y, shadow_low), map_edge, shadow_low);    // v84

            // ---- 0x1c40-0x2bf4: the sun through its cascades. `tint` is what coloured glass in the way lets
            // through (v92-v94), `sun_light` the sun's light at the step (v96, v95, v97).
            float3 tint = float3(1.0f, 1.0f, 1.0f);
            float3 sun_light = float3(far_light, far_light, far_light);
            [branch] if (cascades)
            {
                sun_light = float3(even, even, even);
                [branch] if (cascades_end > sample_t)
                {
                    // How many samples: more where the ray runs across the light, fewer far away (0x1c78-0x1d74).
                    const float near_fade = clamp01(lmulk(fadd(asfloat(0xc1800000u), t), asfloat(0x3d924925u)));
                    const float across = fmad(toward.z, fneg(light.z), fmad(toward.x, fneg(light.x), lmul(toward.y, fneg(light.y))));
                    const float angle = fmad(fmad(fmul(across, across), asfloat(0xbf32b8b7u), asfloat(0xbf5f66e8u)), across, asfloat(0x3fc90fdbu));
                    const float crossing = clamp01(fadd(lmul_minus_k(angle, INV_PI), 1.0f));
                    const float count = hmax(1.0f, rndne_(fmad(fmad(fneg(crossing), most, -1.0f), near_fade, fmad(crossing, most, 2.0f))));   // v95

                    const CascadePlace here = cascade_place(cascade_rows, rules, shadow_space(cascade_rows, seen_at));
                    [branch] if (1.0f < count)
                    {
                        // `count` samples along the step, from its start to its end, jittered.
                        const float inv_count = rcp_(count);
                        const float next = fadd(step, t);
                        const float3 world_a = float3(fadd(camera.x, fmad(t, dx, from_x)), fadd(camera.y, fmad(t, dy, from_y)), fadd(camera.z, fmad(t, dz, from_z)));
                        const float3 world_b = float3(fadd(camera.x, fmad(next, dx, from_x)), fadd(camera.y, fmad(next, dy, from_y)), fadd(camera.z, fmad(next, dz, from_z)));
                        const float first_share = lmul(jitter, inv_count);
                        const float3 from = shadow_space(cascade_rows, world_a);
                        const float3 to = shadow_space(cascade_rows, world_b);
                        const float3 span = float3(fsub(to.x, from.x), fsub(to.y, from.y), fsub(to.z, from.z));    // v99-v101
                        const float last_count = fadd(fadd(-1.0f, jitter), count);                               // v103
                        const float3 first_at = float3(fmad(first_share, span.x, from.x), fmad(first_share, span.y, from.y), fmad(first_share, span.z, from.z));
                        const float last_share = lmul(last_count, inv_count);
                        const float3 last_at = float3(fmad(last_share, span.x, from.x), fmad(last_share, span.y, from.y), fmad(last_share, span.z, from.z));
                        const CascadePlace first_place = cascade_place(cascade_rows, rules, first_at);
                        const CascadePlace last_place = cascade_place(cascade_rows, rules, last_at);

                        tint = float3(even, even, even);
                        [branch] if (cascade_usable(first_place))
                        {
                            tint = float3(1.0f, 1.0f, 1.0f);
                            [branch] if (shadow_tint_depth.SampleLevel(sampler_6, here.atlas, 0.0f).x < here.depth)
                            {
                                tint = shadow_tint.SampleLevel(sampler_0, here.atlas, 0.0f).rgb;
                            }
                            const float between = fadd(-1.0f, count);           // v107
                            float lit = shadow_map.SampleCmpLevelZero(shadow_sampler, first_place.atlas, first_place.depth);     // v106
                            [branch] if (1.0f < between)
                            {
                                float index = 1.0f;
                                uint guard = 0u;
                                [loop]
                                for (;;)
                                {
                                    const float share = lmul(index, rcp_(between));
                                    float3 atlas;
                                    if (first_place.cascade == last_place.cascade)
                                    {
                                        // One cascade holds the whole step: straight through the atlas (0x2668-0x26dc).
                                        const float row_span = lmulk(fsub(last_place.row, first_place.row), 0.25f);
                                        atlas = float3(fmad(share, fsub(last_place.atlas.x, first_place.atlas.x), first_place.atlas.x),
                                                       fmad(row_span, share, first_place.atlas.y),
                                                       fmad(share, fsub(last_place.depth, first_place.depth), first_place.depth));
                                    }
                                    else
                                    {
                                        // Each sample finds its own cascade (0x2758-0x29d8).
                                        const float whole = lmul(fsub(last_count, jitter), rcp_(count));
                                        const CascadePlace p = cascade_place(cascade_rows, rules, float3(fmad(share, lmul(span.x, whole), first_at.x),
                                            fmad(share, lmul(span.y, whole), first_at.y), fmad(share, lmul(span.z, whole), first_at.z)));
                                        atlas = float3(p.atlas, p.depth);
                                    }
                                    index = fadd(1.0f, index);
                                    lit = fadd(shadow_map.SampleCmpLevelZero(shadow_sampler, atlas.xy, atlas.z), lit);
                                    if ((index >= between) || (guard >= LOOP_GUARD))
                                    {
                                        break;
                                    }
                                    guard += 1u;
                                }
                            }
                            lit = fadd(shadow_map.SampleCmpLevelZero(shadow_sampler, last_place.atlas, last_place.depth), lit);
                            const float mean = lmul(lit, rcp_(count));
                            tint = float3(lmul(mean, tint.r), lmul(mean, tint.g), lmul(mean, tint.b));
                        }
                        sun_light = tint;
                    }
                    else
                    {
                        // One sample, at the step's place.
                        tint = float3(even, even, even);
                        [branch] if (cascade_usable(here))
                        {
                            const float2 range = shadow_range.SampleLevel(sampler_6, here.atlas, 0.0f).xy;    // nearest, farthest occluder around
                            tint = float3(0.0f, 0.0f, 0.0f);
                            [branch] if (here.depth <= range.y)
                            {
                                tint = float3(1.0f, 1.0f, 1.0f);
                                [branch] if (shadow_tint_depth.SampleLevel(sampler_6, here.atlas, 0.0f).x < here.depth)
                                {
                                    tint = shadow_tint.SampleLevel(sampler_0, here.atlas, 0.0f).rgb;
                                }
                                [branch] if (here.depth >= range.x)
                                {
                                    const float lit = shadow_map.SampleCmpLevelZero(shadow_sampler, here.atlas, here.depth);
                                    tint = float3(lmul(lit, tint.r), lmul(lit, tint.g), lmul(lit, tint.b));
                                }
                            }
                        }
                        sun_light = tint;
                    }
                }
            }

            // ---- 0x2c00-0x2e94: the sky's light from above and below, the sun's colour by height, the probes.
            const float height_mix = clamp01(lmul(sky_height_scale, at.z));
            float3 ambient = float3(
                fmad(lmul(exposed, lmulk(fsub(above.r, below.r), SH_BAND)), height_mix, lmul(exposed, lmulk(below.r, SH_BAND))),
                fmad(lmul(exposed, lmulk(fsub(above.g, below.g), SH_BAND)), height_mix, lmul(exposed, lmulk(below.g, SH_BAND))),
                fmad(lmul(exposed, lmulk(fsub(above.b, below.b), SH_BAND)), height_mix, lmul(exposed, lmulk(below.b, SH_BAND))));    // v99, v98, v100
            // The sun's light, held back to the far light by the frame's blend (v91, v96, v95).
            const float3 sun_seen = float3(fmad(sun_blend, fsub(sun_light.r, far_light), far_light), fmad(sun_blend, fsub(sun_light.g, far_light), far_light),
                                           fmad(sun_blend, fsub(sun_light.b, far_light), far_light));
            float3 ambient_even = float3(lmul(ambient.r, even), lmul(ambient.g, even), lmul(ambient.b, even));     // v111, v101, v102
            const float ambient_size = sqrt_(fmad(ambient_even.b, ambient_even.b, fmad(ambient_even.r, ambient_even.r, fmul(ambient_even.g, ambient_even.g))));  // v112
#ifdef GATHER_LOCAL_VOLUMES
            // The volumes tint the sun (0x33c4-0x34a4 of 915ed81e).
            const float3 volume_tint = float3(fmad(fadd(volume_sun.x, -1.0f), volume_mix, 1.0f), fmad(fadd(volume_sun.y, -1.0f), volume_mix, 1.0f),
                                              fmad(fadd(volume_sun.z, -1.0f), volume_mix, 1.0f));
            const float3 sun_colour = float3(lmul(lmul(sun_scale.x, volume_tint.r), sun_tint.r), lmul(lmul(sun_scale.y, volume_tint.g), sun_tint.g),
                                             lmul(lmul(sun_scale.z, volume_tint.b), sun_tint.b));
#else
            const float3 sun_colour = float3(lmul(sun_scale.x, sun_tint.r), lmul(sun_scale.y, sun_tint.g), lmul(sun_scale.z, sun_tint.b));     // v109, v110, v113
#endif
            float3 sun_cloud = float3(lmul(sun_power.w, sun_colour.r), lmul(sun_power.w, sun_colour.g), lmul(sun_power.w, sun_colour.b));     // v105, v104, v103
            [branch] if (1.0f > slice)
            {
                const float probe_fade = clamp01(lmulk(fadd(asfloat(0xbf733333u), slice), asfloat(0x419ffffeu)));
                const float probe_b = hmax(0.0f, lmulk(probe.b, SH_BAND));
                const float probe_g = hmax(0.0f, lmulk(probe.g, SH_BAND));
                const float probe_r = hmax(0.0f, lmulk(probe.r, SH_BAND));
                ambient = float3(fmad(fmad(fneg(probe_share), probe_r, ambient.r), probe_fade, lmul(probe_share, probe_r)),
                                 fmad(fmad(fneg(probe_share), probe_g, ambient.g), probe_fade, lmul(probe_share, probe_g)),
                                 fmad(fmad(fneg(probe_share), probe_b, ambient.b), probe_fade, lmul(probe_share, probe_b)));
                ambient_even = float3(lmul(ambient.r, even), lmul(ambient.g, even), lmul(ambient.b, even));
            }

            // ---- 0x2e98-0x3070: the ambient light over the low layer, in cloud; the step's forward phase; the halo.
            const float low_ambient = lmul(low_ambient_scale, above_low);
            const float3 ambient_lit = float3(lmul(low_ambient, ambient_even.r), lmul(low_ambient, ambient_even.g), lmul(low_ambient, ambient_even.b));  // v100-v102
            float3 fog_ambient_lit = float3(lmul(fog_tint.w, ambient_lit.r), lmul(fog_tint.w, ambient_lit.g), lmul(fog_tint.w, ambient_lit.b));       // v97-v99
            float3 cloud_ambient = float3(0.0f, 0.0f, 0.0f);                    // v108, v107, v106
            const bool in_cloud = 0.0f < density;
            [branch] if (in_cloud)
            {
                const float3 around = cloud_ambient_map.SampleLevel(sampler_2, float3(fmad(map_scale, at.x, 0.5f), fmad(map_scale, at.y, 0.5f), h), 0.0f).rgb;
                cloud_ambient = float3(lmul(exposed, around.r), lmul(exposed, around.g), lmul(exposed, around.b));
            }
            const float g = lmul(clamp01(lmul_minus_k(fmad(forward_low.x, max3_(low_scatter.x, low_scatter.y, low_scatter.z), -1.0f), 2.0f)), forward_g);     // v80
            const float g_base = fmad(fneg(phases.two_cos), g, fmad(g, g, 1.0f));
            const float step_forward = lmulk(lmul(fmad(fneg(g), g, 1.0f), rcp_(exp2_(lmulk(log2_(g_base), 1.5f)))), INV_4_PI);     // v90
            float3 halo = float3(0.0f, 0.0f, 0.0f);                             // v114, v111, v80
            [branch] if (0.0f < shares.x)
            {
                const float3 ring = glow_table.SampleLevel(sampler_0, float2(lmulk(shares.y, asfloat(0x3ea00000u)), phases.ramp), 0.0f).rgb;
                halo = float3(lmul(ring.r, shares.x), lmul(ring.g, shares.x), lmul(ring.b, shares.x));
            }
            if (0.0f < shares.z)
            {
                const float high = clamp01(lmulk(h, asfloat(0x3fa00000u)));
                halo = float3(fmad(lmul(phases.glow.r, shares.z), high, halo.r), fmad(lmul(phases.glow.g, shares.z), high, halo.g),
                              fmad(lmul(phases.glow.b, shares.z), high, halo.b));
            }

            // ---- 0x3074-0x3114: the sun's light on the step.
            const float soft = clamp01(twice(fadd(cloud_shadow, -0.5f)));       // v87
            const float forward_seen = lmul(above_low, phases.forward);         // v115
            const float3 halo_soft = float3(lmul(soft, halo.r), lmul(soft, halo.g), lmul(soft, halo.b));     // v109-v111
            float3 direct = float3(
                lmul(lmul(sun_gain, lmul(lmul(sun_seen.r, cloud_shadow), sun_colour.r)), fmad(soft, halo.r, step_forward)),
                lmul(lmul(sun_gain, lmul(lmul(sun_seen.g, cloud_shadow), sun_colour.g)), fmad(soft, halo.g, step_forward)),
                lmul(lmul(sun_gain, lmul(lmul(sun_seen.b, cloud_shadow), sun_colour.b)), fmad(soft, halo.b, step_forward)));       // v78, v80, v87
#ifdef GATHER_LOCAL_VOLUMES
            const float3 bounce = float3(lmul(sun_power.x, lmul(lmul(lmul(forward_seen, sun_seen.r), volume_tint.r), ambient_size)),
                                         lmul(sun_power.y, lmul(lmul(lmul(forward_seen, sun_seen.g), volume_tint.g), ambient_size)),
                                         lmul(sun_power.z, lmul(lmul(lmul(forward_seen, sun_seen.b), volume_tint.b), ambient_size)));
#else
            const float3 bounce = float3(lmul(sun_power.x, lmul(lmul(forward_seen, sun_seen.r), ambient_size)),
                                         lmul(sun_power.y, lmul(lmul(forward_seen, sun_seen.g), ambient_size)),
                                         lmul(sun_power.z, lmul(lmul(forward_seen, sun_seen.b), ambient_size)));           // v113, v114, v112
#endif
            const float half_shadow = fmad(0.5f, fsub(1.0f, cloud_shadow), cloud_shadow);
            const float3 bounce_lit = float3(lmul(bounce.r, half_shadow), lmul(bounce.g, half_shadow), lmul(bounce.b, half_shadow));  // v88-v90

            // ---- 0x3118-0x39dc: in cloud, the light that reaches the step through the cloud above it.
            float3 cloud_lit = float3(0.0f, 0.0f, 0.0f);                        // v117, v116, v115
            [branch] if (in_cloud)
            {
                // 4 steps or more toward the light, more near the camera and while the ray is still clear,
                // each farther than the one before: 500 m ((i + 0.5) / n)^2.
                const float near = clamp01(fadd(lmul_minus_k(sample_t, asfloat(0x3951b717u)), 1.0f));
                const int light_steps = int(hmax(4.0f, lmul(lmulk(near, 8.0f), sqrt_(max3_(trans.r, trans.g, trans.b)))));
                float3 through = float3(1.0f, 1.0f, 1.0f);                      // v117, v116, v73
                [branch] if (0 < light_steps)
                {
                    const float3 light_direction = c3(frame, 0x4a0u);
                    float before = 0.0f;                                        // v119
                    int i = 0;
                    [loop]
                    for (;;)
                    {
                        const float along_light = lmulk(fmul(lmul(fadd(0.5f, float(i)), rcp_(float(light_steps))), lmul(fadd(0.5f, float(i)), rcp_(float(light_steps)))),
                                                        asfloat(0x43fa0000u));  // v118
                        const float3 p = float3(fmad(light_direction.x, along_light, at.x), fmad(light_direction.y, along_light, at.y),
                                                fmad(light_direction.z, along_light, at.z));
                        const float p_y = fsub(p.y, centre.y);
                        const float p_x = fsub(p.x, centre.x);
                        const float p_z = fadd(ground.y, p.z);
                        const float p_h = clamp01(lmul(fsub(fsub(sqrt_(fmad(p_z, p_z, fmad(p_x, p_x, fmul(p_y, p_y)))), ground.y), shell.x), shell.z));
                        float3 p_extinction = float3(0.0f, 0.0f, 0.0f);         // v126, v125, v124
                        [branch] if ((0.0f < p_h) && (1.0f > p_h))
                        {
                            const float4 covered = coverage_map.SampleLevel(sampler_2, float3(fmad(map_scale, p.x, 0.5f), fmad(map_scale, p.y, 0.5f), p_h), 0.0f);
                            float p_density = 0.0f;
                            [branch] if ((0.0f < covered.x) || (0.0f < covered.y) || (0.0f < covered.z) || (0.0f < covered.w))
                            {
                                const float2 detail_scale = c2(frame, 0x960u);
                                const float3 offset_a = c3(frame, 0x7b0u);
                                const float3 offset_b = c3(frame, 0x7c0u);
                                const float2 detail_a = detail_volume.SampleLevel(sampler_4, float3(fmad(detail_scale.x, p.x, offset_a.x),
                                    fmad(detail_scale.x, p.y, offset_a.y), fmad(detail_scale.x, p.z, offset_a.z)), 2.0f).xy;
                                const float2 detail_b = detail_volume.SampleLevel(sampler_4, float3(fmad(detail_scale.y, p.x, offset_b.x),
                                    fmad(detail_scale.y, p.y, offset_b.y), fmad(detail_scale.y, p.z, offset_b.z)), 2.0f).xy;
                                const float fade = clamp01(lmulk(p_h, 32.0f));
                                const float4 faded = float4(lmul(fade, covered.x), lmul(fade, covered.y), lmul(fade, covered.z), lmul(fade, covered.w));
                                p_density = cloud_density(frame, p_h, faded,
                                    float2(fmad(detail_a.x, 2.0f, -1.0f), fmad(detail_a.y, 2.0f, -1.0f)),
                                    float2(fmad(detail_b.x, 2.0f, -1.0f), fmad(detail_b.y, 2.0f, -1.0f)));
                            }
                            p_density = clamp01(hmax(p_density, p_density));
                            const float3 cloud_extinction = c3(frame, 0x3b0u);
                            p_extinction = float3(lmul(cloud_extinction.x, p_density), lmul(cloud_extinction.y, p_density), lmul(cloud_extinction.z, p_density));
                        }
                        const float thickness = lmul_minus_k(fsub(along_light, before), LOG2_E);
                        through.r = lmul(exp2_(lmul(thickness, p_extinction.x)), through.r);
                        through.g = lmul(exp2_(lmul(thickness, p_extinction.y)), through.g);
                        through.b = lmul(exp2_(lmul(thickness, p_extinction.z)), through.b);
                        if ((0.0f == through.r) || (0.0f == through.g) || (0.0f == through.b))
                        {
                            break;
                        }
                        i += 1;
                        if ((i >= light_steps) || (uint(i) > LOOP_GUARD))
                        {
                            break;
                        }
                        before = along_light;
                    }
                }

                // 0x3840-0x39dc.
                const float open = clamp01(lmulk(fadd(fadd(asfloat(0xbdcccccdu), shadow_low), shadow_gap), asfloat(0x3f8e38e4u)));  // v85
                const float k = asfloat(0x3f814afdu);
                const float lift_r = fadd(asfloat(0xbc23d70au), through.r);
                const float lift_g = fadd(asfloat(0xbc23d70au), through.g);
                const float lift_b = fadd(asfloat(0xbc23d70au), through.b);
                const float3 clear = float3(clamp01(lmulk(lift_r, k)), clamp01(lmulk(lift_g, k)), clamp01(lmulk(lift_b, k)));     // v119, v120, v121
                const float3 dark = float3(clamp01(fadd(lmul_minus_k(lift_r, k), 1.0f)), clamp01(fadd(lmul_minus_k(lift_g, k), 1.0f)),
                                           clamp01(fadd(lmul_minus_k(lift_b, k), 1.0f)));
                const float cloud_brightest = max3_(cloud_scatter.x, cloud_scatter.y, cloud_scatter.z);  // v118
                const float3 mixes = c3(frame, 0x820u);
                const float3 mix_offsets = c3(frame, 0x830u);
                const float tint_weight = abs(sun_scale.w);
                const float3 open_tint = float3(lmul(open, tint.r), lmul(open, tint.g), lmul(open, tint.b));           // v122-v124
                const float3 tint_part = float3(fmad(tint_weight, fmad(open, tint.r, -1.0f), 1.0f), fmad(tint_weight, fmad(open, tint.g, -1.0f), 1.0f),
                                                fmad(tint_weight, fmad(open, tint.b, -1.0f), 1.0f));
                cloud_lit = float3(lmul(fmad(0.5f, dark.r, clear.r), bounce.r), lmul(fmad(0.5f, dark.g, clear.g), bounce.g),
                                   lmul(fmad(0.5f, dark.b, clear.b), bounce.b));
                sun_cloud = float3(lmul(sun_cloud.r, clear.r), lmul(sun_cloud.g, clear.g), lmul(sun_cloud.b, clear.b));
                const float3 around_weight = float3(fmad(asfloat(0x3f400000u), fmad(fneg(tint_part.r), clear.r, 1.0f), lmul(tint_part.r, clear.r)),
                                                    fmad(asfloat(0x3f400000u), fmad(fneg(tint_part.g), clear.g, 1.0f), lmul(tint_part.g, clear.g)),
                                                    fmad(asfloat(0x3f400000u), fmad(fneg(tint_part.b), clear.b, 1.0f), lmul(tint_part.b, clear.b)));   // v93, v112, v113
                const float droplet_mix = clamp01(fmad(cloud_brightest, mixes.x, mix_offsets.x));
                const float even_mix = clamp01(fmad(cloud_brightest, mixes.y, mix_offsets.y));
                const float around_mix = clamp01(fmad(cloud_brightest, mixes.z, mix_offsets.z));
                const float cloud_phase = fmad(INV_PI, even_mix, lmul(droplet_mix, phases.droplets));     // v73
                const float3 from_sun = float3(lmul(sun_cloud.r, fadd(cloud_phase, halo_soft.r)), lmul(sun_cloud.g, fadd(cloud_phase, halo_soft.g)),
                                               lmul(sun_cloud.b, fadd(cloud_phase, halo_soft.b)));
                cloud_lit = float3(fmad(from_sun.r, open_tint.r, cloud_lit.r), fmad(from_sun.g, open_tint.g, cloud_lit.g), fmad(from_sun.b, open_tint.b, cloud_lit.b));
                cloud_lit = float3(fmad(lmul(around_mix, cloud_ambient.r), around_weight.r, cloud_lit.r),
                                   fmad(lmul(around_mix, cloud_ambient.g), around_weight.g, cloud_lit.g),
                                   fmad(lmul(around_mix, cloud_ambient.b), around_weight.b, cloud_lit.b));
            }

            // ---- 0x39e0-0x3b54: the light map over the ground (the city's glow), by height and distance.
            const float seen_far = sqrt_(fmad(seen_at.z, seen_at.z, fmad(seen_at.x, seen_at.x, fmul(seen_at.y, seen_at.y))));
            const float glow_up = exp2_(lmul(glow_height.z, log2_(clamp01(fsub(1.0f, fmad(glow_height.y, at.z, glow_height.x))))));
            const float glow_distance = fmad(fsub(glow_far.w, glow_far.z), clamp01(fmad(seen_far, glow_far.x, glow_far.y)), glow_far.z);
            float glow_round = 1.0f;                                            // v82
            if (!(glow_spot.z == -1.0f))
            {
                const float away_y = fsub(at.y, glow_spot.y);
                const float away_x = fsub(at.x, glow_spot.x);
                const float away = sqrt_(fmad(away_x, away_x, fmul(away_y, away_y)));
                const float ring = clamp01(lmul(fmad(glow_spot.z, away, fneg(glow_spot.w)), rcp_(fsub(1.0f, glow_spot.w))));
                glow_round = fmad(fmul(ring, ring), fadd(fmul(-2.0f, ring), 3.0f), asfloat(0x38d1b717u));
            }
            const float3 ground_glow = float3(
                lmul(lmul(lmul(glow_up, fmad(glow_gain.x, glowing.r, glow_floor.x)), glow_distance), glow_round),
                lmul(lmul(lmul(glow_up, fmad(glow_gain.y, glowing.g, glow_floor.y)), glow_distance), glow_round),
                lmul(lmul(lmul(glow_up, fmad(glow_gain.z, glowing.b, glow_floor.z)), glow_distance), glow_round));    // v54, v55, v56

            // ---- 0x3b58-0x3c88: the light scattered toward the camera at the step (v63-v65).
            const float shadow_soft = clamp01(lmulk(fadd(asfloat(0xbe800000u), cloud_shadow), asfloat(0x3faaaaabu)));     // v84
            const float evened = cascades ? 1.0f : even;                        // v73
            float3 fog_sun = float3(lmul(fog_lit.r, sun_seen.r), lmul(fog_lit.g, sun_seen.g), lmul(fog_lit.b, sun_seen.b));      // v83, v85, v86
            direct = float3(fmad(evened, ground_glow.r, direct.r), fmad(evened, ground_glow.g, direct.g), fmad(evened, ground_glow.b, direct.b));
            const float3 glow_low = float3(lmul(ground_glow.r, above_low), lmul(ground_glow.g, above_low), lmul(ground_glow.b, above_low));
            fog_ambient_lit = float3(fmad(glow_low.r, evened, fog_ambient_lit.r), fmad(glow_low.g, evened, fog_ambient_lit.g), fmad(glow_low.b, evened, fog_ambient_lit.b));
            fog_sun = float3(lmul(fog_sun.r, shadow_soft), lmul(fog_sun.g, shadow_soft), lmul(fog_sun.b, shadow_soft));
            float3 scattered = float3(lmul(cloud_lit.r, cloud_scatter.x), lmul(cloud_lit.g, cloud_scatter.y), lmul(cloud_lit.b, cloud_scatter.z));
            float3 low_light = float3(fadd(ambient_lit.r, bounce_lit.r), fadd(ambient_lit.g, bounce_lit.g), fadd(ambient_lit.b, bounce_lit.b));    // v79, v81, v82
            float3 all_scatter = float3(fadd(cloud_scatter.x, fog_scatter.x), fadd(cloud_scatter.y, fog_scatter.y), fadd(cloud_scatter.z, fog_scatter.z));
            scattered.b = fmad(fog_ambient_lit.b, fog_scatter.z, scattered.b);
            low_light.b = fmad(direct.b, above_low, low_light.b);
            low_light.r = fmad(direct.r, above_low, low_light.r);
            scattered.r = fmad(fog_ambient_lit.r, fog_scatter.x, scattered.r);
            low_light.g = fmad(direct.g, above_low, low_light.g);
            scattered.g = fmad(fog_ambient_lit.g, fog_scatter.y, scattered.g);
            all_scatter.x = fadd(all_scatter.x, low_scatter.x);
            all_scatter.y = fadd(all_scatter.y, low_scatter.y);
            fog_sun = float3(med3_flat(fog_sun.r, 0.0f, fog_cap), med3_flat(fog_sun.g, 0.0f, fog_cap), med3_flat(fog_sun.b, 0.0f, fog_cap));
            scattered.r = fmad(low_light.r, low_scatter.x, scattered.r);
            scattered.g = fmad(low_light.g, low_scatter.y, scattered.g);
            scattered.b = fmad(low_light.b, low_scatter.z, scattered.b);
            all_scatter.z = fadd(all_scatter.z, low_scatter.z);
            scattered.r = fmad(lmul(fog_sun.r, above_low), evened, scattered.r);
            scattered.g = fmad(lmul(fog_sun.g, above_low), evened, scattered.g);
            scattered.b = fmad(lmul(fog_sun.b, above_low), evened, scattered.b);
            const float step_peak = max3_(all_scatter.x, all_scatter.y, all_scatter.z);    // v56
            const float3 thick = float3(hmax(asfloat(0x358637bdu), extinction.x), hmax(asfloat(0x358637bdu), extinction.y),
                                        hmax(asfloat(0x358637bdu), extinction.z));         // v60, v61, v54

            // ---- 0x3c8c-0x3d14: the state at the opaque depth, where it lies inside the step.
            if ((t < opaque) && (opaque < next_t))
            {
#if GATHER_CONTROL == 3
                const float part = lmul_minus_k(step, LOG2_E);
#else
                const float part = lmul_minus_k(fsub(opaque, t), LOG2_E);
#endif
                const float3 part_trans = float3(exp2_(lmul(part, extinction.x)), exp2_(lmul(part, extinction.y)), exp2_(lmul(part, extinction.z)));
                held_radiance = float3(fmad(lmul(lmul(fsub(1.0f, part_trans.r), scattered.r), rcp_(thick.r)), trans.r, radiance.r),
                                       fmad(lmul(lmul(fsub(1.0f, part_trans.g), scattered.g), rcp_(thick.g)), trans.g, radiance.g),
                                       fmad(lmul(lmul(fsub(1.0f, part_trans.b), scattered.b), rcp_(thick.b)), trans.b, radiance.b));
                held_trans = float3(lmul(part_trans.r, trans.r), lmul(part_trans.g, trans.g), lmul(part_trans.b, trans.b));
                held = true;
            }

            // ---- 0x3d18-0x3df0: the step into the sums.
            const float through_step = lmul_minus_k(step, LOG2_E);
            const float inv_drift = rcp_(drift_length);
            const bool drifts = 0.0f < drift_length;
            const float clear_step = fsub(t, clear_depth);                      // v72
            steps = fadd(1.0f, steps);
            const float3 step_trans = float3(exp2_(lmul(through_step, extinction.x)), exp2_(lmul(through_step, extinction.y)), exp2_(lmul(through_step, extinction.z)));
            const float3 heading = float3(drifts ? lmul(drift_step.x, inv_drift) : 0.0f, drifts ? lmul(drift_step.y, inv_drift) : 0.0f,
                                          drifts ? lmul(drift_step.z, inv_drift) : 0.0f);    // v64, v60, v65
            const float3 gained = float3(lmul(lmul(fsub(1.0f, step_trans.r), scattered.r), rcp_(thick.r)),
                                         lmul(lmul(fsub(1.0f, step_trans.g), scattered.g), rcp_(thick.g)),
                                         lmul(lmul(fsub(1.0f, step_trans.b), scattered.b), rcp_(thick.b)));   // v60, v61, v63
            radiance = float3(fmad(gained.r, trans.r, radiance.r), fmad(gained.g, trans.g, radiance.g), fmad(gained.b, trans.b, radiance.b));
            trans = float3(lmul(step_trans.r, trans.r), lmul(step_trans.g, trans.g), lmul(step_trans.b, trans.b));
            const float weight = hmax(asfloat(0x2b8cbcccu), max3_(gained.r, gained.g, gained.b));    // v58
            const float travelled = clamp01(lmul(next_t, rcp_(opaque_enough.y)));                    // v57
            const float clear_2 = fmul(trans.r, trans.r);
            weighted_distance = fmad(weight, t, weighted_distance);
            weight_sum = fadd(weight, weight_sum);
            drift = float3(fmad(heading.x, weight, drift.x), fmad(heading.y, weight, drift.y), fmad(heading.z, weight, drift.z));
            clear_depth = fmad(fmul(clear_2, clear_2), clear_step, clear_depth);
            drift_weight = fadd(weight, drift_weight);

            // ---- 0x3df4-0x3f88: the next step's length: longer with distance, shorter toward what the
            // froxels hold, never under 0.1.
            [branch] if (1.0f > travelled)
            {
                const float longest = fmad(fmad(travelled, fadd(lengths.y, -1.0f), 1.0f), lengths.x, asfloat(0xbdcccccdu));
                const float back = fadd(-1.0f, exp2_(lmul(cell_curve, lmul(cell_scale, float(int(cell_z))))));
                const float ramp = clamp01(lmul(length_curve.y, fadd(-1.0f, exp2_(lmul(length_curve.x, next_t)))));
                const float by_distance = fmad(ramp, longest, asfloat(0x3dcccccdu));
                const float behind = hmax(0.0f, fmad(back, fneg(cell_back), next_t));
                const float smoothed = clamp01(fmad(fneg(clamp01(fsub(1.0f, carry))), travelled, smoothing));
                const float clearing = fmad(asfloat(0x3dcccccdu), fsub(1.0f, max3_(trans.r, trans.g, trans.b)), 1.0f);
                const float stretched = fmad(fadd(lengths.z, -1.0f), smoothed, 1.0f);
                carry = hmax(0.0f, fsub(carry, smoothed));
                step = hmin(lmul(stretched, by_distance), lmul(clearing, fsub(cell_edge, behind)));
            }
            step = hmax(asfloat(0x3dcccccdu), step);

            // ---- 0x3f8c-0x4064: the slices of the 3-D targets that the step covers.
            [branch] if (is_farthest)
            {
                const float slice_scale = lmulk(step_slice_curve.x, asfloat(0x42880000u));
                int slice_at = int(lmul(slice_scale, log2_(fmad(clamp01(lmul(previous_next, step_inv_far)), step_slice_curve.y, 1.0f))));
                const int slice_end = int(lmul(slice_scale, log2_(fmad(clamp01(lmul(next_t, step_inv_far)), step_slice_curve.y, 1.0f))));
                if (slice_at < slice_end)
                {
                    uint guard = 0u;
                    [loop]
                    for (;;)
                    {
                        radiance_slices[int3(block_at, slice_at)] = float4(radiance, 0.0f);
                        trans_slices[int3(block_at, slice_at)] = float4(trans, 1.0f);
                        slice_at += 1;
                        if ((slice_at == slice_end) || (guard >= LOOP_GUARD))
                        {
                            break;
                        }
                        guard += 1u;
                    }
                }
            }

            // ---- 0x4068-0x40c4: the march ends when nothing more comes through, past the end, at the low
            // layer's surface, or after 10,000 steps.
            const bool dark_now = (opaque_enough.x >= trans.r) && (opaque_enough.x >= trans.g) && (opaque_enough.x >= trans.b);
            if (!(next_t > peak_limit))
            {
                peak = hmax(peak, step_peak);
            }
            turn += 1u;
            last_next = next_t;
            reached = next_t;
            if (dark_now || (next_t > end) || (0.0f < low_hit) || (0.0f > low_hit) || (int(turn) > 9999) || (turn > LOOP_GUARD))
            {
                break;
            }
            t = next_t;
            previous_next = next_t;
        }
    }

    // ---- 0x40d0-0x41bc: the slices from the march's end to the last one, 67: what was gathered, and whether
    // the slice still lies before the ray's end.
    const float3 slice_curve = c3(planet, 0x250u);
    [branch] if (is_farthest)
    {
        const float inv_far = rcp_(c1(planet, 0x240u));
        const float slice_scale = lmulk(slice_curve.x, asfloat(0x42880000u));
        int slice_at = int(lmul(slice_scale, log2_(fmad(clamp01(lmul(last_next, inv_far)), slice_curve.y, 1.0f))));
        if (68 > slice_at)
        {
            const int end_slice = int(lmul(slice_scale, log2_(fmad(clamp01(lmul(end, inv_far)), slice_curve.y, 1.0f))));
            uint guard = 0u;
            [loop]
            for (;;)
            {
                radiance_slices[int3(block_at, slice_at)] = float4(radiance, 0.0f);
                trans_slices[int3(block_at, slice_at)] = float4(trans, (slice_at > end_slice) ? 0.0f : 1.0f);
                slice_at += 1;
                if ((slice_at == 68) || (guard >= LOOP_GUARD))
                {
                    break;
                }
                guard += 1u;
            }
        }
    }

    // ---- 0x41c0-0x4250: the transmittances stretched so that "opaque enough" is 0.
    const float stretch_raw = rcp_(fsub(1.0f, opaque_enough.x));
    const float stretch = ((asuint(stretch_raw) & 0x7fffffffu) == 0x7f800000u) ? abs(stretch_raw) : stretch_raw;   // v32
    float3 left = float3(clamp01(lmul(stretch, fsub(trans.r, opaque_enough.x))), clamp01(lmul(stretch, fsub(trans.g, opaque_enough.x))),
                         clamp01(lmul(stretch, fsub(trans.b, opaque_enough.x))));           // v26, v39, v9
    const float3 held_left = float3(clamp01(lmul(stretch, fsub(held_trans.r, opaque_enough.x))), clamp01(lmul(stretch, fsub(held_trans.g, opaque_enough.x))),
                                    clamp01(lmul(stretch, fsub(held_trans.b, opaque_enough.x))));  // v15, v29, v30
    const float exposed_out = c1(exposure, 0x08u);
    const float2 surface_fade = c2(frame, 0xa10u);

    // ---- 0x4254-0x4354: the march ended at the low layer's surface: its colour, and nothing behind it.
    [branch] if ((0.0f < low_hit) && (c1(rays, 0x38u) < reached))
    {
        Texture2D<float4> surface_map = ResourceDescriptorHeap[table_slot(table0, 0x260u)];
        const float2 surface_scale = c2(misc, 0x6e0u);
        const float2 surface_offset = c2(misc, 0x6ecu);
        const float2 surface_at = float2(fmad(surface_scale.x, fmad(reached, dx, from_x), surface_offset.x),
                                         fmad(surface_scale.y, fmad(reached, dy, from_y), surface_offset.y));
        const float3 surface = surface_map.SampleLevel(sampler_0, surface_at, 0.0f).rgb;
        clear_depth = reached;
        const float fade = hmax(asfloat(0x3d4ccccdu), clamp01(fmad(reached, surface_fade.x, surface_fade.y)));
        const float surface_g = lmul(exposed_out, surface.g);
        const float surface_b = lmul(exposed_out, surface.b);
        const float surface_r = lmul(exposed_out, surface.r);
        radiance.g = fmad(lmul(surface_g, left.g), fade, radiance.g);
        radiance.b = fmad(lmul(surface_b, left.b), fade, radiance.b);
        radiance.r = fmad(lmul(surface_r, left.r), fade, radiance.r);
        const float brightest = max3_(surface_r, surface_g, surface_b);
        weighted_distance = fmad(brightest, reached, weighted_distance);
        weight_sum = fadd(brightest, weight_sum);
        left = float3(0.0f, 0.0f, 0.0f);
    }

    // ---- 0x435c-0x43d4: what lies before the opaque depth, where that is known.
    const bool before_opaque = !has_opaque || held;
    const float3 front_left = before_opaque ? held_left : left;                 // v31, v29, v30
    const float3 front_radiance = before_opaque ? held_radiance : radiance;     // v15, v17, v25
    float fog_depth = (clear_depth > start) ? hmin(clear_depth, depth) : depth; // v8
    if (fadd(ground.z, ground.z) > depth)
    {
        const float fade = hmax(asfloat(0x3d4ccccdu), clamp01(fmad(depth, surface_fade.x, surface_fade.y)));
        left = float3(lmul(fade, left.r), lmul(fade, left.g), lmul(fade, left.b));
    }

    // ---- 0x43dc-0x4544: the depth and the drift of what scattered, for the next frame's look-up.
    const float mean_distance = (0.0f < weight_sum) ? lmul(weighted_distance, rcp_(weight_sum)) : weighted_distance;    // v22
    const float inv_drift_weight = rcp_(drift_weight);
    const bool drifted = 0.0f < drift_weight;
    if ((0.0f < weight_sum) || (0.0f > weight_sum))
    {
        fog_depth = mean_distance;
    }
    const float3 moved = float3(drifted ? lmul(drift.x, inv_drift_weight) : 0.0f, drifted ? lmul(drift.y, inv_drift_weight) : 0.0f,
                                drifted ? lmul(drift.z, inv_drift_weight) : 0.0f);
    const float3 was = float3(fadd(camera.x, fadd(fmad(fog_depth, dx, from_x), moved.x)), fadd(camera.y, fadd(fmad(fog_depth, dy, from_y), moved.y)),
                              fadd(camera.z, fadd(fmad(fog_depth, dz, from_z), moved.z)));
    const float4 earlier_x = c4(view, 0x1a0u);                                  // s0-s3
    const float4 earlier_y = c4(view, 0x1b0u);                                  // s4-s7
    const float4 earlier_z = c4(view, 0x1c0u);                                  // s8-s11
    const float4 earlier_w = c4(view, 0x1d0u);                                  // s12-s15
    const float clip_w = fadd(earlier_w.w, fmad(earlier_z.w, was.z, fmad(earlier_y.w, was.y, lmul(earlier_x.w, was.x))));
    const float clip_x = fadd(earlier_w.x, fmad(earlier_z.x, was.z, fmad(earlier_y.x, was.y, lmul(earlier_x.x, was.x))));
    const float clip_y = fadd(earlier_w.y, fmad(earlier_z.y, was.z, fmad(earlier_y.y, was.y, lmul(earlier_x.y, was.x))));
    const float inv_w = rcp_(clip_w);
    const float motion_x = fmad(0.5f, lmul(clip_x, inv_w), fsub(0.5f, u));
    const float motion_y = fmad(-0.5f, lmul(clip_y, inv_w), fsub(0.5f, v));
    const float per_step = lmul(weight_sum, rcp_(hmax(1.0f, steps)));

    // ---- 0x44a4-0x461c: the outputs.
    const float out_scale = c1(exposure, 0x04u);                                // s2
    const float opaque_fade = hmax(asfloat(0x3d4ccccdu), clamp01(fmad(opaque, surface_fade.x, surface_fade.y)));    // v4
    const float3 lit = float3(lmul(out_scale, radiance.r), lmul(out_scale, radiance.g), lmul(out_scale, radiance.b));
    const int2 at_pixel = int2(pixel);
    RWTexture2D<float4> radiance_out = ResourceDescriptorHeap[table_slot(table1, 0x200u)];
    RWTexture2D<float4> front_radiance_out = ResourceDescriptorHeap[table_slot(table1, 0x1c0u)];
    RWTexture2D<float4> trans_out = ResourceDescriptorHeap[table_slot(table1, 0x140u)];
    RWTexture2D<float4> front_trans_out = ResourceDescriptorHeap[table_slot(table1, 0x120u)];
    RWTexture2D<float4> motion_out = ResourceDescriptorHeap[table_slot(table1, 0x1e0u)];
    RWTexture2D<float4> peak_out = ResourceDescriptorHeap[table_slot(table1, 0x240u)];
    RWTexture2D<float4> history = ResourceDescriptorHeap[table_slot(table1, 0x1a0u)];
    RWTexture2D<float4> cleared = ResourceDescriptorHeap[table_slot(table1, 0x220u)];

    radiance_out[at_pixel] = float4(lit, 0.0f);
    front_radiance_out[at_pixel] = float4(lmul(out_scale, front_radiance.r), lmul(out_scale, front_radiance.g), lmul(out_scale, front_radiance.b), 0.0f);
    trans_out[at_pixel] = float4(left, 0.0f);
    front_trans_out[at_pixel] = float4(lmul(opaque_fade, front_left.r), lmul(opaque_fade, front_left.g), lmul(opaque_fade, front_left.b), 0.0f);
    motion_out[at_pixel] = float4(motion_x, motion_y, mean_distance, per_step);
    const float3 peak_kept = peak_out[at_pixel].yzw;
    peak_out[at_pixel] = float4(hmax(asfloat(0x358637bdu), peak), peak_kept);
    // The luminance, on top of what the history holds times the most that still comes through.
    const float4 earlier = history[at_pixel];
    float luminance = lmulk(lit.g, asfloat(0x3f372474u));
    luminance = fmad(asfloat(0x3e59999au), lit.r, luminance);
    luminance = fmad(asfloat(0x3d93a92au), lit.b, luminance);
    luminance = fmad(earlier.x, max3_(left.r, left.g, left.b), luminance);
    history[at_pixel] = float4(luminance, earlier.yzw);
    cleared[at_pixel] = float4(0.0f, 0.0f, 0.0f, 0.0f);
}

#endif
