"""check_direct.py <shader-replace folder>: for every direct/<name>.dxil, the bytes its code reads of each root
SRV t128..t143 against the end its .direct file names: every rawBufferLoad through such a view must be at a
constant offset and end at or before the view's end. Needs dxc (DXC env)."""
import os, re, subprocess, sys, glob
root = sys.argv[1]; dxc = os.environ.get('DXC', 'dxc')
bad = 0
def most(t, v, depth=0):
    """The most the i32 value `v` can be: a literal, an unsigned minimum with one, a choice between two."""
    if v.isdigit(): return int(v)
    if depth > 4 or not v.startswith('%'): return None
    d = re.search(r'^\s*' + re.escape(v) + r' = (.*)$', t, re.M)
    if not d: return None
    d = d.group(1)
    m = re.match(r'call i32 @dx\.op\.binary\.i32\(i32 40, i32 ([^,]+), i32 ([^)]+)\)', d)
    if m:
        a, b = most(t, m.group(1), depth + 1), most(t, m.group(2), depth + 1)
        return min(x for x in (a, b) if x is not None) if (a is not None or b is not None) else None
    m = re.match(r'select i1 [^,]+, i32 ([^,]+), i32 (\S+)', d)
    if m:
        a, b = most(t, m.group(1), depth + 1), most(t, m.group(2), depth + 1)
        return None if a is None or b is None else max(a, b)
    return None
for f in sorted(glob.glob(os.path.join(root, 'direct', '*.dxil'))):
    name = os.path.basename(f)[:-5]
    ends = {}
    for line in open(os.path.join(root, 'direct', name + '.direct')):
        w = line.split('#')[0].split()
        if len(w) == 4: ends[int(w[0], 0)] = int(w[3], 0)
    t = subprocess.run([dxc, '-dumpbin', f], capture_output=True, text=True).stdout
    made = {m.group(1): int(m.group(2)) for m in re.finditer(r'(%\d+) = call %dx\.types\.Handle @dx\.op\.createHandleFromBinding\(i32 217, %dx\.types\.ResBind \{ i32 (\d+), i32 \d+, i32 1, i8 0 \}', t) if 128 <= int(m.group(2)) < 144}
    ann = {m.group(1): made[m.group(2)] for m in re.finditer(r'(%\d+) = call %dx\.types\.Handle @dx\.op\.annotateHandle\(i32 216, %dx\.types\.Handle (%\d+),', t) if m.group(2) in made}
    seen = {s: 0 for s in ends}; loads = {s: 0 for s in ends}; why = []
    for m in re.finditer(r'@dx\.op\.rawBufferLoad\.\w+\(i32 139, %dx\.types\.Handle (%\d+), (i32 [^,]+), [^,]+, i8 (\d+),', t):
        if m.group(1) not in ann: continue
        slot = ann[m.group(1)]
        at = most(t, m.group(2)[4:])
        if at is None: why.append(f't{slot}: a load at an offset the code computes ({m.group(2)})'); continue
        end = at + (4 * bin(int(m.group(3))).count('1') if int(m.group(3)) in (1, 3, 7, 15) else 16)
        if slot not in ends: why.append(f't{slot}: bound but not in the .direct file'); continue
        seen[slot] = max(seen[slot], end); loads[slot] += 1
    for s, e in ends.items():
        if s not in made.values(): why.append(f't{s}: named in the .direct file, not bound by the code')
        elif seen[s] > e: why.append(f't{s}: reads to byte {seen[s]}, its end is {e}')
    print(name, ' '.join(f't{s}:{loads[s]} loads to {seen[s]} of {ends[s]}' for s in sorted(ends)), 'OK' if not why else 'FAIL ' + '; '.join(why))
    bad += bool(why)
sys.exit(1 if bad else 0)
