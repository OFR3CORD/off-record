// How a replacement reaches the views of the title's descriptor tables, as the translation of
// a replaced program does (README.md, "Descriptors"). Include after view_heap_layout.hlsli.
// Declares t252 and t253 of space1: a file that includes this declares neither itself.
#ifndef LARP_TITLE_TABLES_INCLUDED
#define LARP_TITLE_TABLES_INCLUDED

ByteAddressBuffer title_table_lists : register(t252, space1); // larp_shader::emit::SLOT_TABLES
ByteAddressBuffer title_view_shifts : register(t253, space1); // larp_shader::emit::SLOT_SHIFTS

// The translation bounds a slot it reads a shift for, and every raw byte offset, so.
static const uint SHIFT_SLOT_MAX = 2097151u;
static const uint RAW_OFFSET_MAX = 2147483584u;

// The list's dword for the descriptor at byte `at` of the table whose user-data dword is
// `table`: a view heap slot, or with the top bit set a place in the heap view.
uint table_word(uint table, uint at)
{
    return title_table_lists.Load(((table + at) >> 5u) << 2u);
}

// A texture or a typed buffer of a table: its view heap slot.
uint table_slot(uint table, uint at)
{
    return min(table_word(table, at), NULL_SLOT);
}

// A buffer the code reads by bytes (a constant view, or a buffer view read as dwords): where
// its bytes are. `view` is the raw view to read and `base` the byte the title's view begins at.
struct TitleBytes
{
    uint view;
    uint base;
};

// The bytes of a table's constant view, from its list dword: in the heap view when the top
// bit is set, else a raw view of their own from byte 0.
TitleBytes table_constants(uint table, uint at)
{
    uint word = table_word(table, at);
    bool in_heap = (word >> 31u) != 0u;
    TitleBytes b;
    b.view = min(in_heap ? HEAP_VIEW_SLOT : word, NULL_SLOT);
    b.base = in_heap ? (word << 4u) : 0u;
    return b;
}

// The bytes of a table's buffer view read by dwords: as a constant view's, but a raw view of
// its own begins up to 12 bytes before the title's view (the shift, in t253).
TitleBytes table_buffer(uint table, uint at)
{
    uint word = table_word(table, at);
    bool in_heap = (word >> 31u) != 0u;
    TitleBytes b;
    b.view = min(in_heap ? HEAP_VIEW_SLOT : word, NULL_SLOT);
    b.base = in_heap ? ((word << 4u) | ((word >> 26u) & 12u)) : title_view_shifts.Load(min(word, SHIFT_SLOT_MAX) << 2u);
    return b;
}

// The byte offset `at` of such a buffer, as the translation bounds it: a sum that wraps reads
// from the offset alone.
uint title_byte(TitleBytes b, uint at)
{
    uint sum = at + b.base;
    return min(sum < b.base ? at : sum, RAW_OFFSET_MAX);
}

uint4 title_load4(TitleBytes b, uint at)
{
    ByteAddressBuffer view = ResourceDescriptorHeap[b.view];
    return view.Load4(title_byte(b, at));
}
uint title_load(TitleBytes b, uint at)
{
    ByteAddressBuffer view = ResourceDescriptorHeap[b.view];
    return view.Load(title_byte(b, at));
}

#endif
