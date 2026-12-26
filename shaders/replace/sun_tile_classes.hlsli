// The classes of a tile of the ray-traced sun shadow, as CS_CalcRTClassificationListCounts
// (67353810417f6c19, 0x144-0x274) and CS_WriteRTClassificationResults (4e9b58cc637d9272, 0x140-0x270)
// make them from the tile's packed word and dword 0 of the pass's constants (k0): the same code in both.
// A mask of the classes (bit c for class c), none unless bit 0 of the word is set:
//   bit1 == 0, bit15 == 0: bit11 ? (bit10 ? 15 : 10) : (bit10 ? 6 : 1)        (0x190-0x1b0)
//   bit1 == 0, bit15 == 1: bit11 ? 16 | bit10 : 7 + bit10                     (0x1b8-0x1c8)
//   bit1 == 1:             bit11 ? (bit10 ? 13 : 9) : (bit10 ? 4 : 0)          (0x1d4-0x1dc)
// and the ray-rate class 22 + level (0x1e4-0x248): the level is bits 22 and 23 of k0, one less (not below
// 0) where the tile's bit 6 and k0's bit 18 are set; where k0's bit 7 is set the tile's bits 4 and 5 are
// added and the sum held to 2 (a signed minimum).
//
// SUN_FULL_RATE (the build's `sun-full-rate` variants, LARP_SUN_FULL_RATE=1): the level is 0 for every
// tile to trace, the rule of Fidelity fd1500e by 808squigg (GPL-3.0-or-later) that patches the add at
// 0x248 / 0x244 into a move of 22.
uint sun_tile_classes(uint word, uint k0)
{
    if ((word & 1u) == 0u)
        return 0u;
    bool b10 = (word & 0x400u) != 0u;
    bool b11 = ((word >> 11u) & 1u) == 1u;
    uint c0;
    if ((word & 2u) == 0u)
    {
        if ((word & 0x8000u) == 0u)
            c0 = b11 ? (b10 ? 15u : 10u) : (b10 ? 6u : 1u);
        else
            c0 = b11 ? (16u | (b10 ? 1u : 0u)) : (7u + (b10 ? 1u : 0u));
    }
    else
    {
        uint low = b10 ? 4u : 0u;
        c0 = b11 ? (low | 9u) : low;
    }
#ifdef SUN_FULL_RATE
    int level = 0;
#else
    int base = int((k0 >> 22u) & 3u);
    bool less = ((word >> 6u) & 1u) == 1u && ((k0 >> 18u) & 1u) != 0u;
    int level = less ? max(base - 1, 0) : base;
    if (((k0 >> 7u) & 1u) != 0u)
        level = min(2, int((word >> 5u) & 1u) + int((word >> 4u) & 1u) + level);
#endif
    // (0x250-0x274: 1 << class for a class above -1; the shift takes the class's low five bits)
    return (1u << (c0 & 31u)) | (1u << (uint(22 + level) & 31u));
}
