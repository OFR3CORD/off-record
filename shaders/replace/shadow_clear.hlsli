// The body of CS_ShadowUnifiedClearRT (eab96ed5d1684967) and CS_ShadowUnifiedClearRaster
// (0c028454b58543f0), which get the shadows' targets ready for a frame. Each pixel: its targets
// cleared, and the depth its shadow starts from: that of the second depth picture (what is seen
// through the first) where the sun's cascades do not cover it, else that of the first; between
// the two a pattern of 3 x 3 pixels decides. Each tile of 16 x 16 pixels: a word that says
// whether a pixel of it is in the list of pixels to trace, whether one starts from the second
// depth, and the greatest such depth. The first pixels clear the counters of the lists as well.
//
// Why a source of our own: a tile's 256 threads are four waves on the console and eight here.
// The translation has the two halves of each tell each other their counts, least and greatest at
// group barriers, some of them behind a branch that only a wave with a pixel of the second depth
// takes. The tile's other waves pass fewer barriers there, and the word can be put together
// before all of them have given what they found: 62 of 1,464 tiles wrong in the test. Here each
// wave leaves its two values and the first thread puts them together behind one barrier. (The
// least, which the console computes too, is not used by anything.)
//
// Needs the lanes of a wave to be 32 threads in a row of the group.
//
// The source that includes this has b0 (`ud`) and names four constant views as registers 128 to
// 131 of the direct form; it says where three of them are in table 1 (the options are in table 0):
//   CASCADES_AT, CAMERA_AT, TILES_AT;  STARTS_AT: the view the depths go to
//   FOR_RASTER for the second program: fewer targets, and a mask made of the tiles' constants
#ifndef LARP_SHADOW_CLEAR_HLSLI
#define LARP_SHADOW_CLEAR_HLSLI

#ifdef LARP_DIRECT_CONSTANTS
#define CASCADES larp_direct_128
#define OPTIONS larp_direct_129
#define CAMERA larp_direct_130
#define TILES larp_direct_131
#define AT(view, offset) (offset)
#else
struct Constants
{
    ByteAddressBuffer view;
    uint base;
};
#define AT(view, offset) raw_at(view##_base, offset)
#endif

static const uint TRACED = 1u; // a tile's flags
static const uint SECOND_DEPTH = 2u;
static const uint READY = 64u; // a pixel's

groupshared uint wave_flags[8];
groupshared float wave_depth[8];

// Times, and nothing times anything is nothing.
float times(float a, float b)
{
    precise const float product = a * b;
    return (a == 0.0 || b == 0.0) ? 0.0 : product;
}

float below_one(float x)
{
    const float part = frac(x);
    return part >= 1.0 ? asfloat(0x3f7fffffu) : part;
}

struct Cascades
{
    float3 rows[3];
    float3 scales[4];
    float3 offsets[4];
    uint fades;     // 0: every pixel starts from the second depth
    uint skip_last; // the last one does not count
    uint depth_too; // a cascade ends in depth as well
};

// How far towards the edge of a cascade the place is: 1 at its edge.
float outwards(Cascades c, uint cascade, float3 place)
{
    precise const float2 aside = abs(mad(c.scales[cascade].xy, place.xy, c.offsets[cascade].xy));
    precise const float deep = max(0.0, abs(mad(c.scales[cascade].z, place.z, c.offsets[cascade].z - 0.5)) - 0.4) * asfloat(0x40a00001u);
    const float side = max(aside.x, aside.y);
    return c.depth_too != 0u ? max(deep, side) : side;
}

// 0 where a cascade covers the place, 1 where none does.
float uncovered(Cascades c, float3 place)
{
    if (c.fades == 0u)
    {
        return 1.0;
    }
    const float three = min(1.0, min(min(outwards(c, 0u, place), outwards(c, 1u, place)), outwards(c, 2u, place)));
    const float nearest = c.skip_last != 0u ? three : min(three, outwards(c, 3u, place));
    precise const float faded = mad(nearest, asfloat(0x41855556u), -6.0);
    return saturate(faded);
}

// The pattern: nine steps from 0.1 to 0.9 in an order that moves from frame to frame.
float step_of(uint2 pixel, uint2 moved, uint turn)
{
    precise const float2 thirds = float2(moved + pixel) * asfloat(0x3eaaaaabu);
    precise const float across = below_one(thirds.x) * 3.0;
    precise const float place = mad(9.0, below_one(thirds.y), across);
    const uint which = (turn + uint(int(place))) % 9u;
    const uint order = (0x18476352u >> ((which * 4u + 28u) & 28u)) & 15u;
    return which != 0u ? asfloat(0x3dcccccdu) * float(order) : asfloat(0x3f666666u);
}

