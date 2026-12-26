// eab96ed5d1684967, compute: CS_ShadowUnifiedClearRT.
// The ray-traced shadows' targets, made ready for a frame: see shadow_clear.hlsli.
//
// Interface (the translation's): b0 space0, [4] and [5] the tables.
#include "table_constants.hlsli"
#include "view_heap_layout.hlsli"
#include "table_views.hlsli"

cbuffer UserData : register(b0, space0)
{
    uint4 ud[2];
};

LARP_DIRECT_VIEW(128, 1, 8, 456); // table 1 + 0x100: the sun's cascades
LARP_DIRECT_VIEW(129, 0, 70, 232); // table 0 + 0x8c0: +0xe4 bit 0, there is a second depth
LARP_DIRECT_VIEW(130, 1, 9, 192); // table 1 + 0x120: +0xb0 the camera's place
LARP_DIRECT_VIEW(131, 1, 10, 12); // table 1 + 0x140: +4 tiles, +8 tiles a row

static const uint CASCADES_AT = 0x100u;
static const uint CAMERA_AT = 0x120u;
static const uint TILES_AT = 0x140u;
static const uint STARTS_AT = 0xe0u;
#include "shadow_clear.hlsli"
