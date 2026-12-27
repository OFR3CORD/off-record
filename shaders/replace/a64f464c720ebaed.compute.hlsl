// a64f464c720ebaed, compute: CS_CloudMultiScatteringCache_TimeSliced. The light that has been scattered more than once in the clouds, kept for
// places on a grid of 128 x 128 x 8 through the cloud shell: one place of each 2 x 2 x 2 a frame, eight rays a place.
//
// Written from the translation. A group is 4 x 4 x 4 places, eight blocks of 2 x 2 x 2, a thread a ray of its block's place. A thread:
//   - looks up whether there is a cloud at the place; if not, its ray gives nothing;
//   - marches its ray to the shell's edge or the planet: a step's coverage and two detail samples, the four layers' density
//     (cloud_layers.hlsli); in a cloud four steps toward the sun, the light of this cache one frame ago, the sky's by the lobes' table;
//   - adds what comes from behind the clouds: the ground's light below, the sky's picture above;
//   - then as a place: takes the mean of its block's eight rays if it is the place of this frame, else its last value, mixes in the
//     last one, adds lightning, and stores the light alone and with the lightning.
//
// What it does differently: a block's eight rays lie in one wave, so their sum is eight reads of lanes: no group memory, no
// barrier (the translation has 4), and nothing is gathered where no place of the wave asks for it (a clear sky). A step without a cloud
// goes on to the next one without the air's table, which gives nothing there. The four steps to the sun are always four (4 is both bounds
// of their number); their coverage is asked for at once. The march's constants are read once before it, the layers' where a layer is there.
//
// Compared: every texel of both targets is the translation's, in both forms, on four recorded moments (one of them a clear sky; the
// others' sky constants are of a later recording: the first ones were lost), on four with shaken constants and on six with switches
// and tables changed (lightning, targets not packed, rays that do not end at the planet, no last value, both lobes). A fault planted in
// any branch is found there, but for one side that none of these inputs reaches: a ray without a length.
// Outside the game, RTX 4080 SUPER, ms a dispatch: the translation 0.078 to 0.089, both forms 0.056 to 0.064; under a clear sky
// 0.0083, both forms 0.0080 (the same within the spread).
//
// The threads of a wave have to be 32 in a row (crates/larp-gpu/src/waverows.rs, NATIVES_ON_ROWS: refused on a card where they are not).
//
// Interface (the translation's): user data b0 space0 (dword 4 table 0, 5 table 1); t252, t253 space1; three samplers.
#include "view_heap_layout.hlsli"
#include "table_constants.hlsli"

// The constant views the translation reads through root views of their own: register, the table's root parameter, the
// entry, the end of the bytes read. (The frame's constants it reads through the list, and so does this.)
LARP_DIRECT_VIEW(128, 0, 99, 48);       // table 0 +0xc60: the sky's constants

#include "table_views.hlsli"
#include "console_float.hlsli"
#include "cloud_layers.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };

SamplerState volume_sampler : register(s0, space0);
SamplerState table_sampler : register(s1, space0);
SamplerState detail_sampler : register(s2, space0);

#define lmul mul_legacy_flat
#define lmulk mul_legacy_k
#define lmul_minus_k mul_legacy_minus_k

static const float OVER_TWO_PI = asfloat(0x3e22f983u);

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
#define CONSTANTS(register_, table_, at_) direct_view(larp_direct_##register_)
#else
#define CONSTANTS(register_, table_, at_) constants_view(table_word(table_, at_))
#endif
uint at_byte(Bytes b, uint offset)
{
    const uint at = b.first + offset;
    return min(at < b.first ? offset : at, VIEW_MAX_BYTE);
}
float  c1(Bytes b, uint offset) { return asfloat(b.view.Load(at_byte(b, offset))); }
float2 c2(Bytes b, uint offset) { return asfloat(b.view.Load2(at_byte(b, offset))); }
float4 c4(Bytes b, uint offset) { return asfloat(b.view.Load4(at_byte(b, offset))); }

uint bits(uint x, uint first, uint count) { return (x >> first) & ((1u << count) - 1u); }
// 1 / x, an infinity without its sign (v_cmp_class 0x204 and a select).
float rcp_inf_up(float x)
{
    const float r = rcp_(x);
    return select((asuint(r) & 0x7fffffffu) == 0x7f800000u, abs(r), r);
}

