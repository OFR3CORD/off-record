// The mip a compute program's implicit-derivative sample takes when its texture coordinates go
// by a fixed step from pixel to pixel: known without asking the neighbouring lanes, which is
// what the translation has to do.
//
// The console's four lanes of a quad are the first four of a row of its group: the second lane
// is a pixel away and the third, whose difference it takes for the other axis, two pixels the
// same way. So the mip is that of a step of two pixels along x.
#ifndef LARP_PIXEL_STEP_LOD_INCLUDED
#define LARP_PIXEL_STEP_LOD_INCLUDED

float pixel_step_lod(Texture2D<float4> source, float step)
{
    uint width, height, levels;
    source.GetDimensions(0u, width, height, levels);
    return log2(2.0 * step * float(width));
}

#endif
