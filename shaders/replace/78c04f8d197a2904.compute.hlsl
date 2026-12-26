// 78c04f8d197a2904, compute: CS_AmbientMapSkyRef.
//
// The ambient map holds, a texel of ground, the sky's light arriving there as spherical-harmonic
// weights: nine a colour, 27 numbers and a spare one, in the seven layers of a texture array.
// This pass fills the texels a list names. A thread group is two texels beside each other,
// 32 threads each; a thread is one direction of the upper half sphere (its height by the
// thread's number, its turn about the axis by the number's bits reversed). For its direction a
// thread
//   - finds the texel's place among the reference sky's probes (a square of `probes` x `probes`
//     maps, each `probe_side` texels a side, the half sphere folded flat into each);
//   - samples the four probes around that place at the direction and blends them by the place;
//   - scales the light and weighs it with the nine harmonics of the direction.
// The 32 threads' weights are then added up, pair by pair, and the texel's first thread stores
// the seven layers. A texel outside the probes' square gets zeros.
//
// Why a source of our own: the console adds the 32 up in one wave of 64 lanes, in five rounds
// of pairs through group memory (thread x takes x + 16, then x + 8, 4, 2, 1), and needs no
// barrier for it, because its lanes go in step. On this card's 32 lanes the translation makes
// that 58 group barriers. Here it is the same five rounds with one barrier each: the pairs, their
// order and the rounding of every partial sum to a half float are the console's, so the sums
// keep the console's bits.
//   SKY_REF_ROUNDS_A_MEETING (1, the default): how many rounds a thread does between two
//   barriers. With 2, 3 or 5 the threads still alive after those rounds do the earlier pairs of
//   their own branch of the tree themselves: 3, 2 or 1 barriers, for 7, 11 and 31 pair sums
//   in the busiest lane where the default has 5. Same pairs in the same order, same bits. Which
//   is fastest only the card can say. The default is the form with the least work, by this
//   bound: the translation's whole dispatch, 58 barriers in it, takes under 30 microseconds, so
//   a barrier costs under 0.52; a pair sum is about 500 instructions (28 sums, each clamped and
//   rounded to a half), and the one-barrier form puts 26 more of them into its busiest lane to
//   save four barriers: it would have to run them at over six instructions a nanosecond.
// What is left out, and why no reader can tell:
//   - the console's remainder by `probes` is a division made by hand (a float reciprocal, one
//     correcting step, two conditional subtractions): the exact remainder for every divisor but
//     0, so `%` stands for it. With 0 probes both divide by zero.
//   - the console's first-lane reads (the listed texel, the place's row among the probes): the
//     values are the same for every thread of a texel, so each thread works them out itself.
//   - the console's last round writes its sums back to group memory, where nothing reads them.
// Group memory holds the weights as floats that are halves' values, not as packed halves: the
// widening the console does at every read is done once at the write.
//
// Interface (the translation's): b0 space0 (dword 4 table 0, 5 table 1, 6 the group base),
// s0 space0 the sky's sampler.
//   table 0 +0xc0   raw view: +8 and +12 two scales of the light
//           +0x100  raw view: +1832 a third scale
//           +0x820  the reference sky (2D, sampled)
//           +0xca0  constants: +2780 probes a side, +2784 half the width of the probes' square,
//                   +2832 texels a side of one probe's map
//   table 1 +0x00   the listed texels (typed): x in the high half, y in the low, a word for four
//                   texels (two groups, two texels each)
//           +0x20   the ambient map (2D array, 7 layers, written)
//           +0x40   constants: +0xc0 the centre of the probes' square (x, y)
//           +0x60   constants: +0x0c the ambient map's texels a side, +0x100 its corners in the
//                   world (x0, y0, x1, y1)
#include "view_heap_layout.hlsli"
#include "table_views.hlsli"
#include "table_constants.hlsli"
#include "console_float.hlsli"

