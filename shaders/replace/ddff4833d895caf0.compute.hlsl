// ddff4833d895caf0, compute: CS_InverseFFT_X, the first half of the ocean waves' inverse
// Fourier transform: a row of 256 texels a group. It moves the waves' spectrum to the
// present time, makes the three displacements' spectra of it and transforms the row; the
// columns follow in 811d22a5c9d794db.
//
// Why a source of our own: the transform itself (fourier_16x16.hlsli) in two steps of 16 with
// one exchange through group memory, not eight steps of 2.
//
// Interface (the translation's): b0 space0, [4] the table.
//   +0x00 the spectrum at time 0 (re, im)
//   +0x60 the constants (t128 space1 in the direct form)
//   +0x20 the first two numbers' (re, re, im, im);  +0x40 the third's (re, im, re, re)
// The row is the group's y; the group's x is which 256 columns.
#include "view_heap_layout.hlsli"
#include "table_views.hlsli"
#include "table_constants.hlsli"
#include "fourier_16x16.hlsli"

cbuffer UserData : register(b0, space0)
{
    uint4 ud[2];
};

LARP_DIRECT_VIEW(128, 0, 3, 64); // the table + 0x60

static const float GRAVITY = 9.81;
static const float TURNS_A_RADIAN = 0.15915494;
static const float RADIANS_A_TURN = 6.2831855;
static const float LEAST_WAVE_NUMBER = 1e-6;

struct Waves
{
    float seconds;
    float wave_number_step; // between texels of the spectrum, of this cascade
    float height;
    float choppiness;
};

Waves read_waves(uint table)
{
#ifdef LARP_DIRECT_CONSTANTS
    const ByteAddressBuffer constants = larp_direct_128;
    const uint first = 0u;
#else
    const uint word = table_word(table, 0x60u);
    const ByteAddressBuffer constants = ResourceDescriptorHeap[constants_slot(word)];
    const uint first = constants_base(word);
#endif
    const uint2 time_and_cascade = constants.Load2(first);
    // (Three cascades; any other number reads the first's.)
    const uint cascade = time_and_cascade.y < 3u ? time_and_cascade.y * 4u : 0u;
    Waves w;
    w.seconds = asfloat(time_and_cascade.x) * 0.001;
    w.wave_number_step = asfloat(constants.Load(first + 0x10u + cascade));
    w.height = asfloat(constants.Load(first + 0x20u + cascade));
    w.choppiness = asfloat(constants.Load(first + 0x30u + cascade));
    return w;
}

// The spectra of the displacements along x, y and up at a texel: the wave there and its mirror
// image running against each other, h = a e^(i w t) + conj(b) e^(-i w t), and i h k / |k| for
// the two along the water.
Complex3 displacements(Waves waves, uint2 texel, float2 a, float2 b)
{
    const float2 k = (float2(texel) - 128.0) * waves.wave_number_step;
    const float wave_number = max(sqrt(mad(k.x, k.x, k.y * k.y)), LEAST_WAVE_NUMBER);
    // The phase in turns, whole turns taken off before the rounding of a sine's own.
    const float phase = waves.seconds * sqrt(GRAVITY * wave_number);
    const float turns = mad(phase, TURNS_A_RADIAN, -trunc(phase * TURNS_A_RADIAN));
    float s, c;
    sincos(turns * RADIANS_A_TURN, s, c);

    const float re = ((a.x + b.x) * c - (a.y + b.y) * s) * waves.height;
    const float im = ((a.x - b.x) * s + (a.y - b.y) * c) * waves.height;
    const float2 push = k * (waves.choppiness / wave_number);
    Complex3 h;
    h.re = float3(-im * push, re);
    h.im = float3(re * push, im);
    return h;
}

[numthreads(16, 1, 1)]
void main(uint3 group : SV_GroupID, uint thread : SV_GroupIndex)
{
    const uint table = ud[1].x;
    Texture2D<float4> spectrum = ResourceDescriptorHeap[table_slot(table, 0x00u)];
    RWTexture2D<float4> first_two_out = ResourceDescriptorHeap[table_slot(table, 0x20u)];
    RWTexture2D<float4> third_out = ResourceDescriptorHeap[table_slot(table, 0x40u)];
    const Waves waves = read_waves(table);

    const uint first_column = group.x * 256u;
    Complex3 x[16];
    [unroll] for (uint n = 0; n < 16; n++)
    {
        const uint2 at = uint2(first_column + n * 16u + thread, group.y);
        // (Row and column 0 have no mirror image: 256 lies outside and reads zero.)
        const float2 here = spectrum.Load(int3(at, 0)).xy;
        const float2 mirrored = spectrum.Load(int3(256u - at, 0)).xy;
        x[n] = displacements(waves, at, here, mirrored);
    }
    transform_256(thread, x);
    [unroll] for (uint k = 0; k < 16; k++)
    {
        const uint2 at = uint2(first_column + k * 16u + thread, group.y);
        first_two_out[at] = float4(x[k].re.xy, x[k].im.xy);
        third_out[at] = float2(x[k].re.z, x[k].im.z).xyxx;
    }
}
