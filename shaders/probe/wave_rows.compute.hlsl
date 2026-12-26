// larp: where the card puts the threads of a one-row compute group (crates/larp-shader/src/emit/wave_rows.rs).
// Compiled by apps/larp/build.rs once per group size (-D THREADS=64|128|256, cs_6_6) into
// target/shader-replace/probe/wave-rows-<THREADS>.compute.dxil; run once at start by larp-gpu (waverows.rs).
// Each thread stores its lane, its wave's lane count, and the lowest and highest group index of its wave.
#ifndef THREADS
#define THREADS 64
#endif
RWStructuredBuffer<uint> words : register(u0);

[WaveSize(32)]
[numthreads(THREADS, 1, 1)]
void main(uint3 group : SV_GroupID, uint index : SV_GroupIndex)
{
    uint lane = WaveGetLaneIndex();
    uint count = WaveGetLaneCount();
    uint lowest = WaveActiveMin(index);
    uint highest = WaveActiveMax(index);
    uint at = 2 * (group.x * THREADS + index);
    words[at] = lane | count << 16;
    words[at + 1] = lowest | highest << 16;
}
