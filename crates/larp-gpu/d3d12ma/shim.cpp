// The layer's use of D3D12 Memory Allocator (D3D12MemAlloc.h, D3D12MemAlloc.cpp: AMD's, v3.3.0, as
// released; LICENSE.txt, NOTICES.txt), as C functions for `larp_gpu::texheap`.
//
// A texture is placed in a piece of a heap of one of five pools of the allocator's: by what the heap
// may hold (textures that are targets, and those that are not: as the lowest heap tier wants them),
// the textures placed on 4 KiB apart from the others (below), and a mip handle's texture apart from
// the rest (`mip`). A mip handle's texture is the one kind the layer can let go or move when it
// likes: the kept ones are a cache (`larp_gpu::mips`), and the shown ones only slots name. Placed
// among textures the title holds for long, the cache's textures left no heap that held them alone,
// so dropping them gave nothing back (a run of 12-07 was over its target for 16 minutes with 3.6 GB
// of kept textures spread over 95 heaps).
// The pools have a fixed heap size. That is what keeps the allocator's own budget rule out: in its
// default pools, and in a pool that sizes its heaps itself, an allocation made while the process is
// over the system's budget gets a heap of its own before the heaps there are looked at
// (`CalcAllocationParams`, `AllocateMemory`), so their free space is never taken again and every
// texture is a heap. A pool with a fixed heap size has no such path. Whether a pool may make a heap
// is the caller's word (`grow`).
//
// A small texture is placed on 4 KiB where the host allows it (`on_4k`): at the default alignment
// every texture takes a multiple of 64 KiB, and most streamed textures are smaller than that. The
// allocator asks for it only on its own `CreateResource` path, which would own the texture; here
// the caller's `AllocateMemory` is given the sizes the device answers. These textures have heaps of
// their own: tens of thousands of pieces of a few KiB, taken and given back among pieces of
// megabytes, leave free space in which no large texture fits, and a heap is then made for one with
// hundreds of megabytes free (a drive as a Series S: 12 heaps made so with 600 to 870 MB free).
//
// The piece is the texture's private data, so it goes back to the allocator when the host destroys
// the texture, whoever held it last.
//
// Compaction (LarpCity PR #5691, as VODKA 3fa131b carries it, skuza-oss): the counts of each heap
// below also name its pool, so the layer can find the heaps of the pools that hold little
// (`larp_d3d12ma_sparse`) and place a texture like one of theirs in the free space of a fuller heap
// of the same pool (`larp_d3d12ma_relocate`, never a new heap); `larp_gpu::mips` copies it there
// on the card and lets the old one go, and the sparse heap empties. No exception leaves those
// functions: they are called from Rust, where one unwound across the boundary ends the process.
#include "D3D12MemAlloc.h"

#include <algorithm>
#include <atomic>
#include <cstring>
#include <mutex>
#include <new>
#include <shared_mutex>
#include <unordered_map>
#include <vector>

// {5C2E8E1B-93F4-4B0C-A6D1-3E7F0B2A9C44}
static const GUID PIECE = { 0x5c2e8e1b, 0x93f4, 0x4b0c, { 0xa6, 0xd1, 0x3e, 0x7f, 0x0b, 0x2a, 0x9c, 0x44 } };

// The bytes of the pieces taken in each heap of the pools, so that the caller can tell which heaps a
// set of textures fills alone (`larp_d3d12ma_heap_bytes`): a heap goes back to the system only when it
// is empty. A piece of a heap of its own (a committed allocation) is not counted: its heap is none.
// Each heap's pool is kept beside its bytes, for the compaction (LarpCity PR #5691).
struct Live {
    UINT64 taken;
    int pool;
};
static std::mutex LIVE_LOCK;
static std::unordered_map<ID3D12Heap*, Live>* LIVE = new std::unordered_map<ID3D12Heap*, Live>();

// Throws `std::bad_alloc` where the map cannot grow; nothing is counted then.
static void live_add(ID3D12Heap* heap, UINT64 bytes, int pool) {
    if (!heap) return;
    std::lock_guard<std::mutex> lock(LIVE_LOCK);
    Live& live = (*LIVE)[heap];
    live.taken += bytes;
    live.pool = pool;
}

