// cf7a9d328289d2a8, compute: the sky cube's cloud march. One thread a texel of a face of the sky cube
// (a 64 x 64 x 6 target, every second texel of a 128 x 128 face in play; the group's z is the
// face). A ray from the camera through the texel is cut against the cloud shell around the planet (two
// spheres), the ground and a far limit, then marched through the shell. At each step: the air at the
// sample's height (Rayleigh, Mie and ozone; the sky's light and the sun's light through the air from two
// tables), the cloud (a volume of four layers shaped by two detail noises), the cloud shadow map, two
// ambient maps, and where there is cloud the probes' light and a short march toward the sun. The step's
// light is added behind the transmittance gathered so far, in three colours. Outputs: the light (packed
// 9-9-9-5, or plain floats when the frame's flags ask) and the three transmittances with a flag for "the
// ray meets the ground".
//
// Written by hand from the console listing (1,533 instructions). Every float operation is the
// translation's on this card, in its order (console_float.hlsli), so the output has the translation's
// bits for every input. A plain port is the translation's own program (2,968 instructions against 2,944,
// the same 310 products and 382 compares; no zero test of a legacy product is dropped: each has a factor
// from the frame's constants or a texture). What this source does less, exactly:
// - constants, list words and views are read once, before the march;
// - the sun's colour (a ramp sample, a logarithm, a power) only where there is cloud: nothing else reads it;
// - the air's light (the two tables' samples and what leads to them) only where its one reader, a legacy
//   product with the shadow map's `sky_seen`, is not a product with zero;
// - by a switch, the march toward the sun only where the cloud's light reads it (in a deep shadow its
//   readers are legacy products with zero).
// A legacy product with a zero is +0 whatever the other factor, a NaN or an infinity too: that is why the
// last two are exact.
//
// Choices are select(), and(), or(): HLSL 2021's ?:, && and || branch, and the translation selects.
//
// Interface, as the translation's: b0 space0 user data (ud[1].x table 0, ud[1].y table 1), the lists
// t252 and shifts t253 in space1, four immediate samplers, the view heap. The three constant views the
// translation reads through root views are named below for the direct form.

#include "console_float.hlsli"
#include "table_constants.hlsli"
#include "view_heap_layout.hlsli" // HEAP_VIEW_SLOT, NULL_SLOT of this heap variant

// Timing probes, never installed (the test builds them as extra forms):
#ifdef SKY_MARCH_PROBE_NO_GUARDS
// every legacy product a plain one. NOT the translation's bits; shows what the zero tests cost here.
#define mul_legacy_flat(a, b) fmul(a, b)
#endif
// What a step leaves out where nothing reads it (the same bits either way; 1 on, 0 off). The defaults
// are what measured fastest on the captured frames (crates/larp-gpu/tests/sky_cloud_march_replacement.rs).
#ifndef SKY_MARCH_SKIP_AIR_LIGHT
#define SKY_MARCH_SKIP_AIR_LIGHT 1      // the air's light (two tables), where the shadow map shows no sky
#endif
#ifndef SKY_MARCH_SKIP_SUN_MARCH
#define SKY_MARCH_SKIP_SUN_MARCH 0      // the march toward the sun, in a deep shadow: no gain on those frames
#endif
#ifdef SKY_MARCH_PROBE_BRANCHING
// the legacy products and medians with HLSL 2021's short-circuit operators: the same bits, jumps.
#define mul_legacy_flat mul_legacy
#define med3_flat med3_f32
#endif

cbuffer UserData : register(b0, space0)
{
    uint4 ud[2];
};

ByteAddressBuffer t_tables : register(t252, space1);
ByteAddressBuffer t_shifts : register(t253, space1);

// register, root parameter of the table, entry (32 bytes each), end of the bytes read
LARP_DIRECT_VIEW(128, 0, 99, 240); // table 0 + 0xc60: the atmosphere's constants
LARP_DIRECT_VIEW(129, 1, 6, 576);  // table 1 + 0x0c0: the shadow map's constants
LARP_DIRECT_VIEW(130, 1, 7, 208);  // table 1 + 0x0e0: the camera's constants

SamplerState s0 : register(s0, space0);
SamplerState s1 : register(s1, space0);
SamplerState s2 : register(s2, space0);
SamplerState s3 : register(s3, space0);

static const uint SHIFT_MAX_SLOT = 2097151u;
static const uint RAW_MAX_OFFSET = 2147483584u;

// ---------------------------------------------------------------------------------------------------
// The title's views (README "Descriptors").

// The list word of the descriptor at byte `entry` of a table.
uint table_word(uint table, uint entry)
{
    return t_tables.Load(((table + entry) >> 5u) << 2u);
}

// A constant view of a table: the raw view its bytes lie in, and the byte they begin at.
struct ConstantView
{
    ByteAddressBuffer bytes;
    uint base;
};

ConstantView open_constants(uint word)
{
    bool in_heap = (word >> 31u) != 0u;
    ConstantView view;
    view.bytes = ResourceDescriptorHeap[min(select(in_heap, HEAP_VIEW_SLOT, word), NULL_SLOT)];
    view.base = select(in_heap, word << 4u, 0u);
    return view;
}

float4 row(ConstantView view, uint offset)
{
    return asfloat(view.bytes.Load4(view.base + offset));
}

// A buffer view of a table, read raw: the view begins on the 16 bytes at or below the console's start.
ConstantView open_buffer(uint word)
{
    bool in_heap = (word >> 31u) != 0u;
    ConstantView view;
    view.bytes = ResourceDescriptorHeap[min(select(in_heap, HEAP_VIEW_SLOT, word), NULL_SLOT)];
    uint shift = t_shifts.Load(min(word, SHIFT_MAX_SLOT) << 2u);
    view.base = select(in_heap, (word << 4u) | ((word >> 26u) & 12u), shift);
    return view;
}

uint buffer_offset(ConstantView view, uint offset)
{
    uint sum = offset + view.base;
    return min(select(sum < view.base, offset, sum), RAW_MAX_OFFSET);
}

float4 buffer_row(ConstantView view, uint offset)
{
    return asfloat(view.bytes.Load4(buffer_offset(view, offset)));
}

float buffer_float(ConstantView view, uint offset)
{
    return asfloat(view.bytes.Load(buffer_offset(view, offset)));
}

uint texture_slot(uint table, uint entry)
{
    return min(table_word(table, entry), NULL_SLOT);
}

// ---------------------------------------------------------------------------------------------------
// Shared pieces of the march.

static const float KM = 0.001f;              // the atmosphere's tables work in kilometres
static const float LN2_INV = 1.44269502f;    // 0x3fb8aa3b: exp2(-x / ln 2) is e^-x

// The two roots of a t^2 + b t + c = 0, with `inv_2a` = 1 / (2a): each a legacy product.
struct Roots
{
    float minus; // (-b - sqrt(d)) / 2a
    float plus;  // (sqrt(d) - b) / 2a
};

Roots quadratic_roots(float b, float discriminant, float inv_2a)
{
    float root = sqrt_(discriminant);
    Roots r;
    r.minus = mul_legacy_flat(fsub(fneg(b), root), inv_2a);
    r.plus = mul_legacy_flat(fsub(root, b), inv_2a);
    return r;
}

// a * b + c on the low 24 bits of a and b (v_mad_u32_u24): the step of the hash the march's jitter is
// made with.
uint mad24(uint a, uint b, uint c)
{
    return (a & 0xffffffu) * (b & 0xffffffu) + c;
}

float dot3_legacy(float3 a, float3 b) // a.y b.y as a legacy product, then x and z fused onto it
{
    return fmad(a.z, b.z, fmad(a.x, b.x, mul_legacy_flat(a.y, b.y)));
}

float length_squared(float3 v) // y, then x, then z, as the console sums it
{
    return fmad(v.z, v.z, fmad(v.x, v.x, fmul(v.y, v.y)));
}

