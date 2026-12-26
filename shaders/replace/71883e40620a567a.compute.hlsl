// 71883e40620a567a, compute: CS_TemporalResolve2_Opaque_FrameStatistics.
// Compared with the translation on an RTX 4080 SUPER (`crates/larp-gpu/tests/
// temporal_resolve_stats_replacement.rs`, 2026-12-24): 48 runs over 24 seeded scenes, 660,364
// words, none different in either form; the list's reserved entries compared as a set (their
// order is the order the groups won the counter in, open on the console too). Its time there, all
// tiles listed: 0.83 to 0.89 of the translation's. Not timed on a pass of the game yet.
//
// The opaque reflections' temporal resolve. A group is 8 x 8 pixels, a quarter of a tile of the
// list at table 1 + 0 (dword `group >> 2`: the tile's first pixel, x | y << 16; `group & 3` the
// quarter). A thread is one pixel, four threads in a row one 2 x 2 quad:
//   x = tile.x + 8 (group & 1) + 2 ((thread >> 2) & 3) + (thread & 1)
//   y = tile.y + 8 ((group >> 1) & 1) + 2 (thread >> 4) + ((thread >> 1) & 1)
// 1. The cache (console 0x26c-0x48c): every thread puts three reflection texels in group memory,
//    192 a group: texel (x, y) of the 16 x 12 block that begins two texels left of and above the
//    group's first texel, as tone-mapped YCoCg, with the screen position it was traced at (two
//    halves). A texel nothing was traced for is three zeros.
//    Here only the texels the group's pixels read are put there where that saves a pass (8 x 8
//    of them at two pixels a texel: two passes at most, mostly one); see the fill in `main`.
// 2. A pixel with work (its word of table 1 + 0xe0 is not 0, has no bit 2, and it is on the
//    screen; thread 0 always works): its own texel (if it is the pixel the texel was traced at, or
//    the reflections are at the screen's size), the mean and the deviation of the 5 x 5 texels
//    around it, each weighted by 1 / (1 + 5 d^2) of its position's distance in pixels (halves);
//    the surface's curvature from its quad's three other pixels (normal change over position
//    change); the reflected hit point, three candidates for where it was last frame (through the
//    curved mirror, through the motion vector, through the plain mirror), the one whose old
//    surface point lies nearest the old ray; the history there, clamped to the neighbourhood and
//    blended in; the colour back in RGB to table 1 + 0x200 (or packed 9:9:9:5 to + 0x240), and
//    the statistics word (spread 0..127, frames << 10, class << 13) to + 0x220.
// 3. The frame statistics: a pixel whose roughness term times its spread passes a threshold
//    raises the group's flag; thread 0 then reserves one entry of the list at table 1 + 0x1e0
//    (the counter at + 0x1c0, one atomic add) and stores `flag << 24 | 8 x 8 tile index` there,
//    unless constant +0x288 is set and the flag is not.
//
// THE REFERENCE IS THE TRANSLATION OF THE PATCHED PROGRAM. Folded in from
// `crates/larp-shader/src/emit/by_hash/`:
// - code.rs (the cache at the screen's resolution, issue #1474): the fill's (x, y) =
//   (index & 15, index >> 4) (0x2a8, 0x2ac); three passes a thread, index = thread + 64 pass, up
//   to 191 (0x480); 16 entries a column, entry = x * 16 + y, where the cache is written (0x3a8),
//   where a pixel reads its own entry (0x668) and where it reads a column of the neighbourhood
//   (0x7e8); the positions apart from the colours (0x478 and the reads at 0x868, 0x938, 0xa08,
//   0xad8, 0xba4).
// - lds_bytes.rs (4,608 bytes): here two arrays of 256 entries; the layout in bytes is not kept
//   (nothing but this program reads it).
// - idle_lds_reads.rs: nothing to fold; a thread without work reads no group memory here.
//
// Why a source of our own: the 64 threads are one console wave and two waves here. The
// translation walks every lane through the whole program (seven group barriers, the quads' and
// first lanes' values handed between the two halves through group memory). Here a pixel without
// work does the fill and nothing else, and there are two barriers, both at the top level of
// `main`, passed by every thread: after the fill (which also publishes what the quads read) and
// before thread 0 reads the flag. Nothing depends on the host's wave size: no wave operation is
// used; what the console reads from other lanes goes through group memory.
//
// The console's wave-wide reads (all of the console wave of 64):
//   0x100  v_readfirstlane v2    the tile's word: the same in every lane (one buffer element)
//   0x198  v_readfirstlane v8    screen width / reflection width, rounded: constants only
//   0x1b4  v_readfirstlane v8    the divide's estimate: constants only
//   0x268  v_readfirstlane v0    constant +0x90 times the exposure texel (0, 0): the same in every lane
//   0x500, 0x508, 0x510  quad_perm of v0: the quad's three other pixels' "has work to store" bit
//   0xd28-0xe44  quad_perm of v7, v21, v6 (normal) and v33, v27, v31 (view position): 18 reads
//   0x158 / 0x1f9c / 0x1fc0  LDS[0]: thread 0 clears it, any lane sets it, thread 0 reads it
//   0x1fe4-0x2008, 0x2060-0x2094  mbcnt, ff1 and bcnt of EXEC, v_readfirstlane v1 (0x2070): EXEC is
//          thread 0 alone there, so the first lane is thread 0, the count is 1 and the rank is 0
// Each thread computes the uniform values itself; the quads' go through `g_quad` and `g_valid`.
//
// Floats: every operation is the console's, in its order, through console_float.hlsli (v_fma and
// v_fmac as fmad, v_mul_legacy by a literal as `mul_legacy_by`, of a value with itself as the
// plain product, v_max/v_min as the host's own, v_med3 with two literal bounds as the clamp: the
// translation's forms on NVIDIA). Halves are widened, computed in 32 bits and narrowed to
// nearest even (`f16_bits`). The one v_rcp the translation corrects (0x168) is `rcp_rounded`.
// Views are typed as the translation types them (uint for +0xe0, +0xa0 and table 0 + 0x700;
// float with the bits taken for the others; integer words stored through float views).
//
// Dropped: nothing of the picture. The skips are real branches here (the translation selects):
// a pixel without work makes no load, and a load the console makes outside EXEC is not made.
// v_cmp_class at 0x1a84 tests the literal -50 for an infinity: false, so the factor is -50.
//
// Interface (the translation's): b0 space0, 12 dwords: [4] and [5] the tables, [10] the first group.
#include "table_constants.hlsli"
#include "view_heap_layout.hlsli"
#include "table_views.hlsli"
#include "console_float.hlsli"

cbuffer UserData : register(b0, space0)
{
    uint4 ud[3];
};

LARP_DIRECT_VIEW(128, 0, 129, 776); // table 0 + 0x1020: the pass's constants, read to +0x304
LARP_DIRECT_VIEW(129, 1, 19, 480);  // table 1 + 0x260: +0xa0 a plane's normal, +0x1a0 last frame's projection

#ifdef LARP_DIRECT_CONSTANTS
#define PASS larp_direct_128
#define SCENE larp_direct_129
#define AT(view, offset) (offset)
#else
#define AT(view, offset) raw_at(view##_base, offset)
#endif

