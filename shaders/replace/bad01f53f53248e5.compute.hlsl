// bad01f53f53248e5, compute: CS_MaterialTilesInitial. For every tile of 16 x 16 pixels: which materials are in it, whether
// its light needs shadow rays, and the list the tile goes to; for every 8 x 8 pixels the range of the shadow's depth slices.
//
// Written from the console listing. A group is one tile, 64 threads, a thread 2 x 2 pixels. A thread:
//   - gathers depth, material, shade and roughness of its four pixels;
//   - a pixel with a depth has a class by its material (32 of them). Its shadow is known (turned away from the sun, or
//     masked by the picture of 16 rows a texel), or needs a ray: then the pixel's own code goes to a target;
//   - the tile gets the materials' bits, a word that says "all known", "rays", and its place in one of two lists;
//   - each quarter of the tile gets the bits of the depth slices its pixels lie in and the least and greatest entry of the
//     table by depth.
//
// What it does differently: the console's group is one wave of 64 lanes, and its lanes read a first lane's value for every
// constant they use behind a branch. The translation makes a host wave's 32 lanes meet the other 32 at each of these: 61
// barriers. All of those values are constants of the group. What the two waves do have to tell each other is three
// words, once: each wave adds its own up and puts them in group memory, and there is one barrier. A quarter of the tile lies
// within one wave (rows 0 to 3 or 4 to 7), so its bits and bounds are wave operations alone.
// The class is a table and not 26 tests in a row; the roughness is gathered only where a class asks for it; the two rows of a
// thread's pixels share the mask's texel (it holds 16 rows).
//
// The threads of a wave have to be 32 in a row (crates/larp-gpu/src/waverows.rs, NATIVES_ON_ROWS: refused on a card where they are not).
//
// Compared on four recorded moments (with constants of a later recording, the first ones were lost) and on six more with
// shaken constants, direct and plain form: seven of the eight targets hold the translation's words; the eighth is the
// lists, whose order an atomic hands out: the same words in each list, and the counters are equal.
// Outside the game, RTX 4080 SUPER, ms a dispatch: the translation 0.048 to 0.052, direct 0.024 to 0.029, plain 0.026 to 0.031.
//
// Interface (the translation's): user data b0 space0 (dword 4 table 0, 5 table 1); t252, t253 space1; one sampler.
#include "view_heap_layout.hlsli"
#include "table_constants.hlsli"

// The constant views the translation reads through root views of their own: register, the table's root parameter, the
// entry, the end of the bytes read.
LARP_DIRECT_VIEW(128, 1, 12, 88);       // table 1 +0x180: the lens
LARP_DIRECT_VIEW(129, 0, 177, 2524);    // table 0 +0x1620: the frame's constants
LARP_DIRECT_VIEW(130, 0, 178, 224);     // table 0 +0x1640: the ray lists'
LARP_DIRECT_VIEW(131, 1, 11, 144);      // table 1 +0x160: the shadow map's
LARP_DIRECT_VIEW(132, 1, 13, 284);      // table 1 +0x1a0: the pass's switches

#include "table_views.hlsli"
#include "console_float.hlsli"
#include "view_bytes.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };

SamplerState gather_sampler : register(s0, space0);

#define lmul mul_legacy_flat
#define lmulk mul_legacy_k

