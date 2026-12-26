// tiled_misc_shadow.hlsli: the "Misc" program of the tiled cascade shadow pass with see-through casters,
// 31d703207b51549a (CS_ShadowRenderTiledMiscAlpha). Its hair twins 240cb516c1af0bc3 and 1d44a723bdebbf27
// are not in this source: they bind another depth map (table 0 +0x5c0), have no colored-map probe and
// search with other taps.
//
// The pass and its bindings are those of 191ecaed66eea3b1 (CS_ShadowRenderTiledCascades; see that file):
// one group per tile of 16 x 16 pixels of the title's tile list, a G-buffer read, the cloud shadow, the
// cascade pick, the half-resolution blend and the contact march, written to the visibility target (table
// 0 +0x7e0, its square root) and the color target (+0x7c0).
//
// What a Misc program does differently (console addresses of 31d703207b51549a, path A = (mat_flags &
// 0x490) == 0 from 0x1000, path B the same code again from 0x481c):
// - The cascade shadow map does not darken: the visibility is the cloud shadow, the per-entity term, the
//   half-resolution blend and the contact march only. The opaque casters' map (+0x360) is read for the
//   3-tap compare alone, which weighs the tint; the coarse map (+0x520) is not bound.
// - The color target gets the see-through casters' tint. Right after the cascade pick each lane samples
//   the colored map (+0x3e0) at its shadow-map coordinates (0x1600..0x16c0). A console wave (64 lanes: rows
//   4w..4w+3 of the tile, per path) in which every such lane reads exactly (1, 1, 1) leaves the block: white.
//   Any other wave runs, for all its lanes: the receiver's biases, the atmospheric softening, the penumbra
//   radius, the 3-tap compare, then (where the receiver does not face the light, or the compare passed
//   1e-4) a 12-tap blocker search on the see-through casters' depth (+0x420), a 3-tap tint at LOD = the
//   receiver's shadow depth where it lies behind the see-through center sample, and six rings of the
//   colored map weighted by the see-through penumbra (0x16c4..0x27ac).
// - The fade of the half-resolution blend and of the contact march is by distance (0x10d8..0x1104:
//   saturate(0.1 (z - 75)) under the flag at table 1 +0x120 byte 280 bit 1), not by the cascades' edge.
// - No tile is marked for the penumbra pass (the console's mark mask is the constant 0, 0x800c).
//
// How this source runs it. The visibility needs nothing of the tint, so the wave's question (is any probe
// not white) is answered across the group barrier the contact march has anyway: a lane sets tint_flags[]
// before it, and the tint is filtered after it, in the waves that have one. That is one barrier less than
// ab5455fc6abb804f's Barrier 1b form, and a wave that reads white pays for the probe alone: the biases,
// the atmosphere and the penumbra radius are made after the barrier too, in the waves with a tint only
// (made before it for every lane, the same bits cost 1.307 ms against 1.216 a dispatch of 120 x 120 tiles).
//
// Float order: every operation is the console's, in its order and fusion (v_fma/v_fmac -> fmad, v_mac and
// v_madak -> mul then add, v_mul_legacy -> mul_legacy, v_cmp_lg -> ordered not-equal), as the translation
// makes them (console_float.hlsli). The blocker search's twelve taps keep, tap by tap, which of the two
// products the console fuses (MISC_TAPS). The contact march scales its steps as the console does (a legacy
// multiply, a plain one in the probe mode's tail) and takes the last step's sample outside the probe mode
// in the console's own form (0x3c78..0x3ca8), which 191ecaed66eea3b1's and ab5455fc6abb804f's sources do
// not: with theirs one pixel in some 600 test scenes differed, where a texel's edge fell between the two
// roundings.
//
// Derived from the 191ecaed66eea3b1 rewrite by jstBRA
// (upstream larp 9e7b1c3c, #5603, GPL-3.0-or-later) and from
// ab5455fc6abb804f.compute.hlsl (the see-through filter's taps and rings).
//
// - Interface: user data b0 space0 (8 dwords), t252/t253 space1, immediate samplers s0..s4 space0,
//   [numthreads(256, 1, 1)], no [WaveSize]. The including file names the seven constant views the
//   translation reads on root SRVs (LARP_DIRECT_VIEW 128..134), which this source reads through
//   cb120_f() and its like: the lists and the heap in the plain form, the root views in the direct one.
#ifndef LARP_TILED_MISC_SHADOW_INCLUDED
#define LARP_TILED_MISC_SHADOW_INCLUDED

#include "view_heap_layout.hlsli"
#include "console_float.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };   // ud[1].x table 0, .y table 1, .w Other(260)

// The lists of host view slots the tables are read through, and the bytes (0, 4, 8, 12) the raw view at
// each slot begins before the console's view.
ByteAddressBuffer table_lists : register(t252, space1);
ByteAddressBuffer view_shifts : register(t253, space1);

// The immediate samplers, numbered as the translations of the Misc programs number them (the compare is
// s2 here, s3 in 191ecaed66eea3b1).
SamplerState samp_wrap : register(s0, space0);              // 0x0, 0x00c00000, 0x18500000, 0 (table 0 +0x2c0)
SamplerState samp_linear : register(s1, space0);            // 0x92, 0x00c00000, 0x14500000, 0
SamplerComparisonState samp_compare : register(s2, space0); // 0x3092, 0x00c00000, 0x18500000, 0 (the compares)
SamplerState samp_point : register(s3, space0);             // 0x92, 0x00c00000, 0x14000000, 0
SamplerState samp_depth : register(s4, space0);             // 0x1b6, 0x00c00000, 0x14000000, 0

static const uint TITLE_SLOTS_END = TITLE_LIMIT;
static const uint MAX_BYTE = 2147483584u;
static const uint MAX_INDEX = 134217727u;

// Element strides of the views read by index.
static const uint STRIDE_0_260 = 48u, STRIDE_0_60 = 32u, STRIDE_0_1e0 = 32u, STRIDE_0_220 = 4u, STRIDE_1_e0 = 16u;

// Console-wave exchange flags of the contact march: [0..3] for Path A ((mat_flags & 0x490) == 0), [4..7]
// for Path B.
groupshared uint wave_flags[8];

// Colored-shadow probe flags, as wave_flags: a lane of the console wave read a see-through color other
// than exactly (1, 1, 1) at its shadow-map coordinates.
groupshared uint tint_flags[8];

// MISC_COVERAGE (a test build, see the family's test): the color target gets the bits of the paths the
// pixel took in place of its color. 0 shadow block, 1 path B, 2 cascade map on, 3 the wave has a tint,
// 4 blocker search, 5 behind the see-through center, 6 a ring's tap hit, 7 half-resolution blend, 8 contact
// march, 9 its probe mode, 10 its tail, 11 cloud shadow, 12 atmosphere, 13 steep entity bias, 14 cascade
// fade, 15..18 cascade 0..3, 19 penumbra mask, 20 jittered blend taps, 21 short march, 22 thickness test,
// 23 per-entity term, 24 a distance fade between 0 and 1, 25 the distance fade's flag, 26 no blocker search
// (lit side and the compare below 1e-4).
#ifdef MISC_COVERAGE
static uint misc_cover = 0u;
#define COVER(bit) misc_cover |= (1u << (bit))
#else
#define COVER(bit)
#endif

// The list words of the views (table, descriptor byte offset) and the bytes the raw views begin before
// the console's, read once at the start of main.
static uint e_0_60, e_0_a0, e_0_120, e_0_140, e_0_1e0, e_0_220, e_0_260, e_0_2c0, e_0_320, e_0_340, e_0_360;
static uint e_0_380, e_0_3c0, e_0_3e0, e_0_420, e_0_440, e_0_480, e_0_4a0, e_0_4c0, e_0_4e0, e_0_540, e_0_560;
static uint e_0_5e0, e_0_680, e_0_6a0, e_0_6e0, e_0_720, e_0_740, e_0_760, e_0_780, e_0_7c0, e_0_7e0;
static uint e_0_840, e_0_860, e_0_880, e_0_8a0, e_1_0, e_1_20, e_1_80, e_1_c0, e_1_e0, e_1_100, e_1_120;
static uint sh_0_60, sh_0_120, sh_0_140, sh_0_1e0, sh_0_220, sh_0_260, sh_1_0, sh_1_20, sh_1_80;

// A pixel's cascade pick, kept for the tint across the group barrier (lanes of the shadow block with the
// cascade map on).
struct TintPixel
{
    bool   active;
    uint   wave_slot, cascade, pix_x, pix_y, stencil_y;
    bool   entity_steep_bias;                 // the entity's word has bits 21:20 == 2
    float  sm_u, sm_v, sm_z;                  // shadow-map coordinates; sm_z before the biases
    float  recv_bias, z_eval, jitter, j_sin, j_cos, cloud_vis;
    float3 norm, world_pos;
    float  c0_m, c1_m, c2_m, c3_m;            // the cascades' edge metrics (the fade)
};

// What the tint's filter reads of a pixel once its biases and penumbra are made.
struct TintFilter
{
    bool  lit_side;                           // the normal faces the light
    float sm_u, sm_v, sm_z, pen_r, pcss_z_mul, pcss_blend, b_lo, j_sin, j_cos;
    float c0_m, c1_m, c2_m, c3_m;
};

// ---------------------------------------------------------------------------------------------------
// Lookup tables.

// 27-way material-flag decode (0x03e0..0x05ec) indexed by mat_id = uint(gbuf3c0.w * 255) & 31.
static const uint MAT_FLAGS[32] = {
    0x0u,     0x1u,     0x4u,     0x2u,     0x40u,    0x10u,    0x80u,    0x8u,
    0x1000u,  0x200u,   0x4000u,  0x8000u,  0x18000u, 0x5u,     0x8001u,  0x18001u,
    0x3u,     0x1001u,  0xcu,     0x2cu,    0xau,     0x422u,   0x622u,   0x240u,
    0x8040u,  0x8200u,  0x21000u, 0x21010u, 0x40000u, 0x2020u,  0x0u,     0x0u,
};

// The see-through blocker search's 12 taps (0x1d3c..0x22b8), as the console computes each: with
// (sx, sy) = p336_2 * pen_r * (sin, cos) and (tx, ty) = pcss_vscale * pen_r * (sin, cos) of the pixel's
// jitter angle,
//     dx = fused * (swap ? sx : sy) -+ rounded * (swap ? sy : sx)
//     dy = fused_y * (swap ? ty : tx) -+ rounded * (swap ? tx : ty)
// where the first product is fused into the sum and the second is rounded (a legacy multiply) and then
// subtracted (neg) or added; the tap is at radius r and weighs w where it blocks.
struct MiscTap
{
    float fused_x, fused_y, rounded;
    bool  swap, neg_x, neg_y;
    float r, w;
};
#define TAP(fx, fy, b, swap, nx, ny, r, w) { asfloat(fx), asfloat(fy), asfloat(b), swap, nx, ny, asfloat(r), asfloat(w) }
static const MiscTap MISC_TAPS[12] = {
    TAP(0x3e8483efu, 0x3e8483efu, 0x3f7746eau, false, true,  false, 0x3d3504f3u, 0x3f74afb1u),
    TAP(0x3f3504f5u, 0xbf3504f5u, 0x3f3504f1u, true,  true,  true,  0x3dc2beedu, 0x3f67a822u),
    TAP(0x3f7746eau, 0x3f7746eau, 0x3e8483f2u, false, true,  false, 0x3e214c66u, 0x3f57ace6u),
    TAP(0xbe8483fbu, 0x3e8483fbu, 0x3f7746e8u, true,  true,  true,  0x3e6b26a9u, 0x3f453656u),
    TAP(0x3f3504f4u, 0x3f3504f4u, 0x3f3504f3u, false, false, true,  0x3e9edebeu, 0x3f3090a1u),
    TAP(0xbf7746e8u, 0x3f7746e8u, 0x3e8483fdu, true,  true,  true,  0x3ecc1ca0u, 0x3f19f1b0u),
    TAP(0x3f7746f2u, 0xbf7746f2u, 0x3e8483b2u, true,  true,  true,  0x3efcfb72u, 0x3f018247u),
    TAP(0x3f3504efu, 0x3f3504efu, 0x3f3504f8u, false, true,  false, 0x3f189d5fu, 0x3ecec542u),
    TAP(0x3e848408u, 0xbe848408u, 0x3f7746e7u, true,  true,  true,  0x3f3452f1u, 0x3e975a1eu),
    TAP(0x3f7746f8u, 0x3f7746f8u, 0x3e848388u, false, false, true,  0x3f518867u, 0x3e39de64u),
    TAP(0xbf3504e0u, 0x3f3504e0u, 0x3f350507u, true,  true,  true,  0x3f702af7u, 0x3d7d5090u),
    TAP(0x3e8483f4u, 0x3e8483f4u, 0x3f7746e9u, false, false, true,  0x3f88152fu, 0xbd8152f0u),
};
#undef TAP

// The six rings (-lo, hi) of the colored map's taps on the see-through penumbra (0x2588..0x269c).
static const float2 TINT_RINGS[6] = {
    float2(asfloat(0xba800000u), asfloat(0x3c800000u)),
    float2(asfloat(0xbc800000u), asfloat(0x3d9425eau)),
    float2(asfloat(0xbd9425eau), asfloat(0x3e4b425eu)),
    float2(asfloat(0xbe4b425eu), asfloat(0x3ed7ffffu)),
    float2(asfloat(0xbed7ffffu), asfloat(0x3f452f6au)),
    float2(asfloat(0xbf452f6au), asfloat(0x3fa2bda3u)),
};

// ---------------------------------------------------------------------------------------------------
// View access helpers.

