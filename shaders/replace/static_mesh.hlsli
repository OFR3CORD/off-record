// Native mesh shader of the console's static-mesh G-buffer geometry program
// 0a2ea81ca59d6510 (buildings, props, vehicles' rigid parts): one meshlet a thread group,
// one vertex and one primitive a thread.
//
// What the program does, per vertex of the meshlet:
//   - fetches the quantized position (24 + 24 + 16 bits, scale and offset in the vertex
//     buffer's header), up to three colours, four UV sets, a packed normal and tangent and a
//     second 10-bit normal;
//   - picks the vertex's transform (one for the draw, or one per vertex through a byte or
//     word index, optionally remapped through a bit table), this frame's and last frame's;
//   - moves position, normal, tangent to the camera's space, projects the position, and
//     projects last frame's position for the motion vector;
//   - runs the first three UV sets through the material's UV transform;
//   - packs the material's colour choice and two table numbers into one word;
//   - exports normal, tangent and bitangent as halves (the console's export format), the
//     bitangent rebuilt from the rounded normal and tangent with the vertex's handedness,
//     and the angle between the second normal's projections on tangent and bitangent.
//
// Every float operation is the console's, in its order, with its fused and unfused sums
// (`mad` is the console's fused multiply-add; `a * b + c` stays two operations): the
// outputs are compared with the translation's bit for bit.
//
// What is the same for every vertex of the draw or the group is read once a thread (`draw_of`),
// before the thread's vertices, so that threads which take several do not read it again. Only
// reads that the group's first vertex makes whatever the draw holds stand there bare; the others
// keep their conditions.
//
// The wrapper (.mesh.hlsl) may define MESH_THREADS (128, 64 or 32: the group's threads; each
// thread takes 128 / MESH_THREADS vertices and primitives in turn) and MESH_FULL_COUNTS (1: the
// output counts are always 128 and 128, as the translation's).
// Normalized integers by the corrected division: the translation's floats for every value
// (all 8-, 10- and 16-bit values are in the test's `values` scene), in fewer operations.
#ifndef MESH_EXACT_NORM
#define MESH_EXACT_NORM 2
#endif
#include "mesh_common.hlsli"

#ifndef MESH_THREADS
#define MESH_THREADS 128
#endif
#ifndef MESH_FULL_COUNTS
#define MESH_FULL_COUNTS 0
#endif
// MESH_ROWS_ONCE 1: a meshlet with one transform reads its rows once a thread too.
#ifndef MESH_ROWS_ONCE
#define MESH_ROWS_ONCE 1
#endif

// User data: the title's dwords 8, 9 and 10 (tables 0, 1 and 2) and 13 (flags). NVIDIA: every row is
// read at row + a dword the host sets to 0 (dword 17; larp-shader USER_ZERO).
cbuffer UserData : register(b0, space0)
{
    uint4 user_rows[5];
};
uint4 user_row(uint row) { return user_rows[row + user_rows[4].y]; }

ByteAddressBuffer t_vertices       : register(t3,   space1);  // root parameter 3: the vertex buffer
// (the view constants, table 1 +0x120: the wrapper's `static_view_constants`, a root view of
// their own in the direct form, the table's list in the plain one)

struct StaticVertex
{
    precise float4 position     : SV_Position;
    precise float4 colour       : COLOR0;       // the chosen colour, alpha: colour 1's, colour 2's or wetness
    precise float4 colour2      : COLOR1;       // colour 2's rgb
    uint           packed       : COLOR3;       // colour 2's alpha byte, two table numbers
    uint           unused20     : TEXCOORD20;
    precise float4 uv01         : TEXCOORD0;
    precise float2 uv2          : TEXCOORD1;
    precise float2 uv3          : TEXCOORD2;
    precise float3 view_pos     : TEXCOORD3;    // camera-relative position
    precise float3 normal       : TEXCOORD4;
    precise float3 local_normal : TEXCOORD13;
    precise float4 tangent      : TEXCOORD5;    // w: handedness
    precise float4 bitangent    : TEXCOORD6;    // w: the second normal's angle over pi
    // The pixel stage finds its inputs by register and exact mask, and the compiler packs an
    // output into the first register with room for it whose interpolation is the same. So
    // that TEXCOORD22 shares TEXCOORD10's register, as in the console's layout, and not
    // TEXCOORD3's, these two alone are noperspective (the pixel stage's own modifier decides
    // how it interpolates).
    precise noperspective float3 local_pos : TEXCOORD10;
    precise noperspective float  unused22  : TEXCOORD22;
    precise float4 motion       : TEXCOORD19;   // last frame's clip position, x and y scaled
};

