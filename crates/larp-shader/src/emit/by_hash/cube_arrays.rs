// The entries of by_hash::CUBE_ARRAYS: a program's container hash and the byte offset of its
// far-lamp profile `image_sample_lz`, whose third coordinate is the face plus 8 times the
// profile (a cube array the title's view names). Ported from Vertex 911761c (proneon,
// GPL-3.0-or-later), from VODKA 0.8.0 (PandaChanMan #1221, GPL-3.0-or-later; LarpSandwich has it too).
&[
    // PSPointLight, PSCapsuleLight: on surfaces
    (0x55e5_2a40_b5d7_9b20, 0x1600),
    (0xa885_ba5d_98ce_46bf, 0x1720),
    // PSPointLightAtmosphericVolumetric, PSCapsuleLightAtmosphericVolumetric: in mist
    (0x5d43_8990_2b7a_1230, 0x1844),
    (0x84d6_9062_8d0f_4d29, 0x195c),
    // PSPointLightUnderwaterVolumetric, PSCapsuleLightUnderwaterVolumetric
    (0x3418_d12b_aef0_2f3c, 0x08cc),
    (0x9ef4_880c_6edb_2123, 0x0adc),
]
