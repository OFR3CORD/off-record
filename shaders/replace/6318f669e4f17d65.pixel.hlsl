// 6318f669e4f17d65, pixel: PS_CompositeNMB, the frame's last full-screen pass (drawn with
// vertex 7affbd5bbaa830f3, once a frame, at the output's size).
//
// What it computes, in the console program's order (addresses are the console code's):
//  1. the scene colour under the bloom and lens layer (0x0f4-0x1ac);
//  2. a colour balance that varies over the screen: three colours down the screen and three
//     across it, each row of a small table scaled and offset, blended by the pixel's
//     place (0x1b4-0x450);
//  3. a fade to a full-screen overlay, shaped by an oval (0x454-0x554);
//  4. the frame's exposure (0x558) and the pixel's "key" for the night tint (0x574-0x598);
//  5. a tint shaped by the same oval (0x920-0x9f8);
//  6. one of two tone maps. With lookup tables (0xa08-0x1170): local exposure from a
//     luminance volume, film grain, an optional power curve and shoulder ramp, the tone
//     table, up to two graded tables blended in by depth and by the interface's
//     brightness, the output table. Without (0x5a0-0x91c, 0x1174-0x1238): exposure
//     adapted from the scene's and the pixel's brightness, a rational curve from a buffer;
//  7. a second oval vignette toward a colour (0x1240-0x139c);
//  8. the output's transfer curve when no table made it (0x13a8-0x1424);
//  9. the night tint (0x1428-0x14f4), a dirt layer (0x14fc-0x1598), and dither from a
//     noise array (0x15a0-0x166c). Alpha is the luminance.
//
// The arithmetic is the console's, operation for operation, in the forms the translation
// gives them (console_float.hlsli), so the bits are the translation's. Where this file does
// less than the translation:
//  - the console reads values that are the same for every pixel through the first lane of
//    its wave (13 times in the colour balance and the exposure weights); here each pixel
//    computes its own, which is that value;
//  - the oval of steps 3 and 5 is one function of the pixel's place and constants; the console
//    computes it once in each step, here it is computed once when both steps run;
//  - the exposure adapted from the scene (two more samples and a curve table read twice) is
//    used only by the tone map without tables; the console computes it before it chooses,
//    here it is computed only on that path;
//  - `max(x, x)` before a clamp to 0..1 is the clamp alone (a NaN gives 0 either way).
//
// Measured 2026-12-23 (RTX 4080 SUPER, 2560 x 1440):
// the same bits as the translation on 32 scenes. Its plain form reads its constants through the lists and the
// heap, and that interface alone takes this pass from 0.26 ms to 0.73-0.82 ms (this file: 0.60-0.68). Its direct
// form (LARP_DIRECT_CONSTANTS, `table_constants.hlsli`), with the three constant views on the root views the
// translation reads them by, draws in 0.20-0.23 ms where the translation takes 0.26: that is the form the host
// uses; the plain one only where a pipeline's root signature has no room.
//
// Interface (the translation's with lists): user data b0 space0, 12 dwords (8: the frame's
// table, 9: the pass's table, 10: the host's zero); t252, t253 space1; samplers s0 to s2.
// Signature: SV_Position (0), TEXCOORD0 xyzw (1), TEXCOORD1 x (2); SV_Target0.

#include "view_heap_layout.hlsli"
#include "title_tables.hlsli"
#include "console_float_pixel.hlsli"
#include "table_constants.hlsli"

cbuffer UserData : register(b0, space0) { uint4 user_data[3]; };

SamplerState depth_sampler : register(s0, space0);  // the depth's (words 0x92, 0xc00000, 0x14000000)
SamplerState linear_sampler : register(s1, space0); // 0x92, 0xc00000, 0x14500000
SamplerState layer_sampler : register(s2, space0);  // 0x92, 0xc00000, 0x18500000

