// The checker's self-test (crates/larp-gpu/tests/ncheck_selftest.rs): a program whose every output word
// is known, and two forms of it that are wrong on purpose. Not a replacement of any title program, so it
// lies outside shaders/replace; it binds as one does (user data b0 space0, the lists at t252 space1, its
// target from the view heap by the list's word).
//   NCHECK_UNWRITTEN    leaves texel (3, 2) as it was
//   NCHECK_WRONG_LAST   writes the last texel with one bit wrong
#include "view_heap_layout.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[1]; };   // ud[0].x: table 0

ByteAddressBuffer table_lists : register(t252, space1);

[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID)
{
    uint slot = min(table_lists.Load((ud[0].x >> 5u) << 2u), NULL_SLOT);
    RWTexture2D<uint> target = ResourceDescriptorHeap[slot];
    uint w, h;
    target.GetDimensions(w, h);
    if (id.x >= w || id.y >= h)
        return;
    uint v = (id.y * 0x9e3779b9u) ^ (id.x * 0x85ebca6bu) ^ 0x01234567u;
#if defined(NCHECK_UNWRITTEN)
    if (id.x == 3u && id.y == 2u)
        return;
#elif defined(NCHECK_WRONG_LAST)
    if (id.x == w - 1u && id.y == h - 1u)
        v ^= 1u;
#endif
    target[id.xy] = v;
}
