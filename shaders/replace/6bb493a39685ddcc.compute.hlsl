// 6bb493a39685ddcc, compute: CS_ScreenProbes_Inject. A group is one screen probe; its 8 x 8 threads
// each take two of the probe's 128 rays (thread, thread + 64), leave each ray's direction, reach and
// radiance in group memory, and then every thread is one texel of the probe's 8 x 8 octahedral map:
// it weighs all rays by how near they point to its own direction.
//
// A ray that hit something near (its record says so) is shaded by the sun where its hit lies inside
// the cone of the light; a ray that hit nothing and points down asks the far field (a grid of height
// cells in cascades around the camera) what lies under the probe. The first 32 rays that end over a
// known height are then followed down to it and lit there: sky visibility from a map, the cloud
// shadow, the sun's cascaded shadow map and a phase term. Their sums go to the probe's own words
// (thread 0 stores them), with the mean of the probe's last eight rays where the probe has them.
//
// Why a source of our own: everything the far field's lookup takes is the probe's (its place, its
// normal) or a constant. The console program is one wave of 64 lanes and takes those values with
// v_readfirstlane: one lookup a turn serves the whole probe. The translation gives every lane the
// lookup: the cascade loop and, for each of 8 corners, two typed loads, a gather and about 60 float
// operations, up to 128 times a probe. Here one lane of a wave does it, once for both of the wave's
// turns, and only when a ray of the wave asks (WaveActiveAnyTrue); the others read its answer
// (WaveReadLaneAt). Nothing is assumed about which threads share a wave. Besides:
// - only a probe's first 32 rays are ever followed down or counted as lit, so only they ask what they
//   hit (three typed loads a ray, the hit's shading, its height) and only they ask the far field: the
//   console program and the translation do all of it for all 128 rays and use it for these;
// - the loads of a hit's instance (+0xe0 / +0x20 of table 1) are made where they are used (the console
//   and the translation make them for every live ray);
// - a wave adds its sums to the group's five words once (the translation: every lane its own atomics).
//   Whole numbers, so the totals are the same.
//
// The arithmetic is the translation's, operation for operation (`precise` throughout,
// console_float.hlsli): where the translation guards a product's zero on both sides, on one, or not
// at all, so does this (mul_legacy_flat, mul_legacy_left, fmul).
//
// Left out, and why no reader can tell:
// - The translation's lanes outside a branch run it too, with `& cond` on what they keep; here the
//   branches are real. The values kept are the same.
// - The cascade loop's cap of 4096 turns: the translation ends the thread there (before the group's
//   barrier), this ends the loop. It takes a cascade count above 4096 (or 0); the constants hold 5.
// - Group memory beyond a ray's own words is never written here; the translation's writes there are
//   guarded stores that never happen for rays 0 to 127.
// - With the last-eight flag and fewer than 8 live rays the console's loop over the rays would run
//   2^32 times; the translation's and this one's stop at 4096 and read group memory nobody wrote.
//
// Both barriers lie behind one test only, the probe's depth: the same for every thread of the group
// (the console program's own early end).
//
// Interface (the translation's): b0 space0 [4] table 0, [5] table 1, [8] the first group.
//   table 0: +0xe0 the rays' directions (a word a ray, sign set: no ray), +0x260 materials (116 B),
//     +0x2a0 heights by index, +0x2e0 exposure, +0x380 the far field's constants, +0x3e0 the map's
//     constants, +0x640 the far field's cells, +0x720 its depth atlas, +0x780 the sun's shadow map,
//     +0xa00 a 1 x 1 scale, +0xb20 the cloud shadow, +0xba0 the sky map, +0xf60 the frame (t129)
//   table 1: +0x00 the camera, +0x20 / +0xe0 instances (64 B), +0x40 the cells' heights,
//     +0x60 the rays' hits (three words a ray), +0x80 radiance, +0xa0 reach, +0xc0 the probes' counts,
//     +0x100 the view, +0x120 the probes (12 B), +0x140 / +0x160 / +0x180 the probes' outputs,
//     +0x1a0 reach out, +0x1c0 radiance out (floats), +0x1e0 radiance out (packed),
//     +0x200 the sun (t128), +0x220 the pass (t130), +0x240 the probes' constants (t131)
#include "view_heap_layout.hlsli"
#include "table_views.hlsli"
#include "table_constants.hlsli"
#include "view_bytes.hlsli"
#include "console_float.hlsli"

cbuffer UserData : register(b0, space0)
{
    uint4 ud[3];
};

LARP_DIRECT_VIEW(128, 1, 16, 576);   // table 1 + 0x200
LARP_DIRECT_VIEW(129, 0, 123, 2768); // table 0 + 0xf60
LARP_DIRECT_VIEW(130, 1, 17, 208);   // table 1 + 0x220
LARP_DIRECT_VIEW(131, 1, 18, 480);   // table 1 + 0x240

SamplerState s0 : register(s0, space0);
SamplerState s1 : register(s1, space0);
SamplerComparisonState s2 : register(s2, space0);

// The console's group memory, word for word: [0] the largest drop, [1] the sky's sum, [2] the sun's
// sum, [3] the live rays, [4] the lit hits; from [5] three words a ray (its direction), from [389]
// two words a ray (four halves: radiance and reach). [768] is the zero a read past the end gives.
static const uint RAYS = 128u;
static const uint DIRECTIONS_AT = 5u;
static const uint RADIANCE_AT = 389u;
static const uint PAST_THE_END = 768u;
groupshared uint lds[769];

static const float NO_HEIGHT = -1000.0f;
static const float QUARTER_PI = asfloat(0x3f490fdbu);
static const float ONE_OVER_TWO_PI = asfloat(0x3e22f983u);

float mag(float x) { return asfloat(asuint(x) & 0x7fffffffu); }

// ---------------------------------------------------------------------------------------------------
// Views.

Bytes raw_bytes(uint table, uint at)
{
    const uint word = table_word(table, at);
    Bytes b;
    b.view = ResourceDescriptorHeap[raw_view_slot(word)];
    b.first = raw_view_base(word);
    return b;
}

float2 pair_at(Bytes b, uint offset)
{
    return asfloat(b.view.Load2(raw_at(b.first, offset)));
}

float float_at(Bytes b, uint offset)
{
    return asfloat(b.view.Load(raw_at(b.first, offset)));
}

