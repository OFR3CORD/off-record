// 0c028454b58543f0, compute: CS_ShadowUnifiedClearRaster.
// The shadows' targets without ray tracing, made ready for a frame: see shadow_clear.hlsli.
//
// Interface (the translation's): b0 space0, [4] and [5] the tables.
#include "table_constants.hlsli"
#include "view_heap_layout.hlsli"
#include "table_views.hlsli"

cbuffer UserData : register(b0, space0)
{
    uint4 ud[2];
};

LARP_DIRECT_VIEW(128, 1, 5, 456); // table 1 + 0xa0: the sun's cascades
LARP_DIRECT_VIEW(129, 0, 70, 232); // table 0 + 0x8c0: +0xe4 bit 0, there is a second depth
LARP_DIRECT_VIEW(130, 1, 6, 192); // table 1 + 0xc0: +0xb0 the camera's place
LARP_DIRECT_VIEW(131, 1, 7, 12); // table 1 + 0xe0: +4 tiles, +8 tiles a row

static const uint CASCADES_AT = 0xa0u;
static const uint CAMERA_AT = 0xc0u;
static const uint TILES_AT = 0xe0u;
static const uint STARTS_AT = 0x80u;
#define FOR_RASTER
#include "shadow_clear.hlsli"
