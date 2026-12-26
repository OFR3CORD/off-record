// The console's float operations whose results differ from HLSL's own, written as the
// translation writes them for this kind of card (`crates/larp-shader/src/emit/lower.rs`,
// the NVIDIA forms: `host_float_bits`), so that a replacement gives the translation's bits.
// The value a replacement returns must be `precise`: the translation's arithmetic carries
// no fast-math flags, and without it dxc folds `x + 0.0` and may reorder.
#ifndef LARP_CONSOLE_FLOAT_PIXEL_INCLUDED
#define LARP_CONSOLE_FLOAT_PIXEL_INCLUDED

// v_mul_legacy_f32: a product that is +0 when either factor is zero, whatever the other
// is (0 x infinity and 0 x NaN are 0, and -0 x 1 is +0).
float mul0(float a, float b)
{
    return select(or(a == 0.0, b == 0.0), 0.0, a * b);
}
float3 mul0(float3 a, float3 b)
{
    return float3(mul0(a.x, b.x), mul0(a.y, b.y), mul0(a.z, b.z));
}
float3 mul0(float a, float3 b)
{
    return float3(mul0(a, b.x), mul0(a, b.y), mul0(a, b.z));
}
float3 mul0(float3 a, float b)
{
    return float3(mul0(a.x, b), mul0(a.y, b), mul0(a.z, b));
}

// The same by a constant that is finite and not zero: only the sign of a zero is left to
// set right (`k` must be a literal that is finite, not zero).
float mul0k(float a, float k)
{
    return (a + 0.0) * k;
}

// v_med3_f32: the median of three; with a NaN among them, the least of the others.
bool is_nan_bits(float x)
{
    return (asuint(x) & 0x7fffffffu) > 0x7f800000u;
}
float med3(float a, float b, float c)
{
    float lo = min(a, b);
    float hi = max(a, b);
    float median = max(lo, min(hi, c));
    float least = min(lo, c);
    return select(or(or(is_nan_bits(a), is_nan_bits(b)), is_nan_bits(c)), least, median);
}
// The median with two literal bounds, `lo` below `hi`, not both zero: a clamp.
float med3k(float x, float lo, float hi)
{
    return min(max(x, lo), hi);
}

// 1.0 with x's sign where x is a number other than zero, else +0 (the console builds it with
// v_bfi_b32 and v_cmp_lg_f32).
float sign_or_zero(float x)
{
    uint signed_one = (asuint(x) & 0x80000000u) | 0x3f800000u;
    return asfloat(select(or(0.0 < x, 0.0 > x), signed_one, 0u));
}

#endif
