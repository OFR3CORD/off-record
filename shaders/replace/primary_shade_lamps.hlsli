#ifndef PRIMARY_SHADE_LAMPS_INCLUDED
#define PRIMARY_SHADE_LAMPS_INCLUDED

// The local lights ("lamps"). A cell of a grid of boxes in boxes around the camera has eight words of bits, a bit a lamp; a
// lamp is a record of 512 bytes. The console walks the lamps of all its lanes together; a thread here walks its own.

struct LampCell
{
    uint first;                 // the cell's words in the buffer
    uint lamps;                 // its first 24 lamps, in the upper bits
    uint more;                  // which of the seven other words hold any
    bool any;
    bool sun;                   // the sun shines into the cell's rooms; so it does everywhere beyond the grid
};
LampCell lamp_cell(float3 world)
{
    LampCell cell;
    cell.first = 0u;
    cell.lamps = 0u;
    cell.more = 0u;
    cell.any = false;
    cell.sun = true;
    const float3 centre = c3(scene, 1756u);
    const float3 sizes = c3(scene, 1784u);              // the grid's, the lamps' strength, 1 / the first box
    const float3 off = float3(fsub(world.x, centre.x), fsub(world.y, centre.y), fsub(world.z, centre.z));
    const uint level = uint(log2_(lmul(sizes.z, hmax(hmax(abs(off.x), abs(off.y)), abs(off.z)))));
    [branch]
    if (level < 6u)
    {
        const uint side = u1(scene, 1772u);
        const float inv = rcp_(lmul(lmulk(sizes.x, 0.03125f), float(1u << level)));
        const float cells = float(int(side));
        const uint3 at = uint3(uint(lmul(cells, fmad(lmul(off.x, inv), 0.5f, 0.5f))), uint(lmul(cells, fmad(lmul(off.y, inv), 0.5f, 0.5f))),
                               uint(lmul(cells, fmad(lmul(off.z, inv), 0.5f, 0.5f))));
        cell.first = (((side * level + at.x) * side + at.y) * side + at.z) << 3u;
        const uint word = asuint(light_cells[min(cell.first, ELEMENT_INDEX_MAX)].x);
        cell.lamps = word & 0xffffff00u;
        cell.more = word & 0xffu;
        cell.any = (word & 0xffffff7fu) != 0u;
        cell.sun = (word & 0x80u) != 0u;
    }
    return cell;
}
// The cell's word `i`, its lamps; bit b is lamp 32 * i - 8 + b.
uint lamp_word(LampCell cell, uint i)
{
    [branch]
    if (i == 0u)
    {
        return cell.lamps;
    }
    uint word = 0u;
    [branch]
    if ((cell.more >> (i - 1u) & 1u) != 0u)
    {
        word = asuint(light_cells[min(cell.first + i, ELEMENT_INDEX_MAX)].x);
    }
    return word;
}

float dot3(float3 a, float3 b) { return fmad(a.z, b.z, fmad(a.x, b.x, lmul(a.y, b.y))); }
float square_sum(float3 v) { return fmad(v.z, v.z, fmad(v.x, v.x, fmul(v.y, v.y))); }
float3 unit(float3 v) { const float inv = rsq_(square_sum(v)); return float3(lmul(inv, v.x), lmul(inv, v.y), lmul(inv, v.z)); }
float half_low(uint word) { return f16tof32(word & 0xffffu); }
float half_high(uint word) { return f16tof32(word >> 16u); }
float byte_high(uint word) { return fmul(0.003921569f, float(word >> 24u)); }