// The cache: entry x * 16 + y, x 0..15 and y 0..11 written.
groupshared float g_colour[256 * 3]; // Y, Co, Cg
groupshared uint g_position[256];    // the screen position traced at: half x | half y << 16
// What a quad's pixels read of each other: normal (x, y, z), view position (x, y, z).
groupshared float g_quad[64 * 6];
groupshared uint g_valid[64];
groupshared uint g_flag; // LDS[0]

static const float LUMA_R = asfloat(0x3e59999au);
static const float LUMA_G = asfloat(0x3f372474u);
static const float LUMA_B = asfloat(0x3d93a92au);

float wide(uint h) { return f16tof32(h & 0xffffu); }
uint narrow(float f) { return f16_bits(f) & 0xffffu; }
// v_cmp_lg_f32 0, x: less or greater (false for a NaN).
bool lg0(float x) { return (0.0f < x) || (0.0f > x); }

// 0x3b8-0x460 and 0x18ac-0x1958: a colour scaled, tone-mapped by 1 / (1 + luma * exposure), as
// Y, Co, Cg.
float3 to_ycocg(float3 c, float scale, float exposure)
{
    const float sum = fadd(c.b, c.r);
    const float g = mul_legacy_flat(scale, c.g);
    const float r = mul_legacy_flat(scale, c.r);
    const float b = mul_legacy_flat(scale, c.b);
    const float half_diff = fmul(fsub(c.r, c.b), 0.5f); // div:2
    const float sum_s = mul_legacy_flat(scale, sum);
    float luma = mul_legacy_by(g, LUMA_G);
    const float diff_s = mul_legacy_flat(scale, half_diff);
    luma = fmad(LUMA_R, r, luma);
    luma = fmad(LUMA_B, b, luma);
    const float w = rcp_(fmad(luma, exposure, 1.0f));
    const float r_w = mul_legacy_flat(r, w);
    const float g_w = mul_legacy_flat(g, w);
    const float b_w = mul_legacy_flat(b, w);
    const float sum_w = mul_legacy_flat(w, sum_s);
    const float co = mul_legacy_flat(diff_s, w);
    const float quarter_r = mul_legacy_by(r_w, 0.25f);
    float y = mul_legacy_by(g_w, 0.5f);
    float cg = fmad(g_w, 0.5f, fneg(quarter_r));
    y = fmad(0.25f, sum_w, y);
    cg = fmad(-0.25f, b_w, cg);
    return float3(y, co, cg);
}

// 0x71c-0x7d4 (and 0x1100-0x1228, 0x1394-0x14ac, 0x164c-0x177c, 0x19dc-0x1ab0): a normal from
// three 8-bit channels holding two 12-bit octahedral coordinates. `z` is the third coordinate
// before the length is taken out, `inv_length` what it is multiplied by.
float3 normal_of(float3 c, out float z, out float inv_length)
{
    const uint low = uint(mul_legacy_by(c.r, 255.0f));
    const uint mid = uint(mul_legacy_by(c.g, 255.0f));
    const uint two = (mid << 8u) | low;
    const uint high = uint(mul_legacy_by(c.b, 255.0f));
    const uint all = (high << 16u) | two;
    const float k = asfloat(0x3a000801u);
    const float ox = fmad(k, float(two & 0xfffu), -1.0f);
    const float oy = fmad(k, float((all >> 12u) & 0xfffu), -1.0f);
    z = fsub(fsub(1.0f, abs(ox)), abs(oy));
    const float under = fneg(z);
    const float fold = clamp01(hmax(under, under));
    const float x = fadd(select(0.0f <= ox, fneg(fold), fold), ox);
    const float y = fadd(select(0.0f <= oy, fneg(fold), fold), oy);
    const float length2 = fmad(z, z, fmad(x, x, fmul(y, y)));
    inv_length = rsq_(length2);
    return float3(mul_legacy_flat(x, inv_length), mul_legacy_flat(y, inv_length), mul_legacy_flat(inv_length, z));
}

// Constants +0x1b0..+0x1dc: the ray of a pixel of last frame.
struct Rays
{
    float3 x; // +0x1b0, +0x1b4, +0x1b8
    float3 y; // +0x1c0, +0x1c4, +0x1c8
    float3 z; // +0x1d0, +0x1d4, +0x1d8
};

// SCENE +0x1a0..+0x1df: to last frame's clip space.
struct Projection
{
    float4 c0, c1, c2, c3;
};

// 0x107c-0x1090 (0x131c, 0x15dc): on the screen.
bool on_screen(int2 at, float w, float h)
{
    return ((at.x | at.y) > -1) && (w > float(at.x)) && (h > float(at.y));
}

// 0xffc-0x1068 (and 0x1558-0x15c4): a view position's pixel last frame.
int2 pixel_of(Projection m, float3 p, float w, float h)
{
    float cw = mul_legacy_flat(m.c0.w, p.x);
    float cx = mul_legacy_flat(m.c0.x, p.x);
    float cy = mul_legacy_flat(m.c0.y, p.x);
    cw = fmad(m.c1.w, p.y, cw);
    cx = fmad(m.c1.x, p.y, cx);
    cy = fmad(m.c1.y, p.y, cy);
    cw = fmad(m.c2.w, p.z, cw);
    cx = fmad(m.c2.x, p.z, cx);
    cy = fmad(m.c2.y, p.z, cy);
    cw = fadd(m.c3.w, cw);
    cx = fadd(m.c3.x, cx);
    cy = fadd(m.c3.y, cy);
    const float inv = rcp_(cw);
    float sx = mul_legacy_flat(cx, inv);
    float sy = mul_legacy_flat(cy, inv);
    sx = fmad(sx, 0.5f, 0.5f);
    sy = fmad(sy, -0.5f, 0.5f);
    sx = fmad(w, sx, -0.5f);
    sy = fmad(sy, h, -0.5f);
    return int2(int(rndne_(sx)), int(rndne_(sy)));
}

// 0x10d4-0x129c (0x1354-0x151c, 0x1614-0x17d4): how far last frame's surface point at pixel `at`
// lies from the ray through it and the point `target` (x, y, z): the squared distance less the
// distance times the projection on the ray mirrored at that pixel's normal. `third`: the third
// candidate's code multiplies the first three products the other way round (0x1710-0x1720).
float candidate(int2 at, float3 target, Rays rays, float2 inv_size, Texture2D<float4> normals, Texture2D<float4> depths, bool third)
{
    const float3 packed = normals.Load(int3(at, 0)).rgb;
    const float depth = abs(depths.Load(int3(at, 0)).x);
    const float a = fmad(twice(fadd(float(at.x), 0.5f)), inv_size.x, -1.0f);
    const float b = fmad(fneg(twice(fadd(float(at.y), 0.5f))), inv_size.y, 1.0f);
    const float ry = fmad(rays.y.x, a, fmad(rays.y.y, b, rays.y.z));
    const float rx = fmad(rays.x.x, a, fmad(rays.x.y, b, rays.x.z));
    const float rz = fmad(rays.z.x, a, fmad(rays.z.y, b, rays.z.z));
    float nz, nl;
    const float3 n = normal_of(packed, nz, nl);
    const float inv = rsq_(fmad(rz, rz, fmad(rx, rx, fmul(ry, ry))));
    const float uy = mul_legacy_flat(inv, ry);
    const float ux = mul_legacy_flat(inv, rx);
    const float uz = mul_legacy_flat(inv, rz);
    float dy, dx, dz;
    if (third)
    {
        dy = fmad(fneg(ry), depth, target.y);
        dx = fmad(fneg(rx), depth, target.x);
        dz = fmad(fneg(rz), depth, target.z);
    }
    else
    {
        dy = fmad(depth, fneg(ry), target.y);
        dx = fmad(depth, fneg(rx), target.x);
        dz = fmad(depth, fneg(rz), target.z);
    }
    float turn = mul_legacy_flat(uy, n.y);
    turn = fmad(ux, n.x, turn);
    turn = twice(fmad(uz, n.z, turn));
    const float length2 = fmad(dz, dz, fmad(dx, dx, fmul(dy, dy)));
    const float my = fmad(inv, ry, fneg(mul_legacy_flat(turn, n.y)));
    const float mx = fmad(inv, rx, fneg(mul_legacy_flat(turn, n.x)));
    const float mz = fmad(inv, rz, fneg(mul_legacy_flat(turn, n.z)));
    float along = mul_legacy_flat(my, dy);
    const float distance = sqrt_(length2);
    along = fmad(mx, dx, along);
    along = fmad(mz, dz, along);
    return fmad(fneg(distance), along, length2);
}

