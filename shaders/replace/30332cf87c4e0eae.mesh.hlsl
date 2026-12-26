// Native HLSL for the console mesh program 30332cf87c4e0eae, MS_VS_CascadeShadows_draw with
// the object's full four rows (shadow_mesh.hlsli).
#include "mesh_common.hlsli"
#include "table_constants.hlsli"

LARP_DIRECT_VIEW(128, 1, 5, 416); // table 1 +0xa0: the view's constants (the shadow camera's columns)

RawView shadow_view_constants(uint table1)
{
#ifdef LARP_DIRECT_CONSTANTS
    RawView v;
    v.buf = larp_direct_128;
    v.base = 0u;
    return v;
#else
    return table_constants(table1, 0xa0u);
#endif
}

#define SHADOW_TABLE_DWORD 9u
#define SHADOW_FLAGS_DWORD 13u
#define SHADOW_ZERO_DWORD 17u
#define SHADOW_VERTICES_REGISTER t3
#define SHADOW_MESHLETS_AT 0x40u
#define SHADOW_OBJECT_AT 0x80u
#define SHADOW_HOMOGENEOUS 1
#include "shadow_mesh.hlsli"
