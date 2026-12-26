// 7ddd1b511732d145, compute: CS_WorldSpaceFogVolumeClusters.
// For each cell of a grid around the camera, which of up to 64 volumes of fog touch it: a bit a
// volume, 32 in each of two texels. A volume is a box (tested along its three axes) or a cone
// with rounded ends (the cell's nearest point is looked up in it).
//
// Why a source of our own: a box's corners, its axes and how far it reaches along them are the
// same for all cells, and the console works them out for each volume in each cell: about 300
// operations and 24 values of the volume's 34 loaded. Here each of a group's 64 threads
// does so for one volume, once, and hands it to the others; a cell then takes three dot
// products a box. Volumes past the 64th have no bit and are left out.
//
// The arithmetic is the console's, step by step (`precise`).
//
// Interface (the translation's): b0 space0, [4] and [5] the tables.
#include "view_heap_layout.hlsli"
#include "table_views.hlsli"

cbuffer UserData : register(b0, space0)
{
    uint4 ud[2];
};

static const uint VOLUMES = 64u;
static const uint BOX = 4u; // a volume's flag

// Times, and nothing times anything is nothing (an axis of no length).
float times(float a, float b)
{
    precise const float product = a * b;
    return (a == 0.0 || b == 0.0) ? 0.0 : product;
}
float3 times(float a, float3 b)
{
    return float3(times(a, b.x), times(a, b.y), times(a, b.z));
}

// The frame's constants, by element of 16 bytes: the grid at 1442, volume v from 1443 + 9 v.
struct FrameConstants
{
    ByteAddressBuffer view;
    uint base;

    float4 element(uint index) { return asfloat(view.Load4(base + index * 16u)); }
};

FrameConstants frame_constants(uint table_0)
{
    const uint word = table_word(table_0, 0xc80u);
    FrameConstants c;
    c.view = ResourceDescriptorHeap[constants_slot(word)];
    c.base = constants_base(word);
    return c;
}

// A volume as the cells ask for it. A box: its axes, and in w how far a cell's middle may lie
// from the box's along each. Another: the rows of the matrix to its own space, the fourth with
// what makes a cone of it.
struct Volume
{
    float4 rows[4];
    float3 center;
    uint box;
};

groupshared Volume shared_volumes[VOLUMES];

struct Reach
{
    float least;
    float most;
};

// How far the box's eight corners reach along an axis.
Reach reach(float3 corners[8], float3 axis)
{
    Reach r;
    [unroll] for (uint i = 0u; i < 8u; i++)
    {
        precise const float along = mad(axis.z, corners[i].z, mad(axis.x, corners[i].x, axis.y * corners[i].y));
        r.least = i == 0u ? along : min(r.least, along);
        r.most = i == 0u ? along : max(r.most, along);
    }
    return r;
}

