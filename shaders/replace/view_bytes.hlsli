#ifndef LARP_VIEW_BYTES_INCLUDED
#define LARP_VIEW_BYTES_INCLUDED

// A raw view of bytes (a table's constant view, a buffer view, a root view of constants) with the byte of it
// at which the console's view begins, and rows of 16 bytes read from it as a translation reads them: the
// offset from that byte, the plain offset if the sum wraps, held to the last row a raw view can have.

static const uint VIEW_MAX_BYTE = 2147483584u;

struct Bytes
{
    ByteAddressBuffer view;
    uint first;
};

float4 row_at(Bytes b, uint offset)
{
    uint at = b.first + offset;
    return asfloat(b.view.Load4(min(at < b.first ? offset : at, VIEW_MAX_BYTE)));
}

#endif