static void live_sub(ID3D12Heap* heap, UINT64 bytes) {
    if (!heap) return;
    std::lock_guard<std::mutex> lock(LIVE_LOCK);
    auto it = LIVE->find(heap);
    if (it == LIVE->end()) return;
    it->second.taken = it->second.taken > bytes ? it->second.taken - bytes : 0;
    if (it->second.taken == 0) LIVE->erase(it);
}

static UINT64 live_bytes(ID3D12Heap* heap) {
    std::lock_guard<std::mutex> lock(LIVE_LOCK);
    auto it = LIVE->find(heap);
    return it == LIVE->end() ? 0 : it->second.taken;
}

// The texture's private data: it holds the piece and counts it out of its heap when the texture goes.
struct Holder final : IUnknown {
    std::atomic<ULONG> refs{1};
    D3D12MA::Allocation* piece;
    ID3D12Heap* heap;
    UINT64 bytes;
    // The pool it is of; -1: a heap of its own.
    int pool;

    // Throws where its count cannot be kept (`live_add`): the piece is then the caller's still.
    Holder(D3D12MA::Allocation* p, int in) : piece(p), heap(p->GetHeap()), bytes(p->GetSize()), pool(in) {
        live_add(heap, bytes, pool);
    }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** out) override {
        if (riid == __uuidof(IUnknown)) {
            *out = static_cast<IUnknown*>(this);
            AddRef();
            return S_OK;
        }
        *out = nullptr;
        return E_NOINTERFACE;
    }
    ULONG STDMETHODCALLTYPE AddRef() override { return ++refs; }
    ULONG STDMETHODCALLTYPE Release() override {
        const ULONG left = --refs;
        if (left == 0) {
            live_sub(heap, bytes);
            piece->Release();
            delete this;
        }
        return left;
    }
};

struct Heaps {
    D3D12MA::Allocator* allocator;
    // [0] textures that are no targets, [1] targets, [2] textures placed on 4 KiB (no targets); a mip
    // handle's texture: [3] at the default alignment, [4] on 4 KiB (never targets).
    D3D12MA::Pool* pools[5];
    UINT64 block;
};

static D3D12_HEAP_FLAGS holds(int target) {
    return target ? D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES : D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES;
}

// The allocator and its pools of heaps of `block` bytes. `target_priority`: the WDDM residency
// priority of the heaps of the pool of targets (`larp_gpu::residency`), set by the allocator on
// each heap it makes there; 0 for none. The other pools' heaps hold streamed textures and the mip
// handles' cache, left at the default to be paged out first. (Residency tiers from larpcity/larp
// 6308c71 (#1450), GPL-3.0-or-later.)
extern "C" HRESULT larp_d3d12ma_create(ID3D12Device* device, IDXGIAdapter* adapter, UINT64 block,
                                       UINT32 target_priority, Heaps** heaps) {
    *heaps = nullptr;
    D3D12MA::ALLOCATOR_DESC desc = {};
    desc.pDevice = device;
    desc.pAdapter = adapter;
    // A heap is not zeroed at its making: a piece holds what the texture before it held anyway.
    desc.Flags = D3D12MA::ALLOCATOR_FLAG_DEFAULT_POOLS_NOT_ZEROED;
    Heaps made = {};
    made.block = block;
    HRESULT hr = D3D12MA::CreateAllocator(&desc, &made.allocator);
    for (int i = 0; SUCCEEDED(hr) && i < 5; ++i) {
        D3D12MA::POOL_DESC pool = {};
        pool.HeapProperties.Type = D3D12_HEAP_TYPE_DEFAULT;
        pool.HeapFlags = holds(i == 1) | D3D12MA_RECOMMENDED_HEAP_FLAGS;
        pool.BlockSize = block;
        if (i == 1)
            pool.ResidencyPriority = static_cast<D3D12_RESIDENCY_PRIORITY>(target_priority);
        hr = made.allocator->CreatePool(&pool, &made.pools[i]);
    }
    if (FAILED(hr)) {
        for (D3D12MA::Pool* pool : made.pools)
            if (pool) pool->Release();
        if (made.allocator) made.allocator->Release();
        return hr;
    }
    *heaps = new Heaps(made);
    return S_OK;
}

