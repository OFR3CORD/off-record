// 84cab312955c0693, compute: CS_BloomDownsampleKarisWithOpticalMask. The bloom chain's first step:
// 93cbd0fbe56c13e3's 13-tap downsample with the lens' optical mask, two colour ramps along the screen's axes,
// multiplied in. The code and its description are in bloom_karis_downsample.hlsli (BLOOM_OPTICAL_MASK).
// (named here for the build, which compiles a file for each heap size where it sees this line)
#include "view_heap_layout.hlsli"
#include "table_constants.hlsli"
LARP_DIRECT_VIEW(128, 1, 4, 180);   // table 1 +0x80: the pass's constants, +0x00 to the mask's floor at +0xb0
#define BLOOM_OPTICAL_MASK 1
#include "bloom_karis_downsample.hlsli"
