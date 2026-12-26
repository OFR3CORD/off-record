// 13dfdd3b1136e407, compute: CS_Texture2DMipmap4 for a texture of four channels: mip_chain.hlsli.
//
// Interface (the translation's): b0 space0, [4] the table; +0xa0 its constants (t128 space1 in
// the direct form): the texel size of the first level (x, y), the source's level; s0 the filter.
//   +0x00 the source;  the levels at +0x80, +0x60, +0x40, +0x20
#include "view_heap_layout.hlsli"
#include "table_views.hlsli"
#include "table_constants.hlsli"
#define MIP_STORED(value) (value)
#include "mip_chain.hlsli"

cbuffer UserData : register(b0, space0)
{
    uint4 ud[2];
};

LARP_DIRECT_VIEW(128, 0, 5, 16); // the table + 0xa0
SamplerState source_filter : register(s0, space0);

[WaveSize(32)]
[numthreads(16, 1, 1)]
void main(uint3 group : SV_GroupID, uint thread : SV_GroupIndex)
{
    const uint table = ud[1].x;
#ifdef LARP_DIRECT_CONSTANTS
    const ByteAddressBuffer constants = larp_direct_128;
    const uint first = 0u;
#else
    const uint word = table_word(table, 0xa0u);
    const ByteAddressBuffer constants = ResourceDescriptorHeap[constants_slot(word)];
    const uint first = constants_base(word);
#endif
    const float3 size_and_level = asfloat(constants.Load3(first));
    Texture2D<float4> source = ResourceDescriptorHeap[table_slot(table, 0x00u)];
    RWTexture2D<float4> levels[MIP_LEVELS] = {
        ResourceDescriptorHeap[table_slot(table, 0x80u)],
        ResourceDescriptorHeap[table_slot(table, 0x60u)],
        ResourceDescriptorHeap[table_slot(table, 0x40u)],
        ResourceDescriptorHeap[table_slot(table, 0x20u)],
    };
    write_mip_chain(source, source_filter, size_and_level.xy, size_and_level.z, levels, group.xy, thread);
}