uint table_base(uint t) { return t == 0u ? ud[1].x : ud[1].y; }
uint list_word(uint t, uint b) { return table_lists.Load(((table_base(t) + b) >> 5u) << 2u); }
uint view_shift(uint e) { return view_shifts.Load(min(e, 2097151u) << 2u); }

ByteAddressBuffer heap_bab(uint i) { ByteAddressBuffer r = ResourceDescriptorHeap[i]; return r; }
Buffer<uint> heap_buffer(uint i) { Buffer<uint> r = ResourceDescriptorHeap[i]; return r; }
RWBuffer<float4> heap_rwbuffer(uint i) { RWBuffer<float4> r = ResourceDescriptorHeap[i]; return r; }
Texture2D<float4> heap_texture(uint i) { Texture2D<float4> r = ResourceDescriptorHeap[i]; return r; }
Texture2DArray<float4> heap_texture_array(uint i) { Texture2DArray<float4> r = ResourceDescriptorHeap[i]; return r; }
RWTexture2D<float4> heap_rwtexture(uint i) { RWTexture2D<float4> r = ResourceDescriptorHeap[i]; return r; }

uint2 cbv_at(uint e, uint off)
{
    bool placed = (e >> 31u) != 0u;
    return uint2(min(placed ? HEAP_VIEW_SLOT : e, NULL_SLOT), (placed ? min((e << 4u) + off, MAX_BYTE) : off) >> 2u);
}

uint2 cbv_at_index(uint e, uint off)
{
    bool placed = (e >> 31u) != 0u;
    return uint2(min(placed ? HEAP_VIEW_SLOT : e, NULL_SLOT), min((placed ? (e << 4u) : 0u) + (off & 0xfffffffcu), MAX_BYTE) >> 2u);
}

uint2 raw_const(uint e, uint sh, uint off) { return uint2(min(e, NULL_SLOT), (off + sh) >> 2u); }

uint2 raw_at(uint e, uint sh, uint off)
{
    uint x = off + sh;
    return uint2(min(e, NULL_SLOT), min(x < sh ? off : x, MAX_BYTE) >> 2u);
}

uint view_dword(uint2 w, uint k) { return heap_bab(w.x).Load((w.y + k) << 2u); }
float view_float(uint2 w, uint k) { return asfloat(view_dword(w, k)); }

uint typed_x(uint e, uint i) { return heap_buffer(min(e, NULL_SLOT)).Load(min(i, MAX_INDEX)); }
uint typed_rw_x(uint e, uint i) { return asuint(heap_rwbuffer(min(e, NULL_SLOT))[min(i, MAX_INDEX)].x); }
void typed_rw_store(uint e, uint i, uint w) { heap_rwbuffer(min(e, NULL_SLOT))[min(i, MAX_INDEX)] = asfloat(uint4(w, w, w, w)); }

Texture2D<float4> tex(uint e) { return heap_texture(min(e, NULL_SLOT)); }
Texture2DArray<float4> tex_array(uint e) { return heap_texture_array(min(e, NULL_SLOT)); }
RWTexture2D<float4> rwtex(uint e) { return heap_rwtexture(min(e, NULL_SLOT)); }
Texture2D<float4> heap_tex(uint x) { return heap_texture(min(x >> 5u, TITLE_SLOTS_END)); }

// The constant views the translation reads on root SRVs, by byte offset: table 1 +0x120 (the pass: view
// rays, flags, the contact march), +0x100 (the camera), +0xc0 (the tile list's place); table 0 +0x840
// (decal detail), +0x860 (the atmosphere), +0x880 (the march's depth, a heap index), +0x8a0 (the
// atmosphere's maps).
#ifdef LARP_DIRECT_CONSTANTS
uint cb120_u(uint off) { return larp_direct_128.Load(off); }
uint cb100_u(uint off) { return larp_direct_129.Load(off); }
uint cb860_u(uint off) { return larp_direct_130.Load(off); }
uint cb840_u(uint off) { return larp_direct_131.Load(off); }
uint cb880_u(uint off) { return larp_direct_132.Load(off); }
uint cb8a0_u(uint off) { return larp_direct_133.Load(off); }
uint cbc0_u(uint off)  { return larp_direct_134.Load(off); }
#else
uint cb120_u(uint off) { return view_dword(cbv_at(e_1_120, off), 0u); }
uint cb100_u(uint off) { return view_dword(cbv_at(e_1_100, off), 0u); }
uint cb860_u(uint off) { return view_dword(cbv_at(e_0_860, off), 0u); }
uint cb840_u(uint off) { return view_dword(cbv_at(e_0_840, off), 0u); }
uint cb880_u(uint off) { return view_dword(cbv_at(e_0_880, off), 0u); }
uint cb8a0_u(uint off) { return view_dword(cbv_at(e_0_8a0, off), 0u); }
uint cbc0_u(uint off)  { return view_dword(cbv_at(e_1_c0, off), 0u); }
#endif
float cb120_f(uint off) { return asfloat(cb120_u(off)); }
float cb100_f(uint off) { return asfloat(cb100_u(off)); }
float cb860_f(uint off) { return asfloat(cb860_u(off)); }
float cb840_f(uint off) { return asfloat(cb840_u(off)); }
float cb8a0_f(uint off) { return asfloat(cb8a0_u(off)); }

// ---------------------------------------------------------------------------------------------------
// Console arithmetic that console_float.hlsli does not hold.

float pmax(float a, float b) { precise float r = max(a, b); return r; }
float pmin(float a, float b) { precise float r = min(a, b); return r; }
float max_zero(float x) { precise float r = x > 0.0f ? x : 0.0f; return r; }


// (This program's own pair, under its own names since console_float.hlsli has a sin_turns / cos_turns: the
// two texts give other DXIL, and 31d703207b51549a is not compared with the other.)
float misc_sin_turns(float x)
{
    precise float part = (x == 0.0f) ? x : x - round(x);
    precise float r = sin(part * 6.28318548f);
    return abs(part) == 0.5f ? 0.0f : r;
}

float misc_cos_turns(float x)
{
    precise float part = (x == 0.0f) ? x : x - round(x);
    precise float r = cos(part * 6.28318548f);
    return abs(part) == 0.25f ? 0.0f : r;
}

uint bfe_u32(uint a, uint off, uint w)
{
    uint m = w >= 32u ? 0xffffffffu : ((1u << (w & 31u)) - 1u);
    return (a >> (off & 31u)) & m;
}

uint med3_u32(uint a, uint b, uint c) { return uint(med3_i32(int(a), int(b), int(c))); }   // v_med3_i32 on unsigned registers
uint mul_hi_u32(uint a, uint b) { return uint((uint64_t(a) * uint64_t(b)) >> 32u); }

// ---------------------------------------------------------------------------------------------------
// Shared shader helpers.

// Octahedral 12-bit normal decode (0x02c0..0x03dc and 0x0a64..0x0b24).
float3 decode_oct_normal(float3 rgb)
{
    uint b0 = uint(fmul(255.0f, rgb.x));
    uint b1 = uint(fmul(255.0f, rgb.y));
    uint b2 = uint(fmul(255.0f, rgb.z));
    uint lo = (b1 << 8u) | b0;
    uint hi = (b2 << 16u) | lo;
    float ox = fmad(0.000488400517f, float(lo & 0xfffu), -1.0f);
    float oy = fmad(0.000488400517f, float(bfe_u32(hi, 12u, 12u)), -1.0f);
    float oz = fsub(fsub(1.0f, abs(ox)), abs(oy));
    float fold = saturate(pmax(fneg(oz), fneg(oz)));
    float ny = fadd((0.0f <= oy) ? fneg(fold) : fold, oy);
    float nx = fadd((0.0f <= ox) ? fneg(fold) : fold, ox);
    float len2 = fmad(oz, oz, fmad(nx, nx, mul_legacy(ny, ny)));
    float inv_len = rsq_(len2);
    return float3(mul_legacy(nx, inv_len), mul_legacy(ny, inv_len), mul_legacy(inv_len, oz));
}

// High-nibble normalized unpack (0x0954..0x096c and 0x09a4..0x09bc).
float decode_hi_nibble_norm(float x)
{
    uint q = bfe_u32(uint(fmul(255.0f, x)), 4u, 4u);
    return fmul(0.0666666701f, float(q & 0xffu));
}

// Normalize a 3-vector using the console's exact y^2 + x^2 + z^2 order.
float3 normalize_yxz(float x, float y, float z)
{
    float len2 = fmad(z, z, fmad(x, x, mul_legacy(y, y)));
    float inv = rsq_(len2);
    return float3(mul_legacy(inv, x), mul_legacy(inv, y), mul_legacy(inv, z));
}

// Cascade Z-edge metric adjustment (0x1474..0x1490, 0x1544..0x1560, 0x1598..0x15b4, 0x15ec..0x1608).
float cascade_z_edge(float z, float xy_max, bool use_z)
{
    if (!use_z)
        return xy_max;
    float e = fmul(5.00000048f, max_zero(fadd(-0.4f, abs(fadd(-0.5f, z)))));
    return vmax(e, xy_max);
}

// Single contact-shadow step occlusion test (shared across steps 0..3 and 4..11 in both modes).
float eval_contact_step(
    float samp,
    float ray_z,
    float cur_step_t,
    float thick_scale,
    float s55_zbias,
    float neg_opacity,
    float pos_opacity,
    float neg_rel_bias,
    float pos_rel_bias,
    bool is_tail,
    bool allow_pos_tail,
    bool use_rel_test)
{
    bool is_neg = (0.0f > samp);
    float depth_abs = asfloat(0x7fffffffu & asuint(samp));
    float opacity;
    if (!is_tail)
    {
        opacity = is_neg ? neg_opacity : pos_opacity;
    }
    else
    {
        opacity = is_neg ? neg_opacity : mul_legacy(allow_pos_tail ? 1.0f : 0.0f, pos_opacity);
    }

    if (use_rel_test)
    {
        float k_one = fadd(s55_zbias, 1.0f);
        float rel_bias = is_neg ? neg_rel_bias : pos_rel_bias;
        float d_samp = fsub(k_one, depth_abs);
        float d_ray = fsub(k_one, ray_z);
        float thresh = mul_legacy(rel_bias, d_samp);
        if (d_ray < thresh)
        {
            float s_wt = (depth_abs < ray_z) ? 0.0f : -1.0f;
            return fmad(opacity, s_wt, 1.0f);
        }
        return 1.0f;
    }
    else
    {
        float ray_mid = fmad(thick_scale, cur_step_t, ray_z);
        float half_w = mul_legacy(thick_scale, cur_step_t);
        float diff = fsub(ray_mid, depth_abs);
        return (abs(diff) < half_w) ? fsub(1.0f, opacity) : 1.0f;
    }
}

// ---------------------------------------------------------------------------------------------------
// The see-through casters' tint.

float3 light_direction()
{
    uint2 w = raw_const(e_1_0, sh_1_0, 272u);
    return float3(view_float(w, 0u), view_float(w, 1u), view_float(w, 2u));
}