// The console code's literals, bit for bit.
static const float LUMA_R = asfloat(0x3e59999au), LUMA_G = asfloat(0x3f372474u), LUMA_B = asfloat(0x3d93a92au); // 0.2125, 0.7154, 0.0721
static const float KEY_GREY = asfloat(0x3d23d70au);            // 0.04
static const float TINY = asfloat(0x358637bdu);                // 1e-6
static const float TINIER = asfloat(0x322bcc77u);              // 1e-8
static const float OVAL_FAR = asfloat(0x3f7f8034u);            // 0.998
static const float LN_2 = asfloat(0x3f317218u);
static const float SLICE_SCALE = asfloat(0x3f780000u), SLICE_OFFSET = asfloat(0x3c800000u);   // 31/32, 1/64
static const float LOCAL_PIVOT = asfloat(0x401e54e3u);         // 2.474 stops
static const float TONE_IN_OFFSET = asfloat(0x3b4b7e21u), TONE_IN_SCALE = asfloat(0x3d8dda53u), TONE_IN_BIAS = asfloat(0x3f179ac4u);
static const float TABLE_SCALE = asfloat(0x3f783e10u), TABLE_OFFSET = asfloat(0x3c783e10u);   // 32/33, 1/66
static const float INTERFACE_R = asfloat(0x3e59b3d0u), INTERFACE_G = asfloat(0x3f371759u), INTERFACE_B = asfloat(0x3d93dd98u);
static const float LOOK_MID = asfloat(0xbed6358du), LOOK_STOPS = asfloat(0x41600000u);        // -0.418, 14
static const float GREY = asfloat(0x3e3851ecu), OUT_FLOOR = asfloat(0x33d6bf95u);             // 0.18, 1e-7
static const float OUT_SCALE = asfloat(0x3d924925u), OUT_BIAS = asfloat(0x3f18579au);         // 1/14, 0.595
static const float SRGB_KNEE = asfloat(0x3b4d2e1cu);           // 0.0031308
static const float3 TO_X = float3(asfloat(0x3f03d07du), asfloat(0x3ea617c2u), asfloat(0x3e248e8au));
static const float3 TO_Y = float3(asfloat(0x3e87e282u), asfloat(0x3f2b9f56u), asfloat(0x3d837b4au));
static const float3 TO_Z = float3(asfloat(0x3ccb295fu), asfloat(0x3dff9724u), asfloat(0x3f59b3d0u));
static const float X_FLOOR = asfloat(0x3c23d70au), ROD_SCALE = asfloat(0x3faa3d71u), ROD_BIAS = asfloat(0xbfd70a3du); // 0.01, 1.33, -1.68

// Byte offsets of the views in the frame's table and in the pass's.
static const uint FRAME_EXPOSURE = 0x80u;   // buffer: dword 0, the frame's exposure
static const uint FRAME_CONSTANTS = 0xc0u;  // buffer: 0x5f0 the frame's number
static const uint FRAME_NOISE = 0x2a0u;     // 64 x 64 x 32 noise array
static const uint PASS_ADAPTATION = 0x00u;  // typed buffer: element 0 .xy, the two exposure weights
static const uint PASS_TONE_CURVE = 0x20u;  // typed buffer: elements 0 and 1, the rational curve
static const uint PASS_GRADES = 0x60u;      // buffer: the graded tables' count and depth ranges
static const uint PASS_BALANCE = 0x80u;     // texture: texels 2, 3 (balance rows) and 4 (luminance range)
static const uint PASS_VIGNETTE_RAMP = 0xa0u;
static const uint PASS_GRADE_FAR = 0xc0u;
static const uint PASS_SCENE_BRIGHTNESS = 0x100u;
static const uint PASS_BLOOM = 0x140u;
static const uint PASS_ADAPT_CURVE = 0x1c0u;
static const uint PASS_TONE_TABLE = 0x240u;
static const uint PASS_SHOULDER_RAMP = 0x2c0u;
static const uint PASS_GRADE_NEAR = 0x300u;
static const uint PASS_LOCAL_AVERAGE = 0x3a0u;
static const uint PASS_OUTPUT_TABLE = 0x3e0u;
static const uint PASS_DEPTH = 0x400u;
static const uint PASS_DIRT = 0x420u;
static const uint PASS_INTERFACE = 0x460u;
static const uint PASS_OVERLAY = 0x480u;
static const uint PASS_LUMINANCE_VOLUME = 0x4a0u;
static const uint PASS_SCENE = 0x4c0u;
static const uint PASS_GRAIN = 0x4e0u;
static const uint PASS_OUTPUT_CONSTANTS = 0x500u;
static const uint PASS_NOISE_CONSTANTS = 0x520u;
static const uint PASS_CONSTANTS = 0x540u;

