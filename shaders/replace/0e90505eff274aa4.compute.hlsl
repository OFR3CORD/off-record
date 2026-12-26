// 0e90505eff274aa4, compute: CS_ProjDecalClassify.
// Sorts the tiles of 8 x 8 pixels with projected decals for the passes that draw them: tiles
// whose pixels all have the same decal shader from the front of a list, others from its end.
//
// Why a source of our own: 64 threads a tile are two waves here, and what they find goes from
// wave to wave through group memory. The translation asks each wave for its own first pixel's
// shader, where the console has one first pixel for the tile: a tile with one shader in its
// upper four rows and another in its lower four counts as one of a single shader there, and
// is drawn with that of its first pixel. Here a group is 32 threads with two pixels each, one
// wave, which compares the least with the greatest.
//
// Interface (the translation's): b0 space0, [4] and [5] the tables.
#include "table_constants.hlsli"
#include "view_heap_layout.hlsli"
#include "table_views.hlsli"

cbuffer UserData : register(b0, space0)
{
    uint4 ud[2];
};

LARP_DIRECT_VIEW(128, 1, 5, 24); // table 1 + 0xa0

struct Constants
{
    uint2 size;      // of the picture
    uint2 tiles;     // of the list
    uint shader_bits; // where a material's flags hold the decal shader
    uint kind_bits;   // ... and the kind of drawing
};

Constants constants(uint table_1)
{
#ifdef LARP_DIRECT_CONSTANTS
    ByteAddressBuffer view = larp_direct_128;
    const uint base = 0u;
#else
    const uint word = table_word(table_1, 0xa0u);
    ByteAddressBuffer view = ResourceDescriptorHeap[constants_slot(word)];
    const uint base = constants_base(word);
#endif
    const uint4 sizes = view.Load4(raw_at(base, 0u));
    const uint2 bits = view.Load2(raw_at(base, 0x10u));
    Constants c;
    c.size = sizes.xy;
    c.tiles = sizes.zw;
    c.shader_bits = bits.x;
    c.kind_bits = bits.y;
    return c;
}

uint read_dword(uint table, uint at, uint offset)
{
    const uint word = table_word(table, at);
    ByteAddressBuffer view = ResourceDescriptorHeap[raw_view_slot(word)];
    return view.Load(raw_at(raw_view_base(word), offset));
}

// The materials' flags are bound to write to as well.
uint material_flags(uint table_0, uint material)
{
    const uint word = table_word(table_0, 0xd80u);
    RWByteAddressBuffer view = ResourceDescriptorHeap[raw_rw_view_slot(word)];
    return view.Load(raw_at(raw_view_base(word), material * 12u + 8u));
}

static const uint NONE = 0xffffffffu;

// What a pixel needs to be drawn with: the decal shader's place in the shader table with its
// number and the kind of drawing above; NONE for a pixel without a decal.
uint needed(uint table_0, Constants c, Texture2D<uint4> things, uint2 pixel)
{
    if (any(pixel >= c.size))
    {
        return NONE;
    }
    const uint thing_and_material = things.Load(int3(pixel, 0)).y;
    if (thing_and_material == 0u)
    {
        return NONE;
    }
    const uint decal = read_dword(table_0, 0x560u, (thing_and_material >> 16u) * 48u + 32u) & 0xffffu;
    const uint flags = material_flags(table_0, (thing_and_material & 0xffffu) - 1u);
    const uint place = read_dword(table_0, 0x3c0u, decal * 8u);
    const uint shader = (flags & c.shader_bits) >> (firstbitlow(c.shader_bits) & 31u);
    const uint kind = (flags & c.kind_bits) >> (firstbitlow(c.kind_bits) & 31u);
    const bool drawn = decal != 0u && place != NONE && shader < 64u;
    return drawn ? (shader << 16u) | place | (kind << 24u) : NONE;
}

uint add_one(uint table_1, uint at, uint offset)
{
    const uint word = table_word(table_1, at);
    RWByteAddressBuffer counts = ResourceDescriptorHeap[raw_rw_view_slot(word)];
    uint before;
    counts.InterlockedAdd(raw_at(raw_view_base(word), offset), 1u, before);
    return before;
}

[WaveSize(32)]
[numthreads(32, 1, 1)]
void main(uint3 group : SV_GroupID, uint thread : SV_GroupIndex)
{
    const uint table_0 = ud[1].x;
    const uint table_1 = ud[1].y;
    const Constants c = constants(table_1);
    Texture2D<uint4> things = ResourceDescriptorHeap[table_slot(table_1, 0x20u)];

    const uint2 pixel = group.xy * 8u + uint2(thread & 7u, (thread >> 3u) * 2u);
    const uint upper = needed(table_0, c, things, pixel);
    const uint lower = needed(table_0, c, things, pixel + uint2(0u, 1u));
    // (NONE is the largest there is; one more makes it the least.)
    const uint least = WaveActiveMin(min(upper, lower));
    const uint greatest = WaveActiveMax(max(upper + 1u, lower + 1u));
    if (WaveIsFirstLane() && greatest != 0u)
    {
        const bool alike = greatest == least + 1u;
        const uint offset = alike ? 0u : 32u;
        const uint before = add_one(table_1, 0x60u, offset);
        add_one(table_1, 0x80u, offset);
        const uint at = alike ? before : (c.tiles.x * c.tiles.y - 1u) - before;
        const uint word = table_word(table_1, 0x40u);
        RWByteAddressBuffer list = ResourceDescriptorHeap[raw_rw_view_slot(word)];
        list.Store(raw_at(raw_view_base(word), at * 4u), (group.x & 0xffffu) | (group.y << 16u));
    }
}
