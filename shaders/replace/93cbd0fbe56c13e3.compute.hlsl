// 93cbd0fbe56c13e3, compute: CS_BloomDownsampleKaris. One step of the bloom's chain of half-size targets:
// 13 bilinear taps of the source, weighted against fireflies. The program, the console's way of doing it,
// what this file keeps of it and its card times are in bloom_karis_downsample.hlsli, which holds the code
// (and that of 84cab312955c0693, the same program with the lens' optical mask).
// (named here for the build, which compiles a file for each heap size where it sees this line)
#include "view_heap_layout.hlsli"
// (no direct view of the constants here: with two rows a thread the direct form measured no faster than
// this one, bloom_karis_downsample.hlsli)
#include "bloom_karis_downsample.hlsli"