// The most a texture takes at the default alignment for the small alignment to be asked for it.
// The host allows 4 KiB for a texture whose most detailed level is 64 KiB at most, and such a
// texture with all its levels takes under 128 KiB; the device says whether one asked is allowed.
static const UINT64 SMALL_MOST = 128 << 10;

// DirectX-Headers exposes the COM return buffer explicitly on Windows GNU.
static D3D12_RESOURCE_ALLOCATION_INFO ask_device(ID3D12Device* device, const D3D12_RESOURCE_DESC* desc) {
#if defined(_MSC_VER) || !defined(_WIN32)
    return device->GetResourceAllocationInfo(0, 1, desc);
#else
    D3D12_RESOURCE_ALLOCATION_INFO info;
    return *device->GetResourceAllocationInfo(&info, 0, 1, desc);
#endif
}

namespace D3D12MA {
// D3D12MemAlloc.cpp: the TLSF worst-case search narrowed to the lists that can hold the allocation.
extern std::atomic<bool> g_LarpTlsfNarrowSearch;
}

// `larp_d3d12ma_options`' flags. The device's answers kept by description, and the narrowed search:
// from VODKA a3afc7a (skuza-oss, adapted there from iPixzl/larp), GPL-3.0-or-later.
static const UINT32 LARP_D3D12MA_INFO_CACHE = 1;
static const UINT32 LARP_D3D12MA_NARROW_SEARCH = 2;

// A description as a key: every field, no padding.
struct InfoKey {
    UINT64 words[6];
    bool operator==(const InfoKey& other) const { return std::memcmp(words, other.words, sizeof words) == 0; }
};

struct InfoKeyHash {
    size_t operator()(const InfoKey& key) const {
        UINT64 h = 0xcbf29ce484222325ull;
        for (UINT64 w : key.words) {
            h ^= w;
            h *= 0x100000001b3ull;
            h ^= h >> 29;
        }
        return static_cast<size_t>(h);
    }
};

static InfoKey key_of(const D3D12_RESOURCE_DESC* d) {
    InfoKey k;
    k.words[0] = static_cast<UINT64>(d->Dimension) | static_cast<UINT64>(d->Layout) << 32;
    k.words[1] = d->Alignment;
    k.words[2] = d->Width;
    k.words[3] = static_cast<UINT64>(d->Height) | static_cast<UINT64>(d->DepthOrArraySize) << 32 |
                 static_cast<UINT64>(d->MipLevels) << 48;
    k.words[4] = static_cast<UINT64>(d->Format) | static_cast<UINT64>(d->Flags) << 32;
    k.words[5] = static_cast<UINT64>(d->SampleDesc.Count) | static_cast<UINT64>(d->SampleDesc.Quality) << 32;
    return k;
}

// The most descriptions kept; past it the cache starts again. One device a run: the answers hold.
static const size_t INFO_KEPT = 16384;
static std::atomic<bool> g_info_cache{false};
static std::shared_mutex g_info_lock;
// Never destroyed (as `LIVE`): a texture made while the process exits finds it still there.
static auto* g_infos = new std::unordered_map<InfoKey, D3D12_RESOURCE_ALLOCATION_INFO, InfoKeyHash>();

// Set before `larp_d3d12ma_create`.
extern "C" void larp_d3d12ma_options(UINT32 flags) {
    g_info_cache.store((flags & LARP_D3D12MA_INFO_CACHE) != 0, std::memory_order_relaxed);
    D3D12MA::g_LarpTlsfNarrowSearch.store((flags & LARP_D3D12MA_NARROW_SEARCH) != 0, std::memory_order_relaxed);
}

