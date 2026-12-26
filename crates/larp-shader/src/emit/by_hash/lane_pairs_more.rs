// The entries of `by_hash::LANE_PAIRS_MORE`: data only, read by the code there (which says what
// an entry means); not part of the translator's identity (`crate::sources`): each
// program's cache key takes what applies to it (`crate::emit::rules_for`).
&[
    // Console wave64 compute programs, one console wave a thread group, that reach an RTX 4080
    // SUPER as two host waves exchanging through group memory (the group barriers of that
    // translation are the first number). What each entry says was measured on passes captured
    // in the game (2026-12-23, day flight over the city, three moments; the exchange form and
    // lane pairs in turns on the same inputs, card time of one dispatch): the ratio is lane
    // pairs over the exchange form.
    //
    // 2 barriers. Its wave-wide values are two reservations (0x32c-0x3a0 and 0x434-0x4a0: the
    // count of the wave's lanes with work, one lane's `buffer_atomic_add` of it, every lane's
    // place behind the base) and a `buffer_atomic_umax` (0x4d4). 0.90, 0.91, 0.90; all six
    // outputs the bytes the game wrote, in each moment.
    0x03546d9c50d82518,
    // (888af37a584acf98, the hair's screen-space shadow, was here: it has the rule in `WHOLE`
    // since 2026-12-24, with what was measured.)
    // CS_TemporalResolve2_Opaque_FrameStatistics: 7 barriers (the LDS cache of reflection
    // texels every lane fills and its neighbours read, with `CODE`'s 16 entries a column and
    // `LDS_BYTES`' size, both kept: the rules are on the console code; quad neighbours,
    // 0x500-0x510 and 0xd28-0xe44; the flag in LDS[0]; the reservation at 0x1fe4-0x20a4).
    // Not measured: the pass is in no capture yet.
    0x71883e40620a567a,
    // Left out on purpose. 55679a0547649d0b: 0.83 and 0.47 in two moments, and 19.5 (0.0067 ms
    // to 0.130, the outputs equal) in the third. bad01f53f53248e5 (0.83) and a1f6cdf8874960a9
    // (0.96): their outputs' order follows their atomics, no comparison shows them equal yet.
    // a53a7977fe762268 (CS_IrradianceCache shading, 133 barriers: ten ORs of light masks over
    // the wave, 0x7208-0x13650, each the union a light loop serves): `lane_pairs` took it in
    // one try and left it to the exchange form in the eight after it, for a reason not
    // found; not measured (its captures do not replay); to be named by hash once that is
    // understood.
]