// One of the cloud volume's four layers: seven rows of the sky's constants.
struct Layer
{
    float3 bottom;       // at the shell's bottom: weight of the first noise, of the second, the density's scale
    float3 slope;        // the shell's top less its bottom, of the same three
    float amount_scale;  // the layer's amount times this, held to 0..1
    float2 fade;         // the height's ramp between bottom and top values: height * y + x, held to 0..1
    float2 weight;       // the first channel's weight of the first and of the second noise
    float2 gain;         // the second channel's
    float offset;        // added to the weighted noises
    float offset_slope;  // and per unit of amount
    float sun_erosion;   // the density's scale in the march toward the sun
};

Layer load_layer(ConstantView sky, uint at)
{
    float4 r0 = row(sky, at), r1 = row(sky, at + 0x10u), r2 = row(sky, at + 0x20u);
    float4 r3 = row(sky, at + 0x30u), r4 = row(sky, at + 0x40u);
    Layer l;
    l.bottom = r0.xyw;
    l.slope = float3(fsub(r1.x, r0.x), fsub(r1.y, r0.y), fsub(r1.w, r0.w));
    l.amount_scale = r2.x;
    l.fade = r2.zw;
    l.weight = r3.xy;
    l.gain = r4.xy;
    l.offset = r3.w;
    l.offset_slope = fsub(r4.w, r3.w);
    l.sun_erosion = row(sky, at + 0x60u).x;
    return l;
}

// The constants every layer's erosion shares (the sky's row 0x950).
struct Erosion
{
    float bias;   // |amount - density| * scale + bias, held to 0..1,
    float scale;
    float low;    // blends low..high,
    float slope;  // high less low
};

// A layer's density at a sample: its amount in the cloud volume (faded in over the shell's first 32nd),
// shaped by the two detail noises (two channels each, as -1..1) with weights that change with the height
// in the shell (0 bottom, 1 top).
float layer_density(Layer l, float amount, float height, float2 noise_a, float2 noise_b)
{
    float ramp = clamp01(fmad(height, l.fade.y, l.fade.x));
    float second = fmad(l.gain.y, noise_b.y, mul_legacy_flat(l.weight.y, noise_b.x));
    float first = fmad(l.gain.x, noise_a.y, mul_legacy_flat(l.weight.x, noise_a.x));
    float offset = fmad(l.offset_slope, amount, l.offset);
    float held = clamp01(fmul(l.amount_scale, amount));
    float second_weight = fmad(l.slope.y, ramp, l.bottom.y);
    float first_weight = fmad(l.slope.x, ramp, l.bottom.x);
    float scale = fmad(l.slope.z, ramp, l.bottom.z);
    float shaped = fmad(first, first_weight, fmad(second, second_weight, offset));
    return hmax(0.0f, mul_legacy_flat(mul_legacy_flat(scale, held), shaped));
}

// The density after erosion: scaled by how far it is from the layer's amount.
float eroded(Erosion e, float distance, float density)
{
    float blend = clamp01(fmad(abs(distance), e.scale, e.bias));
    return mul_legacy_flat(fmad(e.slope, blend, e.low), density);
}

// The four layers at a sample, the densest wins. `toward_sun`: the march toward the sun scales each
// layer's density by its `sun_erosion` before the erosion.
float cloud_density(Layer layers[4], Erosion erosion, float4 amounts, float height, float2 noise_a,
                    float2 noise_b, bool toward_sun)
{
    float densest = 0.0f;
    [unroll] for (uint i = 0u; i < 4u; i++)
    {
        float amount = amounts[i];
        if (0.0f < amount)
        {
            float density = layer_density(layers[i], amount, height, noise_a, noise_b);
            float distance = fsub(amount, density);
            if (toward_sun)
            {
                distance = fmad(fneg(density), layers[i].sun_erosion, amount);
                density = mul_legacy_flat(layers[i].sun_erosion, density);
            }
            densest = hmax(densest, eroded(erosion, distance, density));
        }
    }
    return clamp01(densest);
}

// The height in the cloud shell of a point (relative to the planet's centre): 0 at the bottom, 1 at the top.
float shell_height(float3 from_centre, float planet_radius, float bottom, float inv_thickness, out float radius)
{
    radius = sqrt_(length_squared(from_centre));
    return clamp01(fmul(fsub(fsub(radius, planet_radius), bottom), inv_thickness));
}

// The translation leaves a loop after 4,096 rounds and then writes nothing; so does this.
static const uint LOOP_CAP = 4096u;