uint word_at(Bytes b, uint offset)
{
    return b.view.Load(raw_at(b.first, offset));
}

#ifndef LARP_DIRECT_CONSTANTS
Bytes constant_bytes(uint table, uint at)
{
    const uint word = table_word(table, at);
    Bytes b;
    b.view = ResourceDescriptorHeap[constants_slot(word)];
    b.first = constants_base(word);
    return b;
}
#endif

Bytes sun_constants(uint table_1)
{
#ifdef LARP_DIRECT_CONSTANTS
    Bytes b;
    b.view = larp_direct_128;
    b.first = 0u;
    return b;
#else
    return constant_bytes(table_1, 0x200u);
#endif
}

Bytes frame_constants(uint table_0)
{
#ifdef LARP_DIRECT_CONSTANTS
    Bytes b;
    b.view = larp_direct_129;
    b.first = 0u;
    return b;
#else
    return constant_bytes(table_0, 0xf60u);
#endif
}

Bytes pass_constants(uint table_1)
{
#ifdef LARP_DIRECT_CONSTANTS
    Bytes b;
    b.view = larp_direct_130;
    b.first = 0u;
    return b;
#else
    return constant_bytes(table_1, 0x220u);
#endif
}

Bytes probe_constants(uint table_1)
{
#ifdef LARP_DIRECT_CONSTANTS
    Bytes b;
    b.view = larp_direct_131;
    b.first = 0u;
    return b;
#else
    return constant_bytes(table_1, 0x240u);
#endif
}

// ---------------------------------------------------------------------------------------------------
// The octahedral map: a point of the square -1 .. 1 as a direction (x by the cosine, y by the sine).

float3 octahedral(float ox, float oy)
{
    const float oz = fsub(fsub(1.0f, abs(ox)), abs(oy));
    const float r = fsub(1.0f, abs(oz));
    const float around = mul_legacy_by(fmad(fsub(mag(oy), mag(ox)), rcp_(r), 1.0f), QUARTER_PI);
    const float angle = select(or(0.0f < r, 0.0f > r), around, 0.0f);
    const float height = fmad(fneg(r), r, 1.0f);
    const float width = sqrt_(fmad(fneg(r), r, 2.0f));
    const float turn = fmad(angle, ONE_OVER_TWO_PI, fneg(trunc_(mul_legacy_by(angle, ONE_OVER_TWO_PI))));
    const float sine = sin_of_turns(turn);
    const float cosine = cos_of_turns(turn);
    const float scale = mul_legacy_flat(width, r);
    const float x = select(0.0f > ox, fneg(abs(cosine)), mag(cosine));
    const float y = select(0.0f > oy, fneg(abs(sine)), mag(sine));
    const float z = select(0.0f > oz, fneg(abs(height)), mag(height));
    return float3(mul_legacy_flat(x, scale), mul_legacy_flat(y, scale), z);
}

// ---------------------------------------------------------------------------------------------------
// The probe.

struct Probe
{
    uint index;
    uint flags;      // bit 0: its last eight rays are the sky's own; bit 1: every early ray is followed down
    uint kinds;      // the record's third word: the normal's bytes, the surface's kind from bit 24
    float3 at;
    float3 normal;
    // The frame around the normal: a direction (x, y, z) of the probe's own space has the world's
    // x by `tangent`, y by `bitangent`, z by `facing`.
    float3 tangent;
    float3 bitangent;
    float3 facing;
};

// A world component of the probe's own direction `d`.
float turned(float3 row, float3 d)
{
    return fmad(row.z, d.z, fmad(row.y, d.y, mul_legacy_flat(row.x, d.x)));
}

Probe probe_of(uint table_1, uint index, float4 record)
{
    Probe p;
    const uint place = asuint(record.x);
    p.index = index;
    p.flags = place >> 26u;
    p.kinds = asuint(record.z);

    static const float BYTE_TO_TWO = asfloat(0x3c008081u);
    const float nx = fadd(-1.0f, fmul(BYTE_TO_TWO, float(p.kinds & 255u)));
    const float ny = fadd(-1.0f, fmul(BYTE_TO_TWO, float((p.kinds >> 8u) & 255u)));
    const float nz = fadd(-1.0f, fmul(BYTE_TO_TWO, float((p.kinds >> 16u) & 255u)));
    const float shorten = rsq_(fadd(fmul(nz, nz), fadd(fmul(ny, ny), fmul(nx, nx))));
    p.normal = float3(mul_legacy_flat(nx, shorten), mul_legacy_flat(ny, shorten), mul_legacy_flat(shorten, nz));

    const Bytes view = raw_bytes(table_1, 0x100u);
    const float2 pixel = pair_at(view, 76u);
    const float3 to_x = row_at(view, 16u).xyz;
    const float3 to_y = row_at(view, 28u).xyz;
    const float3 to_z = row_at(view, 40u).xyz;
    const float sx = fadd(-1.0f, fmul(fadd(0.5f, float(place & 8191u)), fadd(pixel.x, pixel.x)));
    const float sy = fsub(1.0f, fmul(fadd(0.5f, float((place >> 13u) & 8191u)), fadd(pixel.y, pixel.y)));
    const float depth = record.y;
    p.at.x = mul_legacy_flat(depth, fadd(to_x.z, fadd(mul_legacy_flat(to_x.y, sy), mul_legacy_flat(to_x.x, sx))));
    p.at.y = mul_legacy_flat(depth, fadd(to_y.z, fadd(mul_legacy_flat(to_y.y, sy), mul_legacy_flat(to_y.x, sx))));
    p.at.z = mul_legacy_flat(depth, fadd(to_z.z, fadd(mul_legacy_flat(to_z.y, sy), mul_legacy_flat(to_z.x, sx))));

    const float side = select(0.0f <= p.normal.z, 1.0f, -1.0f);
    const float over = rcp_(fadd(p.normal.z, side));
    const float x_over = mul_legacy_flat(p.normal.x, over);
    const float x_side = mul_legacy_flat(p.normal.x, side);
    const float y_over = mul_legacy_flat(over, p.normal.y);
    const float xy = mul_legacy_flat(p.normal.x, y_over);
    p.tangent = float3(fadd(-1.0f, mul_legacy_flat(x_side, x_over)), xy, p.normal.x);
    p.bitangent = float3(mul_legacy_flat(xy, side), fsub(mul_legacy_flat(p.normal.y, y_over), side), p.normal.y);
    p.facing = float3(x_side, p.normal.y, p.normal.z);
    return p;
}

