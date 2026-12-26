// 78002af174ef11fc, compute: CS_GenerateNormalConesFirstPass.
// For each tile of 8 x 8 pixels the cone its surfaces' normals lie in: their mean, and how far
// the farthest is from it (-1 none, 1 opposite; also 1 for a tile that must not be taken for one
// surface: with a pixel light goes through or that has a second direction, or with no surface).
//
// Why a source of our own: 64 threads a tile are two waves here, and the translation adds the
// halves' sums, least and counts through group memory, thirteen barriers for a tile. Here a group
// is 32 threads with two pixels each, one of the tile's upper half and one of its lower: one
// wave. The sums are made of the same halves in the same order, so they are the same to the bit.
// And of a pixel's material the console works out all flags, by 26 comparisons one in another, to
// use one: here three words say which materials have it.
//
// Interface (the translation's): b0 space0, [4] and [5] the tables. Of table 0:
//   +0x1240 .yzw the normal in two numbers of 12 bits, +0xda0 a second normal and in .w how much
//   the first counts beside it, +0x6c0 what a pixel is (7: no surface), +0x920 .w the material,
//   +0xbc0 .w its strength, +0x13c0 .w that of material 29;  table 1 +0x20 the cones
#include "view_heap_layout.hlsli"
#include "table_views.hlsli"

cbuffer UserData : register(b0, space0)
{
    uint4 ud[2];
};

// By material, a bit each: whose tiles are never one surface; whose are not with a strength over
// 0; the same of the strength's upper four bits; and of the strength in another picture.
static const uint ALWAYS = 0x00600000u;       // 21, 22
static const uint BY_STRENGTH = 0x101c18fcu;  // 2 to 7, 11, 12, 18, 19, 20, 28
static const uint BY_UPPER_BITS = 0x08000000u; // 27
static const uint BY_OTHER = 0x20000000u;     // 29

// Times, and nothing times anything is nothing.
float times(float a, float b)
{
    precise const float product = a * b;
    return (a == 0.0 || b == 0.0) ? 0.0 : product;
}

// v over its length.
float3 direction(float3 v)
{
    precise const float length_2 = mad(v.z, v.z, mad(v.x, v.x, v.y * v.y));
    const float over = rsqrt(length_2);
    return float3(times(v.x, over), times(v.y, over), times(v.z, over));
}

uint byte_of(float x)
{
    precise const float whole = x * 255.0;
    return uint(whole);
}

struct Pixel
{
    float3 normal; // 0 without a surface
    bool surface;
    bool apart; // its tile is not one surface
};

struct Pictures
{
    Texture2D<float4> normals;
    Texture2D<float4> second_normals;
    Texture2D<uint4> kinds;
    Texture2D<float4> materials;
    Texture2D<float4> strengths;
    Texture2D<float4> other_strengths;
};

float3 normal_at(Pictures from, int3 pixel)
{
    // On an octahedron, unfolded into a square.
    const float4 packed = from.normals.Load(pixel);
    const uint bits = byte_of(packed.y) | (byte_of(packed.z) << 8u) | (byte_of(packed.w) << 16u);
    precise const float2 square = mad(asfloat(0x3a000801u), float2(bits & 4095u, (bits >> 12u) & 4095u), -1.0);
    precise const float up = (1.0 - abs(square.x)) - abs(square.y);
    const float fold = saturate(-up);
    precise const float2 aside = select(square >= 0.0, (-fold).xx, fold.xx) + square;
    const float3 normal = direction(float3(aside.x, aside.y, up));

    const float4 second = from.second_normals.Load(pixel);
    precise const float missing = 1.0 - second.w;
    if (!(0.0 < missing))
    {
        return normal;
    }
    precise const float3 both = mad(normal, second.w, mad(second.xyz, 2.0, -1.0));
    return direction(both);
}

Pixel pixel_at(Pictures from, uint2 at)
{
    const int3 pixel = int3(at, 0);
    Pixel p;
    p.surface = (from.kinds.Load(pixel).x & 7u) != 7u;
    p.normal = 0.0;
    [branch] if (p.surface)
    {
        p.normal = normal_at(from, pixel);
    }
    const uint material = 1u << (byte_of(from.materials.Load(pixel).w) & 31u);
    p.apart = (material & ALWAYS) != 0u;
    [branch] if ((material & (BY_STRENGTH | BY_UPPER_BITS)) != 0u)
    {
        const float strength = from.strengths.Load(pixel).w;
        p.apart = (material & BY_STRENGTH) != 0u ? 0.0 < strength : byte_of(strength) > 15u;
    }
    [branch] if ((material & BY_OTHER) != 0u)
    {
        p.apart = 0.0 < from.other_strengths.Load(pixel).w;
    }
    return p;
}

// How far the pixel's normal is along `mean`; 1 without a surface.
float along(Pixel p, float3 mean)
{
    precise const float together = mad(p.normal.z, mean.z, mad(p.normal.x, mean.x, times(p.normal.y, mean.y)));
    return p.surface ? together : 1.0;
}

[WaveSize(32)]
[numthreads(32, 1, 1)]
void main(uint3 group : SV_GroupID, uint thread : SV_GroupIndex)
{
    const uint table_0 = ud[1].x;
    const uint table_1 = ud[1].y;
    Pictures from;
    from.normals = ResourceDescriptorHeap[table_slot(table_0, 0x1240u)];
    from.second_normals = ResourceDescriptorHeap[table_slot(table_0, 0xda0u)];
    from.kinds = ResourceDescriptorHeap[table_slot(table_0, 0x6c0u)];
    from.materials = ResourceDescriptorHeap[table_slot(table_0, 0x920u)];
    from.strengths = ResourceDescriptorHeap[table_slot(table_0, 0xbc0u)];
    from.other_strengths = ResourceDescriptorHeap[table_slot(table_0, 0x13c0u)];

    const uint2 pixel = group.xy * 8u + uint2(thread & 7u, thread >> 3u);
    const Pixel upper = pixel_at(from, pixel);
    const Pixel lower = pixel_at(from, pixel + uint2(0u, 4u));

    precise const float3 sum = WaveActiveSum(upper.normal) + WaveActiveSum(lower.normal);
    const float3 mean = direction(sum);
    const float least = min(WaveActiveMin(along(upper, mean)), WaveActiveMin(along(lower, mean)));
    const bool surface = WaveActiveAnyTrue(upper.surface || lower.surface);
    const bool apart = WaveActiveAnyTrue(upper.apart || lower.apart);
    if (WaveIsFirstLane())
    {
        const bool nowhere = all(sum == 0.0);
        float angle = 1.0;
        if (!apart && !nowhere)
        {
            // The angle by a formula, over half a turn, from -1 to 1.
            precise const float side = sqrt(1.0 - abs(least));
            precise const float bend = mad(abs(least), mad(abs(least), mad(abs(least), asfloat(0xbc996e30u), asfloat(0x3d981627u)),
                                                           asfloat(0xbe593484u)), asfloat(0x3fc90da4u));
            precise const float turned = least >= 0.0 ? side * bend : mad(-side, bend, asfloat(0x40490fdbu));
            precise const float share = (asfloat(0x3ea2f983u) * turned) * 2.0;
            precise const float from_minus_one = share - 1.0;
            angle = from_minus_one;
        }
        RWTexture2D<float4> cones = ResourceDescriptorHeap[table_slot(table_1, 0x20u)];
        cones[group.xy] = float4(surface && !nowhere ? mean : 0.0, angle);
    }
}
