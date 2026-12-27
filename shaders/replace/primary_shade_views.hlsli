#ifndef PRIMARY_SHADE_VIEWS_INCLUDED
#define PRIMARY_SHADE_VIEWS_INCLUDED

// The views of CS_Primary_Shade and of its twin that looks again at single rays (PRIMARY_SHADE_AGAIN): opened once, before
// everything else. Table 1 has another order in the twin.

// Table 1's entries that differ; the first of three constant views in a row there. The views that the translation reads through
// root views of their own are declared in the main files: the layer looks for them there.
#ifdef PRIMARY_SHADE_AGAIN
#define TABLE1_CONSTANTS 0x200u
#define LAMP_MASKS_ENTRY 0x180u
#else
#define TABLE1_CONSTANTS 0x1e0u
#define LAMP_MASKS_ENTRY 0x160u
#endif

#include "table_views.hlsli"
#include "console_float.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };

SamplerState map_sampler : register(s0, space0);
SamplerState texel_sampler : register(s1, space0);
SamplerState clamp_sampler : register(s2, space0);
SamplerState depth_sampler : register(s3, space0);
SamplerComparisonState compare_sampler : register(s4, space0);
SamplerState lamp_sampler : register(s5, space0);
SamplerState wrap_sampler : register(s6, space0);

#define lmul mul_legacy_flat
#define lmulk mul_legacy_k
#define lmul_minus_k mul_legacy_minus_k

struct Bytes { ByteAddressBuffer view; uint first; };
Bytes constants_view(uint word)
{
    ByteAddressBuffer view = ResourceDescriptorHeap[constants_slot(word)];
    Bytes b;
    b.view = view;
    b.first = constants_base(word);
    return b;
}
Bytes buffer_view(uint word)
{
    ByteAddressBuffer view = ResourceDescriptorHeap[raw_view_slot(word)];
    Bytes b;
    b.view = view;
    b.first = raw_view_base(word);
    return b;
}
#ifdef LARP_DIRECT_CONSTANTS
Bytes direct_view(ByteAddressBuffer view)
{
    Bytes b;
    b.view = view;
    b.first = 0u;
    return b;
}
#endif
uint at_byte(Bytes b, uint offset)
{
    const uint at = b.first + offset;
    return min(at < b.first ? offset : at, RAW_OFFSET_MAX);
}
float  c1(Bytes b, uint offset) { return asfloat(b.view.Load(at_byte(b, offset))); }
float2 c2(Bytes b, uint offset) { return asfloat(b.view.Load2(at_byte(b, offset))); }
float3 c3(Bytes b, uint offset) { return asfloat(b.view.Load3(at_byte(b, offset))); }
float4 c4(Bytes b, uint offset) { return asfloat(b.view.Load4(at_byte(b, offset))); }
uint   u1(Bytes b, uint offset) { return b.view.Load(at_byte(b, offset)); }
uint2  u2(Bytes b, uint offset) { return b.view.Load2(at_byte(b, offset)); }
uint3  u3(Bytes b, uint offset) { return b.view.Load3(at_byte(b, offset)); }
uint4  u4(Bytes b, uint offset) { return b.view.Load4(at_byte(b, offset)); }

uint bits(uint x, uint from, uint count) { return (x >> from) & ((1u << count) - 1u); }

