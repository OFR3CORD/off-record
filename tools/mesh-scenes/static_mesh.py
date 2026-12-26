"""Scenes for crates/larp-gpu/tests/mesh_replacement.rs: the inputs of the static-mesh family of
console mesh programs (0a2ea81ca59d6510 and its relatives), made up from the layout the console
code reads. Nothing here comes from the title's files.

  python -I static_mesh.py <out folder> [--meshlets N] [--seed S] [--shadow [--form2]]

writes one folder per scene (scene.txt and the buffers) and prints their names, `;`-joined, as
LARP_MESH_SCENES takes them. The scenes differ in camera, vertex formats, the colour mode, the
meshlet list (direct or picked through the heap) and the per-vertex transform index, so that
every branch of the program is taken by some scene, and every 8-bit and many 16-bit stream
values occur.

What the program reads (root parameter, byte in its table):
  table 0: +0xa0 transforms (48 bytes each: three rows of four), +0x600 UV transforms (96 a
           material), +0xa00 materials (1580 each), +0xaa0 wetness (100 each), +0xac0 the
           transform remap's bits, +0xb20 draws (48 each)
  table 1: +0x00 object block, +0x40 draw number, +0x60 colour table (16 each), +0xa0 meshlets,
           +0xc0 motion scale, +0xe0 camera, +0x100 colour index table, +0x120 view constants
  table 2: +0x00 UV constants
  root 3:  the vertex buffer (header of stream words, then the streams)
  root 4:  dword 0: flags (bit 28: meshlet list picked from the heap)
"""
import math, os, random, struct, sys

def f32(x): return struct.pack('<f', x)
def u32(x): return struct.pack('<I', x & 0xffffffff)

class Buf:
    def __init__(self, size=0, rnd=None, lo=-1.0, hi=1.0):
        self.b = bytearray(size)
        if rnd is not None:
            for i in range(0, size - 3, 4):
                self.b[i:i+4] = f32(rnd.uniform(lo, hi))
    def room(self, end):
        if len(self.b) < end: self.b.extend(bytes(end - len(self.b)))
    def u(self, at, v): self.room(at + 4); self.b[at:at+4] = u32(v); return self
    def f(self, at, v): self.room(at + 4); self.b[at:at+4] = f32(v); return self
    def put(self, at, data): self.room(at + len(data)); self.b[at:at+len(data)] = data; return self
    def append(self, data):
        at = len(self.b); self.b.extend(data)
        while len(self.b) % 4: self.b.append(0)
        return at

def torus(nu, nv, R=0.62, r=0.27):
    """Positions in [-1, 1]^3, unit normals, tangents, uv; triangles."""
    P, N, T, UV, tris = [], [], [], [], []
    for i in range(nu):
        a = 2 * math.pi * i / nu
        for j in range(nv):
            b = 2 * math.pi * j / nv
            n = (math.cos(a) * math.cos(b), math.sin(a) * math.cos(b), math.sin(b))
            P.append(((R + r * math.cos(b)) * math.cos(a), (R + r * math.cos(b)) * math.sin(a), r * math.sin(b)))
            N.append(n)
            T.append((-math.sin(a), math.cos(a), 0.0))
            UV.append((i / nu, j / nv))
    for i in range(nu):
        for j in range(nv):
            a, b = i * nv + j, ((i + 1) % nu) * nv + j
            c, d = i * nv + (j + 1) % nv, ((i + 1) % nu) * nv + (j + 1) % nv
            tris += [(a, b, c), (b, d, c)]
    return P, N, T, UV, tris

def meshlets(tris, rnd, most_v=128, most_p=128):
    """Triangles in order into meshlets of at most 128 vertices and 128 triangles; some small."""
    out, verts, prims = [], [], []
    limit_v, limit_p = most_v, most_p
    for t in tris:
        new = [v for v in dict.fromkeys(t) if v not in verts]
        if len(verts) + len(new) > limit_v or len(prims) + 1 > limit_p:
            out.append((verts, prims)); verts, prims = [], []
            # every eighth meshlet is a small one, and 64-vertex ones occur
            k = len(out) % 8
            limit_v, limit_p = (most_v, most_p) if k < 5 else (64, 126) if k < 7 else (rnd.randint(3, 24), rnd.randint(1, 20))
            new = list(dict.fromkeys(t))
        verts += new
        prims.append(tuple(verts.index(v) for v in t))
    if prims: out.append((verts, prims))
    return out