static uint frame_table;
static uint pass_table;
static TitleBytes pass_constants;

Texture2D<float4> pass_texture(uint at)
{
    Texture2D<float4> t = ResourceDescriptorHeap[table_slot(pass_table, at)];
    return t;
}
Texture3D<float4> pass_volume(uint at)
{
    Texture3D<float4> t = ResourceDescriptorHeap[table_slot(pass_table, at)];
    return t;
}
Texture1D<float4> pass_ramp(uint at)
{
    Texture1D<float4> t = ResourceDescriptorHeap[table_slot(pass_table, at)];
    return t;
}

// The pass's three constant views (the pass's table is root parameter 1; an entry is 32 bytes of it), on
// root SRVs of their own in the direct form, as the translation reads them.
LARP_DIRECT_VIEW(128, 1, 42, 1360); // table + 0x540: the pass's constants (rows to 0x550)
LARP_DIRECT_VIEW(129, 1, 40, 64);   // table + 0x500: the output's
LARP_DIRECT_VIEW(130, 1, 41, 80);   // table + 0x520: the noise's
#ifdef LARP_DIRECT_CONSTANTS
uint4 pass_u4(uint at) { return larp_direct_128.Load4(at); }
uint4 output_u4(uint at) { return larp_direct_129.Load4(at); }
uint4 noise_u4(uint at) { return larp_direct_130.Load4(at); }
#else
uint4 pass_u4(uint at) { return title_load4(pass_constants, at); }
uint4 output_u4(uint at) { return title_load4(table_constants(pass_table, PASS_OUTPUT_CONSTANTS), at); }
uint4 noise_u4(uint at) { return title_load4(table_constants(pass_table, PASS_NOISE_CONSTANTS), at); }
#endif
// The pass's constants at byte `at`: a float, four floats, a dword.
float pass_f(uint at) { return asfloat(pass_u4(at).x); }
float4 pass_f4(uint at) { return asfloat(pass_u4(at)); }
uint pass_u(uint at) { return pass_u4(at).x; }

// Rec. 709 luminance as the console sums it: green first.
float luminance(float3 c)
{
    return mad(LUMA_B, c.b, mad(LUMA_R, c.r, mul0k(c.g, LUMA_G)));
}

// One direction of the colour balance: three colours along `t` (0 at the first, 1 at the
// last), each a table texel's channel scaled and offset and held above `floor`; the middle one
// pulled toward the mean of the outer two by `middle_pull`; then two blends whose weights
// are ramps of `t`, and a blend of those two by `t`.
struct BalanceAxis
{
    float3 first_offset;
    float first_scale;
    float3 middle_offset;
    float middle_scale;
    float3 last_offset;
    float last_scale;
    float middle_pull;
    float low_bias;      // weight of the middle colour over the first: saturate(low_bias + saturate(low_rate * t))
    float low_rate;
    float high_start;    // weight of the last over the middle: saturate(saturate(high_rate * saturate(t - high_start)) - high_bias)
    float high_rate;
    float high_bias;
};
float3 balance(BalanceAxis a, float3 texel, float t, float floor)
{
    float3 first = max(floor, mad(a.first_scale, texel.r, a.first_offset));
    float3 middle = max(floor, mad(a.middle_scale, texel.g, a.middle_offset));
    float3 last = max(floor, mad(a.last_scale, texel.b, a.last_offset));
    middle = mad(a.middle_pull, mad(last + first, 0.5f, -middle), middle);
    float low_weight = saturate(a.low_bias + saturate(a.low_rate * t));
    float high_weight = saturate(saturate(a.high_rate * saturate(t - a.high_start)) - a.high_bias);
    float3 low = mad(middle - first, low_weight, first);
    float3 high = mad(last - middle, high_weight, middle);
    return mad(high - low, t, low);
}

