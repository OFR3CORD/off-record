// How a replacement reaches the views of the title's descriptor tables, as the translation
// does (README.md, "Descriptors"). Include after view_heap_layout.hlsli. Declares t252 and
// t253 of space1: a file that includes this declares neither itself.
#ifndef LARP_TABLE_VIEWS_INCLUDED
#define LARP_TABLE_VIEWS_INCLUDED

ByteAddressBuffer table_slots : register(t252, space1); // larp_shader::emit::SLOT_TABLES
ByteAddressBuffer view_shifts : register(t253, space1); // larp_shader::emit::SLOT_SHIFTS

static const uint SHIFT_SLOTS_MAX = 2097151u;
// The translation bounds every raw byte offset so.
static const uint RAW_OFFSET_MAX = 2147483584u;
// ... and every typed-buffer element index so.
static const uint ELEMENT_INDEX_MAX = 134217727u;

// The list dword of the descriptor at byte `at` of the table whose user-data dword is `table`:
// a host view slot, or with the top bit set a place in the heap view.
uint table_word(uint table, uint at)
{
    return table_slots.Load(((table + at) >> 5u) << 2u);
}

// The view heap slot of that descriptor, for a texture or a typed buffer.
uint table_slot(uint table, uint at)
{
    return min(table_word(table, at), NULL_SLOT);
}

// A raw (byte-address) view from list dword `w`: its heap slot, and the byte of the view
// bound at which the console's view begins. One to read from may lie in the heap view (the top
// bit set: emit/shader.rs, BYTES_IN_HEAP); one to write to has a slot of its own.
uint raw_view_slot(uint w)
{
    return min(((w >> 31u) != 0u) ? HEAP_VIEW_SLOT : w, NULL_SLOT);
}
uint raw_rw_view_slot(uint w)
{
    return min(w, NULL_SLOT);
}
uint raw_view_base(uint w)
{
    bool placed = (w >> 31u) != 0u;
    uint in_heap = (w << 4u) | ((w >> 26u) & 12u);
    return placed ? in_heap : view_shifts.Load(min(w, SHIFT_SLOTS_MAX) << 2u);
}

// A byte offset of a raw view that begins at byte `base`, as the translation bounds it.
uint raw_at(uint base, uint offset)
{
    const uint sum = base + offset;
    return min(sum < base ? offset : sum, RAW_OFFSET_MAX);
}

// A table's constant view from list dword `e`: the raw view holding its constants and the
// byte they begin at (in the heap view when the top bit is set, else byte 0 of a view of
// their own).
uint constants_slot(uint e)
{
    return min(((e >> 31u) != 0u) ? HEAP_VIEW_SLOT : e, NULL_SLOT);
}
uint constants_base(uint e)
{
    return ((e >> 31u) != 0u) ? (e << 4u) : 0u;
}

#endif
