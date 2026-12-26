// CS_MinMaxDilate5x5 (10efcf59eb60cca7) and 3x3 (3a56bc8c4389a473). For each texel of a map of
// least and greatest values: the least and the greatest within a disc around it, 25 texels
// across or 7; and two chains of three halvings, one of these and one of the map itself.
//
// Why a source of our own: the console loads all texels of the disc, 441 or 29, for each texel
// of the map, nearly all of them the same as its neighbour's, and that is the pass's whole
// time. Here a group loads the texels its 8 x 8 need once, finds the least and greatest of the
// rows of a disc around each (each row holds the shorter ones), and puts the rows together. The
// least and the greatest of the same texels are the same in any order.
//
// The including file gives the disc: DISC_REACH, how far it goes; DISC_ROWS, how many lengths
// its rows have; DISC_ROW_REACH, how far each of them reaches to either side; DISC_ROW_AT, which
// one lies how far from the middle. And it names the constants' direct views (the build looks
// for them there).
//
// Interface (the translation's): b0 space0, [5] the table; +0x100 and +0x120 constants (t128
// and t129 space1 in the direct form): eight times the map's first and last row; +0x150 the
// picture's width.
//   +0x00 the map (least, greatest)
//   +0x20 the disc's, and its halvings +0xe0, +0xc0, +0x40;  the map's halvings +0x80, +0x60, +0xa0
#include "view_heap_layout.hlsli"
#include "table_views.hlsli"
#include "table_constants.hlsli"

cbuffer UserData : register(b0, space0)
{
    uint4 ud[2];
};

static const uint SIDE = 8u;          // texels of a group
static const uint REACH = DISC_REACH;
static const uint LOADED = SIDE + 2u * REACH;
static const uint ROW_REACH[DISC_ROWS] = DISC_ROW_REACH;
static const uint ROW_AT[REACH + 1u] = DISC_ROW_AT;

static const float GREATEST_FLOAT = 3.40282347e38;

groupshared float2 map_texels[LOADED * LOADED];
groupshared float2 disc_rows[LOADED * SIDE * DISC_ROWS]; // of each row loaded, around each column of the group
groupshared float2 of_disc[SIDE * SIDE];

// The least of the first, the greatest of the second.
float2 both(float2 a, float2 b)
{
    return float2(min(a.x, b.x), max(a.y, b.y));
}

uint disc_row(uint row, uint column, uint length)
{
    return (row * SIDE + column) * DISC_ROWS + length;
}

float2 map_at(uint2 in_group)
{
    return map_texels[(in_group.y + REACH) * LOADED + in_group.x + REACH];
}

struct MapSize
{
    int first_row;
    int last_row;
    int last_column;
};

MapSize map_size(uint table)
{
#ifdef LARP_DIRECT_CONSTANTS
    const int2 rows = larp_direct_128.Load<int2>(0u);
    const float width = asfloat(larp_direct_129.Load(0x150u));
#else
    const uint rows_word = table_word(table, 0x100u);
    const ByteAddressBuffer rows_view = ResourceDescriptorHeap[constants_slot(rows_word)];
    const int2 rows = rows_view.Load<int2>(constants_base(rows_word));
    const uint width_word = table_word(table, 0x120u);
    const ByteAddressBuffer width_view = ResourceDescriptorHeap[constants_slot(width_word)];
    const float width = asfloat(width_view.Load(constants_base(width_word) + 0x150u));
#endif
    MapSize size;
    size.first_row = rows.x >> 3;
    size.last_row = rows.y >> 3;
    size.last_column = (int(width) >> 3) - 1;
    return size;
}

void store(uint table, uint at, int2 texel, float2 value)
{
    RWTexture2D<float4> level = ResourceDescriptorHeap[table_slot(table, at)];
    level[texel] = value.xyxx;
}

// The texels of a group's lower levels, one a thread: 16 of the first halving, 4 of the second
// and the third's. From the group's 64 values, of the disc or of the map.
void store_halving(uint table, uint3 levels, int2 first, uint thread, bool from_disc)
{
    uint level, index;
    if (thread < 16u)
    {
        level = 1u;
        index = thread;
    }
    else if (thread < 20u)
    {
        level = 2u;
        index = thread - 16u;
    }
    else
    {
        level = 3u;
        index = 0u;
    }
    const uint a_row = SIDE >> level;
    const uint side = 1u << level;
    const uint2 texel = uint2(index % a_row, index / a_row);
    float2 value = float2(GREATEST_FLOAT, -GREATEST_FLOAT);
    for (uint i = 0u; i < side * side; i++)
    {
        const uint2 from = texel * side + uint2(i & (side - 1u), i >> level);
        value = both(value, from_disc ? of_disc[from.y * SIDE + from.x] : map_at(from));
    }
    store(table, levels[level - 1u], (first >> level) + int2(texel), value);
}

[numthreads(8, 8, 1)]
void main(uint3 group : SV_GroupID, uint3 in_group : SV_GroupThreadID, uint thread : SV_GroupIndex)
{
    const uint table = ud[1].y;
    const MapSize size = map_size(table);
    const int2 first = int2(group.xy * SIDE) + int2(0, size.first_row);

    Texture2D<float4> map = ResourceDescriptorHeap[table_slot(table, 0x00u)];
    // (Each thread takes every 64th of what is to be done.)
    [unroll] for (uint load = 0u; load * SIDE * SIDE < LOADED * LOADED; load++)
    {
        const uint i = load * SIDE * SIDE + thread;
        if (i >= LOADED * LOADED)
        {
            break;
        }
        const int2 from = first + int2(i % LOADED, i / LOADED) - int(REACH);
        const int2 inside = min(int2(size.last_column, size.last_row), max(int2(0, size.first_row), from));
        map_texels[i] = map.Load(int3(inside, 0)).xy;
    }
    GroupMemoryBarrierWithGroupSync();

    // The rows around a column hold one another: a longer one is the shorter and some texels more.
    [unroll] for (uint around = 0u; around * SIDE < LOADED; around++)
    {
        const uint i = around * SIDE * SIDE + thread;
        if (i >= LOADED * SIDE)
        {
            break;
        }
        const uint row = i / SIDE;
        const uint column = i % SIDE;
        const uint middle = row * LOADED + column + REACH;
        float2 value = map_texels[middle];
        disc_rows[disc_row(row, column, 0u)] = value;
        uint reach = 0u;
        [unroll] for (uint length = 1u; length < DISC_ROWS; length++)
        {
            [unroll] for (; reach < ROW_REACH[length]; reach++)
            {
                value = both(value, both(map_texels[middle - reach - 1u], map_texels[middle + reach + 1u]));
            }
            disc_rows[disc_row(row, column, length)] = value;
        }
    }
    GroupMemoryBarrierWithGroupSync();

    float2 value = float2(GREATEST_FLOAT, -GREATEST_FLOAT);
    [unroll] for (uint row = 0u; row <= 2u * REACH; row++)
    {
        const uint from_middle = row < REACH ? REACH - row : row - REACH;
        value = both(value, disc_rows[disc_row(in_group.y + row, in_group.x, ROW_AT[from_middle])]);
    }
    of_disc[thread] = value;
    store(table, 0x20u, first + int2(in_group.xy), value);
    GroupMemoryBarrierWithGroupSync();

    if (thread < 21u)
    {
        store_halving(table, uint3(0xe0u, 0xc0u, 0x40u), first, thread, true);
    }
    else if (thread < 42u)
    {
        store_halving(table, uint3(0x80u, 0x60u, 0xa0u), first, thread - 21u, false);
    }
}
