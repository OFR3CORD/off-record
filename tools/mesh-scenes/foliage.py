"""Scenes for crates/larp-gpu/tests/mesh_replacement.rs: the inputs of the two prop foliage
programs, adc5c689b0552cc2 (rigid) and 89a622617919c92a (four bones), made up from the layout
the console code reads. Nothing here comes from the title's files.

  python -I foliage.py <out folder> rigid|skinned [--seed S]

writes one folder per scene and prints their names, `;`-joined, as LARP_MESH_SCENES takes them.
Between them the scenes take every branch the programs have: calm and storm, every wind volume
inside and outside in this frame's and in last frame's field, gusts and local volumes (none and
some, each scaling kind), joint chains of 0 to 8 levels, the fade with distance, draws held
still, hidden instances, packed groups, a meshlet list picked from the heap, every stream
format, and every value of the packed bytes and shorts ('values', 'bytes').

What the programs read (byte in the table; skinned in brackets where it is another):
  table 0: +0xa0 bones (48: three rows of four), +0x320 prop types (76), +0x380 the wind's globals
           (this frame's 680 bytes, then last frame's), +0x400 +0x7c0 gusts (60) of this and last
           frame, +0x640 +0x7f0 the fade's factor and +0x7f8 the slot of the meshlet lists,
           +0x6e0 +0x608 the times, +0x940 canopy tiles, +0xa60 local volumes (144; last frame's
           after this frame's), +0xac0 packed groups' end, +0xb20 draws (48); textures: +0xf00
           noise, +0xf60 +0x10e0 grid (this, last), +0xd80 its density, +0x1700 +0xfa0 near grid,
           +0x1360 +0xc20 middle grid, +0x14c0 +0x1600 fine grid, +0x1260 terrain height,
           +0x1320 gust displacement, +0x16a0 gust shape, +0x16e0 gust map
  table 1: +0x00 joints (80, the trunk last; the view ends with them), [+0x20 +0x30 first bones],
           +0x40 last frame's instances (64), +0x60 the prop, [+0x80 last frame's first bone an
           instance], +0x80 [0xa0] instances, +0xa0 [0xc0] meshlets, +0xc0 [0xe0] +0x44 motion scale
           and +0x54 the eye, [+0x100 first bone an instance], +0xe0 [0x120] instance words,
           +0x100 [0x140] hidden bits, +0x120 [0x160] the response curve (1D), +0x140 [0x180] view
           constants
  table 2: +0x00 the material's wind constants (+0x48, +0x50 to +0x7c)
  root 3:  the vertex buffer; root 4 dword 0: flags (29-31 meshlets a group, 28 a meshlet list, 27 its end)
"""
import math, os, random, struct, sys
sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from static_mesh import Buf, f32, u32, torus, meshlets, oct_encode

def f16(x): return struct.unpack('<H', struct.pack('<e', x))[0]
def halves(lo, hi): return f16(lo) | f16(hi) << 16
EDGE16 = [0, 1, -1, 2, -2, 127, 128, 254, 255, 256, 16383, 16384, -16384, 32766, 32767, -32766, -32767, -32768]
EDGE8 = [0, 1, 2, 127, 128, 253, 254, 255]

def patches(nu, nv, flip):
    """The torus in 4 x 4 quad patches: every meshlet 25 vertices and 32 triangles. With `flip`
    every second patch has its quads cut along the other diagonal."""
    out = []
    for pi in range(0, nu, 4):
        for pj in range(0, nv, 4):
            verts = [((pi + a) % nu) * nv + (pj + b) % nv for a in range(5) for b in range(5)]
            prims = []
            for a in range(4):
                for b in range(4):
                    p, q, r, s = a * 5 + b, (a + 1) * 5 + b, a * 5 + b + 1, (a + 1) * 5 + b + 1
                    prims += [(p, q, s), (p, s, r)] if flip and len(out) % 2 else [(p, q, r), (q, s, r)]
            out.append((verts, prims))
    return out

