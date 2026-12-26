// 03546d9c50d82518, compute: CS_DilateDenoiseInfo. For each texel of a screen probe atlas: the
// flags of the 3 x 3 texels around it together, and a smoothed count of its rays; texels that
// get the "in use" flag this way are listed for the denoiser, and the new ones of them are
// given a place in the history, as long as there are any.
//
// Why a source of our own: the console loads the 3 x 3 texels of both textures for each texel,
// 18 loads where the neighbour needs 12 of the same; the pass is all fetches. Here a wave takes
// a block of 8 x 4 texels and loads the 10 x 6 it needs once: a lane loads a pair of texels
// side by side, whose flags and counts fill one dword, and each texel takes the six pairs
// around it from their lanes. The flags are put together by OR and the counts are whole
// numbers, so the order does not matter to the result.
//
// The places in the lists are handed out a wave at a time: which wave comes first is open, as
// on the console.
//
// Needs the lanes of a wave to be 32 threads in a row of the group, in their order.
//
// Interface (the translation's): b0 space0, [4] and [5] the tables.
//   table 0 +0x1640 constants (t128 space1 in the direct form): +0x54 the history's places
//   table 1 +0x00 the probes' places in the atlas (two numbers of 3 bits' fraction a probe)
//   +0x20 flags, +0x40 ray counts (R8_UINT)
//   +0x60 counters: +0 new in the history, +4 the last of them, +16 texels listed
//   +0x80 the list, three dwords a texel;  +0xa0 the probe of each texel
//   +0x100 the history's place of each texel, +0xe0 a copy of it
//   +0x120 flags out, +0xc0 ray counts out
#include "view_heap_layout.hlsli"
#include "table_views.hlsli"
#include "table_constants.hlsli"

cbuffer UserData : register(b0, space0)
{
    uint4 ud[2];
};

LARP_DIRECT_VIEW(128, 0, 178, 88); // table 0 + 0x1640

static const uint IN_USE = 1u;
static const uint NEW_IN_HISTORY = 4u;
static const uint CLOSED = 8u;
static const uint HISTORY_PLACES_FROM = 256u; // below: no place yet

static const uint2 BLOCK = uint2(8u, 4u);
static const uint PAIRS_A_ROW = 5u; // texels -1 and 0, 1 and 2, .. 7 and 8 of a row of the block
static const uint ROWS = 6u;        // -1 .. 4

struct Texels
{
    Texture2D<uint4> flags;
    Texture2D<uint4> counts;
    int2 size;

    // Flags in the low byte, the count in the next. Left of and above the atlas its first
    // column and row count again; right of and below it there is nothing.
    uint at(int2 texel)
    {
        const int3 from = int3(clamp(texel, 0, size), 0);
        return flags.Load(from).x | (counts.Load(from).x << 8u);
    }
};

uint history_places(uint table_0)
{
#ifdef LARP_DIRECT_CONSTANTS
    return larp_direct_128.Load(0x54u);
#else
    const uint word = table_word(table_0, 0x1640u);
    const ByteAddressBuffer constants = ResourceDescriptorHeap[constants_slot(word)];
    return constants.Load(constants_base(word) + 0x54u);
#endif
}

// The next number of the counter at byte `at` for each lane that calls this.
uint take_number(RWByteAddressBuffer counters, uint base, uint at)
{
    const uint taking = WaveActiveCountBits(true);
    uint before = 0u;
    if (WaveIsFirstLane())
    {
        counters.InterlockedAdd(raw_at(base, at), taking, before);
    }
    return WaveReadLaneFirst(before) + WavePrefixCountBits(true);
}

