"""measure.py: what an RDNA 2 card gives for a lane that is off (EXEC clear), asked with the instructions themselves.

An AMD card with an OpenCL driver (written for the graphics part of a Ryzen processor, gfx1036, on Windows) runs one group of 64
work items, with the instruction as inline machine text and EXEC narrowed by hand around it. Each lane holds 0x100 | its number; a
lane that does not run the instruction keeps 0xdead0000. For every lane that runs and whose source lane is off the answer is
sorted: 0, the source's register, no write (the reader's old value), or something else. Lanes whose source is on must give its
number: the control of the lane patterns.

  python measure.py       waves as the driver takes them (32)
  python measure.py 64    waves of 64: GPU_ENABLE_WAVE32_MODE=0 for this process alone, and the compiler's -mwavefrontsize64
The width that ran is printed. rdna2-wave32.txt and rdna2-wave64.txt are its output; emit/lower.rs (exec_lane, named_lane, Off) and
emit/absent_lane_tests.rs follow them. A card of the console's generation, not the console.
"""
import collections, ctypes as C, os, sys
WIDE = '64' in sys.argv[1:]
if WIDE:
    os.environ['GPU_ENABLE_WAVE32_MODE'] = '0'
    C.CDLL('msvcrt')._putenv(b'GPU_ENABLE_WAVE32_MODE=0')
KEPT = 0xDEAD0000
ADD = 0x10000   # %5: the second operand of the additions
quad, pair = lambda l: l & ~3 | 3 - (l & 3), lambda l: l ^ 1
# (a shift names no lane past its row of 16)
left = lambda n: lambda l: l + n if (l & 15) + n < 16 else None
right = lambda n: lambda l: l - n if (l & 15) >= n else None
MOV, SUM, ALL = 'v_mov_b32_dpp %0, %3 ', 'v_add_nc_u32_dpp %0, %3, %5 ', ' row_mask:0xf bank_mask:0xf'
Q = 'quad_perm:[3,2,1,0]' + ALL
# name: (instruction; %0 result, %3 the lane's number, %4 the permute's address, %5 ADD), the lane that lane l names (None: none)
OPS = {
    'ds_swizzle xor 1': ('ds_swizzle_b32 %0, %3 offset:0x041f', pair),
    'ds_swizzle xor 16': ('ds_swizzle_b32 %0, %3 offset:0x401f', lambda l: l ^ 16),
    'ds_swizzle quad 3,2,1,0': ('ds_swizzle_b32 %0, %3 offset:0x801b', quad),
    'ds_bpermute': ('ds_bpermute_b32 %0, %4, %3', lambda l: l & ~31 | (7 * l + 3) & 31),
    'dpp quad': (MOV + Q, quad),
    'dpp quad, bound_ctrl': (MOV + Q + ' bound_ctrl:0', quad),       # (LLVM's name of the set bit)
    'dpp quad, fi': (MOV + Q + ' fi:1', quad),
    'dpp quad, bound_ctrl, fi': (MOV + Q + ' bound_ctrl:0 fi:1', quad),
    'dpp quad, add': (SUM + Q, quad),
    'dpp quad, add, bound_ctrl': (SUM + Q + ' bound_ctrl:0', quad),
    'dpp row_shl:3': (MOV + 'row_shl:3' + ALL, left(3)),
    'dpp row_shl:3, bound_ctrl': (MOV + 'row_shl:3' + ALL + ' bound_ctrl:0', left(3)),
    'dpp row_shl:3, fi': (MOV + 'row_shl:3' + ALL + ' fi:1', left(3)),
    'dpp row_shr:3': (MOV + 'row_shr:3' + ALL, right(3)),
    'dpp row_shr:3, add, bound_ctrl': (SUM + 'row_shr:3' + ALL + ' bound_ctrl:0', right(3)),
    'dpp row_ror:3': (MOV + 'row_ror:3' + ALL, lambda l: l & ~15 | (l - 3) & 15),
    'dpp row_mirror': (MOV + 'row_mirror' + ALL, lambda l: l ^ 15),
    'dpp row_half_mirror': (MOV + 'row_half_mirror' + ALL, lambda l: l ^ 7),
    'dpp row_share:3': (MOV + 'row_share:3' + ALL, lambda l: l & ~15 | 3),
    'dpp row_xmask:5': (MOV + 'row_xmask:5' + ALL, lambda l: l ^ 5),
    'dpp8': (MOV + 'dpp8:[1,0,3,2,5,4,7,6]', pair),
    'dpp8, fi': (MOV + 'dpp8:[1,0,3,2,5,4,7,6] fi:1', pair),
    'dpp8, add': (SUM + 'dpp8:[1,0,3,2,5,4,7,6]', pair),
    'v_permlane16': ('v_permlane16_b32 %0, %3, 0, 0', lambda l: l & ~15),
    'v_permlane16, op_sel 1,0': ('v_permlane16_b32 %0, %3, 0, 0 op_sel:[1,0]', lambda l: l & ~15),
    'v_permlane16, op_sel 0,1': ('v_permlane16_b32 %0, %3, 0, 0 op_sel:[0,1]', lambda l: l & ~15),
    'v_permlane16, op_sel 1,1': ('v_permlane16_b32 %0, %3, 0, 0 op_sel:[1,1]', lambda l: l & ~15),
    'v_permlanex16': ('v_permlanex16_b32 %0, %3, 0, 0', lambda l: (l & ~15) ^ 16),
    'v_permlanex16, op_sel 0,1': ('v_permlanex16_b32 %0, %3, 0, 0 op_sel:[0,1]', lambda l: (l & ~15) ^ 16),
}
MASKS = [2**64 - 1, 0x5555555555555555, 0x7777777777777777, 0x0000FFFF0000FFFF, 0xFFFF0000FFFF0000, 0x123456789ABCDEF0,
         0xF0F03C960FF7BEEF, 0xFFFFFFFE00000001]
