// 17e736204a05a105, compute: CS_ScreenProbes_PrefilterRadianceMips. The screen probes' 8 x 8 texels of
// radiance filtered into mips of 4 x 4, 2 x 2 and 1 x 1 texels (GGX lobes of 8 samples) and summed into
// second-order spherical harmonics, two probes a group. The program, the console's way of doing it and what
// this replacement does with less work for the same bits are described in prefilter_radiance_mips.hlsli,
// which holds the code.
// (named here for the build, which compiles a file for each heap size where it sees this line)
#include "view_heap_layout.hlsli"
#include "table_constants.hlsli"
LARP_DIRECT_VIEW(128, 1, 10, 504);  // table 1 +0x140: the pass's constants, read to the count's factor at +0x1f4
#include "prefilter_radiance_mips.hlsli"
