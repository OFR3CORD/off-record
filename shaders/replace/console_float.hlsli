#ifndef LARP_CONSOLE_FLOAT_INCLUDED
#define LARP_CONSOLE_FLOAT_INCLUDED

// The console's float operations as the translation makes them on the host, one function an
// instruction, for replacements that must give the translation's bits. Every result is `precise`: the
// compiler may not reorder, fuse or split what the console code spells out.
//
// The definitions are those of 191ecaed66eea3b1.compute.hlsl (the rewrite by jstBRA, upstream larp
// 9e7b1c3c, #5603, GPL-3.0-or-later), moved here to be shared.

float fadd(float a, float b) { precise float r = a + b; return r; }        // v_add_f32
float fsub(float a, float b) { precise float r = a - b; return r; }        // v_sub_f32
float fmul(float a, float b) { precise float r = a * b; return r; }        // v_mul_f32
// v_fma_f32, v_fmac_f32 (a * b + c, one rounding where the host fuses, as the translation's FMad).
float fmad(float a, float b, float c) { precise float r = mad(a, b, c); return r; }
// v_mul_legacy_f32: a product with a zero operand is +0, whatever the other operand.
float mul_legacy(float a, float b) { precise float p = a * b; return (a == 0.0f || b == 0.0f) ? 0.0f : p; }
// v_rcp_f32, as the translation: a division.
float rcp_(float a) { precise float r = 1.0f / a; return r; }

// v_mul_legacy_f32 by a literal: the translation needs no compares for it. With k > 0 it is (x + 0) * k:
// the sum makes a -0 the +0 the legacy rule asks for and changes no other value. With a literal -k it is
// (0 - x) * k: the difference is +0 for either zero and -x otherwise. Pass k > 0, finite, to both.
float mul_legacy_k(float x, float k) { precise float z = x + 0.0f; precise float r = z * k; return r; }
float mul_legacy_minus_k(float x, float k) { precise float z = 0.0f - x; precise float r = z * k; return r; }
// v_mac_f32: a * b + acc with the product rounded first (not fused).
float mac_(float acc, float a, float b) { precise float p = a * b; precise float r = p + acc; return r; }

// v_rsq_f32, v_sqrt_f32, v_trunc_f32, v_exp_f32 (2 to the x): the host's own operations, as the translation.
float rsq_(float a) { precise float r = rsqrt(a); return r; }
float sqrt_(float a) { precise float r = sqrt(a); return r; }
float trunc_(float a) { precise float r = trunc(a); return r; }
float exp2_(float a) { precise float r = exp2(a); return r; }
// v_max3_f32 as the translation writes it on NVIDIA: two plain maxima.
float max3_(float a, float b, float c) { precise float ab = max(a, b); precise float r = max(ab, c); return r; }
// v_min3_f32 as the translation writes it on NVIDIA: two plain minima.
float min3_(float a, float b, float c) { precise float ab = min(a, b); precise float r = min(ab, c); return r; }
// v_floor_f32: the host's own.
float floor_(float a) { precise float r = floor(a); return r; }
// v_fract_f32: x - floor(x), held below 1 (the console never gives 1; the host's can).
float fract_(float a) { precise float f = frac(a); return f >= 1.0f ? asfloat(0x3f7fffffu) : f; }

// v_rcp_f32 where the translation finds a rounding to a whole number soon after it (`rcp_quantized`,
// crates/larp-shader/src/emit/lower.rs): the host's quotient 1 / a moved to the reciprocal rounded to
// nearest, as the console's is (`rcp_rounded` there, the same steps). With a = ma * 2^i and the quotient
// q = mq * 2^j (24-bit mantissas), the low 32 bits of ma * mq, taken as signed, are the product's distance
// from a power of two; over ma that is how many last places q is off. q steps back by that, rounded, and
// one check takes the last step. An `a` that is zero, a denormal, infinite, a NaN or of the four highest
// exponents keeps the quotient.
float rcp_rounded(float a)
{
    precise float quotient = 1.0f / a;
    uint ab = asuint(a);
    uint q = asuint(quotient);
    uint ma = (ab & 0x7fffffu) | 0x800000u;
    bool normal = (((ab >> 23u) & 255u) - 1u) <= 250u;
    uint mq = (q & 0x7fffffu) | 0x800000u;
    int distance = int(ma * mq);
    // 1 / ma = |q| * 2^(a's exponent) * 2^-23
    precise float inv_ma = asfloat(q & 0x7fffffffu) * asfloat(ab & 0x7f800000u);
    precise float inv_ma_ulp = inv_ma * asfloat(0x34000000u);
    precise float off = float(distance) * inv_ma_ulp;
    precise float off_whole = round(off);
    uint stepped = q - uint(int(off_whole));
    mq = (stepped & 0x7fffffu) | 0x800000u;
    int twice = int((ma * mq) << 1u);
    stepped -= (twice > int(ma)) ? 1u : 0u;
    stepped += (twice < -int(ma)) ? 1u : 0u;
    return asfloat(normal ? stepped : q);
}

