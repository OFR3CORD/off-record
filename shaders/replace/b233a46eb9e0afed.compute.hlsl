// b233a46eb9e0afed, compute: CS_CombineFacingCountWithConstantNearPlaneCount.
// For each tile of 16 x 16 pixels and each of its columns, one bit a row: whether the pixel
// has counted a different number of surfaces facing away than facing the camera. A second
// picture of the same kind gets zeros.
//
// Why a source of our own: 256 threads a tile put their bits together in group memory by 512
// atomics between two barriers, half of them of zeros. Here a thread reads eight pixels of a
// column and hands its bits over once.
//
// Interface (the translation's): b0 space0, [4] the table.
#include "table_constants.hlsli"
#include "view_heap_layout.hlsli"
#include "table_views.hlsli"

cbuffer UserData : register(b0, space0)
{
    uint4 ud[2];
};

LARP_DIRECT_VIEW(128, 0, 4, 8); // table 0 + 0x80: the first tile

uint2 first_tile(uint table)
{
#ifdef LARP_DIRECT_CONSTANTS
    return larp_direct_128.Load2(0u);
#else
    const uint word = table_word(table, 0x80u);
    ByteAddressBuffer view = ResourceDescriptorHeap[constants_slot(word)];
    return view.Load2(constants_base(word));
#endif
}

static const uint COLUMNS = 16u;
static const uint ROWS_A_THREAD = 8u;

groupshared uint lower_rows[COLUMNS];

[numthreads(16, 2, 1)]
void main(uint3 group : SV_GroupID, uint3 thread : SV_GroupThreadID)
{
    const uint table = ud[1].x;
    const uint2 tile = first_tile(table) + group.xy;
    const uint column = tile.x * 16u + thread.x;

    Texture2D<uint4> counts = ResourceDescriptorHeap[table_slot(table, 0x20u)]; // two of 16 bits
    uint bits = 0u;
    [unroll] for (uint i = 0u; i < ROWS_A_THREAD; i++)
    {
        const uint row = thread.y * ROWS_A_THREAD + i;
        const uint both = counts.Load(int3(column, tile.y * 16u + row, 0)).x;
        bits |= ((both & 0xffffu) != (both >> 16u) ? 1u : 0u) << row;
    }
    if (thread.y == 1u)
    {
        lower_rows[thread.x] = bits;
    }
    GroupMemoryBarrierWithGroupSync();
    if (thread.y == 0u)
    {
        RWTexture2D<float4> uneven = ResourceDescriptorHeap[table_slot(table, 0x60u)];
        RWTexture2D<float4> near_plane = ResourceDescriptorHeap[table_slot(table, 0x40u)];
        uneven[uint2(column, tile.y)] = asfloat(bits | lower_rows[thread.x]).xxxx;
        near_plane[uint2(column, tile.y)] = 0.0;
    }
}
