// Shared parts of the native mesh shaders that replace translated console mesh programs:
// the tables' views, the console's arithmetic where it differs from HLSL's, the vertex
// stream formats, and the console's meshlet layout.
//
// A replacement must give the translation's values, so each helper here states which
// console operation it stands for and has two forms where there is a cheaper one:
//   MESH_EXACT_NORM = 1   normalized integers through the translation's integer rounding
//                   = 2   a division corrected by one fused step: the same float for every
//                         value (the test's `values` scene has them all)
//                   = 0   a plain division: NOT the same on an RTX 4080 SUPER (about half of
//                         all vertices differ in some attribute)
//   MESH_EXACT_F16  = 1   float to half through the translation's sum (round to nearest even)
//                   = 0   f32tof16: NOT the same on an RTX 4080 SUPER (it rounds toward zero)
//   MESH_LEGACY_MUL = 1   the console's "legacy" product: 0 when either factor is 0
//                   = 0   a plain product (differs only for 0 * infinity and 0 * NaN)
// The equality test (crates/larp-gpu/tests/mesh_replacement.rs) decides which forms a
// program may use on a card.
#ifndef LARP_MESH_COMMON_INCLUDED
#define LARP_MESH_COMMON_INCLUDED

#include "view_heap_layout.hlsli"

#ifndef MESH_EXACT_NORM
#define MESH_EXACT_NORM 1
#endif
#ifndef MESH_EXACT_F16
#define MESH_EXACT_F16 1
#endif
#ifndef MESH_LEGACY_MUL
#define MESH_LEGACY_MUL 1
#endif

// ---------------------------------------------------------------------------------------
// Bindings every translated program has: the lists of its tables' view slots, and the bytes
// each raw view begins before its title address.
ByteAddressBuffer t_tables : register(t252, space1);
ByteAddressBuffer t_shifts : register(t253, space1);

static const uint RAW_END = 2147483584u;   // the translation's bound on a raw byte offset

// A buffer of one of the title's tables, read as raw bytes.
struct RawView
{
    ByteAddressBuffer buf;
    uint base;      // added to every byte offset
};

// The view at byte `at` of the table whose user-data dword is `table`. A list dword with its
// top bit set names bytes of the title's graphics heap (the heap view), any other a view slot.
RawView table_view(uint table, uint at)
{
    uint entry = t_tables.Load(((table + at) >> 5) << 2);
    bool heap = (entry >> 31) != 0u;
    RawView v;
    v.buf = ResourceDescriptorHeap[heap ? HEAP_VIEW_SLOT : min(entry, NULL_SLOT)];
    v.base = heap ? ((entry << 4) | ((entry >> 26) & 12u)) : t_shifts.Load(min(entry, 2097151u) << 2);
    return v;
}

// The constants of a table's constant view at byte `at`: read from `base` on, unbounded (the
// translation reads them at offsets fixed in its code).
RawView table_constants(uint table, uint at)
{
    uint entry = t_tables.Load(((table + at) >> 5) << 2);
    bool heap = (entry >> 31) != 0u;
    RawView v;
    v.buf = ResourceDescriptorHeap[min(heap ? HEAP_VIEW_SLOT : entry, NULL_SLOT)];
    v.base = heap ? (entry << 4) : 0u;
    return v;
}

// Byte offset `at` of a view, as the translation bounds it.
uint raw_at(RawView v, uint at)
{
    uint sum = at + v.base;
    return min(sum < v.base ? at : sum, RAW_END);
}

uint  load1(RawView v, uint at) { return v.buf.Load(raw_at(v, at)); }
uint2 load2(RawView v, uint at) { return v.buf.Load2(raw_at(v, at)); }
uint3 load3(RawView v, uint at) { return v.buf.Load3(raw_at(v, at)); }
uint4 load4(RawView v, uint at) { return v.buf.Load4(raw_at(v, at)); }

// ---------------------------------------------------------------------------------------
// Console arithmetic.