// What `desc` takes: kept by description with the cache (answers the device refused are not kept).
static D3D12_RESOURCE_ALLOCATION_INFO allocation_info(ID3D12Device* device, const D3D12_RESOURCE_DESC* desc) {
    if (!g_info_cache.load(std::memory_order_relaxed)) return ask_device(device, desc);
    const InfoKey key = key_of(desc);
    {
        std::shared_lock<std::shared_mutex> read(g_info_lock);
        auto found = g_infos->find(key);
        if (found != g_infos->end()) return found->second;
    }
    const D3D12_RESOURCE_ALLOCATION_INFO info = ask_device(device, desc);
    if (info.SizeInBytes == UINT64_MAX) return info;
    try {
        std::unique_lock<std::shared_mutex> write(g_info_lock);
        if (g_infos->size() >= INFO_KEPT) g_infos->clear();
        g_infos->emplace(key, info);
    } catch (...) {
        // Not kept: asked again next time.
    }
    return info;
}

// Whether two descriptions are one key of the cache: for the layer's tests.
extern "C" int larp_d3d12ma_info_key_equal(const D3D12_RESOURCE_DESC* a, const D3D12_RESOURCE_DESC* b) {
    return key_of(a) == key_of(b) ? 1 : 0;
}

// What `desc` takes placed on 4 KiB, where that is allowed and is less than `whole` (what it takes
// at the default alignment): `desc` then names that alignment, as the placed texture's description
// must. Not for a target (the host allows those only the default) nor a texture of several samples.
// A host that cannot place on 4 KiB answers with the default alignment, with a size made larger so
// that it can align the texture itself (vkd3d-proton, where the driver wants more), or with no
// size: each leaves `desc` as it was.
static bool on_4k(ID3D12Device* device, D3D12_RESOURCE_DESC* desc, D3D12_RESOURCE_ALLOCATION_INFO* whole) {
    if (whole->SizeInBytes > SMALL_MOST || desc->Alignment != 0 || desc->SampleDesc.Count != 1 ||
        desc->Layout != D3D12_TEXTURE_LAYOUT_UNKNOWN || desc->Dimension == D3D12_RESOURCE_DIMENSION_BUFFER ||
        (desc->Flags & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)))
        return false;
    desc->Alignment = D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT;
    const D3D12_RESOURCE_ALLOCATION_INFO on = allocation_info(device, desc);
    if (on.SizeInBytes != UINT64_MAX && on.Alignment == D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT &&
        on.SizeInBytes < whole->SizeInBytes) {
        *whole = on;
        return true;
    }
    desc->Alignment = 0;
    return false;
}

// A texture of `desc` in `state` placed at `piece` of `pool` (-1: a heap of its own), which it holds
// from then on; the piece is given back where the texture cannot be made.
static HRESULT made_at(ID3D12Device* device, D3D12MA::Allocation* piece, int pool, const D3D12_RESOURCE_DESC* desc,
                       D3D12_RESOURCE_STATES state, ID3D12Resource** texture) {
    *texture = nullptr;
    HRESULT hr = device->CreatePlacedResource(piece->GetHeap(), piece->GetOffset(), desc, state, nullptr, IID_PPV_ARGS(texture));
    // The holder takes the piece: the texture holds the holder now; where it does not, this gives the
    // piece back.
    Holder* holder = nullptr;
    try {
        holder = new Holder(piece, pool);
    } catch (...) {
        // A constructor that throws counts nothing: the piece is still ours to give back.
        if (*texture) {
            (*texture)->Release();
            *texture = nullptr;
        }
        piece->Release();
        return E_OUTOFMEMORY;
    }
    if (SUCCEEDED(hr)) hr = (*texture)->SetPrivateDataInterface(PIECE, holder);
    holder->Release();
    if (FAILED(hr) && *texture) {
        (*texture)->Release();
        *texture = nullptr;
    }
    return hr;
}