// ---------------------------------------------------------------------------------------------------
// A ray.

struct Ray
{
    bool live;
    float3 direction;
    float reach;
    uint halves_low;   // radiance: bits 9 .. 17 of its word (high half), bits 0 .. 8 (low half)
    uint halves_high;  // the reach (high half), radiance bits 18 .. 26 (low half)
    float sun_share;   // a hit's share of the sun, 0 for no hit
    float height;      // what the ray ends over; NO_HEIGHT: nothing known
    bool asks_below;   // one of the first 32, no hit, pointing down: the far field under the probe is its height
};

// The sun on a near hit of a surface of kind 1 or 2: its reach against the light's range, and the
// light's size as seen from the hit.
float sun_on_hit(uint table_0, uint table_1, Probe p, Ray r, uint record, bool second_kind)
{
    const float hx = fmad(r.reach, r.direction.x, p.at.x);
    const float hy = fmad(r.reach, r.direction.y, p.at.y);
    const float hz = fmad(r.reach, r.direction.z, p.at.z);
    const uint packed = word_at(raw_bytes(table_0, 0x260u), record + 88u);
    const float2 size = pair_at(raw_bytes(table_1, 0x100u), 72u);
    const float spread = float_at(pass_constants(table_1), 84u);
    const float half_over = fmul(rsq_(fmad(hz, hz, fmad(hx, hx, fmul(hy, hy)))), 0.5f);

    const float power = exp2_(float(int(packed >> 27u) - 24));
    const float a0 = float(packed & 510u);
    const float a1 = float((packed >> 9u) & 510u);
    const float a2 = float((packed >> 18u) & 510u);
    const float n0 = mul_legacy_flat(mul_legacy_left(a0, select((packed & 1u) == 1u, -1.0f, 1.0f)), power);
    const float n1 = mul_legacy_flat(mul_legacy_left(a1, select(((packed >> 9u) & 1u) == 1u, -1.0f, 1.0f)), power);
    const float n2 = mul_legacy_flat(mul_legacy_left(a2, select(((packed >> 18u) & 1u) == 1u, -1.0f, 1.0f)), power);
    const float extent = sqrt_(fmad(n2, n2, fmad(n1, n1, fmul(n0, n0))));

    // (-2 / range, with a range of 2 for the second kind and 1 for the first.)
    const float range = select(second_kind, 2.0f, 1.0f);
    const float slope = fmul(-2.0f, rcp_(range));
    const float within = clamp01(fmul(slope, fsub(r.reach, range)));
    const float seen = mul_legacy_flat(mul_legacy_flat(size.x, mul_legacy_flat(spread, extent)), half_over);
    const float wide = clamp01(fmul(mul_legacy_by(seen, 32.0f), size.y));
    return fmul(within, wide);
}

// (`second_turn`: rays 64 .. 127, said apart so that the first turn's copy of this has no sky rays.)
Ray ray_of(uint table_0, uint table_1, Probe p, uint ray, bool second_turn)
{
    Ray r;
    r.live = false;
    r.direction = float3(0.0f, 0.0f, 0.0f);
    r.reach = 0.0f;
    r.halves_low = 0u;
    r.halves_high = 0u;
    r.sun_share = 0.0f;
    r.height = NO_HEIGHT;
    r.asks_below = false;

    const uint number = (p.index << 7u) + ray;
    const uint at = min(number, ELEMENT_INDEX_MAX);
    Buffer<float4> directions = ResourceDescriptorHeap[table_slot(table_0, 0xe0u)];
    const uint packed = asuint(directions.Load(at).x);
    [branch] if (int(packed) > -1)
    {
        r.live = true;
        static const float STEP = asfloat(0x39800400u);
        r.direction = octahedral(fmad(STEP, float(packed & 8191u), -1.0f), fmad(STEP, float((packed >> 13u) & 8191u), -1.0f));

        Buffer<float4> radiance = ResourceDescriptorHeap[table_slot(table_1, 0x80u)];
        Buffer<float4> reaches = ResourceDescriptorHeap[table_slot(table_1, 0xa0u)];
        const uint colour = asuint(radiance.Load(at).x);
        r.reach = reaches.Load(at).x;
        const float power = exp2_(float(int(colour >> 27u) - 24));
        float high = mul_legacy_flat(float((colour >> 18u) & 511u), power);
        float middle = mul_legacy_flat(float((colour >> 9u) & 511u), power);
        float low = mul_legacy_flat(float(colour & 511u), power);
        // The sky's own rays fade in over the first tenth of their reach.
        if (second_turn && (p.flags & 1u) == 1u && ray > 119u)
        {
            const float fade = clamp01(fmul(10.0f, fadd(asfloat(0xbdcccccdu), r.reach)));
            low = mul_legacy_flat(fade, low);
            middle = mul_legacy_flat(fade, middle);
            high = mul_legacy_flat(fade, high);
        }
        r.halves_low = ((f16_bits(hmin(65504.0f, middle)) & 0xffffu) << 16u) | (f16_bits(hmin(65504.0f, low)) & 0xffffu);
        r.halves_high = ((f16_bits(r.reach) & 0xffffu) << 16u) | (f16_bits(hmin(65504.0f, high)) & 0xffffu);

        // What a ray hit is asked of the first 32 rays only: no other ray is counted as lit or followed
        // down. (The console program works it out for all 128 and uses it for these.) And a probe whose
        // early rays are all followed from its own height needs no height for them.
        [branch] if (!second_turn && ray < 32u)
        {
            const bool own_height = (p.flags & 2u) != 0u;
            Buffer<float4> hits = ResourceDescriptorHeap[table_slot(table_1, 0x60u)];
            const uint three = (number << 1u) + number;
            const uint hit_2 = asuint(hits.Load(min(three + 2u, ELEMENT_INDEX_MAX)).x);
            const uint hit_1 = asuint(hits.Load(min(three + 1u, ELEMENT_INDEX_MAX)).x);
            const uint material = hit_1 & 1023u;
            [branch] if (material != 1023u && int(hit_2) < 0)
            {
                [branch] if (!(((p.kinds >> 24u) & 7u) == 2u || ((p.kinds >> 24u) & 3u) == 1u))
                {
                    const uint instance = (hit_1 >> 17u) * 64u + 52u;
                    uint first;
                    [branch] if ((hit_2 & 0x20000000u) == 0u)
                        first = word_at(raw_bytes(table_1, 0xe0u), instance);
                    else
                        first = word_at(raw_bytes(table_1, 0x20u), instance);
                    const uint record = ((first + material) & 16383u) * 116u;
                    const uint kind = word_at(raw_bytes(table_0, 0x260u), record);
                    const bool second_kind = (kind & 7u) == 2u;
                    [branch] if (second_kind || (kind & 3u) == 1u)
                        r.sun_share = sun_on_hit(table_0, table_1, p, r, record, second_kind);
                }
                [branch] if (!own_height)
                {
                    const uint level = asuint(hits.Load(min(three, ELEMENT_INDEX_MAX)).x) >> 27u;
                    [branch] if (level != 31u)
                        r.height = f16tof32(word_at(raw_bytes(table_0, 0x2a0u), level * 4u) & 0xffffu);
                }
            }
            else
            {
                r.asks_below = !own_height && 0.0f > r.direction.z;
            }
        }
    }
    return r;
}

