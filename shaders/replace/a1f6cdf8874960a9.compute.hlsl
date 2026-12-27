// a1f6cdf8874960a9, compute: CS_DistanceWindowEmissivesCulling. Which of the lit windows of far buildings are drawn: a thread a
// window, the ones that may be seen are put on a list, and their number into two draws' arguments.
//
// Written from the console listing. A window is a corner with two edges (half floats) and stands on a building's record, which
// gives how far its light reaches out of the wall. A thread
//   - widens the window with the distance, as the draw will (so that far windows do not flicker): two widened quads, one
//     pushed out of the wall; their box, and the ball around it, in the camera's space;
//   - asks, as far as the pass wants it: is the ball inside the pass's ball or box, does it touch a cone, is it in front of
//     the pass's planes, inside its six-sided room, and is it hidden behind last frame's depth (one of two pyramids);
//   - if it may be seen, takes a place on the list and writes the window's number there.
//
// What it does differently from the translation, and why the output is the console's:
//   1. A console wave is 64 threads; here a group is two waves of 32, each of which counts its own windows and takes its places
//      with one addition to each of the two counters. The console does the same for 64 at a time; the order of the groups on the
//      list is open there too, so the list is compared as a set and the counters as numbers. The translation makes the 64
//      out of two waves with group memory: 20 barriers, here none.
//   2. The pass's record, the camera's constants, the window and its building are read at the beginning, not each where a
//      branch first needs it: about six reads behind one another in a thread for about twenty. The first six planes come with them.
//      Where a window is on the screen is worked out only for the ones that are still in when it is asked.
//   3. A window without a building, or beyond the number of windows, leaves at once. In the translation it goes on with
//      values that nobody reads.
// Every float operation is the translation's own, in its order and with its rounding (console_float.hlsli).
//
// Compared without a card, with the compiler's output and the translation both executed: windows one by one in both forms, and whole
// groups with their waves and barriers: the same windows, the same counts, places without a gap. (The cone's question was put to its
// bits after that.) The comparison on a card, and the time: owed.
#include "view_heap_layout.hlsli"
#include "table_constants.hlsli"

LARP_DIRECT_VIEW(128, 1, 6, 416);       // table 1 +0xc0: the camera
LARP_DIRECT_VIEW(129, 1, 5, 48);        // table 1 +0xa0: how windows grow with the distance

#include "table_views.hlsli"
#include "console_float.hlsli"

// ud[1]: x, y the tables' places; z how many windows; w where the pass's record begins. ud[2].y the first group.
cbuffer UserData : register(b0, space0) { uint4 ud[3]; };

#define lmul mul_legacy_flat
#define lmulk mul_legacy_k
#define lmul_minus_k mul_legacy_minus_k

static const uint LOOP_GUARD = 4096u;                           // the translation's bound on every loop
static const uint WINDOW_BYTES = 28u, BUILDING_BYTES = 28u;
static const uint PLANES_AHEAD = 6u;                            // so many planes are read before their number is known: a view has six

