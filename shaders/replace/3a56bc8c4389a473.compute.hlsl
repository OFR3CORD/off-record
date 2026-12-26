// 3a56bc8c4389a473, compute: CS_MinMaxDilate3x3, min_max_disc.hlsli with a disc 7 texels across.
#include "table_constants.hlsli"
LARP_DIRECT_VIEW(128, 1, 8, 8); // table 1 + 0x100
LARP_DIRECT_VIEW(129, 1, 9, 340); // table 1 + 0x120
#define DISC_REACH 3u
#define DISC_ROWS 3u
#define DISC_ROW_REACH { 0u, 2u, 3u }
#define DISC_ROW_AT { 2u, 1u, 1u, 0u }
#include "min_max_disc.hlsli"