float3 c3(Bytes b, uint offset) { return asfloat(b.view.Load3(at_byte(b, offset))); }
uint u1(Bytes b, uint offset) { return b.view.Load(at_byte(b, offset)); }
// v_max_f32 of 0 and a value: of the two zeros +0, of a NaN 0.
float max_zero(float x) { precise float r = max(0.0f, x); return select((asuint(x) & 0x7fffffffu) == 0u, 0.0f, r); }
float3 max_zero3(float3 x) { return float3(max_zero(x.x), max_zero(x.y), max_zero(x.z)); }
uint pack_light(float3 c)
{
    const float r = med3_flat(c.x, 0.0f, 65408.0f);
    const float g = med3_flat(c.y, 0.0f, 65408.0f);
    const float b = med3_flat(c.z, 0.0f, 65408.0f);
    const float most = vmax(vmax(hmax(asfloat(0x37800000u), r), g), b);
    const uint exponent = 0x7f800000u & (0x7804000u + asuint(most));    // three times 9 bits and 5 bits of exponent
    return ((asuint(fadd(asfloat(exponent), b)) << 18u) | ((exponent << 4u) + 0x10000000u)) | (asuint(fadd(asfloat(exponent), g)) << 9u) | (511u & asuint(fadd(asfloat(exponent), r)));
}

// The clouds' shell and maps, for the march and for the steps to the sun.
struct Clouds
{
    Bytes frame;
    Texture3D<float4> coverage;
    Texture3D<float4> detail;
    float2 middle;                                      // the planet's middle under the maps
    float radius;                                       // the planet's
    float floor_;                                       // the shell's lower edge, and one over its thickness
    float over_thick;
    float map_scale;
    float2 detail_scale;
    float3 detail_shift_a;
    float3 detail_shift_b;
};
// Where a place lies in the shell, 0 its lower edge, 1 its upper one.
float shell_height(Clouds clouds, float3 place)
{
    return clamp01(fmul(fsub(fsub(sqrt_(fmad(fadd(clouds.radius, place.z), fadd(clouds.radius, place.z), fmad(fsub(place.x, clouds.middle.x), fsub(place.x, clouds.middle.x), fmul(fsub(place.y, clouds.middle.y), fsub(place.y, clouds.middle.y))))), clouds.radius), clouds.floor_), clouds.over_thick));
}
float4 coverage_at(Clouds clouds, float3 place, float h)
{
    return clouds.coverage.SampleLevel(volume_sampler, float3(fmad(clouds.map_scale, place.x, 0.5f), fmad(clouds.map_scale, place.y, 0.5f), h), 0.0f);
}
// The densest of the four layers (cloud_layers.hlsli). A layer has two shares of the eroded amount: x counts toward the sun, y along the ray.
float density_at(Clouds clouds, float3 place, float h, float4 coverage, float mip, bool toward_sun)
{
    const float2 scale = clouds.detail_scale;
    const float2 a = clouds.detail.SampleLevel(detail_sampler, float3(fmad(scale.x, place.x, clouds.detail_shift_a.x), fmad(scale.x, place.y, clouds.detail_shift_a.y),
                                                                      fmad(scale.x, place.z, clouds.detail_shift_a.z)), mip).xy;
    const float2 b = clouds.detail.SampleLevel(detail_sampler, float3(fmad(scale.y, place.x, clouds.detail_shift_b.x), fmad(scale.y, place.y, clouds.detail_shift_b.y),
                                                                      fmad(scale.y, place.z, clouds.detail_shift_b.z)), mip).xy;
    const float2 detail_a = float2(fmad(a.x, 2.0f, -1.0f), fmad(a.y, 2.0f, -1.0f));
    const float2 detail_b = float2(fmad(b.x, 2.0f, -1.0f), fmad(b.y, 2.0f, -1.0f));
    const float fade_in = clamp01(fmul(32.0f, h));
    const float4 there = float4(fmul(fade_in, coverage.x), fmul(fade_in, coverage.y), fmul(fade_in, coverage.z), fmul(fade_in, coverage.w));
    const CloudRemainder left = cloud_remainder(clouds.frame);
    float density = 0.0f;
    [unroll]
    for (uint i = 0u; i < 4u; i += 1u)
    {
        [branch]
        if (0.0f < there[i])
        {
            CloudLayer l = cloud_layer(clouds.frame, i);
            if (!toward_sun)
            {
                l.eroded_share = c4(clouds.frame, CLOUD_LAYERS_AT + i * CLOUD_LAYER_BYTES + 0x60u).y;
            }
            density = hmax(density, cloud_layer_density(l, left, h, there[i], detail_a, detail_b));
        }
    }
    return clamp01(density);
}