// ---------------------------------------------------------------------------------------------------
// The far field under the probe: the first cascade the probe lies in; of the 8 cells around it
// there, the one the probe sees best (by its depth atlas and the probe's normal); that cell's
// height. The same for every ray of a probe.

float height_below(uint table_0, uint table_1, Probe p)
{
    const Bytes field = raw_bytes(table_0, 0x380u);
    uint cascade = 0u;
    float3 c = float3(0.0f, 0.0f, 0.0f);
    for (uint turn = 0u; ; turn++)
    {
        const float4 box = row_at(field, 1200u + (cascade << 4u));
        const float box_z = float_at(field, 1292u + (cascade << 4u));
        c.x = fadd(box.x, mul_legacy_flat(box.w, p.at.x));
        c.y = fadd(box.y, mul_legacy_flat(box.w, p.at.y));
        c.z = fadd(box.z, mul_legacy_flat(box_z, p.at.z));
        if (abs(c.z) <= 1.0f && abs(c.y) <= 1.0f && abs(c.x) <= 1.0f)
            break;
        if (!((word_at(field, 1836u) - 1u) > cascade))
            break;
        cascade++;
        if (turn + 1u >= 4096u)
            break;
    }
    // Outside the last cascade: nothing.
    const float widest = max3_(mag(c.x), mag(c.y), mag(c.z));
    const uint level = uint(float(cascade));
    if (select((word_at(field, 1836u) - 1u) == level, widest, 0.0f) >= 1.0f)
        return NO_HEIGHT;

    const uint2 grid = asuint(pair_at(field, 1032u));
    const float grid_x = float(grid.x);
    const float grid_y = float(grid.y);
    const int iz = int(floor(fadd(-0.5f, mul_legacy_left(grid_y, fadd(0.5f, fmul(0.5f, c.z))))));
    const int ix = int(floor(fadd(-0.5f, mul_legacy_left(grid_x, fadd(0.5f, fmul(0.5f, c.x))))));
    const int iy = int(floor(fadd(-0.5f, mul_legacy_left(grid_x, fadd(0.5f, fmul(0.5f, c.y))))));
    const int2 limit = int2(asuint(pair_at(field, 1420u)));
    const float4 cell_box = row_at(field, 1040u + (level << 4u));
    const float cell_box_z = float_at(field, 1132u + (level << 4u));
    const float2 texel = pair_at(field, 1360u);
    const uint tile = word_at(field, 1416u);
    const float over_x = rcp_(grid_x);
    const float over_y = rcp_(grid_y);

    Buffer<float4> cells = ResourceDescriptorHeap[table_slot(table_0, 0x640u)];
    Texture2D<float4> atlas = ResourceDescriptorHeap[table_slot(table_0, 0x720u)];
    Buffer<uint4> heights = ResourceDescriptorHeap[table_slot(table_1, 0x40u)];

    static const float K0 = asfloat(0x3ccdf082u);
    static const float K1 = asfloat(0x3d2ba368u);
    static const float K2 = asfloat(0x3db4962eu);
    static const float K3 = asfloat(0xbe7d450eu);
    static const float K4 = asfloat(0x3bc9c25au);
    static const float K5 = asfloat(0x3f22dfbeu);

    float best = 0.0f;
    float height = NO_HEIGHT;
    for (uint corner = 0u; corner < 8u; corner++)
    {
        const int cz = int(corner & 1u) + iz;
        const int cx = int(corner >> 2u) + ix;
        const int cy = int((corner >> 1u) & 1u) + iy;
        if ((cz | cx | cy) < 0)
            continue;
        if (limit.y <= cz || limit.x <= cy || limit.x <= cx)
            continue;
        const uint at = ((grid.y * uint(cy)) + uint(cz)) + ((grid.y * uint(cx)) * grid.x) + (((grid.x * level) * grid.x) * grid.y);
        const uint cell = asuint(cells.Load(min(at, ELEMENT_INDEX_MAX)).x);
        float seen = 0.0f;
        uint entry = 0u;
        if (!(((cell >> 29u) & 1u) == 1u || cell == 0xffffffffu))
        {
            const uint kind = select(((cell >> 29u) & 4u) == 0u, (cell >> 17u) & 4095u, 8189u);
            const float fx = mul_legacy_by(over_x, fadd(0.5f, float(uint(cx))));
            const float fy = mul_legacy_by(over_x, fadd(0.5f, float(uint(cy))));
            const float fz = mul_legacy_by(over_y, fadd(0.5f, float(uint(cz))));
            const float dx = fsub(fadd(cell_box.x, mul_legacy_flat(cell_box.w, fadd(-1.0f, fadd(fx, fx)))), p.at.x);
            const float dy = fsub(fadd(cell_box.y, mul_legacy_flat(cell_box.w, fadd(-1.0f, fadd(fy, fy)))), p.at.y);
            const float dz = fsub(fadd(cell_box.z, mul_legacy_flat(cell_box_z, fadd(-1.0f, fadd(fz, fz)))), p.at.z);
            const float d2 = fadd(fmul(dz, dz), fadd(fmul(dy, dy), fmul(dx, dx)));
            const float away = sqrt_(d2);
            const float over_away = rcp_(away);
            const float uz = mul_legacy_flat(dz, over_away);
            const float ux = fsub(0.0f, mul_legacy_flat(dx, over_away));
            const float uy = fsub(0.0f, mul_legacy_flat(dy, over_away));

            // The cell's place in the probe-facing octahedron of the atlas: an arc-cosine by a polynomial.
            const float q = mul_legacy_flat(hmin(abs(ux), abs(uy)), rcp_(fadd(asfloat(0x1f800000u), hmax(abs(ux), abs(uy)))));
            float poly = fsub(K1, fmul(K0, q));
            poly = fadd(K2, mul_legacy_flat(q, poly));
            poly = fadd(K3, mul_legacy_flat(q, poly));
            poly = fadd(K4, mul_legacy_flat(q, poly));
            poly = fadd(K5, mul_legacy_flat(q, poly));
            const float arc = mul_legacy_flat(q, poly);
            const float level_part = sqrt_(fsub(1.0f, abs(fsub(0.0f, uz))));
            const float part = mul_legacy_flat(level_part, select(abs(ux) < abs(uy), fsub(asfloat(0x3f7fffbcu), arc), fadd(asfloat(0x36887c4bu), arc)));
            const float rest = fsub(level_part, part);
            const bool up = -0.0f < uz;
            const float ou = select(up, fsub(1.0f, part), rest);
            const float ov = select(up, fsub(1.0f, rest), part);
            const float tile_f = float(tile);
            const float u = mul_legacy_left(tile_f, fadd(0.5f, fmul(asfloat(asuint(ou) ^ (asuint(ux) & 0x80000000u)), 0.5f)));
            const float v = mul_legacy_left(tile_f, fadd(0.5f, fmul(asfloat(asuint(ov) ^ (asuint(uy) & 0x80000000u)), 0.5f)));
            const float tu = fadd(float((tile + 2u) * (cell & 127u) + 1u), u);
            const float tv = fadd(float((tile + 2u) * ((cell >> 7u) & 1023u) + 1u), v);
            const float4 depth = atlas.GatherRed(s0, float2(mul_legacy_flat(texel.x, tu), mul_legacy_flat(texel.y, tv)));

            // The four texels' "not nearer than the probe", weighed as a bilinear tap would.
            const float fu = fract_(fadd(-0.5f, u));
            const float fv = fract_(fadd(-0.5f, v));
            const float near_w = select(away <= hmax(0.0f, depth.w), 1.0f, 0.0f);
            const float near_z = fsub(select(away <= hmax(0.0f, depth.z), 1.0f, 0.0f), near_w);
            const float near_x = select(away <= hmax(0.0f, depth.x), 1.0f, 0.0f);
            const float near_y = fsub(select(away <= hmax(0.0f, depth.y), 1.0f, 0.0f), near_x);
            const float bottom = fadd(near_w, mul_legacy_left(near_z, fu));
            const float across = fsub(fadd(near_x, mul_legacy_left(near_y, fu)), bottom);
            const float open = hmax(0.0f, fadd(bottom, mul_legacy_flat(fv, across)));

            const float shorten = rsq_(d2);
            const float wx = mul_legacy_flat(dx, shorten);
            const float wy = mul_legacy_flat(dy, shorten);
            const float wz = mul_legacy_flat(dz, shorten);
            const float facing = hmax(0.0f, fadd(mul_legacy_flat(p.normal.z, wz), fadd(mul_legacy_flat(p.normal.y, wy), mul_legacy_flat(p.normal.x, wx))));
            const float weight = select(kind != 8189u && kind != 0u, 0.0f, mul_legacy_flat(facing, open));
            const float cubed = mul_legacy_flat(weight, mul_legacy_by(fmul(weight, weight), asfloat(0x41c7ffffu)));
            seen = select(asfloat(0x3e4ccccdu) > weight, cubed, weight);
            entry = cell & 131071u;
        }
        if (seen <= best)
            continue;
        best = seen;
        height = f16tof32(heights.Load(min(entry, ELEMENT_INDEX_MAX)).x & 0xffffu);
    }
    return height;
}

