// 5b2ce592c3a5dd09, compute: CS_DensityShadowMapMips. A copy of the density shadow map and
// three levels below it: mip_chain.hlsli, where the console passes the texels through group
// memory with two barriers.
//
// Interface (the translation's): b0 space0, [4] and [5] the tables; s0 the filter.
//   table 0 +0xca0 constants (t128 space1 in the direct form): +0x53c half a texel's size
//   table 1 +0x00 the shadow map;  the levels at +0x20, +0x80, +0x40, +0x60
#include "view_heap_layout.hlsli"
#include "table_views.hlsli"
#include "table_constants.hlsli"
#include "pixel_step_lod.hlsli"
#define MIP_STORED(value) float4((value).xyz, 0.0)
#define MIP_ADDS_BELOW_FIRST
#include "mip_chain.hlsli"

cbuffer UserData : register(b0, space0)
{
    uint4 ud[2];
};

LARP_DIRECT_VIEW(128, 0, 101, 1344); // table 0 + 0xca0
SamplerState source_filter : register(s0, space0);

[WaveSize(32)]
[numthreads(16, 1, 1)]
void main(uint3 group : SV_GroupID, uint thread : SV_GroupIndex)
{
    const uint table = ud[1].y;
#ifdef LARP_DIRECT_CONSTANTS
    const float half_texel = asfloat(larp_direct_128.Load(0x53cu));
#else
    const uint word = table_word(ud[1].x, 0xca0u);
    const ByteAddressBuffer constants = ResourceDescriptorHeap[constants_slot(word)];
    const float half_texel = asfloat(constants.Load(constants_base(word) + 0x53cu));
#endif
    const float texel_size = half_texel * 2.0;
    Texture2D<float4> source = ResourceDescriptorHeap[table_slot(table, 0x00u)];
    RWTexture2D<float4> levels[MIP_LEVELS] = {
        ResourceDescriptorHeap[table_slot(table, 0x20u)],
        ResourceDescriptorHeap[table_slot(table, 0x80u)],
        ResourceDescriptorHeap[table_slot(table, 0x40u)],
        ResourceDescriptorHeap[table_slot(table, 0x60u)],
    };
    write_mip_chain(source, source_filter, texel_size.xx, pixel_step_lod(source, texel_size), levels, group.xy, thread);
}
