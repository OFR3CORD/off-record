// 31d703207b51549a, compute: CS_ShadowRenderTiledMiscAlpha. The tiled cascade shadow pass for the "Misc"
// receivers with see-through casters: the visibility without the cascade map's term, and the see-through
// casters' tint in the console waves whose colored-map probe is not all white. The program, what it
// keeps of 191ecaed66eea3b1 and how this source runs it are described in tiled_misc_shadow.hlsli, which
// holds the code.
// (named here for the build, which compiles a file for each heap size where it sees this line)
#include "view_heap_layout.hlsli"
#include "table_constants.hlsli"
// The constant views the translation reads on root SRVs: register, table, entry (32 bytes each), end.
LARP_DIRECT_VIEW(128, 1, 9, 560);   // table 1 +0x120: the pass (view rays, flags, the contact march)
LARP_DIRECT_VIEW(129, 1, 8, 416);   // table 1 +0x100: the camera
LARP_DIRECT_VIEW(130, 0, 67, 1872); // table 0 +0x860: the atmosphere
LARP_DIRECT_VIEW(131, 0, 66, 96);   // table 0 +0x840: decal detail
LARP_DIRECT_VIEW(132, 0, 68, 540);  // table 0 +0x880: the march's depth (a heap index)
LARP_DIRECT_VIEW(133, 0, 69, 32);   // table 0 +0x8a0: the atmosphere's maps
LARP_DIRECT_VIEW(134, 1, 6, 4);     // table 1 +0xc0: the tile list's place
#include "tiled_misc_shadow.hlsli"
