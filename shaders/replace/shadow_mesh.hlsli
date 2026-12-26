// Native mesh shader of the console's shadow-map geometry programs for static meshes
// (MS_VS_CascadeShadows_draw: db875f50a166bd91, 30332cf87c4e0eae): position only, no pixel
// stage. One meshlet a thread group, one vertex and one primitive a thread.
//
// Per vertex: the quantized position (24 + 24 + 16 bits, scale and offset in the vertex
// buffer's header, fused as the console has them here), through the object's four columns
// and the shadow camera's four (the view constants, +0x160). Each product chain is the
// console's: a legacy product, then fused sums. In the first form the last column is added
// (the object's fourth row is not read); in the second the object's fourth row is computed
// and the camera's last column is a fused product with it.
//
// The wrapper (.mesh.hlsl) defines where the program's data lies:
//   SHADOW_TABLE_DWORD         the user-data dword of table 1
//   SHADOW_FLAGS_DWORD         the user-data dword of the flags (bit 28: meshlet numbers picked
//                              from the heap)
//   SHADOW_ZERO_DWORD          the user-data dword the host sets to 0 (the interface's Other(266))
//   SHADOW_VERTICES_REGISTER   the vertex buffer's root view (t<root parameter>)
//   SHADOW_MESHLETS_AT         byte of the meshlets' view in table 1
//   SHADOW_OBJECT_AT           byte of the object's columns' view in table 1
//   SHADOW_HOMOGENEOUS         1: the second form
//   shadow_view_constants(table)  the view constants: a root view of their own in the direct form
//                              (LARP_DIRECT_VIEW in the wrapper), the table's list in the plain one
// and may define MESH_THREADS (128, 64 or 32) and MESH_FULL_COUNTS (1: counts of 128 and 128).
#include "mesh_common.hlsli"

#ifndef MESH_THREADS
#define MESH_THREADS 128
#endif
#ifndef MESH_FULL_COUNTS
#define MESH_FULL_COUNTS 0
#endif

// NVIDIA: every row is read at row + a dword the host sets to 0 (larp-shader USER_ZERO), the
// first dword after the console's own: SHADOW_ZERO_DWORD.
cbuffer UserData : register(b0, space0)
{
    uint4 user_rows[(SHADOW_ZERO_DWORD >> 2) + 1];
};
uint user(uint dword) { return user_rows[(dword >> 2) + user_rows[SHADOW_ZERO_DWORD >> 2][SHADOW_ZERO_DWORD & 3u]][dword & 3u]; }

ByteAddressBuffer t_vertices       : register(SHADOW_VERTICES_REGISTER, space1);  // the vertex buffer (a root view)

struct ShadowVertex
{
    precise float4 position : SV_Position;
};

struct ShadowDraw
{
    RawView meshlets;
    Meshlet meshlet;
    uint table;
};

ShadowDraw draw_of(uint group)
{
    ShadowDraw d;
    d.table = user(SHADOW_TABLE_DWORD);
    uint flags = user(SHADOW_FLAGS_DWORD);
    d.meshlets = table_view(d.table, SHADOW_MESHLETS_AT);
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
    return d;
}

float4 position_of(ShadowDraw d, uint lane)
{
    uint vertex = meshlet_vertex(d.meshlets, d.meshlet, lane);

    // x 24 bits, y 24, z 16; header: +0x60 offset, +0x6c axis order, +0x70 scale
    uint2 q = t_vertices.Load2(stream_at(t_vertices.Load(0u), vertex));
    float4 offset_axes = asfloat(t_vertices.Load4(0x60u));
    float3 scale = asfloat(t_vertices.Load3(0x70u));
    uint axes = asuint(offset_axes.w);
    float qx = mad(float(q.x >> 8), scale.x, offset_axes.x);
    float qy = mad(float((q.x & 255u) | ((q.y << 8) & 0xffff00u)), scale.y, offset_axes.y);
    float qz = mad(float(q.y >> 16), scale.z, offset_axes.z);
    // The order the object's columns take them in: (z, y, x); axis word 1: (y, z, x); any
    // other: (x, y, z).
    float3 local = float3(qz, qy, qx);
    if (axes != 0u)
        local = select(axes == 1u, float3(qy, qz, qx), float3(qx, qy, qz));

    RawView object = table_view(d.table, SHADOW_OBJECT_AT);
    float4 o0 = asfloat(load4(object, 0x00u));
    float4 o1 = asfloat(load4(object, 0x10u));
    float4 o2 = asfloat(load4(object, 0x20u));
    float4 o3 = asfloat(load4(object, 0x30u));
    float3 world = float3(
        o3.x + mad(o2.x, local.z, mad(o1.x, local.y, mul_legacy(o0.x, local.x))),
        o3.y + mad(o2.y, local.z, mad(o1.y, local.y, mul_legacy(o0.y, local.x))),
        o3.z + mad(o2.z, local.z, mad(o1.z, local.y, mul_legacy(o0.z, local.x))));

    RawView view_constants = shadow_view_constants(d.table);
    float4 p0 = asfloat(load4(view_constants, 0x160u));
    float4 p1 = asfloat(load4(view_constants, 0x170u));
    float4 p2 = asfloat(load4(view_constants, 0x180u));
    float4 p3 = asfloat(load4(view_constants, 0x190u));
#if SHADOW_HOMOGENEOUS
    // The object's fourth row too, and the camera's last column times it, fused.
    float w = o3.w + mad(o2.w, local.z, mad(o1.w, local.y, mul_legacy(o0.w, local.x)));
    return float4(
        mad(p3.x, w, mad(p2.x, world.z, mad(p1.x, world.y, mul_legacy(p0.x, world.x)))),
        mad(p3.y, w, mad(p2.y, world.z, mad(p1.y, world.y, mul_legacy(p0.y, world.x)))),
        mad(p3.z, w, mad(p2.z, world.z, mad(p1.z, world.y, mul_legacy(p0.z, world.x)))),
        mad(p3.w, w, mad(p2.w, world.z, mad(p1.w, world.y, mul_legacy(p0.w, world.x)))));
#else
    return float4(
        p3.x + mad(p2.x, world.z, mad(p1.x, world.y, mul_legacy(p0.x, world.x))),
        p3.y + mad(p2.y, world.z, mad(p1.y, world.y, mul_legacy(p0.y, world.x))),
        p3.z + mad(p2.z, world.z, mad(p1.z, world.y, mul_legacy(p0.z, world.x))),
        p3.w + mad(p2.w, world.z, mad(p1.w, world.y, mul_legacy(p0.w, world.x))));
#endif
}

[numthreads(MESH_THREADS, 1, 1)]
[outputtopology("triangle")]
void main(uint thread : SV_GroupIndex, uint3 group : SV_GroupID,
          out vertices ShadowVertex vertices[128], out indices uint3 triangles[128])
{
    ShadowDraw d = draw_of(group.x);
#if MESH_FULL_COUNTS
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
            vertices[lane].position = position_of(d, lane);
    }
}