// One row of three of a transform: xyz the matrix row, w the offset.
struct Rows
{
    float4 r0, r1, r2;
};

// What every vertex of the group reads: found once a thread, before its vertices.
struct Draw
{
    RawView meshlets;
    Meshlet meshlet;
    uint material;          // the materials' row (table 0 +0xa00)
    uint uv_material;       // the UV transforms' row (table 0 +0x600)
    // the vertex buffer's header
    uint4 streams;          // position, colour 1, normal, UV 0
    uint4 more;             // second normal, colour 2, colour 3, UV 2
    uint stream_transform;
    uint stream_uv1;
    uint stream_uv3;
    float3 pos_offset;
    uint axes;
    float3 pos_scale;
    float uv_scale;
    // the transform: its first numbers, the vertex's place in the object's bit table
    uint remap_at;
    uint remap_first;
    uint2 first;
    RawView remap_bits;
    RawView transforms;
#if MESH_ROWS_ONCE
    bool one_transform;     // the whole meshlet has one: its rows, this frame's and last frame's
    Rows now, before;
#endif
    // the tables read by a vertex's own number
    RawView materials;
    RawView index_table;
    RawView colour_table;
    RawView wetness_table;
    uint wet_first;
    uint mode;              // which colour the material chooses
    // the camera's columns, this frame's and last frame's, and the projections'
    float3 c0, c1, c2, c3;
    float4 v0, v1, v2, v3;
    float4 p0, p1, p2, p3;
    float4 m0, m1, m2, m3;
    float2 motion_scale;
    float3 uv_constants;    // row, u scale, v scale
    float3 row_u, row_v;
};

Rows transform_rows(RawView transforms, uint number)
{
    uint at = number * 48u;
    Rows t;
    t.r0 = asfloat(load4(transforms, at));
    t.r1 = asfloat(load4(transforms, at + 16u));
    t.r2 = asfloat(load4(transforms, at + 32u));
    return t;
}

// The matrix rows times a direction, the console's way: a legacy product, then two fused sums.
float3 rotate(Rows t, float3 v)
{
    return float3(
        mad(t.r0.z, v.z, mad(t.r0.y, v.y, mul_legacy(t.r0.x, v.x))),
        mad(t.r1.z, v.z, mad(t.r1.y, v.y, mul_legacy(t.r1.x, v.x))),
        mad(t.r2.z, v.z, mad(t.r2.y, v.y, mul_legacy(t.r2.x, v.x))));
}

// Three columns (the camera's) times a direction, the same way.
float3 rotate_columns(float3 c0, float3 c1, float3 c2, float3 v)
{
    return float3(
        mad(c2.x, v.z, mad(c1.x, v.y, mul_legacy(c0.x, v.x))),
        mad(c2.y, v.z, mad(c1.y, v.y, mul_legacy(c0.y, v.x))),
        mad(c2.z, v.z, mad(c1.z, v.y, mul_legacy(c0.z, v.x))));
}

// 1 / sqrt(|v|^2), the squares summed y first (legacy), then x and z fused.
float inverse_length(float3 v)
{
    return rsqrt(mad(v.z, v.z, mad(v.x, v.x, mul_legacy(v.y, v.y))));
}

// A UV pair through the material's transform: two rows of (u factor, v factor, offset),
// the offsets scaled by the draw's two constants.
float2 transform_uv(float2 uv, float3 row_u, float3 row_v, float2 scale)
{
    return float2(
        mad(scale.x, row_u.z, mad(row_u.x, uv.x, mul_legacy(row_u.y, uv.y))),
        mad(scale.y, row_v.z, mad(row_v.x, uv.x, mul_legacy(row_v.y, uv.y))));
}