// Lists a texel for the denoiser; its flags, with NEW_IN_HISTORY if it got a place there.
uint listed(uint table_0, uint table_1, uint2 texel, uint flags, uint rays)
{
    const uint counters_word = table_word(table_1, 0x60u);
    RWByteAddressBuffer counters = ResourceDescriptorHeap[raw_rw_view_slot(counters_word)];
    const uint counters_base = raw_view_base(counters_word);
    const uint number = take_number(counters, counters_base, 16u);

    RWTexture2D<uint4> probes = ResourceDescriptorHeap[table_slot(table_1, 0xa0u)];
    const uint places_word = table_word(table_1, 0x00u);
    const ByteAddressBuffer places = ResourceDescriptorHeap[raw_view_slot(places_word)];
    const uint2 place = places.Load2(raw_at(raw_view_base(places_word), probes[texel].x * 8u));

    const uint list_word = table_word(table_1, 0x80u);
    RWByteAddressBuffer list = ResourceDescriptorHeap[raw_rw_view_slot(list_word)];
    const uint2 inside = texel - (place >> 3u);
    list.Store3(raw_at(raw_view_base(list_word), number * 12u),
                uint3((texel.x & 0x3fffu) | ((texel.y << 14u) & 0xffc000u) | (rays << 24u), inside.x | (inside.y << 16u), 0u));

    RWTexture2D<uint4> history = ResourceDescriptorHeap[table_slot(table_1, 0x100u)];
    if (history[texel].x < HISTORY_PLACES_FROM)
    {
        const uint new_number = take_number(counters, counters_base, 0u);
        if (new_number < history_places(table_0))
        {
            uint unused;
            counters.InterlockedMax(raw_at(counters_base, 4u), new_number, unused);
            RWTexture2D<uint4> history_copy = ResourceDescriptorHeap[table_slot(table_1, 0xe0u)];
            history[texel] = (HISTORY_PLACES_FROM + new_number).xxxx;
            history_copy[texel] = (HISTORY_PLACES_FROM + new_number).xxxx;
            flags |= NEW_IN_HISTORY;
        }
    }
    return flags;
}

[WaveSize(32)]
[numthreads(64, 1, 1)]
void main(uint3 group : SV_GroupID, uint thread : SV_GroupIndex)
{
    const uint table_0 = ud[1].x;
    const uint table_1 = ud[1].y;
    const uint lane = thread & 31u;
    // The upper and the lower half of the group's 8 x 8 texels are a wave each.
    const uint2 block = group.xy * 8u + uint2(0u, (thread >> 5u) * BLOCK.y);

    Texels texels;
    texels.flags = ResourceDescriptorHeap[table_slot(table_1, 0x20u)];
    texels.counts = ResourceDescriptorHeap[table_slot(table_1, 0x40u)];
    uint width, height, levels;
    texels.flags.GetDimensions(0u, width, height, levels);
    texels.size = int2(width, height);

    // A pair a lane (lanes 30 and 31 have none).
    const int2 pair_at = int2(block) + int2(int(lane % PAIRS_A_ROW) * 2 - 1, int(lane / PAIRS_A_ROW) - 1);
    uint pair = 0u;
    if (lane < PAIRS_A_ROW * ROWS)
    {
        pair = texels.at(pair_at) | (texels.at(pair_at + int2(1, 0)) << 16u);
    }

    const uint2 in_block = uint2(lane % BLOCK.x, lane / BLOCK.x);
    const uint2 texel = block + in_block;
    const bool odd = (in_block.x & 1u) != 0u;
    uint own = 0u;
    uint others_flags = 0u; // of the neighbours that are not closed
    uint weighted = 0u;     // 1 2 1, 2 4 2, 1 2 1
    [unroll] for (uint row = 0u; row < 3u; row++)
    {
        const uint first = (in_block.y + row) * PAIRS_A_ROW + (in_block.x >> 1u);
        const uint a = WaveReadLaneAt(pair, first);
        const uint b = WaveReadLaneAt(pair, first + 1u);
        const uint3 three = odd ? uint3(a >> 16u, b & 0xffffu, b >> 16u) : uint3(a & 0xffffu, a >> 16u, b & 0xffffu);
        const uint3 flags = three & 0xffu;
        const uint3 open_flags = select((flags & CLOSED) != 0u, 0u, flags);
        const uint3 counts = three >> 8u;
        weighted += (counts.x + 2u * counts.y + counts.z) << (row == 1u ? 1u : 0u);
        others_flags |= open_flags.x | open_flags.y | open_flags.z;
        if (row == 1u)
        {
            own = three.y;
        }
    }

    RWTexture2D<uint4> flags_out = ResourceDescriptorHeap[table_slot(table_1, 0x120u)];
    RWTexture2D<uint4> counts_out = ResourceDescriptorHeap[table_slot(table_1, 0xc0u)];
    const uint own_flags = own & 0xffu;
    uint flags = CLOSED;
    uint rays = 0u;
    [branch] if ((own_flags & CLOSED) == 0u)
    {
        const float most = max(min(8.0, float(own >> 8u)), float(weighted) * 0.0625);
        rays = uint(most + 0.5);
        flags = own_flags | others_flags;
        flags &= most < 1.5 ? ~IN_USE : ~0u;
        [branch] if ((flags & IN_USE) != 0u && (own_flags & IN_USE) == 0u)
        {
            flags = listed(table_0, table_1, texel, flags, rays);
        }
    }
    flags_out[texel] = flags.xxxx;
    counts_out[texel] = rays.xxxx;
}
