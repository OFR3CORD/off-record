// 8cb27ccf2d50c606, compute: CS_ScreenProbes_RadianceSpatialFilter.
// Smooths what the probes on the screen see, 8 x 8 directions a probe and a group: mixes a
// direction with the same one of the probes around and of the same place's probes a frame ago,
// and writes the probe's own light, its age and how far it has changed.
//
// Why a source of our own: for each probe around (up to 25 and four times the layers) all 64
// directions of a group unpack its record, build its frame and weigh it, which is the same for
// all of them. Here each of a group's threads does so for one probe, once, and hands it over.
// And a direction reads its eight neighbours in the probe from group memory, not the texture.
//
// The arithmetic is the console's, step by step (`precise`), the arc functions its compiler's.
//
// Interface (the translation's): b0 space0, [4] and [5] the tables, [6] the first group; s0.
#include "view_heap_layout.hlsli"
#include "table_views.hlsli"
#include "table_constants.hlsli"

cbuffer UserData : register(b0, space0)
{
    uint4 ud[2];
};

SamplerState linear_clamp : register(s0, space0);

LARP_DIRECT_VIEW(128, 1, 16, 544); // table 1 + 0x200

struct Bytes
{
    ByteAddressBuffer view;
    uint base;

    float  f1(uint at) { return asfloat(view.Load(raw_at(base, at))); }
    float2 f2(uint at) { return asfloat(view.Load2(raw_at(base, at))); }
    float3 f3(uint at) { return asfloat(view.Load3(raw_at(base, at))); }
    uint   u1(uint at) { return view.Load(raw_at(base, at)); }
    uint3  u3(uint at) { return view.Load3(raw_at(base, at)); }
};

Bytes table_bytes(uint table, uint at)
{
    const uint word = table_word(table, at);
    Bytes b;
    b.view = ResourceDescriptorHeap[raw_view_slot(word)];
    b.base = raw_view_base(word);
    return b;
}

Bytes filter_constants(uint table_1)
{
    Bytes b;
#ifdef LARP_DIRECT_CONSTANTS
    b.view = larp_direct_128;
    b.base = 0u;
#else
    const uint word = table_word(table_1, 0x200u);
    b.view = ResourceDescriptorHeap[constants_slot(word)];
    b.base = constants_base(word);
#endif
    return b;
}

static const uint SIDE = 8u;
static const float LEAST_DEPTH = asfloat(0x3727c5acu); // 1e-5
static const float LARGEST_COLOR = 65408.0;
static const uint RECORD_BYTES = 12u;

float luminance(float3 c)
{
    precise const float l = mad(asfloat(0x3d93a92au), c.z, mad(asfloat(0x3e59999au), c.x, c.y * asfloat(0x3f372474u)));
    return l;
}

// 1 / x, and a positive infinity for either zero.
float reciprocal(float x)
{
    precise const float r = 1.0 / x;
    return isinf(r) ? abs(r) : r;
}

// The console's product (v_mul_legacy_f32): 0 where either is 0, an infinity or no number beside it or not.
float legacy(float a, float b)
{
    precise const float product = a * b;
    return select(or(a == 0.0, b == 0.0), 0.0, product);
}
float3 legacy3(float3 a, float b) { return float3(legacy(a.x, b), legacy(a.y, b), legacy(a.z, b)); }

float with_sign_of(float size, float other)
{
    return 0.0 > other ? -abs(size) : abs(size);
}

float flipped_as(float value, float other)
{
    return asfloat(asuint(value) ^ (asuint(other) & 0x80000000u));
}

float3 toned(float3 c)
{
    precise const float3 t = select(1.0 < c, sqrt(c), c);
    return t;
}

float3 median(float3 a, float3 b, float3 c)
{
    return max(min(a, b), min(max(a, b), c));
}

// Three floats that share an exponent (R9G9B9E5), rounded as the console does.
uint shared_exponent(float3 color)
{
    precise const float3 c = min(max(color, 0.0), LARGEST_COLOR);
    const float largest = max(max(max(asfloat(0x37800000u), c.x), c.y), c.z);
    const uint exponent = (asuint(largest) + 0x07804000u) & 0x7f800000u;
    precise const float3 rounded = asfloat(exponent) + c;
    const uint3 bits = asuint(rounded);
    return (bits.z << 18u) | ((exponent << 4u) + 0x10000000u) | (bits.y << 9u) | (bits.x & 511u);
}