void box_axes(uint table_1, uint index, float cell, out float4 rows[4])
{
    const uint word = table_word(table_1, 0x00u);
    ByteAddressBuffer boxes = ResourceDescriptorHeap[raw_view_slot(word)];
    const uint base = raw_view_base(word);
    const uint at = index * 136u;
    const float3 middle = asfloat(boxes.Load3(raw_at(base, at)));
    const float3 first = asfloat(boxes.Load3(raw_at(base, at + 16u)));
    const float3 second = asfloat(boxes.Load3(raw_at(base, at + 32u)));
    const float4 to_world_x = asfloat(boxes.Load4(raw_at(base, at + 48u)));
    const float4 to_world_y = asfloat(boxes.Load4(raw_at(base, at + 64u)));
    const float4 to_world_z = asfloat(boxes.Load4(raw_at(base, at + 80u)));
    const float4 extent = asfloat(boxes.Load4(raw_at(base, at + 96u)));

    // (The names of the matrix are by what is multiplied: a corner is a x + b y + c z + d.)
    const float3 a = float3(to_world_x.x, to_world_x.y, to_world_x.z);
    const float3 b = float3(to_world_y.x, to_world_y.y, to_world_y.z);
    const float3 c = float3(to_world_z.x, to_world_z.y, to_world_z.z);
    const float3 d = float3(to_world_x.w, to_world_y.w, to_world_z.w);
    precise const float upper_x = extent.x + 1.0;
    precise const float lower_x = 1.0 - extent.x;
    precise const float upper_y = extent.y + 1.0;
    precise const float lower_y = 1.0 - extent.y;
    precise const float upper_z = extent.z + 1.0;
    precise const float lower_z = 1.0 - extent.z;
    precise const float wide = extent.w + upper_x;
    precise const float narrow = upper_x - extent.w;
    precise const float lower_wide = extent.w + lower_x;
    precise const float lower_narrow = lower_x - extent.w;

    precise float3 corners[8];
    corners[0] = mad(c, lower_z, mad(narrow, a, -(b * upper_y)));
    corners[1] = mad(c, upper_z, mad(b, upper_y, a * wide));
    corners[2] = mad(c, lower_z, mad(-upper_y, b, -(a * narrow)));
    corners[3] = mad(c, upper_z, mad(upper_y, b, -(a * wide)));
    corners[4] = mad(-upper_z, c, mad(b, lower_y, a * lower_wide));
    corners[5] = mad(-upper_z, c, mad(lower_y, b, -(a * lower_wide)));
    corners[6] = mad(-lower_z, c, mad(lower_narrow, a, -(b * lower_y)));
    corners[7] = mad(-lower_z, c, mad(-lower_y, b, -(a * lower_narrow)));
    [unroll] for (uint i = 0u; i < 8u; i++)
    {
        corners[i] = (d + corners[i]) - middle;
    }

    precise float3 axes[3];
    precise const float first_2 = mad(first.z, first.z, mad(first.x, first.x, first.y * first.y));
    precise const float second_2 = mad(second.z, second.z, mad(second.x, second.x, second.y * second.y));
    axes[0] = times(rsqrt(first_2), first);
    axes[1] = times(rsqrt(second_2), second);
    precise const float3 across = float3(mad(axes[1].z, axes[0].y, -times(axes[0].z, axes[1].y)),
                                         mad(axes[1].x, axes[0].z, -times(axes[0].x, axes[1].z)),
                                         mad(axes[1].y, axes[0].x, -times(axes[0].y, axes[1].x)));
    precise const float across_2 = mad(across.z, across.z, mad(across.x, across.x, across.y * across.y));
    axes[2] = times(rsqrt(across_2), across);

    const Reach one = reach(corners, axes[0]);
    const Reach two = reach(corners, axes[1]);
    const Reach three = reach(corners, axes[2]);
    precise const float limit_one = ((cell + one.most) - one.least) * 0.5;
    precise const float limit_two = ((cell - two.least) + two.most) * 0.5;
    precise const float limit_three = ((cell - three.least) + three.most) * 0.5;
    rows[0] = float4(axes[0], limit_one);
    rows[1] = float4(axes[1], limit_two);
    rows[2] = float4(axes[2], limit_three);
    rows[3] = 0.0;
}

bool in_box(Volume v, float3 place)
{
    precise const float3 from = place - v.center;
    precise const float3 along = float3(mad(v.rows[0].z, from.z, mad(v.rows[0].x, from.x, v.rows[0].y * from.y)),
                                        mad(v.rows[1].z, from.z, mad(v.rows[1].x, from.x, v.rows[1].y * from.y)),
                                        mad(v.rows[2].z, from.z, mad(v.rows[2].x, from.x, v.rows[2].y * from.y)));
    return all(abs(along) <= float3(v.rows[0].w, v.rows[1].w, v.rows[2].w));
}

