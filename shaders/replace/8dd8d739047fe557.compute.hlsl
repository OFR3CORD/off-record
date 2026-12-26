// 8dd8d739047fe557, compute: CS_GenerateShaderBinOffsets.
//
// Rays are shaded sorted by the material they hit. A pass before this one counted the rays of
// each shader bin; this one gives each bin its place among the sorted rays and files the bins
// that hold rays under their shader class, so that each class is one indirect dispatch:
//   - a bin's first ray: the rays of the bins before it, taken from a running total;
//   - per class, the most thread groups any of its bins needs, and how many bins it has;
//   - per class, the list of those bins.
// When there is a second set of counts it does the same, into outputs of its own.
//
// Why a source of our own: the console code sums over one wave of 64 lanes, by lane shuffles.
// On this card's 32 lanes the translation makes each shuffle an exchange through group
// memory: 33 group barriers. The sums only hand out ranges of a running total, whose order
// between groups the console leaves open, so each host wave takes its own range by one atomic
// add: no group memory, no barrier.
//
// Interface (the translation's): b0 space0, 12 dwords: [4] table 0, [5] table 1, [6] the
// shader classes, [7] rays a thread group, [8] whether there is a second set, [9] the bins,
// [10] the first group of this part (x).
//   table 0 +0x480  per bin 116 bytes, the class in bits 22..31 of dword 0 (raw)
//   table 1 +0x20 / +0x00  rays of each bin, first and second set
//           +0x40          the running totals, a dword each (raw, atomic)
//           +0xe0 / +0xa0  each bin's first ray
//           +0x80 / +0xc0  per class 32 bytes: the most groups, the bins (raw, atomic)
//           +0x100 / +0x60 the classes' lists, `bins` entries each
#include "view_heap_layout.hlsli"
#include "table_views.hlsli"

cbuffer UserData : register(b0, space0)
{
    uint4 ud[3];
};

static const uint BIN_RECORD_BYTES = 116u;
static const uint CLASS_SHIFT = 22u;
static const uint CLASS_ARGS_BYTES = 32u;

uint rays_of(uint table, uint at, uint bin)
{
    Buffer<float4> counts = ResourceDescriptorHeap[table_slot(table, at)];
    return asuint(counts[min(bin, ELEMENT_INDEX_MAX)].x);
}

// The class of a bin. The last two bins are not materials: they have the last two classes.
uint class_of(uint table, uint bin, uint bins, uint classes)
{
    if (bin == bins - 1u)
    {
        return classes - 1u;
    }
    if (bin == bins - 2u)
    {
        return classes - 2u;
    }
    const uint word = table_word(table, 0x480u);
    ByteAddressBuffer records = ResourceDescriptorHeap[raw_view_slot(word)];
    return records.Load(raw_at(raw_view_base(word), bin * BIN_RECORD_BYTES)) >> CLASS_SHIFT;
}

// Takes `rays` of the running total at dword `which` for every lane of the wave: each lane's
// first ray.
uint take_rays(uint table, uint which, uint rays)
{
    const uint word = table_word(table, 0x40u);
    RWByteAddressBuffer totals = ResourceDescriptorHeap[raw_rw_view_slot(word)];
    const uint wave_rays = WaveActiveSum(rays);
    uint before = 0u;
    if (WaveIsFirstLane())
    {
        totals.InterlockedAdd(raw_at(raw_view_base(word), which * 4u), wave_rays, before);
    }
    return WaveReadLaneFirst(before) + WavePrefixSum(rays);
}

// Files `bin`, which holds `rays`, under its class.
void file_bin(uint table, uint args_at, uint list_at, uint bin, uint bins, uint shader_class, uint rays, uint group_rays)
{
    const uint word = table_word(table, args_at);
    RWByteAddressBuffer args = ResourceDescriptorHeap[raw_rw_view_slot(word)];
    const uint base = raw_view_base(word);
    const uint of_class = shader_class * CLASS_ARGS_BYTES;
    args.InterlockedMax(raw_at(base, of_class), (group_rays + rays - 1u) / group_rays);
    uint place;
    args.InterlockedAdd(raw_at(base, of_class + 4u), 1u, place);

    RWBuffer<float4> list = ResourceDescriptorHeap[table_slot(table, list_at)];
    list[min(place + shader_class * bins, ELEMENT_INDEX_MAX)] = asfloat(bin).xxxx;
}

[numthreads(64, 1, 1)]
void main(uint3 group : SV_GroupID, uint thread : SV_GroupIndex)
{
    const uint table_0 = ud[1].x;
    const uint table_1 = ud[1].y;
    const uint classes = ud[1].z;
    const uint group_rays = ud[1].w;
    const bool two_sets = ud[2].x != 0u;
    const uint bins = ud[2].y;

    const uint bin = (group.x + ud[2].z) * 64u + thread;
    if (bin >= bins)
    {
        return;
    }
    const uint shader_class = class_of(table_0, bin, bins, classes);

    const uint rays = rays_of(table_1, 0x20u, bin);
    const uint first = take_rays(table_1, 0u, rays);
    RWBuffer<float4> firsts = ResourceDescriptorHeap[table_slot(table_1, 0xe0u)];
    firsts[min(bin, ELEMENT_INDEX_MAX)] = asfloat(first).xxxx;
    if (rays != 0u)
    {
        file_bin(table_1, 0x80u, 0x100u, bin, bins, shader_class, rays, group_rays);
    }

    if (two_sets)
    {
        const uint rays_2 = rays_of(table_1, 0x00u, bin);
        const uint first_2 = take_rays(table_1, 1u, rays_2);
        RWBuffer<float4> firsts_2 = ResourceDescriptorHeap[table_slot(table_1, 0xa0u)];
        firsts_2[min(bin, ELEMENT_INDEX_MAX)] = asfloat(first_2).xxxx;
        if (rays_2 != 0u)
        {
            file_bin(table_1, 0xc0u, 0x60u, bin, bins, shader_class, rays_2, group_rays);
        }
    }
}
