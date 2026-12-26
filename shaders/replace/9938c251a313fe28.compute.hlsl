// 9938c251a313fe28, compute: CS_SkyRadianceCache. The light that comes from the sky, the air and the clouds in every
// direction, kept for places on a grid around the camera: a square of texels a place, one texel a direction.
//
// Written from the console listing. A group is 8 x 8 texels, one thread a texel, no exchange between threads. A thread:
//   - finds its texel (a frame fills every `step`-th texel and leaves the others), its place of the grid and its
//     direction (the square folded onto the upper half of the directions);
//   - finds where the ray enters the atmosphere's shell and where it leaves it or meets the planet;
//   - marches: a step's fog and air (two exponential layers and one with a floor), the cloud shell (coverage, two
//     detail samples, four layers, cloud_layers.hlsli), the clouds' shadow map, and in cloud a second march of 4 or
//     more steps toward the sun; the light of the step and what it leaves of the light behind it;
//   - adds the sky's own picture where the air leaves something of it, averages with the texel's last value and stores.
//
// What it does differently from the translation makes no float another way: a step's constants are read once before the
// march and not in every turn (neither dxc nor the driver moves the reads; gather_classified.hlsli has the measurement
// for the same march), the views are opened once, and the texel's whole-number divisions are the host's, which are
// exact as the console's (whose quotient has two correction steps) for every size but 0.
//
// Compared on four recorded moments (with the frame's and the sky's constants of a later recording: the first ones were lost)
// and on six more with shaken constants: every word of the target is the translation's, in both forms.
// Outside the game, RTX 4080 SUPER, ms a dispatch: the translation 0.0202, direct 0.0124, plain 0.0128.
//
// Interface (the translation's): user data b0 space0 (dword 4 table 0, 5 table 1); t252, t253 space1; four samplers.
#include "view_heap_layout.hlsli"
#include "table_constants.hlsli"

// The constant views the translation reads through root views of their own: register, the table's root parameter, the
// entry, the end of the bytes read.
LARP_DIRECT_VIEW(128, 0, 101, 3424);    // table 0 +0xca0: the frame's constants
LARP_DIRECT_VIEW(129, 0, 99, 240);      // table 0 +0xc60: the sky's
LARP_DIRECT_VIEW(130, 1, 4, 576);       // table 1 +0x80: the clouds' shadow map's
LARP_DIRECT_VIEW(131, 1, 5, 208);       // table 1 +0xa0: the camera's

#include "table_views.hlsli"
#include "console_float.hlsli"
#include "cloud_layers.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };

SamplerState air_sampler : register(s0, space0);
SamplerState cloud_sampler : register(s1, space0);
SamplerState detail_sampler : register(s2, space0);
SamplerState map_sampler : register(s3, space0);

#define lmul mul_legacy_flat
#define lmulk mul_legacy_k
#define lmul_minus_k mul_legacy_minus_k

static const uint LOOP_GUARD = 4096u;                   // the translation's: such a thread leaves without a store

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
    return min(at < b.first ? offset : at, VIEW_MAX_BYTE);
}
float  c1(Bytes b, uint offset) { return asfloat(b.view.Load(at_byte(b, offset))); }
float2 c2(Bytes b, uint offset) { return asfloat(b.view.Load2(at_byte(b, offset))); }
float3 c3(Bytes b, uint offset) { return asfloat(b.view.Load3(at_byte(b, offset))); }
float4 c4(Bytes b, uint offset) { return asfloat(b.view.Load4(at_byte(b, offset))); }
uint4  u4(Bytes b, uint offset) { return b.view.Load4(at_byte(b, offset)); }

// v_max_f32 of 0 and a value: of the two zeros +0, of a NaN 0.
float max_zero(float x) { precise float r = max(0.0f, x); return select((asuint(x) & 0x7fffffffu) == 0u, 0.0f, r); }
// 1 / x, an infinity without its sign (v_cmp_class 0x204 and a select).
float rcp_inf_up(float x)
{
    const float r = rcp_(x);
    return select((asuint(r) & 0x7fffffffu) == 0x7f800000u, abs(r), r);
}
// v_mul_u24: the product of two numbers' low 24 bits.
uint mul24(uint a, uint b) { return (a & 0xffffffu) * (b & 0xffffffu); }

// The densest of the four layers with coverage, as cloud_density (cloud_layers.hlsli), but for the point itself and not
// for its shadow: the whole of the eroded amount counts.
float cloud_density_at(Bytes frame, float h, float4 coverage, float2 detail_a, float2 detail_b)
{
    const CloudRemainder left = cloud_remainder(frame);
    float density = 0.0f;
    [unroll]
    for (uint i = 0u; i < 4u; i += 1u)
    {
        [branch]
        if (0.0f < coverage[i])
        {
            CloudLayer l = cloud_layer(frame, i);
            l.eroded_share = 1.0f;
            density = hmax(density, cloud_layer_density(l, left, h, coverage[i], detail_a, detail_b));
        }
    }
    return density;
}