// The receiver's depth with its biases, the atmospheric softening and the penumbra radius of a pixel
// whose console wave has a tint (0x16c4..0x1c20).
TintFilter tint_prepare(TintPixel p, float3 light_dir)
{
    uint   cas = p.cascade;
    bool   is_c0 = (cas == 0u), is_c1 = (cas == 1u), is_c2 = (cas == 2u), is_c3 = (cas == 3u);
    float  cas_f = float(int(cas));
    float3 norm = p.norm;
    float3 world_pos = p.world_pos;
    float  jitter = p.jitter;

    // ---- Depth bias: by the receiver's slope and by the light's angle (0x16c4..0x181c) ----
    float cas_z_scale = view_float(cbv_at_index(e_1_e0, (9u + cas) * STRIDE_1_e0 + 8u), 0u);
    float dist_w = saturate(mul_legacy(-0.05f, fadd(-35.0f, p.z_eval)));
    float inv_cas_scale = rcp_(fmad(fadd(cas_f, cas_f), dist_w, 1.0f));
    float inv_p336 = rcp_(view_float(cbv_at(e_1_e0, 336u), 0u));

    uint2 w_e0_272 = cbv_at(e_1_e0, 272u);
    uint2 w_e0_304 = cbv_at(e_1_e0, 304u);
    float b_lo = view_float(w_e0_272, 0u);
    float b_hi = view_float(w_e0_272, 4u);
    float b_mx = view_float(w_e0_304, 0u);
    if (is_c1) { b_lo = view_float(w_e0_272, 1u); b_hi = view_float(w_e0_272, 5u); b_mx = view_float(w_e0_304, 1u); }
    if (is_c2) { b_lo = view_float(w_e0_272, 2u); b_hi = view_float(w_e0_272, 6u); b_mx = view_float(w_e0_304, 2u); }
    if (is_c3) { b_lo = view_float(w_e0_272, 3u); b_hi = view_float(w_e0_272, 7u); b_mx = view_float(w_e0_304, 3u); }

    float ndotl_pos = fmad(light_dir.z, norm.z,
        fmad(light_dir.x, norm.x, mul_legacy(light_dir.y, norm.y)));
    bool lit_side = (0.0f < ndotl_pos);
    float slope_bias = vmin(
        fmad(mul_legacy(saturate(fadd(ndotl_pos, 1.0f)), inv_p336), b_hi, b_lo),
        b_mx);

    float sm_z = fmad(fneg(mul_legacy(inv_cas_scale, p.recv_bias)), cas_z_scale, p.sm_z);
    float bias_mul = jitter;
    float extra_bias = b_lo;
    if (is_c0 && p.entity_steep_bias && lit_side)
    {
        COVER(13);
        float k_ang = fmad(7.0f, fsub(1.0f, abs(ndotl_pos)), 2.0f);
        bias_mul = fadd(k_ang, jitter);
        extra_bias = mul_legacy(k_ang, b_lo);
    }
    sm_z = fmad(fneg(slope_bias), bias_mul, fsub(sm_z, extra_bias));

    // ---- Atmospheric / cloud-layer shadow attenuation (0x1804..0x1b5c) ----
    float s70 = view_float(cbv_at(e_1_e0, 32u), 2u);
    float soft_att = saturate(mul_legacy(1.33333337f, fsub(1.0f, p.cloud_vis)));
    float cam_ox = cb100_f(192u);
    float cam_oy = cb100_f(196u);
    float cam_oz = cb100_f(200u);
    uint  atm_flags = cb860_u(1852u);
    float s28_a = cb860_f(1856u);
    float s29_a = cb860_f(1860u);
    float s30_a = cb860_f(1864u);
    float s31_h = cb860_f(1868u);

    float rel_z = fsub(world_pos.z, cam_oz);
    if (((atm_flags & 3u) != 0u) && (s31_h > rel_z))
    {
        COVER(12);
        float s32_a = cb860_f(1840u);
        float s33_a = cb860_f(1844u);
        float s34_a = cb860_f(1848u);
        float3 col_a = float3(s32_a, s33_a, s34_a);
        float3 col_b = float3(s28_a, s29_a, s30_a);

        if ((atm_flags & 8u) != 0u)
        {
            float dx_w = fsub(world_pos.x, cam_ox);
            float dy_w = fsub(world_pos.y, cam_oy);
            float r16 = cb8a0_f(0u), r17 = cb8a0_f(4u);
            float r18 = cb8a0_f(8u), r19 = cb8a0_f(12u);
            float r20 = cb8a0_f(16u), r21 = cb8a0_f(20u);
            float r22 = cb8a0_f(24u), r23 = cb8a0_f(28u);

            float bx_c = saturate(mul_legacy(abs(fsub(fmad(-0.5f, r22, dx_w), r20)), rcp_(mul_legacy(r22, 0.5f))));
            float by_c = saturate(mul_legacy(abs(fsub(fmad(-0.5f, r23, dy_w), r21)), rcp_(mul_legacy(r23, 0.5f))));
            float bf = saturate(fmul(5.00000048f, fadd(-0.8f, vmax(bx_c, by_c))));
            bf = mul_legacy(mul_legacy(bf, bf), fadd(fmul(-2.0f, bf), 3.0f));

            float2 uv_hi = float2(
                mul_legacy(fsub(dx_w, r20), rcp_(r22)),
                fmad(fneg(fsub(dy_w, r21)), rcp_(r23), 1.0f));
            float2 uv_lo = float2(
                mul_legacy(fsub(dx_w, r16), rcp_(r18)),
                fmad(fneg(fsub(dy_w, r17)), rcp_(r19), 1.0f));

            float4 t4c0 = tex(e_0_4c0).SampleLevel(samp_linear, uv_hi, 0.0f);
            float4 t380 = tex(e_0_380).SampleLevel(samp_linear, uv_lo, 0.0f);
            float4 b0 = float4(
                fmad(bf, fsub(t380.x, t4c0.x), t4c0.x),
                fmad(bf, fsub(t380.y, t4c0.y), t4c0.y),
                fmad(bf, fsub(t380.z, t4c0.z), t4c0.z),
                fmad(bf, fsub(t380.w, t4c0.w), t4c0.w));

            float4 t720 = tex(e_0_720).SampleLevel(samp_linear, uv_hi, 0.0f);
            float4 t340 = tex(e_0_340).SampleLevel(samp_linear, uv_lo, 0.0f);
            float4 b1 = float4(
                fmad(bf, fsub(t340.x, t720.x), t720.x),
                fmad(bf, fsub(t340.y, t720.y), t720.y),
                fmad(bf, fsub(t340.z, t720.z), t720.z),
                fmad(bf, fsub(t340.w, t720.w), t720.w));

            col_a = float3(mul_legacy(b0.x, b0.w), mul_legacy(b0.y, b0.w), mul_legacy(b0.z, b0.w));
            col_b = float3(mul_legacy(b1.x, b1.w), mul_legacy(b1.y, b1.w), mul_legacy(b1.z, b1.w));
        }
        if ((atm_flags & 0x28u) == 0x28u)
        {
            col_a = float3(mul_legacy(s32_a, col_a.x), mul_legacy(s33_a, col_a.y), mul_legacy(s34_a, col_a.z));
            col_b = float3(mul_legacy(s28_a, col_b.x), mul_legacy(s29_a, col_b.y), mul_legacy(s30_a, col_b.z));
        }
        if ((atm_flags & 0x10u) != 0u)
        {
            float lr = cb860_f(1804u);
            col_a = float3(
                fmad(lr, fsub(cb860_f(1792u), col_a.x), col_a.x),
                fmad(lr, fsub(cb860_f(1796u), col_a.y), col_a.y),
                fmad(lr, fsub(cb860_f(1800u), col_a.z), col_a.z));
            col_b = float3(
                fmad(lr, fsub(cb860_f(1808u), col_b.x), col_b.x),
                fmad(lr, fsub(cb860_f(1812u), col_b.y), col_b.y),
                fmad(lr, fsub(cb860_f(1816u), col_b.z), col_b.z));
        }
        float sum_c = fadd(fadd(vmax(col_b.y, col_a.y), vmax(col_b.x, col_a.x)), vmax(col_b.z, col_a.z));
        float path_d = max_zero(mul_legacy(fsub(s31_h, rel_z), rcp_(pmax(0.0001f, fneg(s70)))));
        float ext_k = view_float(cbv_at(e_1_e0, 76u), 0u);
        float att = fsub(1.0f, exp2_(mul_legacy(ext_k, mul_legacy(fmul(-1.442695f, sum_c), path_d))));
        soft_att = vmax(soft_att, att);
    }

    // ---- Penumbra radius (0x1b64..0x1c20) ----
    uint2 w_c_1_e0_80 = cbv_at(e_1_e0, 80u);
    float pcss_scale = fmad(view_float(w_c_1_e0_80, 1u), saturate(pmax(soft_att, soft_att)), view_float(w_c_1_e0_80, 0u));
    float pen_r = view_float(w_c_1_e0_80, 4u);
    if (is_c1) pen_r = view_float(w_c_1_e0_80, 5u);
    if (is_c2) pen_r = view_float(w_c_1_e0_80, 6u);
    if (is_c3) pen_r = view_float(w_c_1_e0_80, 7u);

    uint2 w_e0_112 = cbv_at(e_1_e0, 112u);
    float pen_z_s = view_float(w_e0_112, 0u);
    if (is_c1) pen_z_s = view_float(w_e0_112, 1u);
    if (is_c2) pen_z_s = view_float(w_e0_112, 2u);
    if (is_c3) pen_z_s = view_float(w_e0_112, 3u);

    float pen_mask = 1.0f;
    if ((p.stencil_y & 8u) == 0u)
        pen_mask = tex(e_0_760).Load(int3(uint2(p.pix_x, p.pix_y), 0)).x;

    float pcss_blend = 0.0f;
    if (0.0f < pen_mask)
    {
        pen_r = mul_legacy(fmad(fadd(view_float(w_c_1_e0_80, 2u), -1.0f), pen_mask, 1.0f), pen_r);
        pcss_blend = pen_mask;
        COVER(19);
    }

    TintFilter f;
    f.lit_side = lit_side;
    f.sm_u = p.sm_u; f.sm_v = p.sm_v; f.sm_z = sm_z;
    f.pen_r = pen_r; f.pcss_z_mul = mul_legacy(pcss_scale, pen_z_s); f.pcss_blend = pcss_blend; f.b_lo = b_lo;
    f.j_sin = p.j_sin; f.j_cos = p.j_cos;
    f.c0_m = p.c0_m; f.c1_m = p.c1_m; f.c2_m = p.c2_m; f.c3_m = p.c3_m;
    return f;
}