// ---------------------------------------------------------------------------------------------------
// A ray followed down to the height it ends over, and the light there.

// The sun's shadow map at (x, y, z): the first of four cascades the point lies in.
float sun_shadow(uint table_0, uint table_1, Bytes sun, float x, float y, float z)
{
    const float4 r0 = row_at(sun, 0u);
    const float4 r1 = row_at(sun, 16u);
    const float4 r2 = row_at(sun, 32u);
    const float ly = fmad(r2.y, z, fmad(r1.y, y, mul_legacy_flat(r0.y, x)));
    const float lx = fmad(r2.x, z, fmad(r1.x, y, mul_legacy_flat(r0.x, x)));
    const float lz = fmad(r2.z, z, fmad(r1.z, y, mul_legacy_flat(r0.z, x)));
    const float edge = fsub(0.5f, float_at(sun, 72u));
    const float4 scale_0 = row_at(sun, 144u);
    const float4 scale_1 = row_at(sun, 160u);
    const float4 scale_2 = row_at(sun, 176u);
    const float4 scale_3 = row_at(sun, 192u);
    const float4 offset_0 = row_at(sun, 208u);
    const float4 offset_1 = row_at(sun, 224u);
    const float4 offset_2 = row_at(sun, 240u);
    const float4 offset_3 = row_at(sun, 256u);

    const float y0 = fmad(scale_0.y, ly, offset_0.y);
    const float x0 = fmad(scale_0.x, lx, offset_0.x);
    uint fits = 8u;
    [branch] if (edge > hmax(abs(x0), abs(y0)))
        fits = select(word_at(raw_bytes(table_0, 0x3e0u), 1324u) == 0x3f800000u, 9u, 8u);
    const float y1 = fmad(scale_1.y, ly, offset_1.y);
    const float x1 = fmad(scale_1.x, lx, offset_1.x);
    const float y2 = fmad(scale_2.y, ly, offset_2.y);
    const float x2 = fmad(scale_2.x, lx, offset_2.x);
    fits = select(edge > hmax(abs(x1), abs(y1)), 2u | fits, fits);
    fits = select(edge > hmax(abs(x2), abs(y2)), 4u | fits, fits);
    const uint cascade = firstbitlow(fits);
    const bool c3 = cascade == 3u;
    const bool c2 = cascade == 2u;
    const bool c1 = cascade == 1u;

    const float4 last = row_at(sun, 304u);
    const float4 first = row_at(sun, 272u);
    const float4 rise = row_at(sun, 288u);
    const float over = rcp_(float_at(sun, 336u));
    const float camera = float_at(raw_bytes(table_1, 0x00u), 280u);
    const float above = fadd(camera, 1.0f);
    const float lift = mul_legacy_flat(clamp01(hmax(above, above)), over);
    const float first_c = select(c3, first.w, select(c2, first.z, select(c1, first.y, first.x)));
    const float rise_c = select(c3, rise.w, select(c2, rise.z, select(c1, rise.y, rise.x)));
    const float last_c = select(c3, last.w, select(c2, last.z, select(c1, last.y, last.x)));

    const float u = fadd(0.5f, select(c3, fmad(scale_3.x, lx, offset_3.x), select(c2, x2, select(c1, x1, x0))));
    const float row = fadd(fadd(0.5f, float(int(cascade))), select(c3, fmad(scale_3.y, ly, offset_3.y), select(c2, y2, select(c1, y1, y0))));
    const float v = mul_legacy_by(row, 0.25f);
    const float depth = select(c3, fmad(scale_3.z, lz, offset_3.z),
        select(c2, fmad(scale_2.z, lz, offset_2.z), select(c1, fmad(scale_1.z, lz, offset_1.z), fmad(scale_0.z, lz, offset_0.z))));
    const float reference = fmad(-0.5f, hmin(fmad(lift, rise_c, first_c), last_c), fsub(depth, first_c));
    Texture2D<float4> map = ResourceDescriptorHeap[table_slot(table_0, 0x780u)];
    return map.SampleCmpLevelZero(s2, float2(u, v), reference);
}