// v_mul_legacy_f32: the product, 0 when either factor is 0 (also 0 * infinity).
float mul_legacy(float a, float b)
{
#if MESH_LEGACY_MUL
    return select(or(a == 0.0, b == 0.0), 0.0, a * b);
#else
    return a * b;
#endif
}
// v_mul_legacy_f32 by a constant that is not 0: -0 counts as 0.
float mul_legacy_k(float k, float x) { return (x + 0.0) * k; }

// v_cvt_f16_f32: the half nearest x (ties to even), in the low 16 bits; the bits above are
// not the caller's.
uint f16_of(float x)
{
#if MESH_EXACT_F16
    uint bits = asuint(x);
    uint mag = bits & 0x7fffffffu;
    uint clamped = min(mag, 0x477FF000u);                         // 65520 and more round to infinity
    uint exponent = max(clamped >> 23, 113u);                     // halves below 2^-14 are denormal
    precise float rounded = asfloat(clamped) + asfloat((exponent << 23) + 0x06800000u);
    uint finite = exponent * 0xFF800400u + asuint(rounded);
    uint nan = ((mag >> 13) | 512u) + 0x067E4400u;
    return select(mag > 0x7f800000u, nan, finite) + (((bits >> 16) & 0x8000u) + 0xF97E3C00u);
#else
    return f32tof16(x);
#endif
}

// A half as the float the pixel stage gets (the console exports halves; the host floats).
// (Only the low 16 bits: the card's conversion reads the bits above them too.)
float f16_value(uint half) { return f16tof32(half & 0xffffu); }
// x rounded to a half.
float as_f16(float x) { return f16_value(f16_of(x)); }

// v_sin_f32, v_cos_f32: the argument is in turns; exact zeros at the half and quarter turns.
float2 sin_cos_turns(float turns)
{
    float part = select(turns == 0.0, turns, turns - round(turns));
    float angle = part * 6.28318548;
    float2 sc = float2(sin(angle), cos(angle));
    float size = abs(part);
    return float2(select(size == 0.5, 0.0, sc.x), select(size == 0.25, 0.0, sc.y));
}

// ---------------------------------------------------------------------------------------
// Normalized integers. The console's conversions are exact (the nearest float to n / max);
// the translation makes them from a 32-bit fraction.

// t / 2^32 as the nearest float.
float fraction32(uint t)
{
    uint top = (asuint(float(t >> 8)) >> 23) - 142u;
    uint shift = select(t < 0x1000000u, 0u, top);
    uint mantissa = (t >> shift) + (((t << 1) >> shift) & 1u);
    return float(mantissa) * asfloat((shift + 95u) << 23);
}

// n / d as the nearest float, for 0 <= n <= d < 2^24: the product with the rounded reciprocal,
// then one correction from the exact remainder (a fused multiply-add). n / d is never close
// to the middle between two floats for the divisors used here (255, 1023, 32767: its binary
// digits repeat with period 8, 10 and 15), so the corrected value rounds to the same float
// as the exact quotient.
float quotient(float n, float d, float reciprocal)
{
    precise float q = n * reciprocal;
    precise float remainder = mad(-q, d, n);
    precise float corrected = mad(remainder, reciprocal, q);
    return corrected;
}

float unorm8(uint n)
{
#if MESH_EXACT_NORM == 1
    return fraction32(n * 0x01010101u);
#elif MESH_EXACT_NORM == 2
    return quotient(float(n), 255.0, 1.0 / 255.0);
#else
    return float(n) / 255.0;
#endif
}
float4 unorm8x4(uint word)
{
    return float4(unorm8(word & 255u), unorm8((word >> 8) & 255u), unorm8((word >> 16) & 255u), unorm8(word >> 24));
}

float unorm10(uint n)
{
#if MESH_EXACT_NORM == 1
    return select(n == 1023u, 1.0, fraction32(n * 4198404u + (n * 4u) / 1023u));
#elif MESH_EXACT_NORM == 2
    return quotient(float(n), 1023.0, 1.0 / 1023.0);
#else
    return float(n) / 1023.0;
#endif
}