// 0xd28-0xdc8 (0xdd0-0xe34, 0xe3c-0xe88): against one pixel of the quad, the normal's change and
// one over the view position's change (at least 0.0002).
float2 quad_change(float3 n, float3 p, uint other)
{
    const float3 n2 = float3(g_quad[other * 6u], g_quad[other * 6u + 1u], g_quad[other * 6u + 2u]);
    const float3 p2 = float3(g_quad[other * 6u + 3u], g_quad[other * 6u + 4u], g_quad[other * 6u + 5u]);
    const float nx = fsub(n.x, n2.x), ny = fsub(n.y, n2.y), nz = fsub(n.z, n2.z);
    const float px = fsub(p.x, p2.x), py = fsub(p.y, p2.y), pz = fsub(p.z, p2.z);
    const float turned = sqrt_(fmad(nz, nz, fmad(ny, ny, fmul(nx, nx))));
    const float moved = sqrt_(fmad(pz, pz, fmad(py, py, fmul(px, px))));
    return float2(turned, rcp_(hmax(asfloat(0x3951b717u), moved)));
}

uint mul_high(uint a, uint b)
{
    return uint((uint64_t(a) * uint64_t(b)) >> 32u);
}

// 0x1c4-0x24c: n / d by the console's own steps (an estimate of 2^32 / d, two corrections).
uint divided(uint n, uint d, uint estimate)
{
    uint q = mul_high(n, estimate);
    uint r = n - q * d;
    const bool first = d <= r;
    q = first ? q + 1u : q;
    r = first ? r - d : r;
    return (d <= r) ? q + 1u : q;
}

// One entry of the cache (0x2b4-0x48c): the texel at column x, row y from the cache's first texel, clamped to the
// reflection's size; its colour as YCoCg and the screen position it was traced at.
void fill_entry(uint x, uint y, uint origin_x, uint origin_y, float last_x, float last_y, uint ratio, Texture2D<float4> samples,
                Texture2D<float4> depths, Texture2D<float4> traced, float scale, float exposure)
{
    const int cx = int(med3_flat(float(int(x + origin_x)), 0.0f, last_x)); // v16
    const int cy = int(med3_flat(float(int(y + origin_y)), 0.0f, last_y)); // v17
    const uint at_x = uint(cx) * ratio; // v14
    const uint at_y = uint(cy) * ratio; // v13
    const uint word = asuint(samples.Load(int3(cx, cy, 0)).x);
    float3 colour = float3(0.0f, 0.0f, 0.0f);
    uint step_x = 0u; // v19
    uint step_y = 0u; // v18
    if (word == 0xffffffffu)
    {
        const float depth = depths.Load(int3(int(at_x), int(at_y), 0)).x;
        if (lg0(depth))
        {
            colour = traced.Load(int3(int(at_x), int(at_y), 0)).rgb;
        }
    }
    else
    {
        step_y = (word >> 25u) & 1u;
        step_x = (word >> 24u) & 1u;
        colour = traced.Load(int3(int(at_x + step_x), int(at_y + step_y), 0)).rgb;
    }
    const uint entry = x * 16u + y;
    const float3 ycc = to_ycocg(colour, scale, exposure);
    g_colour[entry * 3u] = ycc.x;
    g_colour[entry * 3u + 1u] = ycc.y;
    g_colour[entry * 3u + 2u] = ycc.z;
    g_position[entry] = narrow(float(at_x + step_x)) | (narrow(float(at_y + step_y)) << 16u);
}