// The record's rows. An axis is three halves.
struct Lamp
{
    uint4 place;                // x, y, z; 1 / range^2 (half)
    uint4 kind;                 // colour, shadow, strength; the axis and its switches; the cone
    uint4 across;               // the second axis; its cone or the picture's scale; radius and length
    uint4 fade;                 // the picture; its fade; the window over the distance; planes, back light
    uint4 tint;                 // the picture's tint and how far the light sits back; the cone's width; -; the second picture
    uint4 power;                // sizes of the pictures; the second one's share; the strength; the cone's inside
};
float3 lamp_axis(uint yx, uint z_word)
{
    const float y = half_high(yx);
    const float x = half_low(yx);
    const float z = half_low(z_word);
    const float inv = rsq_(fmad(z, z, fmad(x, x, fmad(y, y, 0.0f))));
    return float3(fmad(inv, x, 0.0f), fmad(inv, y, 0.0f), fmad(inv, z, 0.0f));
}
// a's and b's cross product, b x a.
float3 crossed(float3 a, float3 b)
{
    return float3(fmad(a.z, b.y, fneg(lmul(a.y, b.z))), fmad(a.x, b.z, fneg(lmul(a.z, b.x))), fmad(a.y, b.x, fneg(lmul(a.x, b.y))));
}

// What the lamp's planes leave of it at the point. `eight`: the console's code there knows eight and takes the second again for
// each beyond them; elsewhere it reads on.
float lamp_planes(uint record, uint count, float3 to_lamp, bool eight)
{
    float left = 1.0f;
    [loop]
    for (uint i = 0u; i < count; i += 1u)
    {
        const float4 plane = c4(lights, record + 160u + (eight && i > 7u ? 1u : i) * 32u);
        const float side = clamp01(fadd(fmad(fneg(to_lamp.z), plane.z, fmad(fneg(to_lamp.x), plane.x, lmul(fneg(to_lamp.y), plane.y))), plane.w));
        left = lmul(fmul(side, side), left);
    }
    return left;
}
// The lamp's strength at the point before its shape: its planes, and less of it up close to the camera than its own size.
float lamp_strength(uint record, uint2 kind, uint fade_word, uint size_word, float3 to_lamp, float on, float close, bool eight)
{
    [branch]
    if ((kind.y & 0x1000000u) != 0u)
    {
        const float kept = lamp_planes(record, fade_word >> 24u, to_lamp, eight);
        on = lmul(on, select((kind.y & 0x8000000u) != 0u, fsub(1.0f, kept), kept));
    }
    return lmul(fmad(f16tof32((kind.x >> 17u) & 0x7fe0u), on, 0.0f), clamp01(fmad(rcp_(hmax(0.0001f, close)), half_low(size_word), 0.0f)));
}

float lamp_range(Lamp lamp, float distance_sq)
{
    const float x = fmad(half_low(lamp.place.w), distance_sq, 0.0f);
    return clamp01(fmad(fneg(x), x, 1.0f));
}
float lamp_window(Lamp lamp, float distance_sq) { return clamp01(fmad(distance_sq, half_low(lamp.fade.w), asfloat(lamp.fade.z))); }
float lamp_falloff(Lamp lamp, float distance_sq, float strength)
{
    const float range = lamp_range(lamp, distance_sq);
    return lmul(lmul(fmul(range, range), strength), lamp_window(lamp, distance_sq));
}

struct LampShape
{
    float lit;                  // what reaches the point
    float size;                 // the lamp's size over its distance, squared
};

