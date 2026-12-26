// The entries of `by_hash::LIT_SHADOW_BYTES`: data only, read by the code there (which says what
// an entry means); not part of the translator's identity (`crate::sources`): each
// program's cache key takes what applies to it (`crate::emit::rules_for`).
// From Jaxe 6282ec2 by DexterZoo (GPL-3.0-or-later).
&[
    // The two tracers of lights whose shadows come from the screen alone, beside the ray tracers that
    // `shaders/replace` holds (`shaders/replace/shadow_atlas_byte.hlsli` says what the two atlases are
    // and why the second one's byte changes). Each stores the same dword in the denoisers' atlas
    // (table 1 +0x140) and then in the lighting's (+0x160); the offsets are the second stores.
    //
    // CS_TraceShadowRays_ScreenSpaceOnlyCheckerboard: two pixels a lane, 0x70a8/0x70b0 the first and
    // 0x70b8/0x70c4 the second (s[8:15] from +0x140 at 0x706c, s[0:7] from +0x160 at 0x7064).
    (0xe6ac_855a_4cdd_b16d, &[0x70b0, 0x70c4]),
    // CS_TraceShadowRays_ScreenSpaceOnlyFullRes: 0x6404 (s[0:7] from +0x140 at 0x6344) and 0x6410
    // (s[8:15] from +0x160 at 0x63f0).
    (0xeb9a_057a_81d1_8c42, &[0x6410]),
]
