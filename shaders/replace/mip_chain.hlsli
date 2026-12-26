// CS_Texture2DMipmap4 for four channels (13dfdd3b1136e407): samples a texture into a level of
// another and halves it three times, 8 x 8 texels of the first level a group; and
// CS_DensityShadowMapMips and CS_GeneratePowerOfTwoMips, which do the same. Nothing here is
// bound: the including file declares the views' places in the table and how a value is stored
// (MIP_STORED). (For the title's passes of two channels or fewer levels this was slower than
// their translations, 1.1 to 1.6 times.)
//
// Why a source of our own: the console gives a lane a texel and reads its neighbours by lane
// swizzles over 64 lanes. On this card's 32 lanes the translation needs group memory and
// barriers for the ones that cross. Here a lane takes a block of 2 x 2, so that a group is
// 16 lanes of one wave: the first halving is the lane's own, the other two the wave's.
//
// The sums are the console's, in the order its top left lane adds them: right, own, below,
// below right. (There the other three lanes of a block write the same texel too, each with
// its own order, and any of the four may stay: they differ by rounding.) With
// MIP_ADDS_BELOW_FIRST the one below comes first and the right one after its own. With
// MIP_KEEPS_FIRST_TEXEL a lane's own share of the third and fourth level is its texel of the
// first, not what it has halved since (CS_GeneratePowerOfTwoMips does so on the console).
#ifndef LARP_MIP_CHAIN_INCLUDED
#define LARP_MIP_CHAIN_INCLUDED

static const uint BLOCKS_A_ROW = 4u;
static const uint MIP_LEVELS = 4u;

float4 quarter_of(float4 own, float4 right, float4 below, float4 below_right)
{
#ifdef MIP_ADDS_BELOW_FIRST
    precise const float4 sum = ((below + own) + right) + below_right;
#else
    precise const float4 sum = ((right + own) + below) + below_right;
#endif
    return sum * 0.25;
}

// The average of a value over this lane's block (`own`) and the ones `step` blocks to the
// right and below, which hold `halved`. (Right for the lane at the top left of the four.)
float4 quarter_of_blocks(float4 own, float4 halved, uint lane, uint step)
{
    return quarter_of(own, WaveReadLaneAt(halved, lane ^ step), WaveReadLaneAt(halved, lane ^ (step * BLOCKS_A_ROW)),
                      WaveReadLaneAt(halved, lane ^ (step * (BLOCKS_A_ROW + 1u))));
}

#ifdef MIP_KEEPS_FIRST_TEXEL
#define MIP_OWN(first_texel, halved) (first_texel)
#else
#define MIP_OWN(first_texel, halved) (halved)
#endif

// Stores a block's four texels of the first level (left to right, then down) and the halvings
// of them, `count` levels in all. `lane`: 0 .. 15 of the wave.
void write_levels(float4 texel[4], RWTexture2D<float4> levels[MIP_LEVELS], uint count, uint2 group, uint lane)
{
    const uint2 block = uint2(lane % BLOCKS_A_ROW, lane / BLOCKS_A_ROW);
    const uint2 first = group * 8u + block * 2u;
    [unroll] for (uint i = 0u; i < 4u; i++)
    {
        levels[0][first + uint2(i & 1u, i >> 1u)] = MIP_STORED(texel[i]);
    }
    const float4 half_size = quarter_of(texel[0], texel[1], texel[2], texel[3]);
    // (No level more than the console's compares let through: 0 is all.)
    const bool second = count != 1u;
    const bool third = second && count != 2u;
    if (second)
    {
        levels[1][first / 2u] = MIP_STORED(half_size);
    }
    const float4 fourth_size = quarter_of_blocks(MIP_OWN(texel[0], half_size), half_size, lane, 1u);
    if (third && all((block & 1u) == 0u))
    {
        levels[2][first / 4u] = MIP_STORED(fourth_size);
    }
    const float4 eighth_size = quarter_of_blocks(MIP_OWN(texel[0], fourth_size), fourth_size, lane, 2u);
    if (third && count != 3u && lane == 0u)
    {
        levels[3][group] = MIP_STORED(eighth_size);
    }
}

// `source` sampled at the texel centres of a level whose texel is `texel_size` of the whole,
// and halved.
void write_mip_chain(Texture2D<float4> source, SamplerState filter, float2 texel_size, float source_level,
                     RWTexture2D<float4> levels[MIP_LEVELS], uint2 group, uint lane)
{
    const uint2 first = group * 8u + uint2(lane % BLOCKS_A_ROW, lane / BLOCKS_A_ROW) * 2u;
    float4 texel[4];
    [unroll] for (uint i = 0u; i < 4u; i++)
    {
        texel[i] = source.SampleLevel(filter, (float2(first + uint2(i & 1u, i >> 1u)) + 0.5) * texel_size, source_level);
    }
    write_levels(texel, levels, MIP_LEVELS, group, lane);
}

#endif