// ... and back: the three, to be times 2 to the shared one.
float3 shared_mantissas(uint bits)
{
    return float3(bits & 511u, (bits >> 9u) & 511u, (bits >> 18u) & 511u);
}
float shared_scale(uint bits)
{
    precise const float scale = exp2(float(int((bits >> 27u) - 24u)));
    return scale;
}

// A probe as its record has it.
struct Probe
{
    uint2 pixel;
    float depth; // below zero: none
    float3 normal;
    float toward; // the normal's z before it was rounded (its root's product, not stored)
    float inverse_length;
    uint kind;    // bits 24 and up
    bool has_light;
    bool has_next; // another layer behind this one
};

Probe unpacked(uint3 record)
{
    Probe p;
    p.pixel = uint2(record.x & 8191u, (record.x >> 13u) & 8191u);
    p.depth = asfloat(record.y);
    precise const float3 n = mad(asfloat(0x3c008081u), float3(record.z & 255u, (record.z >> 8u) & 255u, (record.z >> 16u) & 255u), -1.0);
    p.inverse_length = rsqrt(mad(n.z, n.z, mad(n.x, n.x, n.y * n.y)));
    p.toward = n.z;
    precise const float3 normal = n * p.inverse_length;
    p.normal = normal;
    p.kind = record.z >> 24u;
    p.has_light = ((record.x >> 26u) & 1u) != 0u;
    p.has_next = (record.x >> 31u) != 0u;
    return p;
}

// The axes across a normal: what a direction's x, y and z are made of.
struct Frame
{
    float sign;
    float3 across;
    float3 down;
};

Frame frame_of(Probe p)
{
    const float3 n = p.normal;
    const float s = n.z >= 0.0 ? 1.0 : -1.0;
    precise const float over = 1.0 / mad(p.toward, p.inverse_length, s);
    precise const float y_over = n.y * over;
    precise const float both = n.x * y_over;
    precise const float x_sign = n.x * s;
    precise const float across_x = mad(n.x * over, x_sign, -1.0);
    precise const float across_y = s * both;
    precise const float down_y = mad(y_over, n.y, -s);
    Frame f;
    f.sign = s;
    f.across = float3(across_x, across_y, x_sign);
    f.down = float3(both, down_y, n.y);
    return f;
}

float turned(float3 row, float3 direction)
{
    precise const float t = mad(row.z, direction.z, mad(row.y, direction.y, row.x * direction.x));
    return t;
}

// The direction the group's thread looks along, in the probe's own frame: from a square to the
// hemisphere, the console's way.
float3 local_direction(uint2 texel)
{
    precise const float2 square = mad(0.25, 0.5 + float2(texel), -1.0);
    precise const float u = (square.x + square.y) * 0.5;
    precise const float v = (square.x - square.y) * 0.5;
    precise const float signed_rest = (1.0 - abs(u)) - abs(v);
    precise const float radius = 1.0 - abs(signed_rest);
    precise float angle = 0.0;
    if (radius != 0.0)
    {
        angle = mad(abs(v) - abs(u), 1.0 / radius, 1.0) * asfloat(0x3f490fdbu);
    }
    precise const float turns = mad(angle, asfloat(0x3e22f983u), -trunc(angle * asfloat(0x3e22f983u)));
    precise const float part = turns == 0.0 ? turns : turns - round(turns);
    precise const float radians = part * asfloat(0x40c90fdbu);
    const float cosine = abs(part) == 0.25 ? 0.0 : cos(radians);
    const float sine = abs(part) == 0.5 ? 0.0 : sin(radians);
    precise const float around = sqrt(mad(-radius, radius, 2.0)) * radius;
    precise const float height = mad(-radius, radius, 1.0);
    precise const float3 direction = float3(with_sign_of(cosine, u) * around, with_sign_of(sine, v) * around, with_sign_of(height, signed_rest));
    return direction;
}

// Where in a probe's 8 x 8 a direction of its frame lies, in texels (and below 0 or past 8 by
// rounding).
float2 texel_of(float3 direction)
{
    const float x = abs(direction.x);
    const float y = abs(direction.y);
    precise const float t = min(x, y) * (1.0 / (asfloat(0x1f800000u) + max(x, y)));
    precise const float series = mad(mad(mad(mad(mad(t, asfloat(0xbccdf082u), asfloat(0x3d2ba368u)), t, asfloat(0x3db4962eu)), t, asfloat(0xbe7d450eu)), t, asfloat(0x3bc9c25au)), t, asfloat(0x3f22dfbeu));
    precise const float share = x < y ? mad(-series, t, asfloat(0x3f7fffbcu)) : mad(series, t, asfloat(0x36887c4bu));
    precise const float root = sqrt(1.0 - abs(direction.z));
    precise const float other = mad(root, -share, root);
    precise const float a = 0.0 > direction.z ? mad(-share, root, 1.0) : other;
    precise const float b = 0.0 > direction.z ? 1.0 - other : share * root;
    const float signed_a = flipped_as(a, direction.x);
    const float signed_b = flipped_as(b, direction.y);
    precise const float2 texel = mad(float2(signed_b + signed_a, signed_a - signed_b), 4.0, 4.0);
    return texel;
}