// A texture of `desc` in `state`, placed in a piece of `info`'s size and alignment (what the device
// answered for `desc`) of a heap, of the pool of the textures on 4 KiB with `on_small`, of a mip
// handle's pools with `mip`; `how` as `larp_d3d12ma_texture`'s, without the 4.
static HRESULT place(Heaps* heaps, ID3D12Device* device, const D3D12_RESOURCE_DESC* desc,
                     const D3D12_RESOURCE_ALLOCATION_INFO* info, bool on_small, bool mip, D3D12_RESOURCE_STATES state,
                     BOOL grow, ID3D12Resource** texture, UINT32* how) {
    *texture = nullptr;
    *how = 0;
    const int target = (desc->Flags & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)) != 0;
    D3D12MA::Allocation* piece = nullptr;
    HRESULT hr;
    int pool = -1;
    if (info->SizeInBytes > heaps->block) {
        D3D12MA::ALLOCATION_DESC own = {};
        own.HeapType = D3D12_HEAP_TYPE_DEFAULT;
        own.ExtraHeapFlags = holds(target);
        own.Flags = D3D12MA::ALLOCATION_FLAG_COMMITTED;
        hr = heaps->allocator->AllocateMemory(&own, info, &piece);
        *how = 2;
    } else {
        D3D12MA::ALLOCATION_DESC in = {};
        pool = target ? 1 : on_small ? (mip ? 4 : 2) : (mip ? 3 : 0);
        in.CustomPool = heaps->pools[pool];
        in.Flags = grow ? D3D12MA::ALLOCATION_FLAG_NONE : D3D12MA::ALLOCATION_FLAG_NEVER_ALLOCATE;
        hr = heaps->allocator->AllocateMemory(&in, info, &piece);
        if (FAILED(hr) && !grow) {
            in.Flags = D3D12MA::ALLOCATION_FLAG_NONE;
            hr = heaps->allocator->AllocateMemory(&in, info, &piece);
            *how = 1;
        }
    }
    if (FAILED(hr)) return hr;
    return made_at(device, piece, pool, desc, state, texture);
}

// A texture of `asked` in `state`, placed in a piece of a heap; `bytes` is the piece's size. With
// `grow` its pool may make a heap for it; without, it is placed in the heaps there are, and only
// where none has room is a heap made all the same (`how` 1: the texture is needed). A texture
// larger than a heap gets a heap of its own (`how` 2). `how` has 4 added for a texture placed on
// 4 KiB, and `saved` is what that took less than the default alignment would have. A texture the
// device said it places on 4 KiB and then does not is placed at the default alignment. `mip`: a mip
// handle's texture, placed in the pools of those.
extern "C" HRESULT larp_d3d12ma_texture(Heaps* heaps, ID3D12Device* device, const D3D12_RESOURCE_DESC* asked,
                                           D3D12_RESOURCE_STATES state, BOOL grow, BOOL mip, ID3D12Resource** texture,
                                           UINT64* bytes, UINT32* how, UINT64* saved) {
    *texture = nullptr;
    *how = 0;
    *saved = 0;
    D3D12_RESOURCE_DESC desc = *asked;
    const D3D12_RESOURCE_ALLOCATION_INFO whole = allocation_info(device, &desc);
    if (whole.SizeInBytes == UINT64_MAX) return E_INVALIDARG;
    D3D12_RESOURCE_ALLOCATION_INFO info = whole;
    if (on_4k(device, &desc, &info)) {
        *bytes = info.SizeInBytes;
        if (SUCCEEDED(place(heaps, device, &desc, &info, true, mip != FALSE, state, grow, texture, how))) {
            *how += 4;
            *saved = whole.SizeInBytes - info.SizeInBytes;
            return S_OK;
        }
        desc.Alignment = 0;
    }
    *bytes = whole.SizeInBytes;
    return place(heaps, device, &desc, &whole, false, mip != FALSE, state, grow, texture, how);
}

// The bytes of the allocator's heaps of the card's own memory, and those of them in pieces taken (the
// allocator's own counts; no pass over its heaps).
extern "C" void larp_d3d12ma_bytes(Heaps* heaps, UINT64* all, UINT64* taken) {
    D3D12MA::Budget own = {};
    heaps->allocator->GetBudget(&own, nullptr);
    *all = own.Stats.BlockBytes;
    *taken = own.Stats.AllocationBytes;
}

// The pools' heaps: their count and bytes, the count of those of a mip handle's textures, and how
// many of them are empty and kept (a pass over them, for a line said now and then). What
// `larp_d3d12ma_bytes` counts beyond these bytes is in heaps of one texture.
extern "C" void larp_d3d12ma_blocks(Heaps* heaps, UINT64* count, UINT64* bytes, UINT64* mip_count, UINT64* spare) {
    *count = 0;
    *bytes = 0;
    *mip_count = 0;
    *spare = 0;
    for (int i = 0; i < 5; ++i) {
        D3D12MA::Statistics s = {};
        heaps->pools[i]->GetStatistics(&s);
        *count += s.BlockCount;
        *bytes += s.BlockBytes;
        if (i >= 3) *mip_count += s.BlockCount;
        *spare += heaps->pools[i]->GetEmptyBlockCount();
    }
}