// A lamp with a cone. `along` is the point's place on its axis (less than 0 in front), `back` the lamp seen from a little behind.
LampShape cone_lamp(Lamp lamp, float3 axis, float3 to_lamp, float3 toward, float distance_sq, float along, float3 back, float strength, float softness)
{
    LampShape shape;
    const float before = fsub(0.0f, along);
    const float3 aside = float3(fmad(fneg(axis.x), before, fneg(to_lamp.x)), fmad(fneg(axis.y), before, fneg(to_lamp.y)), fmad(fneg(axis.z), before, fneg(to_lamp.z)));
    const float cosine = fmad(fneg(axis.z), toward.z, fmad(axis.x, fneg(toward.x), fneg(lmul(axis.y, toward.y))));
    const float in_cone = clamp01(fmad(clamp01(cosine), half_low(lamp.kind.w), half_high(lamp.kind.w)));
    const float in_cone_sq = fmul(in_cone, in_cone);
    const float curve = fmad(fmul(in_cone_sq, in_cone_sq), fmad(fneg(in_cone), in_cone, fmad(fneg(in_cone), in_cone, 3.0f)), fmad(in_cone, fneg(in_cone), in_cone));
    const float radius = half_low(lamp.across.w);
    const float radius_sq = fmad(radius, radius, 0.0f);
    shape.size = lmul(radius_sq, rcp_(fadd(fadd(radius_sq, softness), square_sum(back))));
    // The bright middle of a lamp with a shade: its width changes along the axis.
    const float past = clamp01(fmad(hmax(0.0f, fmad(before, 1.0f, fneg(half_high(lamp.power.w)))), half_low(lamp.power.w), 0.0f));
    const float narrow = half_high(lamp.tint.y);
    const float width = fmad(lmul(fmul(past, past), fmad(half_low(lamp.tint.y), 1.0f, fneg(narrow))), fmad(past, -2.0f, 3.0f), narrow);
    const float edge = clamp01(fmul(width, sqrt_(square_sum(aside))));
    const float shade = fmad(fneg(fmul(edge, edge)), fmad(edge, -2.0f, 3.0f), 1.0f);
    const float falloff = lamp_falloff(lamp, distance_sq, strength);
    shape.lit = lmul(lmul(asfloat(lamp.power.z), shape.size), lmul(lmul(lmul(falloff, in_cone), curve), shade));
    return shape;
}

// A lamp that shines to all sides, from a point or from the nearest point of a tube.
LampShape round_lamp(Lamp lamp, float distance_sq, float strength, float softness)
{
    LampShape shape;
    const float radius = half_low(lamp.across.w);
    shape.size = lmul(fmad(radius, radius, 0.0f), rcp_(fadd(distance_sq, softness)));
    shape.lit = lmul(lmul(asfloat(lamp.power.z), shape.size), lamp_falloff(lamp, distance_sq, strength));
    return shape;
}

// An angle from its cosine, by a polynomial.
float arc_cosine(float cosine)
{
    const float x = abs(cosine);
    const float arc = fmad(fmad(fmad(fmad(fmad(-0.0043601324f, x, 0.019467467f), x, -0.045130268f), x, 0.08797309f), x, -0.21453293f), x, 1.5707964f);
    const float root = sqrt_(fsub(1.0f, x));
    return select(-0.0f > cosine, lmul(arc, root), fmad(fneg(arc), root, 3.1415927f));
}