// A UV stream: two floats (format 2) or two signed words times the buffer's UV scale.
float2 uv_stream(uint word, uint vertex, float uv_scale)
{
    uint at = stream_at(word, vertex);
    if (stream_format(word) == 2u)
        return asfloat(t_vertices.Load2(at));
    uint packed = t_vertices.Load(at);
    return float2(mul_legacy(uv_scale, snorm16(packed)), mul_legacy(uv_scale, snorm16(packed >> 16)));
}

// atan(x) for x in [0, 1]: the console's polynomial.
float atan_unit(float x)
{
    float x2 = x * x;
    float p = mad(x2, asfloat(0x3caaae5fu), asfloat(0xbdae5a36u));
    p = mad(p, x2, asfloat(0x3e3876e2u));
    p = mad(p, x2, asfloat(0xbea91d04u));
    return mad(p, x2, asfloat(0x3f7ff738u));
}

// A transform's number, remapped through the object's bit table where it has one (the number of
// set bits below the number's bit).
uint remapped(Draw d, uint transform)
{
    if (d.remap_at != 0xffffffffu)
    {
        transform += d.remap_first;
        uint word = load1(d.remap_bits, d.remap_at + ((transform >> 2) & 0x3fcu));
        uint bit = 1u << (transform & 15u);
        uint low = word & 0xffffu;
        uint mapped = (word >> 16) + countbits(low & (bit - 1u)) + 1u;
        transform = select((low & bit) != 0u, mapped | (transform & 0xfffff000u), transform & 0xfffff000u);
    }
    return transform & 0xfffu;
}