// The heap of `texture`'s piece (none: a heap of its own, or not a texture of the allocator's) and
// the piece's bytes.
extern "C" void larp_d3d12ma_heap_of(ID3D12Resource* texture, ID3D12Heap** heap, UINT64* bytes) {
    *heap = nullptr;
    *bytes = 0;
    IUnknown* data = nullptr;
    UINT size = sizeof(data);
    if (FAILED(texture->GetPrivateData(PIECE, &size, &data)) || !data) return;
    Holder* holder = static_cast<Holder*>(data);
    *heap = holder->heap;
    *bytes = holder->bytes;
    data->Release();
}

// The bytes of the pieces taken in `heap` now.
extern "C" UINT64 larp_d3d12ma_heap_bytes(ID3D12Heap* heap) {
    return live_bytes(heap);
}

// The heaps of the pools of `pools` (bit i: pool i; the targets' pool never) that hold no more
// than `most` thousandths of a heap's size, those that hold least first, at most `cap` of them into `sparse` (as `heap_of`
// gives them); `count` is how many. `free` is the free bytes of the other heaps of those pools: what
// moving the textures out of the sparse ones can take. Where the list cannot grow, none is found
// and nothing is free: the next look tries again. (LarpCity PR #5691, VODKA 3fa131b.)
extern "C" void larp_d3d12ma_sparse(Heaps* heaps, UINT32 pools, UINT64 most, UINT64* sparse, UINT64 cap, UINT64* count,
                                    UINT64* free) {
    *count = 0;
    *free = 0;
    try {
        std::vector<std::pair<UINT64, ID3D12Heap*>> found;
        UINT64 elsewhere = 0;
        const UINT64 size = heaps->block;
        {
            std::lock_guard<std::mutex> lock(LIVE_LOCK);
            for (const auto& [heap, live] : *LIVE) {
                // A target's heap is counted too; its pieces are never moved.
                if (live.pool < 0 || live.pool == 1 || !(pools & (1u << live.pool))) continue;
                if (live.taken * 1000 <= size * most) {
                    found.emplace_back(live.taken, heap);
                } else {
                    elsewhere += size - (std::min)(live.taken, size);
                }
            }
        }
        std::sort(found.begin(), found.end());
        // Written only once the list is whole: a failure above leaves the empty answer.
        for (const auto& [taken, heap] : found) {
            if (*count == cap) break;
            sparse[(*count)++] = reinterpret_cast<UINT64>(heap);
        }
        *free = elsewhere;
    } catch (...) {
        *count = 0;
        *free = 0;
    }
}

// A texture like `old` (its description and pool) in `state`, placed in the free space of a heap of
// its pool that holds at least as much as `old`'s heap: no heap is made for it. `old` is left as it
// is; the caller copies it into the new texture and lets it go. Fails (E_FAIL) where there is no
// such place, or `old` was not placed in a pool's heap (or is a target). (LarpCity PR #5691.)
static HRESULT relocate(Heaps* heaps, ID3D12Device* device, ID3D12Resource* old, D3D12_RESOURCE_STATES state,
                        ID3D12Resource** texture, UINT64* bytes) {
    IUnknown* data = nullptr;
    UINT size = sizeof(data);
    if (FAILED(old->GetPrivateData(PIECE, &size, &data)) || size != sizeof(data) || !data) return E_FAIL;
    Holder* from = static_cast<Holder*>(data);
    const int pool = from->pool;
    ID3D12Heap* const old_heap = from->heap;
    data->Release();
    if (pool < 0 || pool == 1 || !old_heap) return E_FAIL;
#if defined(_MSC_VER) || !defined(_WIN32)
    const D3D12_RESOURCE_DESC desc = old->GetDesc();
#else
    D3D12_RESOURCE_DESC desc;
    old->GetDesc(&desc);
#endif
    const D3D12_RESOURCE_ALLOCATION_INFO info = allocation_info(device, &desc);
    if (info.SizeInBytes == UINT64_MAX || info.SizeInBytes == 0) return E_FAIL;
    D3D12MA::ALLOCATION_DESC in = {};
    in.CustomPool = heaps->pools[pool];
    in.Flags = D3D12MA::ALLOCATION_FLAG_STRATEGY_MIN_MEMORY | D3D12MA::ALLOCATION_FLAG_NEVER_ALLOCATE;
    D3D12MA::Allocation* piece = nullptr;
    HRESULT hr = heaps->allocator->AllocateMemory(&in, &info, &piece);
    if (FAILED(hr)) return hr;
    // Only into a heap that holds at least as much as the one it leaves, or the move frees nothing
    // (an empty heap the pool keeps holds nothing, so is never one).
    bool denser = false;
    try {
        ID3D12Heap* const at = piece->GetHeap();
        denser = at && at != old_heap && live_bytes(at) >= live_bytes(old_heap);
    } catch (...) {
        denser = false;
    }
    if (!denser) {
        piece->Release();
        return E_FAIL;
    }
    *bytes = piece->GetSize();
    return made_at(device, piece, pool, &desc, state, texture);
}