[numthreads(64, 1, 1)]
void main(uint3 group : SV_GroupID, uint thread : SV_GroupIndex)
{
    const uint t0 = ud[1].x;
    const uint t1 = ud[1].y;
    const uint group_x = group.x + ud[2].z;
#ifndef LARP_DIRECT_CONSTANTS
    const uint pass_word = table_word(t0, 0x1020u);
    ByteAddressBuffer PASS = ResourceDescriptorHeap[constants_slot(pass_word)];
    const uint PASS_base = constants_base(pass_word);
    const uint scene_word = table_word(t1, 0x260u);
    ByteAddressBuffer SCENE = ResourceDescriptorHeap[constants_slot(scene_word)];
    const uint SCENE_base = constants_base(scene_word);
#endif

    // 0x1c-0x14c: the pixel.
    Buffer<float4> tiles = ResourceDescriptorHeap[table_slot(t1, 0u)];
    const uint tile = asuint(tiles[min(group_x >> 2u, ELEMENT_INDEX_MAX)].x);
    const uint px = (tile & 0xffffu) + ((thread >> 2u) & 3u) * 2u + ((group_x << 3u) & 8u) + (thread & 1u);
    const uint py = (tile >> 16u) + (thread >> 4u) * 2u + ((group_x << 2u) & 8u) + ((thread >> 1u) & 1u);
    const float4 sizes = asfloat(PASS.Load4(AT(PASS, 0x30u))); // s52..s55: the screen, one over it
    const float2 traced_size = asfloat(PASS.Load2(AT(PASS, 0u))); // s40, s41: the reflections
    const float uvx = mul_legacy_flat(sizes.z, fadd(0.5f, float(int(px)))); // v4
    const float uvy = mul_legacy_flat(sizes.w, fadd(0.5f, float(int(py)))); // v5
    const int tx = int(mul_legacy_flat(traced_size.x, uvx)); // v1: the pixel's texel
    const int ty = int(mul_legacy_flat(traced_size.y, uvy)); // v6

    // 0x150: LDS[0].
    if (thread == 0u)
    {
        g_flag = 0u;
    }

    // 0x168-0x25c: screen pixels a texel (s46), and the cache's first texel (v8, v9).
    const uint ratio = uint(rndne_(mul_legacy_flat(sizes.x, rcp_rounded(traced_size.x))));
    const uint first_estimate = uint(mul_legacy_by(rcp_(float(ratio)), asfloat(0x4f7ffffeu)));
    const uint estimate = first_estimate + mul_high(first_estimate, (0u - ratio) * first_estimate);
    const uint origin_x = divided(px & ~7u, ratio, estimate) - 2u;
    const uint origin_y = divided(py & ~7u, ratio, estimate) - 2u;

    // 0x17c, 0x264: s76.
    Texture2D<float4> exposure_view = ResourceDescriptorHeap[table_slot(t0, 0xac0u)];
    const float exposure = mul_legacy_flat(asfloat(PASS.Load(AT(PASS, 0x90u))), exposure_view.Load(int3(0, 0, 0)).x);

    Texture2D<float4> depths = ResourceDescriptorHeap[table_slot(t0, 0xbc0u)];

    // 0x26c-0x48c: the cache, three texels a thread.
    {
        const float last_x = fadd(traced_size.x, -1.0f); // v0
        const float last_y = fadd(traced_size.y, -1.0f); // v10
        Texture2D<float4> samples = ResourceDescriptorHeap[table_slot(t1, 0xc0u)];
        Texture2D<float4> traced = ResourceDescriptorHeap[table_slot(t1, 0x1a0u)];
        const uint scale_word = table_word(t0, 0x2c0u);
        ByteAddressBuffer scales = ResourceDescriptorHeap[raw_view_slot(scale_word)];
        const float scale = asfloat(scales.Load(raw_at(raw_view_base(scale_word), 0u)));
        // Which entries the group's pixels read. A pixel reads the 5 x 5 entries around its own texel's
        // (`cache_x`, `cache_y` below), so the group reads the columns from two before its first
        // pixel's texel to two behind its last pixel's, and the rows likewise: 8 x 8 of the 16 x 12
        // where a texel is two pixels wide, 12 x 12 where it is one. The console fills all 192,
        // thread t the entries t, t + 64 and t + 128; here the entries the group reads are numbered
        // row by row and thread t fills the t-th, the (t + 64)-th and the (t + 128)-th of THOSE, so
        // that the threads of a pass all work or all rest (64 entries: one pass of three). An entry
        // no pixel of the group reads is not filled (no load, no store); nothing else reads group
        // memory, and an entry's value does not depend on which thread fills it. The bounds are
        // every thread's own sums of the group's values, so all 64 agree on them. Where they are
        // not safe to make (the group's first pixel is not at a multiple of 8, so the threads'
        // cache origins differ; a size that is not a positive finite number, so the texel does not
        // rise with the pixel; a column past 15 or a row past 11, which the console never fills and
        // where the index would run over into the next column), every entry is filled as on the
        // console.
        const uint first_px = (tile & 0xffffu) + ((group_x << 3u) & 8u);
        const uint first_py = (tile >> 16u) + ((group_x << 2u) & 8u);
        const uint lo_x = uint(int(mul_legacy_flat(traced_size.x, mul_legacy_flat(sizes.z, fadd(0.5f, float(int(first_px))))))) - origin_x;
        const uint hi_x = uint(int(mul_legacy_flat(traced_size.x, mul_legacy_flat(sizes.z, fadd(0.5f, float(int(first_px + 7u))))))) - origin_x;
        const uint lo_y = uint(int(mul_legacy_flat(traced_size.y, mul_legacy_flat(sizes.w, fadd(0.5f, float(int(first_py))))))) - origin_y;
        const uint hi_y = uint(int(mul_legacy_flat(traced_size.y, mul_legacy_flat(sizes.w, fadd(0.5f, float(int(first_py + 7u))))))) - origin_y;
        const bool sizes_rise = traced_size.x > 0.0f && traced_size.x < 1.0e30f && traced_size.y > 0.0f && traced_size.y < 1.0e30f
            && sizes.z > 0.0f && sizes.z < 1.0e30f && sizes.w > 0.0f && sizes.w < 1.0e30f;
#ifdef RESOLVE_FILL_ALL
        const bool tight = false;
#else
        // Only where it saves a pass (at most 128 entries: two pixels a texel or more). With 12 x 12
        // entries (one pixel a texel) all three passes run either way, and the numbering only costs:
        // 0.3407 -> 0.3486 ms on the rig's 1280 x 720 scene, against 2.417 -> 2.157 at two pixels a
        // texel and 2560 x 1440.
        const bool tight = sizes_rise && ((first_px | first_py) & 7u) == 0u && first_px < 0x40000000u && first_py < 0x40000000u
            && lo_x >= 2u && lo_x <= hi_x && hi_x <= 13u && lo_y >= 2u && lo_y <= hi_y && hi_y <= 9u
            && ((hi_x - lo_x) + 5u) * ((hi_y - lo_y) + 5u) <= 128u;
#endif
#ifdef RESOLVE_FILL_SHORT
        // A wrong form on purpose, for the test's control: the last column and row are left out.
        const uint around = 4u;
#else
        const uint around = 5u;
#endif
        // The block of entries to fill: its first column and row, its width, and how many it holds.
        // Not tight: columns 0..15, rows 0..11, entry t at (t & 15, t >> 4) as on the console.
        const uint block_x = tight ? lo_x - 2u : 0u;
        const uint block_y = tight ? lo_y - 2u : 0u;
        const uint block_w = tight ? (hi_x - lo_x) + around : 16u;
        const uint block_n = block_w * ((hi_y - lo_y) + around); // at most 128 where tight
        if (tight)
        {
            // The index's row and column in the block. The row by a float: index + 0.5 is never a
            // multiple of the width (5 to 16) and the index is under 128, so the product is at least
            // 0.03 from a whole number and its rounding cannot move it across one. (A division by a
            // number the compiler does not know cost more than the pass saved.)
            const float block_inv = 1.0f / float(block_w);
            for (uint pass = 0u; pass < 2u; pass++)
            {
                const uint index = thread + pass * 64u; // v7
                if (index < block_n)
                {
                    const uint row = uint((float(index) + 0.5f) * block_inv);
                    fill_entry(block_x + (index - row * block_w), block_y + row, origin_x, origin_y, last_x, last_y, ratio, samples, depths, traced, scale, exposure);
                }
            }
        }
        else
        {
            // As the console: entry t at (t & 15, t >> 4), three a thread.
            for (uint pass = 0u; pass < 3u; pass++)
            {
                const uint index = thread + pass * 64u; // v7
                fill_entry(index & 15u, index >> 4u, origin_x, origin_y, last_x, last_y, ratio, samples, depths, traced, scale, exposure);
            }
        }
    }

    // 0x49c-0x520: has the pixel work.
    Texture2D<uint4> masks = ResourceDescriptorHeap[table_slot(t1, 0xe0u)];
    const uint mask = masks.Load(int3(int(px), int(py), 0)).y;
    const bool outside = (int(sizes.x) <= int(px)) || (int(sizes.y) <= int(py));
    const bool mask_bit2 = ((mask >> 2u) & 1u) == 1u; // s[0:1]
    const bool mask_none = mask == 0u;                // s[2:3]
    const bool valid = !(mask_none || outside || mask_bit2);
    const bool work = thread == 0u || valid;
    g_valid[thread] = valid ? 1u : 0u;

    // What the quad reads, and what it is made from (0x538, 0x5f4, 0x648-0x650, 0x698-0x7e0,
    // 0xc34, 0xc5c, 0xcb0, 0xd04, 0xd08): none of it reads group memory, so it is made before
    // the barrier.
    float depth_z = 0.0f;                      // v1 from 0x650
    float3 ray = float3(0.0f, 0.0f, 0.0f);     // v26, v19, v20
    float3 position = float3(0.0f, 0.0f, 0.0f); // v33, v27, v31
    float3 normal = float3(0.0f, 0.0f, 0.0f);  // v7, v21, v6
    float normal_z = 0.0f;                     // v8 from 0x798
    float normal_inv = 0.0f;                   // v21 from 0x7cc
    float roughness = 0.0f;                    // v9
    float2 motion_scale = float2(0.0f, 0.0f);  // s8, s9 at 0x12bc
    if (work)
    {
        const uint camera_word = table_word(t1, 0x20u);
        ByteAddressBuffer camera = ResourceDescriptorHeap[raw_view_slot(camera_word)];
        const uint camera_base = raw_view_base(camera_word);
        const float4 cam0 = asfloat(camera.Load4(raw_at(camera_base, 0x08u))); // s16..s19
        const float4 cam1 = asfloat(camera.Load4(raw_at(camera_base, 0x18u))); // s20..s23
        const float3 cam2 = asfloat(camera.Load3(raw_at(camera_base, 0x28u))); // s8..s10
        motion_scale = asfloat(camera.Load2(raw_at(camera_base, 0x4cu)));
        const float depth = depths.Load(int3(int(px), int(py), 0)).x;          // v7 at 0x538
        depth_z = mul_legacy_flat(cam0.x, rcp_(fsub(fadd(cam0.y, 1.0f), depth)));
        const float ndc_x = fmad(uvx, 2.0f, -1.0f);               // v16
        const float ndc_y = fmad(fsub(1.0f, uvy), 2.0f, -1.0f);   // v17
        ray.y = fmad(cam1.y, ndc_x, fmad(ndc_y, cam1.z, cam1.w)); // v19
        ray.z = fmad(cam2.x, ndc_x, fmad(ndc_y, cam2.y, cam2.z)); // v20
        ray.x = fmad(cam0.z, ndc_x, fmad(ndc_y, cam0.w, cam1.x)); // v26
        Texture2D<float4> normals = ResourceDescriptorHeap[table_slot(t1, 0x160u)];
        const float4 packed = normals.Load(int3(int(px), int(py), 0));
        roughness = packed.a;
        normal = normal_of(packed.rgb, normal_z, normal_inv);
        position.y = mul_legacy_flat(ray.y, depth_z); // v27
        position.z = mul_legacy_flat(ray.z, depth_z); // v31
        position.x = mul_legacy_flat(ray.x, depth_z); // v33
        g_quad[thread * 6u] = normal.x;
        g_quad[thread * 6u + 1u] = normal.y;
        g_quad[thread * 6u + 2u] = normal.z;
        g_quad[thread * 6u + 3u] = position.x;
        g_quad[thread * 6u + 4u] = position.y;
        g_quad[thread * 6u + 5u] = position.z;
    }

    // Every thread: the cache and the quads' values are there behind this.
    GroupMemoryBarrierWithGroupSync();

    if (work)
    {
        // 0x528-0x660.
        Texture2D<float4> hits = ResourceDescriptorHeap[table_slot(t1, 0x40u)];
        const float4 hit = hits.Load(int3(tx, ty, 0)); // v22..v25
        const uint2 jitter = PASS.Load2(AT(PASS, 0x200u)); // s6, s7
        const uint even_y = py & ~1u; // v10
        const uint even_x = px & ~1u; // v12
        const uint k = 0x0019660du;
        const uint c = 0x3c6ef35fu;
        uint h1 = even_y * k + c;         // v11
        uint h2 = (h1 + even_x) * k + c;  // v15
        h1 = h2 * k + h1;
        h1 = (h1 >> 16u) ^ h1;
        h2 = ((h2 >> 16u) ^ h2) + h1 * k;
        h1 = h2 * k + h1;
        h2 = ((h2 >> 16u) ^ h2) + jitter.x;
        h1 = ((h1 >> 16u) ^ h1) + jitter.y;
        // The pixel its texel was traced at, or every pixel when the two sizes are one.
        const bool own = ((px == ((h2 & 1u) | even_x)) && (py == ((h1 & 1u) | even_y))) || (sizes.x == traced_size.x);
        const uint cache_x = uint(tx) - origin_x; // v12
        const uint cache_y = uint(ty) - origin_y; // v11
        const float3 plane = asfloat(SCENE.Load3(AT(SCENE, 0xa0u))); // s12, s13, s14
        const float hit_plane = fmad(plane.z, hit.w, fmad(plane.x, hit.y, mul_legacy_flat(plane.y, hit.z))); // v10

        // 0x664-0x68c: its own texel.
        float3 own_ycc = float3(0.0f, 0.0f, 0.0f); // v29, v30, v15
        if (own)
        {
            const uint entry = min(cache_x * 16u + cache_y, 255u);
            own_ycc = float3(g_colour[entry * 3u], g_colour[entry * 3u + 1u], g_colour[entry * 3u + 2u]);
        }
        const bool own_traced = lg0(own_ycc.x) || lg0(own_ycc.y) || lg0(own_ycc.z); // s[6:7] from 0xc44

        // 0x6c4-0xc1c: the 5 x 5 texels around it.
        const uint here = narrow(float(int(px))) | (narrow(float(int(py))) << 16u); // v38
        float3 sum = float3(0.0f, 0.0f, 0.0f);     // v36, v35, v26
        float3 squares = float3(0.0f, 0.0f, 0.0f); // v34, v33, v32
        uint weights = 0u;                         // v31, a half
        for (int column = -2; column <= 2; column++)
        {
            const uint first = ((uint(column) + cache_x) << 4u) + cache_y;
            for (int row = -2; row <= 2; row++)
            {
                const uint entry = min(first + uint(row), 255u);
                const float3 t = float3(g_colour[entry * 3u], g_colour[entry * 3u + 1u], g_colour[entry * 3u + 2u]);
                if (lg0(t.x) || lg0(t.y) || lg0(t.z))
                {
                    const uint at = g_position[entry];
                    const uint off_x = narrow(fadd(wide(at), fneg(wide(here))));
                    const uint off_y = narrow(fadd(wide(at >> 16u), fneg(wide(here >> 16u))));
                    const uint square_x = narrow(fmul(wide(off_x), wide(off_x)));
                    const uint square_y = narrow(fmul(wide(off_y), wide(off_y)));
                    const uint distance2 = narrow(fadd(wide(square_x), wide(square_y)));
                    const uint spread_half = narrow(fmad(wide(distance2), 5.0f, 1.0f));
                    const float weight = wide(narrow(rcp_(wide(spread_half))));
                    sum.x = fmad(weight, t.x, sum.x);
                    sum.y = fmad(weight, t.y, sum.y);
                    sum.z = fmad(weight, t.z, sum.z);
                    squares.x = fmad(fmul(t.x, t.x), weight, squares.x);
                    squares.y = fmad(fmul(t.y, t.y), weight, squares.y);
                    squares.z = fmad(fmul(t.z, t.z), weight, squares.z);
                    weights = narrow(fadd(weight, wide(weights)));
                }
            }
        }

        // 0xc20-0xd1c.
        const float total = wide(weights);         // v11 at 0xc28
        const float inv_total = rcp_(total);       // v39
        const float3 mean = float3(mul_legacy_flat(inv_total, sum.x), mul_legacy_flat(inv_total, sum.y), mul_legacy_flat(inv_total, sum.z)); // v11, v8, v12
        const float3 deviation = float3(
            sqrt_(abs(fmad(inv_total, squares.x, fneg(fmul(mean.x, mean.x))))),  // v17
            sqrt_(abs(fmad(inv_total, squares.y, fneg(fmul(mean.y, mean.y))))),  // v16
            sqrt_(abs(fmad(inv_total, squares.z, fneg(fmul(mean.z, mean.z)))))); // v18
        const bool from_mean = (0.0f < total) && !own_traced; // s[8:9] at 0xccc
        float3 current = from_mean ? mean : own_ycc;          // v13, v15, v14

        // The mirror's two tangents (0xc2c, 0xc48, 0xc7c, 0xcc4-0xd0c, 0xea0, 0xeb0, 0xecc).
        const float sign_z = select(0.0f <= normal.z, 1.0f, -1.0f);            // v28
        const float inv_lift = rcp_(fmad(normal_inv, normal_z, sign_z));       // v37
        const float lifted_y = mul_legacy_flat(normal.y, inv_lift);            // v17 at 0xc7c
        const float cross = mul_legacy_flat(lifted_y, normal.x);               // v32
        const float3 tangent2 = float3(cross, fsub(mul_legacy_flat(lifted_y, normal.y), sign_z), normal.y); // v32, v29, v21
        const float sign_x = mul_legacy_flat(normal.x, sign_z);                // v28 at 0xeb0
        const float3 tangent1 = float3(fmad(mul_legacy_flat(normal.x, inv_lift), sign_x, -1.0f), mul_legacy_flat(cross, sign_z), sign_x); // v36, v30, v28

        Texture2D<uint4> classes = ResourceDescriptorHeap[table_slot(t0, 0x700u)];
        const uint class_now = classes.Load(int3(int(px), int(py), 0)).y & 7u; // v0

        // 0xd20-0xe90: the curvature, where the quad's three others have work to store.
        float curvature = 0.0f; // v34
        if (g_valid[thread ^ 1u] != 0u && g_valid[thread ^ 2u] != 0u && g_valid[thread ^ 3u] != 0u)
        {
            const float2 across = quad_change(normal, position, thread ^ 1u);
            const float2 down = quad_change(normal, position, thread ^ 2u);
            const float2 diagonal = quad_change(normal, position, thread ^ 3u);
            curvature = mul_legacy_flat(across.x, across.y);
            curvature = fmad(down.x, down.y, curvature);
            curvature = fmad(diagonal.x, diagonal.y, curvature);
            curvature = mul_legacy_by(curvature, asfloat(0x3eaaaaabu));
        }

        // 0xe9c-0xff8: the hit point, and where its mirror image is seen from here.
        const float3 offset = asfloat(PASS.Load3(AT(PASS, 0x1e0u))); // s8, s9, s10
        Projection last;
        last.c0 = asfloat(SCENE.Load4(AT(SCENE, 0x1a0u)));
        last.c1 = asfloat(SCENE.Load4(AT(SCENE, 0x1b0u)));
        last.c2 = asfloat(SCENE.Load4(AT(SCENE, 0x1c0u)));
        last.c3 = asfloat(SCENE.Load4(AT(SCENE, 0x1d0u)));
        const float hit_distance = asfloat(asuint(hit.x) & 0x7fffffffu); // v22
        float hit_normal = mul_legacy_flat(hit.z, normal.y);             // v37
        hit_normal = fmad(hit.y, normal.x, hit_normal);
        hit_normal = twice(fmad(hit.w, normal.z, hit_normal));
        const float curvature2 = fadd(curvature, curvature);
        const float inv_ray = rsq_(fmad(ray.z, ray.z, fmad(ray.x, ray.x, fmul(ray.y, ray.y)))); // v35
        const float3 turned = float3(fmad(normal.x, fneg(hit_normal), hit.y), fmad(normal.y, fneg(hit_normal), hit.z), fmad(normal.z, fneg(hit_normal), hit.w)); // v39, v40, v37
        float view_normal = mul_legacy_flat(mul_legacy_flat(inv_ray, ray.y), normal.y); // v38
        view_normal = fmad(mul_legacy_flat(inv_ray, ray.x), normal.x, view_normal);
        view_normal = twice(fmad(mul_legacy_flat(inv_ray, ray.z), normal.z, view_normal));
        const float3 mirrored = float3(
            fmad(inv_ray, ray.x, fneg(mul_legacy_flat(view_normal, normal.x))),  // v41
            fmad(inv_ray, ray.y, fneg(mul_legacy_flat(view_normal, normal.y))),  // v42
            fmad(inv_ray, ray.z, fneg(mul_legacy_flat(view_normal, normal.z)))); // v35
        // The point the candidates are measured against (v23, v27, v25).
        const float3 target = float3(
            fmad(mirrored.x, hit_distance, fadd(offset.x, fsub(position.x, hit.y))),
            fmad(mirrored.y, hit_distance, fadd(offset.y, fsub(position.y, hit.z))),
            fmad(mirrored.z, hit_distance, fadd(offset.z, fsub(position.z, hit.w))));
        const float3 reach = float3(mul_legacy_flat(mirrored.x, hit_distance), mul_legacy_flat(mirrored.y, hit_distance), mul_legacy_flat(mirrored.z, hit_distance)); // v41, v44, v44
        float along_normal = mul_legacy_flat(reach.x, normal.x);   // v38
        float along_1 = mul_legacy_flat(reach.x, tangent1.x);      // v43
        float along_2 = mul_legacy_flat(reach.x, tangent2.x);      // v41
        along_normal = fmad(normal.y, reach.y, along_normal);
        along_1 = fmad(tangent1.y, reach.y, along_1);
        along_2 = fmad(tangent2.y, reach.y, along_2);
        along_normal = fmad(normal.z, reach.z, along_normal);
        along_1 = fmad(tangent1.z, reach.z, along_1);
        along_2 = fmad(tangent2.z, reach.z, along_2);
        const float thin = rcp_(fmad(curvature2, along_normal, 1.0f)); // v34
        along_1 = mul_legacy_flat(thin, along_1);
        along_2 = mul_legacy_flat(thin, along_2);
        along_normal = mul_legacy_flat(along_normal, thin);
        float3 image = float3(mul_legacy_flat(along_1, tangent1.x), mul_legacy_flat(along_1, tangent1.y), mul_legacy_flat(along_1, tangent1.z)); // v36, v30, v28
        image.x = fmad(along_2, tangent2.x, image.x);
        image.y = fmad(along_2, tangent2.y, image.y);
        image.z = fmad(along_2, tangent2.z, image.z);
        image.x = fmad(fneg(along_normal), normal.x, image.x);
        image.y = fmad(fneg(along_normal), normal.y, image.y);
        image.z = fmad(fneg(along_normal), normal.z, image.z);
        image.x = fsub(fadd(image.x, position.x), turned.x); // v32
        image.y = fsub(fadd(image.y, position.y), turned.y); // v29
        image.z = fsub(fadd(image.z, position.z), turned.z); // v28

        // 0xffc-0x17fc: the three candidates; the nearest (v24) and its pixel (v29, v28; a
        // candidate after the first keeps its y negated).
        Texture2D<float4> old_depths = ResourceDescriptorHeap[table_slot(t1, 0x120u)];
        Texture2D<float4> old_normals = ResourceDescriptorHeap[table_slot(t1, 0x140u)];
        Rays rays;
        rays.x = asfloat(PASS.Load3(AT(PASS, 0x1b0u)));
        rays.y = asfloat(PASS.Load3(AT(PASS, 0x1c0u)));
        rays.z = asfloat(PASS.Load3(AT(PASS, 0x1d0u)));
        float nearest = asfloat(0x7f7fffffu);
        int2 best = int2(-1, -1);
        const int2 first_at = pixel_of(last, image, sizes.x, sizes.y); // v30, v31
        if (on_screen(first_at, sizes.x, sizes.y))
        {
            nearest = asfloat(asuint(candidate(first_at, target, rays, sizes.zw, old_normals, old_depths, false)) & 0x7fffffffu);
            best = first_at;
        }
        // 0x12b4-0x1544: through the motion vector.
        Texture2D<float4> motions = ResourceDescriptorHeap[table_slot(t0, 0x840u)];
        const float2 motion = motions.Load(int3(int(px), int(py), 0)).xy;
        const int2 second_at = int2(
            int(rndne_(fmad(fmad(motion_scale.x, motion.x, uvx), sizes.x, -0.5f))),
            int(rndne_(fmad(fmad(motion_scale.y, motion.y, uvy), sizes.y, -0.5f))));
        if (on_screen(second_at, sizes.x, sizes.y))
        {
            const float d = abs(candidate(second_at, target, rays, sizes.zw, old_normals, old_depths, false));
            const bool nearer = d < nearest;
            nearest = hmin(d, nearest);
            best = nearer ? int2(second_at.x, 0 - second_at.y) : best;
        }
        // 0x1548-0x17fc: through the plain mirror.
        const float behind_mirror = fadd(hit_distance, depth_z); // v30
        const float3 third_from = float3(mul_legacy_flat(ray.x, behind_mirror), mul_legacy_flat(ray.y, behind_mirror), mul_legacy_flat(ray.z, behind_mirror));
        const int2 third_at = pixel_of(last, third_from, sizes.x, sizes.y); // v19, v20
        if (on_screen(third_at, sizes.x, sizes.y))
        {
            const float d = abs(candidate(third_at, target, rays, sizes.zw, old_normals, old_depths, true));
            const bool nearer = d < nearest;
            nearest = hmin(d, nearest);
            best = nearer ? int2(third_at.x, 0 - third_at.y) : best;
        }

        // 0x1800-0x1b48: the history at the nearest candidate.
        const int2 at = int2(max(best.x, 0 - best.x), max(best.y, 0 - best.y)); // v19, v20
        Texture2D<float4> history = ResourceDescriptorHeap[table_slot(t1, 0x100u)];
        float3 old = history.Load(int3(at, 0)).rgb; // v25, v26, v27
        uint old_word = 0u;     // v23
        uint same = 0u;         // v32
        uint old_behind = 0u;   // v31
        uint trust = 0x3c00u;   // v30, a half: 1
        if (best.x != -1 && (lg0(old.r) || lg0(old.g) || lg0(old.b)))
        {
            const float old_depth = old_depths.Load(int3(at, 0)).x;             // v29
            const float tolerance = mul_legacy_by(hmax(asfloat(0x3727c5acu), depth_z), asfloat(0x3e19999au)); // v33
            const float before_plane = fsub(fneg(depth_z), hit_plane);           // v31
            const float plane_bias = asfloat(PASS.Load(AT(PASS, 0x304u)));       // s24
            const uint history_word = table_word(t0, 0x440u);
            ByteAddressBuffer history_scales = ResourceDescriptorHeap[raw_view_slot(history_word)];
            const float history_scale = asfloat(history_scales.Load(raw_at(raw_view_base(history_word), 0u))); // s4
            Texture2D<uint4> old_words = ResourceDescriptorHeap[table_slot(t1, 0xa0u)];
            old_word = old_words.Load(int3(at, 0)).x;
            const float3 old_ycc = to_ycocg(old, history_scale, exposure); // v10, v26, v27
            const float on_plane = fadd(plane_bias, fadd(before_plane, abs(old_depth))); // v25
            const float on_surface = fsub(abs(old_depth), depth_z);                      // v1
            old_behind = (0.0f > old_depth) ? 1u : 0u;
            const float gap = hmin(abs(on_surface), abs(on_plane));
            const uint same_class = (class_now == ((old_word >> 13u) & 7u)) ? 1u : 0u;
            same = (gap < tolerance) ? same_class : 0u;
            // 0x19bc: the first candidate (the others' y is negative, or 0).
            if (best.y > -1)
            {
                const float4 old_packed = old_normals.Load(int3(at, 0)); // v33..v36
                float oz, ol;
                const float3 old_normal = normal_of(old_packed.rgb, oz, ol);
                float facing = mul_legacy_flat(normal.y, old_normal.y); // v21
                facing = fmad(normal.x, old_normal.x, facing);
                const float rougher = fadd(asfloat(0xbca3d70au), abs(fsub(roughness, old_packed.a))); // v7
                facing = fmad(normal.z, old_normal.z, facing);
                // (v_cmp_class of the literal -50 for an infinity picks -50.)
                const float by_roughness = clamp01(fmul(asfloat(0xc2480000u), rougher));                                   // v1
                const float by_normal = clamp01(mul_legacy_by(fadd(asfloat(0xbf7d70a4u), facing), asfloat(0x42c8000du))); // v6
                trust = narrow(fmad(by_roughness, by_normal, 0.0f));
                // 0x1b08: a hit distance other than 10000.
                if ((asfloat(0x461c4000u) < hit_distance) || (asfloat(0x461c4000u) > hit_distance))
                {
                    const float rough = clamp01(mul_legacy_by(roughness, 5.0f));            // v1
                    const float far = fadd(asfloat(0xbd4ccccdu), nearest);                  // v6
                    const uint rest = narrow(fsub(1.0f, wide(trust)));                      // v7
                    const uint more = narrow(clamp01(fmad(fadd(far, rough), asfloat(0x3f86bca2u), 0.0f))); // v1
                    trust = narrow(fmad(wide(more), wide(rest), wide(trust)));
                }
            }
            old = old_ycc;
        }

        // 0x1b4c-0x1db0: the spread, the frames counted, and the history blended in.
        float spread = mul_legacy_flat(exposure, deviation.x); // v1
        uint frames = 1u;                                      // v6
        float3 result = mean;                                  // v11, v8, v12
        const float spread_floor = asfloat(PASS.Load(AT(PASS, 0x284u)));
        if (same == 0u || PASS.Load(AT(PASS, 0x274u)) == 0u)
        {
            spread = hmax(hmax(spread, asfloat(0x3ecccccdu)), spread_floor);
            spread = hmax(asfloat(PASS.Load(AT(PASS, 0x194u))), spread);
        }
        else
        {
            const int most = min(int(PASS.Load(AT(PASS, 0x80u))), 31); // s12
            uint counted = uint(most);                                 // v6
            float old_spread = 0.0f;                                   // v7
            if (old_behind == 0u)
            {
                const uint old_frames = (old_word >> 10u) & 7u;
                old_spread = mul_legacy_by(float(old_word & 0x7fu), asfloat(0x3c010204u));
                counted = (old_frames == 0u) ? uint(most) : old_frames;
            }
            const int now = min(most, int(counted + 1u));
            frames = uint(now);
            const uint trust_1 = narrow(fmad(wide(trust), 1.0f, 1.0f)); // v21
            const uint trust_2 = narrow(fmad(wide(trust), 2.0f, 2.0f)); // v22
            const float away = fsub(old.x, mean.x);                     // v23
            const float band = fmad(wide(trust_2), 1.0f, fneg(wide(trust_1)));        // v22
            const float beyond = fmad(fneg(wide(trust_1)), deviation.x, abs(away));    // v21
            spread = fmad(asfloat(0x3f666666u), fsub(old_spread, spread), spread);
            const float inv_band = rcp_(mul_legacy_flat(band, deviation.x));
            const int steps = min(most, int(1u << (uint(now - 1) & 31u)));              // v10
            const float longest = fsub(1.0f, rcp_(float(steps)));
            const float keep = own_traced ? longest : asfloat(0x3f7ae148u);             // v23
            const float fits = clamp01(fadd(mul_legacy_flat(fneg(beyond), inv_band), 1.0f)); // v10
            const float share = hmax(0.25f, mul_legacy_flat(fits, keep));               // v7
            if (PASS.Load(AT(PASS, 0xa0u)) != 0u)
            {
                // 0x1c90-0x1d58: the history clamped to the neighbourhood, less so near its pixel.
                const float2 widths = asfloat(PASS.Load2(AT(PASS, 0x88u))); // s4, s5
                const float from_y = fmad(fadd(0.5f, float(at.y)), sizes.w, fneg(uvy)); // v5
                const float from_x = fmad(sizes.z, fadd(0.5f, float(at.x)), fneg(uvx)); // v4
                const float wider = clamp01(fadd(spread, spread));                      // v19
                const float moved = sqrt_(fmad(from_x, from_x, fmul(from_y, from_y)));  // v5
                const float width = fmad(fsub(widths.y, widths.x), wider, widths.x);    // v23
                const float3 top = float3(fmad(width, deviation.x, mean.x), fmad(width, deviation.y, mean.y), fmad(width, deviation.z, mean.z));
                const float3 bottom = float3(fmad(fneg(width), deviation.x, mean.x), fmad(fneg(width), deviation.y, mean.y), fmad(fneg(width), deviation.z, mean.z));
                const float still = clamp01(fadd(mul_legacy_by(fneg(moved), 50.0f), 1.0f)); // v4
                const float3 held = float3(med3_flat(old.x, bottom.x, top.x), med3_flat(old.y, bottom.y, top.y), med3_flat(old.z, bottom.z, top.z));
                const float loose = mul_legacy_flat(still, fits); // v18
                old.y = fmad(fsub(old.y, held.y), loose, held.y);
                old.x = fmad(loose, fsub(old.x, held.x), held.x);
                old.z = fmad(fsub(old.z, held.z), loose, held.z);
            }
            current.z = fmad(fsub(old.z, current.z), share, current.z);
            current.y = fmad(fsub(old.y, current.y), share, current.y);
            current.x = fmad(fsub(old.x, current.x), share, current.x);
            result = current;
        }

        // 0x1db4-0x1f40: the two stores, for a pixel whose word is set and has no bit 2.
        if (!(mask_none || mask_bit2))
        {
            const float red = fsub(fadd(result.y, result.x), result.z);  // v11
            const float green = fadd(result.z, result.x);                // v5
            const float blue = fsub(fsub(result.x, result.y), result.z); // v7
            float luma = mul_legacy_by(green, LUMA_G);
            luma = fmad(LUMA_R, red, luma);
            luma = fmad(LUMA_B, blue, luma);
            const float back = rcp_(fmad(fneg(luma), exposure, 1.0f));
            const uint out_word = table_word(t0, 0x2c0u);
            ByteAddressBuffer out_scales = ResourceDescriptorHeap[raw_view_slot(out_word)];
            const float out_scale = asfloat(out_scales.Load(raw_at(raw_view_base(out_word), 4u))); // s4
            const float r = mul_legacy_flat(out_scale, mul_legacy_flat(back, red));
            const float g = mul_legacy_flat(out_scale, mul_legacy_flat(back, green));
            const float b = mul_legacy_flat(out_scale, mul_legacy_flat(back, blue));
            const bool as_word = PASS.Load(AT(PASS, 0x2a0u)) != 0u;
            float4 stored = float4(r, g, b, 0.0f);
            if (as_word)
            {
                // 0x1e38-0x1ec0: three 9-bit mantissas under one 5-bit exponent.
                const float r9 = clamp_lit(r, 0.0f, asfloat(0x477f8000u));
                const float g9 = clamp_lit(g, 0.0f, asfloat(0x477f8000u));
                const float b9 = clamp_lit(b, 0.0f, asfloat(0x477f8000u));
                const float greatest = hmax(hmax(hmax(asfloat(0x37800000u), r9), g9), b9);
                const uint exponent = (asuint(greatest) + 0x07804000u) & 0x7f800000u;
                const uint g_bits = asuint(fadd(asfloat(exponent), g9)) << 9u;
                const uint r_bits = asuint(fadd(asfloat(exponent), r9)) & 0x1ffu;
                const uint b_bits = (asuint(fadd(asfloat(exponent), b9)) << 18u) | ((exponent << 4u) + 0x10000000u);
                stored = asfloat(b_bits | g_bits | r_bits).xxxx;
            }
            RWTexture2D<float4> colours = ResourceDescriptorHeap[table_slot(t1, as_word ? 0x240u : 0x200u)];
            colours[uint2(px, py)] = stored;

            const float spread_01 = clamp01(hmax(spread, spread));
            const uint word = (min(7u, frames) << 10u) | (class_now << 13u) | uint(mul_legacy_by(spread_01, 127.0f));
            RWTexture2D<float4> words = ResourceDescriptorHeap[table_slot(t1, 0x220u)];
            words[uint2(px, py)] = asfloat(word).xxxx;
        }

        // 0x1f44-0x1fa4: the group's flag.
        if (!mask_bit2)
        {
            const float rough = clamp01(mul_legacy_by(fadd(asfloat(0xbc23d70au), roughness), 200.0f));
            if (spread_floor < mul_legacy_flat(rough, spread))
            {
                g_flag = 1u;
            }
        }
    }

    // Every thread: the flag is there behind this.
    GroupMemoryBarrierWithGroupSync();

    // 0x1fac-0x20a4: thread 0 reserves the group's entry.
    if (thread == 0u)
    {
        const uint flag = g_flag;
        if (!(PASS.Load(AT(PASS, 0x288u)) != 0u && flag == 0u))
        {
            const uint counter_word = table_word(t1, 0x1c0u);
            RWByteAddressBuffer counter = ResourceDescriptorHeap[raw_rw_view_slot(counter_word)];
            uint before;
            counter.InterlockedAdd(raw_at(raw_view_base(counter_word), 0u), 1u, before);
            const uint tiles_a_row = uint(mul_legacy_by(sizes.x, 0.125f));
            const uint entry = (flag << 24u) | (tiles_a_row * (py >> 3u) + (px >> 3u));
            RWBuffer<float4> list = ResourceDescriptorHeap[table_slot(t1, 0x1e0u)];
            list[min(before, ELEMENT_INDEX_MAX)] = asfloat(entry).xxxx;
        }
    }
}
