// 117143a278e9a631, compute: CS_ScreenSpaceBentConesCheckerboard. How far the sky is open over each pixel, and to which side: a
// cone's direction with its width as the length, made from the depth picture alone, for the light of the surroundings.
//
// Written from the translation and the console listing. A group is 8 threads by 8, a thread two pixels beside each other: one of
// them (the two halves of a checkerboard) gets its own cone, the other one is made from its neighbours. A thread:
//   - lays two planes through the line of sight, at an angle and with steps out of a table of noise, takes two depths to
//     each side of each plane and has the highest horizon on each side (a far one counts less);
//   - integrates the light between a plane's two horizons: a direction and a width, turned back into the world;
//   - makes the other pixel's cone from the four threads around that lie at the same depth;
//   - holds the history: where the pixel was in the last frame, if its depth was the same, how far the count of occluders of that
//     time lies outside the range of the new cones around. A tile of 8 x 8 pixels gets the average.
//
// What it does differently: the threads are laid out so that a tile of the average is one wave: the average is a wave
// operation. The translation adds it up in group memory with two barriers more, and a third one lies before its
// first writes: 4 barriers, here 1. All eight depths of the horizons are asked for at once (the translation asks for one,
// uses it and goes on), and so are the pixel's normal, noise, motion and its neighbour's depth. Products of finite numbers leave out the
// console's rule for a zero (it changes a zero's sign there and nothing else), and an angle that cannot leave a part of the circle
// leaves out the steps for the rest of it.
//
// Compared on three recorded moments (whole constants) and on six more with shaken constants: every texel of both targets is the
// translation's, in both forms.
// Outside the game, RTX 4080 SUPER, ms a dispatch: the translation 0.077 to 0.084, direct 0.053 to 0.057, plain 0.059 to 0.064.
//
// The threads of a wave have to be 32 in a row (crates/larp-gpu/src/waverows.rs, NATIVES_ON_ROWS: refused on a card where they are not).
//
// Interface (the translation's): user data b0 space0 (dword 4 table 0, 5 table 1); t252, t253 space1; two samplers.
#include "view_heap_layout.hlsli"
#include "table_constants.hlsli"

// The constant views the translation reads through root views of their own: register, the table's root parameter, the
// entry, the end of the bytes read.
LARP_DIRECT_VIEW(128, 1, 9, 272);       // table 1 +0x120: the pass's
LARP_DIRECT_VIEW(129, 1, 8, 176);       // table 1 +0x100: the camera's
LARP_DIRECT_VIEW(130, 0, 123, 2528);    // table 0 +0xf60: the frame's

#include "table_views.hlsli"
#include "console_float.hlsli"
#include "view_bytes.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };

SamplerState depth_sampler : register(s0, space0);
SamplerState history_sampler : register(s1, space0);

#define lmul mul_legacy_flat
#define lmulk mul_legacy_k

static const float HALF_PI = asfloat(0x3fc90fdbu);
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
// The console's quick 1 / sqrt(x), on the number's bits.
float quick_rsq(float x) { return asfloat(0x5f3759dfu - uint(asint(x) >> 1)); }
float3 row3(Bytes b, uint offset) { return c4(b, offset).xyz; }
float dot3_(float3 a, float3 b) { return fmad(a.z, b.z, fmad(a.y, b.y, fmul(a.x, b.x))); }

// v_sin_f32 and v_cos_f32 take turns and count from the nearest whole one; the quarter turn's cosine and the half turn's sine are
// 0. Where an angle cannot leave a part of the circle the steps for the rest are left out: they change no bit there.
//   whole: any angle; two: less than two half turns; one: less than a half turn (its nearest whole one is 0).
float part_of_turn(float turns) { return fsub(turns, rndne_(turns)); }
float part_whole(float angle) { return part_of_turn(fmad(angle, OVER_TWO_PI, fneg(trunc_(fmul(angle, OVER_TWO_PI))))); }
float part_two(float angle) { return part_of_turn(fmul(angle, OVER_TWO_PI)); }
float part_one(float angle) { return fmul(angle, OVER_TWO_PI); }
float cos_part(float part) { precise float r = cos(fmul(part, asfloat(0x40c90fdbu))); return select(abs(part) == 0.25f, 0.0f, r); }
float sin_part(float part) { precise float r = sin(fmul(part, asfloat(0x40c90fdbu))); return select(abs(part) == 0.5f, 0.0f, r); }
float sin_part_below_half(float part) { precise float r = sin(fmul(part, asfloat(0x40c90fdbu))); return r; }