struct Bytes { ByteAddressBuffer view; uint first; };
Bytes buffer_view(uint word)
{
    Bytes b;
    b.view = ResourceDescriptorHeap[raw_view_slot(word)];
    b.first = raw_view_base(word);
    return b;
}
Bytes constants_view(uint word)
{
    Bytes b;
    b.view = ResourceDescriptorHeap[constants_slot(word)];
    b.first = constants_base(word);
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
uint  u1(Bytes b, uint offset) { return b.view.Load(raw_at(b.first, offset)); }
uint2 u2(Bytes b, uint offset) { return b.view.Load2(raw_at(b.first, offset)); }
uint3 u3(Bytes b, uint offset) { return b.view.Load3(raw_at(b.first, offset)); }
uint4 u4(Bytes b, uint offset) { return b.view.Load4(raw_at(b.first, offset)); }
float4 f4(Bytes b, uint offset) { return asfloat(u4(b, offset)); }

uint bits(uint x, uint first, uint count) { return (x >> first) & ((1u << count) - 1u); }
int sbits(uint x, uint first, uint count) { return int(x << (32u - first - count)) >> int(32u - count); }
// v_max_f32 of 0 and a value: of the two zeros +0, of a NaN 0.
float max_zero(float x) { precise float r = max(0.0f, x); return select((asuint(x) & 0x7fffffffu) == 0u, 0.0f, r); }


// How deep a place lies in the pass's cone, which opens along an axis from a point.
float in_cone(float3 from, float4 cone, float3 axis)
{
    const float along = fmad(axis.z, from.z, fmad(axis.x, from.x, lmul(axis.y, from.y)));
    const float3 beside = float3(fmad(fneg(along), axis.x, from.x), fmad(fneg(along), axis.y, from.y), fmad(fneg(along), axis.z, from.z));
    const float t = clamp01(fmul(max_zero(fsub(along, cone.y)), cone.x));
    const float squared = fmul(t, t);
    const float s = clamp01(fmul(fmad(lmul(squared, fsub(cone.z, cone.w)), fadd(fmul(-2.0f, t), 3.0f), cone.w), sqrt_(fmad(beside.z, beside.z, fmad(beside.x, beside.x, fmul(beside.y, beside.y))))));
    return fmad(fneg(fmul(s, s)), fmad(s, -2.0f, 3.0f), 1.0f);                                                // 1 on the axis, 0 at the side and beyond
}

// Is a place on the screen hidden behind the depths of a pyramid's level in which it covers two texels at most?
struct Corner { float a, b, c, d; };
Corner depths_of(uint word, float2 at, float2 size)
{
    Texture2D<float4> pyramid = ResourceDescriptorHeap[min(word & 0x7ffffffu, TITLE_LIMIT)];
    uint3 whole;
    pyramid.GetDimensions(0u, whole.x, whole.y, whole.z);
    const uint shape = bits(whole.x - 1u, 2u, 14u) | ((whole.y - 1u) << 14u);
    const uint levels = 0x90000facu | ((whole.z - 1u) << 16u);
    const uint base = bits(levels, 12u, 4u);
    const float across = lmul(float(int((((bits(whole.x - 1u, 0u, 2u) | (shape << 2u)) & 65535u) + 1u) >> base)), size.x), down = lmul(float(int((bits(shape, 14u, 16u) + 1u) >> base)), size.y);
    const float last = fadd(-1.0f, float(bits(levels, 16u, 4u) + 1u));
    const float wanted = float(uint(ceil(log2_(vmax(across, down)))));
    const uint level = uint(vmin(wanted, last));
    uint3 here;
    pyramid.GetDimensions(level, here.x, here.y, here.z);
    const float2 edge = float2(fadd(-1.0f, float(int(here.x))), fadd(-1.0f, float(int(here.y))));
    const uint2 low = uint2(uint(med3_flat(lmul(float(int(here.x)), at.x), 0.0f, edge.x)), uint(med3_flat(lmul(float(int(here.y)), at.y), 0.0f, edge.y))), high = uint2(uint(med3_flat(lmul(float(int(here.x)), fadd(size.x, at.x)), 0.0f, edge.x)), uint(med3_flat(lmul(float(int(here.y)), fadd(size.y, at.y)), 0.0f, edge.y)));
    Corner c;
    c.a = pyramid.Load(int3(low.x, high.y, level)).x;
    c.b = pyramid.Load(int3(high.x, high.y, level)).x;
    c.c = pyramid.Load(int3(low.x, low.y, level)).x;
    c.d = pyramid.Load(int3(high.x, low.y, level)).x;
    return c;
}

bool seen(uint window)
{
    const uint tables = ud[1].x, more = ud[1].y, record = ud[1].w;
    const Bytes windows = buffer_view(table_word(more, 0x20u)), buildings = buffer_view(table_word(more, 0u));
    const Bytes asks = buffer_view(table_word(tables, 0x500u)), sizes = buffer_view(table_word(more, 0x40u));
#ifdef LARP_DIRECT_CONSTANTS
    const Bytes camera = direct_view(larp_direct_128), growth = direct_view(larp_direct_129);
#else
    const Bytes camera = constants_view(table_word(more, 0xc0u)), growth = constants_view(table_word(more, 0xa0u));
#endif
    // the window, and what the pass asks
    const uint4 w0 = u4(windows, window * WINDOW_BYTES);
    const uint3 w1 = u3(windows, window * WINDOW_BYTES + 16u);
    const uint what = u1(asks, record + 276u), how = u1(asks, record + 888u);
    const float2 over_depth = asfloat(u2(asks, record + 280u));       // a depth's scale (1: the picture has no perspective), and how far to pull it forward
    const float4 room = f4(asks, record + 488u);                     // the pass's ball
    const float wide = asfloat(u1(asks, record + 968u));             // over 1 with the outer ball
    const float4 cone = f4(asks, record + 952u);
    const float3 axis = asfloat(u3(asks, record + 940u));
    const uint plane_count = u1(asks, record + 4u), wall_count = u1(asks, record + 884u);
    const float outward = asfloat(u1(asks, record));
    const uint2 pyramids = u2(asks, record + 924u);
    float4 planes[PLANES_AHEAD];
    [unroll] for (uint a = 0u; a < PLANES_AHEAD; a++) planes[a] = f4(asks, record + 8u + (a << 4u));
    const float4 toward = f4(camera, 160u), middle = f4(camera, 192u);
    const uint4 cell_words = u4(camera, 208u);                       // the camera's cell of 32: its rest, and two whole numbers of 16 bits
    const float4 v0 = f4(camera, 0u), v1 = f4(camera, 16u), v2 = f4(camera, 32u), v3 = f4(camera, 48u);
    const float4 s0 = f4(camera, 64u), s1 = f4(camera, 80u), s2 = f4(camera, 96u), s3 = f4(camera, 112u);
    const float4 grow = f4(growth, 0u), steps = f4(growth, 16u);
    const float grow_more = asfloat(u1(growth, 36u));
    const float lens = asfloat(u1(sizes, 72u));

    const uint building = w1.z & 0xff00ffffu;
    const uint3 b = u3(buildings, building * BUILDING_BYTES + 12u);
    if (b.z == 0xffffffffu)
        return false;
    if (int(what) < 0)
        return true;
    const float3 corner = asfloat(w0.xyz), cell = asfloat(cell_words.xyz);
    // its two edges, and the direction out of the wall
    const float3 e = float3(f16tof32(w0.w), f16tof32(w0.w >> 16u), f16tof32(w1.x)), g = float3(f16tof32(w1.x >> 16u), f16tof32(w1.y), f16tof32(w1.y >> 16u));
    const float3 both = float3(fmad(e.x, 1.0f, g.x), fmad(g.y, 1.0f, e.y), fmad(g.z, 1.0f, e.z));
    const float3 n = float3(fmad(g.z, e.y, fneg(fmad(g.y, e.z, 0.0f))), fmad(g.x, e.z, fneg(fmad(g.z, e.x, 0.0f))), fmad(g.y, e.x, fneg(fmad(e.y, g.x, 0.0f))));
    const float over_n = rsq_(fmad(n.z, n.z, fmad(n.x, n.x, fmul(n.y, n.y))));
    const float3 wall = float3(lmul(over_n, n.x), lmul(over_n, n.y), lmul(over_n, n.z));
    const float3 half_way = float3(lmulk(both.x, 0.5f), lmulk(both.y, 0.5f), lmulk(both.z, 0.5f));
    // how far away it is, and with that how much wider it is drawn
    const float far = fmad(toward.z, fsub(fmad(both.z, -0.5f, fneg(corner.z)), middle.z), fmad(toward.x, fsub(fmad(both.x, -0.5f, fneg(corner.x)), middle.x), lmul(toward.y, fsub(fmad(both.y, -0.5f, fneg(corner.y)), middle.y))));
    const float ratio = lmul(far, rcp_(lmul(lens, s1.y)));
    const float wider = med3_flat(ratio, 1.0f, 4.0f);
    const float out_by = f16tof32(b.x);
    const float out_wider = fmad(wider, out_by, 0.0f);
    const float second = fmad(fmad(grow.w, clamp01(fmul(fsub(far, steps.z), rcp_(fsub(steps.w, steps.z)))), fmad(grow.z, clamp01(fmul(fsub(far, steps.y), rcp_(fsub(steps.z, steps.y)))), fmad(grow.y, clamp01(fmul(fsub(far, steps.x), rcp_(fsub(steps.y, steps.x)))), grow.x))), wider, grow_more);
    // the two widened quads: their first corners and the ones across
    const float3 p = float3(fmad(out_wider, wall.x, fmad(fadd(-1.0f, wider), half_way.x, corner.x)), fmad(out_wider, wall.y, fmad(fadd(-1.0f, wider), half_way.y, corner.y)), fmad(out_wider, wall.z, fmad(fadd(-1.0f, wider), half_way.z, corner.z)));
    const float3 p_across = float3(fmad(fneg(wider), g.x, fmad(fneg(wider), e.x, p.x)), fmad(fneg(wider), g.y, fmad(fneg(wider), e.y, p.y)), fmad(fneg(wider), g.z, fmad(fneg(wider), e.z, p.z)));
    const float3 q = float3(fmad(fadd(-1.0f, second), half_way.x, fmad(wall.x, out_by, corner.x)), fmad(fadd(-1.0f, second), half_way.y, fmad(wall.y, out_by, corner.y)), fmad(fadd(-1.0f, second), half_way.z, fmad(wall.z, out_by, corner.z)));
    const float3 q_across = float3(fmad(fneg(second), g.x, fmad(fneg(second), e.x, q.x)), fmad(fneg(second), g.y, fmad(fneg(second), e.y, q.y)), fmad(fneg(second), g.z, fmad(fneg(second), e.z, q.z)));
    const float3 high = float3(vmax(vmax(p.x, p_across.x), vmax(q.x, q_across.x)), vmax(vmax(p.y, p_across.y), vmax(q.y, q_across.y)), vmax(vmax(p.z, p_across.z), vmax(q.z, q_across.z))), low = float3(vmin(vmin(p.x, p_across.x), vmin(q.x, q_across.x)), vmin(vmin(p.y, p_across.y), vmin(q.y, q_across.y)), vmin(vmin(p.z, p_across.z), vmin(q.z, q_across.z)));
    const float2 sum = float2(fadd(fadd(high.x, low.x), 0.0f), fadd(fadd(high.y, low.y), 0.0f));
    // the middle of the box, in the world and from the camera (whose place is kept as a cell of 64 and a rest)
    const float2 cells = float2(trunc_(fmul(sum.x, 0.015625f)), trunc_(fmul(sum.y, 0.015625f)));
    const float3 centre = float3(fmul(sum.x, 0.5f), fmul(sum.y, 0.5f), lmulk(fadd(high.z, low.z), 0.5f));
    const float3 from_eye = float3(fmad(32.0f, fsub(cells.x, float(int(sbits(cell_words.w & 65535u, 0u, 16u)))), fmad(-32.0f, cells.x, fmad(fadd(high.x, low.x), 0.5f, fneg(cell.x)))), fmad(32.0f, fsub(cells.y, float(int(sbits(uint(int(cell_words.w) >> 16u) & 65535u, 0u, 16u)))), fmad(-32.0f, cells.y, fmad(fadd(high.y, low.y), 0.5f, fneg(cell.y)))), fmad(fadd(high.z, low.z), 0.5f, fneg(cell.z)));
    const float3 eye = float3(fadd(v3.x, fmad(v2.x, from_eye.z, fmad(v1.x, from_eye.y, lmul(v0.x, from_eye.x)))), fadd(v3.y, fmad(v2.y, from_eye.z, fmad(v1.y, from_eye.y, lmul(v0.y, from_eye.x)))), fadd(v3.z, fmad(v2.z, from_eye.z, fmad(v1.z, from_eye.y, lmul(v0.z, from_eye.x)))));
    const float span2 = fmad(fsub(high.z, low.z), fsub(high.z, low.z), fmad(fsub(high.y, low.y), fsub(high.y, low.y), fmul(fsub(high.x, low.x), fsub(high.x, low.x))));
    const float radius = fmul(sqrt_(span2), 0.5f);
    const float eye2 = fmad(eye.z, eye.z, fmad(eye.y, eye.y, fmul(eye.x, eye.x)));

    // ---- The pass's ball and cone.
    if ((what & 4u) != 0u && !(room.w <= 0.0f))
    {
        const float3 off = float3(fsub(centre.x, room.x), fsub(centre.y, room.y), fsub(centre.z, room.z));
        bool inside = !(sqrt_(fmad(off.z, off.z, fmad(off.x, off.x, fmul(off.y, off.y)))) > fadd(room.w, radius));
        if ((how & 32768u) != 0u)
        {
            // the box itself against the ball, and perhaps the ring between two balls
            const float3 beyond = float3(fmad(fsub(high.x, low.x), -0.5f, abs(fsub(room.x, fadd(high.x, low.x)))), fmad(fsub(high.y, low.y), -0.5f, abs(fsub(room.y, fadd(high.y, low.y)))), fmad(fsub(high.z, low.z), -0.5f, abs(fsub(room.z, fadd(high.z, low.z)))));
            const float gap2 = fmad(max_zero(beyond.z), max_zero(beyond.z), fmad(max_zero(beyond.x), max_zero(beyond.x), fmul(max_zero(beyond.y), max_zero(beyond.y))));
            inside = and(inside, gap2 <= fmul(room.w, room.w));
            if (!(wide >= 1.0f))
            {
                const float inner = lmul(room.w, wide);
                const bool swapped = (what & 512u) != 0u;
                inside = and(inside, select(gap2 > fmul(inner, inner), swapped, !swapped));
            }
        }
        if (!inside)
            return false;
        if (asuint(cone.x) != 0u)                                  // (the console asks the bits: a -0 and a NaN are a cone too)
        {
            // the place of the ball that is nearest to the axis, then the ball's foremost and hindmost; one of them must be in the cone
            const float into = fneg(fmad(axis.z, off.z, fmad(axis.x, off.x, lmul(axis.y, off.y))));
            const float3 aside = float3(fmad(into, axis.x, off.x), fmad(into, axis.y, off.y), fmad(into, axis.z, off.z));
            const float aside2 = fmad(aside.z, aside.z, fmad(aside.x, aside.x, fmul(aside.y, aside.y)));
            const float reach = vmin(sqrt_(aside2), radius);
            const float3 nearest = float3(fmad(reach, fneg(lmul(rsq_(aside2), aside.x)), centre.x), fmad(reach, fneg(lmul(rsq_(aside2), aside.y)), centre.y), fmad(reach, fneg(lmul(rsq_(aside2), aside.z)), centre.z));
            if (0.0f >= in_cone(float3(fsub(nearest.x, room.x), fsub(nearest.y, room.y), fsub(nearest.z, room.z)), cone, axis))
                if (0.0f >= in_cone(float3(fadd(fmad(radius, axis.x, fneg(room.x)), nearest.x), fadd(fmad(radius, axis.y, fneg(room.y)), nearest.y), fadd(fmad(radius, axis.z, fneg(room.z)), nearest.z)), cone, axis))
                    if (!(0.0f < in_cone(float3(fsub(fsub(nearest.x, lmul(axis.x, radius)), room.x), fsub(fsub(nearest.y, lmul(axis.y, radius)), room.y), fsub(fsub(nearest.z, lmul(axis.z, radius)), room.z)), cone, axis)))
                        return false;
        }
    }

    // ---- In front of the planes, and inside of the walls (six to a room).
    {
        bool in_front = true;
        [unroll] for (uint f = 0u; f < PLANES_AHEAD; f++)
        {
            in_front = and(in_front, or(f >= plane_count, fneg(radius) <= fmad(lmul(planes[f].z, outward), centre.z, fmad(planes[f].w, outward, fmad(lmul(planes[f].x, outward), centre.x, lmul(lmul(planes[f].y, outward), centre.y))))));
        }
        [loop] for (uint i = PLANES_AHEAD; i < plane_count && i < LOOP_GUARD && in_front; i++)
        {
            const float4 plane = f4(asks, record + 8u + (i << 4u));
            in_front = fneg(radius) <= fmad(lmul(plane.z, outward), centre.z, fmad(plane.w, outward, fmad(lmul(plane.x, outward), centre.x, lmul(lmul(plane.y, outward), centre.y))));
        }
        if (!in_front)
            return false;
        bool within = true;
        [loop] for (uint k = 0u; (what & 4u) != 0u && k < wall_count && k < LOOP_GUARD && within; k++)
        {
            const uint group = k / 6u;
            const float4 plane = f4(asks, record + 392u + ((k - group * 6u) << 4u) + group * 120u);
            within = fmad(plane.x, centre.x, fmad(plane.y, centre.y, fmad(plane.z, centre.z, plane.w))) <= radius;
        }
        if (!within)
            return false;
    }

    // ---- Hidden behind the depth of a frame before? (Not asked with the camera inside of the ball.)
    if ((what & 32u) == 0u)
        return true;
    bool visible = true;
    const bool outside = sqrt_(eye2) >= radius;
    [branch] if (outside)
    {
        // where it is on the screen: a depth, a size and a place
        float depth = 0.0f;
        float2 at = float2(0.0f, 0.0f), size = float2(0.0f, 0.0f);
        const bool turned = (what & 64u) == 0u;                     // the depth runs the other way
        const float shift = select(turned, s3.z, fneg(s3.z));
        [branch] if (!(over_depth.x == 1.0f))
        {
            const float over_eye = rsq_(eye2);
            const float2 clip = float2(fadd(s3.x, fmad(s2.x, eye.z, fmad(s1.x, eye.y, lmul(s0.x, eye.x)))), fadd(s3.y, fmad(s2.y, eye.z, fmad(s1.y, eye.y, lmul(s0.y, eye.x)))));
            const float shape = lmul(s0.x, rcp_(s1.y));
            const float over_z = rcp_(lmul(eye.z, fneg(rcp_(s1.y))));
            const float tall = lmul(radius, over_z);
            const float over_w = rcp_(fadd(s3.w, fmad(s2.w, eye.z, fmad(s1.w, eye.y, lmul(s0.w, eye.x)))));
            const float x = lmul(clip.x, over_w);
            depth = fmad(s0.z, fmad(over_eye, fneg(lmul(eye.x, radius)), eye.x), fmad(s1.z, fmad(over_eye, fneg(lmul(eye.y, radius)), eye.y), fmad(fmad(over_eye, fneg(lmul(eye.z, radius)), eye.z), select(turned, s2.z, fsub(-1.0f, s2.z)), shift)));
            size = float2(lmul(tall, shape), tall);
            at = float2(fmad(0.5f, x, fmad(fneg(lmulk(shape, 0.5f)), tall, 0.5f)), fmad(-0.5f, lmul(clip.y, over_w), fmad(tall, -0.5f, 0.5f)));
        }
        else
        {
            float near;
            if ((what & 1026u) == 1026u)
            {
                const float r0 = asfloat(u1(camera, 392u)), r1 = asfloat(u1(camera, 408u)), r2 = asfloat(u1(camera, 376u)), r3 = asfloat(u1(camera, 360u));
                near = fmad(r3, fmad(toward.x, radius, centre.x), fmad(r2, fmad(toward.y, radius, centre.y), fmad(fmad(toward.z, radius, centre.z), r0, r1)));
            }
            else
                near = fmad(s0.z, eye.x, fmad(s1.z, eye.y, fmad(fadd(eye.z, radius), select(turned, s2.z, fsub(-1.0f, s2.z)), shift)));
            const float2 clip = float2(fadd(s3.x, fmad(s2.x, eye.z, fmad(s1.x, eye.y, lmul(s0.x, eye.x)))), fadd(s3.y, fmad(s2.y, eye.z, fmad(s1.y, eye.y, lmul(s0.y, eye.x)))));
            const float over_w = rcp_(fadd(s3.w, fmad(s2.w, eye.z, fmad(s1.w, eye.y, lmul(s0.w, eye.x)))));
            const float2 spot = float2(lmul(clip.x, over_w), lmul(clip.y, over_w));
            size = float2(fmad(s0.x, radius, s0.w), fmad(s1.y, radius, s1.w));
            depth = fmad(over_depth.y, select(turned, s2.z, fsub(-1.0f, s2.z)), near);
            at = float2(fmad(0.5f, spot.x, fmad(size.x, -0.5f, 0.5f)), fmad(-0.5f, spot.y, fmad(size.y, -0.5f, 0.5f)));
        }

        const uint word = pyramids.y == 0u ? pyramids.x : pyramids.y;
        const Corner c = depths_of(word, at, size);
        const float held = hmax(0.00001f, depth);
        const float behind = vmin(vmin(c.c, c.d), vmin(c.a, c.b));
        if (pyramids.y == 0u)
            visible = rcp_(lmul(over_depth.x, held)) >= behind;
        else
        {
            const Bytes linear_view = constants_view(table_word(tables, 0x100u));
            const float3 to_depth = asfloat(u3(linear_view, 8u));
            const float top = fmad(to_depth.z, fneg(rcp_(lmul(over_depth.x, held))), to_depth.x);
            visible = lmul(top, rcp_(fsub(top, to_depth.y))) >= behind;
        }
    }
    return (how & 1u) == 0u ? visible : !visible;
}

[numthreads(64, 1, 1)]
void main(uint3 group : SV_GroupID, uint3 thread : SV_GroupThreadID)
{
    const uint window = ((group.x + ud[2].y) << 6u) + thread.x;
    bool drawn = false;
    if (window < ud[1].z)
        drawn = seen(window);
    if (!WaveActiveAnyTrue(drawn))
        return;
    const uint count = WaveActiveCountBits(drawn), before = WavePrefixCountBits(drawn);
    const uint counters_word = table_word(ud[1].y, 0x80u), list_word = table_word(ud[1].y, 0x60u);
    uint first = 0u, unused;
    if (WaveIsFirstLane())
    {
        RWByteAddressBuffer counters = ResourceDescriptorHeap[raw_rw_view_slot(counters_word)];
        counters.InterlockedAdd(raw_at(raw_view_base(counters_word), 4u), count, first);
        counters.InterlockedAdd(raw_at(raw_view_base(counters_word), 24u), count, unused);
    }
    first = WaveReadLaneFirst(first);
    if (drawn)
    {
        RWByteAddressBuffer list = ResourceDescriptorHeap[raw_rw_view_slot(list_word)];
        list.Store(raw_at(raw_view_base(list_word), (first + before) * 4u), window);
    }
}
