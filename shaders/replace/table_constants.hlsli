// table_constants.hlsli: a table's constant views on root SRVs of their own, for a replacement.
//
// A translation reads the constant views it loads from fixed places of its tables through root SRVs
// (`t128`.. in space1): the card has their bytes by an address in the root signature, with no list word
// and no view from the heap in between. A replacement reads the same views through the table's list
// (t252) and the view heap, which costs it per load what the translation does not pay.
//
// A source that names a view with
//
//     LARP_DIRECT_VIEW(register, root parameter, entry, end)
//
// is built twice: plain (the macro is empty and the source reads the view through the lists, as before),
// and with LARP_DIRECT_CONSTANTS=1 into `direct/`, where the macro declares the raw buffer
// `larp_direct_<register>` at `t<register> space1`. The host binds there the bytes of the constant view
// at entry `entry` (32 bytes an entry) of the descriptor table at root parameter `root parameter`, as it
// binds a translation's: the view's bytes from its first, zeros past what the list read. `register` is
// 128 to 143, each once; `end` is the end of the bytes the source reads of the view (at most 65536):
// reads past it are undefined. Under LARP_DIRECT_CONSTANTS the source must read such a view ONLY through
// its `larp_direct_<register>`: the view's entry is in no list then.
//
// The numbers are literals (the build reads them from the source text, `apps/larp/build.rs`).
#ifndef LARP_TABLE_CONSTANTS_HLSLI
#define LARP_TABLE_CONSTANTS_HLSLI

// For code in the translation's own form (a decompiled translation), where a constant view is read as
//     word = <the list's dword>; placed = (word >> 31) != 0; slot = min(placed ? HEAP_VIEW_SLOT : word, NULL_SLOT);
//     <the heap's buffer at slot>.Load(((placed ? word << 4 : 0) + offset) ...)
// two more macros make the direct form with no other change (`tools/direct_views.py` writes them in):
//     word = LARP_DIRECT_WORD(register, <the list's dword>)       0 in the direct form: not placed, offset 0
//     LARP_DIRECT_OR(register, <the heap's buffer at slot>)       the root view in the direct form
// In the plain form both are their second argument.
#ifdef LARP_DIRECT_CONSTANTS
#define LARP_DIRECT_VIEW(slot, table, entry, end) ByteAddressBuffer larp_direct_##slot : register(t##slot, space1)
// Row `row` (16 bytes) of the view at `t<slot>`.
#define LARP_DIRECT_ROW(slot, row) (larp_direct_##slot.Load4((row) << 4u))
#define LARP_DIRECT_WORD(slot, list_word) 0u
#define LARP_DIRECT_OR(slot, heap_buffer) larp_direct_##slot
#else
#define LARP_DIRECT_VIEW(slot, table, entry, end) static const uint larp_direct_unused_##slot = 0u
#define LARP_DIRECT_WORD(slot, list_word) (list_word)
#define LARP_DIRECT_OR(slot, heap_buffer) (heap_buffer)
#endif

#endif