// The oval of steps 3 and 5: 0 inside, rising to about 1 outside, from the constants at
// 0x250 (centre and scales) and 0x270 (a 2 x 2 matrix, the inner radius and the falloff).
float oval(float2 uv)
{
    float4 centre_scale = pass_f4(0x250u);
    float4 matrix = pass_f4(0x270u);
    float inner = pass_f(0x280u);
    float falloff = pass_f(0x28cu);
    float2 d = uv - centre_scale.xy;
    float across = mul0(centre_scale.z, mad(matrix.y, d.y, mul0(matrix.x, d.x)));
    float down = mul0(centre_scale.w, mad(matrix.w, d.y, mul0(matrix.z, d.x)));
    float m = max(0.0f, mul0(falloff, mad(across, across, mad(down, down, -inner))));
    float near = 1.0f - exp2(-10.0f * m);
    float far = OVAL_FAR + select(0.0f < (-1.0f + m), exp2(10.0f * (-2.0f + m)), 0.0f);
    return select(1.0f > m, near, far);
}

// The second vignette's oval (0x1270-0x12b4): the same form from the constants at 0x210 and
// 0x230, clamped to 0..1 for its ramp.
float vignette_place(float2 uv)
{
    float4 centre_scale = pass_f4(0x210u);
    float4 matrix = pass_f4(0x230u);
    float inner = pass_f(0x240u);
    float falloff = pass_f(0x24cu);
    float2 d = uv - centre_scale.xy;
    float across = mul0(centre_scale.z, mad(matrix.y, d.y, mul0(matrix.x, d.x)));
    float down = mul0(centre_scale.w, mad(matrix.w, d.y, mul0(matrix.z, d.x)));
    return saturate(mad(across, across, mad(down, down, -inner)) * falloff);
}

// The tone map without tables: the exposure, in stops, a brightness asks for.
float stops_for(float brightness, bool metered)
{
    if (metered)
    {
        return log2(mul0(pass_f(0x400u), 1.0f / max(TINY, brightness)));
    }
    float4 k = pass_f4(0x384u);
    float slope = pass_f(0x390u);
    float log_term = mul0k(log2(k.z + brightness), LN_2);
    return mad(k.x, log_term, k.y + mad(slope, brightness, -10.0f));
}
// ... corrected by the adaptation curve (a table over a range of stops, or one constant).
float adapted_stops(float stops)
{
    float4 range = pass_f4(0x3f0u);
    float correction;
    if (pass_u(0x40cu) != 0u)
    {
        correction = pass_f(0x408u);
    }
    else
    {
        float t = mul0(med3(stops, range.x, range.y) - range.x, 1.0f / (range.y - range.x));
        correction = med3(pass_ramp(PASS_ADAPT_CURVE).SampleLevel(linear_sampler, t, 0.0f).x, range.z, range.w);
    }
    return mad(pass_f(0x404u), correction, stops);
}
// ... and held in the allowed range, pushed away from zero, shifted.
float shaped_stops(float stops)
{
    float4 k = pass_f4(0x420u);
    float held = med3(stops, k.x, k.y);
    float pushed = mad(mul0(k.w, abs(held)), sign_or_zero(held), held);
    return med3(k.z + pushed, k.x, k.y);
}

// The shoulder and toe of the table path (0xcb8-0xe70): a line below `range.x`, a line above
// `range.y`, the ramp between.
float shoulder(float c, float4 range, float2 ramp_scale_offset, float2 slopes)
{
    bool below = range.x > c;
    bool above = range.y < c;
    if (or(below, above))
    {
        if (below)
        {
            return mad(slopes.x, c - range.x, range.z);
        }
        return mad(slopes.y, c - range.y, range.w);
    }
    return pass_ramp(PASS_SHOULDER_RAMP).SampleLevel(linear_sampler, mad(ramp_scale_offset.x, c, ramp_scale_offset.y), 0.0f).x;
}

