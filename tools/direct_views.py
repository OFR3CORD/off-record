"""direct_views.py <source.hlsl> "<LARP_DIRECT_VIEW(...); ...>" [--write]

Gives a replacement written in the translation's own form (a decompiled translation) its direct constants form
(shaders/replace/table_constants.hlsli): for each view the program's translation reads through a root SRV of its
own (`off-record translate --list` prints them as LARP_DIRECT_VIEW lines) it finds the list's dword of that table entry,

    uint W = <lists>.Load(min((((BASE + <entry * 32>u) >> 5u) << 2u), 2147483584u));

and, if W is used ONLY as a constant view's word (the placed test, the slot, the placed offset with `: 0u`), wraps
it in LARP_DIRECT_WORD and every buffer taken from the heap at its slot in LARP_DIRECT_OR. A view whose word is
used any other way, or whose table cannot be told from the others, is left alone and said. Without --write it only
says what it would do. The plain build of the result must be byte-identical to the build before, and
tools/check_direct.py must pass on the direct build: run both.
"""
import re, sys
src_path, views_text = sys.argv[1], sys.argv[2]
write = '--write' in sys.argv
views = [tuple(int(x) for x in m.groups()) for m in re.finditer(r'LARP_DIRECT_VIEW\((\d+), (\d+), (\d+), (\d+)\)', views_text)]
raw = open(src_path, encoding='utf-8', newline='').read()
nl = '\r\n' if '\r\n' in raw else '\n'
s = raw.replace('\r\n', '\n')
if 'LARP_DIRECT_VIEW(' in s: sys.exit(f'{src_path}: already names direct views')
ID = r'[A-Za-z_]\w*'
BASE = r'[A-Za-z_]\w*(?:\.[xyzw])?'
# every list dword at a literal table offset: the variable, the whole right side, the table's base, the offset
word_def = re.compile(r'^(\s*)uint (%s) = (%s\.Load(?:<uint>)?\([^;]*?\(\(\((%s) \+ (\d+)u\) >> 5u\) << 2u\)[^;]*);$' % (ID, ID, BASE), re.M)
word_def0 = re.compile(r'^(\s*)uint (%s) = (%s\.Load(?:<uint>)?\([^;]*?\(\((%s) >> 5u\) << 2u\)[^;]*);$' % (ID, ID, BASE), re.M)
words = {}
for m in word_def.finditer(s):
    words.setdefault((m.group(4), int(m.group(5))), []).append(m)
for m in word_def0.finditer(s):
    words.setdefault((m.group(4), 0), []).append(m)
bases = sorted({b for b, _ in words})
tables = sorted({t for _, t, _, _ in views})
import itertools
def fits(assign):
    return all((assign[t], e * 32) in words for _, t, e, _ in views)
cands = [dict(zip(tables, perm)) for perm in itertools.permutations(bases, len(tables))] if len(bases) >= len(tables) else []
good = [a for a in cands if fits(a)]
if len(good) != 1:
    # a view with no list dword of its own form is left; the others may still be told apart
    part = [a for a in cands if any((a[t], e * 32) in words for _, t, e, _ in views)]
    best = max((sum((a[t], e * 32) in words for _, t, e, _ in views) for a in part), default=0)
    top = [a for a in part if sum((a[t], e * 32) in words for _, t, e, _ in views) == best]
    if len(top) != 1 or best == 0:
        sys.exit(f'{src_path}: the tables cannot be told apart ({len(good)} whole ways, {len(top)} best partial; table bases {bases}); nothing done')
    good = top
