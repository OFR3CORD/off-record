// 577248728544d74b, compute: CS_ApplyCombinedDeferred.
// Lays the fog over the lit picture: takes the scattered light and the transmittance from
// their textures of about a third of the picture's size, by four jittered taps of those whose
// depth fits the pixel's, else by the texels around, else from the fog volumes by depth.
//
// Why a source of our own:
// - The console program holds the whole of this twice, for pixels outside and inside the tile
//   mask, and a wave with both kinds runs both. Here it is there once.
// - Its samples take their mip from the differences between neighbouring lanes, which the
//   translation has to fetch by 145 lane reads for 43 samples with gradients. The sampler is a
//   point one and the three textures have one mip (644 x 360 for a picture of 1712 x 960, in
//   three captured frames), so that the mip is 0 whatever the differences.
//
// The arithmetic is the console's, step by step (`precise`).
//
// Interface (the translation's): b0 space0, [4] and [5] the tables; s0 linear, s1 point.
#include "view_heap_layout.hlsli"
#include "table_views.hlsli"
#include "table_constants.hlsli"

cbuffer UserData : register(b0, space0)
{
    uint4 ud[2];
};

SamplerState linear_clamp : register(s0, space0);
SamplerState point_clamp : register(s1, space0);

LARP_DIRECT_VIEW(128, 0, 101, 2960); // table 0 + 0xca0: the fog's constants
LARP_DIRECT_VIEW(129, 1, 7, 204); // table 1 + 0xe0

// A constant or structured buffer to read by byte offset.
struct Bytes
{
    ByteAddressBuffer view;
    uint base;

    float  f1(uint at) { return asfloat(view.Load(raw_at(base, at))); }
    float2 f2(uint at) { return asfloat(view.Load2(raw_at(base, at))); }
    float3 f3(uint at) { return asfloat(view.Load3(raw_at(base, at))); }
    float4 f4(uint at) { return asfloat(view.Load4(raw_at(base, at))); }
    uint   u1(uint at) { return view.Load(raw_at(base, at)); }
    uint2  u2(uint at) { return view.Load2(raw_at(base, at)); }
};

Bytes table_bytes(uint table, uint at)
{
    const uint word = table_word(table, at);
    Bytes b;
    b.view = ResourceDescriptorHeap[raw_view_slot(word)];
    b.base = raw_view_base(word);
    return b;
}

// A constant view of a table (it begins where its place says, or with a view of its own).
Bytes table_constants(uint table, uint at)
{
    const uint word = table_word(table, at);
    Bytes b;
    b.view = ResourceDescriptorHeap[constants_slot(word)];
    b.base = constants_base(word);
    return b;
}

Bytes fog_constants(uint table_0)
{
#ifdef LARP_DIRECT_CONSTANTS
    Bytes b;
    b.view = larp_direct_128;
    b.base = 0u;
    return b;
#else
    return table_constants(table_0, 0xca0u);
#endif
}

Bytes planet_constants(uint table_1)
{
#ifdef LARP_DIRECT_CONSTANTS
    Bytes b;
    b.view = larp_direct_129;
    b.base = 0u;
    return b;
#else
    return table_constants(table_1, 0xe0u);
#endif
}

static const float LEAST_DEPTH = 1e-5;
static const float DEPTH_FITS_WITHIN = 0.25; // of the tap's own depth
static const float GOLDEN_RATIO = 0.618034;
// The texels around, in the order the console tries them.
static const float2 AROUND[9] = {
    float2(-1, 1), float2(1, 1), float2(1, -1), float2(-1, -1), float2(-1, 0), float2(0, 1), float2(1, 0), float2(0, -1), float2(0, 0),
};

// (Whether a tap that does not fit is skipped or left out of the sum: the card decides.)
#ifndef FOG_TAP_BRANCH
#define FOG_TAP_BRANCH [branch]
#endif

struct Fog
{
    float3 scattered;
    float3 transmitted;
};

// The three textures the fog is upsampled from.
struct HalfSize
{
    Texture2D<float4> scattered;
    Texture2D<float4> transmitted; // alpha: how much neighbours differ
    Texture2D<float4> depth;       // in metres