ByteAddressBuffer raw_view(uint table, uint at, out uint base)
{
    const uint word = table_word(table, at);
    base = raw_view_base(word);
    return ResourceDescriptorHeap[raw_view_slot(word)];
}

void clear_dwords(uint table, uint at, uint offset, uint count)
{
    const uint word = table_word(table, at);
    RWByteAddressBuffer view = ResourceDescriptorHeap[raw_rw_view_slot(word)];
    const uint base = raw_view_base(word);
    for (uint i = 0u; i < count; i++)
    {
        view.Store(raw_at(base, offset + i * 4u), 0u);
    }
}

[WaveSize(32)]
[numthreads(256, 1, 1)]
void main(uint3 group : SV_GroupID, uint thread : SV_GroupIndex)
{
    const uint table_0 = ud[1].x;
    const uint table_1 = ud[1].y;
    const uint2 pixel = group.xy * 16u + uint2(thread & 15u, thread >> 4u);

#ifndef LARP_DIRECT_CONSTANTS
    const uint cascades_word = table_word(table_1, CASCADES_AT);
    const uint options_word = table_word(table_0, 0x8c0u);
    const uint camera_word = table_word(table_1, CAMERA_AT);
    const uint tiles_word = table_word(table_1, TILES_AT);
    ByteAddressBuffer CASCADES = ResourceDescriptorHeap[constants_slot(cascades_word)];
    ByteAddressBuffer OPTIONS = ResourceDescriptorHeap[constants_slot(options_word)];
    ByteAddressBuffer CAMERA = ResourceDescriptorHeap[constants_slot(camera_word)];
    ByteAddressBuffer TILES = ResourceDescriptorHeap[constants_slot(tiles_word)];
    const uint CASCADES_base = constants_base(cascades_word);
    const uint OPTIONS_base = constants_base(options_word);
    const uint CAMERA_base = constants_base(camera_word);
    const uint TILES_base = constants_base(tiles_word);
#endif

    // The lists' counters, by the first pixels of the picture.
    const uint2 tiles = TILES.Load2(AT(TILES, 4u)); // all, a row
    const uint number = pixel.y * tiles.y * 16u + pixel.x;
    if (number < 25u)
    {
        const uint word = table_word(table_0, 0x7a0u);
        RWByteAddressBuffer groups = ResourceDescriptorHeap[raw_rw_view_slot(word)];
        groups.Store3(raw_at(raw_view_base(word), number * 32u), uint3(0u, 1u, 1u));
        clear_dwords(table_1, 0x20u, number * 8u, 2u);
    }
    if (number < ((tiles.x + 1023u) >> 10u))
    {
        clear_dwords(table_1, 0x40u, number * 100u, 25u);
    }

    RWTexture2D<float4> cleared = ResourceDescriptorHeap[table_slot(table_0, 0x7e0u)];
    cleared[pixel] = 0.0;
#ifdef FOR_RASTER
    RWTexture2D<uint4> mask = ResourceDescriptorHeap[table_slot(table_1, 0x60u)];
    mask[pixel] = ((TILES.Load(AT(TILES, 0u)) >> 16u) & 1u) != 0u ? 255u : 0u;
#else
    RWTexture2D<float4> cleared_1 = ResourceDescriptorHeap[table_slot(table_1, 0xa0u)];
    RWTexture2D<float4> cleared_2 = ResourceDescriptorHeap[table_slot(table_1, 0xc0u)];
    RWTexture2D<float4> cleared_3 = ResourceDescriptorHeap[table_slot(table_1, 0x60u)];
    RWTexture2D<uint4> flags_of = ResourceDescriptorHeap[table_slot(table_1, 0x80u)];
    cleared_1[pixel] = 0.0;
    cleared_2[pixel] = 0.0;
    cleared_3[pixel] = 0.0;
    flags_of[pixel] = (flags_of[pixel].x | READY).xxxx;
#endif

    Texture2D<float4> depths = ResourceDescriptorHeap[table_slot(table_0, 0x4a0u)];
    float depth = depths.Load(int3(pixel, 0)).x;

    uint frame_base, view_base;
    ByteAddressBuffer frame = raw_view(table_0, 0x140u, frame_base);
    ByteAddressBuffer view = raw_view(table_1, 0x00u, view_base);

    // Is the pixel in the list of those to trace (a bit a pixel)?
    bool traced = false;
    if (frame.Load(raw_at(frame_base, 1324u)) != 0x3f800000u)
    {
        const uint bit = uint(asfloat(view.Load(raw_at(view_base, 68u)))) * pixel.y + pixel.x;
        uint list_base;
        ByteAddressBuffer list = raw_view(table_0, 0x220u, list_base);
        traced = ((list.Load(raw_at(list_base, (bit >> 5u) * 4u)) >> (bit & 31u)) & 1u) != 0u;
    }

    bool second = false;
    const bool has_second = (OPTIONS.Load(AT(OPTIONS, 228u)) & 1u) != 0u;
    [branch] if (has_second)
    {
        Texture2D<float4> second_depths = ResourceDescriptorHeap[table_slot(table_0, 0x5a0u)];
        const float behind = second_depths.Load(int3(pixel, 0)).x;
        [branch] if (behind > depth && behind != 0.0)
        {
            // A bit a row of 16 pixels: rows that keep the first depth.
            const uint2 last = frame.Load2(raw_at(frame_base, 900u)) - 1u;
            Texture2D<uint4> rows = ResourceDescriptorHeap[table_slot(table_0, 0x580u)];
            const uint kept = rows.Load(int3(min(last, uint2(pixel.x, pixel.y >> 4u)), 0)).x;
            [branch] if (((kept >> (pixel.y & 15u)) & 1u) == 0u)
            {
                const float4 lens = asfloat(view.Load4(raw_at(view_base, 8u)));
                const float4 up = asfloat(view.Load4(raw_at(view_base, 24u)));
                const float3 ahead = asfloat(view.Load3(raw_at(view_base, 40u)));
                const float2 texel = asfloat(view.Load2(raw_at(view_base, 76u)));
                const float3 camera = asfloat(CAMERA.Load3(AT(CAMERA, 176u)));

                precise const float down = mad(-(float(pixel.y) * 2.0), texel.y, 1.0);
                precise const float right = mad(float(pixel.x) * 2.0, texel.x, -1.0);
                precise const float3 ray = float3(mad(lens.z, right, mad(lens.w, down, up.x)),
                                                  mad(up.y, right, mad(up.z, down, up.w)),
                                                  mad(ahead.x, right, mad(down, ahead.y, ahead.z)));
                precise const float per_depth = 1.0 / ((lens.y + 1.0) - behind);
                const float distance = times(lens.x, per_depth);
                precise const float3 place = mad(distance, ray, camera);

                Cascades c;
                [unroll] for (uint r = 0u; r < 3u; r++)
                {
                    c.rows[r] = asfloat(CASCADES.Load3(AT(CASCADES, r * 16u)));
                }
                [unroll] for (uint k = 0u; k < 4u; k++)
                {
                    c.scales[k] = asfloat(CASCADES.Load3(AT(CASCADES, 144u + k * 16u)));
                    c.offsets[k] = asfloat(CASCADES.Load3(AT(CASCADES, 208u + k * 16u)));
                }
                const uint2 fading = CASCADES.Load2(AT(CASCADES, 136u));
                c.fades = fading.x;
                c.skip_last = int(asfloat(fading.y)) == 3 ? 1u : 0u;
                c.depth_too = CASCADES.Load(AT(CASCADES, 452u));

                const float3 first = float3(times(c.rows[0].x, place.x), times(c.rows[0].y, place.x), times(c.rows[0].z, place.x));
                precise const float3 in_sun = mad(c.rows[2], place.z, mad(c.rows[1], place.y, first));
                const uint2 moved = frame.Load2(raw_at(frame_base, 1532u));
                const uint turn = frame.Load(raw_at(frame_base, 1520u));
                second = uncovered(c, in_sun) >= step_of(pixel, moved, turn);
            }
        }
        depth = second ? behind : depth;
    }

    const bool any_traced = WaveActiveAnyTrue(traced);
    const bool any_second = WaveActiveAnyTrue(second);
    const float greatest = WaveActiveMax(second ? depth : 0.0);
    if (WaveIsFirstLane())
    {
        wave_flags[thread >> 5u] = (any_traced ? TRACED : 0u) | (any_second ? SECOND_DEPTH : 0u);
        wave_depth[thread >> 5u] = greatest;
    }
    GroupMemoryBarrierWithGroupSync();

    if (thread == 0u)
    {
        uint flags = 0u;
        float most = 0.0;
        [unroll] for (uint w = 0u; w < 8u; w++)
        {
            flags |= wave_flags[w];
            most = max(most, wave_depth[w]);
        }
        precise const float scaled = most * 65535.0;
        RWBuffer<uint4> words = ResourceDescriptorHeap[table_slot(table_0, 0x780u)];
        words[tiles.y * group.y + group.x + tiles.x * 2u] = ((uint(ceil(scaled)) & 0xffffu) | (flags << 16u)).xxxx;
    }

    RWTexture2D<float4> starts = ResourceDescriptorHeap[table_slot(table_1, STARTS_AT)];
    starts[pixel] = depth.xxxx;
}

#endif