// The pixel the horizons are seen from, and the lens.
struct Eye
{
    float depth;
    float2 back;                                        // minus the pixel's place across the line of sight
    float3 view;                                        // the direction to the eye
    float reach;                                        // one over the length an occluder counts to
    float near_;                                        // the lens: depth = near / (far_plus - stored)
    float far_plus;
    float2 scale;                                       // a place of the picture to a slope
    float2 shift;
};

// A horizon's cosine by one depth of the picture: the angle's own, near by; toward `limit` (none) with the distance.
float horizon(Eye eye, float stored, float2 at, float limit)
{
    float over = rcp_(fsub(eye.far_plus, stored));
    float deep = fmul(eye.near_, over);
    float3 away = float3(fmad(fmad(eye.scale.x, at.x, fneg(eye.shift.x)), deep, eye.back.x), fmad(fmad(eye.scale.y, at.y, fneg(eye.shift.y)), deep, eye.back.y), fmad(eye.near_, over, fneg(eye.depth)));  // from the pixel to what is there
    float along = fmad(away.z, eye.view.z, fmad(away.x, eye.view.x, fmul(away.y, eye.view.y)));
    float over_length = asfloat(0x5f3759dfu - uint(int(asuint(fmad(away.z, away.z, fmad(away.x, away.x, fmul(away.y, away.y))))) >> 1u));
    float far_share = lmul(abs(away.z), eye.reach);  // (0 beside an infinity where the lens has no near plane)
    return fmad(fmad(along, fneg(over_length), limit), clamp01(fmul(far_share, far_share)), fmul(over_length, along));
}

// One plane through the line of sight: the part of the light between its two horizons.
struct Slice
{
    float3 toward;                                      // the bent direction, times its share
    float arc;                                          // how much light comes in
    float weight;                                       // how long the normal is in the plane
};