float4 main(noperspective float4 position : SV_Position, float4 texcoord0 : TEXCOORD0, float texcoord1 : TEXCOORD1) : SV_Target0
{
    // The tables' user-data dwords, read at a row the driver cannot name (USER_ZERO).
    uint4 tables = user_data[2u + user_data[2].z];
    frame_table = tables.x;
    pass_table = tables.y;
    pass_constants = table_constants(pass_table, PASS_CONSTANTS);

    float2 uv = texcoord0.xy;
    float vertex_scale = texcoord0.z;
    bool with_tables = pass_u(0x514u) != 0u;
    bool with_shoulder = with_tables && pass_u(0x500u) != 0u;
    bool metered = pass_u(0x410u) != 0u;

    // 1. The scene under the bloom layer; the depth, as a distance.
    float depth = pass_texture(PASS_DEPTH).SampleLevel(depth_sampler, uv, 0.0f).x;
    float2 depth_k = pass_f4(0x00u).zw;
    float distance = mul0(depth_k.x, 1.0f / ((depth_k.y + 1.0f) - depth));
    float3 scene = pass_texture(PASS_SCENE).Sample(linear_sampler, uv).rgb;
    float4 bloom = pass_texture(PASS_BLOOM).SampleLevel(layer_sampler, uv, 0.0f);
    float3 color = mad(1.0f - bloom.a, scene, bloom.rgb);

    // 2. The colour balance down and across the screen.
    float4 k290 = pass_f4(0x290u), k2a0 = pass_f4(0x2a0u), k2b0 = pass_f4(0x2b0u), k2c0 = pass_f4(0x2c0u);
    float4 k2d0 = pass_f4(0x2d0u), k2e0 = pass_f4(0x2e0u), k2f0 = pass_f4(0x2f0u), k300 = pass_f4(0x300u);
    float4 k310 = pass_f4(0x310u);
    float balance_floor = pass_f(0x320u);
    BalanceAxis down;
    down.first_offset = k290.xyz;
    down.first_scale = k2c0.z;
    down.middle_offset = k2a0.xyz;
    down.middle_scale = k2c0.w;
    down.last_offset = k2b0.xyz;
    down.last_scale = k2d0.x;
    down.middle_pull = k310.z;
    down.low_bias = k290.w;
    down.low_rate = k2c0.y;
    down.high_start = k2a0.w;
    down.high_rate = k2c0.x;
    down.high_bias = k2b0.w;
    BalanceAxis across;
    across.first_offset = k2d0.yzw;
    across.first_scale = k300.w;
    across.middle_offset = k2e0.yzw;
    across.middle_scale = k310.x;
    across.last_offset = k2f0.yzw;
    across.last_scale = k310.y;
    across.middle_pull = k310.w;
    across.low_bias = k2e0.x;
    across.low_rate = k300.z;
    across.high_start = k2f0.x;
    across.high_rate = k300.y;
    across.high_bias = k300.x;
    Texture2D<float4> balance_table = pass_texture(PASS_BALANCE);
    float3 balance_down = balance(down, balance_table.Load(int3(2, 0, 0)).rgb, uv.y, balance_floor);
    float3 balance_across = balance(across, balance_table.Load(int3(3, 0, 0)).rgb, uv.x, balance_floor);
    color = mul0(mul0(balance_down, color), balance_across);

    // 3. The fade to the overlay. (The oval is step 5's too.)
    float overlay_bias = pass_f(0x50u);
    float tint_amount = pass_f(0x26cu);
    bool fades = asuint(overlay_bias) != 0u;
    bool tints = asuint(tint_amount) != 0u;
    float oval_tint = 0.0f;
    if (tints)
    {
        oval_tint = mul0(tint_amount, oval(uv));
    }
    if (fades)
    {
        float fade = saturate(mad(saturate(oval_tint), pass_f(0x54u), overlay_bias));
        float3 overlay = pass_texture(PASS_OVERLAY).Sample(linear_sampler, uv).rgb;
        color = mad(overlay - color, fade, color);
    }

    // 4. The frame's exposure; the key for the night tint.
    TitleBytes exposure_buffer = table_buffer(frame_table, FRAME_EXPOSURE);
    float exposure = asfloat(title_load(exposure_buffer, 0u));
    float3 exposed = mul0(exposure, color);
    float brightness = luminance(exposed);
    float key = mul0k(1.0f / (KEY_GREY + brightness), KEY_GREY);

    // 5. The tint.
    float3 tinted = exposed;
    if (tints)
    {
        float3 tint = pass_f4(0x260u).rgb;
        tinted = mad(mad(tint, exposed, -exposed), oval_tint, exposed);
    }

    // 6. The tone map.
    float3 toned;
    if (with_tables)
    {
        // Local exposure: where the pixel's brightness lies in the frame's range picks a slice of
        // the luminance volume; the pixel is pulled toward that neighbourhood's brightness.
        float local = 1.0f;
        float log_vertex_scale = log2(vertex_scale);
        if (pass_u(0x3c0u) != 0u)
        {
            float2 range = balance_table.Load(int3(4, 0, 0)).gb;
            float4 k = pass_f4(0x3c4u);
            float amount = pass_f(0x3d0u);
            float log_pixel = log2(TINIER + brightness);
            float log_low = log2(TINIER + range.x);
            float log_high = log2(TINIER + range.y);
            float span = max(TINIER, log_high - log_low);
            float slice = mad(mul0k(log_pixel - log_low, SLICE_SCALE), 1.0f / span, SLICE_OFFSET);
            float log_scene = log_vertex_scale + log_pixel;
            float2 volume = pass_volume(PASS_LUMINANCE_VOLUME).Sample(linear_sampler, float3(uv, slice)).rg;
            float average = pass_texture(PASS_LOCAL_AVERAGE).Sample(linear_sampler, uv).x;
            float neighbourhood = select(0.001f > volume.g, average, mul0(volume.r, 1.0f / volume.g));
            float target = mad(amount, average - neighbourhood, neighbourhood + log_vertex_scale);
            float lift = LOCAL_PIVOT + target;
            float detail = mad(k.z, log_scene - target, -LOCAL_PIVOT - log_scene);
            local = exp2(mad(select(0.0f < lift, k.y, k.x), lift, detail));
        }

        // Film grain: a sample of the grain layer at a place jittered by the frame's noise.
        TitleBytes frame_constants = table_buffer(frame_table, FRAME_CONSTANTS);
        uint layer = title_load(frame_constants, 0x5f0u) & 31u;
        int2 cell = int2(int(position.x), int(position.y)) & 63;
        float4 grain_k = pass_f4(0x40u);
        float2 jitter = asfloat(noise_u4(0x40u)).xy;
        Texture2DArray<float4> noise = ResourceDescriptorHeap[table_slot(frame_table, FRAME_NOISE)];
        float noise_x = mad(noise.Load(int4(cell.x, cell.y, layer, 0)).x, 2.0f, -1.0f);
        float noise_y = mad(noise.Load(int4(cell.y, cell.x, layer, 0)).x, 2.0f, -1.0f);
        float2 grain_uv = float2(mad(mul0(jitter.x, grain_k.y), noise_x, uv.x), mad(mul0(jitter.y, grain_k.y), noise_y, uv.y));
        float3 grain = mul0(exposure, pass_texture(PASS_GRAIN).Sample(layer_sampler, grain_uv).rgb);
        float3 graded = max(0.0f, mul0(mad(grain_k.x, grain, mul0(local, tinted)), vertex_scale));

        // The power curve.
        float4 k520 = pass_f4(0x520u);
        if (asuint(k520.y) != 0u)
        {
            float2 power = float2(pass_f(0x51cu), k520.x);
            float inverse = 1.0f / power.y;
            graded = mul0(power.y, exp2(mul0(power.x, log2(mul0(graded, inverse)))));
        }
        // The shoulder and toe.
        if (with_shoulder)
        {
            float4 range = pass_f4(0x530u);
            float2 ramp_k = pass_f4(0x504u).xy;
            float2 slopes = pass_f4(0x540u).xy;
            graded.r = shoulder(graded.r, range, ramp_k, slopes);
            graded.g = shoulder(graded.g, range, ramp_k, slopes);
            graded.b = shoulder(graded.b, range, ramp_k, slopes);
        }
        // The tone table, read by the logarithm.
        float3 table_at = mad(TONE_IN_SCALE, log2(TONE_IN_OFFSET + graded), TONE_IN_BIAS);
        float3 look = pass_volume(PASS_TONE_TABLE).SampleLevel(linear_sampler, table_at, 0.0f).rgb;
        // The graded tables: one blended in by depth, one more by depth and by how bright the
        // interface layer is.
        TitleBytes grades = table_buffer(pass_table, PASS_GRADES);
        if (int(title_load(grades, 0u)) >= 1)
        {
            float4 near_k = asfloat(title_load4(grades, 0x10u));
            float4 far_k = asfloat(title_load4(grades, 0x20u));
            float2 far_k2 = asfloat(title_load4(grades, 0x30u)).xy;
            float3 near_look = pass_volume(PASS_GRADE_NEAR).SampleLevel(linear_sampler, mad(TABLE_SCALE, look, TABLE_OFFSET), 0.0f).rgb;
            float3 interface_layer = pass_texture(PASS_INTERFACE).Sample(linear_sampler, uv).rgb;
            float near_rise = saturate((distance - near_k.x) * near_k.y);
            float near_fall = saturate(mul0(-near_k.w, distance - near_k.z) + 1.0f);
            float near_weight = saturate(select(near_k.z > distance, near_rise, near_fall) + far_k.x);
            float far_rise = saturate((distance - far_k.y) * far_k.z);
            look = mad(near_look - look, near_weight, look);
            float far_fall = saturate(mul0(-far_k2.x, distance - far_k.w) + 1.0f);
            float3 far_look = pass_volume(PASS_GRADE_FAR).SampleLevel(linear_sampler, mad(TABLE_SCALE, look, TABLE_OFFSET), 0.0f).rgb;
            float far_weight = saturate(select(far_k.w > distance, far_rise, far_fall) + far_k2.y);
            float interface_brightness = mad(INTERFACE_B, interface_layer.b, mad(INTERFACE_R, interface_layer.r, mul0k(interface_layer.g, INTERFACE_G)));
            look = mad(mul0(far_look - look, far_weight), interface_brightness, look);
        }
        // The output table, read by the logarithm of the look's exponential.
        float size = k520.z;
        float inverse_size = 1.0f / size;
        float scale = mul0(size + -1.0f, inverse_size);
        float half_texel = mul0k(inverse_size, 0.5f);
        float3 linear_look = exp2(float3(mul0k(LOOK_MID + look.r, LOOK_STOPS), mul0k(LOOK_MID + look.g, LOOK_STOPS), mul0k(LOOK_MID + look.b, LOOK_STOPS)));
        float3 out_at = mad(OUT_SCALE, log2(mad(GREY, linear_look, OUT_FLOOR)), OUT_BIAS);
        toned = pass_volume(PASS_OUTPUT_TABLE).SampleLevel(linear_sampler, mad(scale, out_at, half_texel), 0.0f).rgb;
    }
    else
    {
        // The exposure: the vertex's, moved toward what the scene's brightness asks for and then
        // toward what the pixel's asks for, by the two weights.
        float exposure_scale = vertex_scale;
        float2 weights;
        if (metered)
        {
            Buffer<float4> adaptation = ResourceDescriptorHeap[table_slot(pass_table, PASS_ADAPTATION)];
            weights = adaptation.Load(0).xy;
        }
        else
        {
            weights = pass_f4(0x3e8u).xy;
        }
        weights = saturate(weights);
        if ((asuint(weights.x) | asuint(weights.y)) != 0u)
        {
            float3 scene_light = mul0(exposure, pass_texture(PASS_SCENE_BRIGHTNESS).Sample(linear_sampler, uv).rgb);
            float2 limits = pass_f4(0x434u).xy;
            float scene_stops = stops_for(med3(luminance(scene_light), limits.x, limits.y), metered);
            float pixel_stops = stops_for(brightness, metered);
            if (metered)
            {
                scene_stops = adapted_stops(scene_stops);
                pixel_stops = adapted_stops(pixel_stops);
            }
            float stops = texcoord1;
            stops = mad(weights.x, shaped_stops(scene_stops) - stops, stops);
            stops = mad(weights.y, shaped_stops(pixel_stops) - stops, stops);
            exposure_scale = exp2(stops);
        }
        // The curve: ((c A + C.x) c + C.y) / ((c A + B) c + C.z) - C.w, scaled.
        Buffer<float4> curve = ResourceDescriptorHeap[table_slot(pass_table, PASS_TONE_CURVE)];
        float3 abw = curve.Load(0).xyz;
        float4 c1 = curve.Load(1);
        float3 c = max(0.0f, mul0(tinted, exposure_scale));
        float3 denominator = mad(mad(c, abw.x, abw.y), c, c1.z);
        float3 numerator = mad(mad(c, abw.x, c1.x), c, c1.y);
        toned = saturate(mad(numerator, 1.0f / denominator, -c1.w) * abw.z);
    }

    // 7. The second vignette, toward a colour.
    float4 vignette = pass_f4(0x220u);
    if (asuint(vignette.a) != 0u)
    {
        float knee = pass_f(0x248u);
        float amount = mul0(vignette.a, pass_ramp(PASS_VIGNETTE_RAMP).Sample(linear_sampler, vignette_place(uv)).a);
        if (!(knee <= 1.0f))
        {
            toned = mul0(toned, 1.0f / (knee + toned));
        }
        float3 held = float3(med3k(vignette.r, 0.0f, 0.5f), med3k(vignette.g, 0.0f, 0.5f), med3k(vignette.b, 0.0f, 0.5f));
        float3 toward = select(knee > 1.0f, held, vignette.rgb);
        toned = mad(toward - toned, amount, toned);
        if (knee > 1.0f)
        {
            toned = mul0(mul0(knee, toned), 1.0f / max(TINY, 1.0f - toned));
        }
    }

    // 8. The output's transfer curve.
    if (!with_tables)
    {
        float linear_slope = asfloat(output_u4(0x20u)).w;
        float4 k = asfloat(output_u4(0x30u));
        float3 curved = mad(exp2(mul0(k.x, log2(toned))), k.y, -k.z);
        toned = select(SRGB_KNEE > toned, mul0(linear_slope, toned), curved);
    }

    // 9. The night tint: dim pixels move toward their rod response in a tint's colour.
    float4 night = pass_f4(0x450u);
    float4 night_k = pass_f4(0x460u);
    float4 dirt = pass_f4(0x480u);
    float x = mad(TO_X.b, toned.b, mad(TO_X.g, toned.g, mul0k(toned.r, TO_X.r)));
    float y = mad(TO_Y.b, toned.b, mad(TO_Y.g, toned.g, mul0k(toned.r, TO_Y.r)));
    float z = mad(TO_Z.b, toned.b, mad(TO_Z.g, toned.g, mul0k(toned.r, TO_Z.r)));
    x = max(X_FLOOR, x);
    y = max(0.0f, y);
    z = max(0.0f, z);
    float rods = mul0(night.w, mul0(mad(mad(z + y, 1.0f / x, 1.0f), ROD_SCALE, ROD_BIAS), y));
    float night_weight = saturate(mad(key, night_k.x, night_k.y));
    toned = mad(mad(rods, night.rgb, -toned), night_weight, toned);
    // The dirt layer, scaled about the centre.
    if (asuint(dirt.w) != 0u)
    {
        float4 frame_k = pass_f4(0x490u);
        float width = 1.0f / mad(frame_k.y - frame_k.x, uv.x, frame_k.x);
        float height = 1.0f / mad(frame_k.z - frame_k.w, uv.y, frame_k.w);
        float2 dirt_uv = float2(mad(mul0(dirt.z, -0.5f + uv.x), height, 0.5f - dirt.x), mad(mul0(dirt.z, -0.5f + uv.y), width, 0.5f - dirt.y));
        float3 layer_color = pass_texture(PASS_DIRT).Sample(linear_sampler, dirt_uv).rgb;
        toned = mad(dirt.w, layer_color - toned, toned);
    }

    // Dither, and the luminance for alpha.
    TitleBytes frame_constants2 = table_buffer(frame_table, FRAME_CONSTANTS);
    uint layer2 = title_load(frame_constants2, 0x5f0u) & 31u;
    uint2 cell2 = uint2(uint(position.x), uint(position.y)) & 63u;
    Texture2DArray<float4> noise2 = ResourceDescriptorHeap[table_slot(frame_table, FRAME_NOISE)];
    bool clamped = output_u4(0x00u).w == 0u;
    float3 dither_k = pass_f4(0x180u).rgb;
    float alpha = luminance(toned);
    float dither = mad(noise2.Load(int4(cell2.x, cell2.y, layer2, 0)).x, 2.0f, -1.0f);
    if (!clamped)
    {
        // A triangular distribution from the uniform one.
        dither = mul0(1.0f - sqrt(1.0f - abs(dither)), sign_or_zero(dither));
    }
    toned = mad(dither_k, dither, toned);
    if (clamped)
    {
        toned = saturate(toned);
        alpha = saturate(alpha);
    }
#ifdef COMPOSITE_FAST_MATH
    // For measurement only: without `precise` dxc marks the arithmetic fast, and the bits are no longer the translation's.
    float4 result = float4(toned, alpha);
#else
    precise float4 result = float4(toned, alpha);
#endif
    return result;
}