uint2 atlas_corner(uint probe)
{
    return uint2((probe << 3u) & 2040u, (probe >> 5u) & 134217720u);
}

// All that is the same for the group.
struct Pass
{
    uint table_0;
    uint table_1;
    Bytes constants;
    Bytes camera;
    uint3 grid;    // probes across and down, pixels a probe
    uint layers;
    float2 texel;  // of the picture
    uint index;
    Probe own;
    float2 middle; // of the probe's pixel, 0 to 1
    float3 place;  // in metres from the camera
};

float2 pixel_middle(uint2 pixel)
{
    precise const float2 m = 0.5 + float2(pixel);
    return m;
}

// Through a pixel's middle, one metre deep.
float3 ray(Bytes rows, uint3 at, float2 middle)
{
    precise const float2 ndc = mad(middle, float2(2.0, -2.0), float2(-1.0, 1.0));
    const float3 x = rows.f3(at.x);
    const float3 y = rows.f3(at.y);
    const float3 z = rows.f3(at.z);
    precise const float3 r = float3(mad(x.x, ndc.x, mad(x.y, ndc.y, x.z)), mad(y.x, ndc.x, mad(y.y, ndc.y, y.z)), mad(z.x, ndc.x, mad(z.y, ndc.y, z.z)));
    return r;
}

Pass read_pass(uint index)
{
    Pass p;
    p.table_0 = ud[1].x;
    p.table_1 = ud[1].y;
    p.constants = filter_constants(p.table_1);
    p.camera = table_bytes(p.table_1, 0x60u);
    p.grid = table_bytes(p.table_0, 0x380u).u3(1796u);
    p.layers = p.constants.u1(500u);
    p.texel = p.camera.f2(76u);
    p.index = index;
    p.own = unpacked(table_bytes(p.table_0, 0x460u).u3(index * RECORD_BYTES));
    precise const float2 middle = p.texel * pixel_middle(p.own.pixel);
    p.middle = middle;
    precise const float3 place = p.own.depth * ray(p.camera, uint3(16u, 28u, 40u), middle);
    p.place = place;
    return p;
}

static const uint IS_THERE = 1u;
static const uint HAS_LIGHT = 2u;
static const uint HAS_NEXT = 4u;

// A probe of the frame before, near where this one's place was.
struct Former
{
    float3 across;
    float3 down;
    float3 normal;
    float3 from;    // its place, from this probe's
    float by_depth; // how alike the two are
    float by_place;
    float facing;
    float age;
    float status;
    uint light;
    uint flags;
};

Former former_probe(Pass p, uint index, bool first_layer)
{
    Former f = (Former)0;
    const Probe there = unpacked(table_bytes(p.table_1, 0x80u).u3(index * RECORD_BYTES));
    if (!(there.depth < 0.0))
    {
        const Frame frame = frame_of(there);
        f.across = frame.across;
        f.down = frame.down;
        f.normal = there.normal;
        precise const float2 apart = float2(p.grid.xy) * mad(p.texel, -pixel_middle(there.pixel), p.middle);
        f.by_place = 1.0 / mad(0.25, mad(apart.x, apart.x, apart.y * apart.y), 1.0);
        precise const float over = 1.0 / max(LEAST_DEPTH, p.own.depth);
        precise const float moved = p.constants.f1(268u) + there.depth;
        precise const float by_depth = saturate(-min(legacy(abs(there.depth - p.own.depth), over), legacy(abs(moved - p.own.depth), over)) * 4.0 + 1.0);
        f.by_depth = by_depth;
        precise const float facing = max(0.0, mad(p.own.normal.z, there.normal.z, mad(p.own.normal.x, there.normal.x, p.own.normal.y * there.normal.y)));
        f.facing = facing;
        precise const float2 middle = p.texel * pixel_middle(there.pixel);
        const float3 through = ray(p.constants, uint3(336u, 352u, 368u), middle);
        precise const float3 from = mad(through, moved, -p.place);
        f.from = from;

        const uint element = min(index, ELEMENT_INDEX_MAX);
        Buffer<float4> ages = ResourceDescriptorHeap[table_slot(p.table_1, 0x20u)];
        Buffer<float4> statuses = ResourceDescriptorHeap[table_slot(p.table_1, 0x40u)];
        f.age = float(asuint(ages[element].x));
        f.status = float(asuint(statuses[element].x));
        f.flags = IS_THERE | (there.has_next ? HAS_NEXT : 0u);
        if (there.has_light && first_layer)
        {
            Buffer<float4> lights = ResourceDescriptorHeap[table_slot(p.table_1, 0x00u)];
            f.light = asuint(lights[element].x);
            f.flags |= HAS_LIGHT;
        }
    }
    return f;
}