assign = good[0]
buffer_fns = set(re.findall(r'^ByteAddressBuffer (%s)\(uint \w+\)' % ID, s, re.M))
done, left = [], []
edits = []  # (start, end, replacement)
def count(pat): return len(re.findall(pat, s))
for slot, t, e, end in views:
    defs = words.get((assign[t], e * 32))
    if not defs:
        left.append((slot, t, e, end, 'no list dword in a known form')); continue
    ok = True; why = ''; local = []
    for m in defs:
        W = re.escape(m.group(2))
        placed = set(re.findall(r'bool (%s) = \(%s >> 31u\) != 0u;' % (ID, W), s))
        allowed = 1 + count(r'\(%s >> 31u\) != 0u' % W) + count(r'\? HEAP_VIEW_SLOT : %s\)' % W) + count(r'\? \(%s << 4u\) : 0u' % W)
        uses = count(r'\b%s\b' % W)
        if uses != allowed or len(placed) != 1:
            ok = False; why = f'{m.group(2)}: {uses - allowed} other uses, {len(placed)} placed tests'; break
        P = re.escape(placed.pop())
        p_allowed = 1 + count(r'\(%s \? HEAP_VIEW_SLOT : %s\)' % (P, W)) + count(r'%s \? \(%s << 4u\) : 0u' % (P, W))
        if count(r'\b%s\b' % P) != p_allowed:
            ok = False; why = f'the placed test of {m.group(2)} is used otherwise'; break
        local.append((m.start(3), m.end(3), f'LARP_DIRECT_WORD({slot}, {m.group(3)})'))
        slot_expr = r'min\(\(%s \? HEAP_VIEW_SLOT : %s\), NULL_SLOT\)' % (P, W)
        n_slot = count(slot_expr); n_buf = 0; n_seen = 0
        for sv in set(re.findall(r'uint (%s) = %s;' % (ID, slot_expr), s)):
            n_seen += count(r'uint %s = %s;' % (re.escape(sv), slot_expr))
            calls = [h for h in re.finditer(r'\b(%s)\(%s\)' % (ID, re.escape(sv)), s) if h.group(1) in buffer_fns]
            if count(r'\b%s\b' % re.escape(sv)) != 1 + len(calls):
                ok = False; why = f'the slot {sv} is used otherwise than as a raw buffer from the heap'; break
            for h in calls: local.append((h.start(), h.end(), f'LARP_DIRECT_OR({slot}, {h.group(0)})')); n_buf += 1
        if not ok: break
        for h in re.finditer(r'\b(%s)\(%s\)' % (ID, slot_expr), s):
            if h.group(1) not in buffer_fns: ok = False; why = f'the slot of {m.group(2)} goes to {h.group(1)}()'; break
            local.append((h.start(), h.end(), f'LARP_DIRECT_OR({slot}, {h.group(0)})')); n_buf += 1; n_seen += 1
        if ok and n_seen != n_slot: ok = False; why = f'the slot of {m.group(2)} is used {n_slot - n_seen} other ways'
        if ok and n_buf == 0: ok = False; why = f'no buffer taken at the slot of {m.group(2)}'
        if not ok: break
    if ok: edits += local; done.append((slot, t, e, end))
    else: left.append((slot, t, e, end, why))
print(f'{src_path}: tables {assign}; direct {[(v[0], v[1], v[2]) for v in done]}; left {[(v[1], v[2], v[4]) for v in left]}')
if not done or not write: sys.exit(0 if done else 2)
# registers from 128 in order, for the views done
renum = {old: 128 + k for k, (old, _, _, _) in enumerate(done)}
for a, b, text in sorted(edits, reverse=True):
    text = re.sub(r'^(LARP_DIRECT_(?:WORD|OR))\((\d+),', lambda m: f'{m.group(1)}({renum[int(m.group(2))]},', text)
    s = s[:a] + text + s[b:]
decl = '#include "table_constants.hlsli"\n// The constant views the program\'s translation reads through root SRVs of its own, read so in the direct form\n// (tools/direct_views.py; register, root parameter of the table, entry, end of the bytes read).\n'
decl += ''.join(f'LARP_DIRECT_VIEW({renum[sl]}, {t}, {e}, {end});\n' for sl, t, e, end in done)
inc = list(re.finditer(r'^#include "[^"]+"[^\n]*\n', s, re.M))
at = inc[-1].end() if inc else re.search(r'^(cbuffer|ByteAddressBuffer|Texture|static|struct|uint|float)', s, re.M).start()
s = s[:at] + decl + s[at:]
open(src_path, 'w', encoding='utf-8', newline='').write(s.replace('\n', nl))
