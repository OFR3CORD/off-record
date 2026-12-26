// CS_GeneratePowerOfTwoMips (647443e8b7b68415 and 7c4002c5baa28f33, the same code): the first
// level by 13 samples of the source around each texel, and up to three levels below it:
// mip_chain.hlsli, where the console passes the texels through group memory. The including
// file names the constants' direct view (the build looks for it there).
//
// Interface (the translation's): b0 space0, [5] the table; s0 the filter.
//   +0xa0 constants (t128 space1 in the direct form): the source's texel size (x, y), the
//   first level's size in texels (x, y), how many levels
//   +0x00 the source;  the levels at +0x80, +0x60, +0x20, +0x40
#include "view_heap_layout.hlsli"
#include "table_views.hlsli"
#include "table_constants.hlsli"
#define MIP_STORED(value) (value)
#define MIP_KEEPS_FIRST_TEXEL
#include "mip_chain.hlsli"

cbuffer UserData : register(b0, space0)
{
    uint4 ud[2];
};

SamplerState linear_clamp : register(s0, space0);

// The four samples between texel (`at`) and the one below right count an eighth each, the nine
// half a texel off from them an eighteenth.
float4 filtered(Texture2D<float4> source, float2 texel_size, float2 at)
{
    static const float2 INNER[4] = { float2(0, 0), float2(0, 1), float2(1, 0), float2(1, 1) };
    precise float4 inner = 0.0;
    [unroll] for (uint i = 0u; i < 4u; i++)
    {
        precise const float2 uv = texel_size * (at + INNER[i]);
        const float4 here = source.SampleLevel(linear_clamp, uv, 0.0);
        inner = i == 0u ? here : inner + here;
    }
    precise float4 outer = 0.0;
    [unroll] for (uint k = 0u; k < 9u; k++)
    {
        precise const float2 uv = texel_size * (at + float2(float(k % 3u) - 0.5, float(k / 3u) - 0.5));
        const float4 here = source.SampleLevel(linear_clamp, uv, 0.0);
        outer = k == 0u ? here : outer + here;
    }
    precise const float4 sum = mad(outer, asfloat(0x3d638e39u), inner * 0.125);
    return sum;
}

[WaveSize(32)]
[numthreads(16, 1, 1)]
void main(uint3 group : SV_GroupID, uint thread : SV_GroupIndex)
{
    const uint table = ud[1].y;
#ifdef LARP_DIRECT_CONSTANTS
    const float2 texel_size = asfloat(larp_direct_128.Load2(0u));
    const uint3 size_and_count = larp_direct_128.Load3(8u);
#else
    const uint word = table_word(table, 0xa0u);
    const ByteAddressBuffer constants = ResourceDescriptorHeap[constants_slot(word)];
    const float2 texel_size = asfloat(constants.Load2(constants_base(word)));
    const uint3 size_and_count = constants.Load3(constants_base(word) + 8u);
#endif
    Texture2D<float4> source = ResourceDescriptorHeap[table_slot(table, 0x00u)];
    RWTexture2D<float4> levels[MIP_LEVELS] = {
        ResourceDescriptorHeap[table_slot(table, 0x80u)],
        ResourceDescriptorHeap[table_slot(table, 0x60u)],
        ResourceDescriptorHeap[table_slot(table, 0x20u)],
        ResourceDescriptorHeap[table_slot(table, 0x40u)],
    };
    const uint2 first = group.xy * 8u + uint2(thread % BLOCKS_A_ROW, thread / BLOCKS_A_ROW) * 2u;
    float4 texel[4];
    [unroll] for (uint i = 0u; i < 4u; i++)
    {
        const uint2 at = first + uint2(i & 1u, i >> 1u);
        texel[i] = 0.0;
        [branch] if (all(at < size_and_count.xy))
        {
            texel[i] = filtered(source, texel_size, float2(at));
        }
    }
    write_levels(texel, levels, size_and_count.z, group.xy, thread);
}