struct Light
{
    bool reached;
    float drop;   // how far the ray's end lies under the probe
    float sky;
    float sun;
    float phase;
};

Light light_below(uint table_0, uint table_1, Probe p, Ray r, float height)
{
    Light l;
    l.reached = false;
    l.sky = 0.0f;
    l.sun = 0.0f;
    l.phase = 0.0f;
    const float3 floor_ = row_at(pass_constants(table_1), 192u).xyz;
    l.drop = hmax(0.0f, fsub(fsub(p.at.z, height), floor_.z));
    const float t = hmax(asfloat(0x38d1b717u), fmul(rcp_(abs(r.direction.z)), l.drop));
    [branch] if (t < r.reach)
    {
        l.reached = true;
        const Bytes field = raw_bytes(table_0, 0x380u);
        const float3 to_sun = row_at(field, 236u).xyz;
        const float g = float_at(probe_constants(table_1), 476u);
        const float y = fmad(t, r.direction.y, p.at.y);
        const float z = fmad(t, r.direction.z, p.at.z);
        const float x = fmad(t, r.direction.x, p.at.x);
        const float3 map = row_at(raw_bytes(table_0, 0x3e0u), 836u).xyz;
        const float gg = fmul(g, g);
        const float cosine = twice(fmad(to_sun.z, fneg(r.direction.z), fmad(to_sun.x, r.direction.x, mul_legacy_flat(to_sun.y, r.direction.y))));
        const float base = fmad(g, fneg(cosine), fadd(1.0f, gg));
        const float span = rcp_(fsub(map.z, map.x));
        const float v = mul_legacy_flat(fsub(fsub(y, map.y), floor_.y), span);
        const float u = mul_legacy_flat(fsub(fsub(x, map.x), floor_.x), span);
        [branch] if (u == clamp01(hmax(u, u)) && v == clamp01(hmax(v, v)))
        {
            Texture2D<float4> sky_map = ResourceDescriptorHeap[table_slot(table_0, 0xba0u)];
            l.sky = clamp01(fmul(float_at(frame_constants(table_0), 1888u), sky_map.SampleLevel(s1, float2(u, v), 0.0f).z));
        }

        // The cloud shadow.
        const Bytes sun = sun_constants(table_1);
        const float4 cloud_x = row_at(sun, 528u);
        const float4 cloud_y = row_at(sun, 544u);
        const float4 cloud_z = row_at(sun, 560u);
        const float2 floor_light = pair_at(field, 580u);
        const float cu = fadd(cloud_x.w, fmad(cloud_x.z, z, fmad(cloud_x.y, y, mul_legacy_flat(cloud_x.x, x))));
        const float cv = fadd(cloud_y.w, fmad(cloud_y.z, z, fmad(cloud_y.y, y, mul_legacy_flat(cloud_y.x, x))));
        const float edge_u = fmad(cu, 2.0f, -1.0f);
        const float edge_v = fmad(cv, 2.0f, -1.0f);
        float3 cloud = float3(0.0f, 0.0f, 0.0f);
        float fade = 1.0f;
        [branch] if (!(abs(edge_v) > 1.0f || abs(edge_u) > 1.0f))
        {
            Texture2D<float4> clouds = ResourceDescriptorHeap[table_slot(table_0, 0xb20u)];
            cloud = clouds.SampleLevel(s1, float2(cu, cv), 1.0f).xyz;
            fade = clamp01(fmul(10.0f, fadd(asfloat(0xbf666666u), hmax(mag(edge_u), mag(edge_v)))));
        }
        const float cw = fadd(cloud_z.w, fmad(cloud_z.z, z, fmad(cloud_z.y, y, mul_legacy_flat(cloud_z.x, x))));
        const float thick = hmin(cloud.z, hmax(0.0f, fmad(cloud.y, cw, fneg(cloud.x))));
        const float through = clamp01(fadd(exp2_(fmul(asfloat(0xbfb8aa3bu), thick)), floor_light.y));
        l.sun = fmad(fsub(floor_light.x, through), fade, through);
        [branch] if (0.0f < l.sun)
        {
            float shadow = 0.0f;
            [branch] if (word_at(sun, 60u) != 0u)
                shadow = sun_shadow(table_0, table_1, sun, x, y, z);
            l.sun = mul_legacy_flat(shadow, l.sun);
        }
        // (1 - g g) times the quick inverse root of the base's cube.
        const float cube = mul_legacy_flat(fmul(base, base), base);
        l.phase = mul_legacy_flat(fsub(1.0f, gg), asfloat(0x5f3759df - (asint(cube) >> 1)));
    }
    return l;
}

// ---------------------------------------------------------------------------------------------------
// What the pass stores.

