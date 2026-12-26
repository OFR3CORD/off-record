// 811d22a5c9d794db, compute: CS_InverseFFT_Y, the second half of the ocean waves' inverse
// Fourier transform: a column of 256 texels a group. The waves' three displacements are
// three complex numbers a texel; the result is real, and the spectrum's middle is its zero
// frequency, so every other texel changes sign.
//
// Why a source of our own: the transform itself (fourier_16x16.hlsli) in two steps of 16 with
// one exchange through group memory, not eight steps of 2.
//
// Interface (the translation's): b0 space0, [4] the table:
//   +0x00 the third number's (re, im);  +0x20 the first two's (re, re, im, im)
//   +0x40 the third displacement;       +0x60 the first two (x, y, x, x)
// The column is the group's x; the group's y is which 256 rows.
#include "view_heap_layout.hlsli"
#include "table_views.hlsli"
#include "fourier_16x16.hlsli"

cbuffer UserData : register(b0, space0)
{
    uint4 ud[2];
};

[numthreads(16, 1, 1)]
void main(uint3 group : SV_GroupID, uint thread : SV_GroupIndex)
{
    const uint table = ud[1].x;
    Texture2D<float4> third = ResourceDescriptorHeap[table_slot(table, 0x00u)];
    Texture2D<float4> first_two = ResourceDescriptorHeap[table_slot(table, 0x20u)];
    RWTexture2D<float4> third_out = ResourceDescriptorHeap[table_slot(table, 0x40u)];
    RWTexture2D<float4> first_two_out = ResourceDescriptorHeap[table_slot(table, 0x60u)];

    const uint column = group.x;
    const uint first_row = group.y * 256u;

    Complex3 x[16];
    [unroll] for (uint n = 0; n < 16; n++)
    {
        const int3 at = int3(column, first_row + n * 16u + thread, 0);
        const float4 a = first_two.Load(at);
        const float2 b = third.Load(at).xy;
        x[n].re = float3(a.xy, b.x);
        x[n].im = float3(a.zw, b.y);
    }
    transform_256(thread, x);
    [unroll] for (uint k = 0; k < 16; k++)
    {
        const uint2 at = uint2(column, first_row + k * 16u + thread);
        const float3 height = ((at.x + at.y) & 1u) ? -x[k].re : x[k].re;
        first_two_out[at] = height.xyxx;
        third_out[at] = height.zzzz;
    }
}
