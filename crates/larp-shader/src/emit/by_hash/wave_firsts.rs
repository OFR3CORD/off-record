// The entries of `by_hash::WAVE_FIRSTS`: data only, read by the code there (which says what
// an entry means); not part of the translator's identity (`crate::sources`): each
// program's cache key takes what applies to it (`crate::emit::rules_for`).
&[
    // CS_ProjDecalClassify (64 x 1 x 1: one console wave an 8 x 8-pixel tile). It lists the tiles
    // whose pixels all need the same decal shader from the front of a list and the others from
    // its end: 0x17c counts the lanes with a decal, 0x188 reads the first such lane's key, 0x18c
    // and 0x1a0 count the lanes that hold the same, and 0x1a8 compares the counts. With a first
    // lane each half, a tile with one key in its upper four rows and another in its lower four
    // counts 64 of 64 and goes to the tiles of one shader, whose resolve
    // (CS_ProjDecalResolve_Scalarized) draws all 64 pixels by the first one's records.
    0x0e90_505e_ff27_4aa4,
    // CS_EntityFireClassify (64 x 1 x 1: one console wave an 8 x 8-pixel tile): the same sort for
    // burning objects, by two first-lane reads.
    0x41aa_4d3d_5109_4531,
    // CS_IrradianceCache_Shade (64 x 1 x 1: one console wave a probe, a lane a ray). For the rays
    // that hit beyond the near field it blends four probes of a wrapped grid of far light probes
    // by each ray's own fraction, but takes the grid's cell (x, y) from the first such ray for all
    // 64: 0x10dc4 and 0x10de8, and again 0x14820 and 0x14828 (whole numbers divided by scalar
    // arithmetic, so the compiler read one lane). With a first lane each half, the upper 32 rays
    // go by a cell of their own whenever both halves have such a ray and the two cells differ:
    // never coarser than the console, but not the console's picture. The reads at 0x10d94 and
    // before 0x14820 are of a constant's reciprocal, the same in every lane.
    // Its sibling
    // CS_IrradianceCache_ShadeVerify (5a51983c7d66607b) runs groups of 32 on native waves and
    // needs no entry.
    0xa53a_7977_fe76_2268,
]