Slice slice_light(Eye eye, float3 normal, float s, float c, float2 near_plus, float2 far_plus, float2 near_minus, float2 far_minus,
                  float4 stored)
{
    // The normal without its part across the plane.
    float3 across = float3(fmul(s, eye.view.z), fmul(eye.view.z, c), fmad(c, eye.view.y, fneg(fmul(s, eye.view.x))));
    float off = fmad(normal.z, across.z, fmad(normal.x, across.x, fmul(normal.y, across.y)));
    float over_across = asfloat(0x5f3759dfu - uint(int(asuint(fmad(across.z, across.z, fmad(across.x, across.x, fmul(across.y, across.y))))) >> 1u));
    float3 flat = float3(fmad(fneg(fmul(off, across.x)), over_across, normal.x), fmad(fmul(off, across.y), over_across, fneg(normal.y)), fmad(fneg(fmul(across.z, off)), over_across, normal.z));
    // The angle between it and the line of sight, with its side.
    float tangent_z = fmad(c, eye.view.x, fmul(s, eye.view.y));
    float length2 = fmad(flat.z, flat.z, fmad(flat.x, flat.x, fmul(flat.y, flat.y)));
    float cosine = clamp01(fmul(fmad(flat.z, eye.view.z, fmad(flat.x, eye.view.x, fmul(flat.y, eye.view.y))), rsq_(length2)));
    float side_of = fmad(fneg(fmul(eye.view.z, tangent_z)), flat.z, fmad(fmad(eye.view.x, fneg(tangent_z), c), flat.x, fmul(fmad(eye.view.y, fneg(tangent_z), s), flat.y)));
    const float side = select(or(0.0f < side_of, 0.0f > side_of), asfloat(0x3f800000u | (0x80000000u & asuint(side_of))), 0.0f);
    const float size = abs(cosine);
    float root = sqrt_(fsub(1.0f, size));
    float poly = fmad(size, fmad(size, fmad(-0.0187293f, size, 0.074261f), -0.2121144f), 1.5707288f);
    const float angle = fmul(root, poly);               // up to a quarter turn: the cosine is not below 0

    // The horizons to both sides, as angles from the normal; no more than a quarter turn.
    const float limit_plus = cos_part(part_one(fmad(side, angle, 1.5707964f)));
    const float limit_minus = cos_part(part_one(fmad(side, angle, -1.5707964f)));
    const float plus_ = hmax(hmax(horizon(eye, stored.x, near_plus, limit_plus), -1.0f), horizon(eye, stored.y, far_plus, limit_plus));
    const float minus_ = hmax(hmax(horizon(eye, stored.z, near_minus, limit_minus), -1.0f), horizon(eye, stored.w, far_minus, limit_minus));
    float low_turn = hmax(-1.5707964f, fmad(fneg(fmad(-0.698131f, fmul(minus_, minus_), -0.872664f)), minus_, fmad(fneg(side), angle, -1.5707964f)));
    float high_turn = hmin(1.5707964f, fmad(fmad(-0.698131f, fmul(plus_, plus_), -0.872664f), plus_, fmad(fneg(side), angle, 1.5707964f)));
    float low_end = fmad(side, angle, low_turn);
    float high_end = fmad(side, angle, high_turn);
    float tilt = fmul(side, angle);
    const float sin_tilt = sin_part_below_half(part_one(tilt));

    // The integral of the light between them.
    const float3 low3 = float3(fmad(3.0f, low_end, fneg(tilt)), fmad(side, angle, low_end), fmad(low_end, 2.0f, fneg(tilt)));
    const float3 high3 = float3(fmad(3.0f, high_end, fneg(tilt)), fmad(side, angle, high_end), fmad(high_end, 2.0f, fneg(tilt)));
    const float3 low_part = float3(part_whole(low3.x), part_two(low3.y), part_whole(low3.z));
    const float3 high_part = float3(part_whole(high3.x), part_two(high3.y), part_whole(high3.z));
    const float up = fmul(fsub(0.0f, fmad(-3.0f, fadd(cos_part(high_part.y), cos_part(low_part.y)),
                                          fsub(fmad(8.0f, cosine, fneg(cos_part(low_part.x))), cos_part(high_part.x)))), asfloat(0x3daaaaabu));
    const float ends = fadd(sin_part_below_half(part_one(high_turn)), sin_part_below_half(part_one(low_turn)));
    const float out_ = fmul(fmad(6.0f, ends, fmad(-3.0f, fadd(sin_part(high_part.y), sin_part(low_part.y)),
                                                  fsub(fmad(16.0f, sin_tilt, fneg(sin_part(low_part.x))), sin_part(high_part.x)))), asfloat(0x3daaaaabu));
    const float length_ = sqrt_(length2);
    Slice r;
    r.toward = float3(fmul(out_, c), fmul(out_, s), up);
    r.arc = fmad(fmul(fadd(high_end, low_end), 2.0f), sin_tilt, fmad(2.0f, cosine, fsub(fneg(cos_part(low_part.z)), cos_part(high_part.z))));
    r.weight = fmad(asfloat(0x3e19999au), fsub(1.0f, length_), length_);
    return r;
}

// What the four threads around have, as far as they lie at the pixel's depth.
struct Around
{
    float3 sum;
    float width;
    float count;
    float least;
    float greatest;
};
void add_neighbour(inout Around a, float4 cone, float depth, float farthest, bool first)
{
    [branch]
    if (farthest > cone.w)
    {
        float share = clamp01(fadd(fmul(6.6666665f, fneg(fmul(abs(fsub(cone.w, depth)), rcp_(hmax(1e-05f, cone.w))))), 1.0f));
        float length2 = fmad(cone.z, cone.z, fmad(cone.y, cone.y, fmul(cone.x, cone.x)));
        const float over_length = rsq_(length2);
        const float width = sqrt_(length2);
        const float3 part = float3(fmul(share, cone.x), fmul(share, cone.y), fmul(share, cone.z));
        // (the first one is not added to anything: a cone without a width stays 0 there and is a NaN in the others)
        a.sum = first ? float3(lmul(part.x, over_length), lmul(part.y, over_length), lmul(part.z, over_length))
                      : float3(fmad(part.x, over_length, a.sum.x), fmad(part.y, over_length, a.sum.y), fmad(part.z, over_length, a.sum.z));
        a.width = first ? lmul(width, share) : fmad(width, share, a.width);
        a.count = first ? share : fadd(share, a.count);
        a.least = hmin(a.least, width);
        a.greatest = hmax(a.greatest, width);
    }
}