[WaveSize(32)]
[numthreads(64, 1, 1)]
void main(uint3 group : SV_GroupID, uint index : SV_GroupIndex)
{
    const uint table0 = ud[1].x;
    const uint table1 = ud[1].y;
    const Bytes frame = constants_view(table_word(table0, 0xca0u));
    const Bytes sky = CONSTANTS(128, table0, 0xc60u);

    // ---- The place of this thread, and the place of its block this frame.
    const uint3 cell = uint3(index & 3u, (index >> 2u) & 3u, index >> 4u);
    const uint3 place_at = (group << 2u) + cell;
    const int turn = asint(c4(frame, 0x910u).x);
    // (Whole numbers with a sign, halved toward 0: the sign's bit is added before the shift.)
    const int rounded = turn + int(uint(turn) >> 31u);
    const int half_turn = rounded >> 1u;
    const int quarter_turn = (turn + int(uint(turn >> 31u) >> 30u)) >> 2u;
    const uint3 chosen = uint3(uint(quarter_turn), uint(half_turn - ((half_turn + int(uint(rounded) >> 31u)) & -2)), uint(turn - (rounded & -2)))
                       + (0xfffffffeu & place_at);
    const float4 shell = c4(frame, 0x3e0u);             // the shell's lower and upper edge, and one over its thickness
    const float map_scale = c1(frame, 0x3f0u);
    const float4 rules = c4(frame, 0x8f0u);             // x the last value's share; yzw the grid's size
    const float4 ray_rules = c4(frame, 0x900u);         // x the rays of a place, y and z the shares of the sky's and the ground's light, w a bound
    const float radius = c4(frame, 0x910u).z;
    float over_map = rcp_(map_scale);
    float shell_thick = fsub(shell.y, shell.x);
    float3 chosen_uv = float3(
        fmul(fadd(rcp_(float(asuint(rules.y))), 0.0f), fadd(0.5f, float(chosen.x))),
        fmul(fadd(rcp_(float(asuint(rules.z))), 0.0f), fadd(0.5f, float(chosen.y))),
        fmul(fadd(rcp_(float(asuint(rules.w))), 0.0f), fadd(0.5f, float(chosen.z))));
    float3 own_uv = float3(
        fmul(fadd(rcp_(float(asuint(rules.y))), 0.0f), fadd(0.5f, float(place_at.x))),
        fmul(fadd(rcp_(float(asuint(rules.z))), 0.0f), fadd(0.5f, float(place_at.y))),
        fmul(fadd(rcp_(float(asuint(rules.w))), 0.0f), fadd(0.5f, float(place_at.z))));
    float2 own_flat = float2(
        lmul(fmad(fadd(0.5f, float(place_at.x)), rcp_(float(asuint(rules.y))), -0.5f), over_map),
        lmul(fmad(fadd(0.5f, float(place_at.y)), rcp_(float(asuint(rules.z))), -0.5f), over_map));
    float own_height = fmad(shell_thick, own_uv.z, shell.x);
    Texture3D<float4> coverage_map = ResourceDescriptorHeap[table_slot(table0, 0x340u)];
    const float4 chosen_cover = coverage_map.SampleLevel(volume_sampler, chosen_uv, 0.0f);
    const float4 own_cover = coverage_map.SampleLevel(volume_sampler, own_uv, 0.0f);
    const Bytes exposures = buffer_view(table_word(table0, 0xc0u));
    Texture3D<float4> last_light = ResourceDescriptorHeap[table_slot(table1, 0x40u)];

    float3 ray_light = 0.0f;
    [branch]
    if (0.0f < chosen_cover.x || 0.0f < chosen_cover.y || 0.0f < chosen_cover.z || 0.0f < chosen_cover.w)
    {
        const Bytes suns = buffer_view(table_word(table0, 0x120u));
        const Bytes weather = buffer_view(table_word(table0, 0x100u));
        const Bytes sky_light = buffer_view(table_word(table0, 0x160u));
        const float last_exposure = c1(exposures, 8u);
        // ---- The ray: one of eight directions spread over the sphere.
        const uint number = ((cell.x & 1u) << 2u) | ((cell.y & 1u) << 1u) | (cell.z & 1u);
        float up = fmad(fneg(fadd(0.5f, float(number & 255u))), rcp_(float(asuint(ray_rules.x))), fmad(fneg(fadd(0.5f, float(number & 255u))), rcp_(float(asuint(ray_rules.x))), 1.0f));
        float turns = fmad(2.3283064e-10f, float(reversebits(number)), fneg(trunc_(fmul(2.3283064e-10f, float(reversebits(number))))));
        float2 around = float2(
            select(abs(select(turns == 0.0f, turns, fsub(turns, rndne_(turns)))) == 0.25f, 0.0f, cos(fmul(select(turns == 0.0f, turns, fsub(turns, rndne_(turns))), 6.2831855f))),
            select(abs(select(turns == 0.0f, turns, fsub(turns, rndne_(turns)))) == 0.5f, 0.0f, sin(fmul(select(turns == 0.0f, turns, fsub(turns, rndne_(turns))), 6.2831855f))));
        float flat = sqrt_(max_zero(fmad(fneg(up), up, 1.0f)));
        const float2 middle = c2(weather, 0x258u);
        float3 direction = float3(fmul(around.x, flat), fmul(around.y, flat), up);
        float2 from_middle = float2(fmad(fadd(-0.5f, chosen_uv.x), over_map, fneg(middle.x)), fmad(fadd(-0.5f, chosen_uv.y), over_map, fneg(middle.y)));
        float2 start = float2(fmul(fadd(-0.5f, chosen_uv.x), over_map), fmul(fadd(-0.5f, chosen_uv.y), over_map));
        float start_z = fmad(shell_thick, chosen_uv.z, shell.x);
        float upper = fadd(shell.y, radius);
        float z_from_middle = fadd(radius, start_z);

        // Its way through the shell: to the upper edge, or to the planet.
        float flat_square = fmad(direction.x, direction.x, fmul(direction.y, direction.y));
        float square = fmad(direction.z, direction.z, flat_square);
        float half_b = fmul(fmad(z_from_middle, direction.z, fmad(from_middle.x, direction.x, fmul(from_middle.y, direction.y))), 2.0f);
        float four_a = fmul(square, 4.0f);
        float over_2a = rcp_(fadd(square, square));
        const bool no_length = 0.0f == square;
        float disc = fmad(half_b, half_b, fneg(fmul(four_a, fmad(fneg(upper), upper, fmad(z_from_middle, z_from_middle, fmad(from_middle.x, from_middle.x, fmul(from_middle.y, from_middle.y)))))));
        const bool leaves = and(!(0.0f > disc), !no_length);
        float root = sqrt_(disc);
        float2 edge = float2(select(leaves, fmul(fsub(fneg(half_b), root), over_2a), -1.0f), select(leaves, fmul(fsub(root, half_b), over_2a), -1.0f));
        const float4 planet = c4(sky, 0x20u);           // x the radius, yzw the middle, in kilometres
        float3 from_planet = float3(fmad(0.001f, start.x, fneg(planet.y)), fmad(0.001f, start.y, fneg(planet.z)), fadd(planet.x, fmad(0.001f, start_z, fneg(planet.w))));
        float planet_half_b = fmul(fmad(from_planet.z, direction.z, fmad(from_planet.x, direction.x, fmul(from_planet.y, direction.y))), 2.0f);
        float planet_disc = fmad(planet_half_b, planet_half_b, fneg(fmul(four_a, fmad(fneg(planet.x), planet.x, fmad(from_planet.z, from_planet.z, fmad(from_planet.x, from_planet.x, fmul(from_planet.y, from_planet.y)))))));
        const bool meets = and(!(0.0f > planet_disc), !no_length);
        float planet_root = sqrt_(planet_disc);
        float2 ground = float2(
            select(meets, fmul(1000.0f, fmul(fsub(fneg(planet_half_b), planet_root), over_2a)), -1000.0f),
            select(meets, fmul(1000.0f, fmul(fsub(planet_root, planet_half_b), over_2a)), -1000.0f));
        float end;
        [branch]
        if (0.0f < ground.x && 0.0f < ground.y && !(2000.0f <= c1(buffer_view(table_word(table1, 0x20u)), 56u)))
        {
            end = vmin(vmin(ground.x, ground.y), 2000.0f);
        }
        else
        {
            end = (0.0f < edge.x || 0.0f < edge.y) ? vmin(vmax(edge.x, edge.y), 2000.0f) : 0.0f;
        }
        end = vmin(c4(frame, 0x800u).z, end);
        const float least_left = c4(frame, 0x410u).z;   // the march ends when less than this is let through

        float3 light = 0.0f;
        float3 left = 1.0f;
        [branch]
        if (0.0f <= end && least_left < 1.0f)
        {
            // ---- What the march needs, read once.
            Clouds clouds;
            clouds.frame = frame;
            clouds.coverage = coverage_map;
            clouds.detail = ResourceDescriptorHeap[table_slot(table0, 0x300u)];
            clouds.middle = middle;
            clouds.radius = radius;
            clouds.floor_ = shell.x;
            clouds.over_thick = shell.z;
            clouds.map_scale = map_scale;
            clouds.detail_scale = c4(frame, 0x960u).xy;
            clouds.detail_shift_a = c4(frame, 0x7b0u).xyz;
            clouds.detail_shift_b = c4(frame, 0x7c0u).xyz;
            const float3 to_sun = c4(frame, 0x490u).xyz;
            const float3 sun_way = c4(frame, 0x4a0u).xyz;
            const float3 scatters = c4(frame, 0x350u).xyz;
            const float3 takes = c4(frame, 0x3b0u).xyz;
            const float3 lobes = c4(frame, 0x290u).xyz;
            const float2 near_share = c4(frame, 0x470u).xy;
            const float3 sun_color = c4(frame, 0x450u).xyz;
            const float sun_exposure = c1(sky_light, 156u);
            const float3 bounce_scale = c4(frame, 0x820u).xyz;
            const float3 bounce_shift = c4(frame, 0x830u).xyz;
            Texture2D<float4> scattering = ResourceDescriptorHeap[table_slot(table0, 0x440u)];
            Texture1D<float4> air = ResourceDescriptorHeap[table_slot(table0, 0xb20u)];

            // The angle between the ray and the sun, and the lobes' table there.
            float over_length = rsq_(square);
            float3 unit = float3(fmul(over_length, direction.x), fmul(over_length, direction.y), fmul(over_length, direction.z));
            const float cosine = med3_flat(fmad(to_sun.z, unit.z, fmad(to_sun.x, unit.x, lmul(to_sun.y, unit.y))), -1.0f, 1.0f);
            const float size = abs(cosine);
            float root_of = sqrt_(fsub(1.0f, size));
            float poly = fmad(size, fmad(size, fmad(size, -0.0187293f, 0.074261f), -0.2121144f), 1.5707288f);
            const float angle = fmul(root_of, poly);
            const float other = fmad(fneg(root_of), poly, asfloat(0x40490fdbu));
            const float far_row = clamp01(fmul(asfloat(0x3ff47645u), fadd(asfloat(0xbf060a92u), select(!(-0.0f >= cosine), other, angle))));
            const bool ahead = 0.0f < cosine;
            const float3 near_lobe = scattering.SampleLevel(table_sampler, float2(ahead ? 0.4375f : 0.5625f, clamp01(fmul(asfloat(0x403758b4u), angle))), 0.0f).xyz;
            const float near_by = ahead ? near_share.x : near_share.y;
            float3 near_part = float3(fmul(near_by, near_lobe.x), fmul(near_by, near_lobe.y), fmul(near_by, near_lobe.z));

            // ---- The march: steps of about 250 m, the last one what is left.
            float wanted = fmul(end, rcp_(hmax(1.0f, rndne_(fmul(end, 0.004f)))));
            float length_ = hmax(1e-06f, wanted);
            float done = 0.0f;
            [loop]
            for (uint i = 0u; i < 4096u; i += 1u)
            {
                length_ = vmin(length_, hmax(0.01f, fsub(end, done)));
                const float middle_of = fmad(0.5f, length_, done);
                const float at = vmin(middle_of, end);
                float3 place = float3(fmad(at, direction.x, start.x), fmad(at, direction.y, start.y), fmad(at, direction.z, start_z));
                const float h = shell_height(clouds, place);
                float density = 0.0f;
                [branch]
                if (1.0f > h && 0.0f < h)
                {
                    const float4 cover = coverage_at(clouds, place, h);
                    [branch]
                    if (0.0f < cover.x || 0.0f < cover.y || 0.0f < cover.z || 0.0f < cover.w)
                    {
                        density = density_at(clouds, place, h, cover, 0.0f, false);
                    }
                }
                [branch]
                if (0.0f < density)
                {
                    float3 scatter = float3(fmul(scatters.x, density), fmul(scatters.y, density), fmul(scatters.z, density));
                    float3 extinct = float3(fmul(takes.x, density), fmul(takes.y, density), fmul(takes.z, density));
                    const float most = vmax(vmax(scatter.x, scatter.y), scatter.z);
                    float3 lobe_mix = float3(fmul(lobes.x, most), fmul(lobes.y, most), fmul(lobes.z, most));
                    float over_most = rcp_(most);
                    const bool some = 0.0f < most;
                    float3 lobe = float3(
                        select(some, fmul(over_most, lobe_mix.x), lobe_mix.x),
                        select(some, fmul(over_most, lobe_mix.y), lobe_mix.y),
                        select(some, fmul(over_most, lobe_mix.z), lobe_mix.z));

                    // The four steps to the sun: their coverage together, then what each lets through.
                    float3 sun_left = 1.0f;
                    {
                        float3 there[4];
                        float height[4];
                        float4 cover[4];
                        float reach[4];
                        [unroll]
                        for (uint k = 0u; k < 4u; k += 1u)
                        {
                            const float part = fmul(fadd(0.5f, float(k)), 0.25f);
                            reach[k] = fmul(fmul(part, part), 500.0f);
                            there[k] = float3(fmad(sun_way.x, reach[k], place.x), fmad(sun_way.y, reach[k], place.y), fmad(sun_way.z, reach[k], place.z));
                            height[k] = shell_height(clouds, there[k]);
                        }
                        [unroll]
                        for (uint m = 0u; m < 4u; m += 1u)
                        {
                            cover[m] = coverage_at(clouds, there[m], height[m]);
                        }
                        bool going = true;
                        [unroll]
                        for (uint n = 0u; n < 4u; n += 1u)
                        {
                            const bool inside = and(1.0f > height[n], 0.0f < height[n]);
                            [branch]
                            if (going && inside && (0.0f < cover[n].x || 0.0f < cover[n].y || 0.0f < cover[n].z || 0.0f < cover[n].w))
                            {
                                const float d = density_at(clouds, there[n], height[n], cover[n], 2.0f, true);
                                const float way = fmul(fsub(0.0f, fsub(reach[n], n == 0u ? 0.0f : reach[n - 1u])), asfloat(0x3fb8aa3bu));
                                sun_left = float3(fmul(exp2_(fmul(way, fmul(takes.x, d))), sun_left.x), fmul(exp2_(fmul(way, fmul(takes.y, d))), sun_left.y),
                                                  fmul(exp2_(fmul(way, fmul(takes.z, d))), sun_left.z));
                                going = !or(0.0f == sun_left.z, or(0.0f == sun_left.y, 0.0f == sun_left.x));
                            }
                        }
                    }

                    // The sun's light at the place, the lobes' share of it, and the light scattered before.
                    const float3 air_there = air.SampleLevel(table_sampler, exp2_(fmul(0.25f, log2_(fmul(place.z, 0.000125f)))), 0.0f).xyz;
                    const float3 before = last_light.SampleLevel(volume_sampler, float3(fmad(map_scale, place.x, 0.5f), fmad(map_scale, place.y, 0.5f), h), 0.0f).xyz;
                    float3 sun = float3(
                        fmul(sun_exposure, fmul(sun_color.x, air_there.x)),
                        fmul(sun_exposure, fmul(sun_color.y, air_there.y)),
                        fmul(sun_exposure, fmul(sun_color.z, air_there.z)));
                    float3 last = float3(fmul(last_exposure, before.x), fmul(last_exposure, before.y), fmul(last_exposure, before.z));
                    float3 phase = 0.0f;
                    [branch]
                    if (0.0f < lobe.x)
                    {
                        const float3 far_lobe = scattering.SampleLevel(table_sampler, float2(fmul(lobe.y, 0.3125f), far_row), 0.0f).xyz;
                        phase = float3(fmul(far_lobe.x, lobe.x), fmul(far_lobe.y, lobe.x), fmul(far_lobe.z, lobe.x));
                    }
                    float by_height = clamp01(fmul(1.25f, h));
                    const float3 both = 0.0f < lobe.z ? float3(fmad(fmul(near_part.x, lobe.z), by_height, phase.x), fmad(fmul(near_part.y, lobe.z), by_height, phase.y), fmad(fmul(near_part.z, lobe.z), by_height, phase.z)) : phase;
                    // how far the sun comes through
                    float3 lit = float3(
                        clamp01(fmul(1.010101f, fadd(-0.01f, sun_left.x))),
                        clamp01(fmul(1.010101f, fadd(-0.01f, sun_left.y))),
                        clamp01(fmul(1.010101f, fadd(-0.01f, sun_left.z))));
                    float3 bounced = float3(
                        fmad(0.75f, clamp01(fadd(fmul(fneg(fadd(-0.01f, sun_left.x)), 1.010101f), 1.0f)), lit.x),
                        fmad(0.75f, clamp01(fadd(fmul(fneg(fadd(-0.01f, sun_left.y)), 1.010101f), 1.0f)), lit.y),
                        fmad(0.75f, clamp01(fadd(fmul(fneg(fadd(-0.01f, sun_left.z)), 1.010101f), 1.0f)), lit.z));
                    float bounce = clamp01(fmad(most, bounce_scale.z, bounce_shift.z));
                    float even = fmad(0.31830987f, clamp01(fmad(most, bounce_scale.y, bounce_shift.y)), fmul(0.07957747f, clamp01(fmad(most, bounce_scale.x, bounce_shift.x))));
                    const float3 gives = float3(
                        fmad(lmul(sun.x, lit.x), fadd(even, both.x), lmul(lmul(bounced.x, last.x), bounce)),
                        fmad(lmul(sun.y, lit.y), fadd(even, both.y), lmul(lmul(bounced.y, last.y), bounce)),
                        fmad(lmul(sun.z, lit.z), fadd(even, both.z), lmul(lmul(bounced.z, last.z), bounce)));

                    // The step's light and what it lets through.
                    float way = lmul_minus_k(length_, 1.442695f);
                    float3 through = float3(exp2_(fmul(way, extinct.x)), exp2_(fmul(way, extinct.y)), exp2_(fmul(way, extinct.z)));
                    float3 over_extinct = float3(rcp_(hmax(1e-06f, extinct.x)), rcp_(hmax(1e-06f, extinct.y)), rcp_(hmax(1e-06f, extinct.z)));
                    const float3 next_light = float3(
                        fmad(fmul(fmul(fmad(gives.x, scatter.x, 0.0f), fsub(1.0f, through.x)), over_extinct.x), left.x, light.x),
                        fmad(fmul(fmul(fmad(gives.y, scatter.y, 0.0f), fsub(1.0f, through.y)), over_extinct.y), left.y, light.y),
                        fmad(fmul(fmul(fmad(gives.z, scatter.z, 0.0f), fsub(1.0f, through.z)), over_extinct.z), left.z, light.z));
                    left = float3(fmul(through.x, left.x), fmul(through.y, left.y), fmul(through.z, left.z));
                    light = next_light;
                }
                done = fadd(length_, done);
                if (done > end || (least_left >= left.x && least_left >= left.y && least_left >= left.z))
                {
                    break;
                }
            }
        }

        // ---- What lies behind the clouds: 1 where nothing is taken.
        const float open = clamp01(fmul(rcp_inf_up(fsub(1.0f, ray_rules.w)), fsub(clamp01(fmul(rcp_inf_up(fsub(1.0f, least_left)), fsub(left.x, least_left))), ray_rules.w)));
        float3 behind;
        [branch]
        if (0.0f > up)
        {
            // Down: the ground's light where the ray meets it.
            float fade_up = clamp01(fmul(fsub(0.75f, chosen_uv.z), 2.0f));
            float to_ground = max_zero(fmul(start_z, rcp_(fneg(direction.z))));
            const float2 ground_shift = c2(suns, 0x6ecu);
            const float2 ground_scale = c2(suns, 0x6e0u);
            Texture2D<float4> ground_light = ResourceDescriptorHeap[table_slot(table1, 0x60u)];
            const float3 there = ground_light.SampleLevel(table_sampler, float2(fmad(ground_scale.x, fmad(to_ground, direction.x, start.x), ground_shift.x), fmad(ground_scale.y, fmad(to_ground, direction.y, start.y), ground_shift.y)), 0.0f).xyz;
            const float4 haze = c4(frame, 0xa10u);
            float hazed = hmax(0.05f, clamp01(fmad(to_ground, haze.x, haze.y)));
            behind = float3(
                fmul(fadd(lmul(ray_rules.z, lmul(lmul(last_exposure, lmul(there.x, open)), fade_up)), 0.0f), hazed),
                fmul(fadd(lmul(ray_rules.z, lmul(lmul(last_exposure, lmul(there.y, open)), fade_up)), 0.0f), hazed),
                fmul(fadd(lmul(ray_rules.z, lmul(lmul(last_exposure, lmul(there.z, open)), fade_up)), 0.0f), hazed));
        }
        else
        {
            // Up: the sky's picture, blurred.
            float over_ray = rsq_(fmad(abs(up), abs(up), flat_square));
            float fold = fmul(over_ray, rcp_(fmad(abs(up), over_ray, 1.0f)));
            Texture2D<float4> sky_picture = ResourceDescriptorHeap[table_slot(table0, 0x4e0u)];
            const float3 there = sky_picture.SampleLevel(detail_sampler, float2(fmad(fmul(direction.x, fold), 0.5f, 0.5f), fmad(fmul(direction.y, fold), 0.5f, 0.5f)), 4.0f).xyz;
            behind = float3(
                lmul(ray_rules.y, lmul(last_exposure, lmul(there.x, open))),
                lmul(ray_rules.y, lmul(last_exposure, lmul(there.y, open))),
                lmul(ray_rules.y, lmul(last_exposure, lmul(there.z, open))));
        }
        ray_light = float3(fadd(behind.x, light.x), fadd(behind.y, light.y), fadd(behind.z, light.z));
    }

    // ---- The block's eight rays, in the console's order of adding.
    // Only the chosen place takes the sum, and only if it has a cloud: where no block of the wave asks (a clear sky), nothing is gathered.
    const bool covered = 0.0f < own_cover.x || 0.0f < own_cover.y || 0.0f < own_cover.z || 0.0f < own_cover.w;
    const bool asked = WaveActiveAnyTrue(covered && all(place_at == chosen));
    float3 sum = 0.0f;
    [branch]
    if (asked)
    {
        static const uint3 ORDER[8] = { uint3(1, 0, 0), uint3(0, 0, 0), uint3(0, 1, 0), uint3(0, 0, 1), uint3(1, 0, 1), uint3(0, 1, 1), uint3(1, 1, 1), uint3(1, 1, 0) };
        const uint3 block = uint3(cell.xy & 2u, 0u);
        [unroll]
        for (uint i = 0u; i < 8u; i += 1u)
        {
            const uint3 of = block + ORDER[i];
            const float3 one = WaveReadLaneAt(ray_light, of.z * 16u + of.y * 4u + of.x);
            sum = i == 0u ? one : float3(fadd(sum.x, one.x), fadd(sum.y, one.y), fadd(sum.z, one.z));
        }
    }

    // ---- The place: its light, and with the lightning.
    float3 light = 0.0f;
    float3 light_flash = 0.0f;
    [branch]
    if (covered)
    {
        const float last_exposure = c1(exposures, 8u);
        const float3 last = last_light.Load(int4(place_at, 0)).xyz;
        const float over_rays = rcp_(float(asuint(ray_rules.x)));
        light = all(place_at == chosen) ? float3(lmul(sum.x, over_rays), lmul(sum.y, over_rays), lmul(sum.z, over_rays)) : float3(lmul(last_exposure, last.x), lmul(last_exposure, last.y), lmul(last_exposure, last.z));
        if (!(rules.x <= 0.0f))
        {
            light = float3(fmad(rules.x, fmad(last_exposure, last.x, fneg(light.x)), light.x), fmad(rules.x, fmad(last_exposure, last.y, fneg(light.y)), light.y),
                           fmad(rules.x, fmad(last_exposure, last.z, fneg(light.z)), light.z));
        }
        const uint flashes = min(asuint(c4(frame, 0xa10u).w), 16u);
        float flash = 0.0f;
        [branch]
        if (flashes != 0u)
        {
            const float densest = vmax(vmax(vmax(own_cover.x, own_cover.y), own_cover.z), own_cover.w);
            float dim = lmul_minus_k(densest, 0.028853899f);
            const float3 flash_color = c4(buffer_view(table_word(table0, 0x160u)), 0x48u).xyz;
            float bright = fmad(0.0721f, flash_color.z, fmad(0.2125f, flash_color.x, lmulk(flash_color.y, 0.7154f)));
            for (uint i = 0u; i < flashes; i += 1u)
            {
                const float4 one = c4(frame, (i + 85u) << 4u);
                float3 apart = float3(
                    fmad(own_flat.x, 1.0f, fneg(f16tof32(asuint(one.x)))),
                    fmad(own_flat.y, 1.0f, fneg(f16tof32(asuint(one.x) >> 16u))),
                    fsub(own_height, one.y));
                float strength = lmul(fmad(bright, one.w, one.w), densest);
                float apart_square = fmad(apart.z, apart.z, fmad(apart.x, apart.x, fmul(apart.y, apart.y)));
                float near_ = clamp01(fmad(fneg(fadd(50.0f, apart_square)), one.z, 1.0f));
                float bound = hmax(0.01f, fmad(near_, -255.00009f, 256.0001f));
                flash = fmad(lmulk(lmul(strength, fmul(near_, rcp_(bound))), 0.04270575f), exp2_(lmul(dim, sqrt_(apart_square))), flash);
            }
        }
        const float3 flash_share = c4(frame, 0x540u).xyz;
        light_flash = float3(fmad(flash_share.x, flash, light.x), fmad(flash_share.y, flash, light.y), fmad(flash_share.z, flash, light.z));
    }
    const float store_exposure = c1(exposures, 12u);
    const float3 stored = float3(lmul(store_exposure, light.x), lmul(store_exposure, light.y), lmul(store_exposure, light.z));
    const float3 stored_flash = float3(lmul(store_exposure, light_flash.x), lmul(store_exposure, light_flash.y), lmul(store_exposure, light_flash.z));
    const bool packed = (asuint(c4(frame, 0x960u).w) & 32u) != 0u;
    RWTexture3D<float4> target = ResourceDescriptorHeap[table_slot(table1, packed ? 0xa0u : 0x80u)];
    RWTexture3D<float4> flash_target = ResourceDescriptorHeap[table_slot(table1, packed ? 0xe0u : 0xc0u)];
    target[place_at] = packed ? asfloat(pack_light(stored)).xxxx : float4(stored, 0.0f);
    flash_target[place_at] = packed ? asfloat(pack_light(stored_flash)).xxxx : float4(stored_flash, 0.0f);
}