[numthreads(8, 8, 1)]
void main(uint3 group : SV_GroupID, uint3 thread : SV_GroupThreadID)
{
    const uint table0 = ud[1].x;
    const uint table1 = ud[1].y;
    const uint face = group.z;
    const uint2 cell = (group.xy << 3u) + thread.xy;

    // ---- constants ----------------------------------------------------------------------------
    const ConstantView sky = open_constants(table_word(table0, 0xca0u));
#ifdef LARP_DIRECT_CONSTANTS
    #define ATMOSPHERE(offset) asfloat(larp_direct_128.Load4(offset))
    #define SHADOW(offset) asfloat(larp_direct_129.Load4(offset))
    #define CAMERA(offset) asfloat(larp_direct_130.Load4(offset))
#else
    const ConstantView atmosphere_view = open_constants(table_word(table0, 0xc60u));
    const ConstantView shadow_view = open_constants(table_word(table1, 0xc0u));
    const ConstantView camera_view = open_constants(table_word(table1, 0xe0u));
    #define ATMOSPHERE(offset) row(atmosphere_view, offset)
    #define SHADOW(offset) row(shadow_view, offset)
    #define CAMERA(offset) row(camera_view, offset)
#endif
    const ConstantView exposure_buffer = open_buffer(table_word(table0, 0xc0u));
    const ConstantView view_buffer = open_buffer(table_word(table0, 0x100u));

    const float4 shell = row(sky, 0x3e0u);                 // x bottom, y top (above the ground), z 1 / thickness
    const float4 planet = row(sky, 0x910u);                // z the planet's radius, w half the far distance
    const float4 target = row(sky, 0xaf0u);                // uint: x size, y texel step, z, w first texel
    const float4 camera = row(sky, 0xb00u);                // xyz position, w (uint) the frame's hash seed
    const float bottom = shell.x, inv_thickness = shell.z, planet_radius = planet.z;
    const float2 centre = buffer_row(view_buffer, 600u).xy; // the planet's centre under the camera

    // ---- the texel's ray ----------------------------------------------------------------------
    const uint step_texels = asuint(target.y);
    const uint2 texel = asuint(target.zw) + step_texels * cell;
    const float inv_size = rcp_((float)asuint(target.x));
    const float across = fmad(mul_legacy_by(inv_size, fadd(0.5f, (float)texel.x)), 2.0f, -1.0f);
    const float down = fmad(mul_legacy_by(inv_size, fadd(0.5f, (float)texel.y)), -2.0f, 1.0f);
    // The face's three rows: the direction's x, y and z as across * x + down * y + z.
    const float3 face_x = asfloat(sky.bytes.Load3(min(sky.base + ((face + 3u) << 4u), RAW_MAX_OFFSET)));
    const float3 face_y = asfloat(sky.bytes.Load3(min(sky.base + ((face + 9u) << 4u), RAW_MAX_OFFSET)));
    const float3 face_z = asfloat(sky.bytes.Load3(min(sky.base + ((face + 15u) << 4u), RAW_MAX_OFFSET)));
    const float3 unscaled = float3(fmad(face_x.x, across, fmad(face_x.y, down, face_x.z)),
                                   fmad(face_y.x, across, fmad(face_y.y, down, face_y.z)),
                                   fmad(face_z.x, across, fmad(face_z.y, down, face_z.z)));
    const float inv_length = rsq_(length_squared(unscaled));
    const float3 dir = float3(mul_legacy_flat(inv_length, unscaled.x), mul_legacy_flat(inv_length, unscaled.y),
                              mul_legacy_flat(inv_length, unscaled.z));

    // ---- the ray against the cloud shell (metres, the planet's centre below the camera) --------
    const float3 from_centre = float3(fsub(camera.x, centre.x), fsub(camera.y, centre.y),
                                      fadd(planet_radius, camera.z));
    const float distance_squared = length_squared(from_centre);
    const float a = length_squared(dir);
    const float b = twice(dot3_legacy(from_centre, dir));
    const float a4 = mul_legacy_by(a, 4.0f);
    const bool no_direction = 0.0f == a;
    const float inv_2a = rcp_(fadd(a, a));
    const float bb = fmul(b, b);

    const float bottom_radius = fadd(bottom, planet_radius);
    const float bottom_c = fmad(bottom_radius, fneg(bottom_radius), distance_squared);
    const float bottom_discriminant = fmad(b, b, fneg(mul_legacy_flat(a4, bottom_c)));
    const bool bottom_met = and(!(0.0f > bottom_discriminant), !no_direction);
    const Roots bottom_roots = quadratic_roots(b, bottom_discriminant, inv_2a);
    const float bottom_minus = select(bottom_met, bottom_roots.minus, -1.0f);
    const float bottom_plus = select(bottom_met, bottom_roots.plus, -1.0f);
    const float bottom_first = hmin(bottom_minus, bottom_plus);
    const float bottom_last = hmax(bottom_minus, bottom_plus);

    const float altitude = fsub(sqrt_(distance_squared), planet_radius);
    const bool above_bottom = 0.0f < clamp01(fmul(fsub(altitude, bottom), inv_thickness));
    const bool looking_down_at_shell = and(0.0f < bottom_first, above_bottom);

    const float top_radius = fadd(shell.y, planet_radius);
    const float top_c = fmad(fneg(top_radius), top_radius, distance_squared);
    const float top_discriminant = fmad(fneg(a4), top_c, bb);
    const bool top_met = and(!(0.0f > top_discriminant), !no_direction);
    const Roots top_roots = quadratic_roots(b, top_discriminant, inv_2a);
    const float top_minus = select(top_met, top_roots.minus, -1.0f);
    const float top_plus = select(top_met, top_roots.plus, -1.0f);

    // The march's step: 150 m looking level, down to 50 m looking up (and 50 m when the face is drawn at
    // every texel).
    const float steepness = clamp01(twice(fadd(-0.25f, dir.z)));
    const float step_length = select(step_texels != 1u, fmul(150.0f, fsub(2.0f, steepness)), 50.0f);
    const float start = hmax(row(sky, 0x870u).x, select(above_bottom, 0.0f, bottom_last));
    const float far_limit = select(looking_down_at_shell, bottom_first, fadd(planet.w, planet.w));

    // ---- the ray against the ground (kilometres, the atmosphere's own centre) ------------------
    const float4 ground = ATMOSPHERE(0x20u);               // x the ground's radius, yzw the centre (x, y, z)
    const float ground_radius = ground.x;
    const float2 km = float2(fmad(KM, camera.x, fneg(ground.y)), fmad(KM, camera.y, fneg(ground.z)));
    const float km_up = fadd(ground_radius, fmad(KM, camera.z, fneg(ground.w)));
    const float km_flat_squared = fmad(km.x, km.x, fmul(km.y, km.y));
    const float km_b_flat = fmad(km.x, dir.x, mul_legacy_flat(km.y, dir.y));
    const float ground_c = fmad(fneg(ground_radius), ground_radius, fmad(km_up, km_up, km_flat_squared));
    const float ground_b = twice(fmad(dir.z, km_up, km_b_flat));
    const float ground_discriminant = fmad(ground_b, ground_b, fneg(mul_legacy_flat(a4, ground_c)));
    const float ground_radius_squared = fmul(ground_radius, ground_radius);
    const bool ground_met = and(!(0.0f > ground_discriminant), !no_direction);
    const Roots ground_roots = quadratic_roots(ground_b, ground_discriminant, inv_2a);
    const float ground_far = select(ground_met, fmul(1000.0f, ground_roots.plus), -1000.0f);
    const float ground_near = select(ground_met, fmul(1000.0f, ground_roots.minus), -1000.0f);

    // Where the march ends: at the ground when it is nearer than the horizon's limit, else where the
    // ray leaves the shell's top.
    float end = ground_far;
    bool to_shell_top = true;
    if (and(0.0f < ground_near, 0.0f < ground_far))
    {
        const float horizon_limit = buffer_float(open_buffer(table_word(table1, 0x40u)), 56u);
        const bool at_ground = horizon_limit < far_limit;
        end = select(at_ground, hmin(hmin(far_limit, ground_near), ground_far), ground_far);
        to_shell_top = !at_ground;
    }
    if (to_shell_top)
    {
        const bool top_ahead = or(0.0f < top_plus, 0.0f < top_minus);
        end = select(top_ahead, hmin(far_limit, hmax(top_minus, top_plus)), 0.0f);
    }
    const float4 march_limits = row(sky, 0x410u);          // z: stop below this transmittance, w: fade distance
    const float cutoff = march_limits.z;
    end = hmin(row(sky, 0x800u).z, end);

    float3 light = 0.0f;       // the clouds' and the air's light gathered along the ray
    float3 through = 1.0f;     // what is left of the light behind, three colours

    if (and(start <= end, cutoff < 1.0f))
    {
        // ---- the march's constants ------------------------------------------------------------
        const float3 sun = row(sky, 0x490u).xyz;           // toward the sun
        const float3 sun_march = row(sky, 0x4a0u).xyz;     // the direction of the march toward it
        const float inv_a_length = rsq_(a);
        const float3 unit = float3(mul_legacy_flat(inv_a_length, dir.x), mul_legacy_flat(inv_a_length, dir.y),
                                   mul_legacy_flat(inv_a_length, dir.z));
        const float cos_sun = clamp_lit(dot3_legacy(sun, unit), -1.0f, 1.0f);
        const float two_cos = fadd(cos_sun, cos_sun);
        const float cos_squared = fmul(cos_sun, cos_sun);
        const float one_plus_cos_squared = fmad(cos_sun, cos_sun, 1.0f);

        // The clouds' phase function: two lobes whose shapes come from one parameter (the droplets'
        // size), blended by a third curve of it.
        const float droplet = row(sky, 0x7e0u).w;
        const float g_forward = exp2_(fmad(rcp_(fadd(3.91029000f, droplet)), -3.18372488f, -0.618820965f));
        const float g_back = exp2_(fmul(-0.142908603f, rcp_(fadd(-1.67154002f, droplet))));
        const float lobe_blend = exp2_(fmad(rcp_(fadd(-0.641583025f, droplet)), -0.864296913f, -0.960673332f));
        const float glory = exp2_(fmad(rcp_(fadd(5.52825022f, droplet)), -11.9640970f, 5.22961092f));
        const float forward_base = fmad(fneg(two_cos), g_forward, fmad(g_forward, g_forward, 1.0f));
        const float forward_falloff = rcp_(exp2_(fmul(1.5f, log2_(forward_base))));
        const float back_base = fmad(fneg(two_cos), g_back, fmad(g_back, g_back, 1.0f));
        const float back_falloff = rcp_(exp2_(fmul(1.5f, log2_(back_base))));
        const float back_lobe = mul_legacy_flat(mul_legacy_by(fmad(fneg(g_back), g_back, 1.0f), 0.0795774683f),
                                           back_falloff);
        const float forward_norm = mul_legacy_by(fmad(fneg(g_forward), g_forward, 1.0f), 0.0795774683f);
        const float forward_lobe = mul_legacy_flat(mul_legacy_flat(forward_norm, forward_falloff),
                                              fmad(cos_squared, glory, 1.0f));
        const float forward_scale = rcp_(fmad(mul_legacy_by(glory, 0.333333343f),
                                              fmad(fmul(g_forward, g_forward), 2.0f, 1.0f), 1.0f));
        const float cloud_phase = fmad(fmad(forward_lobe, forward_scale, fneg(back_lobe)), lobe_blend, back_lobe);

        // The air's phase functions: Rayleigh, and Mie (Cornette-Shanks) with the atmosphere's g.
        const float rayleigh_phase = fmul(0.0596831031f, one_plus_cos_squared);
        const float4 mie_absorption = ATMOSPHERE(0x60u);   // xyz absorption, w g
        const float mie_g = mie_absorption.w;
        const float mie_norm = mul_legacy_flat(mul_legacy_by(fmad(fneg(mie_g), mie_g, 1.0f), 0.119366206f),
                                          rcp_(fmad(mie_g, mie_g, 2.0f)));
        const float mie_base = fmad(fneg(two_cos), mie_g, fmad(mie_g, mie_g, 1.0f));
        const float mie_phase = mul_legacy_flat(mul_legacy_flat(mie_norm, one_plus_cos_squared),
                                           rcp_(exp2_(fmul(1.5f, log2_(mie_base)))));

        // The atmosphere (kilometres).
        const float4 atmosphere_scale = ATMOSPHERE(0x00u); // y: the sky light's scale, w: the second sample's
        const float second_sky_offset = ATMOSPHERE(0x10u).x;
        const float4 rayleigh = ATMOSPHERE(0x30u);         // x scale height, yzw scattering
        const float4 mie = ATMOSPHERE(0x40u);              // x scale height, yzw scattering
        const float top_of_air = ATMOSPHERE(0x50u).x;
        const float4 ozone_low = ATMOSPHERE(0x70u);        // x: the layer's middle, y + z h below it, w + ... above
        const float4 ozone = ATMOSPHERE(0x80u);            // x: the slope above, yzw absorption
        const float4 haze = ATMOSPHERE(0xb0u);             // y, z, w: the distance curve of the air's amount
        const float2 air_amount = ATMOSPHERE(0xc0u).xy;    // near the ground, high up
        const float3 air_ramp = ATMOSPHERE(0xe0u).xyz;     // x: per metre along the ray, y, z: radius ramp
        const float air_depth = fsub(top_of_air, ground_radius);
        const float low_air = fadd(0.0500000007f, ground_radius);
        const float one_less_ground = fsub(1.0f, ground_radius);
        const float top_of_air_squared = fmul(top_of_air, top_of_air);
        const float inv_air_depth = rcp_(air_depth);
        const float horizon_squared = hmax(0.0f, fmad(top_of_air, top_of_air, fneg(ground_radius_squared)));
        const float inv_horizon = rsq_(horizon_squared);
        const float horizon = sqrt_(horizon_squared);
        const float rayleigh_falloff = rcp_(fneg(rayleigh.x));
        const float mie_falloff = rcp_(fneg(mie.x));
        const float3 mie_extinction = float3(fadd(mie_absorption.x, mie.y), fadd(mie_absorption.y, mie.z),
                                             fadd(mie_absorption.z, mie.w));
        const float haze_gain = fadd(haze.y, -1.0f);
        const float haze_rest = fsub(1.0f, haze.z);
        const float air_amount_slope = fsub(air_amount.y, air_amount.x);
        const float3 sun_colour = row(sky, 0xa20u).xyz;
        const float ambient_gain = row(sky, 0xa20u).w;
        const float sky_gain = row(sky, 0xa10u).z;
        const float4 sun_tint = row(sky, 0x450u);          // xyz the ramp's tint, w: > 0 a second sky sample
        const bool second_sky_sample = sun_tint.w > 0.0f;

        // The clouds.
        Layer layers[4];
        layers[0] = load_layer(sky, 0xba0u);
        layers[1] = load_layer(sky, 0xc10u);
        layers[2] = load_layer(sky, 0xc80u);
        layers[3] = load_layer(sky, 0xcf0u);
        const float4 erosion_row = row(sky, 0x950u);
        Erosion erosion;
        erosion.bias = erosion_row.x;
        erosion.scale = erosion_row.y;
        erosion.low = erosion_row.z;
        erosion.slope = fsub(erosion_row.w, erosion_row.z);
        const float4 noise_scales = row(sky, 0x960u);      // x, y: the two noises' scales, w (uint): flags
        const float3 noise_offset_a = row(sky, 0x7b0u).xyz;
        const float3 noise_offset_b = row(sky, 0x7c0u).xyz;
        const float map_scale = row(sky, 0x3f0u).x;
        const float3 cloud_scattering = row(sky, 0x350u).xyz;
        const float3 cloud_extinction = row(sky, 0x3b0u).xyz;
        const float3 response_scale = row(sky, 0x820u).xyz; // of the densest scattering: x direct, y ambient
        const float3 response_bias = row(sky, 0x830u).xyz;  //   in the phase, z the probes' light
        const float2 shadow_range = row(sky, 0x440u).yz;    // added to the shadow's light; the sky's part
        const float ambient_height = row(sky, 0x860u).w;
        const float inv_fade_distance = rcp_(march_limits.w);

        // The cloud shadow map, the ambient maps and the scales of the lights.
        const bool shadow_scales_sky = asuint(SHADOW(0x30u).w) == 0u;
        const float4 shadow_u = SHADOW(0x210u), shadow_v = SHADOW(0x220u), shadow_depth = SHADOW(0x230u);
        const float3 world_offset = CAMERA(0xc0u).xyz;
        const float3 ambient_map = buffer_row(view_buffer, 1996u).xyz;  // xy offset, z scale
        const float ambient_scale = buffer_float(exposure_buffer, 8u);
        const float sun_scale = buffer_float(open_buffer(table_word(table0, 0x160u)), 156u);
        const float sky_cap = buffer_float(open_buffer(table_word(table0, 0x120u)), 1224u);

        const Texture2D<float4> sky_table = ResourceDescriptorHeap[texture_slot(table0, 0x700u)];
        const Texture2D<float4> transmittance_table = ResourceDescriptorHeap[texture_slot(table0, 0x520u)];
        const Texture3D<float4> cloud_map = ResourceDescriptorHeap[texture_slot(table0, 0x340u)];
        const Texture3D<float4> detail_noise = ResourceDescriptorHeap[texture_slot(table0, 0x300u)];
        const Texture2D<float4> shadow_map = ResourceDescriptorHeap[texture_slot(table0, 0x800u)];
        const Texture2DArray<float4> ambient_low = ResourceDescriptorHeap[texture_slot(table0, 0x480u)];
        const Texture2DArray<float4> ambient_high = ResourceDescriptorHeap[texture_slot(table0, 0x3e0u)];
        const Texture1D<float4> sun_ramp = ResourceDescriptorHeap[texture_slot(table0, 0xb20u)];
        const Texture3D<float4> cloud_probes = ResourceDescriptorHeap[texture_slot(table0, 0xa20u)];

        // The jitter of the first sample in its step: a hash of the texel, the face and the frame.
        const uint HASH_MUL = 12616645u, HASH_ADD = 1013904223u;
        const uint hash_x = (texel.x & 0xffffffu) * HASH_MUL + HASH_ADD;
        const uint hash_y = (texel.y & 0xffffffu) * HASH_MUL + HASH_ADD;
        const uint face_seed = HASH_ADD + (face & 0xffffffu) * HASH_MUL;
        const uint frame_seed = HASH_ADD + (asuint(camera.w) & 0xffffffu) * HASH_MUL;
        const uint h0 = mad24(hash_y, frame_seed, hash_x);
        const uint h1 = mad24(h0, face_seed, hash_y);
        const uint h2 = mad24(h1, mad24(h0, h1, face_seed), frame_seed);
        const uint mixed = mad24((h1 >> 12u) ^ h1, (h2 >> 12u) ^ h2, (h0 >> 12u) ^ h0) & 0xffffffu;
        const float jitter = fmul(5.96046448e-08f, (float)mixed);

        // The first step: the span in whole steps, at least eight.
        const float span = fsub(end, start);
        const float whole_steps = rndne_(mul_legacy_flat(span, rcp_rounded(step_length)));
        float step = hmax(9.99999997e-07f, fmul(span, rcp_(hmax(8.0f, whole_steps))));
        float t = start;
        uint steps = 0u;

        for (uint rounds = 0u;;)
        {
            step = hmin(step, hmax(0.00999999978f, fsub(end, t)));
            const float jittered = fmad(step, jitter, t);
            const float at = hmin(jittered, end);
            const float3 position = float3(fmad(at, dir.x, camera.x), fmad(at, dir.y, camera.y),
                                           fmad(at, dir.z, camera.z));
            float radius;
            const float height = shell_height(float3(fsub(position.x, centre.x), fsub(position.y, centre.y),
                                                     fadd(planet_radius, position.z)),
                                              planet_radius, bottom, inv_thickness, radius);

            // ---- the air at the sample: how much, its scattering and extinction ---------------------
            // How much of the air counts here: a curve of the distance along the ray, and of the radius.
            const float along = clamp01(fmul(air_ramp.x, at));
            const float knee_rest = mul_legacy_flat(haze.w, fsub(haze.z, along));
            float curve;
            if (haze.z > along)
            {
                curve = mul_legacy_flat(mul_legacy_flat(haze.z, along), rcp_(fadd(knee_rest, along)));
            }
            else
            {
                curve = fmad(mul_legacy_flat(fadd(-1.0f, along), haze_rest),
                             rcp_(fsub(fsub(1.00000095f, along), knee_rest)), 1.0f);
            }
            const float air = mul_legacy_flat(
                fmad(air_amount_slope, clamp01(fmad(radius, air_ramp.y, air_ramp.z)), air_amount.x),
                fmad(haze_gain, clamp01(curve), 1.0f));

            // Kilometres from the atmosphere's centre.
            const float3 p = float3(mul_legacy_by(position.x, KM), mul_legacy_by(position.y, KM),
                                    fmad(KM, position.z, ground_radius));
            const float p_squared = length_squared(p);
            const float p_length = sqrt_(p_squared);
            const float air_height = med3_flat(fsub(p_length, ground_radius), 0.0500000007f, air_depth);

            // Scattering and extinction of the air at this height.
            const float scaled_height = mul_legacy_by(air_height, LN2_INV);
            const float rayleigh_amount = exp2_(mul_legacy_flat(scaled_height, rayleigh_falloff));
            const float mie_amount = exp2_(mul_legacy_flat(scaled_height, mie_falloff));
            const float3 rayleigh_here = float3(mul_legacy_flat(rayleigh.y, rayleigh_amount),
                mul_legacy_flat(rayleigh.z, rayleigh_amount), mul_legacy_flat(rayleigh.w, rayleigh_amount));
            const float3 mie_here = float3(mul_legacy_flat(mie.y, mie_amount), mul_legacy_flat(mie.z, mie_amount),
                                           mul_legacy_flat(mie.w, mie_amount));
            const float ozone_amount = clamp01(select(ozone_low.x > air_height,
                fmad(ozone_low.z, air_height, ozone_low.y), fmad(ozone.x, air_height, ozone_low.w)));
            const float3 scattering = float3(
                mul_legacy_by(fmad(mie.y, mie_amount, rayleigh_here.x), KM),
                mul_legacy_by(fmad(mie.z, mie_amount, rayleigh_here.y), KM),
                mul_legacy_by(fmad(mie.w, mie_amount, rayleigh_here.z), KM));
            const float3 extinction = float3(
                mul_legacy_by(fmad(ozone.y, ozone_amount, fmad(mie_extinction.x, mie_amount, rayleigh_here.x)), KM),
                mul_legacy_by(fmad(ozone.z, ozone_amount, fmad(mie_extinction.y, mie_amount, rayleigh_here.y)), KM),
                mul_legacy_by(fmad(ozone.w, ozone_amount, fmad(mie_extinction.z, mie_amount, rayleigh_here.z)), KM));

            const float3 air_scattering = float3(mul_legacy_flat(air, scattering.x), mul_legacy_flat(air, scattering.y),
                                                 mul_legacy_flat(air, scattering.z));
            float3 total_extinction = float3(mul_legacy_flat(extinction.x, air), mul_legacy_flat(extinction.y, air),
                                             mul_legacy_flat(extinction.z, air));
            float scattering_sum = hmax(hmax(air_scattering.x, air_scattering.y), air_scattering.z);

            // ---- the cloud at the sample ------------------------------------------------------
            const float3 map_at = float3(fmad(map_scale, position.x, 0.5f), fmad(map_scale, position.y, 0.5f), height);
            float density = 0.0f;
            float3 cloud_scatter = 0.0f;
            if (and(0.0f < height, 1.0f > height))
            {
                const float4 amounts = cloud_map.SampleLevel(s1, map_at, 0.0f);
                if (any(0.0f < amounts))
                {
                    const float2 noise_a = detail_noise.SampleLevel(s2, float3(
                        fmad(noise_scales.x, position.x, noise_offset_a.x),
                        fmad(noise_scales.x, position.y, noise_offset_a.y),
                        fmad(noise_scales.x, position.z, noise_offset_a.z)), 0.0f).xy;
                    const float2 noise_b = detail_noise.SampleLevel(s2, float3(
                        fmad(noise_scales.y, position.x, noise_offset_b.x),
                        fmad(noise_scales.y, position.y, noise_offset_b.y),
                        fmad(noise_scales.y, position.z, noise_offset_b.z)), 0.0f).xy;
                    const float fade_in = clamp01(fmul(32.0f, height));
                    density = cloud_density(layers, erosion,
                        float4(mul_legacy_flat(fade_in, amounts.x), mul_legacy_flat(fade_in, amounts.y),
                               mul_legacy_flat(fade_in, amounts.z), mul_legacy_flat(fade_in, amounts.w)),
                        height,
                        float2(fmad(noise_a.x, 2.0f, -1.0f), fmad(noise_a.y, 2.0f, -1.0f)),
                        float2(fmad(noise_b.x, 2.0f, -1.0f), fmad(noise_b.y, 2.0f, -1.0f)), false);
                }
                cloud_scatter = float3(mul_legacy_flat(cloud_scattering.x, density),
                    mul_legacy_flat(cloud_scattering.y, density), mul_legacy_flat(cloud_scattering.z, density));
                scattering_sum = fadd(hmax(hmax(cloud_scatter.x, cloud_scatter.y), cloud_scatter.z), scattering_sum);
                total_extinction = float3(fmad(cloud_extinction.x, density, total_extinction.x),
                                          fmad(cloud_extinction.y, density, total_extinction.y),
                                          fmad(cloud_extinction.z, density, total_extinction.z));
            }
            // The share of the scattering in itself: one, or zero where nothing scatters (the legacy
            // product), or a NaN's.
            const float scatters = select(0.0f < scattering_sum, mul_legacy_flat(rcp_(scattering_sum), scattering_sum), 1.0f);

            // ---- the cloud shadow map over the sample -----------------------------------------
            const float3 world = float3(fadd(world_offset.x, position.x), fadd(world_offset.y, position.y),
                                        fadd(world_offset.z, position.z));
            const float shadow_reach = fadd(shadow_depth.w, fmad(shadow_depth.z, world.z,
                fmad(shadow_depth.y, world.y, mul_legacy_flat(shadow_depth.x, world.x))));
            const float2 shadow_at = float2(
                fadd(shadow_u.w, fmad(shadow_u.z, world.z, fmad(shadow_u.y, world.y, mul_legacy_flat(shadow_u.x, world.x)))),
                fadd(shadow_v.w, fmad(shadow_v.z, world.z, fmad(shadow_v.y, world.y, mul_legacy_flat(shadow_v.x, world.x)))));
            const float2 from_middle = float2(fmad(shadow_at.x, 2.0f, -1.0f), fmad(shadow_at.y, 2.0f, -1.0f));
            float map_edge = 1.0f;     // 1 at and outside the map's edge: the far shadow's weight
            float3 shadow = 0.0f;
            if (!or(abs(from_middle.y) > 1.0f, abs(from_middle.x) > 1.0f))
            {
                shadow = shadow_map.SampleLevel(s3, shadow_at, 1.0f).xyz;
                map_edge = clamp01(fmul(10.0f, fadd(-0.899999976f, hmax(abs(from_middle.x), abs(from_middle.y)))));
            }
            const float shadow_depth_here = hmin(shadow.z, hmax(0.0f, fmad(shadow.y, shadow_reach, fneg(shadow.x))));
            const float shadow_light = fadd(shadow_range.x, exp2_(fmul(-1.44269502f, shadow_depth_here)));
            const float sun_seen = clamp01(shadow_light);
            const float far_shadow = fmul(clamp01(fsub(1.0f, shadow_light)), map_edge);
            const float near_shadow = mul_legacy_flat(fsub(shadow_range.y, sun_seen), map_edge);

            const float sky_seen = clamp01(fmul(1.33333337f, fadd(fadd(-0.25f, sun_seen), near_shadow)));

            // ---- the air's light: the sky's and the sun's, scattered toward the camera ------------------
            // Its one reader is a legacy product with `sky_seen` (zero in a cloud's deep shadow): there the
            // two tables are not sampled.
            float3 air_light = 0.0f;
            if (or(SKY_MARCH_SKIP_AIR_LIGHT == 0, !(sky_seen == 0.0f)))
            {
                const float inv_p_length = rsq_(p_squared);
                const float3 up = float3(mul_legacy_flat(p.x, inv_p_length), mul_legacy_flat(p.y, inv_p_length),
                                         mul_legacy_flat(p.z, inv_p_length));
                // A sample below the lowest air is lifted onto it.
                const bool lifted = p_length <= low_air;
                const float lifted_radius = fadd(ground_radius, air_height);
                const float3 lifted_p = float3(mul_legacy_flat(lifted_radius, up.x), mul_legacy_flat(lifted_radius, up.y),
                                               mul_legacy_flat(lifted_radius, up.z));
                const float3 q = float3(select(lifted, lifted_p.x, p.x), select(lifted, lifted_p.y, p.y),
                                        select(lifted, lifted_p.z, p.z));
                const float q_length_lifted = select(lifted, sqrt_(length_squared(lifted_p)), p_length);
                const float q_squared = fmad(q.z, q.z, fmad(q.y, q.y, fmul(q.x, q.x)));
                const float inv_q_length = rsq_(q_squared);
                const float q_length = sqrt_(q_squared);
                const float3 q_up = float3(mul_legacy_flat(q.x, inv_q_length), mul_legacy_flat(q.y, inv_q_length),
                                           mul_legacy_flat(q.z, inv_q_length));

                // The sky light's table: by the sun's height over the sample and the sample's height.
                const float sky_v = clamp01(fmul(0.969696999f, fadd(0.015625f,
                    clamp01(fmul(hmax(0.0f, fsub(q_length_lifted, ground_radius)), inv_air_depth)))));
                const float sky_u = fmul(0.969696999f, fadd(0.015625f, clamp01(fmad(dot3_legacy(sun, up), 0.5f, 0.5f))));
                float3 sky_light = sky_table.SampleLevel(s0, float2(clamp01(sky_u), sky_v), 0.0f).xyz;

                // The sun's light through the air to the sample: the transmittance table, by the distance
                // to the top of the air toward the sun and the sample's distance to the horizon.
                const float sun_height = dot3_legacy(sun, q_up);
                const float to_horizon = sqrt_(hmax(0.0f, fsub(q_squared, ground_radius_squared)));
                const float below_top = fsub(top_of_air, q_length);
                const float to_top = hmax(0.0f, fmad(fneg(sun_height), q_length,
                    sqrt_(fmad(q_squared, fmad(sun_height, sun_height, -1.0f), top_of_air_squared))));
                const float2 transmittance_at = float2(
                    mul_legacy_flat(fsub(to_top, below_top), rcp_(fadd(fsub(horizon, below_top), to_horizon))),
                    mul_legacy_flat(to_horizon, inv_horizon));
                const float3 sun_through_air = transmittance_table.SampleLevel(s0, transmittance_at, 0.0f).xyz;

                if (second_sky_sample)
                {
                    const float3 more = sky_table.SampleLevel(s0,
                        float2(clamp01(fadd(second_sky_offset, sky_u)), sky_v), 0.0f).xyz;
                    sky_light = float3(fmad(atmosphere_scale.w, more.x, sky_light.x),
                                       fmad(atmosphere_scale.w, more.y, sky_light.y),
                                       fmad(atmosphere_scale.w, more.z, sky_light.z));
                }
                const float3 scattered_sky = float3(
                    mul_legacy_flat(atmosphere_scale.y, mul_legacy_flat(sky_light.x, scattering.x)),
                    mul_legacy_flat(atmosphere_scale.y, mul_legacy_flat(sky_light.y, scattering.y)),
                    mul_legacy_flat(atmosphere_scale.y, mul_legacy_flat(sky_light.z, scattering.z)));
                const float3 scattered_sun = float3(
                    mul_legacy_by(fadd(mul_legacy_flat(rayleigh_here.x, rayleigh_phase), mul_legacy_flat(mie_here.x, mie_phase)), KM),
                    mul_legacy_by(fadd(mul_legacy_flat(rayleigh_here.y, rayleigh_phase), mul_legacy_flat(mie_here.y, mie_phase)), KM),
                    mul_legacy_by(fadd(mul_legacy_flat(rayleigh_here.z, rayleigh_phase), mul_legacy_flat(mie_here.z, mie_phase)), KM));

                // The planet's own shadow: lit when the sun is above the sample's horizon, or the sample
                // is outside the planet's cylinder of shadow.
                const float toward_sun = dot3_legacy(sun, q);
                const float3 beside = float3(fmad(fneg(toward_sun), sun.x, q.x), fmad(fneg(toward_sun), sun.y, q.y),
                                             fmad(fneg(toward_sun), sun.z, q.z));
                const float sunlit = hmax(select(0.0f < toward_sun, 1.0f, 0.0f),
                                          clamp01(fadd(one_less_ground, sqrt_(length_squared(beside)))));

                air_light = float3(
                    mul_legacy_flat(mul_legacy_flat(sun_colour.x,
                        fmad(mul_legacy_flat(sun_through_air.x, scattered_sun.x), sunlit, scattered_sky.x)), air),
                    mul_legacy_flat(mul_legacy_flat(sun_colour.y,
                        fmad(mul_legacy_flat(sun_through_air.y, scattered_sun.y), sunlit, scattered_sky.y)), air),
                    mul_legacy_flat(mul_legacy_flat(sun_colour.z,
                        fmad(mul_legacy_flat(sun_through_air.z, scattered_sun.z), sunlit, scattered_sky.z)), air));
            }

            // ---- the ambient light at the sample's height ------------------------------------------
            const float3 ambient_at = float3(fmad(ambient_map.z, world.x, ambient_map.x),
                                             fmad(ambient_map.z, world.y, ambient_map.y), 0.0f);
            const float3 low = ambient_low.SampleLevel(s3, ambient_at, 0.0f).xyz;
            const float3 high = ambient_high.SampleLevel(s3, ambient_at, 0.0f).xyz;
            const float high_share = clamp01(fmul(ambient_height, position.z));
            const float HALF_SQRT_PI = 0.886227548f;
            const float3 ambient = float3(
                fmad(mul_legacy_flat(ambient_scale, mul_legacy_by(fsub(high.x, low.x), HALF_SQRT_PI)), high_share,
                     mul_legacy_flat(ambient_scale, mul_legacy_by(low.x, HALF_SQRT_PI))),
                fmad(mul_legacy_flat(ambient_scale, mul_legacy_by(fsub(high.y, low.y), HALF_SQRT_PI)), high_share,
                     mul_legacy_flat(ambient_scale, mul_legacy_by(low.y, HALF_SQRT_PI))),
                fmad(mul_legacy_flat(ambient_scale, mul_legacy_by(fsub(high.z, low.z), HALF_SQRT_PI)), high_share,
                     mul_legacy_flat(ambient_scale, mul_legacy_by(low.z, HALF_SQRT_PI))));

            // ---- the cloud's light: the sun through the cloud, and the probes ------------------
            float3 cloud_light = 0.0f;
            if (0.0f < density)
            {
                const float3 probe_texel = cloud_probes.SampleLevel(s1, map_at, 0.0f).xyz;
                const float3 probe = float3(mul_legacy_flat(ambient_scale, probe_texel.x),
                    mul_legacy_flat(ambient_scale, probe_texel.y), mul_legacy_flat(ambient_scale, probe_texel.z));

                const float densest_scatter = hmax(hmax(cloud_scatter.x, cloud_scatter.y), cloud_scatter.z);
                const float lit = clamp01(fmul(1.11111116f, fadd(fadd(-0.100000001f, sun_seen), far_shadow)));
                const float occlusion = fmad(abs(sun_tint.w), fadd(-1.0f, lit), 1.0f);

                // The march toward the sun: 4 steps near the camera and where much light still comes
                // through, fewer never; samples at 500 m times the squares of the steps' middles.
                const float nearness = clamp01(fadd(fmul(0.000199999995f, fneg(jittered)), 1.0f));
                const int sun_steps = (int)hmax(4.0f, fmul(fmul(4.0f, nearness),
                    sqrt_(hmax(hmax(through.x, through.y), through.z))));

                // The sun's light reaches the cloud's light in legacy products with `lit`, and what is left
                // of it through the cloud also in the probes' weight, as occlusion x left and 1 - occlusion
                // x left. In a deep shadow both are zero: the products are +0 and the weight is 0.75 for
                // any left (it is a clamped value: 0 x left is 0), so the march toward the sun and the
                // sun's colour are read by nothing. The march is still made where it could run into the
                // loop cap, which stores nothing.
                float3 sun_light = 0.0f;
                float3 sun_left = 0.0f;
                if (or(SKY_MARCH_SKIP_SUN_MARCH == 0, or(or(!(lit == 0.0f), !(occlusion == 0.0f)), sun_steps > (int)LOOP_CAP)))
                {
                    // The sun's colour at the sample's height: a ramp by the height's fourth root.
                    const float ramp_at = exp2_(fmul(0.25f, log2_(mul_legacy_by(position.z, 0.000125000006f))));
                    const float3 ramp = sun_ramp.SampleLevel(s3, ramp_at, 0.0f).xyz;
                    sun_light = float3(mul_legacy_flat(sun_scale, mul_legacy_flat(sun_tint.x, ramp.x)),
                                       mul_legacy_flat(sun_scale, mul_legacy_flat(sun_tint.y, ramp.y)),
                                       mul_legacy_flat(sun_scale, mul_legacy_flat(sun_tint.z, ramp.z)));

                    float3 sun_through = 1.0f;
                    if (0 < sun_steps)
                    {
                        const float inv_sun_steps = rcp_((float)sun_steps);
                        float previous = 0.0f;
                        int i = 0;
                        for (uint sun_round = 0u;;)
                        {
                            const float middle = mul_legacy_flat(fadd(0.5f, (float)i), inv_sun_steps);
                            const float reach = mul_legacy_by(fmul(middle, middle), 500.0f);
                            const float3 there = float3(fmad(sun_march.x, reach, position.x),
                                fmad(sun_march.y, reach, position.y), fmad(sun_march.z, reach, position.z));
                            float there_radius;
                            const float there_height = shell_height(
                                float3(fsub(there.x, centre.x), fsub(there.y, centre.y), fadd(planet_radius, there.z)),
                                planet_radius, bottom, inv_thickness, there_radius);
                            float3 thickness = 0.0f;
                            if (and(0.0f < there_height, 1.0f > there_height))
                            {
                                const float4 amounts = cloud_map.SampleLevel(s1, float3(
                                    fmad(map_scale, there.x, 0.5f), fmad(map_scale, there.y, 0.5f), there_height), 0.0f);
                                float there_density = 0.0f;
                                if (any(0.0f < amounts))
                                {
                                    const float2 noise_a = detail_noise.SampleLevel(s2, float3(
                                        fmad(noise_scales.x, there.x, noise_offset_a.x),
                                        fmad(noise_scales.x, there.y, noise_offset_a.y),
                                        fmad(noise_scales.x, there.z, noise_offset_a.z)), 2.0f).xy;
                                    const float2 noise_b = detail_noise.SampleLevel(s2, float3(
                                        fmad(noise_scales.y, there.x, noise_offset_b.x),
                                        fmad(noise_scales.y, there.y, noise_offset_b.y),
                                        fmad(noise_scales.y, there.z, noise_offset_b.z)), 2.0f).xy;
                                    const float fade_in = clamp01(fmul(32.0f, there_height));
                                    there_density = cloud_density(layers, erosion,
                                        float4(mul_legacy_flat(fade_in, amounts.x), mul_legacy_flat(fade_in, amounts.y),
                                               mul_legacy_flat(fade_in, amounts.z), mul_legacy_flat(fade_in, amounts.w)),
                                        there_height,
                                        float2(fmad(noise_a.x, 2.0f, -1.0f), fmad(noise_a.y, 2.0f, -1.0f)),
                                        float2(fmad(noise_b.x, 2.0f, -1.0f), fmad(noise_b.y, 2.0f, -1.0f)), true);
                                }
                                thickness = float3(mul_legacy_flat(cloud_extinction.x, there_density),
                                    mul_legacy_flat(cloud_extinction.y, there_density),
                                    mul_legacy_flat(cloud_extinction.z, there_density));
                            }
                            const float segment = mul_legacy_neg_by(fsub(reach, previous), LN2_INV);
                            previous = reach;
                            sun_through = float3(mul_legacy_flat(exp2_(mul_legacy_flat(segment, thickness.x)), sun_through.x),
                                                 mul_legacy_flat(exp2_(mul_legacy_flat(segment, thickness.y)), sun_through.y),
                                                 mul_legacy_flat(exp2_(mul_legacy_flat(segment, thickness.z)), sun_through.z));
                            if (any(0.0f == sun_through))
                                break;
                            i++;
                            if (i >= sun_steps)
                                break;
                            if (++sun_round >= LOOP_CAP)
                                return;
                        }
                    }
                    sun_left = float3(clamp01(fmul(1.01010096f, fadd(-0.00999999978f, sun_through.x))),
                                                   clamp01(fmul(1.01010096f, fadd(-0.00999999978f, sun_through.y))),
                                                   clamp01(fmul(1.01010096f, fadd(-0.00999999978f, sun_through.z))));
                }
                const float3 direct = float3(mul_legacy_flat(sun_light.x, sun_left.x), mul_legacy_flat(sun_light.y, sun_left.y),
                                             mul_legacy_flat(sun_light.z, sun_left.z));
                const float direct_response = clamp01(fmad(densest_scatter, response_scale.x, response_bias.x));
                const float probe_response = clamp01(fmad(densest_scatter, response_scale.z, response_bias.z));
                const float even_response = clamp01(fmad(densest_scatter, response_scale.y, response_bias.y));
                const float phase = fmad(0.318309873f, even_response, mul_legacy_left(direct_response, cloud_phase));
                const float3 probe_weight = float3(
                    fmad(0.75f, fmad(fneg(occlusion), sun_left.x, 1.0f), mul_legacy_flat(occlusion, sun_left.x)),
                    fmad(0.75f, fmad(fneg(occlusion), sun_left.y, 1.0f), mul_legacy_flat(occlusion, sun_left.y)),
                    fmad(0.75f, fmad(fneg(occlusion), sun_left.z, 1.0f), mul_legacy_flat(occlusion, sun_left.z)));
                cloud_light = float3(
                    fmad(mul_legacy_flat(probe_response, probe.x), probe_weight.x,
                         mul_legacy_flat(mul_legacy_flat(direct.x, phase), lit)),
                    fmad(mul_legacy_flat(probe_response, probe.y), probe_weight.y,
                         mul_legacy_flat(mul_legacy_flat(direct.y, phase), lit)),
                    fmad(mul_legacy_flat(probe_response, probe.z), probe_weight.z,
                         mul_legacy_flat(mul_legacy_flat(direct.z, phase), lit)));
            }

            // ---- the step's light, behind what the ray has passed ------------------------------
            const float air_light_scale = select(shadow_scales_sky, scatters, 1.0f);
            const float3 emitted = float3(
                fmad(air_light_scale, med3_flat(mul_legacy_flat(air_light.x, sky_seen), 0.0f, sky_cap),
                     fmad(cloud_light.x, cloud_scatter.x, mul_legacy_flat(ambient_gain,
                         mul_legacy_flat(mul_legacy_flat(sky_gain, mul_legacy_flat(scatters, air_scattering.x)), ambient.x)))),
                fmad(air_light_scale, med3_flat(mul_legacy_flat(air_light.y, sky_seen), 0.0f, sky_cap),
                     fmad(cloud_light.y, cloud_scatter.y, mul_legacy_flat(ambient_gain,
                         mul_legacy_flat(mul_legacy_flat(sky_gain, mul_legacy_flat(scatters, air_scattering.y)), ambient.y)))),
                fmad(air_light_scale, med3_flat(mul_legacy_flat(air_light.z, sky_seen), 0.0f, sky_cap),
                     fmad(cloud_light.z, cloud_scatter.z, mul_legacy_flat(ambient_gain,
                         mul_legacy_flat(mul_legacy_flat(sky_gain, mul_legacy_flat(scatters, air_scattering.z)), ambient.z)))));

            t = fadd(step, t);
            const float optical_step = mul_legacy_neg_by(step, LN2_INV);
            const float3 passes = float3(exp2_(mul_legacy_flat(optical_step, total_extinction.x)),
                                         exp2_(mul_legacy_flat(optical_step, total_extinction.y)),
                                         exp2_(mul_legacy_flat(optical_step, total_extinction.z)));
            light = float3(
                fmad(mul_legacy_flat(mul_legacy_flat(emitted.x, fsub(1.0f, passes.x)),
                                rcp_(hmax(9.99999997e-07f, total_extinction.x))), through.x, light.x),
                fmad(mul_legacy_flat(mul_legacy_flat(emitted.y, fsub(1.0f, passes.y)),
                                rcp_(hmax(9.99999997e-07f, total_extinction.y))), through.y, light.y),
                fmad(mul_legacy_flat(mul_legacy_flat(emitted.z, fsub(1.0f, passes.z)),
                                rcp_(hmax(9.99999997e-07f, total_extinction.z))), through.z, light.z));
            through = float3(mul_legacy_flat(passes.x, through.x), mul_legacy_flat(passes.y, through.y),
                             mul_legacy_flat(passes.z, through.z));

            // Longer steps with the distance: up to four times at the fade distance.
            const float far = clamp01(fmul(t, inv_fade_distance));
            step = hmax(0.100000001f, select(1.0f > far, fmul(fmad(3.0f, far, 1.0f), step_length), step));

            steps++;
            const bool opaque = all(cutoff >= through);
            if (or(or(t > end, opaque), steps > 9999u))
                break;
            if (++rounds >= LOOP_CAP)
                return;
        }
    }

    // ---- does the ray meet the ground (the atmosphere's centre moved by its own offset)? -----------
    const float lowered_up = fadd(fsub(ground_radius, ground.w), mul_legacy_by(camera.z, KM));
    const float lowered_c = fsub(fmad(lowered_up, lowered_up, km_flat_squared), ground_radius_squared);
    const float lowered_b = twice(fmad(lowered_up, dir.z, km_b_flat));
    const float lowered_discriminant = fmad(lowered_b, lowered_b, fneg(mul_legacy_flat(a4, lowered_c)));
    const bool lowered_met = and(!(0.0f > lowered_discriminant), !no_direction);
    const Roots lowered_roots = quadratic_roots(lowered_b, lowered_discriminant, inv_2a);
    const float lowered_minus = select(lowered_met, lowered_roots.minus, -1.0f);
    const float lowered_plus = select(lowered_met, lowered_roots.plus, -1.0f);
    const bool minus_behind = 0.0f > lowered_minus;
    const bool plus_behind = 0.0f > lowered_plus;
    float ground_hit = -1.0f;
    if (!and(plus_behind, minus_behind))
    {
        ground_hit = select(minus_behind, hmax(0.0f, lowered_plus),
                     select(plus_behind, hmax(0.0f, lowered_minus), hmax(0.0f, hmin(lowered_minus, lowered_plus))));
    }

    // The transmittances, stretched so that the march's cutoff is black.
    const float stretch_quotient = rcp_(fsub(1.0f, cutoff));
    const float stretch = select((asuint(stretch_quotient) & 0x7fffffffu) == 0x7f800000u,   // an infinity loses its sign
        asfloat(asuint(stretch_quotient) & 0x7fffffffu), stretch_quotient);
    const float4 passed = float4(clamp01(fmul(stretch, fsub(through.x, cutoff))),
                                 clamp01(fmul(stretch, fsub(through.y, cutoff))),
                                 clamp01(fmul(stretch, fsub(through.z, cutoff))),
                                 select(0.0f < ground_hit, 1.0f, 0.0f));

    const float exposure = buffer_float(exposure_buffer, 12u);
    const float3 exposed = float3(mul_legacy_flat(exposure, light.x), mul_legacy_flat(exposure, light.y),
                                  mul_legacy_flat(exposure, light.z));
    const uint3 at_texel = uint3(cell, face);
    if ((asuint(row(sky, 0x960u).w) & 32u) == 0u)
    {
        const RWTexture2DArray<float4> light_target = ResourceDescriptorHeap[texture_slot(table1, 0x80u)];
        light_target[at_texel] = float4(exposed, 0.0f);
    }
    else
    {
        // Shared exponent, 9 bits a colour: the words go into the target as they are.
        const float3 held = float3(clamp_lit(exposed.x, 0.0f, 65408.0f), clamp_lit(exposed.y, 0.0f, 65408.0f),
                                   clamp_lit(exposed.z, 0.0f, 65408.0f));
        const float largest = hmax(hmax(hmax(1.52587891e-05f, held.x), held.y), held.z);
        const uint exponent = (125845504u + asuint(largest)) & 0x7f800000u;
        const float bias = asfloat(exponent);
        const uint packed = ((asuint(fadd(bias, held.z)) << 18u) | ((exponent << 4u) + 0x10000000u))
                          | (asuint(fadd(bias, held.y)) << 9u) | (asuint(fadd(bias, held.x)) & 511u);
        const float word = asfloat(packed);
        const RWTexture2DArray<float4> packed_target = ResourceDescriptorHeap[texture_slot(table1, 0x60u)];
        packed_target[at_texel] = float4(word, 0.0f, word, word);
    }
    const RWTexture2DArray<float4> through_target = ResourceDescriptorHeap[texture_slot(table1, 0xa0u)];
    through_target[at_texel] = passed;
}
