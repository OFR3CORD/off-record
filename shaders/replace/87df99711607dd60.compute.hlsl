// 87df99711607dd60, compute: Gather_Classified with the local fog volumes, for the tiles of class 19: the march of
// the sky, the fog, the clouds and the local volumes along the ray of every pixel of a classified 8 x 4 tile
// (gather_classified.hlsli has what it does). Its twin for class 3 is 915ed81ea580a276.
//
// Compared on two recorded frames (the balcony door by day), both forms: the eight 2-D outputs have the game's bits.
// The two volumes differ from the translation's only in columns that two or more pixels write without an order.
// Outside the game, alone, RTX 4080 SUPER, ms a dispatch (the translation, direct, plain): 0.65, 0.44, 0.46 and 0.90, 0.62, 0.65.
#include "table_constants.hlsli"

// The constant views the translation reads through root views of their own: register, the table's root
// parameter, the entry, the end of the bytes read. (Table 0 +0xc80 holds the volumes here and stays in the list.)
LARP_DIRECT_VIEW(128, 0, 101, 3424);    // table 0 +0xca0: the frame's constants
LARP_DIRECT_VIEW(129, 0, 99, 240);      // table 0 +0xc60: the sky's
LARP_DIRECT_VIEW(131, 1, 19, 576);      // table 1 +0x260: the shadows'
LARP_DIRECT_VIEW(132, 1, 20, 480);      // table 1 +0x280: the camera's

#define GATHER_CLASS 19u
#define GATHER_LOCAL_VOLUMES 1
// (Named here, not only in what is included: the build looks for it in this file, and makes the version for the larger view heap
// (AMD) only then. One replacement without that version keeps every program of a run on the smaller heap.)
#include "view_heap_layout.hlsli"
#include "gather_classified.hlsli"