Bytes constants_view(uint word)
{
    ByteAddressBuffer view = ResourceDescriptorHeap[constants_slot(word)];
    Bytes b;
    b.view = view;
    b.first = constants_base(word);
    return b;
}
Bytes buffer_view(uint word)
{
    ByteAddressBuffer view = ResourceDescriptorHeap[raw_view_slot(word)];
    Bytes b;
    b.view = view;
    b.first = raw_view_base(word);
    return b;
}
#ifdef LARP_DIRECT_CONSTANTS
Bytes direct_view(ByteAddressBuffer view)
{
    Bytes b;
    b.view = view;
    b.first = 0u;
    return b;
}
#define CONSTANTS(register_, table_, at_) direct_view(larp_direct_##register_)
#else
#define CONSTANTS(register_, table_, at_) constants_view(table_word(table_, at_))
#endif
uint at_byte(Bytes b, uint offset)
{
    const uint at = b.first + offset;
    return min(at < b.first ? offset : at, VIEW_MAX_BYTE);
}
float  c1(Bytes b, uint offset) { return asfloat(b.view.Load(at_byte(b, offset))); }
float2 c2(Bytes b, uint offset) { return asfloat(b.view.Load2(at_byte(b, offset))); }
float4 c4(Bytes b, uint offset) { return asfloat(b.view.Load4(at_byte(b, offset))); }
uint   u1(Bytes b, uint offset) { return b.view.Load(at_byte(b, offset)); }
uint2  u2(Bytes b, uint offset) { return b.view.Load2(at_byte(b, offset)); }

// 1 / x, an infinity without its sign (v_cmp_class 0x204 and a select).
float rcp_inf_up(float x)
{
    const float r = rcp_(x);
    return select((asuint(r) & 0x7fffffffu) == 0x7f800000u, abs(r), r);
}

// ---- The classes, a word a material (the material is the picture's fourth channel, 0 to 31; 0x3bc-0x5b0).
static const uint CLASS_LIT_ALWAYS = 0x400u;        // no ray: taken as lit
static const uint CLASS_BY_DISTANCE = 0x1000u;      // rays outside a range of distances only
static const uint CLASS_BY_RECORD = 0x21000u;       // both bits: ... and inside it by the material's record
static const uint CLASS_OWN_LIST = 0x10u;           // its rays have a code and a tile bit of their own
static const uint CLASS_NO_FLAG = 0x2400u;
static const uint CLASS_FLAG = 0x40018u;            // the tile goes to the second list
static const uint CLASS_OF_MATERIAL[32] = {
    0u, 1u, 4u, 2u, 0x40u, 0x10u, 0x80u, 8u, 0x1000u, 0x200u, 0x4000u, 0x8000u, 0x18000u, 5u, 0x8001u, 0x18001u,
    3u, 0x1001u, 12u, 44u, 10u, 0x422u, 0x622u, 0x240u, 0x8040u, 0x8200u, 0x21000u, 0x21010u, 0x40000u, 0x2020u, 0u, 0u
};

// A pixel's code in the target of the shadow rays, over 65535.
static const uint CODE_RAY = 0u;
static const uint CODE_LIT = 30u;
static const uint CODE_MASKED = 60u;
static const uint CODE_ALL_TRACED = 90u;
static const uint CODE_OWN_LIST = 5u;               // added

// What a wave tells the other: x the materials' bits, y whether the tile goes to the second list, z the pixels that are lit, and
// from bit 16 on the masked ones.
groupshared uint3 wave_part[2];