cbuffer UserData : register(b0, space0)
{
    uint4 ud[2];
};

SamplerState sky_sampler : register(s0, space0);

LARP_DIRECT_VIEW(128, 0, 101, 2836); // table 0 + 0xca0
LARP_DIRECT_VIEW(129, 1, 3, 272);    // table 1 + 0x60
LARP_DIRECT_VIEW(130, 1, 2, 200);    // table 1 + 0x40

// A table's constant view as `name` and the byte its constants begin at as `name_base`: the
// root view of register `slot` in the direct form, through the table's list in the plain one.
#ifdef LARP_DIRECT_CONSTANTS
#define TABLE_CONSTANTS(name, slot, table, at) \
    ByteAddressBuffer name = larp_direct_##slot; \
    const uint name##_base = 0u
#else
#define TABLE_CONSTANTS(name, slot, table, at) \
    const uint name##_word = table_word(table, at); \
    ByteAddressBuffer name = ResourceDescriptorHeap[constants_slot(name##_word)]; \
    const uint name##_base = constants_base(name##_word)
#endif

#ifndef SKY_REF_ROUNDS_A_MEETING
#define SKY_REF_ROUNDS_A_MEETING 1
#endif

static const uint DIRECTIONS = 32u; // a texel's threads: a row of the group
static const uint TEXELS = 2u;
static const uint LAYERS = 7u;
static const uint ROUNDS = 5u;      // 32 to 16, 8, 4, 2, 1
static const float HALF_MAX = 65504.0f;
static const float TWO_TO_MINUS_32 = asfloat(0x2f800000u);

// The harmonics' factors as the console has them (with pi / 16 for the 32 directions folded in
// where it says so).
static const float BAND_0 = asfloat(0x3d62dfcfu);       // 0.282095 * pi / 16
static const float PER_DIRECTION = asfloat(0x3e490fdbu); // pi / 16
static const float BAND_1 = asfloat(0x3efa2a2cu);       // 0.488603
static const float BAND_1_STEP = asfloat(0xbc7a2a2cu);  // -0.488603 / 32
static const float BAND_2 = asfloat(0x3f8bd89du);       // 1.092548
static const float BAND_2_STEP = asfloat(0xbd0bd89du);  // -1.092548 / 32
static const float BAND_2_SQUARES = asfloat(0x3f0bd89du); // 0.546274
static const float BAND_2_UP = asfloat(0x3f723897u);    // 0.946176
static const float BAND_2_UP_STEP = asfloat(0xbcf23897u); // -0.946176 / 32
static const float BAND_2_UP_LESS = asfloat(0xbea17b0fu); // -0.315392

// A texel's sums so far: thread t's seven layers from 7 t.
groupshared float4 sum_of[DIRECTIONS * TEXELS * LAYERS];

// A weight as the console keeps it in group memory: held to the halves' range and rounded to
// the nearest half.
float as_half(float weight)
{
    return half_rounded(clamp_lit(weight, -HALF_MAX, HALF_MAX));
}

float4 as_halves(float4 weights)
{
    return float4(as_half(weights.x), as_half(weights.y), as_half(weights.z), as_half(weights.w));
}

// One pair of a round: the other thread's sums and this one's, each sum a half again.
float4 pair_sum(float4 theirs, float4 ours)
{
    return float4(as_half(fadd(theirs.x, ours.x)), as_half(fadd(theirs.y, ours.y)), as_half(fadd(theirs.z, ours.z)),
                  as_half(fadd(theirs.w, ours.w)));
}

// The console's product (zero when a factor is) of a colour and one number, and by a literal.
float3 scaled(float3 colour, float by)
{
    return float3(mul_legacy_flat(colour.x, by), mul_legacy_flat(colour.y, by), mul_legacy_flat(colour.z, by));
}

float3 scaled_by(float3 colour, float literal)
{
    return float3(mul_legacy_by(colour.x, literal), mul_legacy_by(colour.y, literal), mul_legacy_by(colour.z, literal));
}

// probe * weight + sum, a channel at a time, the product not rounded by itself.
float3 blended(float3 probe, float weight, float3 sum)
{
    return float3(fmad(probe.x, weight, sum.x), fmad(probe.y, weight, sum.y), fmad(probe.z, weight, sum.z));
}

[numthreads(32, 2, 1)]
void main(uint3 group : SV_GroupID, uint3 thread : SV_GroupThreadID)
{
    const uint table_0 = ud[1].x;
    const uint table_1 = ud[1].y;
    const uint pair_of_texels = group.x + ud[1].z;

    TABLE_CONSTANTS(sky, 128, table_0, 0xca0u);
    TABLE_CONSTANTS(map, 129, table_1, 0x60u);
    TABLE_CONSTANTS(square, 130, table_1, 0x40u);

    // The texel: the list has a word for two groups, the second a row below the first; a group
    // is two texels side by side.
    Buffer<float4> listed = ResourceDescriptorHeap[table_slot(table_1, 0x00u)];
    const uint first_texel = asuint(listed[min(pair_of_texels >> 1u, ELEMENT_INDEX_MAX)].x);
    const uint2 texel = uint2((first_texel >> 16u) + thread.y, (first_texel & 0xffffu) + (pair_of_texels & 1u));

    // Where the texel's middle lies from the centre of the probes' square, and whether inside.
    const uint probes = sky.Load(raw_at(sky_base, 2780u));
    const float reach = asfloat(sky.Load(raw_at(sky_base, 2784u)));
    const float2 centre = asfloat(square.Load2(raw_at(square_base, 0xc0u)));
    const float per_texel = rcp_(float(int(map.Load(raw_at(map_base, 0x0cu)))));
    const float4 corners = asfloat(map.Load4(raw_at(map_base, 0x100u)));
    const float probes_f = float(probes);
    const float along_x = mul_legacy_flat(fadd(0.5f, float(int(texel.x))), per_texel);
    const float along_y = mul_legacy_flat(fadd(0.5f, float(int(texel.y))), per_texel);
    const float from_centre_x = fmad(fsub(corners.z, corners.x), along_x, fsub(corners.x, centre.x));
    const float from_centre_y = fmad(fsub(corners.w, corners.y), along_y, fsub(corners.y, centre.y));
    // (Half a probe more than the square: the middles of the outermost probes' neighbours.)
    const float furthest = mul_legacy_flat(reach, fmad(rcp_(probes_f), 0.5f, 1.0f));
    const bool outside = or(abs(fadd(centre.y, from_centre_y)) > furthest, abs(fadd(centre.x, from_centre_x)) > furthest);

    // The thread's direction: `up` falls from 63/64 to 1/64 over the 32 threads (`nth` is the
    // thread's number and a half), the turn is the
    // thread's number with its bits reversed, as a fraction.
    const float reversed = float(reversebits(thread.x));
    const float turn = fmad(TWO_TO_MINUS_32, reversed, fneg(trunc_(fmul(TWO_TO_MINUS_32, reversed))));
    const float cosine = cos_turns(turn);
    const float sine = sin_turns(turn);
    const float nth = fadd(0.5f, float(thread.x));
    const float up = fmad(-0.03125f, nth, 1.0f);
    const float level = sqrt_(fmad(fneg(up), up, 1.0f));
    const float east = mul_legacy_flat(cosine, level);
    const float north = mul_legacy_flat(sine, level);

    const uint scales_word = table_word(table_0, 0xc0u);
    ByteAddressBuffer scales = ResourceDescriptorHeap[raw_view_slot(scales_word)];
    const uint scales_base = raw_view_base(scales_word);

    float3 light = 0.0f;
    if (!outside)
    {
        // The place among the probes: the probe whose middle is before it on each axis, the one
        // after, and how far between them. (The whole part is cut towards zero and the part
        // counted from the floor, as the console does it.)
        const float per_reach = rcp_(reach);
        const float place_x = fmad(probes_f, fmad(from_centre_x, per_reach, 1.0f), -0.5f);
        const float place_y = fmad(probes_f, fmad(from_centre_y, per_reach, 1.0f), -0.5f);
        const uint2 before = uint2(uint(int(place_x)), uint(int(place_y)));
        const float between_x = fract_(place_x);
        const float between_y = fract_(place_y);
        const uint2 probe_0 = before % probes;
        const uint2 probe_1 = (before + 1u) % probes;

        // The direction in a probe's map: the half sphere folded to a square standing on a corner,
        // then turned by an eighth, in texels, held half a texel inside the probe's own map.
        const uint probe_side = sky.Load(raw_at(sky_base, 2832u));
        const float probe_side_f = float(probe_side);
        const float half_level = mul_legacy_by(level, 0.5f);
        const float per_fold = rcp_(fadd(fadd(abs(east), up), abs(north)));
        const float across = fmad(mul_legacy_flat(half_level, fadd(sine, cosine)), per_fold, 0.5f);
        const float down = fmad(mul_legacy_flat(half_level, fsub(cosine, sine)), per_fold, 0.5f);
        const float last = fadd(-0.5f, probe_side_f);
        const float in_probe_x = med3_flat(mul_legacy_flat(across, probe_side_f), 0.5f, last);
        const float in_probe_y = med3_flat(mul_legacy_flat(down, probe_side_f), 0.5f, last);
        const float per_sky = rcp_(float(probe_side * probes));
        const float u_0 = mul_legacy_flat(fmad(probe_side_f, float(int(probe_0.x)), in_probe_x), per_sky);
        const float u_1 = mul_legacy_flat(fmad(probe_side_f, float(int(probe_1.x)), in_probe_x), per_sky);
        const float v_0 = mul_legacy_flat(fmad(probe_side_f, float(int(probe_0.y)), in_probe_y), per_sky);
        const float v_1 = mul_legacy_flat(fmad(probe_side_f, float(int(probe_1.y)), in_probe_y), per_sky);

        Texture2D<float4> sky_map = ResourceDescriptorHeap[table_slot(table_0, 0x820u)];
        const float3 from_00 = sky_map.SampleLevel(sky_sampler, float2(u_0, v_0), 0.0f).xyz;
        const float3 from_10 = sky_map.SampleLevel(sky_sampler, float2(u_1, v_0), 0.0f).xyz;
        const float3 from_01 = sky_map.SampleLevel(sky_sampler, float2(u_0, v_1), 0.0f).xyz;
        const float3 from_11 = sky_map.SampleLevel(sky_sampler, float2(u_1, v_1), 0.0f).xyz;

        const float not_x = fsub(1.0f, between_x);
        const float not_y = fsub(1.0f, between_y);
        float3 blend = scaled(from_00, mul_legacy_flat(not_y, not_x));
        blend = blended(from_10, mul_legacy_flat(not_y, between_x), blend);
        blend = blended(from_01, mul_legacy_flat(not_x, between_y), blend);
        blend = blended(from_11, mul_legacy_flat(between_y, between_x), blend);

        light = scaled(blend, asfloat(scales.Load(raw_at(scales_base, 8u))));
    }

    // The two scales every texel gets (zeros stay zeros).
    {
        const uint third_word = table_word(table_0, 0x100u);
        ByteAddressBuffer third = ResourceDescriptorHeap[raw_view_slot(third_word)];
        light = scaled(light, asfloat(third.Load(raw_at(raw_view_base(third_word), 1832u))));
        light = scaled(light, asfloat(scales.Load(raw_at(scales_base, 12u))));
    }

    // The direction's harmonics. (`up` is 1 - nth / 32, which the console has multiplied out
    // in three of them.)
    const float h_east = mul_legacy_by(east, BAND_1);
    const float h_north = mul_legacy_by(north, BAND_1);
    const float h_up = fmad(BAND_1_STEP, nth, BAND_1);
    const float up_twice = fmad(BAND_2_STEP, nth, BAND_2);
    const float h_east_up = mul_legacy_flat(up_twice, east);
    const float h_north_up = mul_legacy_flat(up_twice, north);
    const float h_east_north = mul_legacy_flat(mul_legacy_by(east, BAND_2), north);
    const float h_squares = mul_legacy_by(fmad(east, east, fneg(mul_legacy_flat(north, north))), BAND_2_SQUARES);
    const float h_up_up = fmad(fmad(nth, BAND_2_UP_STEP, BAND_2_UP), up, BAND_2_UP_LESS);

    // The thread's 28 weights, a layer a float4: the colour by one harmonic in rgb; the two
    // harmonics left over (east, the squares' difference) go a colour channel a layer into alpha.
    const float3 shone = scaled_by(light, PER_DIRECTION);
    const uint mine = (thread.y * DIRECTIONS + thread.x) * LAYERS;
    sum_of[mine + 0u] = as_halves(float4(scaled_by(light, BAND_0), mul_legacy_flat(shone.x, h_east)));
    sum_of[mine + 1u] = as_halves(float4(scaled(shone, h_north), mul_legacy_flat(shone.y, h_east)));
    sum_of[mine + 2u] = as_halves(float4(scaled(shone, h_up), mul_legacy_flat(shone.z, h_east)));
    sum_of[mine + 3u] = as_halves(float4(scaled(shone, h_east_up), mul_legacy_flat(shone.x, h_squares)));
    sum_of[mine + 4u] = as_halves(float4(scaled(shone, h_north_up), mul_legacy_flat(shone.y, h_squares)));
    sum_of[mine + 5u] = as_halves(float4(scaled(shone, h_east_north), mul_legacy_flat(shone.z, h_squares)));
    sum_of[mine + 6u] = as_halves(float4(scaled(shone, h_up_up), 0.0f));

    // The rounds. In round r thread x below 16 >> r takes thread x + (16 >> r) of its texel. A
    // thread that is still there after a meeting's last round does, round by round, the pairs
    // of the threads that fall to it: x, x + stride, x + 2 stride ... below the round's step.
    // Nobody else reads or writes those between two meetings.
    const uint row = thread.y * DIRECTIONS;
    [unroll]
    for (uint first = 0u; first < ROUNDS; first += SKY_REF_ROUNDS_A_MEETING)
    {
        // Every thread of the group comes here, in every form: no meeting behind a branch.
        GroupMemoryBarrierWithGroupSync();
        const uint last = min(first + SKY_REF_ROUNDS_A_MEETING, ROUNDS) - 1u;
        const uint stride = 16u >> last;
        if (thread.x < stride)
        {
            [unroll]
            for (uint r = first; r <= last; r++)
            {
                const uint step_to = 16u >> r;
                for (uint x = thread.x; x < step_to; x += stride)
                {
                    const uint ours = (row + x) * LAYERS;
                    const uint theirs = ours + step_to * LAYERS;
                    for (uint layer = 0u; layer < LAYERS; layer++)
                    {
                        sum_of[ours + layer] = pair_sum(sum_of[theirs + layer], sum_of[ours + layer]);
                    }
                }
            }
        }
    }

    if (thread.x != 0u)
    {
        return;
    }
    // (The texel's first thread did the last pair itself: no meeting before it reads the sums.)
    RWTexture2DArray<float4> ambient = ResourceDescriptorHeap[table_slot(table_1, 0x20u)];
    for (uint layer = 0u; layer < LAYERS; layer++)
    {
        ambient[uint3(texel, layer)] = sum_of[row * LAYERS + layer];
    }
}
