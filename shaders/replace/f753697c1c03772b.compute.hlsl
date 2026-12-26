// f753697c1c03772b, compute: CS_AlphaTransmissionBlurGaussianY. 3d002bca51069e01's blur along y; the code
// and its description are in alpha_transmission_blur.hlsli.
// (named here for the build, which compiles a file for each heap size where it sees this line)
#include "view_heap_layout.hlsli"
#include "table_constants.hlsli"
LARP_DIRECT_VIEW(128, 1, 3, 60);    // table 1 +0x60: the pass's constants, read to the flag at +0x38
#define BLUR_VERTICAL 1
#include "alpha_transmission_blur.hlsli"
