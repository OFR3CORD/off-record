// 776d835da5ffa646, compute: Gather_Classified for the tiles of class 18: the march of the sky, the fog and the clouds
// along the ray of every pixel of a classified 8 x 4 tile (gather_classified.hlsli has what it does).
// Its twin for class 2 is 8bbcbda6008eaa37: the same console code but for the class.
//
// Compared on two recorded frames (the balcony door by day), both forms, with tiles put into the empty list of this class: the tiles of
// its sister class, 96 of the whole picture, and all 1,845. The eight 2-D outputs have the translation's bits; the two volumes differ
// only in columns that two or more pixels write without an order (worked out from the frame's depths). GATHER_CONTROL 5 fails both.
// Outside the game, RTX 4080 SUPER, ms a dispatch (the translation, direct, plain): 0.69, 0.47, 0.47 (14 tiles) and 0.54, 0.37, 0.37 (96 tiles).
#include "table_constants.hlsli"

// The constant views the translation reads through root views of their own: register, the table's root
// parameter, the entry, the end of the bytes read.
LARP_DIRECT_VIEW(128, 0, 101, 3424);    // table 0 +0xca0: the frame's constants
LARP_DIRECT_VIEW(129, 0, 99, 240);      // table 0 +0xc60: the sky's
LARP_DIRECT_VIEW(130, 0, 100, 16);      // table 0 +0xc80: the scale of the limits' texture
LARP_DIRECT_VIEW(131, 1, 19, 576);      // table 1 +0x260: the shadows'
LARP_DIRECT_VIEW(132, 1, 20, 480);      // table 1 +0x280: the camera's

#define GATHER_CLASS 18u
#include "gather_classified.hlsli"