// ---- Constants.
static Bytes frame;                             // the frame's: the haze, the water, the maps' places
static Bytes scene;                             // the probes' grids, the lamps' grid, the brightness of everything
static Bytes sky;                               // the planet and the air
static Bytes camera;
static Bytes pass_view;                         // this pass's switches
static Bytes shadow_view;                       // the sun's shadow cascades and its wide map
static Bytes sun_view;
static Bytes room_view;                         // the sun, and the tint of the light in rooms
static Bytes planet_view;                       // the maps over the whole land
static Bytes water_maps;                        // the two windows of the water's colour maps
static Bytes exposure;
static Texture2D<float4> exposure_now;
// ---- The rays and the probes.
static Buffer<float4> probe_list;
static Buffer<float4> ray_records;
static Texture2D<float4> ray_distances;
static Buffer<uint4> water_levels;              // a probe's: the water's plane by it
static Bytes ray_bounds;
static Buffer<float4> probe_rooms;              // a place of the grid that the rays start from: its room, its probe
static Buffer<float4> probe_words;              // a place of the grid that is read: its probe, or none, and its room
static Buffer<float4> probe_states;             // how far a probe is: 0 no light yet, 1 done
static Bytes probe_data;                        // a probe's sums of light, 56 bytes
static Texture2D<float4> probe_distances;       // what a probe sees: how far, a square of directions
static Texture2D<float4> probe_colours;         // and which light
// ---- The surface.
static Texture2D<float4> layer_table;           // the gloss by the angle
static Texture2D<float4> area_table;            // the lobes of a lamp with a size
static Texture2D<float4> land_heights;
static Texture2D<float4> land_cover;            // how much stands over the ground there, and takes light from it
static Texture2D<float4> night_map;
// ---- The sun.
static Texture2D<float4> sun_depths;            // its cascades: for comparisons
static Texture2D<float4> sun_nearest;           // the same: the nearest depth
static Texture2D<float4> sun_tints;             // the colour of what lets light through
static Texture2D<float4> sun_wide;              // the sun through the clouds, over the whole map
static Texture1D<float4> height_light;          // its colour by the height
static Bytes lists;                             // the sun's record in the next, in the upper half of dword 3
static Bytes light_records;                     // 32 bytes each: two switches of the shadow are read
// ---- The lamps.
static Buffer<float4> light_cells;              // the lamps of a cell, a bit a lamp
static Bytes lights;                            // a lamp, 512 bytes
static Bytes light_colours;
static Bytes shadow_records;                    // a lamp's shadow, 136 bytes
static Bytes lamp_cells;                        // the wide cells, 20 bytes
static Bytes cell_lamps;                        // a lamp of the wide cells, 92 bytes
static Texture2DArray<float4> lamp_masks;
static Texture2D<float4> lamp_pictures;
static Texture2D<float4> lamp_shades;
// ---- The air and the water.
static Bytes volumes;                           // boxes and balls of fog
static Texture3D<uint4> volume_cells;           // the volumes of a cell, a bit a volume
static Buffer<float4> volume_colours;
static Texture2D<float4> ground_fog;
static Texture2D<float4> patches;
static Texture2D<float4> air_table;
static Texture2DArray<float4> ambient_low;      // the light beyond the probes, by a map of the world: seven layers
static Texture2DArray<float4> ambient_high;
static Texture2D<float4> water_tint_wide;
static Texture2D<float4> water_tint_near;
static Texture2D<float4> water_murk_wide;
static Texture2D<float4> water_murk_near;
// ---- The sky.
static Texture2D<float4> ground_light;          // the light of the ground from above
static Texture2D<float4> sky_cache;             // CS_SkyRadianceCache's
static TextureCube<float4> sky_cube;
static TextureCube<float4> clouds_light;
static TextureCube<float4> clouds_left;