// The tint of a pixel whose console wave has one (0x1c24..0x27ac): the color target's value before the
// ambient lift.
float3 tint_filter(TintFilter f)
{
    float sm_u = f.sm_u, sm_v = f.sm_v, sm_z = f.sm_z, pen_r = f.pen_r, j_sin = f.j_sin, j_cos = f.j_cos;
    uint2 w_e0_336 = cbv_at(e_1_e0, 336u);
    float p336_2 = view_float(w_e0_336, 2u);
    float p336_3 = view_float(w_e0_336, 3u);
    float pcss_vscale = mul_legacy(0.25f, p336_3);

    // ---- 3-tap hardware compare on the opaque casters' map (0x1c24..0x1cd0) ----
    float2 pcf0 = float2(fmad(p336_2, fadd(j_sin, j_sin), sm_u), fmad(p336_3, mul_legacy(0.5f, j_cos), sm_v));
    float2 pcf1 = float2(fmad(p336_2, fneg(j_cos), sm_u), fmad(p336_3, mul_legacy(0.25f, j_sin), sm_v));
    float2 pcf2 = float2(fmad(p336_2, mul_legacy(0.5f, j_sin), sm_u), fmad(p336_3, mul_legacy(-0.125f, j_cos), sm_v));
    float cmp0 = tex(e_0_360).SampleCmpLevelZero(samp_compare, pcf0, sm_z);
    float cmp1 = tex(e_0_360).SampleCmpLevelZero(samp_compare, pcf1, sm_z);
    float cmp2 = tex(e_0_360).SampleCmpLevelZero(samp_compare, pcf2, sm_z);
    float pcf_vis = mul_legacy(0.333333343f, fadd(fadd(cmp0, cmp1), cmp2));

    float3 tint = float3(1.0f, 1.0f, 1.0f);
    if (!f.lit_side || (0.0001f <= pcf_vis))
    {
        COVER(4);
        float r_scale = fmul(fmad(f.pcss_blend, 0.5f, 0.5f), 2.0f);
        float sc_sin = mul_legacy(pen_r, j_sin);
        float sc_cos = mul_legacy(pen_r, j_cos);
        float dz_scale = mul_legacy(mul_legacy(pen_r, r_scale), f.b_lo);
        float sx = mul_legacy(p336_2, sc_sin);
        float sy = mul_legacy(p336_2, sc_cos);
        float tx = mul_legacy(sc_sin, pcss_vscale);
        float ty = mul_legacy(sc_cos, pcss_vscale);

        // ---- 12-tap blocker search on the see-through casters' depth (0x1d3c..0x22c8) ----
        float sum_wd = 0.0f, sum_w = 0.0f;
        uint  hits = 0u;                      // the first six taps' hits weigh the colored map's rings
        [unroll]
        for (uint k = 0u; k < 12u; ++k)
        {
            MiscTap t = MISC_TAPS[k];
            float rounded_x = mul_legacy(t.rounded, t.swap ? sy : sx);
            float rounded_y = mul_legacy(t.rounded, t.swap ? tx : ty);
            float dx = fmad(t.fused_x, t.swap ? sx : sy, t.neg_x ? fneg(rounded_x) : rounded_x);
            float dy = fmad(t.fused_y, t.swap ? ty : tx, t.neg_y ? fneg(rounded_y) : rounded_y);
            float2 uv = float2(fmad(t.r, dx, sm_u), fmad(t.r, dy, sm_v));
            float a_s = tex(e_0_420).SampleLevel(samp_point, uv, 0.0f).x;
            bool  hit = (fmad(fneg(t.r), dz_scale, sm_z) > a_s);
            float w = hit ? t.w : 0.0f;
            hits |= hit ? (1u << k) : 0u;
            if (k == 0u)
            {
                sum_wd = mul_legacy(w, a_s);
                sum_w = w;
            }
            else
            {
                sum_wd = fmad(w, a_s, sum_wd);
                sum_w = fadd(sum_w, w);
            }
        }
        float a_center = tex(e_0_420).SampleLevel(samp_point, float2(sm_u, sm_v), 0.0f).x;

        // The see-through penumbra: the receiver's depth below the blockers' weighted mean (0x22cc..0x22ec).
        float avg_a = fmad(rcp_(vmax(asfloat(0x3727c5acu), sum_w)), fneg(sum_wd), sm_z);
        float pen_a0 = ((0.0f < sum_w) || (0.0f > sum_w)) ? mul_legacy(f.pcss_z_mul, avg_a) : 0.0f;

        // Where the receiver lies behind the see-through center sample: the colored map at the three
        // compare taps, at LOD sm_z as the console samples it, weighed by the compare (0x2308..0x23b0).
        float3 tint3 = float3(1.0f, 1.0f, 1.0f);
        if (sm_z > a_center)
        {
            COVER(5);
            float3 t0 = tex(e_0_3e0).SampleLevel(samp_linear, pcf0, sm_z).xyz;
            float3 t1 = tex(e_0_3e0).SampleLevel(samp_linear, pcf1, sm_z).xyz;
            float3 t2 = tex(e_0_3e0).SampleLevel(samp_linear, pcf2, sm_z).xyz;
            tint3 = float3(
                fmad(fmad(0.333333343f, fadd(fadd(t1.x, t0.x), t2.x), -1.0f), pcf_vis, 1.0f),
                fmad(fmad(0.333333343f, fadd(fadd(t1.y, t0.y), t2.y), -1.0f), pcf_vis, 1.0f),
                fmad(fmad(0.333333343f, fadd(fadd(t1.z, t0.z), t2.z), -1.0f), pcf_vis, 1.0f));
        }

        // Six taps of the colored map (0x23b8..0x2568): radius r, dx/dy as the console fuses them.
        float2 c_uv[6];
        c_uv[0] = float2(
            fmad(0.125f, fmad(asfloat(0xbf000001u), sx, fneg(mul_legacy(asfloat(0x3f5db3d7u), sy))), sm_u),
            fmad(0.125f, fmad(asfloat(0x3f000001u), ty, fneg(mul_legacy(asfloat(0x3f5db3d7u), tx))), sm_v));
        c_uv[1] = float2(
            fmad(asfloat(0x3e89b4c0u), fmad(asfloat(0xb4b5563du), sy, fneg(sx)), sm_u),
            fmad(asfloat(0x3e89b4c0u), fmad(asfloat(0xb4b5563du), tx, ty), sm_v));
        c_uv[2] = float2(
            fmad(asfloat(0x3ee41c45u), fmad(asfloat(0x3f5db3d5u), sy, fneg(mul_legacy(asfloat(0x3f000004u), sx))), sm_u),
            fmad(asfloat(0x3ee41c45u), fmad(asfloat(0x3f5db3d5u), tx, mul_legacy(asfloat(0x3f000004u), ty)), sm_v));
        c_uv[3] = float2(
            fmad(asfloat(0x3f2646e1u), fmad(asfloat(0x3f5db3d1u), sy, mul_legacy(asfloat(0x3f00000cu), sx)), sm_u),
            fmad(asfloat(0x3f2646e1u), fmad(asfloat(0x3f5db3d1u), tx, fneg(mul_legacy(asfloat(0x3f00000cu), ty))), sm_v));
        c_uv[4] = float2(
            fmad(asfloat(0x3f60ad1eu), fmad(asfloat(0x33800addu), sy, sx), sm_u),
            fmad(asfloat(0x3f60ad1eu), fmad(asfloat(0x33800addu), tx, fneg(ty)), sm_v));
        c_uv[5] = float2(
            fmad(asfloat(0x3f905430u), fmad(asfloat(0x3f00000du), sx, fneg(mul_legacy(asfloat(0x3f5db3d0u), sy))), sm_u),
            fmad(asfloat(0x3f905430u), fmad(asfloat(0xbf00000du), ty, fneg(mul_legacy(asfloat(0x3f5db3d0u), tx))), sm_v));

        // Their rings on the see-through penumbra (0x2558..0x2744): a tap the search hit weighs its
        // color, any other counts white.
        float pen_a = vmax(0.031250f, saturate(mul_legacy(pen_a0, rcp_(pen_r))));
        float pen_a2 = mul_legacy(pen_a, pen_a);
        float3 col = float3(0.0f, 0.0f, 0.0f);
        [unroll]
        for (uint k3 = 0u; k3 < 6u; ++k3)
        {
            float3 t = tex(e_0_3e0).SampleLevel(samp_point, c_uv[k3], 0.0f).xyz;
            float r = saturate(fadd(TINT_RINGS[k3].x, vmin(TINT_RINGS[k3].y, pen_a2)));
            float3 sel = ((hits & (1u << k3)) != 0u)
                ? float3(mul_legacy(r, t.x), mul_legacy(r, t.y), mul_legacy(r, t.z))
                : float3(r, r, r);
            if (k3 == 0u)
                col = float3(
                    fmad(asfloat(0x3a800000u), tint3.x, sel.x),
                    fmad(asfloat(0x3a800000u), tint3.y, sel.y),
                    fmad(asfloat(0x3a800000u), tint3.z, sel.z));
            else
                col = float3(fadd(col.x, sel.x), fadd(col.y, sel.y), fadd(col.z, sel.z));
        }
        if ((hits & 63u) != 0u)
            COVER(6);
        float inv_pen_a2 = rcp_(pen_a2);
        tint = float3(mul_legacy(col.x, inv_pen_a2), mul_legacy(col.y, inv_pen_a2), mul_legacy(col.z, inv_pen_a2));
    }
    else
    {
        COVER(26);
    }

    // ---- Cascade distance fade: white past the last cascade's edge (0x274c..0x27ac) ----
    float fade_add = 0.0f;
    uint2 w_e0_136 = cbv_at(e_1_e0, 136u);
    if (view_dword(w_e0_136, 0u) != 0u)
    {
        COVER(14);
        float min_m = vmin(1.0f, vmin(vmin(f.c0_m, f.c1_m), f.c2_m));
        if (int(view_float(w_e0_136, 1u)) != 3)
            min_m = vmin(min_m, f.c3_m);
        float fa = saturate(fmad(min_m, asfloat(0x41855556u), -7.0f));
        fade_add = mul_legacy(fa, fa);
    }
    return float3(saturate(fadd(fade_add, tint.x)), saturate(fadd(fade_add, tint.y)), saturate(fadd(fade_add, tint.z)));
}
[numthreads(256, 1, 1)]
void main(uint3 group_id : SV_GroupID, uint gi : SV_GroupIndex)
{
    // List words of the views (table, descriptor byte offset), each read once.
    e_0_60  = list_word(0u, 0x60u);
    e_0_a0  = list_word(0u, 0xa0u);
    e_0_120 = list_word(0u, 0x120u);
    e_0_140 = list_word(0u, 0x140u);
    e_0_1e0 = list_word(0u, 0x1e0u);
    e_0_220 = list_word(0u, 0x220u);
    e_0_260 = list_word(0u, 0x260u);
    e_0_2c0 = list_word(0u, 0x2c0u);
    e_0_320 = list_word(0u, 0x320u);
    e_0_340 = list_word(0u, 0x340u);
    e_0_360 = list_word(0u, 0x360u);
    e_0_380 = list_word(0u, 0x380u);
    e_0_3c0 = list_word(0u, 0x3c0u);
    e_0_3e0 = list_word(0u, 0x3e0u);
    e_0_420 = list_word(0u, 0x420u);
    e_0_440 = list_word(0u, 0x440u);
    e_0_480 = list_word(0u, 0x480u);
    e_0_4a0 = list_word(0u, 0x4a0u);
    e_0_4c0 = list_word(0u, 0x4c0u);
    e_0_4e0 = list_word(0u, 0x4e0u);
    e_0_540 = list_word(0u, 0x540u);
    e_0_560 = list_word(0u, 0x560u);
    e_0_5e0 = list_word(0u, 0x5e0u);
    e_0_680 = list_word(0u, 0x680u);
    e_0_6a0 = list_word(0u, 0x6a0u);
    e_0_6e0 = list_word(0u, 0x6e0u);
    e_0_720 = list_word(0u, 0x720u);
    e_0_740 = list_word(0u, 0x740u);
    e_0_760 = list_word(0u, 0x760u);
    e_0_780 = list_word(0u, 0x780u);
    e_0_7c0 = list_word(0u, 0x7c0u);
    e_0_7e0 = list_word(0u, 0x7e0u);
    e_0_840 = list_word(0u, 0x840u);
    e_0_860 = list_word(0u, 0x860u);
    e_0_880 = list_word(0u, 0x880u);
    e_0_8a0 = list_word(0u, 0x8a0u);
    e_1_0   = list_word(1u, 0x0u);
    e_1_20  = list_word(1u, 0x20u);
    e_1_80  = list_word(1u, 0x80u);
    e_1_c0  = list_word(1u, 0xc0u);
    e_1_e0  = list_word(1u, 0xe0u);
    e_1_100 = list_word(1u, 0x100u);
    e_1_120 = list_word(1u, 0x120u);

    sh_0_60  = view_shift(e_0_60);
    sh_0_120 = view_shift(e_0_120);
    sh_0_140 = view_shift(e_0_140);
    sh_0_1e0 = view_shift(e_0_1e0);
    sh_0_220 = view_shift(e_0_220);
    sh_0_260 = view_shift(e_0_260);
    sh_1_0   = view_shift(e_1_0);
    sh_1_20  = view_shift(e_1_20);
    sh_1_80  = view_shift(e_1_80);

    // Light direction (table 1 +0x0 bytes 272..287) and the cascades' radii (table 1 +0xe0 bytes 96..107).
    float3 light_dir = light_direction();

    uint2 w_c_1_e0_80 = cbv_at(e_1_e0, 80u);
    float c_1_e0_80_4 = view_float(w_c_1_e0_80, 4u);
    float c_1_e0_80_5 = view_float(w_c_1_e0_80, 5u);
    float c_1_e0_80_6 = view_float(w_c_1_e0_80, 6u);

    // ---- 0x00-0x110: Tile metadata ----
    uint tile_x, tile_y, tile_flags;
    {
        uint group = group_id.x + ud[1].w;
        uint k = (cbc0_u(0u) & 31u) << 3u;
        uint tile = typed_rw_x(e_0_780, view_dword(raw_const(e_1_20, sh_1_20, k), 0u) + group);
        tile_x = (tile & 0xffu) << 4u;
        tile_y = ((tile >> 8u) & 0xffu) << 4u;
        tile_flags = tile >> 16u;
    }

    // Clear console-wave exchange flags for both paths before Barrier 1.
    if (gi < 8u)
    {
        wave_flags[gi] = 0u;
        tint_flags[gi] = 0u;
    }
    GroupMemoryBarrierWithGroupSync();

    // Target dimensions and pixel coordinates (0x00fc..0x013c).
    uint2 w_target = raw_const(e_1_80, sh_1_80, 68u);
    float target_w = view_float(w_target, 0u);
    float target_h = view_float(w_target, 1u);
    float inv_w    = view_float(w_target, 2u);
    float inv_h    = view_float(w_target, 3u);

    uint px = tile_x + (gi & 15u);
    uint py = tile_y + (gi >> 4u);
    bool in_bounds = (target_w > float(px)) && (target_h > float(py));

    // Minimal cross-barrier state (only active contact-shadow lanes carry march state across Barrier 2).
    // post_flags bits: 0 = enter_shadow, 1 = do_contact, 2 = cs_use_rel_test, 3 = out_mark_pcss,
    //                  4 = cs_mode1, 5 = cs_allow_pos_tail, 6..8 = cs_wave_slot (0..7).
    float  out_v8 = 0.0f;
    float3 out_rgb = float3(0.0f, 0.0f, 0.0f);
    uint   post_flags = 0u;

    // Contact-shadow continuation state across Barrier 2 (steps 4..11).
    float cs_acc = 1.0f;
    float cs_pos_u = 0.0f, cs_pos_v = 0.0f, cs_pos_z = 0.0f;
    float cs_step_u = 0.0f, cs_step_v = 0.0f, cs_step_z = 0.0f, cs_step_t = 0.0f;
    float cs_scale = 0.0f, cs_jitter = 0.0f, cs_thick_scale = 0.0f;
    float cs_neg_op = 0.0f, cs_pos_op = 0.0f, cs_neg_bias = 0.0f, cs_pos_bias = 0.0f;
    float cs_depth_v2 = 0.0f, cs_v10_fade = 0.0f, cs_v11_fade = 0.0f;

    TintPixel T = (TintPixel)0;

    if (in_bounds)
    {
        bool enter_shadow = false;
        // ---- G-buffer loads & ray/normal reconstruction (0x0158..0x03dc) ----
        float px_f = float(int(px));
        float py_f = float(int(py));
        uint  px_u = uint(px_f);
        uint  py_u = uint(py_f);
        float uv_x = mul_legacy(inv_w, fadd(0.5f, px_f));
        float uv_y = mul_legacy(inv_h, fadd(0.5f, py_f));
        float ndc_x = fmad(uv_x, 2.0f, -1.0f);
        float ndc_y = fmad(uv_y, -2.0f, 1.0f);

        bool tile_no_ao = ((tile_flags & 0x2004u) == 0u);
        bool tile_no_cloud = ((tile_flags & 0x8u) == 0u);

        uint2 w_e0_32 = cbv_at(e_1_e0, 32u);
        float s68 = view_float(w_e0_32, 0u);
        float s69 = view_float(w_e0_32, 1u);
        float s70 = view_float(w_e0_32, 2u);
        float s71 = view_float(w_e0_32, 3u);

        float s0_cam = cb120_f(32u);
        float s1_cam = cb120_f(36u);
        float s2_cam = cb120_f(40u);

        float jit_x = cb120_f(64u);
        float jit_y = cb120_f(68u);

        float m16 = cb120_f(0u), m17 = cb120_f(4u), m18 = cb120_f(8u), m19 = cb120_f(12u);
        float m20 = cb120_f(16u), m21 = cb120_f(20u), m22 = cb120_f(24u), m23 = cb120_f(28u);

        uint2 w_e0_0 = cbv_at(e_1_e0, 0u);
        float l8 = view_float(w_e0_0, 0u),  l9 = view_float(w_e0_0, 1u),  l10 = view_float(w_e0_0, 2u);
        float l12 = view_float(w_e0_0, 4u), l13 = view_float(w_e0_0, 5u), l14 = view_float(w_e0_0, 6u);

        float s88_slope = view_float(raw_const(e_0_140, sh_0_140, 308u), 0u);

        int3 pix_coord = int3(uint2(px_u, py_u), 0);
        float4 gb680 = tex(e_0_680).Load(pix_coord);
        float  gb3c0_w = tex(e_0_3c0).Load(pix_coord).w;
        float4 gb560 = tex(e_0_560).Load(pix_coord);
        uint   depth_bits = asuint(tex(e_0_540).Load(pix_coord).x);
        uint   stencil_y = asuint(tex(e_0_320).Load(pix_coord).y);
        float4 gb440 = tex(e_0_440).Load(pix_coord);

        // View ray (v28, v25, v26) and shadow-space ray (v31, v32, v33).
        float rx = mul_legacy(m19, fadd(jit_x, ndc_x));
        float ry = mul_legacy(m23, fadd(jit_y, ndc_y));
        float ray_x = fsub(fmad(m20, ry, mul_legacy(m16, rx)), s0_cam);
        float ray_y = fsub(fmad(m21, ry, mul_legacy(m17, rx)), s1_cam);
        float ray_z = fsub(fmad(m22, ry, mul_legacy(m18, rx)), s2_cam);

        float lray_x = fmad(s68, ray_z, fmad(l12, ray_y, mul_legacy(l8, ray_x)));
        float lray_y = fmad(s69, ray_z, fmad(l13, ray_y, mul_legacy(l9, ray_x)));
        float lray_z = fmad(s70, ray_z, fmad(l14, ray_y, mul_legacy(l10, ray_x)));

        // Primary normal decode and material ID / flags (MAT_FLAGS LUT replaces 27-way cascade).
        float3 norm = decode_oct_normal(gb680.yzw);
        float v35_rough_bias = mul_legacy(s88_slope, mul_legacy(
            fmad(gb560.x, asfloat(0x40b84a12u), -2.879521f),
            abs(fmad(gb560.x, 2.0f, -1.0f))));
        uint v30_entity = (uint(fmul(255.0f, gb560.w)) << 8u) | uint(fmul(255.0f, gb560.z));
        uint mat_id = uint(fmul(255.0f, gb3c0_w)) & 0x1fu;
        uint mat_flags = MAT_FLAGS[mat_id];
        float depth_abs = asfloat(0x7fffffffu & depth_bits);

        // ---- Neighbor depths & view-space geometric normal (0x05ec..0x0814) ----
        float max_x_f = fadd(target_w, -1.0f);
        float max_y_f = fadd(target_h, -1.0f);
        uint  max_x_i = uint(int(max_x_f));
        uint  max_y_i = uint(int(max_y_f));
        float px_u_f = float(int(px_u));
        float py_u_f = float(int(py_u));

        uint dx_step = (px_u_f == max_x_f) ? 0xffffffffu : 1u;
        uint dy_step = (py_u_f == max_y_f) ? 0xffffffffu : 1u;
        bool flip_geo_n = (dx_step != dy_step);

        uint nx_x = med3_u32(dx_step + px_u, 0u, max_x_i);
        uint nx_y = med3_u32(py_u, 0u, max_y_i);
        uint ny_x = med3_u32(px_u, 0u, max_x_i);
        uint ny_y = med3_u32(dy_step + py_u, 0u, max_y_i);

        float d_nx = tex(e_0_540).Load(int3(uint2(nx_x, nx_y), 0)).x;
        float d_ny = tex(e_0_540).Load(int3(uint2(ny_x, ny_y), 0)).x;

        float ndc_x0 = fmad(fmul(fadd(px_u_f, 0.5f), 2.0f), inv_w, -1.0f);
        float ndc_y0 = fmad(fneg(fmul(fadd(py_u_f, 0.5f), 2.0f)), inv_h, 1.0f);
        float ndc_x1 = fmad(fmul(float(int(dx_step)), 2.0f), inv_w, ndc_x0);
        float ndc_y1 = fmad(fneg(fmul(float(int(dy_step)), 2.0f)), inv_h, ndc_y0);

        uint2 w_1_80_8 = raw_const(e_1_80, sh_1_80, 8u);
        float proj_a = view_float(w_1_80_8, 0u);
        float proj_b = view_float(w_1_80_8, 1u);
        float pm00 = view_float(w_1_80_8, 2u), pm01 = view_float(w_1_80_8, 3u), pm02 = view_float(w_1_80_8, 4u);
        float pm10 = view_float(w_1_80_8, 5u), pm11 = view_float(w_1_80_8, 6u), pm12 = view_float(w_1_80_8, 7u);
        uint2 w_1_80_40 = raw_const(e_1_80, sh_1_80, 40u);
        float pm20 = view_float(w_1_80_40, 0u), pm21 = view_float(w_1_80_40, 1u), pm22 = view_float(w_1_80_40, 2u);

        float depth_denom_base = fadd(proj_b, 1.0f);
        float lin_z = mul_legacy(proj_a, rcp_(fsub(depth_denom_base, depth_abs)));
        float pos_vx = mul_legacy(lin_z, ray_x);
        float pos_vy = mul_legacy(lin_z, ray_y);
        float pos_vz = mul_legacy(lin_z, ray_z);

        float z_nx = mul_legacy(proj_a, rcp_(fsub(depth_denom_base, abs(d_nx))));
        float ex_x = fmad(fmad(pm00, ndc_x1, fmad(pm01, ndc_y0, pm02)), z_nx, fneg(pos_vx));
        float ex_y = fmad(fmad(pm10, ndc_x1, fmad(pm11, ndc_y0, pm12)), z_nx, fneg(pos_vy));
        float ex_z = fmad(fmad(pm20, ndc_x1, fmad(ndc_y0, pm21, pm22)), z_nx, fneg(pos_vz));

        float z_ny = mul_legacy(proj_a, rcp_(fsub(depth_denom_base, abs(d_ny))));
        float ey_x = fmad(fmad(pm00, ndc_x0, fmad(pm01, ndc_y1, pm02)), z_ny, fneg(pos_vx));
        float ey_y = fmad(fmad(pm10, ndc_x0, fmad(pm11, ndc_y1, pm12)), z_ny, fneg(pos_vy));
        float ey_z = fmad(fmad(pm20, ndc_x0, fmad(ndc_y1, pm21, pm22)), z_ny, fneg(pos_vz));

        float cx = fmad(ey_y, ex_z, fneg(mul_legacy(ey_z, ex_y)));
        float cy = fmad(ey_z, ex_x, fneg(mul_legacy(ey_x, ex_z)));
        float cz = fmad(ey_x, ex_y, fneg(mul_legacy(ey_y, ex_x)));

        float c_inv = mul_legacy(rsq_(fmad(cz, cz, fmad(cx, cx, mul_legacy(cy, cy)))), flip_geo_n ? -1.0f : 1.0f);
        float gn_x0 = mul_legacy(c_inv, cx);
        float gn_y0 = mul_legacy(c_inv, cy);
        float gn_z0 = mul_legacy(c_inv, cz);
        float gn_inv2 = rsq_(fmad(gn_z0, gn_z0, fmad(gn_x0, gn_x0, mul_legacy(gn_y0, gn_y0))));
        float3 geo_n = float3(mul_legacy(gn_x0, gn_inv2), mul_legacy(gn_y0, gn_inv2), mul_legacy(gn_z0, gn_inv2));

        float v36_rough = fsub(1.0f, gb680.x);
        float v38_sub = gb440.w;

        // ---- Material-flag tweaks & overlay/decal normal decode (0x0814..0x0fe0) ----
        if ((mat_flags & 0x80u) == 0u)
        {
            if ((mat_flags & 0x2400u) == 0u)
            {
                // Region A1 (0x0830..0x09ec -> 0x0fd8).
                float v3_out = 0.0f;
                if ((mat_flags & 0x5u) == 0x5u)
                {
                    v3_out = 0.0f;
                }
                else if ((mat_flags & 0x8001u) == 0x8001u || (mat_flags & 0x3u) == 0x3u || (mat_flags & 0x1001u) == 0x1001u)
                {
                    v3_out = 0.0f;
                }
                else if ((mat_flags & 0xcu) == 0xcu)
                {
                    if (0.0f < gb440.w)
                        mat_flags |= 0x10u;
                    v3_out = v38_sub;
                }
                else if ((mat_flags & 0xau) == 0xau)
                {
                    if (0.0f < gb440.w)
                        mat_flags |= 0x10u;
                    v3_out = v38_sub;
                }
                else if ((mat_flags & 0x8040u) == 0x8040u)
                {
                    v3_out = 0.0f;
                }
                else if ((mat_flags & 0x1000u) == 0u)
                {
                    if ((mat_flags & 0x10u) == 0u)
                    {
                        if ((mat_flags & 0x4201u) == 0u && mat_flags != 0u && 0.0f < gb440.w)
                        {
                            v3_out = gb440.w;
                            mat_flags |= 0x10u;
                        }
                        else
                        {
                            v3_out = 0.0f;
                        }
                    }
                    else
                    {
                        if (mat_id == 0x1bu)
                            v38_sub = decode_hi_nibble_norm(gb440.w);
                        v3_out = v38_sub;
                    }
                }
                else
                {
                    if ((mat_flags & 0x20010u) == 0x20010u)
                        v3_out = decode_hi_nibble_norm(gb440.w);
                    else
                        v3_out = 0.0f;
                }
                v38_sub = v3_out;
            }
            else
            {
                // Region A2: Overlay / wetness / hair decal normal blending (0x0a10..0x0fdc).
                uint lin_idx = uint(fmad(target_w, float(py_u), float(px_u)));
                uint mask_bit = (1u << (lin_idx & 31u)) & typed_x(e_0_a0, lin_idx >> 5u);
                float4 gb480 = tex(e_0_480).Load(pix_coord);
                float4 gb740 = tex(e_0_740).Load(pix_coord);

                float3 ov_n = decode_oct_normal(gb480.xyz);
                float  ov_w = fsub(1.0f, gb480.w);
                float  blend_w = 0.0f;
                uint   apply_ov = 0u;
                float  v3_out = 0.0f;

                if ((mat_flags & 0x2000u) == 0u)
                {
                    if (((mat_flags >> 10u) & 1u) == 1u)
                    {
                        apply_ov = bfe_u32(uint(fmul(255.0f, gb560.x)), 6u, 1u);
                        uint b740_y = uint(fmul(255.0f, gb740.y));
                        uint b740_x = uint(fmul(255.0f, gb740.x));
                        uint frame_idx = ((b740_y << 8u) & 0x700u) | b740_x;
                        float det_mask = ((b740_y & 8u) == 0u) ? gb740.z : 0.0f;

                        float3 fn_base = float3(0.0f, 0.0f, 1.0f);
                        float3 ft_vec  = float3(1.0f, 0.0f, 0.0f);
                        float3 fb_vec  = float3(0.0f, 0.0f, 0.0f);
                        float3 pert_n  = norm;

                        if (frame_idx != 0x7ffu)
                        {
                            uint2 w_f0 = raw_at(e_0_1e0, sh_0_1e0, frame_idx * STRIDE_0_1e0 + 0u);
                            float3 f0 = float3(view_float(w_f0, 0u), view_float(w_f0, 1u), view_float(w_f0, 2u));
                            uint2 w_f1 = raw_at(e_0_1e0, sh_0_1e0, frame_idx * STRIDE_0_1e0 + 12u);
                            fn_base = float3(view_float(w_f1, 0u), view_float(w_f1, 1u), view_float(w_f1, 2u));

                            float d01 = fmad(f0.z, fn_base.z, fmad(f0.x, fn_base.x, mul_legacy(f0.y, fn_base.y)));
                            float tx = fmad(fn_base.x, fneg(d01), f0.x);
                            float ty = fmad(fn_base.y, fneg(d01), f0.y);
                            float tz = fmad(fn_base.z, fneg(d01), f0.z);
                            float t_inv = rsq_(fmad(tz, tz, fmad(tx, tx, mul_legacy(ty, ty))));
                            ft_vec = float3(mul_legacy(tx, t_inv), mul_legacy(ty, t_inv), mul_legacy(tz, t_inv));

                            float bx = fmad(fn_base.z, f0.y, fneg(mul_legacy(fn_base.y, f0.z)));
                            float by = fmad(fn_base.x, f0.z, fneg(mul_legacy(fn_base.z, f0.x)));
                            float bz = fmad(fn_base.y, f0.x, fneg(mul_legacy(fn_base.x, f0.y)));
                            float b_inv = rsq_(fmad(bz, bz, fmad(bx, bx, mul_legacy(by, by))));
                            fb_vec = float3(mul_legacy(bx, b_inv), mul_legacy(by, b_inv), mul_legacy(bz, b_inv));

                            if (1.0f > gb740.z)
                            {
                                float det_amp = cb840_f(56u);
                                float det_freq = cb840_f(60u);
                                float det_w = fsub(1.0f, gb740.z);
                                float2 det_uv = float2(mul_legacy(det_freq, gb440.y), mul_legacy(det_freq, gb440.z));
                                float2 det_s = tex(e_0_2c0).SampleLevel(samp_wrap, det_uv, 0.0f).xy;
                                float dnx = mul_legacy(det_amp, fmad(det_s.x, 2.0f, -1.0f));
                                float dny = mul_legacy(det_amp, fmad(det_s.y, 2.0f, -1.0f));
                                float px_p = fmad(dnx, ft_vec.x, mul_legacy(dny, fb_vec.x));
                                float py_p = fmad(dnx, ft_vec.y, mul_legacy(dny, fb_vec.y));
                                float pz_p = fmad(dnx, ft_vec.z, mul_legacy(dny, fb_vec.z));
                                float rx_p = fmad(px_p, det_w, norm.x);
                                float ry_p = fmad(py_p, det_w, norm.y);
                                float rz_p = fmad(pz_p, det_w, norm.z);
                                float rp_inv = rsq_(fmad(rz_p, rz_p, fmad(rx_p, rx_p, mul_legacy(ry_p, ry_p))));
                                pert_n = float3(mul_legacy(rx_p, rp_inv), mul_legacy(ry_p, rp_inv), mul_legacy(rz_p, rp_inv));
                            }
                        }

                        // Blend ov_n with pert_n (0x0d48..0x0d94).
                        float ox_b = fmad(fsub(ov_n.x, pert_n.x), ov_w, pert_n.x);
                        float oy_b = fmad(fsub(ov_n.y, pert_n.y), ov_w, pert_n.y);
                        float oz_b = fmad(fsub(ov_n.z, pert_n.z), ov_w, pert_n.z);
                        ov_n = normalize_yxz(ox_b, oy_b, oz_b);

                        uint new_flags = mat_flags | 0x1u;
                        if (frame_idx != 0x7ffu && 0.0196078438f < det_mask)
                        {
                            float uy = fmad(gb440.z, 2.0f, -1.0f);
                            float ux = fmad(gb440.y, 2.0f, -1.0f);
                            float p0 = cb840_f(80u);
                            float p1 = cb840_f(84u);
                            float p2 = cb840_f(88u);
                            float p_r = cb840_f(64u);
                            new_flags = mat_flags | 0x805u;

                            float mag = sqrt_(fmad(ux, ux, mul_legacy(uy, uy)));
                            float pw = exp2_(mul_legacy(p2, log2_(saturate(mul_legacy(p0, mag)))));
                            float wx = fmad(fb_vec.x, uy, mul_legacy(ft_vec.x, ux));
                            float wy = fmad(fb_vec.y, uy, mul_legacy(ft_vec.y, ux));
                            float wz = fmad(fb_vec.z, uy, mul_legacy(ft_vec.z, ux));
                            float winv = rsq_(fmad(wz, wz, fmad(wx, wx, mul_legacy(wy, wy))));

                            float dx_b = fmad(fneg(wx), winv, fneg(fn_base.x));
                            float dy_b = fmad(fneg(wy), winv, fneg(fn_base.y));
                            float dz_b = fmad(fneg(wz), winv, fneg(fn_base.z));
                            float bx_f = fmad(fneg(pw), mul_legacy(p1, dx_b), fmad(p1, dx_b, fn_base.x));
                            float by_f = fmad(fneg(pw), mul_legacy(p1, dy_b), fmad(p1, dy_b, fn_base.y));
                            float bz_f = fmad(fneg(pw), mul_legacy(p1, dz_b), fmad(p1, dz_b, fn_base.z));
                            v36_rough = p_r;

                            float binv = rsq_(fmad(bz_f, bz_f, fmad(bx_f, bx_f, mul_legacy(by_f, by_f))));
                            float nx_m = fmad(fmad(bx_f, binv, fneg(norm.x)), det_mask, norm.x);
                            float ny_m = fmad(fmad(by_f, binv, fneg(norm.y)), det_mask, norm.y);
                            float nz_m = fmad(fmad(bz_f, binv, fneg(norm.z)), det_mask, norm.z);
                            float ninv = rsq_(fmad(nz_m, nz_m, fmad(nx_m, nx_m, mul_legacy(ny_m, ny_m))));
                            norm = float3(mul_legacy(nx_m, ninv), mul_legacy(ny_m, ninv), mul_legacy(nz_m, ninv));
                        }
                        mat_flags = new_flags;
                        blend_w = ov_w;
                        v35_rough_bias = 0.0f;
                    }
                    v3_out = 0.0f;
                }
                else
                {
                    mat_flags |= 0x10u;
                    uint b_test = (uint(fmul(255.0f, gb740.x)) & 0x80u) | mask_bit;
                    if (b_test != 0u)
                        apply_ov = bfe_u32(uint(fmul(255.0f, gb560.x)), 6u, 1u);
                    if (mask_bit != 0u)
                    {
                        blend_w = ov_w;
                        float ox_b = fmad(ov_w, fsub(ov_n.x, norm.x), norm.x);
                        float oy_b = fmad(ov_w, fsub(ov_n.y, norm.y), norm.y);
                        float oz_b = fmad(ov_w, fsub(ov_n.z, norm.z), norm.z);
                        ov_n = normalize_yxz(ox_b, oy_b, oz_b);
                    }
                    v35_rough_bias = 0.0f;
                    v3_out = gb740.w;
                }

                if ((((mat_flags & 0x400u) | mask_bit) != 0u) && (apply_ov != 0u))
                {
                    float nx_f = fmad(blend_w, fsub(ov_n.x, norm.x), norm.x);
                    float ny_f = fmad(blend_w, fsub(ov_n.y, norm.y), norm.y);
                    float nz_f = fmad(blend_w, fsub(ov_n.z, norm.z), norm.z);
                    norm = normalize_yxz(nx_f, ny_f, nz_f);
                }
                v38_sub = v3_out;
            }
        }

        // ---- Shadow evaluation (0x0fe0..0x7d74 unified across Path A & Path B) ----
        uint stencil_lo = stencil_y & 7u;
        if (stencil_lo != 7u)
        {
            bool is_path_b = (mat_flags & 0x490u) != 0u;
            enter_shadow = is_path_b;
            if (!is_path_b)
            {
                float ndotl = fmad(fneg(norm.z), light_dir.z,
                    fmad(norm.x, fneg(light_dir.x), fneg(mul_legacy(light_dir.y, norm.y))));
                enter_shadow = (0.0f <= fadd(0.01f, ndotl));
            }

            if (enter_shadow)
            {
                out_v8 = 1.0f;
                post_flags |= 1u;
                COVER(0);
                if (is_path_b)
                    COVER(1);
                uint wave_slot = (is_path_b ? 4u : 0u) + (gi >> 6u);

                // Alternate depth for roughness == 0 && (mat_flags & 0x40) (0x1084..0x10fc).
                float z_eval = lin_z;
                if ((0.0f == v36_rough) && (((mat_flags >> 6u) & 1u) == 1u))
                {
                    float alt_d = tex(e_0_4a0).Load(pix_coord).x;
                    z_eval = mul_legacy(proj_a, rcp_(fsub(depth_denom_base, alt_d)));
                }

                uint cb120_280 = cb120_u(280u);
                bool flag_m78 = (((cb120_280 >> 1u) & 1u) == 1u);
                uint flag_s89 = cb120_280 & 2u;

                float3 cam_pos = float3(cb120_f(48u), cb120_f(52u), cb120_f(56u));
                float  s55_zbias = cb120_f(60u);

                float3 world_pos = float3(
                    fmad(z_eval, ray_x, cam_pos.x),
                    fmad(z_eval, ray_y, cam_pos.y),
                    fmad(z_eval, ray_z, cam_pos.z));

                // ---- Cloud / terrain macro shadow (0x1100..0x124c) ----
                if (!tile_no_cloud)
                {
                    COVER(11);
                    uint2 w_cl_p = raw_const(e_0_120, sh_0_120, 580u);
                    float cl_p0 = view_float(w_cl_p, 0u);
                    float cl_p1 = view_float(w_cl_p, 1u);
                    uint2 w_cl_m0 = cbv_at(e_1_e0, 528u);
                    uint2 w_cl_m1 = cbv_at(e_1_e0, 560u);

                    float cl_u = fadd(view_float(w_cl_m0, 3u),
                        fmad(view_float(w_cl_m0, 2u), world_pos.z,
                        fmad(view_float(w_cl_m0, 1u), world_pos.y,
                             mul_legacy(view_float(w_cl_m0, 0u), world_pos.x))));
                    float cl_v = fadd(view_float(w_cl_m0, 7u),
                        fmad(view_float(w_cl_m0, 6u), world_pos.z,
                        fmad(view_float(w_cl_m0, 5u), world_pos.y,
                             mul_legacy(view_float(w_cl_m0, 4u), world_pos.x))));
                    float cl_z = fadd(view_float(w_cl_m1, 3u),
                        fmad(view_float(w_cl_m1, 2u), world_pos.z,
                        fmad(view_float(w_cl_m1, 1u), world_pos.y,
                             mul_legacy(view_float(w_cl_m1, 0u), world_pos.x))));

                    float au = abs(fmad(cl_u, 2.0f, -1.0f));
                    float av = abs(fmad(cl_v, 2.0f, -1.0f));
                    float cs_x = 0.0f, cs_y = 0.0f, cs_z = 0.0f;
                    float edge_fade = 1.0f;
                    if (au <= 1.0f && av <= 1.0f)
                    {
                        float3 cl_s = tex(e_0_4e0).SampleLevel(samp_linear, float2(cl_u, cl_v), 1.0f).xyz;
                        cs_x = cl_s.x; cs_y = cl_s.y; cs_z = cl_s.z;
                        edge_fade = saturate(fmul(10.0f, fadd(-0.9f, vmax(au, av))));
                    }
                    float cl_d = vmin(cs_z, max_zero(fmad(cs_y, cl_z, fneg(cs_x))));
                    float cl_vis = saturate(fadd(exp2_(fmul(-1.442695f, cl_d)), cl_p1));
                    out_v8 = fmad(fsub(cl_p0, cl_vis), edge_fade, cl_vis);
                }

                // ---- Blue noise & per-entity shadow flags (0x1250..0x1390) ----
                uint pix_ix = uint(int(px_f));
                uint pix_iy = uint(int(py_f));
                float3 lpos = float3(
                    mul_legacy(z_eval, lray_x),
                    mul_legacy(z_eval, lray_y),
                    mul_legacy(z_eval, lray_z));

                bool has_sub_m0 = (0.0f < v38_sub);
                uint frame_id = view_dword(raw_const(e_0_140, sh_0_140, 1520u), 0u);
                float bn_raw = tex_array(e_0_5e0).Load(int4(uint3(pix_ix & 63u, pix_iy & 63u, 0u), 0)).x;
                float jitter = fract_(fmad(0.618034f, float(frame_id & 0x3fu), bn_raw));
                float turn = fsub(jitter, trunc_(jitter));
                float j_sin = misc_sin_turns(turn);
                float j_cos = misc_cos_turns(turn);

                bool use_z_metric = (view_dword(cbv_at(e_1_e0, 452u), 0u) != 0u);

                uint ent_f0 = 0u, ent_f1 = 0u;
                if (has_sub_m0 && (stencil_lo == 0u))
                {
                    uint e_idx = view_dword(raw_at(e_0_260, sh_0_260, v30_entity * STRIDE_0_260 + 12u), 0u) >> 16u;
                    uint e_w = view_dword(raw_at(e_0_60, sh_0_60, e_idx * STRIDE_0_60 + 24u), 0u);
                    ent_f0 = bfe_u32(e_w, 20u, 1u);
                    ent_f1 = ((e_w & 0x300000u) == 0x200000u) ? 1u : 0u;
                }
                bool has_ent_f0 = (ent_f0 != 0u);

                // ---- The fade of the half-resolution blend and the contact march, by distance
                //      (0x10d8..0x1104) ----
                float dist_fade = flag_m78 ? saturate(mul_legacy(0.1f, fadd(-75.0f, z_eval))) : 1.0f;
                if (flag_m78)
                    COVER(25);
                if ((dist_fade > 0.0f) && (dist_fade < 1.0f))
                    COVER(24);

                // ---- Cascade pick and the colored map's probe (0x1380..0x16c0) ----
                out_rgb = float3(1.0f, 1.0f, 1.0f);
                if (view_dword(cbv_at(e_1_e0, 60u), 0u) != 0u)
                {
                    // Slope-based receiver bias (0x139c..0x1408).
                    float ndotv = fmad(fneg(norm.z), ray_z,
                        fmad(norm.x, fneg(ray_x), fneg(mul_legacy(norm.y, ray_y))));
                    float s88_half_neg = mul_legacy(s88_slope, -0.5f);
                    float s88_half_pos = mul_legacy(s88_slope,  0.5f);
                    float cl_bias = med3_f32(mul_legacy(ndotv, v35_rough_bias), s88_half_neg, s88_half_pos);
                    float base_bias = (mat_id != 6u) ? fmul(vmin(abs(v35_rough_bias), s88_half_pos), 0.5f) : 0.0f;
                    float recv_bias = fmad(1.5f, abs(cl_bias), base_bias);

                    float p336_2 = view_float(cbv_at(e_1_e0, 336u), 2u);
                    float thr_base = fmad(fneg(s71), jitter, 0.5f);
                    float c0_thr = fmad(c_1_e0_80_4, fneg(p336_2), thr_base);
                    float c1_thr = fmad(c_1_e0_80_5, fneg(p336_2), thr_base);
                    float c2_thr = fmad(c_1_e0_80_6, fneg(p336_2), thr_base);
                    uint2 w_sc = cbv_at(e_1_e0, 144u);
                    uint2 w_of = cbv_at(e_1_e0, 208u);

                    // Cascade 0..3 projected coords and containment metrics (0x1450..0x160c).
                    float3 c0_p = float3(
                        fmad(view_float(w_sc, 0u), lpos.x, view_float(w_of, 0u)),
                        fmad(view_float(w_sc, 1u), lpos.y, view_float(w_of, 1u)),
                        fmad(view_float(w_sc, 2u), lpos.z, view_float(w_of, 2u)));
                    float c0_m = cascade_z_edge(c0_p.z, pmax(abs(c0_p.x), abs(c0_p.y)), use_z_metric);

                    uint cas_mask = 8u;
                    if (c0_m < c0_thr)
                    {
                        uint allow_c0 = 0xffffffffu;
                        if (view_dword(raw_const(e_0_140, sh_0_140, 1324u), 0u) != 0x3f800000u)
                        {
                            uint bit_idx = uint(target_w) * pix_iy + pix_ix;
                            uint word = view_dword(raw_at(e_0_220, sh_0_220, (bit_idx >> 5u) * STRIDE_0_220), 0u);
                            allow_c0 = ((word & (1u << (bit_idx & 31u))) != 0u) ? 0xffffffffu : 0u;
                        }
                        if (allow_c0 == 0xffffffffu)
                            cas_mask = 9u;
                    }

                    float3 c1_p = float3(
                        fmad(view_float(w_sc, 4u), lpos.x, view_float(w_of, 4u)),
                        fmad(view_float(w_sc, 5u), lpos.y, view_float(w_of, 5u)),
                        fmad(view_float(w_sc, 6u), lpos.z, view_float(w_of, 6u)));
                    float c1_m = cascade_z_edge(c1_p.z, pmax(abs(c1_p.x), abs(c1_p.y)), use_z_metric);
                    if (c1_m < c1_thr)
                        cas_mask |= 2u;

                    float3 c2_p = float3(
                        fmad(view_float(w_sc, 8u),  lpos.x, view_float(w_of, 8u)),
                        fmad(view_float(w_sc, 9u),  lpos.y, view_float(w_of, 9u)),
                        fmad(view_float(w_sc, 10u), lpos.z, view_float(w_of, 10u)));
                    float c2_m = cascade_z_edge(c2_p.z, pmax(abs(c2_p.x), abs(c2_p.y)), use_z_metric);
                    if (c2_m < c2_thr)
                        cas_mask |= 4u;

                    float3 c3_p = float3(
                        fmad(view_float(w_sc, 12u), lpos.x, view_float(w_of, 12u)),
                        fmad(view_float(w_sc, 13u), lpos.y, view_float(w_of, 13u)),
                        fmad(view_float(w_sc, 14u), lpos.z, view_float(w_of, 14u)));
                    float c3_m = cascade_z_edge(c3_p.z, pmax(abs(c3_p.x), abs(c3_p.y)), use_z_metric);

                    // Select active cascade and compute shadow-map UV/Z + depth bias (0x161c..0x17e8).
                    uint cas = firstbitlow(cas_mask);
                    bool is_c0 = (cas == 0u);
                    bool is_c1 = (cas == 1u);
                    bool is_c2 = (cas == 2u);
                    bool is_c3 = (cas == 3u);
                    float cas_f = float(int(cas));

                    float3 sel_p = c0_p;
                    if (is_c1) sel_p = c1_p;
                    if (is_c2) sel_p = c2_p;
                    if (is_c3) sel_p = c3_p;

                    float sm_u = fadd(0.5f, sel_p.x);
                    float sm_v = fmul(0.25f, fadd(fadd(0.5f, cas_f), sel_p.y));
                    float sm_z = sel_p.z;

                    // The probe: a lane that reads a color other than (1, 1, 1) gives its console wave
                    // the tint (0x1600..0x16c0).
                    float3 probe = tex(e_0_3e0).SampleLevel(samp_linear, float2(sm_u, sm_v), 0.0f).xyz;
                    if (!((probe.x == 1.0f) && (probe.y == 1.0f) && (probe.z == 1.0f)))
                        tint_flags[wave_slot] = 1u;

                    COVER(2);
                    COVER(15u + cas);
                    T.active = true;
                    T.wave_slot = wave_slot; T.cascade = cas; T.pix_x = pix_ix; T.pix_y = pix_iy; T.stencil_y = stencil_y;
                    T.entity_steep_bias = (ent_f1 != 0u);
                    T.sm_u = sm_u; T.sm_v = sm_v; T.sm_z = sm_z;
                    T.recv_bias = recv_bias; T.z_eval = z_eval; T.jitter = jitter; T.j_sin = j_sin; T.j_cos = j_cos;
                    T.cloud_vis = out_v8;
                    T.norm = norm; T.world_pos = world_pos;
                    T.c0_m = c0_m; T.c1_m = c1_m; T.c2_m = c2_m; T.c3_m = c3_m;
                }

                // Per-entity smoothstep modulation (0x27b0..0x27fc): the visibility has no cascade term.
                float ent_vis = 1.0f;
                if (has_ent_f0)
                {
                    COVER(23);
                    float ndl = fmad(light_dir.z, norm.z,
                        fmad(light_dir.x, norm.x, mul_legacy(light_dir.y, norm.y)));
                    float t_s = saturate(fmul(5.0f, ndl));
                    float t_ss = saturate(fmad(fneg(mul_legacy(t_s, t_s)), fadd(fmul(-2.0f, t_s), 3.0f), 1.0f));
                    ent_vis = t_ss;
                }

                out_v8 = (0.0001f < ent_vis) ? mul_legacy(ent_vis, out_v8) : ent_vis;

                // ---- Half-res bilateral shadow/AO blend & contact-shadow setup (0x26cc..0x3120) ----
                if (0.0001f < out_v8)
                {
                    float inv_fade = fsub(1.0f, dist_fade);
                    float vis_check = out_v8;

                    if (!tile_no_ao)
                    {
                        COVER(7);
                        float ao_base = flag_m78 ? 0.0f : inv_fade;
                        if (flag_s89 == 0u)
                        {
                            COVER(20);
                            uint2 w_jit = raw_const(e_0_140, sh_0_140, 1532u);
                            float jx_raw = fmul(0.333333343f, float(view_dword(w_jit, 0u) + px_u));
                            float jy_raw = fmul(0.333333343f, float(view_dword(w_jit, 1u) + py_u));
                            float jx_f = fract_(jx_raw);
                            float jx_s = (jx_raw >= fneg(jx_raw)) ? jx_f : fneg(jx_f);
                            float jy_f = fract_(jy_raw);
                            float jy_s = (jy_raw >= fneg(jy_raw)) ? jy_f : fneg(jy_f);
                            uint pat_idx = frame_id + uint(int(fmad(9.0f, jy_s, fmul(3.0f, jx_s))));
                            uint q9 = mul_hi_u32(0x38e38e39u, pat_idx) >> 1u;
                            uint rem9 = pat_idx - ((q9 << 3u) + q9);

                            float ang_v = asfloat(0x3f666666u);
                            if (rem9 != 0u)
                            {
                                uint nib = bfe_u32(0x18476352u, ((rem9 << 2u) + 0x1cu) & 0x1cu, 4u);
                                ang_v = fmul(0.1f, float(nib & 0xffu));
                            }
                            float half_ang = fmad(ang_v, 0.5f, fneg(trunc_(fmul(0.5f, ang_v))));
                            float sa = misc_sin_turns(half_ang);
                            float ca = misc_cos_turns(half_ang);

                            float pxf = float(px_u);
                            float pyf = float(py_u);
                            uint x_m = uint(fmad(-1.05f, ca, pxf)) >> 1u;
                            uint x_p = uint(fmad( 1.05f, ca, pxf)) >> 1u;
                            uint x_s = uint(fmad( 1.05f, sa, pxf)) >> 1u;
                            uint y_s = uint(fmad( 1.05f, sa, pyf)) >> 1u;
                            uint y_m = uint(fmad(-1.05f, sa, pyf)) >> 1u;
                            uint y_p = uint(fmad( 1.05f, ca, pyf)) >> 1u;

                            float hd0 = tex(e_0_6a0).Load(int3(uint2(x_m, y_s), 0)).x;
                            float hd1 = tex(e_0_6a0).Load(int3(uint2(x_s, y_p), 0)).x;
                            float hd2 = tex(e_0_6a0).Load(int3(uint2(x_p, y_m), 0)).x;
                            float hd3 = tex(e_0_6a0).Load(int3(uint2(x_m, y_m), 0)).x;

                            uint hs1 = asuint(tex(e_0_6e0).Load(int3(uint2(x_s, y_p), 0)).x);
                            uint hs0 = asuint(tex(e_0_6e0).Load(int3(uint2(x_m, y_s), 0)).x);
                            uint hs2 = asuint(tex(e_0_6e0).Load(int3(uint2(x_p, y_m), 0)).x);
                            uint hs3 = asuint(tex(e_0_6e0).Load(int3(uint2(x_m, y_m), 0)).x);
                            uint hsc = asuint(tex(e_0_6e0).Load(int3(uint2(px_u >> 1u, py_u >> 1u), 0)).x);

                            float z_a = abs(z_eval);
                            float w0 = (0.075f > abs(fmad(fneg(z_a), rcp_(abs(hd0)), 1.0f))) ? 1.0f : 0.0f;
                            float w1 = (0.075f > abs(fmad(fneg(z_a), rcp_(abs(hd1)), 1.0f))) ? 1.0f : 0.0f;
                            float w2 = (0.075f > abs(fmad(fneg(z_a), rcp_(abs(hd2)), 1.0f))) ? 1.0f : 0.0f;
                            float w3 = (0.075f > abs(fmad(fneg(z_a), rcp_(abs(hd3)), 1.0f))) ? 1.0f : 0.0f;

                            float s0_v = fmul(0.00392156886f, float(hs0 & 0xffu)); s0_v = mul_legacy(s0_v, s0_v);
                            float s1_v = fmul(0.00392156886f, float(hs1 & 0xffu)); s1_v = mul_legacy(s1_v, s1_v);
                            float s2_v = fmul(0.00392156886f, float(hs2 & 0xffu)); s2_v = mul_legacy(s2_v, s2_v);
                            float s3_v = fmul(0.00392156886f, float(hs3 & 0xffu)); s3_v = mul_legacy(s3_v, s3_v);
                            float sc_v = fmul(0.00392156886f, float(hsc & 0xffu)); sc_v = mul_legacy(sc_v, sc_v);

                            float w_sum = fadd(fadd(fadd(w0, w1), w2), w3);
                            float s_acc = fmad(s3_v, w3, fmad(s2_v, w2, fmad(s0_v, w0, mul_legacy(s1_v, w1))));

                            float flag_sum = fadd(
                                fadd(fadd(float(bfe_u32(hs0, 13u, 1u) & 0xffu), float(bfe_u32(hs1, 13u, 1u) & 0xffu)),
                                     float(bfe_u32(hs2, 13u, 1u) & 0xffu)),
                                float(bfe_u32(hs3, 13u, 1u) & 0xffu));
                            bool any_b13 = (((hsc >> 13u) & 1u) == 1u) || (0.0f < flag_sum);

                            float center_val = any_b13 ? 0.0f : sc_v;
                            float ao_val = (0.0f == w_sum) ? center_val : mul_legacy(s_acc, rcp_(w_sum));
                            ao_base = any_b13 ? ao_val : saturate(fadd(ao_val, ao_base));
                        }
                        else
                        {
                            uint hsc = asuint(tex(e_0_6e0).Load(pix_coord).x);
                            float sc_v = fmul(0.00392156886f, float(hsc & 0xffu));
                            ao_base = saturate(fmad(sc_v, sc_v, ao_base));
                        }
                        vis_check = mul_legacy(ao_base, out_v8);
                        out_v8 = vis_check;
                    }

                    // ---- Contact-shadow setup & march (0x2ab0..0x46b0) ----
                    bool do_contact = (0.0001f < out_v8) || (0.0001f < vis_check);
                    if (do_contact)
                    {
                        COVER(8);
                        float cs_fade = saturate(fadd(fmul(inv_fade, -2.0f), 1.0f));
                        bool st_b3 = (((stencil_y >> 3u) & 1u) == 1u);
                        bool st_lo1 = ((stencil_y & 3u) == 1u);
                        bool fade_zero = (0.0f == cs_fade);
                        bool cs_special = (st_lo1 || st_b3) && fade_zero;

                        float c96_0 = cb120_f(96u);
                        float c96_1 = cb120_f(100u);
                        float c96_2 = cb120_f(104u);
                        float c96_3 = cb120_f(108u);
                        bool step2x_m28 = (cb120_u(296u) != 0u);

                        float3 ray_orig = float3(
                            fmad(c96_3, mul_legacy(norm.x, lin_z), pos_vx),
                            fmad(c96_3, mul_legacy(norm.y, lin_z), pos_vy),
                            fmad(c96_3, mul_legacy(norm.z, lin_z), pos_vz));

                        float cs_v21, cs_v27, cs_v22, cs_v28;
                        if (cs_special)
                        {
                            COVER(21);
                            cs_v21 = cb120_f(184u);
                            cs_v27 = cb120_f(152u);
                            cs_v22 = cb120_f(248u);
                            cs_v28 = cb120_f(180u);
                        }
                        else
                        {
                            cs_v21 = fmad(cb120_f(116u), cs_fade, c96_1);
                            cs_v27 = fmad(cb120_f(120u), cs_fade, c96_2);
                            cs_v22 = fmad(cb120_f(244u), cs_fade, cb120_f(240u));
                            cs_v28 = fmad(cb120_f(112u), cs_fade, c96_0);
                        }

                        if (!fade_zero)
                        {
                            float d0 = cb120_f(256u);
                            float d1 = cb120_f(260u);
                            float t_d = saturate(mul_legacy(fsub(lin_z, d0), rcp_(fsub(d1, d0))));
                            t_d = mul_legacy(mul_legacy(t_d, t_d), fadd(fmul(-2.0f, t_d), 3.0f));
                            cs_v27 = fmad(fsub(cb120_f(272u), cs_v27), t_d, cs_v27);
                            cs_v28 = fmad(fsub(cb120_f(268u), cs_v28), t_d, cs_v28);
                            cs_v22 = fmad(t_d, fsub(cb120_f(264u), cs_v22), cs_v22);
                        }

                        float cs_v26_op = asfloat(0x3f666666u);
                        if (!st_b3)
                            cs_v26_op = cb120_f(276u);

                        bool do_geo_off = (((stencil_y >> 6u) & 1u) == 1u) || cs_special
                            || (has_sub_m0 && ((mat_flags & 0xc20u) == 0u) && (stencil_lo != 5u));
                        if (do_geo_off)
                        {
                            float gdot = fmad(geo_n.z, norm.z,
                                fmad(geo_n.x, norm.x, mul_legacy(geo_n.y, norm.y)));
                            float g2 = mul_legacy(gdot, gdot);
                            float off_k = mul_legacy(
                                saturate(fmad(fneg(g2), g2, 1.0f)),
                                fmad(0.005f, jitter, asfloat(0x3ba3d70au)));
                            ray_orig = float3(
                                fmad(off_k, geo_n.x, ray_orig.x),
                                fmad(off_k, geo_n.y, ray_orig.y),
                                fmad(off_k, geo_n.z, ray_orig.z));
                        }

                        float z_len = mul_legacy(vmax(lin_z, cs_special ? asfloat(0x3ecccccdu) : 2.5f), cs_v28);
                        float cs_v13_op = sqrt_(cs_v27);
                        uint  cs_flags_base = cb120_u(252u);
                        float ray_len;
                        uint  cs_flags;
                        if (fade_zero)
                        {
                            ray_len = vmin(cs_special ? asfloat(0x3e4ccccdu) : 8.0f, z_len);
                            cs_flags = cs_flags_base;
                        }
                        else
                        {
                            ray_len = fmad(fmad(z_len, fmad(0.65f, cs_fade, 1.0f), -8.0f), cs_fade, 8.0f);
                            cs_flags = (cs_fade > jitter) ? (cs_flags_base & 0xffffffefu) : cs_flags_base;
                        }

                        float ndotl_cs = fmad(light_dir.z, norm.z,
                            fmad(light_dir.x, norm.x, mul_legacy(light_dir.y, norm.y)));
                        float v10_fade = (-0.0f > ndotl_cs) ? 1.0f : 0.0f;
                        float v11_fade = asfloat(0x3c4ccccdu);
                        if (!cs_special && ((stencil_lo + 0xfffffffdu) > 1u))
                            v11_fade = cb120_f(156u);

                        // Project ray start and ray end into screen space (0x2f18..0x30a0).
                        float3 ray_end = float3(
                            fsub(ray_orig.x, mul_legacy(light_dir.x, ray_len)),
                            fsub(ray_orig.y, mul_legacy(light_dir.y, ray_len)),
                            fsub(ray_orig.z, mul_legacy(light_dir.z, ray_len)));

                        float step_scale = cs_special ? asfloat(0x3f933333u) : 1.25f;
                        float inv_steps = rcp_(cs_special ? 6.0f : 32.0f);
                        float step_mult = step2x_m28 ? 2.0f : 1.0f;
                        bool  cs_b2 = (((cs_flags >> 2u) & 1u) == 1u);
                        bool  cs_b9 = (((cs_flags >> 9u) & 1u) == 1u);

                        float clip_w = fadd(cb120_f(556u),
                            fmad(cb120_f(540u), ray_end.z,
                            fmad(cb120_f(524u),  ray_end.y,
                                 mul_legacy(cb120_f(508u), ray_end.x))));
                        float clip_y = fsub(fneg(cb120_f(548u)),
                            fmad(cb120_f(532u),  ray_end.z,
                            fmad(cb120_f(516u),  ray_end.y,
                                 mul_legacy(cb120_f(500u), ray_end.x))));
                        float clip_x = fadd(cb120_f(544u),
                            fmad(cb120_f(528u),  ray_end.z,
                            fmad(cb120_f(512u),  ray_end.y,
                                 mul_legacy(cb120_f(496u), ray_end.x))));
                        float clip_z = fadd(cb120_f(552u),
                            fmad(cb120_f(536u), ray_end.z,
                            fmad(cb120_f(520u),  ray_end.y,
                                 mul_legacy(cb120_f(504u), ray_end.x))));

                        float inv_cw = rcp_(clip_w);
                        float end_u = mul_legacy(fmul(fadd(clip_x, clip_w), 0.5f), inv_cw);
                        float end_v = mul_legacy(fmul(fadd(clip_y, clip_w), 0.5f), inv_cw);
                        float end_z = mul_legacy(clip_z, inv_cw);

                        float start_zw = fadd(cb100_f(412u),
                            fmad(cb100_f(396u), ray_orig.z,
                            fmad(cb100_f(380u), ray_orig.y,
                                 mul_legacy(cb100_f(364u), ray_orig.x))));
                        float start_zn = fadd(cb100_f(408u),
                            fmad(cb100_f(392u), ray_orig.z,
                            fmad(cb100_f(376u), ray_orig.y,
                                 mul_legacy(cb100_f(360u), ray_orig.x))));
                        float inv_szw = rcp_(start_zw);
                        float start_z = mul_legacy(start_zn, inv_szw);

                        float du_step = mul_legacy(fmad(fmul(fadd(clip_x, clip_w), 0.5f), inv_cw, fneg(uv_x)), inv_steps);
                        float dv_step = mul_legacy(fmad(fmul(fadd(clip_y, clip_w), 0.5f), inv_cw, fneg(uv_y)), inv_steps);
                        float dz_step = mul_legacy(fmad(inv_szw, fneg(start_zn), end_z), inv_steps);

                        float pix_dx = mul_legacy(target_w, du_step);
                        float pix_dy = mul_legacy(target_h, dv_step);
                        float pix_inv = rsq_(fmad(pix_dx, pix_dx, mul_legacy(pix_dy, pix_dy)));

                        float pos_u = fmad(mul_legacy(du_step, step_mult), pix_inv, uv_x);
                        float pos_v = fmad(mul_legacy(dv_step, step_mult), pix_inv, uv_y);
                        float pos_z = fmad(mul_legacy(dz_step, step_mult), pix_inv, start_z);

                        float thick_scale = 1.0f;
                        bool  use_rel_test = true;
                        if (cs_b9)
                        {
                            COVER(22);
                            float dz_end = fsub(end_z, pos_z);
                            thick_scale = vmax(abs(dz_end), fsub(pos_z, dz_end));
                            use_rel_test = false;
                        }

                        uint  heap_off = cb880_u(536u) << 5u;
                        float neg_rel_bias = cs_b2 ? cs_v22 : cs_v21;
                        float pos_opacity  = cs_b2 ? cs_v26_op : cs_v13_op;
                        bool  mode1 = ((cs_flags & 0x20u) != 0u);
                        bool  allow_pos_tail = (!mode1) && ((cs_flags & 0x10u) == 0u);

                        // The contact march before the barrier: steps 0..3, the same in both modes (0x31dc..0x34d8).
                        float step_u = du_step;
                        float step_v = dv_step;
                        float step_z = dz_step;
                        float step_t = inv_steps;
                        float acc = 1.0f;

                        [loop]
                        for (uint step = 0u; step < 4u; ++step)
                        {
                            if (step > 0u)
                            {
                                pos_u = fadd(pos_u, step_u);
                                pos_v = fadd(pos_v, step_v);
                                pos_z = fadd(pos_z, step_z);
                                step_u = mul_legacy(step_u, step_scale);
                                step_v = mul_legacy(step_v, step_scale);
                                step_z = mul_legacy(step_z, step_scale);
                                step_t = mul_legacy(step_t, step_scale);
                            }
                            float su = fmad(step_u, jitter, pos_u);
                            float sv = fmad(step_v, jitter, pos_v);
                            float sz = fmad(step_z, jitter, pos_z);
                            float samp = heap_tex(heap_off).SampleLevel(samp_depth, float2(su, sv), 0.0f).x;
                            float contrib = eval_contact_step(
                                samp, sz, step_t, thick_scale, s55_zbias,
                                cs_v13_op, pos_opacity, neg_rel_bias, cs_v21,
                                false, false, use_rel_test);
                            acc = (step == 0u) ? contrib : mul_legacy(acc, contrib);
                        }

                        // Mode 1 probe (0x3f70) + console-wave exchange mark into wave_flags[wave_slot].
                        if (mode1)
                        {
                            COVER(9);
                            float eu = fadd(pos_u, step_u);
                            float ev = fadd(pos_v, step_v);
                            float pu = fmad(fsub(end_u, eu), jitter, eu);
                            float pv = fmad(fsub(end_v, ev), jitter, ev);
                            float probe_d = tex(e_0_540).SampleLevel(samp_depth, float2(pu, pv), 0.0f).x;
                            if (0.0f > probe_d)
                                wave_flags[wave_slot] = 1u;
                        }

                        // Save state for post-barrier continuation (steps 4..11).
                        post_flags |= 2u
                            | (use_rel_test ? 4u : 0u)
                            | (mode1 ? 16u : 0u)
                            | (allow_pos_tail ? 32u : 0u)
                            | (wave_slot << 6u);
                        cs_acc = acc;
                        cs_pos_u = pos_u; cs_pos_v = pos_v; cs_pos_z = pos_z;
                        cs_step_u = step_u; cs_step_v = step_v; cs_step_z = step_z; cs_step_t = step_t;
                        cs_scale = step_scale; cs_jitter = jitter; cs_thick_scale = thick_scale;
                        cs_neg_op = cs_v13_op; cs_pos_op = pos_opacity;
                        cs_neg_bias = neg_rel_bias; cs_pos_bias = cs_v21;
                        cs_depth_v2 = lin_z; cs_v10_fade = v10_fade; cs_v11_fade = v11_fade;
                    }
                }
            }
        }
    }

    // The barrier: every lane's contact probe is in wave_flags[] and its colored-map probe in tint_flags[].
    GroupMemoryBarrierWithGroupSync();

    // ---- The see-through casters' tint, in the console waves that have one (0x16c4..0x27ac) ----
    if (T.active && (tint_flags[T.wave_slot] != 0u))
    {
        COVER(3);
        out_rgb = tint_filter(tint_prepare(T, light_dir));
    }

    // ---- The contact march's tail (steps 4..11) and its blend into the visibility ----
    if ((post_flags & 2u) != 0u)
    {
        float acc = cs_acc;
        bool mode1 = ((post_flags & 16u) != 0u);
        uint wave_slot = (post_flags >> 6u) & 7u;
        bool do_tail = !mode1 || (wave_flags[wave_slot] != 0u);
        if (do_tail)
        {
            COVER(10);
            float s55_zbias = cb120_f(60u);
            uint  heap_off = cb880_u(536u) << 5u;
            bool  use_rel_test = ((post_flags & 4u) != 0u);
            bool  allow_pos_tail = ((post_flags & 32u) != 0u);
            float pos_u = cs_pos_u, pos_v = cs_pos_v, pos_z = cs_pos_z;
            float step_u = cs_step_u, step_v = cs_step_v, step_z = cs_step_z, step_t = cs_step_t;

            [loop]
            for (uint step = 4u; step < 12u; ++step)
            {
                float su, sv, sz;
                if (!mode1 && (step == 11u))
                {
                    // The last step outside the probe mode (0x3c78..0x3ca8): the console takes the
                    // sample's place from the step before, as step + (scale * jitter) * step in one
                    // fused operation, added to the position. The same place as the other steps' form
                    // gives, rounded otherwise: a texel's edge can fall between the two.
                    float js = mul_legacy(cs_scale, cs_jitter);
                    su = fadd(fmad(js, step_u, step_u), pos_u);
                    sv = fadd(fmad(js, step_v, step_v), pos_v);
                    sz = fadd(fmad(js, step_z, step_z), pos_z);
                    step_t = mul_legacy(step_t, cs_scale);
                }
                else
                {
                    pos_u = fadd(pos_u, step_u);
                    pos_v = fadd(pos_v, step_v);
                    pos_z = fadd(pos_z, step_z);
                    if (mode1)
                    {
                        // The probe mode's tail scales by a plain multiply (0x40bc..0x4718).
                        step_u = fmul(cs_scale, step_u);
                        step_v = fmul(cs_scale, step_v);
                        step_z = fmul(cs_scale, step_z);
                        step_t = fmul(cs_scale, step_t);
                    }
                    else
                    {
                        step_u = mul_legacy(step_u, cs_scale);
                        step_v = mul_legacy(step_v, cs_scale);
                        step_z = mul_legacy(step_z, cs_scale);
                        step_t = mul_legacy(step_t, cs_scale);
                    }
                    su = fmad(step_u, cs_jitter, pos_u);
                    sv = fmad(step_v, cs_jitter, pos_v);
                    sz = fmad(step_z, cs_jitter, pos_z);
                }
                float samp = heap_tex(heap_off).SampleLevel(samp_depth, float2(su, sv), 0.0f).x;
                float contrib = eval_contact_step(
                    samp, sz, step_t, cs_thick_scale, s55_zbias,
                    cs_neg_op, cs_pos_op, cs_neg_bias, cs_pos_bias,
                    true, allow_pos_tail, use_rel_test);
                acc = mul_legacy(acc, contrib);
            }
        }

        float cs_k = fmad(fadd(-1.0f, acc), cs_v10_fade, 1.0f);
        float cs_d = saturate(mul_legacy(cs_v11_fade, cs_depth_v2));
        float cs_vis = saturate(fmad(fsub(acc, cs_k), cs_d, cs_k));
        out_v8 = mul_legacy(cs_vis, out_v8);
    }

    // Shadow ambient lift blend (0x46b4..0x46ec / 0x7d3c..0x7d74).
    if ((post_flags & 1u) != 0u)
    {
        float lift = cb120_f(88u);
        out_v8    = fmad(lift, fsub(1.0f, out_v8),    out_v8);
        out_rgb.x = fmad(lift, fsub(1.0f, out_rgb.x), out_rgb.x);
        out_rgb.y = fmad(lift, fsub(1.0f, out_rgb.y), out_rgb.y);
        out_rgb.z = fmad(lift, fsub(1.0f, out_rgb.z), out_rgb.z);
    }

    // Output stores (0x7ff8..0x8034). No tile is marked for the penumbra pass: the console's mark mask
    // is the constant 0 (0x800c).
    if (in_bounds)
    {
        float s_sqrt = sqrt_(out_v8);
        rwtex(e_0_7e0)[uint2(px, py)] = float4(s_sqrt, s_sqrt, s_sqrt, s_sqrt);
#ifdef MISC_COVERAGE
        rwtex(e_0_7c0)[uint2(px, py)] = asfloat(uint4(misc_cover, misc_cover, misc_cover, misc_cover));
#else
        rwtex(e_0_7c0)[uint2(px, py)] = float4(out_rgb.x, out_rgb.y, out_rgb.z, out_rgb.x);
#endif
    }
}

#endif