extern "C" HRESULT larp_d3d12ma_relocate(Heaps* heaps, ID3D12Device* device, ID3D12Resource* old,
                                         D3D12_RESOURCE_STATES state, ID3D12Resource** texture, UINT64* bytes) {
    *texture = nullptr;
    *bytes = 0;
    HRESULT hr;
    try {
        hr = relocate(heaps, device, old, state, texture, bytes);
    } catch (const std::bad_alloc&) {
        hr = E_OUTOFMEMORY;
    } catch (...) {
        hr = E_FAIL;
    }
    if (FAILED(hr)) {
        *bytes = 0;
        if (*texture) {
            (*texture)->Release();
            *texture = nullptr;
        }
    }
    return hr;
}

// The bytes of the pools' empty heaps together: how many there are, which the pools keep as heaps
// empty and fill (no pass over the heaps), by the heaps' one size.
extern "C" UINT64 larp_d3d12ma_empty_bytes(Heaps* heaps) {
    UINT64 empty = 0;
    for (D3D12MA::Pool* pool : heaps->pools) empty += pool->GetEmptyBlockCount();
    return empty * heaps->block;
}

// The pool holding the heap that has been empty the longest, and when it emptied (`GetTickCount64`,
// ms); null with no empty heap. A pass over the heaps.
static D3D12MA::Pool* oldest_empty(Heaps* heaps, UINT64* since) {
    D3D12MA::Pool* oldest = nullptr;
    *since = UINT64_MAX;
    for (D3D12MA::Pool* pool : heaps->pools) {
        UINT64 at = 0;
        if (pool->GetOldestEmptySince(&at) && at < *since) {
            oldest = pool;
            *since = at;
        }
    }
    return oldest;
}

// How long, in ms, the heap that has been empty the longest has been empty, whichever pool holds
// it; 0 with none. A pass over the heaps: for a line, not a frame.
extern "C" UINT64 larp_d3d12ma_oldest_empty_ms(Heaps* heaps) {
    UINT64 since = 0;
    return oldest_empty(heaps, &since) ? GetTickCount64() - since : 0;
}

// Gives empty heaps back to the driver until the pools together hold `max_bytes` of them or fewer,
// the heap that has been empty the longest first, whichever pool holds it (the ceiling is
// `crate::cardmem`'s word, by the card's room). A pool gives no heap back when it empties: a heap
// given back the moment it emptied had a late read of the title's land in its range, so the heaps
// emptied last are the ones kept. Cheap while the pools hold no more than `max_bytes`.
extern "C" void larp_d3d12ma_keep_empty(Heaps* heaps, UINT64 max_bytes) {
    UINT64 empty = larp_d3d12ma_empty_bytes(heaps);
    while (empty > max_bytes) {
        UINT64 since = 0;
        D3D12MA::Pool* oldest = oldest_empty(heaps, &since);
        if (oldest == nullptr || !oldest->ReleaseOldestEmptyBlock()) break;
        empty -= heaps->block;
    }
}