Draw draw_of(uint group)
{
    Draw d;
    uint table0 = user_row(2).x;
    uint table1 = user_row(2).y;
    uint table2 = user_row(2).z;
    uint flags = user_row(3).y;

    // The draw's two material rows.
    RawView draw_number = table_view(table1, 0x40u);
    RawView draws = table_view(table0, 0xb20u);
    uint draw = load1(draw_number, 0x14u) * 48u;
    d.material = load1(draws, draw + 36u) >> 16;
    d.uv_material = load1(draws, draw | 4u) >> 16;

    // The group's meshlet: its own number, or one picked from a list of numbers in the heap.
    d.meshlets = table_view(table1, 0xa0u);
    uint number;
    if ((flags & 0x10000000u) != 0u)
    {
        Buffer<float4> picked = ResourceDescriptorHeap[min(flags & 0x3ffu, TITLE_LIMIT)];
        number = asuint(picked.Load(((flags >> 6) & 0x1ffff0u) + group).x) & 0xffffu;
    }
    else
    {
        uint count = load1(d.meshlets, 0u) & 0x1ffffu;
        number = select(count > group, group, 0u);
    }
    d.meshlet = meshlet_of(d.meshlets, number);

    // The vertex buffer's header: stream words, then offset, axis order, scale, UV scale.
    d.streams = t_vertices.Load4(0u);
    d.more = t_vertices.Load4(0x2cu);
    d.stream_transform = t_vertices.Load(0x20u);
    d.stream_uv1 = t_vertices.Load(0x10u);
    d.stream_uv3 = t_vertices.Load(0x3cu);
    d.pos_offset = asfloat(t_vertices.Load3(0x60u));
    d.axes = t_vertices.Load(0x6cu);
    d.pos_scale = asfloat(t_vertices.Load3(0x70u));
    d.uv_scale = asfloat(t_vertices.Load(0x7cu));

    // The object's transforms, and its bit table.
    RawView object = table_view(table1, 0x00u);
    d.remap_at = load1(object, 0x74u);
    d.remap_first = load1(object, 0x54u);
    d.first = load2(object, 0x30u);
    d.remap_bits = table_view(table0, 0xac0u);
    d.transforms = table_view(table0, 0xa0u);
#if MESH_ROWS_ONCE
    d.one_transform = (d.meshlet.header & 0x60000000u) == 0x60000000u;
    d.now = (Rows)0;
    d.before = (Rows)0;
    if (d.one_transform)
    {
        uint transform = remapped(d, (d.meshlet.header >> 17) & 0xfffu);
        d.now = transform_rows(d.transforms, d.first.x + transform);
        d.before = transform_rows(d.transforms, d.first.y + transform);
    }
#endif

    d.materials = table_view(table0, 0xa00u);
    d.index_table = table_view(table1, 0x100u);
    d.colour_table = table_view(table1, 0x60u);
    d.wetness_table = table_view(table0, 0xaa0u);
    d.wet_first = load1(d.index_table, 0x400u);
    d.mode = load1(d.materials, d.material * 1580u + 944u);

    // The camera (table 1 +0xe0): three columns and its place, then last frame's four columns.
    RawView camera = table_view(table1, 0xe0u);
    d.c0 = asfloat(load3(camera, 0x00u));
    d.c1 = asfloat(load3(camera, 0x10u));
    d.c2 = asfloat(load3(camera, 0x20u));
    d.c3 = asfloat(load3(camera, 0x30u));
    d.v0 = asfloat(load4(camera, 0x40u));
    d.v1 = asfloat(load4(camera, 0x50u));
    d.v2 = asfloat(load4(camera, 0x60u));
    d.v3 = asfloat(load4(camera, 0x70u));
    // The projections (table 1 +0x120): four columns, then last frame's.
    RawView view_constants = static_view_constants(table1);
    d.p0 = asfloat(load4(view_constants, 0x160u));
    d.p1 = asfloat(load4(view_constants, 0x170u));
    d.p2 = asfloat(load4(view_constants, 0x180u));
    d.p3 = asfloat(load4(view_constants, 0x190u));
    d.m0 = asfloat(load4(view_constants, 0x1a0u));
    d.m1 = asfloat(load4(view_constants, 0x1b0u));
    d.m2 = asfloat(load4(view_constants, 0x1c0u));
    d.m3 = asfloat(load4(view_constants, 0x1d0u));
    RawView motion_scale = table_view(table1, 0xc0u);
    d.motion_scale = asfloat(load2(motion_scale, 0x44u));

    // The UV transform: the material's row pair the draw's constants name, or none.
    RawView uv_view = table_constants(table2, 0x00u);
    d.uv_constants = asfloat(uv_view.buf.Load4(uv_view.base + 0xb0u)).yzw;
    d.row_u = float3(1.0, 0.0, 0.0);
    d.row_v = float3(0.0, 1.0, 0.0);
    if (!(d.uv_constants.x < 0.0))
    {
        RawView uv_transforms = table_view(table0, 0x600u);
        uint at = d.uv_material * 96u + uint(d.uv_constants.x) * 12u;
        d.row_u = asfloat(load3(uv_transforms, at));
        d.row_v = asfloat(load3(uv_transforms, at + 48u));
    }
    return d;
}