// A lamp that is a rectangle, seen from its front: its solid angle, from the angles between the four planes through its sides.
struct RectLamp
{
    float lit;
    float3 corner[4];           // the directions to its corners
    float up;                   // the point's place on its second axis
    float side;                 // and on its third
};
float edge_cosine(float limit, float at, float other_at, float3 axis, float3 other, float3 to_lamp)
{
    // The cosine from the nearest point of the rectangle's middle line to the point, against the axis.
    const float held = select(0.0f <= at, limit, fneg(limit));
    const float3 v = float3(fmad(fneg(held), axis.x, fmad(fneg(other_at), other.x, fneg(to_lamp.x))), fmad(fneg(held), axis.y, fmad(fneg(other_at), other.y, fneg(to_lamp.y))),
                            fmad(fneg(held), axis.z, fmad(fneg(other_at), other.z, fneg(to_lamp.z))));
    const float3 n = unit(v);
    const float cosine = fmad(n.z, axis.z, fmad(n.x, axis.x, lmul(n.y, axis.y)));
    return select(0.0f <= at, fneg(cosine), cosine);
}
RectLamp rect_lamp(Lamp lamp, float3 up_axis, float3 side_axis, float3 to_lamp, float distance_sq, float strength)
{
    RectLamp rect;
    const float tall = half_low(lamp.across.w);
    const float wide = half_high(lamp.across.w);
    rect.up = fmad(fneg(to_lamp.z), up_axis.z, fmad(fneg(to_lamp.x), up_axis.x, fneg(lmul(to_lamp.y, up_axis.y))));
    rect.side = fmad(fneg(to_lamp.z), side_axis.z, fmad(fneg(to_lamp.x), side_axis.x, fneg(lmul(to_lamp.y, side_axis.y))));
    const float3 b = up_axis;
    const float3 c = side_axis;
    const float3 slant = float3(fmad(b.x, tall, fneg(fmad(c.x, wide, 0.0f))), fmad(b.y, tall, fneg(fmad(c.y, wide, 0.0f))), fmad(b.z, tall, fneg(fmad(c.z, wide, 0.0f))));
    rect.corner[0] = unit(float3(fadd(slant.x, to_lamp.x), fadd(slant.y, to_lamp.y), fadd(slant.z, to_lamp.z)));
    rect.corner[1] = unit(float3(fmad(fneg(c.x), wide, fmad(tall, fneg(b.x), to_lamp.x)), fmad(fneg(c.y), wide, fmad(tall, fneg(b.y), to_lamp.y)),
                                 fmad(fneg(c.z), wide, fmad(tall, fneg(b.z), to_lamp.z))));
    rect.corner[2] = unit(float3(fmad(c.x, wide, fmad(b.x, tall, to_lamp.x)), fmad(c.y, wide, fmad(b.y, tall, to_lamp.y)), fmad(c.z, wide, fmad(b.z, tall, to_lamp.z))));
    rect.corner[3] = unit(float3(fsub(to_lamp.x, slant.x), fsub(to_lamp.y, slant.y), fsub(to_lamp.z, slant.z)));
    const float3 side_a = unit(crossed(rect.corner[0], rect.corner[1]));
    const float3 side_b = unit(crossed(rect.corner[2], rect.corner[0]));
    const float3 side_c = unit(crossed(rect.corner[3], rect.corner[2]));
    const float3 side_d = unit(crossed(rect.corner[1], rect.corner[3]));
    const float angles = fadd(fadd(fadd(fadd(-6.2831855f, arc_cosine(dot3(side_a, side_b))), arc_cosine(dot3(side_b, side_c))), arc_cosine(dot3(side_c, side_d))),
                              arc_cosine(dot3(side_d, side_a)));
    // Two soft edges, one over each axis.
    const float edge_up = clamp01(fmad(edge_cosine(tall, rect.up, rect.side, b, c, to_lamp), half_low(lamp.kind.w), half_high(lamp.kind.w)));
    const float edge_side = clamp01(fmad(edge_cosine(wide, rect.side, rect.up, c, b, to_lamp), half_low(lamp.across.z), half_high(lamp.across.z)));
    const float power = fadd(lmul(lmul(asfloat(lamp.power.z), strength), lamp_window(lamp, distance_sq)), 0.0f);
    const float edges = fmul(fmul(lamp_range(lamp, distance_sq), edge_up), edge_side);
    rect.lit = lmul(lmul(fmul(fadd(fmul(power, fadd(fmul(-2.0f, edge_up), 3.0f)), 0.0f), fmad(edge_side, -2.0f, 3.0f)), fmul(edges, edges)), hmax(0.0f, angles));
    return rect;
}

float3 lamp_colour(uint word)
{
    const float4 colour = c4(light_colours, (word & 511u) << 4u);
    return float3(lmul(colour.x, colour.w), lmul(colour.y, colour.w), lmul(colour.z, colour.w));
}

