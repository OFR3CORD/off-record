// 67353810417f6c19, compute: CS_CalcRTClassificationListCounts.
// Counts how many 16x16 tiles in each 1024-tile chunk belong to each of the 25 classes of the ray-traced
// sun shadow. The console program is CS_CalcRasterClassificationListCounts (eae3498e6553afa8) with other
// classes (0x144-0x274; the rest is the same code, register for register), so this is that program's
// replacement (VODKA's, see eae3498e6553afa8.compute.hlsl) with the classes of sun_tile_classes.hlsli.
//
// Interface (matches translation 1:1):
// - b0, space0: UserData (8 dwords): ud[1].x = tab0, ud[1].y = tab1, ud[1].z = USER_GROUP_BASE
// - t252, space1: descriptor table slot lists
// - t253, space1: per-slot raw buffer view byte shifts
// - ResourceDescriptorHeap: CBV (tab1 + 96), raw SRV (tab1 + 0), RWBuffer<uint> (tab0 + 1920, the R32_UINT tile list),
//   RWByteAddressBuffer (tab1 + 64)
//
// Against the translation (a 64-lane program run as lane pairs): no 800 serial group-memory stores, no
// 400-round serial sum by one thread, no 25 serial stores, no 64-bit division.

cbuffer UserData : register(b0, space0)
{
    uint4 ud[2];
};

ByteAddressBuffer t_tables : register(t252, space1);
ByteAddressBuffer t_shifts : register(t253, space1);

#include "view_heap_layout.hlsli" // HEAP_VIEW_SLOT, NULL_SLOT, TITLE_LIMIT of this heap variant
#include "sun_tile_classes.hlsli"
static const uint NULL_VIEW_SLOT = NULL_SLOT;
static const uint SHIFT_MAX_SLOT = 2097151u;
static const uint RAW_MAX_OFFSET = 2147483584u;

uint table_word(uint table_base, uint byte_off)
{
    return t_tables.Load(((table_base + byte_off) >> 5u) << 2u);
}

ByteAddressBuffer open_cbv(uint table_base, uint byte_off, out uint base_off)
{
    uint w = table_word(table_base, byte_off);
    bool hi = (w >> 31u) != 0u;
    base_off = hi ? (w << 4u) : 0u;
    uint slot = min(hi ? HEAP_VIEW_SLOT : w, NULL_VIEW_SLOT);
    ByteAddressBuffer buf = ResourceDescriptorHeap[slot];
    return buf;
}

ByteAddressBuffer open_raw(uint table_base, uint byte_off, out uint base_off)
{
    uint w = table_word(table_base, byte_off);
    bool hi = (w >> 31u) != 0u;
    base_off = hi ? (w << 4u) : t_shifts.Load(min(w, SHIFT_MAX_SLOT) << 2u);
    uint slot = min(hi ? HEAP_VIEW_SLOT : w, NULL_VIEW_SLOT);
    ByteAddressBuffer buf = ResourceDescriptorHeap[slot];
    return buf;
}

RWByteAddressBuffer open_rw_raw(uint table_base, uint byte_off, out uint base_off)
{
    uint w = table_word(table_base, byte_off);
    bool hi = (w >> 31u) != 0u;
    base_off = hi ? (w << 4u) : t_shifts.Load(min(w, SHIFT_MAX_SLOT) << 2u);
    uint slot = min(w, NULL_VIEW_SLOT);
    RWByteAddressBuffer buf = ResourceDescriptorHeap[slot];
    return buf;
}

uint raw_off(uint base_off, uint off)
{
    uint sum = base_off + off;
    return min((sum < base_off) ? off : sum, RAW_MAX_OFFSET);
}

groupshared uint g_counts[25];
groupshared uint g_tid0_valid;

[WaveSize(32)]
[numthreads(1024, 1, 1)]
void main(uint3 gid : SV_GroupID, uint tid : SV_GroupIndex)
{
    const uint groupId = gid.x + ud[1].z;
    const uint tab0    = ud[1].x;
    const uint tab1    = ud[1].y;

    // Load uniform dispatch constants (flags, totalTiles, tilesX).
    uint cbBase;
    ByteAddressBuffer cb = open_cbv(tab1, 96u, cbBase);
    uint3 c0 = cb.Load3(cbBase);
    const uint flags      = c0.x;
    const uint totalTiles = c0.y;
    const uint tilesX     = max(c0.z, 1u);

    // Uniform early-out if the entire 1024-tile group is beyond totalTiles.
    if ((groupId << 10u) >= totalTiles)
    {
        return;
    }

    // Parallel clear of the 25-bin groupshared histogram.
    if (tid < 25u)
    {
        g_counts[tid] = 0u;
    }

    uint dimBase;
    ByteAddressBuffer dimBuf = open_raw(tab1, 0u, dimBase);
    float2 screenSize = asfloat(dimBuf.Load2(raw_off(dimBase, 68u)));

    const uint tileIdx = (groupId << 10u) + tid;
    const uint tileY   = tileIdx / tilesX;
    const uint tileX   = tileIdx - tileY * tilesX;

    const bool valid =
        (tileIdx < totalTiles) &&
        (screenSize.x > (float)(tileX << 4u)) &&
        (screenSize.y > (float)(tileY << 4u));

    if (tid == 0u)
    {
        g_tid0_valid = valid ? 1u : 0u;
    }

    // The tile's classes: one of 0..17 and its ray-rate class, 22 and up.
    uint mask = 0u;
    if (valid)
    {
        uint classSlot = min(table_word(tab0, 1920u), NULL_VIEW_SLOT);
        // (the tile list is an R32_UINT view of packed words: read as uint, as b8f3 and 191ecaed read it)
        RWBuffer<uint> classBuf = ResourceDescriptorHeap[classSlot];
        uint bufIdx = min((totalTiles << 1u) + tileIdx, 134217727u);
        uint val = classBuf[bufIdx];

        mask = sun_tile_classes(val, flags);
    }

    GroupMemoryBarrierWithGroupSync();

    // Sparse wave-level ballot reduction: iterate ONLY over bins active in this 32-lane wave.
    uint waveMask = WaveActiveBitOr(mask);
    while (waveMask != 0u)
    {
        uint bin = firstbitlow(waveMask);
        waveMask &= waveMask - 1u;
        uint cnt = WaveActiveCountBits((mask & (1u << bin)) != 0u);
        if (WaveIsFirstLane())
        {
            InterlockedAdd(g_counts[bin], cnt);
        }
    }

    GroupMemoryBarrierWithGroupSync();

    // Coalesced 25-thread parallel write of the group's 25 bin counts.
    if (tid < 25u && g_tid0_valid != 0u)
    {
        uint outBase;
        RWByteAddressBuffer outBuf = open_rw_raw(tab1, 64u, outBase);
        uint byteOff = groupId * 100u + (tid << 2u);
        outBuf.Store(raw_off(outBase, byteOff), g_counts[tid]);
    }
}