StaticVertex vertex_of(Draw d, uint lane)
{
    uint vertex = meshlet_vertex(d.meshlets, d.meshlet, lane);

    // The transform's number: the header's, or the vertex's own (a byte or a word).
    uint transform = (d.meshlet.header >> 17) & 0xfffu;
    if ((d.meshlet.header & 0x60000000u) != 0x60000000u)
    {
        uint at = (vertex << ((d.meshlet.header >> 17) & 31u)) + ((d.stream_transform >> 7) & 0x1fffffcu);
        uint word = t_vertices.Load(min(at & ~3u, RAW_END)) >> ((at << 3) & 24u);
        transform = word & select(transform != 0u, 0xffffu, 0xffu);
    }

    // ---- position: x 24 bits, y 24, z 16
    uint2 q = t_vertices.Load2(stream_at(d.streams.x, vertex));
    float qx = d.pos_scale.x * float(q.x >> 8) + d.pos_offset.x;
    float qy = d.pos_scale.y * float((q.x & 255u) | ((q.y << 8) & 0xffff00u)) + d.pos_offset.y;
    float qz = d.pos_scale.z * float(q.y >> 16) + d.pos_offset.z;
    // The order the transform takes them in: (z, y, x), or with the header's axis word
    // 1: (y, z, x), any other: (x, y, z).
    float3 local = float3(qz, qy, qx);
    if (d.axes != 0u)
        local = select(d.axes == 1u, float3(qy, qz, qx), float3(qx, qy, qz));

    // ---- colours
    float4 colour1;
    {
        uint at = stream_at(d.streams.y, vertex);
        if (stream_format(d.streams.y) == 6u)
            colour1 = unorm8x4(t_vertices.Load(at));
        else
            colour1 = asfloat(t_vertices.Load4(at));
    }
    float4 colour2 = unorm8x4(t_vertices.Load(stream_at(d.more.y, vertex)));
    float3 colour3 = unorm8x4(t_vertices.Load(stream_at(d.more.z, vertex))).xyz;

    // ---- UV sets
    float2 uv0 = uv_stream(d.streams.w, vertex, d.uv_scale);
    float2 uv1 = uv_stream(d.stream_uv1, vertex, d.uv_scale);
    float2 uv2 = uv_stream(d.more.w, vertex, d.uv_scale);
    float2 uv3 = uv_stream(d.stream_uv3, vertex, d.uv_scale);

    // ---- normal and tangent, one dword
    uint packed_frame = t_vertices.Load(stream_at(d.streams.z, vertex));
    float3 normal, tangent;
    if (int(packed_frame) < 0)
    {
        // 10 + 10 bits: the normal, octahedral; 10 bits: the tangent's angle about it.
        float x = float(packed_frame & 0x3ffu) * asfloat(0x3a802008u) * 2.0 + -1.0;
        float y = float((packed_frame >> 10) & 0x3ffu) * asfloat(0x3a802008u) * 2.0 + -1.0;
        float3 p = oct_point(x, y);
        float len2 = p.z * p.z + (p.x * p.x + p.y * p.y);
        float turns_raw = mad(float((packed_frame >> 20) & 0x3ffu), asfloat(0x3bc9422cu), asfloat(0xc0490fdbu));
        float whole = trunc(mul_legacy_k(0.159154937, turns_raw));
        float inv = rsqrt(len2);
        normal = float3(p.x * inv, p.y * inv, p.z * inv);
        float2 sc = sin_cos_turns(mad(turns_raw, 0.159154937, -whole));
        // An orthonormal basis about the normal, turned by the angle.
        float side = select(0.0 <= normal.z, 1.0, -1.0);
        float k = 1.0 / mad(p.z, inv, side);
        float sx = mul_legacy(side, normal.x);
        float a = mul_legacy(normal.y, k);
        float b = mul_legacy(k, normal.x);
        float c = mul_legacy(a, normal.x);
        float a2 = mad(a, normal.y, -side);
        float b2 = mad(b, sx, -1.0);
        float c2 = mul_legacy(side, c);
        tangent = float3(
            mad(b2, sc.y, -mul_legacy(c, sc.x)),
            mad(c2, sc.y, -mul_legacy(a2, sc.x)),
            mad(sx, sc.y, -mul_legacy(normal.y, sc.x)));
    }
    else
    {
        // 8 + 8 bits: the normal; 7 + 7 bits: the tangent; both octahedral.
        float nx = float(packed_frame & 255u) * asfloat(0x3b808081u) * 2.0 + -1.0;
        float ny = float((packed_frame >> 8) & 255u) * asfloat(0x3b808081u) * 2.0 + -1.0;
        float tx = mad(asfloat(0x3c810204u), float((packed_frame >> 16) & 127u), -1.0);
        float ty = mad(asfloat(0x3c810204u), float((packed_frame >> 23) & 127u), -1.0);
        float3 n = oct_point(nx, ny);
        float3 t = oct_point(tx, ty);
        float n_inv = rsqrt(n.z * n.z + (n.x * n.x + n.y * n.y));
        float t_inv = rsqrt(mad(t.z, t.z, mad(t.x, t.x, mul_legacy(t.y, t.y))));
        normal = float3(n.x * n_inv, n.y * n_inv, n.z * n_inv);
        tangent = float3(mul_legacy(t.x, t_inv), mul_legacy(t.y, t_inv), mul_legacy(t_inv, t.z));
    }
    bool mirrored = ((packed_frame >> 30) & 1u) == 1u;
    float handedness = select(mirrored, -1.0, 1.0);

    // ---- the second normal: 10 + 10 + 10 bits
    uint packed_second = t_vertices.Load(stream_at(d.more.x, vertex));
    float3 second = float3(
        mad(unorm10(packed_second & 0x3ffu), 2.0, -1.0),
        mad(unorm10((packed_second >> 10) & 0x3ffu), 2.0, -1.0),
        mad(unorm10((packed_second >> 20) & 0x3ffu), 2.0, -1.0));

    // ---- the transform
#if MESH_ROWS_ONCE
    Rows now = d.now;
    Rows before = d.before;
    if (!d.one_transform)
    {
        transform = remapped(d, transform);
        now = transform_rows(d.transforms, d.first.x + transform);
        before = transform_rows(d.transforms, d.first.y + transform);
    }
#else
    transform = remapped(d, transform);
    Rows now = transform_rows(d.transforms, d.first.x + transform);
    Rows before = transform_rows(d.transforms, d.first.y + transform);
#endif

    // ---- the packed word: colour 2's alpha byte, the colour table's byte, the index table's
    uint index1 = uint(mul_legacy_k(255.0, colour1.w));
    uint index2 = uint(mul_legacy_k(255.0, colour2.w));
    uint mask = load1(d.materials, d.material * 1580u + ((index1 >> 3) & 0x1ffffffcu) + 876u);
    uint listed = load1(d.index_table, index1 * 4u);
    listed = select(listed < 0x100u, listed, 0u);
    uint packed = (index2 << 8) | listed;
    if ((mask & (1u << (index1 & 31u))) == 0u)
    {
        uint entry = load1(d.colour_table, index2 * 16u + 12u);
        packed |= ((entry << 24) + 0xff000000u) | ((((entry << 8) & 0x00ff0000u) + 0x00ff0000u) & 0x00ff0000u);
    }
    else
        packed |= 0xff000000u | 0x00ff0000u;

    // ---- to the world: the position with unfused sums, last frame's and the directions fused
    float3 at_local = float3(0.0 * normal.x + local.x, 0.0 * normal.y + local.y, 0.0 * normal.z + local.z);
    float3 world = float3(
        now.r0.w + (now.r0.z * at_local.z + (now.r0.y * at_local.y + at_local.x * now.r0.x)),
        now.r1.w + (now.r1.z * at_local.z + (now.r1.y * at_local.y + at_local.x * now.r1.x)),
        now.r2.w + (now.r2.z * at_local.z + (now.r2.y * at_local.y + at_local.x * now.r2.x)));
    float3 world_before = rotate(before, at_local) + float3(before.r0.w, before.r1.w, before.r2.w);
    float3 world_normal = rotate(now, normal);
    float3 world_tangent = rotate(now, tangent);
    float3 world_second = rotate(now, second);

    // ---- to the camera: its three columns and its place
    float3 view = float3(
        d.c3.x + (d.c2.x * world.z + (d.c1.x * world.y + d.c0.x * world.x)),
        d.c3.y + (d.c2.y * world.z + (d.c1.y * world.y + d.c0.y * world.x)),
        d.c3.z + (d.c2.z * world.z + (d.c1.z * world.y + d.c0.z * world.x)));
    float3 view_normal = rotate_columns(d.c0, d.c1, d.c2, world_normal);
    float3 view_tangent = rotate_columns(d.c0, d.c1, d.c2, world_tangent);
    float normal_inv = inverse_length(view_normal);
    float tangent_inv = inverse_length(view_tangent);

    // ---- projection, unfused
    float4 clip = float4(
        d.p3.x + (d.p2.x * view.z + (d.p1.x * view.y + d.p0.x * view.x)),
        d.p3.y + (d.p2.y * view.z + (d.p1.y * view.y + d.p0.y * view.x)),
        d.p3.z + (d.p2.z * view.z + (d.p1.z * view.y + d.p0.z * view.x)),
        d.p3.w + (d.p2.w * view.z + (d.p1.w * view.y + d.p0.w * view.x)));

    // ---- UV transforms
    float2 uv0_out = transform_uv(uv0, d.row_u, d.row_v, d.uv_constants.yz);
    float2 uv1_out = transform_uv(uv1, d.row_u, d.row_v, d.uv_constants.yz);
    float2 uv2_out = transform_uv(uv2, d.row_u, d.row_v, d.uv_constants.yz);

    // ---- wetness: a half from the table row the index table's byte and base name
    uint wet_row = d.wet_first + (listed & 255u);
    float wetness = f16_value(load1(d.wetness_table, wet_row * 100u + 52u) >> 16);

    // ---- the angle of the second normal between tangent and bitangent, over pi
    float along = mad(world_second.z, world_tangent.z, mad(world_second.x, world_tangent.x, mul_legacy(world_second.y, world_tangent.y)));
    float3 cross_tn = float3(
        mad(world_tangent.y, world_normal.z, -mul_legacy(world_tangent.z, world_normal.y)),
        mad(world_tangent.z, world_normal.x, -mul_legacy(world_tangent.x, world_normal.z)),
        mad(world_tangent.x, world_normal.y, -mul_legacy(world_tangent.y, world_normal.x)));
    float3 side_dir = float3(mul_legacy(cross_tn.x, handedness), mul_legacy(cross_tn.y, handedness), mul_legacy(cross_tn.z, handedness));
    float across = mad(world_second.z, side_dir.z, mad(world_second.x, side_dir.x, mul_legacy(world_second.y, side_dir.y)));
    float ratio = mul_legacy(across, 1.0 / along);
    float size = abs(ratio);
    bool steep = !(size <= 1.0);
    float x = select(steep, 1.0 / size, size);
    float poly = atan_unit(x);
    float angle = select(steep, mad(-x, poly, asfloat(0x3fc90fdbu)), x * poly);
    angle = select(!(0.0 <= ratio), -angle, angle);
    bool behind = 0.0 > along;
    bool up = 0.0 <= across;
    bool down = 0.0 > across;
    float turned = select(and(behind, up), asfloat(0x40490fdbu) + angle, angle);
    turned = select(and(behind, down), asfloat(0xc0490fdbu) + angle, turned);
    uint angle_half = f16_of(mad(turned, asfloat(0x3ea2f983u), 0.0));
    bool level = 0.0 == along;
    angle_half = select(and(level, down), 0xb800u, angle_half);     // -0.5
    angle_half = select(and(level, up), 0x3800u, angle_half);       //  0.5

    // ---- the exported frame: normal and tangent as halves, the bitangent from the halves
    float3 n16 = float3(as_f16(mad(normal_inv, view_normal.x, 0.0)), as_f16(mad(normal_inv, view_normal.y, 0.0)), as_f16(mad(normal_inv, view_normal.z, 0.0)));
    float3 t16 = float3(as_f16(mad(tangent_inv, view_tangent.x, 0.0)), as_f16(mad(tangent_inv, view_tangent.y, 0.0)), as_f16(mad(tangent_inv, view_tangent.z, 0.0)));
    float bx = mul_legacy(mad(t16.y, n16.z, -mad(t16.z, n16.y, 0.0)), handedness);
    float by = mul_legacy(mad(t16.z, n16.x, -mad(t16.x, n16.z, 0.0)), handedness);
    float bz = mul_legacy(mad(t16.x, n16.y, -mad(t16.y, n16.x, 0.0)), handedness);
    float b_inv = rsqrt(mad(bz, bz, mad(bx, bx, mul_legacy(by, by))));

    // ---- last frame's clip position: the camera's second four columns, then the constants'
    float4 view_before = float4(
        d.v3.x + mad(d.v2.x, world_before.z, mad(d.v1.x, world_before.y, mul_legacy(d.v0.x, world_before.x))),
        d.v3.y + mad(d.v2.y, world_before.z, mad(d.v1.y, world_before.y, mul_legacy(d.v0.y, world_before.x))),
        d.v3.z + mad(d.v2.z, world_before.z, mad(d.v1.z, world_before.y, mul_legacy(d.v0.z, world_before.x))),
        d.v3.w + mad(d.v2.w, world_before.z, mad(d.v1.w, world_before.y, mul_legacy(d.v0.w, world_before.x))));
    float4 clip_before = float4(
        mad(view_before.w, d.m3.x, mad(d.m2.x, view_before.z, mad(d.m1.x, view_before.y, mul_legacy(d.m0.x, view_before.x)))),
        mad(d.m3.y, view_before.w, mad(d.m2.y, view_before.z, mad(d.m1.y, view_before.y, mul_legacy(d.m0.y, view_before.x)))),
        mad(d.m3.z, view_before.w, mad(d.m2.z, view_before.z, mad(d.m1.z, view_before.y, mul_legacy(d.m0.z, view_before.x)))),
        mad(d.m3.w, view_before.w, mad(d.m2.w, view_before.z, mad(d.m1.w, view_before.y, mul_legacy(d.m0.w, view_before.x)))));

    // ---- the colour the material chooses
    float3 rgb = select(d.mode == 1u, colour2.xyz, colour1.xyz);
    rgb = float3(select(d.mode == 2u, colour3.x, rgb.x), select(d.mode == 2u, colour3.y, rgb.y), select(d.mode == 2u, colour3.z, rgb.z));
    float alpha = saturate(mad(wetness, 1.0, saturate(normal.z)));
    alpha = select(d.mode == 0u, colour1.w, alpha);
    alpha = select(d.mode == 1u, colour2.w, alpha);

    StaticVertex o;
    o.position = clip;
    o.colour = float4(as_f16(rgb.x), as_f16(rgb.y), as_f16(rgb.z), as_f16(alpha));
    o.colour2 = float4(as_f16(colour2.x), as_f16(colour2.y), as_f16(colour2.z), 0.0);
    o.packed = packed;
    o.unused20 = 0u;
    o.uv01 = float4(uv0_out, uv1_out);
    o.uv2 = uv2_out;
    o.uv3 = uv3;
    o.view_pos = float3(as_f16(view.x), as_f16(view.y), as_f16(view.z));
    o.normal = n16;
    o.local_normal = float3(as_f16(normal.x), as_f16(normal.y), as_f16(normal.z));
    o.tangent = float4(t16, select(mirrored, -1.0, 1.0));
    o.bitangent = float4(as_f16(mad(bx, b_inv, 0.0)), as_f16(mad(by, b_inv, 0.0)), as_f16(mad(bz, b_inv, 0.0)), f16_value(angle_half));
    o.local_pos = local;
    o.unused22 = 0.0;
    o.motion = float4(
        mul_legacy(d.motion_scale.x, clip_before.x * 0.5),
        mul_legacy(d.motion_scale.y, (0.0 - clip_before.y) * 0.5),
        clip_before.z,
        clip_before.w);
    return o;
}

[numthreads(MESH_THREADS, 1, 1)]
[outputtopology("triangle")]
void main(uint thread : SV_GroupIndex, uint3 group : SV_GroupID,
          out vertices StaticVertex vertices[128], out indices uint3 triangles[128])
{
    Draw d = draw_of(group.x);
#if MESH_FULL_COUNTS
    // As the translation: all 128 handed over, the primitives the meshlet does not have
    // without area.
    SetMeshOutputCounts(128u, 128u);
#else
    SetMeshOutputCounts(d.meshlet.vertices, d.meshlet.primitives);
#endif
    for (uint lane = thread; lane < 128u; lane += MESH_THREADS)
    {
        if (lane < d.meshlet.primitives)
            triangles[lane] = meshlet_primitive(d.meshlets, d.meshlet, lane);
#if MESH_FULL_COUNTS
        else
            triangles[lane] = uint3(0u, 0u, 0u);
#endif
        if (lane < d.meshlet.vertices)
            vertices[lane] = vertex_of(d, lane);
    }
}