// Three floats as 9 bits each over a shared exponent of 5.
uint shared_exponent(float r, float g, float b)
{
    r = clamp_lit(r, 0.0f, 65408.0f);
    g = clamp_lit(g, 0.0f, 65408.0f);
    b = clamp_lit(b, 0.0f, 65408.0f);
    const float largest = hmax(hmax(hmax(asfloat(0x37800000u), r), g), b);
    const uint exponent = (0x07804000u + asuint(largest)) & 0x7f800000u;
    const float one = asfloat(exponent);
    return (asuint(fadd(one, b)) << 18u) | ((exponent << 4u) + 0x10000000u) | (asuint(fadd(one, g)) << 9u) | (asuint(fadd(one, r)) & 511u);
}

uint memory(uint word)
{
    return lds[select(word < PAST_THE_END, word, PAST_THE_END)];
}

// The mean of the sky's own eight rays (120 .. 127), each held down by its brightness.
float3 sky_mean(uint table_0)
{
    const float exposure = float_at(raw_bytes(table_0, 0x2e0u), 0u);
    Texture2D<float4> scale = ResourceDescriptorHeap[table_slot(table_0, 0xa00u)];
    const float k = mul_legacy_by(scale.Load(int3(0, 0, 0)).x, asfloat(0x3c23d70au));
    float total = 0.0f;
    float3 sum = float3(0.0f, 0.0f, 0.0f);
    [unroll] for (uint n = 0u; n < 8u; n++)
    {
        const uint low = lds[RADIANCE_AT + 2u * (120u + n)];
        const uint high = lds[RADIANCE_AT + 2u * (120u + n) + 1u];
        const float r = f16tof32(low & 0xffffu);
        const float g = f16tof32(low >> 16u);
        const float b = f16tof32(high & 0xffffu);
        const float brightness = fadd(mul_legacy_by(mul_legacy_flat(exposure, b), asfloat(0x3d93a92au)),
            fadd(mul_legacy_by(mul_legacy_flat(exposure, g), asfloat(0x3f372474u)), mul_legacy_by(mul_legacy_flat(exposure, r), asfloat(0x3e59999au))));
        const float weight = rcp_(fadd(1.0f, mul_legacy_flat(brightness, k)));
        const float3 weighed = float3(mul_legacy_flat(r, weight), mul_legacy_flat(g, weight), mul_legacy_flat(b, weight));
        if (n == 0u)
        {
            total = weight;
            sum = weighed;
        }
        else
        {
            total = fadd(total, weight);
            sum = float3(fadd(sum.x, weighed.x), fadd(sum.y, weighed.y), fadd(sum.z, weighed.z));
        }
    }
    const bool some = 0.0f < total;
    const float over = rcp_(total);
    return float3(select(some, mul_legacy_flat(sum.x, over), sum.x), select(some, mul_legacy_flat(sum.y, over), sum.y),
        select(some, mul_legacy_flat(sum.z, over), sum.z));
}

// A live ray's words in group memory, for the texels.
void leave(Ray r, uint ray)
{
    lds[RADIANCE_AT + 2u * ray] = r.halves_low;
    lds[RADIANCE_AT + 2u * ray + 1u] = r.halves_high;
    lds[DIRECTIONS_AT + 3u * ray] = asuint(r.direction.x);
    lds[DIRECTIONS_AT + 3u * ray + 1u] = asuint(r.direction.y);
    lds[DIRECTIONS_AT + 3u * ray + 2u] = asuint(r.direction.z);
}