    float depth_at(float2 uv) { return depth.SampleLevel(point_clamp, uv, 0.0).x; }
    float3 scattered_at(float2 uv) { return scattered.SampleLevel(point_clamp, uv, 0.0).xyz; }
    float3 transmitted_at(float2 uv) { return transmitted.SampleLevel(point_clamp, uv, 0.0).xyz; }
};

// Where the taps lie around the pixel: a blue noise of this pixel and frame, spread wider by
// depth and narrower where the fog changes from texel to texel.
float2 jitter(uint table_0, Bytes fog, HalfSize half_size, uint2 pixel, float2 uv, float depth, uint frame)
{
    Texture2DArray<float4> noise = ResourceDescriptorHeap[table_slot(table_0, 0x960u)];
    const uint2 at = pixel & 63u;
    precise const float2 turned = float2(mad(GOLDEN_RATIO, float(frame & 15u), noise.Load(int4(at.xy, 0, 0)).x),
                                         mad(GOLDEN_RATIO, float(frame & 15u), noise.Load(int4(at.yx, 0, 0)).x));

    const float4 differ = half_size.transmitted.GatherAlpha(linear_clamp, uv);
    precise const float4 widened = mad(3.0, differ, 1.0);
    precise const float most = max(max(max(widened.x, widened.y), widened.z), widened.w);
    precise const float narrowing = mad(asfloat(0xbeaaaaabu), min(3.0, most + -1.0), 1.0);

    const float2 spreads = fog.f2(0x4f0u); // near, middle
    const float3 far = fog.f3(0x500u);     // far; the depth's scale and offset
    precise const float by_depth = mad(far.x - spreads.y, saturate(mad(depth, far.y, far.z)), spreads.y - spreads.x);
    precise const float spread = mad(by_depth, narrowing, spreads.x);
    precise const float2 texels = frac(turned) * spread;
    return texels * fog.f2(0x1b0u);
}

// For a pixel of the sky: how far its ray runs inside the fog's shell around the planet.
float sky_depth(uint table_1, Bytes fog, Bytes camera, float2 uv)
{
    const float radius = fog.f1(0x91cu);
    const float height = planet_constants(table_1).f1(0xc8u);
    precise const float2 ndc = float2(mad(uv.x, 2.0, -1.0), mad(uv.y, -2.0, 1.0));
    const float4 row_0 = camera.f4(0x10u); // (its last is row_1's first)
    const float3 row_1 = camera.f3(0x1cu);
    const float3 row_2 = camera.f3(0x28u);
    precise const float x = mad(row_0.x, ndc.x, mad(ndc.y, row_0.y, row_0.z));
    precise const float y = mad(row_1.x, ndc.x, mad(ndc.y, row_1.y, row_1.z));
    precise const float z = mad(row_2.x, ndc.x, mad(ndc.y, row_2.y, row_2.z));

    precise const float above = ((radius + 1.0) + max(height, 0.0)) - height;
    precise const float half_b = above * z;
    precise const float b = mad(above, z, half_b);
    precise const float c = mad(above, above, -(radius * radius));
    precise const float a = mad(z, z, mad(x, x, y * y));
    precise const float under_root = mad(b, b, (-4.0 * a) * c);
    float near = -1.0;
    float far = -1.0;
    if (a != 0.0 && under_root >= 0.0)
    {
        precise const float root = sqrt(under_root);
        precise const float over = 1.0 / (a + a);
        precise const float n = (-b - root) * over;
        precise const float f = (root - b) * over;
        near = n;
        far = f;
    }
    precise const float whole = radius + radius;
    return (near < 0.0 && far < 0.0) ? whole : min(min(whole, near), far);
}

