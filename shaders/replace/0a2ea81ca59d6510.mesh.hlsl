// Native HLSL for the console mesh program 0a2ea81ca59d6510: the static-mesh G-buffer
// geometry (static_mesh.hlsli).
#define MESH_EXACT_NORM 2
#include "mesh_common.hlsli"
#include "table_constants.hlsli"

LARP_DIRECT_VIEW(128, 1, 9, 480); // table 1 +0x120: the view's constants (the two cameras' columns)

RawView static_view_constants(uint table1)
{
#ifdef LARP_DIRECT_CONSTANTS
    RawView v;
    v.buf = larp_direct_128;
    v.base = 0u;
    return v;
#else
    return table_constants(table1, 0x120u);
#endif
}

#include "static_mesh.hlsli"