// A negated operand (the console flips the sign bit; the translation subtracts from -0).
float fneg(float a) { precise float r = -0.0f - a; return r; }
// An operation's `clamp`: the result held to 0..1, a NaN to 0.
float clamp01(float a) { precise float r = saturate(a); return r; }

// v_max_f32, v_min_f32: of two zeros the one the console picks (+0 for max, -0 for min).
float vmax(float a, float b)
{
    precise float r = max(a, b);
    uint ia = asuint(a), ib = asuint(b);
    return ((ia | ib) & 0x7fffffffu) == 0u ? asfloat(ia & ib) : r;
}

float vmin(float a, float b)
{
    precise float r = min(a, b);
    uint ia = asuint(a), ib = asuint(b);
    return ((ia | ib) & 0x7fffffffu) == 0u ? asfloat(ia | ib) : r;
}

bool is_nan(float x) { return (asuint(x) & 0x7fffffffu) > 0x7f800000u; }
// v_cmp_class_f32 with the classes 0x1f8: neither a NaN nor an infinity.
bool is_finite(float x) { return (asuint(x) & 0x7f800000u) != 0x7f800000u; }

// v_med3_f32: the median; with a NaN among the operands, the least of them.
float med3_f32(float a, float b, float c)
{
    precise float lo = min(a, b);
    precise float hi = max(a, b);
    precise float median = max(lo, min(hi, c));
    precise float least = min(lo, c);
    return (is_nan(a) || is_nan(b) || is_nan(c)) ? least : median;
}

// v_mul_legacy_f32 where the translation knows the second factor is not zero (a literal, or a value its
// ranges give): the zero test of the first folded into `+ 0` (a -0 becomes +0 before the product; an
// infinity or a NaN goes through).
float mul_legacy_by(float a, float nonzero) { precise float z = a + 0.0f; precise float r = z * nonzero; return r; }
// The same with the literal's sign moved to the variable, as the translation writes some negative literals:
// (0 - a) * k for a * -k.
float mul_legacy_neg_by(float a, float k) { precise float z = 0.0f - a; precise float r = z * k; return r; }
// v_mul_legacy_f32 where only the first factor can be zero.
float mul_legacy_left(float a, float b) { precise float p = a * b; return select(a == 0.0f, 0.0f, p); }
// v_mul_legacy_f32 and v_med3_f32 as straight selects, the translation's form. HLSL 2021's `||` and `?:`
// (in mul_legacy and med3_f32 above) short-circuit, and where such products nest dxc threads them into
// jumps: the same bits, other code.
float mul_legacy_flat(float a, float b) { precise float p = a * b; return select(or(a == 0.0f, b == 0.0f), 0.0f, p); }
float med3_flat(float a, float b, float c)
{
    precise float lo = min(a, b);
    precise float hi = max(a, b);
    precise float median = max(lo, min(hi, c));
    precise float least = min(lo, c);
    return select(or(or(is_nan(a), is_nan(b)), is_nan(c)), least, median);
}
// v_max_f32, v_min_f32 as the translation makes them on NVIDIA: the host's own, operands in this order.
float hmax(float a, float b) { precise float r = max(a, b); return r; }
float hmin(float a, float b) { precise float r = min(a, b); return r; }
// v_rndne_f32: to the nearest whole number, ties to even.
float rndne_(float a) { precise float r = round(a); return r; }
// An operation's `mul:2` output modifier: the result doubled.
float twice(float a) { precise float r = a * 2.0f; return r; }
// v_exp_f32 and v_log_f32: the console's are base 2, as DXIL's Exp and Log.
float log2_(float a) { precise float r = log2(a); return r; }
// v_med3_f32 with the literal bounds lo <= hi: the translation's clamp, max then min (a NaN gives lo).
float clamp_lit(float a, float lo, float hi) { precise float r = min(max(a, lo), hi); return r; }