// The fog at a pixel of this depth, from the textures or, if none of their texels fits, the
// volumes.
Fog upsampled(uint table_0, uint table_1, Bytes fog, Bytes camera, uint2 pixel, float2 uv, float depth, bool sky)
{
    HalfSize half_size;
    half_size.scattered = ResourceDescriptorHeap[table_slot(table_1, 0x40u)];
    half_size.transmitted = ResourceDescriptorHeap[table_slot(table_1, 0x60u)];
    half_size.depth = ResourceDescriptorHeap[table_slot(table_1, 0x80u)];

    const uint frame = table_bytes(table_0, 0x120u).u1(0x5f0u);
    const float2 off = jitter(table_0, fog, half_size, pixel, uv, depth, frame);
    float wanted = depth;
    [branch] if (sky)
    {
        wanted = sky_depth(table_1, fog, camera, uv);
    }

    precise const float2 less = mad(-0.5, off, uv);
    precise const float2 more = mad(0.5, off, uv);
    const float2 taps[4] = { float2(less.x, more.y), more, float2(more.x, less.y), less };
    const float4 depths = float4(half_size.depth_at(taps[0]), half_size.depth_at(taps[1]), half_size.depth_at(taps[2]), half_size.depth_at(taps[3]));
    // Past the far plane every tap past it fits.
    const float far_plane = camera.f1(0x38u);
    precise float4 apart = abs(depths - wanted);
    apart = select(and(far_plane < wanted, !(far_plane >= depths)), 0.0, apart);
    precise const float4 relative = apart * (1.0 / max(LEAST_DEPTH, depths));
    const bool4 fits = relative < DEPTH_FITS_WITHIN;

    Fog f;
    f.scattered = 0.0;
    f.transmitted = 0.0;
    precise float3 scattered = 0.0;
    precise float3 transmitted = 0.0;
    float count = 0.0;
    [branch] if (any(fits))
    {
        [unroll] for (uint i = 0u; i < 4u; i++)
        {
            FOG_TAP_BRANCH if (fits[i])
            {
                scattered = half_size.scattered_at(taps[i]) + scattered;
                transmitted = half_size.transmitted_at(taps[i]) + transmitted;
                count += 1.0;
            }
        }
    }
    else
    {
        const float2 texel = fog.f2(0x1b0u);
        for (uint i = 0u; i < 9u && count != 4.0; i++)
        {
            precise const float2 at = mad(texel, AROUND[i], uv);
            const float there = half_size.depth_at(at);
            precise const float off_by = abs(there - wanted) * (1.0 / max(LEAST_DEPTH, there));
            [branch] if (off_by < DEPTH_FITS_WITHIN)
            {
                scattered = half_size.scattered_at(at) + scattered;
                transmitted = half_size.transmitted_at(at) + transmitted;
                count += 1.0;
            }
        }
    }

    const Bytes exposure = table_bytes(table_0, 0xc0u);
    [branch] if (count > 0.0)
    {
        precise const float share = 1.0 / count;
        scattered = scattered * share;
        transmitted = transmitted * share;
    }
    else
    {
        Texture3D<float4> scattered_volume = ResourceDescriptorHeap[table_slot(table_0, 0x9c0u)];
        Texture3D<float4> transmitted_volume = ResourceDescriptorHeap[table_slot(table_0, 0x4c0u)];
        const Bytes volume = table_bytes(table_0, 0x100u);
        const float2 slices = volume.f2(0x250u);
        precise const float along = saturate(wanted * (1.0 / volume.f1(0x240u)));
        precise const float slice = slices.x * log2(mad(along, slices.y, 1.0));
        scattered = exposure.f1(0x4u) * scattered_volume.SampleLevel(point_clamp, float3(uv, slice), 0.0).xyz;
        transmitted = transmitted_volume.SampleLevel(point_clamp, float3(uv, slice), 0.0).xyz;
    }
    const float2 scales = exposure.f2(0x0u);
    scattered = scales.y * (scales.x * scattered);
    f.scattered = scattered;
    f.transmitted = transmitted;
    return f;
}

