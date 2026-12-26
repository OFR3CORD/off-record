// 5c6224a6bc3a4066, compute: CS_AlphaTransmissionDepthTileGenerationMip1.
// The largest depth of each tile of 16 x 16 texels, for the blur behind frosted glass to skip
// tiles by. One group a tile.
//
// Why a source of our own: the console program is four waves of 64 lanes that leave their
// largest in group memory for a last step by four lanes, and each wave's largest is made by
// lane shuffles; on this card's 32 lanes the translation needs group barriers for each. Here
// a tile is one wave: each lane reads 8 texels, and the wave's own maximum is the tile's.
//
// Interface (the translation's): b0 space0, [5] the table: +0x00 the depth, +0x20 the tiles.
#include "view_heap_layout.hlsli"
#include "table_views.hlsli"

cbuffer UserData : register(b0, space0)
{
    uint4 ud[2];
};

[WaveSize(32)]
[numthreads(32, 1, 1)]
void main(uint3 group : SV_GroupID, uint thread : SV_GroupIndex)
{
    const uint table = ud[1].y;
    Texture2D<float4> depth = ResourceDescriptorHeap[table_slot(table, 0x00u)];

    // Lane 0 .. 31: a block of 4 x 2 texels, 4 blocks a row of the tile and 8 rows of them.
    const uint2 block = group.xy * 16u + uint2((thread & 3u) * 4u, (thread >> 2u) * 2u);
    // (max drops a NaN, as the console's does; a tile of nothing else stays one.)
    float largest = depth.Load(int3(block, 0)).x;
    [unroll] for (uint y = 0u; y < 2u; y++)
    {
        [unroll] for (uint x = 0u; x < 4u; x++)
        {
            largest = max(largest, depth.Load(int3(block + uint2(x, y), 0)).x);
        }
    }
    largest = WaveActiveMax(largest);
    if (WaveIsFirstLane())
    {
        RWTexture2D<float4> tiles = ResourceDescriptorHeap[table_slot(table, 0x20u)];
        tiles[group.xy] = largest.xxxx;
    }
}
