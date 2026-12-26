// Native HLSL for the console mesh program db875f50a166bd91, MS_VS_CascadeShadows_draw: the
// shadow maps' static-mesh geometry (shadow_mesh.hlsli).
#include "mesh_common.hlsli"
#include "table_constants.hlsli"

LARP_DIRECT_VIEW(128, 1, 2, 416); // table 1 +0x40: the view's constants (the shadow camera's columns)

RawView shadow_view_constants(uint table1)
{
#ifdef LARP_DIRECT_CONSTANTS
    RawView v;
    v.buf = larp_direct_128;
    v.base = 0u;
    return v;
#else
    return table_constants(table1, 0x40u);
#endif
}

#define SHADOW_TABLE_DWORD 9u
#define SHADOW_FLAGS_DWORD 12u
#define SHADOW_ZERO_DWORD 14u
#define SHADOW_VERTICES_REGISTER t2
#define SHADOW_MESHLETS_AT 0x00u
#define SHADOW_OBJECT_AT 0x20u
#define SHADOW_HOMOGENEOUS 0
#include "shadow_mesh.hlsli"