[numthreads(8, 8, 1)]
void main(uint3 group : SV_GroupID, uint3 thread : SV_GroupThreadID)
{
    const uint table0 = ud[1].x;
    const uint table1 = ud[1].y;
#ifdef LARP_DIRECT_CONSTANTS
    const Bytes frame = direct_view(larp_direct_128);
    const Bytes sky = direct_view(larp_direct_129);
#else
    const Bytes frame = constants_view(table_word(table0, 0xca0u));
    const Bytes sky = constants_view(table_word(table0, 0xc60u));
#endif
#ifdef LARP_DIRECT_CONSTANTS
    const Bytes shadow = direct_view(larp_direct_130);
    const Bytes camera = direct_view(larp_direct_131);
#else
    const Bytes shadow = constants_view(table_word(table1, 0x80u));
    const Bytes camera = constants_view(table_word(table1, 0xa0u));
#endif
    const Bytes planet_view = buffer_view(table_word(table0, 0x100u));
    const Bytes misc = buffer_view(table_word(table0, 0x120u));
    const Bytes sun_view = buffer_view(table_word(table0, 0x160u));
    const Bytes exposure = buffer_view(table_word(table0, 0xc0u));
    const Bytes ray_bounds = buffer_view(table_word(table1, 0x40u));
    RWTexture2D<float4> rw_cache = ResourceDescriptorHeap[table_slot(table1, 0x60u)];

    // ---- The texel: its place of the grid and its own texel of the place's square.
    float2 planet_xy = c2(planet_view, 600u);  // the planet's centre under the camera
    const uint4 grid = u4(frame, 0xae0u);               // y, z: the grid's first place, in places
    const float grid_reach = asfloat(grid.x);           // half the grid's width
    const uint square = u4(frame, 0xb10u).x;            // texels a side of a place's square
    float4 shell = c4(frame, 992u);  // the cloud shell: its floor, its top, 1 / thickness
    const uint4 pace = u4(frame, 0xad0u);               // x, y the first texel, z the step, w the places a side
    float4 centre = c4(frame, 2320u);  // z the planet's radius at the ground, w half the longest ray
    const uint2 texel = pace.xy + pace.z * ((group.xy << 3u) + thread.xy);
    const uint2 square_of = texel / square;
    const uint2 in_square = texel - square_of * square;
    const uint2 place_at = grid.yz + square_of;

    // ---- The direction: the square's corners folded down onto the upper half.
    const float inv_square = rcp_(float(square));
    const float2 on_square = float2(fmad(lmul(inv_square, fadd(0.5f, float(in_square.x))), 2.0f, -1.0f),
                                    fmad(lmul(inv_square, fadd(0.5f, float(in_square.y))), 2.0f, -1.0f));
    float2 slant = float2(fmul(fadd(on_square.y, on_square.x), 0.5f), fmul(fsub(on_square.x, on_square.y), 0.5f));
    float up = fsub(fsub(1.0f, abs(slant.x)), abs(slant.y));
    float inv_length = rsq_(fmad(up, up, fmad(slant.x, slant.x, fmul(slant.y, slant.y))));
    float3 dir = float3(lmul(slant.x, inv_length), lmul(slant.y, inv_length), lmul(inv_length, up));
    const float inv_places = rcp_(float(pace.w));
    const float2 origin = float2(fmad(grid_reach, lmul(fadd(0.5f, float(int(place_at.x))), inv_places), fneg(grid_reach)),
                                 fmad(grid_reach, lmul(fadd(0.5f, float(int(place_at.y))), inv_places), fneg(grid_reach)));

    // ---- Where the ray begins and ends: the shell's floor, its top, the planet (in kilometres).
    float slant_sq = fmad(dir.x, dir.x, fmul(dir.y, dir.y));
    float dir_sq = fmad(dir.z, dir.z, slant_sq);
    float floor_radius = fadd(shell.x, centre.z);
    float top_radius = fadd(shell.y, centre.z);
    float from_centre_sq = fmad(centre.z, centre.z, fmad(fsub(origin.x, planet_xy.x), fsub(origin.x, planet_xy.x), fmul(fsub(origin.y, planet_xy.y), fsub(origin.y, planet_xy.y))));
    float two_b = fmul(fmad(centre.z, dir.z, fmad(fsub(origin.x, planet_xy.x), dir.x, lmul(fsub(origin.y, planet_xy.y), dir.y))), 2.0f);
    float half_inv = rcp_(fadd(dir_sq, dir_sq));
    float floor_disc = fmad(two_b, two_b, fneg(lmul(lmulk(dir_sq, 4.0f), fmad(floor_radius, fneg(floor_radius), from_centre_sq))));
    const bool meets_floor = and(!(0.0f > floor_disc), !(0.0f == dir_sq));
    float floor_near = select(meets_floor, lmul(fsub(fneg(two_b), sqrt_(floor_disc)), half_inv), -1.0f);
    float floor_far = select(meets_floor, lmul(fsub(sqrt_(floor_disc), two_b), half_inv), -1.0f);
    float start = vmax(max_zero(floor_near), floor_far);
    float longest = fadd(centre.w, centre.w);
    float top_disc = fmad(fneg(lmulk(dir_sq, 4.0f)), fmad(fneg(top_radius), top_radius, from_centre_sq), fmul(two_b, two_b));
    const bool meets_top = and(!(0.0f > top_disc), !(0.0f == dir_sq));
    float top_near = select(meets_top, lmul(fsub(fneg(two_b), sqrt_(top_disc)), half_inv), -1.0f);
    float top_far = select(meets_top, lmul(fsub(sqrt_(top_disc), two_b), half_inv), -1.0f);
    float4 planet = c4(sky, 32u);  // x the radius, y, z the centre, w its height, in kilometres
    float3 to_planet = float3(fmad(0.001f, origin.x, fneg(planet.y)), fmad(0.001f, origin.y, fneg(planet.z)), fsub(planet.x, planet.w));
    float planet_two_b = fmul(fmad(to_planet.z, dir.z, fmad(to_planet.x, dir.x, lmul(to_planet.y, dir.y))), 2.0f);
    float planet_disc = fmad(planet_two_b, planet_two_b, fneg(lmul(lmulk(dir_sq, 4.0f), fmad(fneg(planet.x), planet.x, fmad(to_planet.z, to_planet.z, fmad(to_planet.x, to_planet.x, fmul(to_planet.y, to_planet.y)))))));
    const bool meets_planet = and(!(0.0f > planet_disc), !(0.0f == dir_sq));
    float planet_near = select(meets_planet, fmul(1000.0f, lmul(fsub(fneg(planet_two_b), sqrt_(planet_disc)), half_inv)), -1000.0f);
    float planet_far = select(meets_planet, fmul(1000.0f, lmul(fsub(sqrt_(planet_disc), planet_two_b), half_inv)), -1000.0f);
    float march_end;
    [branch]
    if (0.0f < planet_far && 0.0f < planet_near && !(c1(ray_bounds, 56u) >= longest))
    {
        march_end = vmin(vmin(longest, planet_near), planet_far);
    }
    else
    {
        const float top_last = vmax(top_near, top_far);
        march_end = (0.0f < top_far || 0.0f < top_near) ? vmin(longest, top_last) : 0.0f;
    }
    const float least_left = c1(frame, 0x418u);         // the march ends when less of the light behind is left
    const float farthest = c1(frame, 0x808u);
    const float end = vmin(farthest, march_end);

    float3 light = 0.0f;
    float3 left = 1.0f;                                 // of the light behind
    [branch]
    if (start <= end && least_left < 1.0f)
    {
        // ---- What the whole march needs, read once.
        float4 shell_top = c4(sky, 80u);  // x the atmosphere's radius
        float4 haze = c4(sky, 96u);  // x, y, z the scattering less the extinction, w Mie's g
        float4 floor_layer = c4(sky, 112u);
        const float droplet_size = c1(frame, 0x7ecu);
        float4 sun_dir = c4(frame, 1168u);
        float4 light_step = c4(frame, 1184u);  // the way to the sun
        float4 no_balance = c4(shadow, 48u);
        float4 sun_colour = c4(frame, 1104u);  // x, y, z by height, w the second glow's switch
        float4 air_a = c4(sky, 48u);  // the two exponential layers: x the scale height, y, z, w the amounts
        float4 air_b = c4(sky, 64u);
        float4 floor_amount = c4(sky, 128u);
        float4 glow_rules = c4(sky, 0u);
        float4 glow_offset = c4(sky, 16u);
        float4 multiple = c4(sky, 176u);
        float2 far_fade = c4(sky, 192u).xy;
        float4 fade_rules = c4(sky, 224u);
        float4 air_colour = c4(frame, 2592u);
        const float map_scale = c1(frame, 0x3f0u);
        const float2 detail_scale = c2(frame, 0x960u);
        float3 cloud_extinction = c4(frame, 944u).xyz;
        const float3 detail_offset_a = c3(frame, 0x7b0u);
        const float3 detail_offset_b = c3(frame, 0x7c0u);
        float3 cloud_albedo = c4(frame, 848u).xyz;
        const float3 camera_place = c3(camera, 0xc0u);
        float4 shadow_x = c4(shadow, 528u);
        float4 shadow_y = c4(shadow, 544u);
        float4 shadow_z = c4(shadow, 560u);
        float4 shadow_floor = c4(frame, 1088u);
        const float sun_strength = c1(sun_view, 156u);
        const float ambient_strength = c1(exposure, 8u);
        float4 powder_scale = c4(frame, 2080u);
        float4 powder_offset = c4(frame, 2096u);
        const float brightest = c1(misc, 1224u);
        Texture2D<float4> air_light = ResourceDescriptorHeap[table_slot(table0, 0x520u)];
        Texture2D<float4> sky_glow = ResourceDescriptorHeap[table_slot(table0, 0x700u)];
        Texture3D<float4> cloud_coverage = ResourceDescriptorHeap[table_slot(table0, 0x340u)];
        Texture3D<float4> cloud_detail = ResourceDescriptorHeap[table_slot(table0, 0x300u)];
        Texture2D<float4> cloud_shadow = ResourceDescriptorHeap[table_slot(table0, 0x800u)];
        Texture1D<float4> height_light = ResourceDescriptorHeap[table_slot(table0, 0xb20u)];
        Texture3D<float4> cloud_ambient = ResourceDescriptorHeap[table_slot(table0, 0xa20u)];

        // The step's length: about 200 m overhead, 400 m at the horizon, 8 steps at least.
        const float step_wanted = fmul(200.0f, fsub(2.0f, clamp01(fmul(fadd(-0.25f, dir.z), 2.0f))));
        const float steps = rndne_(lmul(fsub(end, start), rcp_rounded(step_wanted)));
        const float first_step = hmax(1e-06f, lmul(fsub(end, start), rcp_(hmax(8.0f, steps))));

        // The phase functions of the angle between the ray and the sun: two lobes fitted to the droplets' size (Henyey and
        // Greenstein, Draine), the air's and the haze's.
        float inv_dir = rsq_(dir_sq);
        float cosine_raw = fmad(sun_dir.z, lmul(inv_dir, dir.z), fmad(sun_dir.x, lmul(inv_dir, dir.x), lmul(sun_dir.y, lmul(inv_dir, dir.y))));
        float cosine = med3_flat(cosine_raw, -1.0f, 1.0f);
        float lobe_a = exp2_(fmad(rcp_(fadd(3.91029f, c4(frame, 2016u).w)), -3.1837249f, -0.61882097f));
        float lobe_b = exp2_(fmul(-0.1429086f, rcp_(fadd(-1.67154f, c4(frame, 2016u).w))));
        float lobe_a_alpha = exp2_(fmad(rcp_(fadd(5.52825f, c4(frame, 2016u).w)), -11.964097f, 5.229611f));
        float lobe_a_norm = lmul(lmulk(fmad(fneg(lobe_a), lobe_a, 1.0f), 0.07957747f), rcp_(exp2_(fmul(1.5f, log2_(fmad(fneg(fadd(cosine, cosine)), lobe_a, fmad(lobe_a, lobe_a, 1.0f)))))));
        float lobe_a_shape = fmad(fmul(cosine, cosine), lobe_a_alpha, 1.0f);
        float lobe_b_phase = lmul(lmulk(fmad(fneg(lobe_b), lobe_b, 1.0f), 0.07957747f), rcp_(exp2_(fmul(1.5f, log2_(fmad(fneg(fadd(cosine, cosine)), lobe_b, fmad(lobe_b, lobe_b, 1.0f)))))));
        float cloud_phase = fmad(fmad(lmul(lobe_a_norm, lobe_a_shape), rcp_(fmad(lmulk(lobe_a_alpha, 0.33333334f), fmad(fmul(lobe_a, lobe_a), 2.0f, 1.0f), 1.0f)), fneg(lobe_b_phase)), exp2_(fmad(rcp_(fadd(-0.641583f, c4(frame, 2016u).w)), -0.8642969f, -0.96067333f)), lobe_b_phase);
        float air_phase_base = fmad(cosine, cosine, 1.0f);
        float rayleigh = lmulk(air_phase_base, 0.059683103f);
        float haze_phase = lmul(lmul(lmul(lmulk(fmad(fneg(haze.w), haze.w, 1.0f), 0.119366206f), rcp_(fmad(haze.w, haze.w, 2.0f))), air_phase_base), rcp_(exp2_(fmul(1.5f, log2_(fmad(fneg(fadd(cosine, cosine)), haze.w, fmad(haze.w, haze.w, 1.0f)))))));

        // The march's jitter: a hash of the direction's bits.
        const uint seed_y = 12616645u * (asuint(dir.y) & 0xffffffu) + 1013904223u;
        const uint seed_z = 12616645u * (asuint(dir.z) & 0xffffffu) + 1013904223u;
        const uint seed_x = mul24(seed_y, seed_z) + 12616645u * (asuint(dir.x) & 0xffffffu) + 1013904223u;
        const uint mixed_y = mul24(seed_x, seed_z) + seed_y;
        const uint mixed_z = mul24(seed_x, mixed_y) + seed_z;
        const uint hash = mul24((mixed_y >> 12u) ^ mixed_y, (mixed_z >> 12u) ^ mixed_z) + ((seed_x >> 12u) ^ seed_x);
        const float jitter = fmul(asfloat(0x33800000u), float(hash & 0xffffffu));

        float along = start;
        float step = first_step;
        uint turn = 0u;
        [loop]
        for (;;)
        {
            step = vmin(step, hmax(0.01f, fsub(end, along)));
            const float at_jittered = fmad(step, jitter, along);
            const float at = vmin(at_jittered, end);
            float3 place = float3(fmad(at, dir.x, origin.x), fmad(at, dir.y, origin.y), lmul(at, dir.z));  // z: the height over the origin
            float place_z = fmad(at, dir.z, centre.z);
            float2 place_km = float2(lmulk(place.x, 0.001f), lmulk(place.y, 0.001f));
            float height_km = fmad(0.001f, place.z, planet.x);
            float radius_sq = fmad(height_km, height_km, fmad(place_km.x, place_km.x, fmul(place_km.y, place_km.y)));
            float radius = sqrt_(radius_sq);
            float centre_distance = sqrt_(fmad(place_z, place_z, fmad(fsub(place.x, planet_xy.x), fsub(place.x, planet_xy.x), fmul(fsub(place.y, planet_xy.y), fsub(place.y, planet_xy.y)))));
            float air_depth = fsub(shell_top.x, planet.x);
            float altitude = fsub(radius, planet.x);
            float inv_radius = rsq_(radius_sq);
            float3 normal = float3(lmul(place_km.x, inv_radius), lmul(place_km.y, inv_radius), lmul(height_km, inv_radius));
            float shell_height = clamp01(fmul(fsub(fsub(centre_distance, centre.z), shell.x), shell.z));
            float held_altitude = med3_flat(altitude, 0.05f, air_depth);
            const bool near_ground = radius <= fadd(0.05f, planet.x);
            float held_radius = fadd(planet.x, held_altitude);
            float3 held = float3(lmul(held_radius, normal.x), lmul(held_radius, normal.y), lmul(held_radius, normal.z));  // the place, held 50 m over the ground
            float3 air_place = float3(select(near_ground, held.x, place_km.x), select(near_ground, held.y, place_km.y), select(near_ground, held.z, height_km));
            float air_altitude = fsub(select(near_ground, sqrt_(fmad(held.z, held.z, fmad(held.x, held.x, fmul(held.y, held.y)))), radius), planet.x);
            float air_radius_sq = fmad(air_place.z, air_place.z, fmad(air_place.y, air_place.y, fmul(air_place.x, air_place.x)));
            float air_radius = sqrt_(air_radius_sq);

            // The cloud layers' coverage and the shadow map are asked for together with the air's tables.
            const bool in_shell = 1.0f > shell_height && 0.0f < shell_height;
            float4 coverage = 0.0f;
            [branch]
            if (in_shell)
            {
                coverage = cloud_coverage.SampleLevel(cloud_sampler, float3(fmad(map_scale, place.x, 0.5f), fmad(map_scale, place.y, 0.5f), shell_height), 0.0f);
            }

            // ---- The air: the sun's light through it and the glow of the sky at the place.
            float inv_air_radius = rsq_(air_radius_sq);
            float sun_height = fmad(sun_dir.z, lmul(air_place.z, inv_air_radius), fmad(sun_dir.x, lmul(air_place.x, inv_air_radius), lmul(sun_dir.y, lmul(air_place.y, inv_air_radius))));
            float to_top = fmad(fneg(sun_height), air_radius, sqrt_(fmad(air_radius_sq, fmad(sun_height, sun_height, -1.0f), fmul(shell_top.x, shell_top.x))));
            float below_top = fsub(shell_top.x, air_radius);
            float horizon_sq = max_zero(fmad(shell_top.x, shell_top.x, fneg(fmul(planet.x, planet.x))));
            float over_ground = sqrt_(max_zero(fsub(air_radius_sq, fmul(planet.x, planet.x))));
            float glow_v = clamp01(fmul(0.969697f, fadd(0.015625f, clamp01(fmul(max_zero(air_altitude), rcp_(air_depth))))));
            float glow_u = fmul(0.969697f, fadd(0.015625f, clamp01(fmad(fmad(sun_dir.z, normal.z, fmad(sun_dir.x, normal.x, lmul(sun_dir.y, normal.y))), 0.5f, 0.5f))));
            float air_scale = rcp_(fadd(fsub(sqrt_(horizon_sq), below_top), over_ground));
            float3 sunlight = air_light.SampleLevel(air_sampler, float2(lmul(fsub(max_zero(to_top), below_top), air_scale), lmul(over_ground, rsq_(horizon_sq))), 0.0f).xyz;
            float3 glow = sky_glow.SampleLevel(air_sampler, float2(clamp01(glow_u), glow_v), 0.0f).xyz;
            [branch]
            if (sun_colour.w > 0.0f)
            {
                const float3 second_glow = sky_glow.SampleLevel(air_sampler, float2(clamp01(fadd(glow_offset.x, glow_u)), glow_v), 0.0f).rgb;
                glow = float3(fmad(glow_rules.w, second_glow.x, glow.x), fmad(glow_rules.w, second_glow.y, glow.y), fmad(glow_rules.w, second_glow.z, glow.z));
            }
            float depth_scaled = lmulk(held_altitude, 1.442695f);
            float dense_a = exp2_(lmul(depth_scaled, rcp_(fneg(air_a.x))));
            float dense_b = exp2_(lmul(depth_scaled, rcp_(fneg(air_b.x))));
            const float floor_share = clamp01(select(floor_layer.x > held_altitude, fmad(floor_layer.z, held_altitude, floor_layer.y), fmad(floor_amount.x, held_altitude, floor_layer.w)));
            float3 scatter_a = float3(lmul(air_a.y, dense_a), lmul(air_a.z, dense_a), lmul(air_a.w, dense_a));
            float3 scatter_b = float3(lmul(air_b.y, dense_b), lmul(air_b.z, dense_b), lmul(air_b.w, dense_b));
            float3 scatter = float3(lmulk(fmad(air_b.y, dense_b, scatter_a.x), 0.001f), lmulk(fmad(air_b.z, dense_b, scatter_a.y), 0.001f), lmulk(fmad(air_b.w, dense_b, scatter_a.z), 0.001f));
            float3 extinction = float3(lmulk(fmad(floor_amount.y, floor_share, fmad(fadd(haze.x, air_b.y), dense_b, scatter_a.x)), 0.001f), lmulk(fmad(floor_amount.z, floor_share, fmad(fadd(haze.y, air_b.z), dense_b, scatter_a.y)), 0.001f), lmulk(fmad(floor_amount.w, floor_share, fmad(fadd(haze.z, air_b.w), dense_b, scatter_a.z)), 0.001f));

            // The sun behind the planet's edge, and the fade of the air near and far.
            float sunward = fmad(sun_dir.z, air_place.z, fmad(sun_dir.x, air_place.x, lmul(sun_dir.y, air_place.y)));
            float3 aside = float3(fmad(fneg(sunward), sun_dir.x, air_place.x), fmad(fneg(sunward), sun_dir.y, air_place.y), fmad(fneg(sunward), sun_dir.z, air_place.z));
            const float sun_seen = vmax(0.0f < sunward ? 1.0f : 0.0f, clamp01(fadd(fsub(1.0f, planet.x), sqrt_(fmad(aside.z, aside.z, fmad(aside.x, aside.x, fmul(aside.y, aside.y)))))));
            float near_share = clamp01(fmul(fade_rules.x, at));
            float bend = lmul(multiple.w, fsub(multiple.z, near_share));
            const bool under_knee = multiple.z > near_share;
            float knee_inv = rcp_(fadd(bend, near_share));
            float knee = select(under_knee, lmul(lmul(multiple.z, near_share), knee_inv), near_share);
            const float fade_near = fmad(fadd(multiple.y, -1.0f), clamp01(select(!under_knee, fmad(lmul(fadd(-1.0f, knee), fsub(1.0f, multiple.z)), rcp_(fsub(fsub(1.000001f, knee), select(under_knee, knee_inv, bend))), 1.0f), knee)), 1.0f);
            float fade_far = fmad(fsub(far_fade.y, far_fade.x), clamp01(fmad(centre_distance, fade_rules.y, fade_rules.z)), far_fade.x);
            float fade = lmul(fade_far, fade_near);
            float3 fog_extinction = float3(lmul(extinction.x, fade), lmul(extinction.y, fade), lmul(extinction.z, fade));
            float3 fog_scatter = float3(lmul(fade, scatter.x), lmul(fade, scatter.y), lmul(fade, scatter.z));
            float3 fog_light = float3(lmul(lmul(air_colour.x, fmad(lmul(sunlight.x, lmulk(fadd(lmul(scatter_a.x, rayleigh), lmul(scatter_b.x, haze_phase)), 0.001f)), sun_seen, lmul(glow_rules.y, lmul(glow.x, scatter.x)))), fade), lmul(lmul(air_colour.y, fmad(lmul(sunlight.y, lmulk(fadd(lmul(scatter_a.y, rayleigh), lmul(scatter_b.y, haze_phase)), 0.001f)), sun_seen, lmul(glow_rules.y, lmul(glow.y, scatter.y)))), fade), lmul(lmul(air_colour.z, fmad(lmul(sunlight.z, lmulk(fadd(lmul(scatter_a.z, rayleigh), lmul(scatter_b.z, haze_phase)), 0.001f)), sun_seen, lmul(glow_rules.y, lmul(glow.z, scatter.z)))), fade));
            float fog_most = vmax(vmax(fog_scatter.x, fog_scatter.y), fog_scatter.z);

            // ---- The clouds.
            float cloud = 0.0f;                         // the densest layer's density
            float3 extinct = fog_extinction;
            float3 cloud_light = 0.0f;                  // the albedo by the density
            float scatter_sum = fog_most;
            [branch]
            if (in_shell)
            {
                [branch]
                if (0.0f < coverage.w || 0.0f < coverage.z || 0.0f < coverage.x || 0.0f < coverage.y)
                {
                    const float fade_in = clamp01(fmul(32.0f, shell_height));
                    coverage = float4(lmul(fade_in, coverage.x), lmul(fade_in, coverage.y),
                                      lmul(fade_in, coverage.z), lmul(fade_in, coverage.w));
                    float2 a = cloud_detail.SampleLevel(detail_sampler, float3(fmad(detail_scale.x, place.x, c4(frame, 1968u).x), fmad(detail_scale.x, place.y, c4(frame, 1968u).y), fmad(detail_scale.x, place.z, c4(frame, 1968u).z)), 0.0f).xy;
                    float2 b = cloud_detail.SampleLevel(detail_sampler, float3(fmad(detail_scale.y, place.x, c4(frame, 1984u).x), fmad(detail_scale.y, place.y, c4(frame, 1984u).y), fmad(detail_scale.y, place.z, c4(frame, 1984u).z)), 0.0f).xy;
                    cloud = clamp01(cloud_density_at(frame, shell_height, coverage,
                        float2(fmad(a.x, 2.0f, -1.0f), fmad(a.y, 2.0f, -1.0f)), float2(fmad(b.x, 2.0f, -1.0f), fmad(b.y, 2.0f, -1.0f))));
                }
                cloud_light = float3(lmul(cloud_albedo.x, cloud), lmul(cloud_albedo.y, cloud), lmul(cloud_albedo.z, cloud));
                extinct = float3(fmad(cloud_extinction.x, cloud, extinct.x), fmad(cloud_extinction.y, cloud, extinct.y), fmad(cloud_extinction.z, cloud, extinct.z));
                scatter_sum = fadd(vmax(vmax(cloud_light.x, cloud_light.y), cloud_light.z), fog_most);
            }

            // The clouds' shadow on the place.
            float3 seen = float3(fadd(c4(camera, 192u).x, place.x), fadd(c4(camera, 192u).y, place.y), fadd(c4(camera, 192u).z, place.z));
            float shadow_u = fadd(shadow_x.w, fmad(shadow_x.z, seen.z, fmad(shadow_x.y, seen.y, lmul(shadow_x.x, seen.x))));
            float shadow_v = fadd(shadow_y.w, fmad(shadow_y.z, seen.z, fmad(shadow_y.y, seen.y, lmul(shadow_y.x, seen.x))));
            float2 on_map = float2(fmad(shadow_u, 2.0f, -1.0f), fmad(shadow_v, 2.0f, -1.0f));
            float3 occluder = 0.0f;                     // x the first cloud's depth, y the extinction, z the most
            float off_map = 1.0f;
            [branch]
            if (!or(abs(on_map.y) > 1.0f, abs(on_map.x) > 1.0f))
            {
                off_map = clamp01(lmul(10.0f, fadd(-0.9f, vmax(abs(on_map.x), abs(on_map.y)))));
                occluder = cloud_shadow.SampleLevel(map_sampler, float2(shadow_u, shadow_v), 1.0f).xyz;
            }
            float behind = fmad(occluder.y, fadd(shadow_z.w, fmad(shadow_z.z, seen.z, fmad(shadow_z.y, seen.y, lmul(shadow_z.x, seen.x)))), fneg(occluder.x));
            const float through = fadd(shadow_floor.y, exp2_(lmul_minus_k(vmin(occluder.z, max_zero(behind)), 1.442695f)));
            const float shadowed = clamp01(through);
            float4 by_height = height_light.SampleLevel(map_sampler, exp2_(fmul(0.25f, log2_(lmulk(place.z, 0.000125f)))), 0.0f);
            float3 sun_here = float3(lmul(c1(sun_view, 156u).x, lmul(sun_colour.x, by_height.x)), lmul(c1(sun_view, 156u).x, lmul(sun_colour.y, by_height.y)), lmul(c1(sun_view, 156u).x, lmul(sun_colour.z, by_height.z)));

            // ---- In cloud: the light that reaches the place through it, a march of 4 to 16 steps toward the sun.
            float3 cloud_glow = 0.0f;
            [branch]
            if (0.0f < cloud)
            {
                const float3 ambient = cloud_ambient.SampleLevel(cloud_sampler, float3(fmad(map_scale, place.x, 0.5f), fmad(map_scale, place.y, 0.5f), shell_height), 0.0f).xyz;
                const float3 ambient_light = float3(lmul(ambient_strength, ambient.x), lmul(ambient_strength, ambient.y),
                                                    lmul(ambient_strength, ambient.z));
                const float most_left = sqrt_(vmax(vmax(left.x, left.y), left.z));
                const int light_steps = int(hmax(4.0f, lmul(fmul(4.0f, clamp01(fadd(fmul(0.0002f, fneg(at_jittered)), 1.0f))), most_left)));
                float3 reaches = 1.0f;
                float walked = 0.0f;
                const float inv_steps = rcp_(float(light_steps));
                int i = 0;
                [loop]
                for (; i < min(light_steps, int(LOOP_GUARD)); i += 1)
                {
                    float share = lmul(fadd(0.5f, float(int(uint(i)))), inv_steps);
                    float walk = lmulk(fmul(share, share), 500.0f);
                    float3 lit = float3(fmad(light_step.x, walk, place.x), fmad(light_step.y, walk, place.y), fmad(light_step.z, walk, place.z));
                    float lit_height = clamp01(fmul(fsub(fsub(sqrt_(fmad(fadd(centre.z, lit.z), fadd(centre.z, lit.z), fmad(fsub(lit.x, planet_xy.x), fsub(lit.x, planet_xy.x), fmul(fsub(lit.y, planet_xy.y), fsub(lit.y, planet_xy.y))))), centre.z), shell.x), shell.z));
                    float shade = 0.0f;
                    [branch]
                    if (1.0f > lit_height && 0.0f < lit_height)
                    {
                        float4 cover = cloud_coverage.SampleLevel(cloud_sampler, float3(fmad(map_scale, lit.x, 0.5f), fmad(map_scale, lit.y, 0.5f), lit_height), 0.0f);
                        [branch]
                        if (0.0f < cover.w || 0.0f < cover.z || 0.0f < cover.x || 0.0f < cover.y)
                        {
                            const float fade_in = clamp01(fmul(32.0f, lit_height));
                            cover = float4(lmul(fade_in, cover.x), lmul(fade_in, cover.y),
                                           lmul(fade_in, cover.z), lmul(fade_in, cover.w));
                            float2 a = cloud_detail.SampleLevel(detail_sampler, float3(fmad(detail_scale.x, lit.x, c4(frame, 1968u).x), fmad(detail_scale.x, lit.y, c4(frame, 1968u).y), fmad(detail_scale.x, lit.z, c4(frame, 1968u).z)), 2.0f).xy;
                            float2 b = cloud_detail.SampleLevel(detail_sampler, float3(fmad(detail_scale.y, lit.x, c4(frame, 1984u).x), fmad(detail_scale.y, lit.y, c4(frame, 1984u).y), fmad(detail_scale.y, lit.z, c4(frame, 1984u).z)), 2.0f).xy;
                            shade = clamp01(cloud_density(frame, lit_height, cover,
                                float2(fmad(a.x, 2.0f, -1.0f), fmad(a.y, 2.0f, -1.0f)), float2(fmad(b.x, 2.0f, -1.0f), fmad(b.y, 2.0f, -1.0f))));
                        }
                    }
                    float stretch = lmul_minus_k(fsub(walk, walked), 1.442695f);
                    float3 kept = float3(lmul(exp2_(lmul(stretch, lmul(cloud_extinction.x, shade))), reaches.x), lmul(exp2_(lmul(stretch, lmul(cloud_extinction.y, shade))), reaches.y), lmul(exp2_(lmul(stretch, lmul(cloud_extinction.z, shade))), reaches.z));
                    reaches = kept;
                    walked = walk;
                    if (0.0f == reaches.z || 0.0f == reaches.y || 0.0f == reaches.x)
                    {
                        break;
                    }
                }
                [branch]
                if (i >= int(LOOP_GUARD) && light_steps > int(LOOP_GUARD))
                {
                    return;                             // the translation's guard: no store
                }
                float densest = vmax(vmax(asfloat(cloud_light.x), asfloat(cloud_light.y)), asfloat(cloud_light.z));
                float3 reach = float3(clamp01(fmul(1.010101f, fadd(-0.01f, reaches.x))), clamp01(fmul(1.010101f, fadd(-0.01f, reaches.y))), clamp01(fmul(1.010101f, fadd(-0.01f, reaches.z))));
                float shadow_soft = clamp01(fmul(1.1111112f, fadd(fadd(-0.1f, shadowed), fmul(clamp01(fsub(1.0f, through)), off_map))));
                float edge = clamp01(fmad(densest, powder_scale.x, powder_offset.x));
                float ambient_edge = clamp01(fmad(densest, powder_scale.z, powder_offset.z));
                float hides = fmad(abs(sun_colour.w), fadd(-1.0f, shadow_soft), 1.0f);
                float phase = fmad(0.31830987f, clamp01(fmad(densest, powder_scale.y, powder_offset.y)), mul_legacy_left(edge, cloud_phase));
                cloud_glow = float3(fmad(lmul(ambient_edge, ambient_light.x), fmad(0.75f, fmad(fneg(hides), reach.x, 1.0f), lmul(hides, reach.x)), lmul(lmul(lmul(sun_here.x, reach.x), phase), shadow_soft)), fmad(lmul(ambient_edge, ambient_light.y), fmad(0.75f, fmad(fneg(hides), reach.y, 1.0f), lmul(hides, reach.y)), lmul(lmul(lmul(sun_here.y, reach.y), phase), shadow_soft)), fmad(lmul(ambient_edge, ambient_light.z), fmad(0.75f, fmad(fneg(hides), reach.z, 1.0f), lmul(hides, reach.z)), lmul(lmul(lmul(sun_here.z, reach.z), phase), shadow_soft)));
            }

            // ---- The step's light, integrated over the step, and what the step lets through.
            float stretch = lmul_minus_k(step, 1.442695f);
            float3 passes = float3(exp2_(lmul(stretch, asfloat(extinct.x))), exp2_(lmul(stretch, asfloat(extinct.y))), exp2_(lmul(stretch, asfloat(extinct.z))));
            float fog_shadow = clamp01(fmul(1.3333334f, fadd(fadd(-0.25f, shadowed), lmul(fsub(shadow_floor.z, shadowed), off_map))));
            const float fog_weight = and(0.0f < scatter_sum, asuint(no_balance.w) == 0u) ? lmul(rcp_(scatter_sum), scatter_sum) : 1.0f;
            float3 step_light = float3(fmad(fog_weight, med3_flat(lmul(fog_light.x, fog_shadow), 0.0f, brightest), lmul(cloud_glow.x, asfloat(cloud_light.x))), fmad(fog_weight, med3_flat(lmul(fog_light.y, fog_shadow), 0.0f, brightest), lmul(cloud_glow.y, asfloat(cloud_light.y))), fmad(fog_weight, med3_flat(lmul(fog_light.z, fog_shadow), 0.0f, brightest), lmul(cloud_glow.z, asfloat(cloud_light.z))));
            const float3 here = float3(fmad(lmul(lmul(step_light.x, fsub(1.0f, passes.x)), rcp_(hmax(1e-06f, asfloat(extinct.x)))), left.x, light.x), fmad(lmul(lmul(step_light.y, fsub(1.0f, passes.y)), rcp_(hmax(1e-06f, asfloat(extinct.y)))), left.y, light.y), fmad(lmul(lmul(step_light.z, fsub(1.0f, passes.z)), rcp_(hmax(1e-06f, asfloat(extinct.z)))), left.z, light.z));
            light = here;
            float3 left_now = float3(lmul(passes.x, left.x), lmul(passes.y, left.y), lmul(passes.z, left.z));
            left = left_now;
            along = fadd(step, along);
            turn += 1u;
            if (turn > 9999u || (least_left >= left.z && least_left >= left.y && least_left >= left.x) || along > end)
            {
                break;
            }
            if (turn >= LOOP_GUARD)
            {
                return;
            }
        }
    }

    // ---- The sky's own picture behind the air.
    const float ramp = rcp_inf_up(fsub(1.0f, least_left));
    const float3 behind_share = float3(clamp01(lmul(ramp, fsub(left.x, least_left))),
                                       clamp01(lmul(ramp, fsub(left.y, least_left))),
                                       clamp01(lmul(ramp, fsub(left.z, least_left))));
    const float2 scales = c2(exposure, 8u);             // x what is stored to what is seen, y back
    [branch]
    if (0.0f < behind_share.z || 0.0f < behind_share.y || 0.0f < behind_share.x)
    {
        float tilt = rsq_(fmad(abs(dir.z), abs(dir.z), slant_sq));
        float spread = lmul(tilt, rcp_(fmad(abs(dir.z), tilt, 1.0f)));
        Texture2D<float4> sky_picture = ResourceDescriptorHeap[table_slot(table0, 0x4e0u)];
        const float3 picture = sky_picture.SampleLevel(detail_sampler, float2(fmad(lmul(dir.x, spread), 0.5f, 0.5f), fmad(lmul(dir.y, spread), 0.5f, 0.5f)), 0.0f).rgb;
        light = float3(fmad(scales.x, lmul(picture.x, behind_share.x), light.x),
                       fmad(scales.x, lmul(picture.y, behind_share.y), light.y),
                       fmad(scales.x, lmul(picture.z, behind_share.z), light.z));
    }

    // ---- The average with the texel's last value, where a frame fills only some of the texels.
    const uint2 to = square * (place_at % pace.w) + in_square;
    const float history = c1(frame, 0x7fcu);
    [branch]
    if (pace.z >= 2u && !(history <= 0.0f))
    {
        const float3 before = rw_cache[to].rgb;
        light = float3(fmad(history, fmad(scales.x, before.x, fneg(light.x)), light.x),
                       fmad(history, fmad(scales.x, before.y, fneg(light.y)), light.y),
                       fmad(history, fmad(scales.x, before.z, fneg(light.z)), light.z));
    }
    rw_cache[to] = float4(lmul(scales.y, light.x), lmul(scales.y, light.y), lmul(scales.y, light.z), 1.0f);
}