[numthreads(8, 8, 1)]
void main(uint3 group : SV_GroupID, uint3 thread : SV_GroupThreadID)
{
    const uint table_0 = ud[1].x;
    const uint table_1 = ud[1].y;
    const uint index = group.x + ud[2].x;
    const float4 record = row_at(raw_bytes(table_1, 0x120u), index * 12u);
    // A probe with no depth: nothing, for the whole group.
    if (record.y < 0.0f)
        return;
    const Probe p = probe_of(table_1, index, record);
    const uint slot = (thread.y << 3u) + thread.x;

    if (slot == 0u)
    {
        Buffer<float4> counts = ResourceDescriptorHeap[table_slot(table_1, 0xc0u)];
        lds[PAST_THE_END] = 0u;
        lds[1] = 0u;
        lds[2] = 0u;
        lds[3] = 0u;
        lds[4] = asuint(counts.Load(min(index, ELEMENT_INDEX_MAX)).x);
        lds[0] = 0u;
    }
    GroupMemoryBarrierWithGroupSync();

    // (The two turns are written out: the second has no hit to ask about and no light to gather.)
    const Ray first = ray_of(table_0, table_1, p, slot, false);
    const Ray second = ray_of(table_0, table_1, p, slot + 64u, true);

    // The far field under the probe, by one lane for its wave, if a ray of the wave asks.
    const bool asks = first.asks_below;
    float below = NO_HEIGHT;
    if (WaveActiveAnyTrue(asks))
    {
        const uint lane = WaveGetLaneIndex();
        const uint worker = WaveActiveMin(select(asks, lane, 0xffffffffu));
        float found = NO_HEIGHT;
        [branch] if (lane == worker)
            found = height_below(table_0, table_1, p);
        below = WaveReadLaneAt(found, worker);
    }

    uint live = 0u;
    uint lit_units = 0u;
    float deepest = 0.0f;
    float sky = 0.0f;
    float sun = 0.0f;
    [branch] if (first.live)
    {
        live++;
        leave(first, slot);
        // Only rays below 32 are counted as lit or followed down.
        [branch] if (slot < 32u)
        {
            if (0.0f < first.sun_share)
                lit_units = uint(mul_legacy_by(first.sun_share, 255.0f));
            float height = select(first.asks_below, below, first.height);
            bool follow = true;
            if ((p.flags & 2u) == 0u)
                follow = and(or(NO_HEIGHT < height, NO_HEIGHT > height), 0.0f > first.direction.z);
            else
                height = fsub(p.at.z, float_at(pass_constants(table_1), 200u));
            [branch] if (follow)
            {
                const Light l = light_below(table_0, table_1, p, first, height);
                [branch] if (l.reached)
                {
                    deepest = hmax(deepest, fsub(float_at(frame_constants(table_0), 2764u), l.drop));
                    sky = fadd(l.sky, sky);
                    sun = fmad(mul_legacy_flat(l.phase, l.sky), l.sun, sun);
                }
            }
        }
    }
    [branch] if (second.live)
    {
        live++;
        leave(second, slot + 64u);
    }

    // The group's sums: a wave's lanes together, by its first lane.
    const uint wave_live = WaveActiveSum(live);
    const uint wave_lit = WaveActiveSum(lit_units);
    const uint wave_sun = WaveActiveSum(uint(mul_legacy_by(sun, 255.0f)));
    const uint wave_sky = WaveActiveSum(uint(mul_legacy_by(sky, 255.0f)));
    const uint wave_deepest = WaveActiveMax(uint(mul_legacy_by(deepest, 255.0f)));
    if (WaveIsFirstLane())
    {
        if (wave_lit != 0u)
            InterlockedAdd(lds[4], wave_lit);
        if (wave_live != 0u)
            InterlockedAdd(lds[3], wave_live);
        InterlockedAdd(lds[2], wave_sun);
        InterlockedAdd(lds[1], wave_sky);
        InterlockedMax(lds[0], wave_deepest);
    }
    GroupMemoryBarrierWithGroupSync();

    // The thread as a texel of the probe's map: every ray by how near it points to the texel's
    // direction; the nearest ray's values where no ray is near enough to weigh.
    const uint rays_live = lds[3];
    float4 nearest = float4(0.0f, 0.0f, 0.0f, 0.0f); // radiance, reach
    float4 sum = float4(0.0f, 0.0f, 0.0f, 0.0f);
    float weights = 0.0f;
    float3 last_eight = float3(0.0f, 0.0f, 0.0f);
    const bool sky_rays = (p.flags & 1u) == 1u;
    [branch] if (rays_live != 0u)
    {
        const float a = fmad(0.25f, fadd(0.5f, float(thread.x)), -1.0f);
        const float b = fmad(0.25f, fadd(0.5f, float(thread.y)), -1.0f);
        const float3 own = octahedral(fmul(fadd(b, a), 0.5f), fmul(fsub(a, b), 0.5f));
        const uint weighed = select(sky_rays, rays_live - 8u, rays_live);
        [branch] if (weighed != 0u)
        {
            const float wx = turned(p.tangent, own);
            const float wy = turned(p.bitangent, own);
            const float wz = turned(p.facing, own);
            float best = 0.0f;
            uint n = 0u;
            do
            {
                const float dx = asfloat(memory(DIRECTIONS_AT + 3u * n));
                const float dy = asfloat(memory(DIRECTIONS_AT + 3u * n + 1u));
                const float dz = asfloat(memory(DIRECTIONS_AT + 3u * n + 2u));
                const uint low = memory(RADIANCE_AT + 2u * n);
                const uint high = memory(RADIANCE_AT + 2u * n + 1u);
                const float4 values = float4(f16tof32(low & 0xffffu), f16tof32(low >> 16u), f16tof32(high & 0xffffu), f16tof32(high >> 16u));
                const float towards = clamp01(fmad(wz, dz, fmad(dx, wx, mul_legacy_flat(dy, wy))));
                const bool nearer = towards > best;
                const float weight = clamp01(fmul(64.0f, fadd(-0.984375f, towards)));
                nearest = select(nearer, values, nearest);
                sum = float4(fmad(values.x, weight, sum.x), fmad(values.y, weight, sum.y), fmad(values.z, weight, sum.z), fmad(values.w, weight, sum.w));
                weights = fadd(weight, weights);
                best = hmax(towards, best);
                n++;
            } while (!(n == weighed || n >= 4096u));
        }
        [branch] if (sky_rays && slot == 0u)
            last_eight = sky_mean(table_0);
    }
    const bool some = 0.0f < weights;
    const float over = rcp_(weights);
    precise const float4 texel = float4(select(some, mul_legacy_flat(sum.x, over), nearest.x), select(some, mul_legacy_flat(sum.y, over), nearest.y),
        select(some, mul_legacy_flat(sum.z, over), nearest.z), select(some, mul_legacy_flat(sum.w, over), nearest.w));

    const uint2 at = uint2(((index << 3u) & 2040u) + thread.x, ((index >> 5u) & 134217720u) + thread.y);
    [branch] if (word_at(probe_constants(table_1), 44u) == 0u)
    {
        RWTexture2D<float4> radiance_out = ResourceDescriptorHeap[table_slot(table_1, 0x1c0u)];
        radiance_out[at] = float4(texel.xyz, 0.0f);
    }
    else
    {
        RWTexture2D<float4> packed_out = ResourceDescriptorHeap[table_slot(table_1, 0x1e0u)];
        packed_out[at] = asfloat(shared_exponent(texel.x, texel.y, texel.z)).xxxx;
    }
    RWTexture2D<float4> reach_out = ResourceDescriptorHeap[table_slot(table_1, 0x1a0u)];
    reach_out[at] = float4(texel.w, 0.0f, 0.0f, 0.0f);

    [branch] if (slot == 0u)
    {
        const uint probe = min(index, ELEMENT_INDEX_MAX);
        const float frame_reach = float_at(frame_constants(table_0), 2764u);
        RWBuffer<float4> lit_out = ResourceDescriptorHeap[table_slot(table_1, 0x160u)];
        RWBuffer<float4> sky_out = ResourceDescriptorHeap[table_slot(table_1, 0x180u)];
        RWBuffer<float4> sums_out = ResourceDescriptorHeap[table_slot(table_1, 0x140u)];
        lit_out[probe] = float4(asfloat(uint(fmul(0.03125f, float(lds[4])))), 0.0f, 0.0f, 0.0f);
        const float deep = fmul(asfloat(0x3b808081u), float(lds[0]));
        const float sun_mean = fmul(asfloat(0x39008081u), float(lds[2]));
        const float sky_mean_ = fmul(asfloat(0x39008081u), float(lds[1]));
        const uint sun_5 = uint(fmul(31.0f, clamp01(hmax(sun_mean, sun_mean))));
        const float nearness = fsub(1.0f, mul_legacy_left(deep, rcp_(frame_reach)));
        const uint near_6 = uint(fmul(63.0f, clamp01(hmax(nearness, nearness))));
        const uint sky_5 = uint(fmul(31.0f, clamp01(hmax(sky_mean_, sky_mean_))));
        sky_out[probe] = asfloat(shared_exponent(last_eight.x, last_eight.y, last_eight.z)).xxxx;
        sums_out[probe] = asfloat((sun_5 << 6u) | near_6 | (sky_5 << 11u)).xxxx;
    }
}