// A probe around this one.
struct Around
{
    float3 across;
    float3 down;
    float3 normal;
    float3 from;
    float2 apart;   // on the picture, 0 to 1
    float by_depth;
    float facing;
    float3 light;   // weighed by its brightness
    uint flags;
};

Around around_probe(Pass p, uint index, bool first_layer, float scale, float exposure)
{
    Around a = (Around)0;
    const Probe there = unpacked(table_bytes(p.table_0, 0x460u).u3(index * RECORD_BYTES));
    if (!(there.depth < 0.0))
    {
        const Frame frame = frame_of(there);
        a.across = frame.across;
        a.down = frame.down;
        a.normal = there.normal;
        precise const float over = 1.0 / max(LEAST_DEPTH, p.own.depth);
        precise const float by_depth = saturate(-legacy(abs(there.depth - p.own.depth), over) * 4.0 + 1.0);
        a.by_depth = by_depth;
        precise const float2 apart = mad(pixel_middle(there.pixel), p.texel, -p.middle);
        a.apart = apart;
        precise const float2 middle = p.texel * pixel_middle(there.pixel);
        precise const float3 from = there.depth * ray(p.camera, uint3(16u, 28u, 40u), middle) - p.place;
        a.from = from;
        a.flags = IS_THERE;
        if (there.has_light && first_layer && p.own.has_light)
        {
            Buffer<float4> lights = ResourceDescriptorHeap[table_slot(p.table_1, 0xa0u)];
            const uint bits = asuint(lights[min(index, ELEMENT_INDEX_MAX)].x);
            precise const float3 light = scale * (shared_mantissas(bits) * shared_scale(bits));
            precise const float weight = 1.0 / mad(luminance(light), exposure, 1.0);
            precise const float3 weighed = light * weight;
            a.light = weighed;
            precise const float facing = saturate(mad(p.own.normal.z, there.normal.z, mad(there.normal.x, p.own.normal.x, there.normal.y * p.own.normal.y)));
            a.facing = facing;
            a.flags |= HAS_LIGHT;
        }
    }
    return a;
}

// A thread each: 4 places of the frame before with up to 8 layers, 25 places around, and the
// middle one's 7 further layers. (The title has 4 layers. Past 8 each thread works them out.)
static const uint SHARED_LAYERS = 8u;
static const uint PLACES_AROUND = 25u;

groupshared Former shared_former[4u * SHARED_LAYERS];
groupshared Around shared_around[PLACES_AROUND + SHARED_LAYERS - 1u];
groupshared float3 shared_radiance[SIDE * SIDE];
groupshared uint shared_change;

uint grid_index(Pass p, int2 at, uint layer)
{
    return p.grid.x * uint(at.y) + uint(at.x) + p.grid.x * layer * p.grid.y;
}

bool on_grid(Pass p, int2 at)
{
    return (at.x | at.y) >= 0 && uint(at.x) < p.grid.x && uint(at.y) < p.grid.y;
}

// The whole number nearest to sum / weight, by the console's exact division.
uint rounded_quotient(float sum, float weight)
{
    if (!(0.0 < weight))
    {
        return 0u;
    }
    precise const float over = 1.0 / weight;
    const uint mantissa = (asuint(weight) & 0x7fffffu) | 0x800000u;
    precise const float scale = (abs(over) * asfloat(asuint(weight) & 0x7f800000u)) * asfloat(0x34000000u);
    precise const float error = float(int(mantissa * ((asuint(over) & 0x7fffffu) | 0x800000u))) * scale;
    const int nearer = asint(over) - int(round(error));
    const int left = int((mantissa * ((uint(nearer) & 0x7fffffu) | 0x800000u)) << 1u);
    const int exact = nearer - (left > int(mantissa) ? 1 : 0) + (left < -int(mantissa) ? 1 : 0);
    const bool ordinary = ((asuint(weight) >> 23u) & 255u) - 1u <= 250u;
    precise const float quotient = mad(sum, ordinary ? asfloat(exact) : over, 0.5);
    return uint(quotient);
}

