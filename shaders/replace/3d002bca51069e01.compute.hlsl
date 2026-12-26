// 3d002bca51069e01, compute: CS_AlphaTransmissionBlurGaussianX. The see-through layer's Gaussian blur along
// x: 13 texels a pixel, weighted against fireflies, summed in half floats. The program, the console's way of
// doing it and what this file keeps of it are described in alpha_transmission_blur.hlsli, which holds the
// code (f753697c1c03772b is the same program along y).
// (named here for the build, which compiles a file for each heap size where it sees this line)
#include "view_heap_layout.hlsli"
#include "table_constants.hlsli"
LARP_DIRECT_VIEW(128, 1, 3, 60);    // table 1 +0x60: the pass's constants, read to the flag at +0x38
#include "alpha_transmission_blur.hlsli"