// A signed 16-bit word (its low 16 bits) as [-1, 1]; -32768 is -1 too.
float snorm16(uint word)
{
    int n = int(word << 16) >> 16;
#if MESH_EXACT_NORM == 2
    float size_f = float(min(abs(n), 32767));
    float f2 = quotient(size_f, 32767.0, 1.0 / 32767.0);
    return asfloat(asuint(f2) | select(n < 0, 0x80000000u, 0u));
#elif MESH_EXACT_NORM == 1
    uint size = uint(select(n < 0, -n, n));
    float f = fraction32(size * 131076u + (size * 4u) / 32767u);
    f = asfloat(asuint(f) | select(n < 0, 0x80000000u, 0u));
    f = select(n >= 32767, 1.0, f);
    return select(n <= -32767, -1.0, f);
#else
    return max(float(n) / 32767.0, -1.0);
#endif
}

// ---------------------------------------------------------------------------------------
// Octahedral unit vectors: two coordinates in [-1, 1].
// The console sums the squares in two ways; `fused` is the one with fused sums and a legacy
// first product.
float3 oct_point(float x, float y)
{
    float z = (1.0 - abs(x)) - abs(y);
    float fold = saturate(-z);
    return float3(x + select(0.0 <= x, -fold, fold), y + select(0.0 <= y, -fold, fold), z);
}

// ---------------------------------------------------------------------------------------
// A vertex buffer's stream word: bits 0-3 the format, bits 5-8 the stride over 4, from bit 9
// the stream's byte offset over 4.
uint stream_at(uint word, uint vertex)
{
    return min(((word >> 3) & 60u) * vertex + ((word >> 7) & 0x1fffffcu), RAW_END);
}
uint stream_format(uint word) { return word & 15u; }

// ---------------------------------------------------------------------------------------
// The console's meshlets (one buffer): three header words, 16 bytes a meshlet, then the
// primitives (a dword each: three 7-bit corners) and the vertex lists (16-bit vertex numbers).
struct Meshlet
{
    uint vertices;      // 1 to 128
    uint primitives;    // 1 to 128
    uint first_primitive_at;    // byte of the first primitive
    uint vertex_list_at;        // byte of the first vertex number
    uint header;        // word 0 of the buffer
};

Meshlet meshlet_of(RawView meshlets, uint number)
{
    uint2 header = load2(meshlets, 0u);
    uint2 record = load2(meshlets, (number << 4) | 12u);
    uint table_end = ((header.x << 4) & 0x1ffff0u) | 12u;
    Meshlet m;
    m.header = header.x;
    m.vertices = (record.x & 127u) + 1u;
    m.primitives = ((record.x >> 7) & 127u) + 1u;
    m.first_primitive_at = ((((record.x << 1) & 0x10000u) | (record.y >> 16)) << 2) + table_end;
    m.vertex_list_at = ((((record.x << 2) & 0x10000u) | (record.y & 0xffffu)) << 1) + table_end + (header.y << 2);
    return m;
}

// The vertex buffer's number of the meshlet's vertex `lane`.
uint meshlet_vertex(RawView meshlets, Meshlet m, uint lane)
{
    uint at = (lane << 1) + m.vertex_list_at;
    uint word = load1(meshlets, at & 0x7ffffffcu);
    return select(((at >> 1) & 1u) == 1u, word >> 16, word & 0xffffu);
}

// The meshlet's primitive `lane`: its three corners, all 0 (no area) where it names a vertex
// the meshlet does not have.
uint3 meshlet_primitive(RawView meshlets, Meshlet m, uint lane)
{
    uint word = load1(meshlets, (lane << 2) + m.first_primitive_at);
    uint3 corners = uint3(word & 127u, (word >> 7) & 127u, (word >> 14) & 127u);
    return select(any(corners >= m.vertices), uint3(0u, 0u, 0u), corners);
}

#endif