// What a sum of colors holds, and of their squares.
struct Moments
{
    precise float count;
    precise float3 sum;
    precise float3 squares;
};

float3 spread(float3 mean, float3 squares, float over)
{
    precise const float3 s = sqrt(abs(mad(-mean, mean, squares * over)));
    return s;
}

[numthreads(8, 8, 1)]
void main(uint3 group : SV_GroupID, uint3 texel : SV_GroupThreadID, uint thread : SV_GroupIndex)
{
    const Pass p = read_pass(group.x + ud[1].z);
    if (p.own.depth < 0.0)
    {
        return;
    }
    const Bytes scales = table_bytes(p.table_0, 0x2e0u);
    const float2 scale = scales.f2(0u); // to radiance, and back
    Texture2D<float4> exposures = ResourceDescriptorHeap[table_slot(p.table_0, 0xa00u)];
    const float exposed = exposures.Load(int3(0, 0, 0)).x;
    precise const float exposure = p.constants.f1(84u) * exposed;

    // Where the probe was a frame ago, on the grid; and where it is.
    Texture2D<float4> motions = ResourceDescriptorHeap[table_slot(p.table_0, 0x820u)];
    precise const float2 former_pixel = motions.Load(int3(p.own.pixel, 0)).xy + pixel_middle(p.own.pixel);
    const int2 former_cell = int2(mad(float2(p.grid.xy), p.texel * former_pixel, -0.5));
    const int2 cell = int2(p.own.pixel / p.grid.z);
    const int reach = p.grid.y * p.grid.x <= p.index ? 1 : 2;

    // Each thread one probe.
    if (thread < 4u * SHARED_LAYERS)
    {
        const uint layer = thread % SHARED_LAYERS;
        const int2 at = former_cell + int2(thread / SHARED_LAYERS / 2u, thread / SHARED_LAYERS % 2u);
        Former f = (Former)0;
        if (on_grid(p, at) && int(layer) < int(p.layers))
        {
            f = former_probe(p, grid_index(p, at, layer), layer == 0u);
        }
        shared_former[thread] = f;
    }
    else
    {
        const uint i = thread - 4u * SHARED_LAYERS;
        const uint layer = i < PLACES_AROUND ? 0u : i - PLACES_AROUND + 1u;
        const uint place = i < PLACES_AROUND ? i : PLACES_AROUND / 2u;
        const int2 off = int2(place / 5u, place % 5u) - 2;
        Around a = (Around)0;
        if (all(abs(off) <= reach) && on_grid(p, cell + off) && layer < p.layers)
        {
            a = around_probe(p, grid_index(p, cell + off, layer), layer == 0u, scale.x, exposure);
        }
        shared_around[i] = a;
    }

    const uint2 corner = atlas_corner(p.index);
    Texture2D<float4> radiance = ResourceDescriptorHeap[table_slot(p.table_1, 0x100u)];
    Texture2D<float4> distances = ResourceDescriptorHeap[table_slot(p.table_1, 0xc0u)];
    const float3 own_stored = radiance.Load(int3(corner + texel.xy, 0)).xyz;
    precise const float3 own = scale.x * own_stored;
    const float own_distance = distances.Load(int3(corner + texel.xy, 0)).x;
    shared_radiance[thread] = own_stored;
    if (thread == 0u)
    {
        shared_change = 0u;
    }
    GroupMemoryBarrierWithGroupSync();

    const float3 local = local_direction(texel.xy);
    const Frame frame = frame_of(p.own);
    precise const float3 direction = float3(
        mad(p.own.normal.x, local.z, mad(local.y, frame.down.x, local.x * frame.across.x)),
        mad(p.own.normal.y, local.z, mad(local.y, frame.down.y, frame.across.y * local.x)),
        mad(p.own.normal.z, local.z, mad(p.own.normal.y, local.y, local.x * frame.across.z)));

    // The frame before.
    precise float3 before = 0.0;
    precise float before_weight = 0.0;
    precise float3 light_before = 0.0;
    precise float light_before_weight = 0.0;
    precise float status = 0.0;
    precise float status_weight = 0.0;
    precise float age = 0.0;
    precise float age_weight = 0.0;
    {
        Texture2D<float4> former_distances = ResourceDescriptorHeap[table_slot(p.table_1, 0x120u)];
        Texture2D<float4> former_radiance = ResourceDescriptorHeap[table_slot(p.table_1, 0xe0u)];
        const float least_facing = p.constants.f1(112u);
        const float over_facing = reciprocal(1.0 - least_facing);
        for (uint place = 0u; place < 4u; place++)
        {
            const int2 at = former_cell + int2(place / 2u, place % 2u);
            if (!on_grid(p, at))
            {
                continue;
            }
            for (uint layer = 0u; int(layer) < int(p.layers); layer++)
            {
                const uint index = grid_index(p, at, layer);
                Former f;
                [branch] if (layer < SHARED_LAYERS)
                {
                    f = shared_former[place * SHARED_LAYERS + layer];
                }
                else
                {
                    f = former_probe(p, index, false);
                }
                if ((f.flags & IS_THERE) == 0u)
                {
                    break;
                }
                precise const float near = legacy(f.by_place, f.by_depth);
                // (Only the thread that writes the probe's light and changes needs these.)
                if (thread == 0u && (f.flags & HAS_LIGHT) != 0u)
                {
                    precise const float weight = legacy(shared_scale(f.light), legacy(near, f.facing));
                    light_before = mad(weight, shared_mantissas(f.light), light_before);
                    light_before_weight = mad(near, f.facing, light_before_weight);
                }
                const float3 there = float3(turned(f.across, direction), turned(f.down, direction), turned(f.normal, direction));
                const uint2 at_texel = atlas_corner(index) + min(7u, uint2(texel_of(there)));
                // Whether what it saw lies the same way from here.
                const float seen = min(own_distance, former_distances.Load(int3(at_texel, 0)).x);
                precise const float3 to = mad(seen, direction, f.from);
                precise const float3 way = legacy3(to, rsqrt(mad(to.z, to.z, mad(to.x, to.x, to.y * to.y))));
                precise const float same_way = saturate(over_facing * (mad(way.z, direction.z, mad(way.x, direction.x, way.y * direction.y)) - least_facing));
                precise const float weight = legacy(near, same_way);
                const float in_front = 0.0 < there.z ? 1.0 : 0.0;
                precise const float share = legacy(weight, in_front);
                before = mad(share, former_radiance.Load(int3(at_texel, 0)).xyz, before);
                before_weight = mad(weight, in_front, before_weight);
                if (thread == 0u)
                {
                    status = mad(f.status, f.by_depth, status);
                    status_weight = f.by_depth + status_weight;
                }
                age = mad(f.age, f.facing * f.by_depth, age);
                age_weight = mad(f.facing, f.by_depth, age_weight);
                if ((f.flags & HAS_NEXT) == 0u)
                {
                    break;
                }
            }
        }
    }
    const Bytes former_scale = table_bytes(p.table_0, 0x4c0u);
    if (0.0 < before_weight)
    {
        before = former_scale.f1(0u) * (before * (1.0 / before_weight));
    }
    const uint frames = rounded_quotient(age, age_weight);
    const bool has_light_before = !(0.0 >= light_before_weight);
    if (has_light_before)
    {
        light_before = former_scale.f1(0u) * (light_before * (1.0 / light_before_weight));
    }
    precise const float former_status = 0.0 < status_weight ? status * (1.0 / status_weight) : status;

    // The probes around.
    Moments seen_here;
    seen_here.count = 1.0;
    seen_here.sum = own;
    seen_here.squares = own * own;
    precise float weight_sum = 1.0 / mad(luminance(own), exposure, 1.0);
    precise float3 weighed = legacy3(own, weight_sum);
    Moments light;
    light.count = 0.0;
    light.sum = 0.0;
    light.squares = 0.0;
    const float narrowness = frames == 0u ? 0.0625 : 0.5; // of the filter
    precise const float2 per_cell = narrowness * float2(p.grid.xy);
    const float2 atlas_texel = table_bytes(p.table_0, 0x380u).f2(1812u);
    for (int off_x = -reach; off_x <= reach; off_x++)
    {
        for (int off_y = -reach; off_y <= reach; off_y++)
        {
            const int2 at = cell + int2(off_x, off_y);
            if (!on_grid(p, at) || p.layers == 0u)
            {
                continue;
            }
            uint layer = 0u;
            do
            {
                const uint index = grid_index(p, at, layer);
                Around a;
                [branch] if (layer < SHARED_LAYERS)
                {
                    a = shared_around[layer == 0u ? uint(off_x + 2) * 5u + uint(off_y + 2) : PLACES_AROUND + layer - 1u];
                }
                else
                {
                    a = around_probe(p, index, false, scale.x, exposure);
                }
                if ((a.flags & IS_THERE) == 0u)
                {
                    break;
                }
                precise const float2 apart = per_cell * a.apart;
                precise const float near = legacy(a.by_depth, 1.0 / mad(apart.x, apart.x, mad(apart.y, apart.y, 1.0)));
                // (Only the thread that writes the probe's light needs this.)
                if (thread == 0u && (a.flags & HAS_LIGHT) != 0u)
                {
                    precise const float weight = legacy(near, a.facing);
                    light.count = mad(near, a.facing, light.count);
                    light.sum = mad(a.light, weight, light.sum);
                    light.squares = mad(weight, a.light * a.light, light.squares);
                }
                [branch] if (index != p.index)
                {
                    const float3 there = float3(turned(a.across, direction), turned(a.down, direction), turned(a.normal, direction));
                    const float2 at_texel = texel_of(there);
                    const float2 atlas = float2(atlas_corner(index));
                    precise const float2 uv = atlas_texel * (min(max(at_texel, 0.5), 7.5) + atlas);
                    precise const float3 color = scale.x * radiance.SampleLevel(linear_clamp, uv, 0.0).xyz;
                    const float seen = min(own_distance, distances.Load(int3(atlas_corner(index) + uint2(min(7.0, at_texel)), 0)).x);
                    precise const float3 to = mad(seen, direction, a.from);
                    precise const float3 way = to * rsqrt(mad(to.z, to.z, mad(to.x, to.x, to.y * to.y)));
                    precise const float same_way = saturate(asfloat(0x419ffffeu) * (asfloat(0xbf733333u) + mad(way.z, direction.z, mad(way.x, direction.x, way.y * direction.y))));
                    const float in_front = 0.0 < there.z ? 1.0 : 0.0;
                    precise const float bright = 1.0 / mad(luminance(color), exposure, 1.0);
                    precise const float share = legacy(legacy(near, same_way), in_front);
                    precise const float weight = legacy(share, bright);
                    weighed = mad(weight, color, weighed);
                    weight_sum = mad(share, bright, weight_sum);
                    precise const float counted = a.by_depth * in_front;
                    seen_here.count = mad(a.by_depth, in_front, seen_here.count);
                    seen_here.sum = mad(counted, color, seen_here.sum);
                    seen_here.squares = mad(color * color, counted, seen_here.squares);
                }
                layer++;
            } while (p.own.has_next && layer < p.layers && off_x == 0 && off_y == 0);
        }
    }
    precise const float3 filtered = 0.0 < weight_sum ? weighed * (1.0 / weight_sum) : weighed;
    precise const float3 light_now = 0.0 < light.count ? light.sum * (1.0 / light.count) : light.sum;

    // The directions beside this one (never the first of the probe).
    [unroll] for (int x = -1; x <= 1; x++)
    {
        [unroll] for (int y = -1; y <= 1; y++)
        {
            const int2 at = int2(texel.xy) + int2(x, y);
            if (all(at >= 0) && all(at < int(SIDE)) && any(at != 0))
            {
                const float3 stored = shared_radiance[uint(at.y) * SIDE + uint(at.x)];
                precise const float3 color = scale.x * stored;
                seen_here.count = 1.0 + seen_here.count;
                seen_here.sum = mad(scale.x, stored, seen_here.sum);
                seen_here.squares = mad(color, color, seen_here.squares);
            }
        }
    }

    // As much of the frame before as fits what is seen now.
    // (Whole numbers, 0 or 1: as a float the 1 is a denormal, which the card may take for zero.)
    const uint2 has_history_and_packed = uint2(p.constants.u1(32u), p.constants.u1(44u));
    uint frames_now = 1u;
    precise float kept = 0.0;
    precise float change = 0.0;
    precise float3 result = filtered;
    precise const float over_count = 1.0 / seen_here.count;
    [branch] if (has_history_and_packed.x != 0u)
    {
        const uint most_frames = p.constants.u1(456u);
        frames_now = min(most_frames, frames + 1u);
        kept = min(p.constants.f1(56u), 1.0 - 1.0 / float(int(frames_now)));
        if (0.0 < before_weight)
        {
            precise const float3 mean = seen_here.sum * over_count;
            const float3 around = spread(mean, seen_here.squares, over_count);
            precise const float3 high = mad(seen_here.sum, over_count, around);
            precise const float3 low = mad(seen_here.sum, over_count, -around);
            const float3 tolerance = p.constants.f3(528u);
            precise const float brightness = mad(tolerance.x, exposed, tolerance.y);
            const float before_seen = toned(luminance(brightness * before).xxx).x;
            const float mean_seen = toned(luminance(brightness * mean).xxx).x;
            const float around_seen = toned(max(asfloat(0x3c23d70au), luminance(brightness * around)).xxx).x;
            // (Whether, not how much: infinity times it.)
            precise const float beyond = mad(-tolerance.z, around_seen, abs(before_seen - mean_seen));
            change = saturate(asfloat(0x7f800000u) * beyond);
            precise const float3 fitting = mad(change, median(before, low, high) - before, before);
            const float3 now = toned(filtered);
            precise const float3 mixed = mad(toned(fitting) - now, kept, now);
            result = select(1.0 < mixed, mixed * mixed, mixed);
        }
    }
    if (0.0 < change)
    {
        precise const float steps = change * 2047.0;
        InterlockedAdd(shared_change, uint(steps));
    }
    GroupMemoryBarrierWithGroupSync();

    precise const float3 stored = scale.y * result;
    const bool packed = has_history_and_packed.y != 0u;
    RWTexture2D<float4> filtered_radiance = ResourceDescriptorHeap[table_slot(p.table_1, packed ? 0x1c0u : 0x1a0u)];
    filtered_radiance[corner + texel.xy] = packed ? asfloat(shared_exponent(stored)).xxxx : float4(stored, 0.0);
    if (thread != 0u)
    {
        return;
    }

    // The probe's own light, age and changes.
    RWBuffer<float4> changes = ResourceDescriptorHeap[table_slot(p.table_1, 0x140u)];
    RWBuffer<float4> lights = ResourceDescriptorHeap[table_slot(p.table_1, 0x160u)];
    RWBuffer<float4> ages = ResourceDescriptorHeap[table_slot(p.table_1, 0x180u)];
    const uint element = min(p.index, ELEMENT_INDEX_MAX);
    precise float changed = 0.0;
    if (shared_change != 0u)
    {
        // (Of 2047 a direction.)
        precise const float share = (asfloat(0x3a001002u) * float(shared_change)) * (1.0 / (asfloat(0x3a001002u) * float(SIDE * SIDE * 2047u)));
        precise const float steep = saturate(asfloat(0x3f8e38e4u) * (asfloat(0xbdcccccdu) + saturate(p.constants.f1(468u) * share)));
        changed = exp2(asfloat(0x3e19999au) * log2(steep));
    }
    precise float status_changed = 0.0;
    if ((p.own.kind & 7u) != 2u && (p.own.kind & 3u) != 1u && 0.0 < status_weight)
    {
        status_changed = saturate(p.constants.f1(484u) * (asfloat(0x3b808081u) * abs(float(asuint(changes[element].x)) - former_status)));
    }
    precise float3 light_result = light_now;
    if (has_light_before)
    {
        // (The mean by the count of directions seen, the spread by the lights' weight: as the
        // console has it.)
        precise const float3 mean = light.sum * over_count;
        const float3 around = spread(mean, light.squares, light.count == 0.0 ? 0.0 : 1.0 / light.count);
        precise const float3 high = mad(light.sum, over_count, around);
        precise const float3 low = mad(light.sum, over_count, -around);
        precise const float3 weighed_before = (1.0 / mad(luminance(light_before), exposure, 1.0)) * light_before;
        precise const float share = legacy(exp2(legacy(p.constants.f1(128u), log2(1.0 - changed))), kept);
        precise const float3 mixed = mad(share, median(weighed_before, low, high) - light_now, light_now);
        light_result = mixed * (1.0 / mad(-luminance(mixed), exposure, 1.0));
    }
    const float4 change_before = changes[element];
    precise const float aged = (1.0 - max(changed, status_changed)) * float(int(frames_now));
    const uint steps = (uint(15.0 * status_changed) << 4u) | uint(changed * 15.0);
    changes[element] = float4(change_before.x, asfloat(steps), change_before.zw);
    lights[element] = float4(asfloat(shared_exponent(scale.y * light_result)), 0.0, 0.0, 0.0);
    ages[element] = asfloat(uint(max(int(aged), 1))).xxxx;
}