// The light of all lamps of the point's cell that scatters in water there: no surface, no shadows.
float3 lamps_in_water(float3 world, uint kind)
{
    float3 sum = 0.0f;
    const LampCell cell = lamp_cell(world);
    [branch]
    if (!cell.any)
    {
        return sum;
    }
    const float from_origin = sqrt_(square_sum(world));
    const float close = fmul(5e-06f, from_origin);
    const float softness = lmulk(from_origin, 0.025f);
    [loop]
    for (uint i = 0u; i < 8u; i += 1u)
    {
        uint left = lamp_word(cell, i);
        [loop]
        while (left != 0u)
        {
            const uint bit = firstbitlow(left);
            left &= left - 1u;
            const uint record = (i * 32u - 8u + bit) << 9u;
            Lamp lamp;
            lamp.place = u4(lights, record);
            lamp.kind = u4(lights, record + 16u);
            lamp.across = u4(lights, record + 32u);
            lamp.fade = u4(lights, record + 48u);
            [branch]
            if ((lamp.kind.z & 0x20000u) != 0u)
            {
                continue;
            }
            const float3 to_lamp = float3(fsub(asfloat(lamp.place.x), world.x), fsub(asfloat(lamp.place.y), world.y), fsub(asfloat(lamp.place.z), world.z));
            const float strength = lamp_strength(record, lamp.kind.xz, lamp.fade.w, lamp.across.w, to_lamp, select((lamp.kind.z & 0x100000u) != 0u, 0.0f, 1.0f), close, kind == 1u);
            [branch]
            if (!or(0.0f < strength, 0.0f > strength))
            {
                continue;
            }
            lamp.tint = u4(lights, record + 64u);
            lamp.power = u4(lights, record + 80u);
            const float3 axis = lamp_axis(lamp.kind.y, lamp.kind.z);
            const float distance_sq = square_sum(to_lamp);
            const float along = dot3(to_lamp, axis);
            const uint shape = lamp.kind.z >> 30u;
            float lit = 0.0f;
            [branch]
            if (shape == 1u)
            {
                const float inv = rsq_(distance_sq);
                const float3 toward = float3(lmul(inv, to_lamp.x), lmul(inv, to_lamp.y), lmul(inv, to_lamp.z));
                const float sits_back = byte_high(lamp.tint.x);
                const float3 back = float3(fmad(sits_back, axis.x, to_lamp.x), fmad(sits_back, axis.y, to_lamp.y), fmad(sits_back, axis.z, to_lamp.z));
                lit = cone_lamp(lamp, axis, to_lamp, toward, distance_sq, along, back, strength, softness).lit;
            }
            else if (shape == 3u)
            {
                [branch]
                if (-0.0f > along)
                {
                    const float3 up_axis = lamp_axis(lamp.across.x, lamp.across.y);
                    lit = rect_lamp(lamp, up_axis, crossed(up_axis, axis), to_lamp, distance_sq, strength).lit;
                }
            }
            else
            {
                float nearest_sq = distance_sq;
                [branch]
                if (shape == 2u)
                {
                    const float length_of = half_high(lamp.across.w);
                    const float back_half = fneg(lmulk(length_of, 0.5f));
                    const float3 tube = float3(fmad(length_of, axis.x, 0.0f), fmad(length_of, axis.y, 0.0f), fmad(length_of, axis.z, 0.0f));
                    const float3 begin = float3(fmad(axis.x, back_half, asfloat(lamp.place.x)), fmad(axis.y, back_half, asfloat(lamp.place.y)), fmad(axis.z, back_half, asfloat(lamp.place.z)));
                    const float3 from_begin = float3(fsub(world.x, begin.x), fsub(world.y, begin.y), fsub(world.z, begin.z));
                    const float share = clamp01(fmul(dot3(from_begin, tube), rcp_(square_sum(tube))));
                    nearest_sq = square_sum(float3(fmad(share, tube.x, fsub(begin.x, world.x)), fmad(share, tube.y, fsub(begin.y, world.y)), fmad(share, tube.z, fsub(begin.z, world.z))));
                }
                lit = round_lamp(lamp, nearest_sq, strength, softness).lit;
            }
            [branch]
            if (0.0f < lit)
            {
                const float scattered = lmulk(lit, 0.07957747f);
                const float3 colour = lamp_colour(lamp.kind.x);
                sum = float3(fmad(scattered, colour.x, sum.x), fmad(scattered, colour.y, sum.y), fmad(scattered, colour.z, sum.z));
            }
        }
    }
    return sum;
}

#endif