// By the point of the ball around the cell that lies nearest to the volume's middle.
bool in_cone(Volume v, float3 place, float half_cell)
{
    precise const float3 towards = v.center - place;
    precise const float length_2 = mad(towards.z, towards.z, mad(towards.x, towards.x, towards.y * towards.y));
    const float3 direction = times(rsqrt(length_2), towards);
    precise const float3 from = mad(direction, min(half_cell, sqrt(length_2)), place) - v.center;
    precise const float x = mad(v.rows[2].x, from.z, mad(v.rows[1].x, from.y, times(v.rows[0].x, from.x)));
    precise const float y = mad(v.rows[2].y, from.z, mad(v.rows[1].y, from.y, times(v.rows[0].y, from.x)));
    precise const float z = mad(v.rows[2].z, from.z, mad(v.rows[1].z, from.y, times(v.rows[0].z, from.x)));

    // Which of the round slices the point lies on.
    const float4 shape = v.rows[3];
    precise const float b = mad(-shape.z, y, mad(shape.y, z, 1.0));
    const float bend = (shape.z < 0.0 || shape.z > 0.0) ? shape.z : asfloat(0x38d1b717u);
    precise const float under_root = mad(y * 4.0, bend, b * b);
    precise const float slice = times(sqrt(under_root) - b, 1.0 / (bend + bend));
    precise const float across = times(z, 1.0 / mad(slice, shape.z, 1.0));
    precise const float width = mad(shape.x, across, mad(slice, shape.w, 1.0));
    precise const float side = times(x, 1.0 / width);
    precise const float distance = sqrt(mad(side, side, mad(across, across, slice * slice)));
    precise const float fade_0 = saturate(mad(v.rows[0].w, -distance, v.rows[0].w));
    precise const float fade_1 = saturate(mad(v.rows[1].w, -distance, v.rows[1].w));
    precise const float fade_2 = saturate(mad(v.rows[2].w, -distance, v.rows[2].w));
    precise const float inside = (fade_1 * fade_0) * fade_2;
    return 0.0 < inside;
}

[numthreads(4, 4, 4)]
void main(uint3 cell : SV_DispatchThreadID, uint thread : SV_GroupIndex)
{
    const uint table_0 = ud[1].x;
    const uint table_1 = ud[1].y;
    const FrameConstants frame = frame_constants(table_0);
    const float3 grid = frame.element(1442u).xyz; // cells a unit of length, its length, volumes
    const uint count = min(uint(grid.z), VOLUMES);
    precise const float size = times(grid.y, 1.0 / grid.x);

    if (thread < count)
    {
        const uint first = 1443u + 9u * thread;
        Volume v;
        v.center = frame.element(first).xyz;
        v.box = asuint(frame.element(first + 1u).w) & BOX;
        [branch] if (v.box != 0u)
        {
            box_axes(table_1, thread, size, v.rows);
        }
        else
        {
            [unroll] for (uint i = 0u; i < 4u; i++)
            {
                v.rows[i] = frame.element(first + 5u + i);
            }
        }
        shared_volumes[thread] = v;
    }
    GroupMemoryBarrierWithGroupSync();

    precise const float3 place = grid.y * mad(0.5 + float3(cell), 1.0 / grid.x, -0.5);
    precise const float half_size = size * 0.5;
    uint2 touching = 0u;
    for (uint i = 0u; i < count; i++)
    {
        const Volume v = shared_volumes[i];
        bool touches;
        [branch] if (v.box != 0u)
        {
            touches = in_box(v, place);
        }
        else
        {
            touches = in_cone(v, place, half_size);
        }
        if (touches)
        {
            touching[i >> 5u] |= 1u << (i & 31u);
        }
    }

    RWTexture3D<float4> clusters = ResourceDescriptorHeap[table_slot(table_1, 0x20u)];
    clusters[uint3(cell.xy, cell.z * 2u)] = asfloat(touching.x).xxxx;
    clusters[uint3(cell.xy, cell.z * 2u + 1u)] = asfloat(touching.y).xxxx;
}