void open_views()
{
    const uint table0 = ud[1].x;
    const uint table1 = ud[1].y;
#ifdef LARP_DIRECT_CONSTANTS
    frame = direct_view(larp_direct_128);
    shadow_view = direct_view(larp_direct_129);
    sky = direct_view(larp_direct_130);
    pass_view = direct_view(larp_direct_131);
    water_maps = direct_view(larp_direct_132);
    camera = direct_view(larp_direct_133);
#else
    frame = constants_view(table_word(table0, 0xbc0u));
    shadow_view = constants_view(table_word(table1, TABLE1_CONSTANTS));
    sky = constants_view(table_word(table0, 0xb80u));
    pass_view = constants_view(table_word(table1, TABLE1_CONSTANTS + 0x40u));
    water_maps = constants_view(table_word(table0, 0xc00u));
    camera = constants_view(table_word(table1, TABLE1_CONSTANTS + 0x20u));
#endif
    volumes = constants_view(table_word(table0, 0xba0u));
    scene = buffer_view(table_word(table0, 0x280u));
    exposure = buffer_view(table_word(table0, 0x220u));
    planet_view = buffer_view(table_word(table0, 0x2e0u));
    sun_view = buffer_view(table_word(table0, 0x340u));
    room_view = buffer_view(table_word(table1, 0x20u));
    exposure_now = ResourceDescriptorHeap[table_slot(table0, 0x760u)];

    probe_list = ResourceDescriptorHeap[table_slot(table1, 0x0u)];
    ray_records = ResourceDescriptorHeap[table_slot(table1, 0x100u)];
    ray_distances = ResourceDescriptorHeap[table_slot(table1, 0x120u)];
    water_levels = ResourceDescriptorHeap[table_slot(table1, 0x60u)];
    ray_bounds = buffer_view(table_word(table1, 0xe0u));
    probe_rooms = ResourceDescriptorHeap[table_slot(table0, 0x4a0u)];
    probe_words = ResourceDescriptorHeap[table_slot(table0, 0x2c0u)];
    probe_states = ResourceDescriptorHeap[table_slot(table0, 0x420u)];
    probe_data = buffer_view(table_word(table0, 0x100u));
    probe_distances = ResourceDescriptorHeap[table_slot(table0, 0x820u)];
    probe_colours = ResourceDescriptorHeap[table_slot(table0, 0x8a0u)];

    layer_table = ResourceDescriptorHeap[table_slot(table0, 0x900u)];
    area_table = ResourceDescriptorHeap[table_slot(table0, 0x780u)];
    land_heights = ResourceDescriptorHeap[table_slot(table0, 0x4c0u)];
    land_cover = ResourceDescriptorHeap[table_slot(table0, 0xa00u)];
    night_map = ResourceDescriptorHeap[table_slot(table0, 0x8c0u)];

    sun_depths = ResourceDescriptorHeap[table_slot(table0, 0x5a0u)];
    sun_nearest = ResourceDescriptorHeap[table_slot(table0, 0x720u)];
    sun_tints = ResourceDescriptorHeap[table_slot(table0, 0x6a0u)];
    sun_wide = ResourceDescriptorHeap[table_slot(table0, 0x860u)];
    height_light = ResourceDescriptorHeap[table_slot(table0, 0xa60u)];
    lists = buffer_view(table_word(table0, 0x480u));
    light_records = buffer_view(table_word(table0, 0xc0u));

    light_cells = ResourceDescriptorHeap[table_slot(table0, 0x3e0u)];
    lights = buffer_view(table_word(table0, 0x320u));
    light_colours = buffer_view(table_word(table0, 0x360u));
    shadow_records = buffer_view(table_word(table0, 0x0u));
    lamp_cells = buffer_view(table_word(table0, 0x1c0u));
    cell_lamps = buffer_view(table_word(table0, 0x80u));
    lamp_masks = ResourceDescriptorHeap[table_slot(table1, LAMP_MASKS_ENTRY)];
    lamp_pictures = ResourceDescriptorHeap[table_slot(table0, 0x960u)];
    lamp_shades = ResourceDescriptorHeap[table_slot(table0, 0x6c0u)];

    volume_cells = ResourceDescriptorHeap[table_slot(table0, 0x7e0u)];
    volume_colours = ResourceDescriptorHeap[table_slot(table0, 0x180u)];
    ground_fog = ResourceDescriptorHeap[table_slot(table0, 0x5c0u)];
    patches = ResourceDescriptorHeap[table_slot(table0, 0x640u)];
    air_table = ResourceDescriptorHeap[table_slot(table0, 0x660u)];
    ambient_low = ResourceDescriptorHeap[table_slot(table0, 0x680u)];
    ambient_high = ResourceDescriptorHeap[table_slot(table0, 0x620u)];
    water_tint_wide = ResourceDescriptorHeap[table_slot(table0, 0x840u)];
    water_tint_near = ResourceDescriptorHeap[table_slot(table0, 0x5e0u)];
    water_murk_wide = ResourceDescriptorHeap[table_slot(table0, 0xaa0u)];
    water_murk_near = ResourceDescriptorHeap[table_slot(table0, 0x580u)];

    ground_light = ResourceDescriptorHeap[table_slot(table0, 0x520u)];
    sky_cache = ResourceDescriptorHeap[table_slot(table0, 0x880u)];
    sky_cube = ResourceDescriptorHeap[table_slot(table0, 0xb40u)];
    clouds_light = ResourceDescriptorHeap[table_slot(table0, 0x8e0u)];
    clouds_left = ResourceDescriptorHeap[table_slot(table0, 0xa40u)];
}

#endif