// Things that ask for less fog (bit 2 of their flags and not bit 15) get it by distance.
bool wants_less_fog(uint table_0, uint2 pixel)
{
    Texture2D<float4> materials = ResourceDescriptorHeap[table_slot(table_0, 0x8a0u)];
    precise const float2 halves = materials.Load(int3(pixel, 0)).zw * 255.0;
    const uint thing = uint(halves.x) | (uint(halves.y) << 8u);
    if (thing == 0xffffu)
    {
        return false;
    }
    const uint kind = table_bytes(table_0, 0x200u).u1(thing * 48u + 12u) >> 16u;
    const uint flags = table_bytes(table_0, 0x20u).u1(kind * 32u + 4u);
    return (flags & 0x8004u) == 4u;
}

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    const uint table_0 = ud[1].x;
    const uint table_1 = ud[1].y;
    const uint2 pixel = id.xy;
    const Bytes fog = fog_constants(table_0);
    const Bytes camera = table_bytes(table_1, 0x00u);

    precise const float2 uv = camera.f2(0x4cu) * (float2(pixel) + 0.5);
    // Depth in the buffer (0: the sky) to metres.
    const float2 to_metres = fog.f2(0x1a8u);
    Texture2D<float4> depth_buffer = ResourceDescriptorHeap[table_slot(table_1, 0x20u)];
    const float stored = depth_buffer.Load(int3(pixel, 0)).x;
    const bool sky = stored <= 0.0;
    precise const float depth = to_metres.x * (1.0 / ((to_metres.y + 1.0) - stored));

    // The tile mask: a bit for each row of a tile of 16.
    const uint2 mask_size = table_bytes(table_0, 0x120u).u2(0x384u);
    const uint2 mask_at = min(mask_size - 1u, uint2(pixel.x, pixel.y >> 4u));
    const uint mask_bit = 1u << (pixel.y & 15u);
    Texture2D<uint4> masks = ResourceDescriptorHeap[table_slot(table_0, 0x8e0u)];
    const bool masked = (masks.Load(int3(mask_at, 0)).x & mask_bit) != 0u;

    // A masked pixel in front of the second depth gets no fog here.
    bool fogged = true;
    [branch] if (masked)
    {
        Texture2D<float4> second_depth = ResourceDescriptorHeap[table_slot(table_1, 0xa0u)];
        const float2 second_to_metres = camera.f2(0x08u);
        precise const float second =
            second_to_metres.x * (1.0 / ((second_to_metres.y + 1.0) - second_depth.Load(int3(pixel, 0)).x));
        fogged = !(second > depth);
    }

    precise float3 scattered = 0.0;
    precise float3 transmitted = 1.0;
    [branch] if (fogged)
    {
        const Fog f = upsampled(table_0, table_1, fog, camera, pixel, uv, depth, sky);
        scattered = f.scattered;
        transmitted = f.transmitted;

        const float4 less = fog.f4(0xb80u); // how much, how much far away, from which depth, to which
        [branch] if (!sky && less.x > 0.0 && wants_less_fog(table_0, pixel))
        {
            Texture2D<uint4> other_masks = ResourceDescriptorHeap[table_slot(table_0, 0x2e0u)];
            if (((other_masks.Load(int3(mask_at, 0)).x & mask_bit) != 0u) == masked)
            {
                precise const float along = saturate((depth - less.z) * (1.0 / max(asfloat(0x38d1b717u), less.w - less.z)));
                precise const float by_distance = mad(less.y + -1.0, along, 1.0);
                precise const float kept = mad(-by_distance, less.x, 1.0);
                precise const float taken = less.x * by_distance;
                scattered = kept * scattered;
                transmitted = mad(taken, 1.0 - transmitted, transmitted);
            }
        }
    }

    RWTexture2D<float4> picture = ResourceDescriptorHeap[table_slot(table_1, 0xc0u)];
    const float4 lit = picture[pixel];
    precise const float opacity =
        mad(scattered.z, asfloat(0x3d93a92au), mad(scattered.x, asfloat(0x3e59999au), scattered.y * asfloat(0x3f372474u)));
    precise const float most = max(max(transmitted.x, transmitted.y), transmitted.z);
    precise const float4 result = float4(mad(lit.xyz, transmitted, scattered), mad(lit.w, most, opacity));
    picture[pixel] = result;
}