[WaveSize(32)]
[numthreads(64, 1, 1)]
void main(uint3 group : SV_GroupID, uint index : SV_GroupIndex)
{
    const uint table0 = ud[1].x;
    const uint table1 = ud[1].y;
    const Bytes lens = CONSTANTS(128, table1, 0x180u);
    const Bytes frame = CONSTANTS(129, table0, 0x1620u);
    const Bytes ray_lists = CONSTANTS(130, table0, 0x1640u);
    const Bytes shadow_map = CONSTANTS(131, table1, 0x160u);
    const Bytes switches = CONSTANTS(132, table1, 0x1a0u);
    const Bytes view = buffer_view(table_word(table1, 0x20u));
    const Bytes rules = buffer_view(table_word(table0, 0x300u));

    const uint2 at = (group.xy << 3u) + uint2(index & 7u, index >> 3u);     // the thread's 2 x 2 pixels
    const uint2 corner = at << 1u;

    // ---- Constants of the group.
    const float4 size = c4(view, 0x44u);                    // the picture's size, and one over it
    const float2 planes = c2(view, 0x34u);                  // the near and the far plane
    const float plane_product = lmul(planes.y, planes.x);
    const float plane_span = fsub(planes.y, planes.x);
    const uint2 slices = u2(rules, 0x514u);                 // x how many depth slices, y the pixels a side of their tiles
    const float2 all_traced_by = c2(rules, 0x648u);
    // Every pixel takes a ray: the two switches of the ray count.
    const bool all_traced = 0.999f > all_traced_by.x || 0.001f < all_traced_by.y;
    const float2 near_range = float2(c1(rules, 0x668u), c1(rules, 0x670u));
    const uint2 slice_tile = corner / slices.y;

    // Whether a class that goes by its record may leave the ray out here (0x198-0x318): the shadow map has nothing, or the
    // light grid's bit of the tile is off.
    bool record_asks = false;
    [branch]
    if (c1(rules, 0x658u) == 1.0f || int(c1(shadow_map, 0x8cu)) == 0)   // both are floats (0x140, 0x1d0)
    {
        record_asks = true;
    }
    else
    {
        const float4 bounds = c4(buffer_view(table_word(table1, 0x00u)), 0x12cu);
        record_asks = 0.0001f > vmax(vmax(vmax(bounds.x, bounds.y), bounds.z), bounds.w);
    }
    [branch]
    if ((u1(switches, 0x118u) & 1u) != 0u)
    {
        const uint2 grid = (uint2(size.xy) + 15u) >> 4u;
        Buffer<float4> tile_bits = ResourceDescriptorHeap[table_slot(table0, 0x80u)];
        const uint bits = asuint(tile_bits[min(grid.x * group.y + group.x + ((grid.y * grid.x) << 1u), ELEMENT_INDEX_MAX)].x);
        record_asks = record_asks || (bits & 1u) == 0u;
    }
    // The tile is left out as a whole.
    bool left_out = false;
    [branch]
    if (u1(frame, 0x9d8u) != 0u)
    {
        Texture2D<float4> skipped = ResourceDescriptorHeap[table_slot(table0, 0x680u)];
        left_out = asuint(skipped.Load(int3(group.xy, 0)).x) != 0u;
    }

    // ---- The four pixels: a gather's x is below left, y below right, z above right, w above left.
    const float2 uv = float2(mul_legacy_by(fadd(size.z, size.z), fadd(0.5f, float(at.x))),
                             mul_legacy_by(fadd(size.w, size.w), fadd(0.5f, float(at.y))));
    Texture2D<float4> depth_picture = ResourceDescriptorHeap[table_slot(table0, 0xf80u)];
    Texture2D<float4> material_picture = ResourceDescriptorHeap[table_slot(table0, 0x920u)];
    Texture2D<float4> shade_picture = ResourceDescriptorHeap[table_slot(table0, 0xda0u)];
    Texture2D<float4> mask_picture = ResourceDescriptorHeap[table_slot(table0, 0x7a0u)];
    const float4 depths = abs(depth_picture.GatherRed(gather_sampler, uv));
    const float4 materials = material_picture.GatherAlpha(gather_sampler, uv);
    const float4 shades = shade_picture.GatherAlpha(gather_sampler, uv);
    // The mask: a texel holds 16 rows of a column, so both rows of the thread are in the same two texels.
    const uint2 mask_last = u2(rules, 0x384u) - 1u;
    const uint mask_row = min(mask_last.y, at.y >> 3u);
    const uint2 masks = uint2(asuint(mask_picture.Load(int3(min(mask_last.x, corner.x), mask_row, 0)).x),
                              asuint(mask_picture.Load(int3(min(mask_last.x, corner.x + 1u), mask_row, 0)).x));
    const float turned = rcp_inf_up(fmad(asfloat(0x3f010101u), 1.0f, fneg(f16tof32(u1(buffer_view(table_word(table0, 0x2c0u)), 0x1f8u) >> 16u))));
    const float lens_y = c1(lens, 0x54u);

    // ---- Each pixel's class, and whether its shadow is known.
    uint material_bits = 0u;
    uint second_list = 0u;
    uint counts = 0u;                                       // lit, and from bit 16 on masked
    float4 distance;                                        // along the view, of each pixel
    [unroll]
    for (uint i = 0u; i < 4u; i += 1u)
    {
        const uint2 pixel = corner + uint2((i == 1u || i == 2u) ? 1u : 0u, i < 2u ? 1u : 0u);
        const float depth = depths[i];
        const float linear_depth = fmad(plane_span, depth, planes.x);
        distance[i] = lmul(plane_product, rcp_(linear_depth));

        [branch]
        if (0.0f < depth && !left_out)                      // (a depth that is no number is left out, as on the console)
        {
            const uint material = 31u & uint(lmulk(materials[i], 255.0f));
            const uint kind = CLASS_OF_MATERIAL[material];
            const float lit = clamp01(fmul(turned, fsub(1.0f, shades[i])));
            const bool masked = ((masks[pixel.x & 1u] >> (pixel.y & 15u)) & 1u) != 0u;
            const bool is_lit = !masked && ((kind & CLASS_LIT_ALWAYS) != 0u || 0.0f < lit);
            counts += (masked ? 0x10000u : 0u) + (is_lit ? 1u : 0u);

            // 0x69c-0x970: does it take a ray?
            bool traced = all_traced;
            [branch]
            if (!all_traced && (kind & CLASS_BY_DISTANCE) != 0u)
            {
                traced = true;
                const float scaled = lmul(plane_product, rcp_(lmul(lens_y, lmul(size.y, linear_depth))));
                [branch]
                if (near_range.y >= scaled && near_range.x <= scaled)
                {
                    traced = false;
                    [branch]
                    if ((kind & CLASS_BY_RECORD) == CLASS_BY_RECORD)
                    {
                        // The material's record says whether its light goes through.
                        Texture2D<float4> record_picture = ResourceDescriptorHeap[table_slot(table0, 0xbc0u)];
                        const uint number = uint(lmulk(record_picture.GatherAlpha(gather_sampler, uv)[i], 255.0f));
                        const uint record = (kind & CLASS_OWN_LIST) == 0u ? number : (number & 15u);
                        const Bytes records = constants_view(table_word(table0, 0x16a0u));
                        const bool see_through = u1(records, (2u + record * 3u) * 16u + 4u) == 1u;
                        const bool open = !masked && !(see_through && 0.3f < lit);
                        Texture2D<float4> occupied = ResourceDescriptorHeap[table_slot(table1, 0x40u)];
                        traced = !open || (record_asks && asuint(occupied.Load(int3(slice_tile, 0)).x) == 0u);
                    }
                }
            }
            const uint own_list = (kind & CLASS_OWN_LIST) != 0u ? CODE_OWN_LIST : 0u;
            [branch]
            if (traced)
            {
                const uint code = (masked ? CODE_MASKED : is_lit ? CODE_LIT : all_traced ? CODE_ALL_TRACED : CODE_RAY) + own_list;
                RWTexture2D<float4> codes = ResourceDescriptorHeap[table_slot(table1, 0xa0u)];
                codes[pixel] = fmul(asfloat(0x37800080u), float(code));
            }
            const uint bit = traced ? own_list : material;
            material_bits |= 1u << bit;
            second_list |= (bit != 0u && (kind & CLASS_NO_FLAG) == 0u && (kind & CLASS_FLAG) != 0u) ? 1u : 0u;
        }
    }

    // ---- The tile (0x1d40-0x203c): the two waves' words, one barrier.
    const uint wave = WaveReadLaneFirst(index) >> 5u;
    const uint3 part = uint3(WaveActiveBitOr(material_bits), WaveActiveBitOr(second_list), WaveActiveSum(counts));
    if (WaveIsFirstLane())
    {
        wave_part[wave] = part;
    }
    GroupMemoryBarrierWithGroupSync();
    [branch]
    if (index == 0u)
    {
        const uint3 a = wave_part[0];
        const uint3 b = wave_part[1];
        const uint list = a.y | b.y;
        const uint sum = a.z + b.z;
        const uint lit_pixels = sum & 0xffffu;
        const uint masked_pixels = sum >> 16u;
        RWTexture2D<float4> tile_materials = ResourceDescriptorHeap[table_slot(table1, 0xe0u)];
        tile_materials[group.xy] = asfloat(a.x | b.x);
        // 1 rays (8: all of them), 2 some pixel lit, 4 some pixel masked.
        const uint rays = 256u - masked_pixels == lit_pixels ? 0u : all_traced ? 8u : 1u;
        RWTexture2D<float4> tile_word = ResourceDescriptorHeap[table_slot(table1, 0x140u)];
        tile_word[group.xy] = asfloat(rays | (lit_pixels != 0u ? 2u : 0u) | (masked_pixels != 0u ? 4u : 0u));

        // The list: its counter counts threads, 4 or 8 a tile.
        const uint shift = u1(ray_lists, 0xdcu) != 0u ? 2u : 3u;
        const uint counter_word = table_word(table1, 0x60u);
        RWByteAddressBuffer counters = ResourceDescriptorHeap[raw_rw_view_slot(counter_word)];
        uint place;
        counters.InterlockedAdd(raw_at(raw_view_base(counter_word), list << 5u), 1u << shift, place);
        const uint2 grid = (uint2(size.xy) + 15u) >> 4u;
        RWBuffer<float4> lists = ResourceDescriptorHeap[table_slot(table1, 0x80u)];
        lists[min(grid.x * list * grid.y + (place >> shift), ELEMENT_INDEX_MAX)] = asfloat((at.y << 17u) | (at.x << 1u));
    }

    // ---- The quarter (0x2044-0x2360): the shadow's depth slices its 16 pixels lie in.
    Buffer<float4> by_depth = ResourceDescriptorHeap[table_slot(table0, 0x180u)];
    Texture2D<float4> tile_range = ResourceDescriptorHeap[table_slot(table0, 0xc00u)];
    const float farthest = f16tof32(asuint(by_depth[1024u].x) & 0xffffu);
    const float inv_reach = rcp_(med3_flat(tile_range.Load(int3(slice_tile, 0)).y, planes.x, farthest));
    const float inv_farthest = rcp_(farthest);
    uint slice_bits = 0u;
    uint least = 0xffffu;
    uint greatest = 0u;
    [unroll]
    for (uint k = 0u; k < 4u; k += 1u)
    {
        const uint2 entry = asuint(by_depth[min(uint(fmul(1024.0f, clamp01(fmul(distance[k], inv_farthest)))), 1023u)].xy);
        least = min(least, entry.x);
        greatest = max(greatest, entry.y);
        const uint slice = min(slices.x - 1u, uint(fmul(float(slices.x), clamp01(fmul(distance[k], inv_reach)))));
        slice_bits |= (distance[k] <= farthest ? 1u : 0u) << (slice & 31u);
    }
    const bool left = (index & 4u) == 0u;
    const uint2 bits_of = uint2(WaveActiveBitOr(left ? slice_bits : 0u), WaveActiveBitOr(left ? 0u : slice_bits));
    const uint2 least_of = uint2(WaveActiveMin(left ? least : 0xffffu), WaveActiveMin(left ? 0xffffu : least));
    const uint2 greatest_of = uint2(WaveActiveMax(left ? greatest : 0u), WaveActiveMax(left ? 0u : greatest));
    [branch]
    if ((index & 27u) == 0u)                                // the first thread of each quarter
    {
        const uint2 quarter = at >> 2u;
        const uint side = left ? 0u : 1u;
        RWTexture2D<float4> slice_target = ResourceDescriptorHeap[table_slot(table1, 0xc0u)];
        RWTexture2D<float4> least_target = ResourceDescriptorHeap[table_slot(table1, 0x100u)];
        RWTexture2D<float4> greatest_target = ResourceDescriptorHeap[table_slot(table1, 0x120u)];
        slice_target[quarter] = asfloat(bits_of[side]);
        least_target[quarter] = asfloat(least_of[side]);
        greatest_target[quarter] = asfloat(greatest_of[side]);
    }
}