// v_rcp_f32 where the translation finds a rounding to a whole number soon after it (`rcp_quantized`,
// `rcp_rounded` in lower.rs): the host's quotient 1 / a moved to the correctly rounded reciprocal, in
// integers. With a = ma 2^i and r = mr 2^j (24-bit mantissas) the low 32 bits of ma mr, signed, are the
// product's distance d from a power of two; d / ma estimates the ULPs r is off, r steps back by that,
// and one check takes the last step. An `a` outside the exponents 1..251 keeps the quotient.

// ---------------------------------------------------------------------------------------------------
// Half floats. The console's 16-bit operations are made in 32 bits by the translation: each half widened
// (f16tof32), the operation, and the result narrowed to the nearest half, ties to even, on the bits.

// The half nearest to f, as its bits: the translation's own operations (`f16_bits_rne`, `lower.rs`). The
// magnitude, held below the halves' overflow, is added to a power of two 2^13 above its own (not below the
// least normal half's), so that the float sum rounds it at the half's last bit, ties to even; the sum's
// bits less that power's are the half. f32 denormals give zero, an overflow infinity, a NaN keeps the top of
// its payload, quieted.
uint f16_bits(float f)
{
    uint x = asuint(f);
    uint a = x & 0x7fffffffu;
    uint held = min(a, 0x477ff000u);
    uint n = max(held >> 23u, 113u);
    precise float rounded = asfloat(held) + asfloat((n << 23u) + (13u << 23u));
    uint h = n * 0xff800400u + asuint(rounded);                 // n * (2^10 - 2^23)
    uint nan = ((a >> 13u) | 0x200u) + (0x0681c400u - 0x38000u); // 0x0681c400 = 13 << 23 | 113 << 10
    h = (a > 0x7f800000u) ? nan : h;
    return h + ((x >> 16u) & 0x8000u) - 0x0681c400u;
}

// f rounded to the nearest half, as a float: a half-float result, narrowed and widened again as the next
// operation reads it.
float half_rounded(float f) { return f16tof32(f16_bits(f)); }

// v_med3_i32.
int med3_i32(int a, int b, int c) { return max(min(a, b), min(max(a, b), c)); }
// v_sin_f32, v_cos_f32: of a number of turns (the console's take two pi times their operand). The
// translation's steps: the part of the turn nearest zero (a zero stays as it is), the host's function of
// two pi times that, and an exact 0 at the half turn (sine) and at the quarter turn (cosine).
float sin_of_turns(float x)
{
    precise float whole = round(x);
    precise float nearest = x - whole;
    const float part = select(x == 0.0f, x, nearest);
    precise float angle = part * 6.283185482025146484375f;
    precise float r = sin(angle);
    return select(abs(part) == 0.5f, 0.0f, r);
}
float cos_of_turns(float x)
{
    precise float whole = round(x);
    precise float nearest = x - whole;
    const float part = select(x == 0.0f, x, nearest);
    precise float angle = part * 6.283185482025146484375f;
    precise float r = cos(angle);
    return select(abs(part) == 0.25f, 0.0f, r);
}

// v_cos_f32, v_sin_f32: the angle is in turns. As the translation makes them: the turns less the nearest
// whole number (a zero stays the zero it is), times 2 pi, the host's cosine or sine; and the zeros the
// console gives exactly: a quarter turn's cosine, a half turn's sine.
float turn_part(float turns) { precise float whole = round(turns); precise float part = turns - whole; return turns == 0.0f ? turns : part; }
float cos_turns(float turns)
{
    float part = turn_part(turns);
    precise float angle = part * asfloat(0x40c90fdbu);
    precise float c = cos(angle);
    return abs(part) == 0.25f ? 0.0f : c;
}
float sin_turns(float turns)
{
    float part = turn_part(turns);
    precise float angle = part * asfloat(0x40c90fdbu);
    precise float s = sin(angle);
    return abs(part) == 0.5f ? 0.0f : s;
}

#endif
