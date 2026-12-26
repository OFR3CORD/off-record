// 1d44a723bdebbf27, compute: CS_ShadowRenderTiledMiscHairAlpha. The tiled cascade shadow pass for the
// "Misc" receivers under the hair shadow map (table 0 +0x5c0) and see-through casters: the visibility with
// the hair map's term (three compares, a 12-tap blocker search and its rings), the see-through casters'
// tint for every pixel of the shadow block (no wave's probe), and the tile's mark for the penumbra pass.
// A twin of 31d703207b51549a: tiled_misc_shadow.hlsli holds the code and says what this program does
// otherwise ("The hair programs", MISC_HAIR_ALPHA).
// (named here for the build, which compiles a file for each heap size where it sees this line)
#include "view_heap_layout.hlsli"
#include "table_constants.hlsli"
// The constant views the translation reads on root SRVs: register, table, entry (32 bytes each), end.
// The translator numbers them by their count of scalar loads, most first (then by place); the listing's
// counts (39, 10, 8, 3, 2, 2, 1 loads) give 31d703207b51549a's order and ends.
LARP_DIRECT_VIEW(128, 1, 9, 560);   // table 1 +0x120: the pass (view rays, flags, the contact march)
LARP_DIRECT_VIEW(129, 1, 8, 416);   // table 1 +0x100: the camera
LARP_DIRECT_VIEW(130, 0, 67, 1872); // table 0 +0x860: the atmosphere
LARP_DIRECT_VIEW(131, 0, 66, 96);   // table 0 +0x840: decal detail
LARP_DIRECT_VIEW(132, 0, 68, 540);  // table 0 +0x880: the march's depth (a heap index)
LARP_DIRECT_VIEW(133, 0, 69, 32);   // table 0 +0x8a0: the atmosphere's maps
LARP_DIRECT_VIEW(134, 1, 6, 4);     // table 1 +0xc0: the tile list's place
#define MISC_HAIR_ALPHA 1
#include "tiled_misc_shadow_hair.hlsli"
