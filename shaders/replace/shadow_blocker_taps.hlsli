// The twelve taps of the tiled shadow programs' blocker search (CS_ShadowRenderTiledCascades and its
// see-through variant: 191ecaed66eea3b1 0x1db8..0x2310 and 0x5440..0x5998; ab5455fc6abb804f 0x1ddc,
// 0x26c0, 0x6398, 0x6c7c), a spiral turned by the pixel's jitter angle. Data only: the including file
// brings its own float functions.
//
// A tap's offset is a turn of (cos, sin) by the jitter's (sx, sy) and (tx, ty), two products a
// coordinate. The console rounds ONE of the two (v_mul_legacy_f32 by `rounded`) and fuses the other into
// the sum (v_fma_f32 / v_fmac_f32 by `fused_x`, `fused_y`), and which of the two it rounds changes from
// tap to tap, with the literals a hair apart (0x3f3504f1 beside 0x3f3504f5). So, with
//   sx = scale_u * (radius * sin), sy = scale_u * (radius * cos), tx = (radius * sin) * scale_v,
//   ty = (radius * cos) * scale_v:
//   rx = mul_legacy(rounded, swap ? sy : sx);     ry = mul_legacy(rounded, swap ? tx : ty);
//   dx = fma(fused_x, swap ? sx : sy, neg_x ? -rx : rx);
//   dy = fma(fused_y, swap ? ty : tx, neg_y ? -ry : ry);
//   uv = (fma(r, dx, u), fma(r, dy, v));  the tap hits when fma(-r, depth_scale, z) > the map's depth,
//   and then weighs w.
// A source that always fuses the same product lands six of the twelve taps (those with swap) one
// rounding off the console's place.
#ifndef LARP_SHADOW_BLOCKER_TAPS_INCLUDED
#define LARP_SHADOW_BLOCKER_TAPS_INCLUDED

struct BlockerTap
{
    float fused_x, fused_y, rounded;
    bool  swap, neg_x, neg_y;
    float r, w;
};
#define LARP_TAP(fx, fy, b, swap, nx, ny, r, w) { asfloat(fx), asfloat(fy), asfloat(b), swap, nx, ny, asfloat(r), asfloat(w) }
static const BlockerTap BLOCKER_TAPS[12] = {
    LARP_TAP(0x3e8483efu, 0x3e8483efu, 0x3f7746eau, false, true,  false, 0x3d3504f3u, 0x3f74afb1u),
    LARP_TAP(0x3f3504f5u, 0xbf3504f5u, 0x3f3504f1u, true,  true,  true,  0x3dc2beedu, 0x3f67a822u),
    LARP_TAP(0x3f7746eau, 0x3f7746eau, 0x3e8483f2u, false, true,  false, 0x3e214c66u, 0x3f57ace6u),
    LARP_TAP(0xbe8483fbu, 0x3e8483fbu, 0x3f7746e8u, true,  true,  true,  0x3e6b26a9u, 0x3f453656u),
    LARP_TAP(0x3f3504f4u, 0x3f3504f4u, 0x3f3504f3u, false, false, true,  0x3e9edebeu, 0x3f3090a1u),
    LARP_TAP(0xbf7746e8u, 0x3f7746e8u, 0x3e8483fdu, true,  true,  true,  0x3ecc1ca0u, 0x3f19f1b0u),
    LARP_TAP(0x3f7746f2u, 0xbf7746f2u, 0x3e8483b2u, true,  true,  true,  0x3efcfb72u, 0x3f018247u),
    LARP_TAP(0x3f3504efu, 0x3f3504efu, 0x3f3504f8u, false, true,  false, 0x3f189d5fu, 0x3ecec542u),
    LARP_TAP(0x3e848408u, 0xbe848408u, 0x3f7746e7u, true,  true,  true,  0x3f3452f1u, 0x3e975a1eu),
    LARP_TAP(0x3f7746f8u, 0x3f7746f8u, 0x3e848388u, false, false, true,  0x3f518867u, 0x3e39de64u),
    LARP_TAP(0xbf3504e0u, 0x3f3504e0u, 0x3f350507u, true,  true,  true,  0x3f702af7u, 0x3d7d5090u),
    LARP_TAP(0x3e8483f4u, 0x3e8483f4u, 0x3f7746e9u, false, false, true,  0x3f88152fu, 0xbd8152f0u),
};
#undef LARP_TAP

#endif