// Each thread's cone (its length the width) and its depth, by row and column of the group.
groupshared float4 cones[64];

[WaveSize(32)]
[numthreads(64, 1, 1)]
void main(uint3 group : SV_GroupID, uint index : SV_GroupIndex)
{
    // The first wave has the left tile of the group's two, the second one the right: 4 threads by 8, 8 x 8 pixels.
    const uint2 cell = uint2((index & 3u) + ((index >> 5u) << 2u), (index >> 2u) & 7u);
    const uint2 thread = (group.xy << 3u) + cell;
    const uint2 pixel = uint2((thread.x << 1u) | (thread.y & 1u), thread.y);
    const uint2 other = uint2(pixel.x ^ 1u, pixel.y);
    const float2 at = float2(pixel);

    const uint table0 = ud[1].x;
    const uint table1 = ud[1].y;
    const Bytes pass = CONSTANTS(128, table1, 0x120u);
    const Bytes camera = CONSTANTS(129, table1, 0x100u);
    const Bytes frame = CONSTANTS(130, table0, 0xf60u);
    const Bytes view = buffer_view(table_word(table1, 0x20u));
    float4 size = c4(pass, 16u);  // the picture's size, and one over it
    float2 lens = c2(view, 8u);
    const float far_plus = fadd(lens.y, 1.0f);
    const float4 full = c4(view, 0x44u);                // the depth picture's
    const uint2 depth_at = uint2(uint(fmul(full.x, fmul(size.z, at.x))), uint(fmul(full.y, fmul(size.w, at.y))));

    // ---- The pixel. The sky has no cone, and what another pass has left out neither.
    Texture2D<float4> depths = ResourceDescriptorHeap[table_slot(table0, 0xbc0u)];
    const float stored = abs(depths.Load(int3(depth_at, 0)).x);
    float depth = lmul(lens.x, rcp_(fsub(far_plus, stored)));
    bool left_out = stored == 0.0f;
    const uint2 halves = asuint(c4(frame, 0x9d0u)).zw;
    [branch]
    if (halves.x != 0u && halves.y != 0u && !left_out)
    {
        Texture2D<uint4> skipped = ResourceDescriptorHeap[table_slot(table0, 0x700u)];
        left_out = skipped.Load(int3(depth_at >> 4u, 0)).x != 0u;
    }

    float3 cone = 0.0f;
    float2 motion = 0.0f;
    float other_depth = 0.0f;
    Texture2D<float4> motions = ResourceDescriptorHeap[table_slot(table0, 0x820u)];
    motion = motions.Load(int3(pixel, 0)).xy;
    [branch]
    if (!left_out)
    {
        Texture2D<float4> normals = ResourceDescriptorHeap[table_slot(table1, 0x60u)];
        Buffer<float4> noises = ResourceDescriptorHeap[table_slot(table0, 0x600u)];
        const float4 packed = normals.Load(int3(pixel, 0));
        const uint slice_of_noise = asuint(c4(pass, 0x20u).z);
        const uint noise = asuint(noises[((127u & pixel.x) | (16256u & (pixel.y << 7u))) | ((slice_of_noise << 14u) & 0x1c000u)].x);
        const float2 other_at = float2(fmul(full.x, fmul(size.z, float(other.x))), fmul(full.y, fmul(size.w, at.y)));
        const float other_stored = abs(depths.Load(int3(uint2(other_at), 0)).x);
        other_depth = lmul(lens.x, rcp_(fsub(far_plus, other_stored)));

        const float3 camera_x = row3(camera, 0x00u);
        const float3 camera_y = row3(camera, 0x10u);
        const float3 camera_z = row3(camera, 0x20u);
        const float2 slope = float2(c4(camera, 0x40u).x, c4(camera, 0x50u).y);
        const float2 shift = float2(rcp_(slope.x), rcp_(slope.y));
        const float2 scale = float2(fadd(shift.x, shift.x), fadd(shift.y, shift.y));

        // The normal, two times 12 bits, from the world to the camera; a bit of the material asks for wider steps.
        uint low_bits = (uint(fmul(packed.y, 255.0f)) << 8u) | uint(fmul(packed.x, 255.0f));
        float2 folded = float2(fmad(0.0004884005f, float(4095u & low_bits), -1.0f), fmad(0.0004884005f, float(bits((uint(fmul(packed.z, 255.0f)) << 16u) | low_bits, 12u, 12u)), -1.0f));
        float normal_z = fsub(fsub(1.0f, abs(folded.x)), abs(folded.y));
        float fold = clamp01(hmax(fneg(normal_z), fneg(normal_z)));
        float2 normal_xy = float2(fadd(select(0.0f <= folded.x, fneg(fold), fold), folded.x), fadd(select(0.0f <= folded.y, fneg(fold), fold), folded.y));
        float over_length = rsq_(fmad(normal_z, normal_z, fmad(normal_xy.x, normal_xy.x, fmul(normal_xy.y, normal_xy.y))));
        float3 world = float3(fmul(normal_xy.x, over_length), fmul(normal_xy.y, over_length), fmul(over_length, normal_z));
        const float3 normal = float3(dot3_(row3(camera, 0x80u), world), dot3_(row3(camera, 0x90u), world), fneg(dot3_(row3(camera, 0xa0u), world)));

        // The steps: longer with the depth, up to a bound.
        const float4 steps = c4(pass, 0xc0u);
        const float longest = c4(pass, 0xd0u).x;
        const float reach = c4(pass, 0xf0u).w;
        const float base = select(or(0.0f < fmul(float(bits(uint(fmul(packed.w, 255.0f)), 7u, 1u)), 0.5f), 0.0f > fmul(float(bits(uint(fmul(packed.w, 255.0f)), 7u, 1u)), 0.5f)), steps.w, steps.z);
        const float bound = med3_flat(fmul(steps.y, base), 1.0f, longest);
        const float ramp = min(10.0f, fmul(depth, asfloat(0x3ca3d70au)));
        float2 grown = float2(exp2_(fmul(1.442695f, ramp)), exp2_(fmad(-1.442695f, ramp, 0.0f)));
        float share = clamp01(fmul(fsub(grown.x, grown.y), rcp_(fadd(grown.x, grown.y))));
        float span = fmad(fmul(share, share), fmad(steps.y, base, fneg(bound)), bound);

        Eye eye;
        eye.depth = depth;
        eye.near_ = lens.x;
        eye.far_plus = far_plus;
        eye.scale = scale;
        eye.shift = shift;
        eye.reach = lmul(reach, rcp_(depth));
        const float2 across = float2(lmul(fmad(fmul(fadd(size.z, 0.0f), fadd(0.5f, at.x)), scale.x, fneg(shift.x)), depth), lmul(fmad(scale.y, fmul(fadd(size.w, 0.0f), fadd(0.5f, at.y)), fneg(shift.y)), depth));
        eye.back = float2(fneg(across.x), fneg(across.y));
        float over_far = rsq_(fmad(fneg(depth), fneg(depth), fmad(across.y, across.y, fmul(across.x, across.x))));
        eye.view = float3(lmul(over_far, eye.back.x), lmul(over_far, eye.back.y), lmul(fneg(depth), over_far));

        // The noise: the angle of the first plane (the second one lies across it), and a length for each of the four steps.
        float2 numbers = float2(fadd(0.5f, float(noise & 255u)), fadd(0.5f, float(bits(noise, 8u, 8u))));
        const float turns_a = fmad(0.0009765625f, numbers.x, fneg(trunc_(fmul(0.0009765625f, numbers.x))));
        const float turns_b = fmad(fmad(0.0061359233f, numbers.x, 1.5707964f), 0.15915494f, fneg(trunc_(fmul(0.15915494f, fmad(0.0061359233f, numbers.x, 1.5707964f)))));
        const float2 a = float2(cos_of_turns(turns_a), sin_of_turns(turns_a));
        const float2 b = float2(cos_of_turns(turns_b), sin_of_turns(turns_b));
        float4 lengths = float4(fmad(fmul(fmul(select(frac(fmul(0.00390625f, numbers.y)) >= 1.0f, 0.99999994f, frac(fmul(0.00390625f, numbers.y))), 0.5f), fmul(select(frac(fmul(0.00390625f, numbers.y)) >= 1.0f, 0.99999994f, frac(fmul(0.00390625f, numbers.y))), 0.5f)), span, 1.3f), fmad(fmul(fmul(fadd(select(frac(fmad(0.00390625f, numbers.y, 2.0f)) >= 1.0f, 0.99999994f, frac(fmad(0.00390625f, numbers.y, 2.0f))), 1.0f), 0.5f), fmul(fadd(select(frac(fmad(0.00390625f, numbers.y, 2.0f)) >= 1.0f, 0.99999994f, frac(fmad(0.00390625f, numbers.y, 2.0f))), 1.0f), 0.5f)), span, 1.3f), fmad(fmul(fmul(select(frac(fmad(0.00390625f, numbers.y, 1.0f)) >= 1.0f, 0.99999994f, frac(fmad(0.00390625f, numbers.y, 1.0f))), 0.5f), fmul(select(frac(fmad(0.00390625f, numbers.y, 1.0f)) >= 1.0f, 0.99999994f, frac(fmad(0.00390625f, numbers.y, 1.0f))), 0.5f)), span, 1.3f), fmad(fmul(fmul(fadd(select(frac(fmad(0.00390625f, numbers.y, 3.0f)) >= 1.0f, 0.99999994f, frac(fmad(0.00390625f, numbers.y, 3.0f))), 1.0f), 0.5f), fmul(fadd(select(frac(fmad(0.00390625f, numbers.y, 3.0f)) >= 1.0f, 0.99999994f, frac(fmad(0.00390625f, numbers.y, 3.0f))), 1.0f), 0.5f)), span, 1.3f));  // the first plane's near and far one, the second one's
        const float2 a_near = float2(rndne_(fmul(lengths.x, a.x)), rndne_(fmul(lengths.x, a.y)));
        const float2 a_far = float2(rndne_(fmul(lengths.y, a.x)), rndne_(fmul(lengths.y, a.y)));
        const float2 b_near = float2(rndne_(fmul(lengths.z, b.x)), rndne_(fmul(lengths.z, b.y)));
        const float2 b_far = float2(rndne_(fmul(lengths.w, b.x)), rndne_(fmul(lengths.w, b.y)));
        const float2 middle = float2(fadd(0.5f, at.x), fadd(0.5f, at.y));
#define PLACE(x_, y_) float2(fmul(size.z, x_), fmul(size.w, y_))
        const float2 at_a[4] = { PLACE(fadd(a_near.x, middle.x), fadd(a_near.y, middle.y)), PLACE(fadd(a_far.x, middle.x), fadd(a_far.y, middle.y)),
                                 PLACE(fsub(middle.x, a_near.x), fsub(middle.y, a_near.y)), PLACE(fsub(middle.x, a_far.x), fsub(middle.y, a_far.y)) };
        const float2 at_b[4] = { PLACE(fadd(b_near.x, middle.x), fadd(b_near.y, middle.y)), PLACE(fadd(b_far.x, middle.x), fadd(b_far.y, middle.y)),
                                 PLACE(fsub(middle.x, b_near.x), fsub(middle.y, b_near.y)), PLACE(fsub(middle.x, b_far.x), fsub(middle.y, b_far.y)) };
#undef PLACE
        Texture2D<float4> small_depths = ResourceDescriptorHeap[table_slot(table1, 0xa0u)];
        const float4 stored_a = float4(small_depths.SampleLevel(depth_sampler, at_a[0], 0.0f).x, small_depths.SampleLevel(depth_sampler, at_a[1], 0.0f).x,
                                       small_depths.SampleLevel(depth_sampler, at_a[2], 0.0f).x, small_depths.SampleLevel(depth_sampler, at_a[3], 0.0f).x);
        const float4 stored_b = float4(small_depths.SampleLevel(depth_sampler, at_b[0], 0.0f).x, small_depths.SampleLevel(depth_sampler, at_b[1], 0.0f).x,
                                       small_depths.SampleLevel(depth_sampler, at_b[2], 0.0f).x, small_depths.SampleLevel(depth_sampler, at_b[3], 0.0f).x);

        const Slice first = slice_light(eye, normal, a.y, a.x, at_a[0], at_a[1], at_a[2], at_a[3], stored_a);
        const Slice second = slice_light(eye, normal, b.y, b.x, at_b[0], at_b[1], at_b[2], at_b[3], stored_b);

        // Both together: from the plane's own directions to the camera's, by the turn that takes the axis to the line of sight.
        float lean = fadd(lmul(over_far, fneg(depth)), 1.0f);
        float flat2 = fmad(eye.view.y, eye.view.y, fmul(eye.view.x, eye.view.x));
        float2 turn = float2(lmul(eye.view.y, rsq_(flat2)), lmul(fneg(eye.view.x), rsq_(flat2)));  // 0 on the axis itself, where the other factor has no bound
        const float turned = sqrt_(flat2);
        const bool forward = -1.0f < eye.view.z;
        float mixed_xy = select(forward, fmul(fmul(turn.x, lean), turn.y), 0.0f);
        float mixed_yy = select(forward, fmad(fmul(turn.y, turn.y), lean, fneg(eye.view.z)), 1.0f);
        float mixed_xx = select(forward, fmad(fmul(turn.x, turn.x), lean, fneg(eye.view.z)), 1.0f);
        float2 out_xy = float2(fmul(turned, turn.y), fmul(turn.x, turned));
        float seen_x = fmad(fmad(second.toward.z, select(forward, out_xy.x, 0.0f), fmad(second.toward.y, mixed_xy, fmul(second.toward.x, mixed_xx))), second.weight, fmul(fmad(first.toward.z, select(forward, out_xy.x, 0.0f), fmad(first.toward.y, mixed_xy, fmul(first.toward.x, mixed_xx))), first.weight));
        float seen_y = fmad(fmad(first.toward.z, fneg(select(forward, out_xy.y, -0.0f)), fmad(first.toward.y, mixed_yy, fmul(first.toward.x, mixed_xy))), first.weight, fmul(fmad(second.toward.z, fneg(select(forward, out_xy.y, -0.0f)), fmad(second.toward.y, mixed_yy, fmul(second.toward.x, mixed_xy))), second.weight));
        float seen_z = fmad(fmad(first.toward.z, hmin(fneg(eye.view.z), 1.0f), fmad(first.toward.y, select(forward, out_xy.y, 0.0f), fmul(first.toward.x, fneg(select(forward, out_xy.x, -0.0f))))), first.weight, fmul(fmad(second.toward.z, hmin(fneg(eye.view.z), 1.0f), fmad(second.toward.y, select(forward, out_xy.y, 0.0f), fmul(second.toward.x, fneg(select(forward, out_xy.x, -0.0f))))), second.weight));
        float width = hmax(0.01f, fmul(0.125f, fmad(second.arc, second.weight, fmul(first.arc, first.weight))));
        float3 bent = float3(fmad(fneg(camera_x.z), seen_z, fmad(camera_x.x, seen_x, fneg(fmul(camera_x.y, seen_y)))), fmad(fneg(camera_y.z), seen_z, fmad(camera_y.x, seen_x, fneg(fmul(camera_y.y, seen_y)))), fmad(fneg(camera_z.z), seen_z, fmad(camera_z.x, seen_x, fneg(fmul(camera_z.y, seen_y)))));
        float3 wide = float3(fmul(bent.x, width), fmul(bent.y, width), fmul(bent.z, width));
        float over_bent = rsq_(fmad(bent.z, bent.z, fmad(bent.x, bent.x, fmul(bent.y, bent.y))));
        cone = float3(lmul(wide.x, over_bent), lmul(wide.y, over_bent), lmul(wide.z, over_bent));
    }

    // ---- The exchange: the threads around.
    cones[cell.y * 8u + cell.x] = float4(cone, depth);
    GroupMemoryBarrierWithGroupSync();

    const float width = sqrt_(fmad(cone.z, cone.z, fmad(cone.y, cone.y, fmul(cone.x, cone.x))));
    Around around;
    around.sum = 0.0f;
    around.width = 0.0f;
    around.count = 0.0f;
    around.least = width;
    around.greatest = width;
    const float farthest = c1(view, 0x38u);
    [branch]
    if (!left_out)
    {
        const uint beside = (cell.y & 1u) == 0u ? min(cell.x + 1u, 7u) : max(cell.x, 1u) - 1u;
        add_neighbour(around, float4(cone, depth), other_depth, farthest, true);
        add_neighbour(around, cones[cell.y * 8u + beside], other_depth, farthest, false);
        add_neighbour(around, cones[min(cell.y + 1u, 7u) * 8u + cell.x], other_depth, farthest, false);
        add_neighbour(around, cones[(max(cell.y, 1u) - 1u) * 8u + cell.x], other_depth, farthest, false);
    }
    float3 between = cone;
    [flatten]
    if (0.0f < around.count)
    {
        const float over_count = rcp_(around.count);
        float3 mean = float3(lmul(around.sum.x, over_count), lmul(around.sum.y, over_count), lmul(around.sum.z, over_count));
        float mean_width = lmul(around.width, over_count);
        float3 scaled = float3(lmul(mean_width, mean.x), lmul(mean_width, mean.y), lmul(mean_width, mean.z));
        float over_length = rsq_(fmad(mean.z, mean.z, fmad(mean.x, mean.x, fmul(mean.y, mean.y))));
        between = float3(lmul(scaled.x, over_length), lmul(scaled.y, over_length), lmul(scaled.z, over_length));
    }
    RWTexture2D<float4> target = ResourceDescriptorHeap[table_slot(table1, 0xe0u)];
    target[pixel] = float4(fmad(cone.x, 0.5f, 0.5f), fmad(cone.y, 0.5f, 0.5f), fmad(cone.z, 0.5f, 0.5f), 0.0f);
    target[other] = float4(fmad(between.x, 0.5f, 0.5f), fmad(between.y, 0.5f, 0.5f), fmad(between.z, 0.5f, 0.5f), 0.0f);

    // ---- The history: 1 where there is none.
    float changed = 1.0f;
    const float2 last_at = float2(fadd(fadd(0.5f, at.x), motion.x), fadd(fadd(0.5f, at.y), motion.y));
    const int2 last = int2(last_at);
    [branch]
    if (!left_out && asuint(c4(pass, 0x20u).x) != 0u && last.x >= 0 && last.y >= 0 && size.x > float(last.x) && size.y > float(last.y))
    {
        Texture2D<float4> last_depths = ResourceDescriptorHeap[table_slot(table1, 0x40u)];
        const float4 four = abs(last_depths.GatherRed(history_sampler, float2(lmul(full.z, last_at.x), lmul(full.w, last_at.y))));
        const float forth = c4(pass, 0x100u).w;         // how far the camera went
        const float4 apart = float4(fsub(four.x, depth), fsub(four.y, depth), fsub(four.z, depth), fsub(four.w, depth));
        const float4 apart_then = float4(fadd(forth, apart.x), fadd(forth, apart.y), fadd(forth, apart.z), fadd(forth, apart.w));
        const float most = hmax(hmax(hmax(abs(apart.x), abs(apart.y)), abs(apart.z)), abs(apart.w));
        const float most_then = hmax(hmax(hmax(abs(apart_then.x), abs(apart_then.y)), abs(apart_then.z)), abs(apart_then.w));
        const float over_depth = rcp_(hmax(asfloat(0x3727c5acu), depth));
        [branch]
        if (0.125f > hmin(lmul(most, over_depth), lmul(most_then, over_depth)) && all(farthest > four))
        {
            Texture2D<uint4> last_counts = ResourceDescriptorHeap[table_slot(table1, 0x80u)];
            const float then = float(bits(last_counts.Load(int3(last, 0)).x, 4u, 2u));
            const float4 bounds = c4(pass, 0xb0u);
            const float held = med3_flat(fmul(asfloat(0x3eaaaaabu), then), around.least, around.greatest);
            changed = clamp01(fmul(rcp_inf_up(fsub(bounds.z, bounds.w)), fsub(abs(fmad(asfloat(0x3eaaaaabu), then, fneg(held))), bounds.w)));
        }
    }

    // ---- The tile's average over the threads that have a cone, in steps of 1 / 255.
    const uint sum = WaveActiveSum(left_out ? 0u : uint(fmul(255.0f, changed)));
    const uint count = WaveActiveCountBits(!left_out);
    if ((index & 31u) == 0u)
    {
        const float parts = fmul(asfloat(0x3b808081u), float(count * 255u));
        const float mean = !left_out && 0.0f < parts ? lmul(fmul(asfloat(0x3b808081u), float(sum)), rcp_(parts)) : 1.0f;
        RWTexture2D<float4> tiles = ResourceDescriptorHeap[table_slot(table1, 0xc0u)];
        tiles[uint2(thread.x >> 2u, thread.y >> 3u)] = float4(clamp01(mean), depth, 0.0f, 0.0f);
    }
}