def oct_encode(n):
    s = abs(n[0]) + abs(n[1]) + abs(n[2])
    x, y, z = n[0] / s, n[1] / s, n[2] / s
    if z < 0:
        x, y = (1 - abs(y)) * (1 if x >= 0 else -1), (1 - abs(x)) * (1 if y >= 0 else -1)
    return x, y

def scene(out, name, rnd, o):
    d = os.path.join(out, name); os.makedirs(d, exist_ok=True)
    P, N, T, UV, tris = torus(o['nu'], o['nv'])
    ml = meshlets(tris, rnd)
    lines = ['# ' + ' '.join(f'{k}={v}' for k, v in sorted(o.items())), f'groups {len(ml) + o.get("extra_groups", 0)}']
    files = {}
    def add(kind, where, key, buf, extra=''):
        files[key + '.bin'] = bytes(buf.b)
        lines.append(f'{kind} {where} {key}.bin{extra}'.replace('  ', ' '))

    # --- the vertex buffer: a header of stream words, then the streams
    nvert = len(P)
    vb = Buf(0x80)
    def stream(word_at, fmt, stride, data):
        at = vb.append(data)
        vb.u(word_at, fmt | stride << 3 | at << 7)
    # position: 24 bits x, 24 bits y, 16 bits z in two dwords; scale and offset in the header
    sx, sy, sz = 2.0 / 0xffffff, 2.0 / 0xffffff, 2.0 / 0xffff
    pos = bytearray()
    for p in P:
        xi = min(0xffffff, int((p[0] + 1) / sx + 0.5)); yi = min(0xffffff, int((p[1] + 1) / sy + 0.5)); zi = min(0xffff, int((p[2] + 1) / sz + 0.5))
        pos += u32(xi << 8 | (yi & 0xff)) + u32(zi << 16 | yi >> 8)
    stream(0x00, 0, 8, pos)
    for k, v in enumerate((-1.0, -1.0, -1.0)): vb.f(0x60 + 4 * k, v)
    vb.u(0x6c, o['axis'])
    for k, v in enumerate((sx, sy, sz)): vb.f(0x70 + 4 * k, v)
    vb.f(0x7c, o['uv_scale'])
    # colour 1: four unorm bytes (format 6) or four floats; its alpha picks the colour index
    def colour(i, salt):
        if o.get('all_values'): return bytes((i * (2 * k + 1) + salt * 61 + k * 17) & 0xff for k in range(4))
        return bytes(((i * 7 + salt * 31 + k * 53 + (i >> 8)) * 37 + rnd.randrange(256)) & 0xff for k in range(4))
    if o['colour1_bytes']:
        stream(0x04, 6, 4, b''.join(colour(i, 1) for i in range(nvert)))
    else:
        stream(0x04, 0, 16, b''.join(f32(rnd.random()) + f32(rnd.random()) + f32(rnd.random()) + f32(rnd.randrange(256) / 255.0) for i in range(nvert)))
    # normal and tangent in one dword: bit 31 set, 10 + 10 bits of the normal and 10 of the
    # tangent's angle; clear, 8 + 8 of the normal and 7 + 7 of the tangent. Bit 30: handedness.
    nrm = bytearray()
    for i in range(nvert):
        x, y = oct_encode(N[i])
        if (i % 3 != 0) if o['normals'] == 'mixed' else o['normals'] == 'angle':
            w = 0x80000000 | int((x * 0.5 + 0.5) * 1023 + 0.5) | int((y * 0.5 + 0.5) * 1023 + 0.5) << 10 | rnd.randrange(1024) << 20
        else:
            tx, ty = oct_encode(T[i])
            w = int((x * 0.5 + 0.5) * 255 + 0.5) | int((y * 0.5 + 0.5) * 255 + 0.5) << 8 | int((tx * 0.5 + 0.5) * 127 + 0.5) << 16 | int((ty * 0.5 + 0.5) * 127 + 0.5) << 23
        nrm += u32(w | (rnd.randrange(2) << 30))
    stream(0x08, 0, 4, nrm)
    # four UV sets: two signed 16-bit words (times the header's scale), or two floats (format 2)
    for word_at, salt in ((0x0c, 0), (0x10, 1), (0x38, 2), (0x3c, 3)):
        if o['uv_floats'] & (1 << salt):
            stream(word_at, 2, 8, b''.join(f32(UV[i][0] * 4 + salt) + f32(UV[i][1] * 4 - salt) for i in range(nvert)))
        else:
            if o.get('all_values'):
                # every 16-bit value: eight runs (four sets, two words), each of the vertex count, 8192 apart
                stream(word_at, 0, 4, b''.join(struct.pack('<HH', (i + salt * 16384) & 0xffff, (i + salt * 16384 + 8192) & 0xffff) for i in range(nvert)))
            else:
                stream(word_at, 0, 4, b''.join(struct.pack('<HH', (i * 257 + salt * 8191 + rnd.randrange(4)) & 0xffff, rnd.randrange(65536)) for i in range(nvert)))
    # a second normal, 10 + 10 + 10 unorm
    t10 = bytearray()
    for i in range(nvert):
        n = [N[i][k] * 0.5 + 0.5 for k in range(3)]
        if o.get('all_values'):
            t10 += u32((i & 1023) | ((i * 7 + 341) & 1023) << 10 | ((i * 13 + 682) & 1023) << 20); continue
        t10 += u32(int(n[0] * 1023 + 0.5) | int(n[1] * 1023 + 0.5) << 10 | int(n[2] * 1023 + 0.5) << 20 | rnd.randrange(4) << 30)
    stream(0x2c, 0, 4, t10)
    stream(0x30, 0, 4, b''.join(colour(i, 2) for i in range(nvert)))
    stream(0x34, 0, 4, b''.join(colour(i, 3) for i in range(nvert)))
    # the per-vertex transform index: bytes or words
    transforms = 24
    if o['vertex_index'] == 1:
        at = vb.append(bytes(rnd.randrange(transforms) for i in range(nvert))); vb.u(0x20, at << 7)
    elif o['vertex_index'] == 2:
        at = vb.append(b''.join(struct.pack('<H', rnd.randrange(transforms)) for i in range(nvert))); vb.u(0x20, at << 7)
    vb.room(len(vb.b) + 64)
    files['vb.bin'] = bytes(vb.b); lines.append('root 3 vb.bin')

    # --- meshlets: three header words, 16 bytes a meshlet, the primitives, the vertex lists
    count = len(ml)
    mb = Buf(12 + 16 * count)
    prims = bytearray(); lists = bytearray(); recs = []
    for verts, pr in ml:
        recs.append((len(verts), len(pr), len(prims) // 4, len(lists) // 2))
        for a, b, c in pr: prims += u32(a | b << 7 | c << 14)
        for v in verts: lists += struct.pack('<H', v)
    if o.get('bad_index'):
        # one primitive names a vertex past its meshlet's count: the program culls it
        v, p, pat, _ = recs[1]
        prims[pat * 4:pat * 4 + 4] = u32(0 | 1 << 7 | min(127, v) << 14)
    while len(lists) % 4: lists += b'\0\0'
    mode = {0: 0x60000000, 1: 0 << 17, 2: 1 << 17}[o['vertex_index']]
    default_index = 5 if o['vertex_index'] == 0 else 0
    mb.u(0, count | default_index << 17 | mode).u(4, len(prims) // 4)
    for k, (v, p, pat, lat) in enumerate(recs):
        assert 1 <= v <= 128 and 1 <= p <= 128 and pat < 1 << 17 and lat < 1 << 17
        mb.u(12 + 16 * k, (v - 1) | (p - 1) << 7 | (lat >> 16) << 14 | (pat >> 16) << 15)
        mb.u(16 + 16 * k, (lat & 0xffff) | (pat & 0xffff) << 16)
    mb.b += prims + lists
    add('raw', '1 0xa0', 'meshlets', mb)
    flags = 0
    if o['picked']:
        # the meshlet of each group through a list of 16-bit numbers picked from the heap
        slot, first = 77, 48
        order = list(range(count)); rnd.shuffle(order)
        pick = Buf(); pick.b += bytes(2 * first) + b''.join(struct.pack('<H', m) for m in order) + bytes(64)
        files['picked.bin'] = bytes(pick.b); lines.append(f'heap {slot} picked.bin r16_uint')
        flags = 0x10000000 | slot | (first << 6)
        assert first % 16 == 0
    lines.append(f'const 4 0 {flags:#x}')

    # --- the draw, its materials and tables
    draw, mat_a, mat_b = 3, 2, 1
    add('raw', '1 0x40', 'drawno', Buf(0x40, rnd).u(0x14, draw))
    add('raw', '0 0xb20', 'draws', Buf(48 * 8, rnd).u(draw * 48 + 36, mat_a << 16 | 0x1234).u(draw * 48 + 4, mat_b << 16 | 0x4321))
    ob = Buf(0x100, rnd).u(0x30, 4).u(0x34, 4 + 64).u(0x54, 3).u(0x74, 0xffffffff)
    if o['remap']:
        ob.u(0x74, 16)
        rb = Buf(16 + 0x400 + 16)
        for i in range(0, 0x400, 4): rb.u(16 + i, rnd.randrange(1 << 16) | rnd.randrange(8) << 16)
        add('raw', '0 0xac0', 'remap', rb)
    add('raw', '1 0x00', 'object', ob)
    # transforms: rotations about z and x with a small offset, the previous frame's a little off
    xf = Buf(48 * 4200)
    def rows(angle, tilt, off):
        ca, sa, ct, st = math.cos(angle), math.sin(angle), math.cos(tilt), math.sin(tilt)
        m = [[ca, -sa, 0], [sa * ct, ca * ct, -st], [sa * st, ca * st, ct]]
        return b''.join(b''.join(f32(m[r][c] * o['object_scale']) for c in range(3)) + f32(off[r]) for r in range(3))
    for i in range(transforms + 8):
        a, t = (0.0, 0.0) if o['vertex_index'] == 0 else (0.02 * i, 0.01 * i)
        off = (0.0, 0.0, 0.0) if o['vertex_index'] == 0 else (0.01 * (i % 5), 0.008 * (i % 3), 0.0)
        for base, da in ((4, 0.0), (4 + 64, 0.003)):
            for index in (i, i + 0x800):
                xf.put((base + index) * 48, rows(a + da, t, [off[0] + da, off[1], off[2]]))
    add('raw', '0 0xa0', 'transforms', xf)
    mt = Buf(1580 * 4, rnd)
    for m in range(4):
        for k in range(8): mt.u(m * 1580 + 876 + 4 * k, rnd.getrandbits(32))
        mt.u(m * 1580 + 944, 7)
    mt.u(mat_a * 1580 + 944, o['colour_mode'])
    add('raw', '0 0xa00', 'materials', mt)
    ib = Buf(0x408)
    for c in range(256): ib.u(4 * c, rnd.choice((rnd.randrange(256), rnd.randrange(256), 0x100 + rnd.randrange(1000))))
    ib.u(0x400, 9)
    add('raw', '1 0x100', 'colourindex', ib)
    qb = Buf(16 * 256)
    for c in range(256): qb.u(16 * c + 12, rnd.getrandbits(32))
    add('raw', '1 0x60', 'colourtable', qb)
    wb = Buf(100 * 280)
    for i in range(280): wb.put(100 * i + 52, struct.pack('<HH', rnd.randrange(65536), struct.unpack('<H', struct.pack('<e', rnd.uniform(-0.25, 1.25)))[0]))
    add('raw', '0 0xaa0', 'wetness', wb)
    uvb = Buf(96 * 4, rnd, -2.0, 2.0)
    add('raw', '0 0x600', 'uvtransforms', uvb)
    add('raw', '2 0x00', 'uvconstants', Buf(0x100, rnd).f(0xb4, o['uv_row']).f(0xb8, 0.37).f(0xbc, -0.61))
    add('raw', '1 0xc0', 'motionscale', Buf(0x80, rnd).f(0x44, 0.5).f(0x48, 0.5))

    # --- cameras: world to view (columns, 0x40 bytes), last frame's the same way, then view to clip
    def columns(m): return b''.join(f32(m[r][c]) for c in range(4) for r in range(4))
    ident = [[1, 0, 0, 0], [0, 1, 0, 0], [0, 0, 1, 0], [0, 0, 0, 1]]
    def mul(a, b): return [[sum(a[r][k] * b[k][c] for k in range(4)) for c in range(4)] for r in range(4)]
    def rot(axis, ang):
        c, s = math.cos(ang), math.sin(ang); m = [row[:] for row in ident]; i, j = [(1, 2), (0, 2), (0, 1)][axis]
        m[i][i], m[i][j], m[j][i], m[j][j] = c, -s, s, c
        return m
    sc = o['object_scale']
    view = mul([[1, 0, 0, 0.03 * sc], [0, 1, 0, -0.02 * sc], [0, 0, 1, 2.5], [0, 0, 0, 1]], mul(rot(0, o['pitch']), rot(1, o['yaw'])))
    prev = mul([[1, 0, 0, 0.035 * sc], [0, 1, 0, -0.02 * sc], [0, 0, 1, 2.5], [0, 0, 0, 1]], mul(rot(0, o['pitch'] + 0.004), rot(1, o['yaw'])))
    add('raw', '1 0xe0', 'camera', Buf(0).put(0, columns(view) + columns(prev)))
    if o['ortho']:
        k = 1.0 / (1.15 * o['object_scale'])
        proj = [[k, 0, 0, 0], [0, k, 0, 0], [0, 0, -0.2, 1.0], [0, 0, 0, 1]]       # depth 1 - 0.2 z: nearer is greater
    else:
        near, f = 0.25, 1.9
        proj = [[f, 0, 0, 0], [0, f, 0, 0], [0, 0, 0, near], [0, 0, 1, 0]]          # reversed depth: near / z
    vpc = Buf(0x200, rnd).put(0x160, columns(proj)).put(0x1a0, columns(proj))
    add('raw', '1 0x120', 'viewconstants', vpc)

    for fn, data in files.items():
        with open(os.path.join(d, fn), 'wb') as f: f.write(data)
    with open(os.path.join(d, 'scene.txt'), 'w', newline='\n') as f: f.write('\n'.join(lines) + '\n')
    return d, len(ml), sum(len(p) for _, p in ml), sum(len(v) for v, _ in ml)

def shadow_scene(out, name, rnd, o):
    """The depth-only shadow programs (db875f50a166bd91 and relatives): table 1 +0x00 meshlets,
    +0x20 the object's four columns to the shadow camera's world, +0x40 the view constants
    (+0x160 four columns to clip); root 2 the vertex buffer (position stream only); root 3
    dword 0 the flags."""
    d = os.path.join(out, name); os.makedirs(d, exist_ok=True)
    P, N, T, UV, tris = torus(o['nu'], o['nv'])
    ml = meshlets(tris, rnd)
    lines = ['# shadow ' + ' '.join(f'{k}={v}' for k, v in sorted(o.items())), f'groups {len(ml) + o.get("extra_groups", 0)}']
    def save(fn, buf): open(os.path.join(d, fn), 'wb').write(bytes(buf.b))
    vb = Buf(0x80)
    sx, sy, sz = 2.0 / 0xffffff, 2.0 / 0xffffff, 2.0 / 0xffff
    pos = bytearray()
    for p in P:
        xi = min(0xffffff, int((p[0] + 1) / sx + 0.5)); yi = min(0xffffff, int((p[1] + 1) / sy + 0.5)); zi = min(0xffff, int((p[2] + 1) / sz + 0.5))
        pos += u32(xi << 8 | (yi & 0xff)) + u32(zi << 16 | yi >> 8)
    stride = o.get('stride', 8)
    if stride != 8:
        pos = b''.join(pos[i:i + 8] + bytes(rnd.randrange(256) for _ in range(stride - 8)) for i in range(0, len(pos), 8))
    at = vb.append(pos); vb.u(0x00, stride << 3 | at << 7)
    for k, v in enumerate((-1.0, -1.0, -1.0)): vb.f(0x60 + 4 * k, v)
    vb.u(0x6c, o['axis'])
    for k, v in enumerate((sx, sy, sz)): vb.f(0x70 + 4 * k, v)
    vb.room(len(vb.b) + 64); save('vb.bin', vb); lines.append(f'root {o["vb_root"]} vb.bin')
    count = len(ml)
    mb = Buf(12 + 16 * count); prims = bytearray(); lists = bytearray(); recs = []
    for verts, pr in ml:
        recs.append((len(verts), len(pr), len(prims) // 4, len(lists) // 2))
        for a, b, c in pr: prims += u32(a | b << 7 | c << 14)
        for v in verts: lists += struct.pack('<H', v)
    if o.get('bad_index'):
        v, p_, pat, _ = recs[1]; prims[pat * 4:pat * 4 + 4] = u32(0 | 1 << 7 | min(127, v) << 14)
    while len(lists) % 4: lists += b'\0\0'
    mb.u(0, count | 0x60000000).u(4, len(prims) // 4)
    for k, (v, p_, pat, lat) in enumerate(recs):
        mb.u(12 + 16 * k, (v - 1) | (p_ - 1) << 7 | (lat >> 16) << 14 | (pat >> 16) << 15).u(16 + 16 * k, (lat & 0xffff) | (pat & 0xffff) << 16)
    mb.b += prims + lists
    save('meshlets.bin', mb); lines.append(f'raw 1 {o["meshlets_at"]:#x} meshlets.bin')
    flags = 0
    if o.get('picked'):
        slot, first = 77, 48
        order = list(range(count)); rnd.shuffle(order)
        pick = Buf(); pick.b += bytes(2 * first) + b''.join(struct.pack('<H', m) for m in order) + bytes(64)
        save('picked.bin', pick); lines.append(f'heap {slot} picked.bin r16_uint')
        flags = 0x10000000 | slot | (first << 6)
    lines.append(f'const {o["flags_root"]} 0 {flags:#x}')
    def columns(m): return b''.join(f32(m[r][c]) for c in range(4) for r in range(4))
    ident = [[1, 0, 0, 0], [0, 1, 0, 0], [0, 0, 1, 0], [0, 0, 0, 1]]
    def mul(a, b): return [[sum(a[r][k] * b[k][c] for k in range(4)) for c in range(4)] for r in range(4)]
    def rot(axis, ang):
        c, s_ = math.cos(ang), math.sin(ang); m = [row[:] for row in ident]; i, j = [(1, 2), (0, 2), (0, 1)][axis]
        m[i][i], m[i][j], m[j][i], m[j][j] = c, -s_, s_, c
        return m
    sc = o['object_scale']
    world = mul([[sc, 0, 0, 0.03 * sc], [0, sc, 0, -0.02 * sc], [0, 0, sc, 2.5], [0, 0, 0, 1]], mul(rot(0, o['pitch']), rot(1, o['yaw'])))
    save('object.bin', Buf(0).put(0, columns(world) + bytes(64))); lines.append(f'raw 1 {o["object_at"]:#x} object.bin')
    k = 1.0 / (1.15 * sc)
    proj = [[k, 0, 0, 0], [0, k, 0, 0], [0, 0, -0.2, 1.0], [0, 0, 0, 1]] if o['ortho'] else [[1.9, 0, 0, 0], [0, 1.9, 0, 0], [0, 0, 0, 0.25], [0, 0, 1, 0]]
    save('viewconstants.bin', Buf(0x200, rnd).put(0x160, columns(proj))); lines.append(f'raw 1 {o["constants_at"]:#x} viewconstants.bin')
    with open(os.path.join(d, 'scene.txt'), 'w', newline='\n') as f: f.write('\n'.join(lines) + '\n')
    return d, len(ml), sum(len(p) for _, p in ml), sum(len(v) for v, _ in ml)

def shadow_main(out, seed, want):
    nv = 32; nu = max(8, want * 100 // (2 * nv))
    base = dict(nu=nu, nv=nv, axis=0, object_scale=1.0, pitch=0.5, yaw=0.3, ortho=1, vb_root=2, flags_root=3, meshlets_at=0x00, object_at=0x20, constants_at=0x40)
    if '--form2' in sys.argv: base.update(vb_root=3, flags_root=4, meshlets_at=0x40, object_at=0x80, constants_at=0xa0)
    variants = [('front', {}), ('side', dict(pitch=1.45, yaw=-1.1, axis=1, stride=12)), ('persp', dict(ortho=0, pitch=-0.7, yaw=2.2, axis=2, bad_index=1)),
                ('picked', dict(picked=1, pitch=-0.3, yaw=-2.0, extra_groups=0, stride=16)), ('more', dict(extra_groups=3, pitch=2.4, yaw=1.0)),
                ('small', dict(object_scale=0.02, pitch=0.9, yaw=0.1))]
    names = []
    for k, (name, change) in enumerate(variants):
        o = dict(base); o.update(change)
        d, m, p, v = shadow_scene(out, name, random.Random(seed * 1000 + 100 + k), o)
        names.append(d.replace('\\', '/'))
        sys.stderr.write(f'{name}: {m} meshlets, {p} triangles, {v} vertices\n')
    print(';'.join(names))

def main():
    out = sys.argv[1]
    if '--shadow' in sys.argv:
        arg = lambda k, dflt: int(sys.argv[sys.argv.index(k) + 1]) if k in sys.argv else dflt
        return shadow_main(out, arg('--seed', 1), arg('--meshlets', 400))
    arg = lambda k, dflt: int(sys.argv[sys.argv.index(k) + 1]) if k in sys.argv else dflt
    seed, want = arg('--seed', 1), arg('--meshlets', 400)
    nv = 32; nu = max(8, want * 100 // (2 * nv))
    base = dict(nu=nu, nv=nv, axis=0, uv_scale=8.0, colour1_bytes=1, normals='mixed', uv_floats=0, vertex_index=0, picked=0, remap=0,
                colour_mode=0, uv_row=-1.0, object_scale=1.0, pitch=0.5, yaw=0.3, ortho=1)
    variants = [
        ('front', {}),
        ('side', dict(pitch=1.45, yaw=-1.1, colour_mode=1, uv_row=1.0)),
        ('persp', dict(ortho=0, pitch=-0.7, yaw=2.2, colour_mode=2, uv_row=0.0, normals='angle')),
        ('axis1', dict(axis=1, colour_mode=3, uv_floats=15, normals='oct', colour1_bytes=0, yaw=1.2)),
        ('axis2', dict(axis=2, uv_floats=5, uv_row=3.0, pitch=2.4, bad_index=1)),
        ('bytes', dict(vertex_index=1, colour_mode=1, pitch=0.2, yaw=-0.4, extra_groups=3)),
        ('words', dict(vertex_index=2, remap=1, ortho=0, pitch=1.0, yaw=0.6, colour_mode=2)),
        ('picked', dict(picked=1, vertex_index=1, remap=1, uv_row=2.0, pitch=-0.3, yaw=-2.0)),
        ('small', dict(object_scale=0.02, ortho=1, pitch=0.9, yaw=0.1)),
        ('values', dict(all_values=1, nu=max(nu, 2048), colour_mode=2, uv_row=1.0, pitch=0.6, yaw=-0.2)),
    ]
    names = []
    for k, (name, change) in enumerate(variants):
        o = dict(base); o.update(change)
        d, m, p, v = scene(out, name, random.Random(seed * 1000 + k), o)
        names.append(d.replace('\\', '/'))
        sys.stderr.write(f'{name}: {m} meshlets, {p} triangles, {v} vertices\n')
    print(';'.join(names))

if __name__ == '__main__':
    main()
