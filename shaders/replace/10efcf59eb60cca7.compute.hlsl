// 10efcf59eb60cca7, compute: CS_MinMaxDilate5x5, min_max_disc.hlsli with a disc 25 texels across.
#include "table_constants.hlsli"
LARP_DIRECT_VIEW(128, 1, 8, 8); // table 1 + 0x100
LARP_DIRECT_VIEW(129, 1, 9, 340); // table 1 + 0x120
#define DISC_REACH 12u
#define DISC_ROWS 9u
#define DISC_ROW_REACH { 0u, 4u, 6u, 7u, 8u, 9u, 10u, 11u, 12u }
#define DISC_ROW_AT { 8u, 7u, 7u, 7u, 7u, 6u, 6u, 5u, 4u, 3u, 2u, 1u, 0u }
#include "min_max_disc.hlsli"