SOURCE = '''
__attribute__((reqd_work_group_size(64, 1, 1)))
kernel void ask(global uint *out, ulong mask) {
  uint lane, id = get_local_id(0);
  __asm__ volatile("v_mbcnt_lo_u32_b32 %%0, -1, 0\\n v_mbcnt_hi_u32_b32 %%0, -1, %%0" : "=&v"(lane));
  uint x = 0x100u | lane, at = ((7u * lane + 3u) & 31u) << 2, r = 0xdead0000u, add = 0x10000u;
  ulong was;
  __asm__ volatile("s_mov_b64 %%1, exec\\n s_and_b64 exec, exec, %%2\\n %s\\n s_waitcnt 0\\n s_mov_b64 exec, %%1"
                   : "+&v"(r), "=&s"(was) : "s"(mask), "v"(x), "v"(at), "v"(add) : "scc");
  out[2 * id] = lane;
  out[2 * id + 1] = r;
}
'''
cl = C.WinDLL(r'C:\Windows\System32\OpenCL.dll')
P, U = C.c_void_p, C.c_uint
for f in ('clCreateContext', 'clCreateCommandQueue', 'clCreateProgramWithSource', 'clCreateKernel', 'clCreateBuffer'):
    getattr(cl, f).restype = P


def ok(e, what):
    if e: sys.exit(f'{what}: OpenCL error {e}')


def info(call, *h, key):
    n = C.c_size_t()
    if call(*h, U(key), C.c_size_t(0), None, C.byref(n)) or not n.value: return ''
    b = C.create_string_buffer(n.value); call(*h, U(key), n, b, None)
    return b.value.decode(errors='replace').strip()


def device():
    n = U(); ok(cl.clGetPlatformIDs(0, None, C.byref(n)), 'platforms'); ps = (P * n.value)(); cl.clGetPlatformIDs(n, ps, None)
    for p in ps:
        if 'AMD' not in info(cl.clGetPlatformInfo, P(p), key=0x0903) and 'Advanced Micro' not in info(cl.clGetPlatformInfo, P(p), key=0x0903): continue
        d = P()
        if cl.clGetDeviceIDs(P(p), C.c_ulonglong(4), U(1), C.byref(d), None) == 0: return d
    sys.exit('no AMD device with OpenCL')


def main():
    d = device(); e = C.c_int()
    print('device', info(cl.clGetDeviceInfo, d, key=0x102B), '|', info(cl.clGetDeviceInfo, d, key=0x4038), '| driver', info(cl.clGetDeviceInfo, d, key=0x102D))
    ctx = P(cl.clCreateContext(None, U(1), C.byref(d), None, None, C.byref(e))); ok(e.value, 'context')
    q = P(cl.clCreateCommandQueue(ctx, d, C.c_ulonglong(0), C.byref(e))); ok(e.value, 'queue')
    buf = P(cl.clCreateBuffer(ctx, C.c_ulonglong(1), C.c_size_t(512), None, C.byref(e))); ok(e.value, 'buffer')
    bad = 0
    for name, (text, source) in OPS.items():
        s = C.c_char_p((SOURCE % text).encode())
        prog = P(cl.clCreateProgramWithSource(ctx, U(1), C.byref(s), None, C.byref(e))); ok(e.value, 'program')
        if (not WIDE or cl.clBuildProgram(prog, U(1), C.byref(d), b'-mwavefrontsize64', None, None)) and cl.clBuildProgram(prog, U(1), C.byref(d), b'', None, None):
            print(f'{name}: not taken by the driver:', info(cl.clGetProgramBuildInfo, prog, d, key=0x1183)[:300]); bad += 1; continue
        k = P(cl.clCreateKernel(prog, b'ask', C.byref(e))); ok(e.value, 'kernel')
        off, none, on_wrong, width, more = collections.Counter(), collections.Counter(), 0, set(), ADD if text.startswith(SUM) else 0
        kind = lambda r, f: 'no write (old value)' if r == KEPT else 'source 0' if r == more else "the source's register" if f is not None and r == more + (0x100 | f) else hex(r)
        for mask in MASKS:
            ok(cl.clSetKernelArg(k, U(0), C.c_size_t(8), C.byref(buf)), 'arg 0')
            ok(cl.clSetKernelArg(k, U(1), C.c_size_t(8), C.byref(C.c_ulonglong(mask))), 'arg 1')
            size = C.c_size_t(64); out = (U * 128)()
            ok(cl.clEnqueueNDRangeKernel(q, k, U(1), None, C.byref(size), C.byref(size), U(0), None, None), 'run')
            ok(cl.clEnqueueReadBuffer(q, buf, U(1), C.c_size_t(0), C.c_size_t(512), out, U(0), None, None), 'read')
            lanes = [out[2 * i] for i in range(64)]; width.add(max(lanes) + 1)
            for i in range(64):
                l, r = lanes[i], out[2 * i + 1]; f = source(l)
                if not mask >> l & 1: on_wrong += r != KEPT                     # it did not run the instruction
                elif f is None: none[kind(r, f)] += 1
                elif mask >> f & 1: on_wrong += r != more + (0x100 | f)         # its source ran it too
                else: off[kind(r, f)] += 1
        print(f'{name}: waves of {sorted(width)}; lanes on: {"as named" if not on_wrong else f"{on_wrong} WRONG, no answer"}; source off: {dict(off)}' + (f'; no lane named: {dict(none)}' if none else ''))
        bad += on_wrong > 0
    print('every pattern held' if not bad else f'{bad} instructions without an answer')


main()