def texture(size, mips, fill):
    data = bytearray()
    w, h, d = size
    for m in range(mips):
        for z in range(d):
            for y in range(h):
                for x in range(w):
                    data += b''.join(f32(v) for v in fill(x / w, y / h, z / d, m))
        w, h, d = max(1, w // 2), max(1, h // 2), max(1, d // 2)
    return bytes(data)

def unit(v):
    l = math.sqrt(sum(x * x for x in v)) or 1.0
    return [x / l for x in v]

def scene(out, name, rnd, o, skinned):
    d = os.path.join(out, name); os.makedirs(d, exist_ok=True)
    P, N, T, UV, tris = torus(o['nu'], o['nv'])
    ml = patches(o['nu'], o['nv'], o['flip']) if o['pack'] else meshlets(tris, rnd)
    instances = o['instances']
    count = len(ml)
    pairs = count * instances
    groups = (pairs + (1 << o['pack']) - 1) >> o['pack'] if o['pack'] else pairs
    lines = ['# foliage ' + ' '.join(f'{k}={v}' for k, v in sorted(o.items())), f'groups {groups}']
    def save(fn, data): open(os.path.join(d, fn), 'wb').write(bytes(data))
    def add(kind, where, key, buf, extra=''):
        save(key + '.bin', buf.b if isinstance(buf, Buf) else buf)
        lines.append(f'{kind} {where} {key}.bin{extra}')
    def tex(where, key, dims, size, mips, fill):
        add('tex', where, key, texture(size, mips, fill), f' {dims}d rgba32_float {size[0]} {size[1]} {size[2]} {mips}')
    def heaptex(slot, key, size, mips, fill):
        save(key + '.bin', texture(size, mips, fill))
        lines.append(f'heaptex {slot} {key}.bin 2d rgba32_float {size[0]} {size[1]} {size[2]} {mips}')
    B = (lambda rigid, skin: f'1 {skin if skinned else rigid:#x}')
    joints = o['joints']

    # --- the vertex buffer: a header of stream words, then the streams
    nvert = len(P)
    vb = Buf(0x80)
    def stream(word_at, fmt, stride, data):
        at = vb.append(data)
        vb.u(word_at, fmt | stride << 3 | at << 7)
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
    # colour: red the vertex's joint (stretches of the mesh move together), green the leaf's seed,
    # blue its flutter
    def joint_of(i): return (i // 96) % joints
    if o['colour_bytes']:
        stream(0x04, 6, 4, b''.join(bytes((joint_of(i), i * 7 % 256, (i // 3) % 256, rnd.randrange(256))) for i in range(nvert)))
    else:
        stream(0x04, 0, 16, b''.join(f32(joint_of(i) / 255.0) + f32(rnd.random()) + f32(rnd.uniform(0, 1)) + f32(rnd.random()) for i in range(nvert)))
    # normal and tangent: 10 bits and an angle (top bit set), or two pairs of 8 and 7 bits
    nt = bytearray()
    for i in range(nvert):
        x, y = oct_encode(N[i])
        if (i % 3 if o['normals'] == 2 else o['normals']) == 0:
            w = 1 << 31 | min(1023, int((x + 1) * 511.5 + 0.5)) | min(1023, int((y + 1) * 511.5 + 0.5)) << 10 | rnd.randrange(1024) << 20
            w |= 0
        else:
            tx, ty = oct_encode(T[i])
            w = min(255, int((x + 1) * 127.5 + 0.5)) | min(255, int((y + 1) * 127.5 + 0.5)) << 8 | min(127, int((tx + 1) * 63.5 + 0.5)) << 16 | min(127, int((ty + 1) * 63.5 + 0.5)) << 23 | rnd.randrange(2) << 30
        nt += u32(w)
    stream(0x08, 0, 4, nt)
    if o['uv_floats']:
        stream(0x0c, 2, 8, b''.join(f32(UV[i][0] * 4) + f32(UV[i][1] * 4 - 1) for i in range(nvert)))
    else:
        def short(k):   # every value once 32,768 vertices are there; the edges first
            return EDGE16[k] if k < len(EDGE16) else (k * 40503 + 77) % 65536 - 32768
        stream(0x0c, 0, 4, b''.join(struct.pack('<hh', short(2 * i), short(2 * i + 1)) for i in range(nvert)))
    # the vertex's alpha: the top byte
    stream(0x30, 0, 4, b''.join(bytes((rnd.randrange(256), rnd.randrange(256), rnd.randrange(256), EDGE8[i] if i < 8 else i * 11 % 256)) for i in range(nvert)))
    if skinned:
        wts = bytearray()
        for i in range(nvert):
            k = i % 5
            w = [rnd.randrange(1, 256) for _ in range(4)]
            if k == 0: w = [255, 0, 0, 0]
            elif k == 1: w[2] = w[3] = 0
            elif k == 2: w[3] = 0
            elif k == 3: w[1] = 0            # the third and fourth are then not read
            if not o['loose_weights']:
                read = 1 if w[1] == 0 else 2 if w[2] == 0 else 3 if w[3] == 0 else 4
                total = sum(w[:read]); w[:read] = [max(1, v * 255 // total) for v in w[:read]]
                w[0] += 255 - sum(w[:read])
            wts += bytes(w)
        stream(0x18, 0, 4, wts)
        nbones = 24
        if o['bone_bytes']:
            stream(0x20, 5, 4, b''.join(bytes((i // 128 + 5 * k_) % nbones for k_ in range(4)) for i in range(nvert)))
        else:
            stream(0x20, 0, 16, b''.join(u32((i // 128 + 5 * k_) % nbones | rnd.randrange(16) << 12) for i in range(nvert) for k_ in range(4)))
    vb.room(len(vb.b) + 64)
    save('vb.bin', vb.b); lines.append('root 3 vb.bin')

    # --- meshlets
    mb = Buf(12 + 16 * count); prims = bytearray(); lists = bytearray(); recs = []
    for verts, pr in ml:
        recs.append((len(verts), len(pr), len(prims) // 4, len(lists) // 2))
        for a, b, c in pr: prims += u32(a | b << 7 | c << 14)
        for v in verts: lists += struct.pack('<H', v)
    if o['bad_index']:
        v, p_, pat, _ = recs[1]; prims[pat * 4:pat * 4 + 4] = u32(0 | 1 << 7 | 127 << 14)
        prims[pat * 4 + 4:pat * 4 + 8] = u32(2 | 2 << 7 | 3 << 14)      # and one without area
    while len(lists) % 4: lists += b'\0\0'
    mb.u(0, count | 0x60000000).u(4, len(prims) // 4)
    for k, (v, p_, pat, lat) in enumerate(recs):
        mb.u(12 + 16 * k, (v - 1) | (p_ - 1) << 7 | (lat >> 16) << 14 | (pat >> 16) << 15).u(16 + 16 * k, (lat & 0xffff) | (pat & 0xffff) << 16)
    mb.b += prims + lists
    add('raw', B(0xa0, 0xc0), 'meshlets', mb)
    flags = o['pack'] << 29
    base = 3
    if o['pack'] or o['list'] == 2:
        flags |= 1 << 27 | 5
        add('raw', '0 0xac0', 'packend', Buf(0x40, rnd).u(20, pairs << 15 | (base if o['list'] else rnd.randrange(1 << 15))))
    if o['list'] and not skinned:
        # the meshlets by a list of the heap: instance and meshlet, every pair once, turned round;
        # some entries negative (then the plain order)
        flags |= 1 << 28
        first = base << 4 if flags >> 27 & 1 else 64
        entries = Buf(4 * first)
        for k in range(pairs):
            j = pairs - 1 - k
            entries.append(u32((j // count) << 16 | j % count) if k % 7 or o['pack'] else u32(0xffffffff))
        save('list.bin', entries.b); lines.append('heap 120 list.bin r32_float')
        if not flags >> 27 & 1: flags |= (first << 6 >> 0 & 0x7fffc00) | 120
    lines.append(f'const 4 0 {flags:#x}')
    lines.append('user 10 16384')        # the plain form reads table 2 through its list

    # --- the prop, its type, the bones
    draw, tree_type = 3, 2
    add('raw', '1 0x60', 'prop', Buf(0x80, rnd).f(0x00, o['held']).u(0x14, draw).u(0x24, o['by_instance']).u(0x28, o['fixed_seed']).u(0x2c, 0x1234567))
    add('raw', '0 0xb20', 'draws', Buf(48 * 8, rnd).u(draw * 48 + 36, tree_type | 0x5a5a0000))
    tb = Buf(76 * 4, rnd)
    tb.f(tree_type * 76 + 52, o['fade_from']).f(tree_type * 76 + 60, 0.35).u(tree_type * 76 + 72, 0x40 | o['type_still'])
    add('raw', '0 0x320', 'types', tb)
    add('raw', '0 0x640', 'global', Buf(0x800, rnd).f(0x7f0, 1.5).u(0x7f8, 120 | 0xa8000000))
    add('raw', '0 0x6e0', 'time', Buf(0x700, rnd).f(0x608, o['time']).f(0x60c, o['time'] - o['step']))
    if skinned:
        add('raw', '1 0x20', 'firstbone', Buf(0x80, rnd).u(0x30, 4).u(0x34, 52))
        bones = Buf(48 * 192)
        for i in range(192):
            a, t = 0.012 * (i % 24) + 0.002 * (i // 48), 0.008 * (i % 7)
            ca, sa, ct, st = math.cos(a), math.sin(a), math.cos(t), math.sin(t)
            m = [[ca, -sa, 0], [sa * ct, ca * ct, -st], [sa * st, ca * st, ct]]
            off = (0.01 * (i % 5), 0.008 * (i % 3), 0.004 * (i % 4))
            bones.put(i * 48, b''.join(b''.join(f32(m[r][c]) for c in range(3)) + f32(off[r]) for r in range(3)))
        add('raw', '0 0xa0', 'bones', bones)

    # --- instances: three axes and a translation in tiles of 32 m; the camera's tile
    cam_tile, cam_in = (1, -3), (8.5, 23.0, 2.0)
    centre = (cam_tile[0] * 32 + cam_in[0], cam_tile[1] * 32 + cam_in[1], cam_in[2])
    ib, pb_ = Buf(64 * instances), Buf(64 * instances)
    words = Buf(4 * instances + 16); fb = Buf(4 * 64, None); fp = Buf(4 * 64, None); hid = Buf(64)
    across = max(2, math.ceil(math.sqrt(instances)))
    for i in range(instances):
        gx = (i % across) / (across - 1) * 2 - 1; gy = (i // across) / (across - 1) * 2 - 1
        yaw, s = 0.4 * i, o['size'] * (1.0 + 0.1 * (i % 4))
        number = i + 32 * (i % 2) if instances <= 32 else i       # numbers above 31 too (the hidden bits' second word)
        for buf, moved in ((ib, 0.0), (pb_, o['moved'] if i % 2 else 0.0)):
            y = yaw - moved
            ax = [[math.cos(y) * s, math.sin(y) * s, 0.0], [-math.sin(y) * s, math.cos(y) * s, 0.0], [(0.05 + moved) * s, -0.03 * s, s]]
            if o['flat_axis'] and i == 1: ax[1] = [0.0, 0.0, 0.0]      # an axis of length 0
            tr = (centre[0] + gx * o['spread'] - moved, centre[1] + gy * o['spread'], centre[2] + 0.1 * (i % 4))
            buf.room((number + 1) * 64)
            buf.put(number * 64, b''.join(b''.join(f32(v) for v in ax[r]) + f32(tr[r]) for r in range(3)))
            still = 0 if o['still_byte'] == 0 else (0 if i % 2 else i * 5 % 256)
            buf.u(number * 64 + 52, i % 256 | (255 - i % 256) << 8 | (EDGE8[i % 8]) << 16 | (i * 37 % 256) << 24)
            buf.u(number * 64 + 60, rnd.randrange(1 << 16) | still << 16 | (50 + 40 * i) % 256 << 24)
        words.u(4 * i, number | (EDGE8[i] if i < 8 and instances <= 32 else i % 256) << 16 | rnd.randrange(256) << 24)
        fb.u(4 * number, 0xffffffff if i % 2 else 8 + 4 * (i % 8))
        fp.u(4 * number, 0xffffffff if i % 3 == 0 else 56 + 4 * (i % 8))
        if o['hidden'] and i == instances - 1:
            hid.u((number >> 5) * 4, 1 << (number & 31))
    add('raw', B(0x80, 0xa0), 'instances', ib)
    add('raw', '1 0x40', 'lastinstances', pb_)
    add('raw', B(0xe0, 0x120), 'instancewords', words)
    add('raw', B(0x100, 0x140), 'hidden', hid)
    if skinned:
        add('raw', '1 0x100', 'instancebones', fb)
        add('raw', '1 0x80', 'lastinstancebones', fp)
    add('raw', B(0xc0, 0xe0), 'eye', Buf(0x120, rnd).f(0x44, 1.0).f(0x48, 1.0).f(0x54, 0.3).f(0x58, -0.4).f(0x5c, o['eye_z']))

    # --- the view constants
    ident = [[1, 0, 0, 0], [0, 1, 0, 0], [0, 0, 1, 0], [0, 0, 0, 1]]
    def mul(a, b): return [[sum(a[r][k] * b[k][c] for k in range(4)) for c in range(4)] for r in range(4)]
    def rot(axis, ang):
        c, s_ = math.cos(ang), math.sin(ang); m = [row[:] for row in ident]; i, j = [(1, 2), (0, 2), (0, 1)][axis]
        m[i][i], m[i][j], m[j][i], m[j][j] = c, -s_, s_, c
        return m
    def columns(m): return b''.join(f32(m[r][c]) for c in range(4) for r in range(4))
    turn = mul(rot(0, o['pitch']), rot(2, o['yaw']))
    # a perspective camera `far` from the middle, whose picture the props fill; near plane 0.1
    far = o['far'] * (o['spread'] + 1.2 * o['size'])
    k = o['far'] * 0.95
    view = mul([[1, 0, 0, 0], [0, 1, 0, 0], [0, 0, 1, far], [0, 0, 0, 1]], turn)
    proj = [[k, 0, 0, 0], [0, k, 0, 0], [0, 0, 0, 0.1], [0, 0, 1, 0]]
    vc = Buf(0x200, rnd)
    vc.put(0x00, columns(view))
    vc.f(0xc0, 0.1).f(0xc4, -0.2).f(0xc8, 0.05)
    vc.f(0xd0, cam_in[0]).f(0xd4, cam_in[1]).f(0xd8, cam_in[2]).u(0xdc, (cam_tile[0] & 0xffff) | (cam_tile[1] & 0xffff) << 16)
    vc.put(0x160, columns(mul(proj, view)))
    vc.put(0x1a0, columns(mul(proj, mul(view, rot(2, 0.01 * o['moved'])))))
    add('raw', B(0x140, 0x180), 'viewconstants', vc)
    mat = Buf(0x80, rnd).f(0x48, o['strength'])
    for k_, v in enumerate((0.2, 6.0, 20.0, 60.0, 0.3, 2.0, 0.3, 2.0, 0.2, 1.5, 0.5)): mat.f(0x50 + 4 * k_, v * (1.0 if k_ < 4 else o['flutter']))
    add('raw', '2 0x00', 'material', mat)

    # --- joints: 80 bytes each, the trunk last; the view ends with them
    jb = Buf(80 * (joints + 1))
    for j in range(joints + 1):
        levels = 0 if j == joints else o['levels'](j)
        axis = unit([rnd.uniform(-1, 1), rnd.uniform(-1, 1), rnd.uniform(0.2, 1)])
        side = unit([axis[1], -axis[0], 0.0])
        jb.u(j * 80, levels | rnd.randrange(8) << 8 | f16(rnd.uniform(0.4, 3.0)) << 16)
        jb.put(j * 80 + 4, bytes(rnd.randrange(joints) for _ in range(8)))
        jb.u(j * 80 + 12, halves(rnd.uniform(0.2, 1.0), rnd.uniform(0.0, 1.0)))
        jb.u(j * 80 + 16, halves(rnd.uniform(0.0, 0.3), rnd.uniform(0.5, 2.0)))
        jb.u(j * 80 + 20, halves(rnd.uniform(5, 40), rnd.uniform(40, 90)))
        jb.u(j * 80 + 24, halves(rnd.uniform(0.0, 0.3), rnd.uniform(0.6, 1.2)))
        jb.f(j * 80 + 28, rnd.uniform(0.0, 0.6))
        jb.put(j * 80 + 32, b''.join(f32(v) for v in axis) + b''.join(f32(v) for v in side))
        jb.put(j * 80 + 56, b''.join(f32(rnd.uniform(-0.5, 0.5)) for _ in range(3)) + b''.join(f32(rnd.uniform(-0.8, 0.8)) for _ in range(3)))
    jb.u(joints * 80, 0 | 3 << 8 | f16(o['height']) << 16)
    jb.u(joints * 80 + 16, halves(0.02, 1.4))      # the trunk answers to any wind
    if o['zero_joint']:
        jb.u(2 * 80 + 16, halves(0.5, 0.5))     # the two speeds alike: 1 / 0
        jb.u(3 * 80, (jb.b[3 * 80] | 5 << 8))    # length 0
    add('rawn', '1 0x00', 'joints', jb)

    # --- the wind: this frame's globals, then last frame's (a little other)
    wz = 0.0 if o['calm'] else 1.0
    wg = Buf(2 * 680)
    for frame in range(2):
        g = 1.0 - 0.1 * frame
        class W:
            def f(self, at, v): wg.f(frame * 680 + at, v); return self
            def u(self, at, v): wg.u(frame * 680 + at, v); return self
        w = W()
        w.u(0x00, o['volumes']).f(0x5c, 0.8).f(0x60, 0.4).u(0x8c, (o['near'] ^ (frame & o['turn'])) << 2 | o['dense'] << 1 | 1)
        for k_, v in enumerate((0.6 * wz * g, -0.3 * wz, 0.1 * wz, 0.5)): w.f(0xa0 + 4 * k_, v)
        w.f(0xb0, 0.2).f(0xb4, 1.1).f(0xb8, -2.0).f(0xbc, -2.0).f(0xc0, 0.25).f(0xc4, 0.15)
        w.f(0xc8, -3.0).f(0xcc, -3.0).f(0xd0, 0.17)
        for k_, v in enumerate((0.9, 0.7, 0.4)): w.f(0xd4 + 4 * k_, v * wz * g)
        w.f(0xe0, 0.3).f(0xe4, 1.5).f(0xe8, 0.8).f(0xec, -2.5).f(0xf0, -2.5).f(0xf4, -0.4)
        w.f(0x100, 0.5).f(0x104, 0.2).f(0x108, 0.2).f(0x10c, 0.7).f(0x110, 0.9).f(0x114, 3.0)
        w.f(0x118, o['gust_scale'] * g).u(0x11c, o['gusts']).f(0x120, 0.6).f(0x124, 0.9)
        def box(at, lo, hi):      # origin, per-axis scale at +0x24, factor at +0x34: lo..hi to 0..1
            for k_ in range(3): w.f(at + 4 * k_, lo[k_] * r).f(at + 0x24 + 4 * k_, 0.5 / ((hi[k_] - lo[k_]) * r))
            w.f(at + 0x34, 2.0)
        r = o['reach']
        box(0x128, (-2.0, -2.0, -1.5), (0.4, 2.0, 2.5))        # the grid: instances with x > 0.4 lie outside
        box(0x188, (-2.2, -0.2, -1.0), (2.2, 2.2, 2.5))        # the middle grid: y < -0.2 lies outside
        box(0x1e8, (-0.3, -2.0, -1.5), (2.0, 2.0, 2.5))        # the near grid
        box(0x248, (-2.5, -2.5, -2.0), (2.5, 2.5, 3.0))        # the fine grid
        w.f(0x174, 2.5)
    add('raw', '0 0x380', 'windglobals', wg)
    def vol(lo_w):          # wind in xyz; w: 0 in the low half of x (no density there), else up to 1
        def fill(x, y, z, m):
            return (rnd.uniform(-1, 1) * wz, rnd.uniform(-1, 1) * wz, rnd.uniform(-0.4, 0.4) * wz, 0.0 if x < lo_w else rnd.uniform(0.2, 1.0))
        return fill
    for where, key, lo in (('0xf60', 'grid', 0.0), ('0x10e0', 'lastgrid', 0.0), ('0x1700', 'neargrid', 0.5), ('0xfa0', 'lastneargrid', 0.5),
                           ('0x1360', 'middlegrid', 0.0), ('0xc20', 'lastmiddlegrid', 0.0), ('0x14c0', 'finegrid', 0.0), ('0x1600', 'lastfinegrid', 0.0)):
        tex(f'0 {where}', key, 3, (8, 8, 8), 1, vol(lo))
    tex('0 0xd80', 'density', 3, (8, 8, 8), 1, lambda x, y, z, m: (0.0 if y < 0.5 else rnd.choice((rnd.uniform(0.1, 0.9), 1.0)), 0.0, 0.0, 0.0))
    tex('0 0x16e0', 'gustmap', 2, (16, 16, 1), 1, lambda x, y, z, m: (rnd.random() * wz, rnd.random() * wz, rnd.random() * wz, 1.0))
    tex('0 0x1320', 'gustmove', 2, (16, 16, 1), 1, lambda x, y, z, m: (0.0, 0.0, 0.0, 0.0) if x < 0.25 else (rnd.random(), rnd.random(), rnd.random(), 1.0))
    tex('0 0x16a0', 'gustshape', 2, (16, 16, 1), 1, lambda x, y, z, m: (rnd.random(), rnd.random(), rnd.random(), 1.0))
    tex('0 0x1260', 'heightmap', 2, (16, 16, 1), 1, lambda x, y, z, m: (rnd.uniform(0.0, 1.0), 0.0, 0.0, 0.0))
    tex('0 0xf00', 'noise', 2, (16, 16, 1), 1, lambda x, y, z, m: (rnd.random(), rnd.random(), rnd.random(), 0.0))
    # the response curve (x), the flutter (y) and the distance fade (z: 1 at the far end, so those stand still)
    tex(B(0x120, 0x160), 'curve', 1, (16, 1, 1), 1, lambda x, y, z, m: (rnd.uniform(0.2, 1.0), rnd.uniform(0.1, 1.0), 1.0 if x < 0.3 else rnd.uniform(0.0, 0.8), 0.0))
    for where, key in (('0 0x400', 'gusts'), ('0 0x7c0', 'lastgusts')):
        gb = Buf(60 * max(1, o['gusts']), rnd)
        for g in range(o['gusts']):
            gb.f(g * 60, rnd.uniform(-1, 1)).f(g * 60 + 4, rnd.uniform(-1, 1)).f(g * 60 + 8, 0.0)
            gb.f(g * 60 + 52, 0.3).f(g * 60 + 56, 1.0 + 0.5 * g)
        add('raw', where, key, gb)
    pb = Buf(144 * max(1, 2 * o['volumes']), rnd)
    for p_ in range(2 * o['volumes']):
        pb.f(p_ * 144, -2.0 * r).f(p_ * 144 + 4, -2.0 * r).f(p_ * 144 + 8, -0.5 * r).f(p_ * 144 + 24, 0.25 / r).f(p_ * 144 + 28, 0.25 / r)
        pb.f(p_ * 144 + 0x80, 0.5 + 0.25 * (p_ % 3)).f(p_ * 144 + 0x84, 0.8).u(p_ * 144 + 0x88, (p_ + o['volume_kind']) % 3).u(p_ * 144 + 0x8c, (110 + p_) | 0x18000000)
        pb.f(p_ * 144 + 52, 1.5).f(p_ * 144 + 56, 0.2).f(p_ * 144 + 60, 0.7).f(p_ * 144 + 48, 0.4)
        heaptex(110 + p_, f'volume{p_}', (8, 8, 1), 4, lambda x, y, z, m: (rnd.random(), rnd.random(), rnd.random(), 1.0))
    add('raw', '0 0xa60', 'volumes', pb)
    # canopy tiles: 2 x 2 of 512 m from the origin; the instances lie across the first two
    tiles = Buf(8 + 16)
    tiles.f(0, o['tiles_from']).f(4, -300.0)
    for k_ in range(4):
        tiles.u(8 + 4 * k_, (100 + k_) | 0xa8000000)
        heaptex(100 + k_, f'tile{k_}', (8, 8, 1), 1, lambda x, y, z, m: (0.0, 0.0 if x < 0.4 else rnd.random(), 0.0, 0.0))
    add('raw', '0 0x940', 'tiles', tiles)
    for i, (f, a) in enumerate(((0x15, 3), (0x15, 3), (0x15, 1), (0x15, 1))):
        lines.append(f'sampler {64 + i} {f:#x} {a} {a} {a}')
    with open(os.path.join(d, 'scene.txt'), 'w', newline='\n') as fh: fh.write('\n'.join(lines) + '\n')
    return d, len(ml), groups

def main():
    out, form = sys.argv[1], sys.argv[2]
    assert form in ('rigid', 'skinned')
    seed = int(sys.argv[sys.argv.index('--seed') + 1]) if '--seed' in sys.argv else 1
    base = dict(nu=64, nv=32, instances=4, joints=12, axis=0, uv_scale=8.0, colour_bytes=1, uv_floats=0, bone_bytes=1, pack=0, flip=0, list=0,
                held=0.0, by_instance=0, fixed_seed=0, still_byte=0, type_still=0, fade_from=0.6, time=37.25, step=1 / 60, hidden=0, eye_z=1.0,
                size=0.55, spread=0.8, reach=1.0, pitch=0.9, yaw=0.3, far=3.0, strength=0.7, near=0, turn=0, dense=1, gusts=3, volumes=2, volume_kind=0,
                gust_scale=1.0, flutter=1.0, calm=0, height=0.6, tiles_from=-511.5, normals=2, moved=0.02, bad_index=0, loose_weights=0, flat_axis=0,
                zero_joint=0, levels=lambda j: j % 4)
    variants = [
        ('still', dict(held=0.5, hidden=1, axis=2, pitch=0.6, yaw=2.6)),
        ('values', dict(nu=256, nv=128, instances=1, held=0.5, spread=0.0, size=1.0, pitch=0.3, yaw=0.4, far=2.0)),
        ('bytes', dict(nu=16, nv=8, instances=256, held=0.5, spread=2.0, size=0.12, pitch=0.2, far=4.0)),
        ('base', {}),
        ('near', dict(near=1, turn=1, pitch=0.4, yaw=-1.0, volume_kind=1)),
        ('thin', dict(strength=0.0, pitch=1.3, yaw=2.0, volume_kind=2, fade_from=0.0)),
        ('nogust', dict(gusts=0, volumes=0, dense=0, pitch=-0.5, yaw=0.7, fade_from=0.0, moved=0.0)),
        ('calm', dict(calm=1, gusts=2, volumes=1, flat_axis=1, zero_joint=1, pitch=0.2, yaw=1.9)),
        ('storm', dict(gust_scale=25.0, near=1, turn=1, pitch=0.7, yaw=-2.3, levels=lambda j: j % 3)),
        ('pack2', dict(pack=2, pitch=1.0, yaw=0.9)),
        ('pack1', dict(pack=1, near=1, pitch=0.3, yaw=-0.2)),
        ('packflip', dict(pack=1, flip=1, held=0.5, pitch=0.3, yaw=-0.2)),
        ('formats', dict(bone_bytes=0, colour_bytes=0, uv_floats=1, axis=1, by_instance=5, pitch=1.1, yaw=-1.6, normals=0)),
        ('seeded', dict(fixed_seed=1, fade_from=0.9, tiles_from=600.0, eye_z=0.2, pitch=-0.9, yaw=0.1)),
        ('held1', dict(fixed_seed=1, held=0.0, type_still=1, bad_index=1, pitch=0.5, yaw=-0.6, normals=1)),
        ('deep', dict(levels=lambda j: 4 + j % 5, by_instance=7, still_byte=1, fade_from=0.5, eye_z=3.0, pitch=0.8, yaw=1.2, hidden=1)),
        ('list1', dict(list=1, gusts=1, volumes=3, volume_kind=1, pitch=1.2, yaw=-2.8, time=1234.5)),
        ('list2', dict(list=2, pitch=0.1, yaw=-1.8)),
        ('packheld', dict(pack=2, held=0.5, pitch=0.6, yaw=0.8)),
        # as large as in the title: props of 4 m, 12 m away, winds and flutter of a plain day
        ('game', dict(size=4.0, spread=5.0, reach=6.0, far=1.3, pitch=1.45, yaw=0.5, fade_from=30.0, time=5321.7, flutter=0.5)),
    ]
    if '--all-jointed' in sys.argv:
        # no joint without a joint below it: Windows' software device (LARP_MESH_WARP) loses the
        # translation's groups where some vertices of a group skip the loop over the chain
        for _, change in [('', base)] + variants:
            if 'levels' in change:
                change['levels'] = (lambda f: lambda j: f(j) + 1 if f(j) < 8 else 8)(change['levels'])
    if form == 'rigid':
        # the rigid program takes the end of the packed groups from the meshlet list's word only
        for _, change in variants:
            if 'pack' in change:
                change['list'] = 2
    else:
        variants = [v for v in variants if not v[0].startswith('list')] + [('loose', dict(loose_weights=1, held=0.5, pitch=0.7, yaw=1.4))]
    names = []
    for k, (name, change) in enumerate(variants):
        o = dict(base); o.update(change)
        d, m, g = scene(out, name, random.Random(seed * 1000 + 700 + k), o, form == 'skinned')
        names.append(d.replace('\\', '/'))
        sys.stderr.write(f'{name}: {m} meshlets, {g} groups\n')
    print(';'.join(names))

if __name__ == '__main__':
    main()
