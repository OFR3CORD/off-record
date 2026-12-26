"""One wave of 64 lanes of a console compute program, run from its listing: every lane in step, EXEC as
the console has it. Made for e4a9f58e3acfcf7b (decal_scene.py): the operations its code uses, no others;
an operation that is not here stops the run.

LARP_CONSOLE_LISTING names the listing, `larp shader-info --disasm <container>`; it is the title's code and
stays out of the repository.

What is not the console's to the bit: 1 / x, 1 / sqrt, log2 and exp2 (rounded from doubles here), the fused
sums (doubles, then rounded) and a texture sample (bilinear in level 0, weights of 8 bits). `swizzle`: what
ds_swizzle_b32 gives of a lane that is not in EXEC, 'zero' (the ISA: thread_valid ? data : 0) or 'stale'
(the register as it stands)."""
import os, re, struct, numpy as np
np.seterr(all='ignore')
U=np.uint32; F=np.float32
def f2u(x): return np.asarray(x,F).view(U)
def fbits(x): return struct.unpack('<I',struct.pack('<f',x))[0]
def h2f(u): return np.asarray(u&0xffff).astype(np.uint16).view(np.float16).astype(F)
prog=[];addr={}
for l in open(os.environ['LARP_CONSOLE_LISTING'],encoding='utf-8',errors='replace'):
    m=re.match(r'\s+([0-9a-f]{6}): (?:[0-9A-F]{8} ?)+\s+(\S+) ?(.*)$',l.rstrip())
    if not m: continue
    a,op,rest=int(m[1],16),m[2],m[3]
    args=[];d=0;c=''
    for ch in rest:
        if ch in '([': d+=1
        if ch in ')]': d-=1
        if ch==',' and d==0: args.append(c.strip()); c=''
        else: c+=ch
    if c.strip(): args.append(c.strip())
    mods=set()
    if args:
        t=args[-1].split(' '); args[-1]=t[0]; mods=t[1:]
    addr[a]=len(prog); prog.append((a,op,args,mods))
SPEC={'0.5':.5,'1.0':1.,'-1.0':-1.,'2.0':2.,'-2.0':-2.,'4.0':4.,'-0.5':-.5}
class Wave:
    def __init__(w,mem,strides,ud,swizzle='zero',trace=None):
        w.S=[0]*130; w.V=np.full((256,64),0x7fc0dead,U); w.V[0]=np.arange(64); w.X=np.ones(64,bool); w.scc=0
        w.mem=mem; w.str=strides; w.swz=swizzle; w.trace=trace or {}; w.idle={}; w.samples=[]
        for k,v in ud.items(): w.S[k]=v
    # masks
    def rm(w,o):
        if o=='exec': return w.X.copy()
        if o=='0': return np.zeros(64,bool)
        if o=='-1': return np.ones(64,bool)
        k=106 if o=='vcc' else int(re.match(r's\[(\d+)',o)[1]); v=w.S[k]|w.S[k+1]<<32
        return np.array([(v>>i)&1 for i in range(64)],bool)
    def wm(w,o,b):
        if o=='exec': w.X=b.copy(); return
        v=sum(int(x)<<i for i,x in enumerate(b)); k=106 if o=='vcc' else int(re.match(r's\[(\d+)',o)[1]); w.S[k]=v&0xffffffff; w.S[k+1]=v>>32
    def s(w,o):      # scalar as int
        if o[0]=='s' and o[1:].isdigit(): return w.S[int(o[1:])]
        if o=='null': return 0
        if o.startswith('lit('): return int(o[4:-1],16)
        if o in SPEC: return fbits(SPEC[o])
        if '.' in o: return fbits(float(o))
        return int(o,0)&0xffffffff
    def raw(w,o):    # 64 lanes of bits, no modifiers
        if o[0]=='v' and o[1:].isdigit(): return w.V[int(o[1:])].copy()
        return np.full(64,w.s(o),U)
    def f(w,o):
        neg=False;ab=False
        if o[0]=='-' and o not in SPEC and not o[1:].isdigit(): neg=True;o=o[1:]
        if o.startswith('abs('): ab=True;o=o[4:-1]
        if o.startswith('sel_lo('): x=h2f(w.raw(o[7:-1]))
        elif o.startswith('sel_hi('): x=h2f(w.raw(o[7:-1])>>16)
        else:
            x=w.raw(o).view(F).copy()
            if re.fullmatch(r'-?[1-9]\d*',o): raise Exception('int as float '+o)
        if ab: x=np.abs(x)
        if neg: x=-x
        return x
    def wv(w,o,x,mods=(),fl=False):
        x=np.asarray(x)
        if fl:
            x=x.astype(F)
            if 'clamp' in mods: x=np.where(np.isnan(x),F(0),np.clip(x,F(0),F(1))).astype(F)
            x=x.view(U)
        else: x=(x.astype(np.int64)&0xffffffff).astype(U)
        r=w.V[int(o[1:])]; r[w.X]=x[w.X]
    def buf(w,o):
        k=int(re.match(r's\[(\d+)',o)[1]); t=w.S[k]&~31
        if t not in w.mem: raise Exception(f'no descriptor in {o}: {t:#x}')
        return t
    def load(w,a,off):
        b=w.mem.get(a); 
        if b is None: raise Exception(f'nothing at {a:#x}')
        return b[off//4] if 0<=off//4<len(b) else 0
def fma(a,b,c): return (a.astype(np.float64)*b.astype(np.float64)+c.astype(np.float64)).astype(F)
def ml(a,b): return np.where((a==0)|(b==0),F(0),(a*b).astype(F)).astype(F)
def bitcount(b): return int(b.sum())
def run(w,limit=400000):
    pc=0;n=0
    while True:
        a,op,A,M=prog[pc]; pc+=1; n+=1
        if n>limit: raise Exception('too long')
        if a in w.trace: w.trace[a](w)
        if op in('s_waitcnt','s_nop','v_nop','s_inst_prefetch'): continue
        if op=='s_endpgm': return n
        if op.startswith('s_cbranch') or op=='s_branch':
            c={'s_branch':1,'s_cbranch_scc1':w.scc,'s_cbranch_execz':not w.X.any(),'s_cbranch_execnz':w.X.any(),'s_cbranch_vccnz':w.S[106]|w.S[107],'s_cbranch_vccz':not(w.S[106]|w.S[107])}[op]
            if c: pc=addr.get(int(A[0].split('_')[1],16)); 
            if pc is None: raise Exception('label '+A[0])
            continue
        if op[0]=='s':
            if op.endswith('_b64') or op=='s_wqm_b64':
                if op in('s_mov_b64','s_wqm_b64'):
                    if A[1].startswith('s[') and False: pass
                    b=w.rm(A[1])
                    if op=='s_wqm_b64': b=np.repeat(b.reshape(16,4).any(1),4)
                    w.wm(A[0],b); 
                    continue
                if op=='s_ff1_i32_b64': b=w.rm(A[1]); r=int(np.argmax(b)) if b.any() else 0xffffffff; w.S[int(A[0][1:])]=r; continue
                if op=='s_bcnt1_i32_b64': r=bitcount(w.rm(A[1])); w.S[int(A[0][1:])]=r; w.scc=int(r!=0); continue
                if op=='s_cselect_b64': w.wm(A[0],w.rm(A[1] if w.scc else A[2])); continue
                if op=='s_and_saveexec_b64': b=w.rm(A[1]); o=w.X.copy(); w.X=o&b; w.wm(A[0],o); w.scc=int(w.X.any()); continue
                if op=='s_andn2_wrexec_b64': b=w.rm(A[1])&~w.X; w.wm(A[0],b); w.X=b; w.scc=int(b.any()); continue
                x,y=w.rm(A[1]),w.rm(A[2]); b={'s_and_b64':x&y,'s_or_b64':x|y,'s_xor_b64':x^y,'s_andn2_b64':x&~y}[op]; w.wm(A[0],b); w.scc=int(b.any()); continue
            if op.startswith('s_load_dword'):
                k=int(re.match(r's\[(\d+)',A[0])[1]); b=int(re.match(r's\[(\d+)',A[1])[1]); base=w.S[b]+w.s(A[2]); cnt=int(op[12:] and op[13:] or 1) if 'x' in op else 1
                for i in range(cnt): w.S[k+i]=(base&~31)+i
                continue
            if op.startswith('s_buffer_load'):
                k=int(re.match(r's\[?(\d+)',A[0])[1]); cnt=int(op.split('x')[1]) if 'x' in op else 1; d=w.buf(A[1]); off=w.s(A[2])&~3
                v=[int(w.load(d,off+4*i)) for i in range(cnt)]
                w.S[k:k+cnt]=v; continue
            if op in('s_mov_b32','s_movk_i32'): w.S[int(A[0][1:])]=w.s(A[1]); continue
            if op=='s_cselect_b32': w.S[int(A[0][1:])]=w.s(A[1] if w.scc else A[2]); continue
            if op.startswith('s_cmp'):
                x,y=w.s(A[0]),w.s(A[1]); w.scc=int({'s_cmp_eq_u32':x==y,'s_cmp_lg_u32':x!=y,'s_cmp_gt_u32':x>y}[op]); continue
            if op=='s_ff1_i32_b32': x=w.s(A[1]); w.S[int(A[0][1:])]=(x&-x).bit_length()-1 if x else 0xffffffff; continue
            d=int(A[0][1:])
            if op in('s_addk_i32','s_mulk_i32'):
                x=w.S[d]; y=w.s(A[1]); w.S[d]=(x+y if 'add' in op else x*y)&0xffffffff; continue
            x,y=w.s(A[1]),w.s(A[2])
            if op in('s_add_i32','s_add_u32'): r=x+y; w.scc=int(r>>32) if op=='s_add_u32' else 0
            elif op=='s_mul_i32': r=x*y
            elif op=='s_and_b32': r=x&y; w.scc=int(r!=0)
            elif op=='s_or_b32': r=x|y; w.scc=int(r!=0)
            elif op=='s_xor_b32': r=x^y; w.scc=int(r!=0)
            elif op=='s_lshl_b32': r=x<<(y&31); w.scc=int(r&0xffffffff!=0)
            elif op=='s_lshr_b32': r=x>>(y&31); w.scc=int(r!=0)
            elif op=='s_bfe_u32': r=(x>>(y&31))&((1<<((y>>16)&127))-1); w.scc=int(r!=0)
            elif op=='s_bfm_b32': r=((1<<(x&31))-1)<<(y&31)
            else: raise Exception(op)
            w.S[d]=r&0xffffffff; continue
        if op.startswith('ds_swizzle'):
            off=int(M[0].split(':')[1]); src=w.raw(A[1]); lane=np.arange(64); j=(lane&~3)|((off>>(2*(lane&3)))&3)
            r=src[j]
            idle=~w.X[j]&w.X
            if idle.any(): w.idle[a]=w.idle.get(a,0)+int(idle.sum())
            if w.swz=='zero': r=np.where(w.X[j],r,0)
            w.wv(A[0],r); continue
        if op.startswith('buffer_load'):
            k=int(re.match(r'v\[?(\d+)',A[0])[1]); cnt=int(op.split('x')[1]) if 'dwordx' in op else 1; d=w.buf(A[2]); off=w.s(A[3])
            for m in M:
                if m.startswith('offset:'): off+=int(m[7:])
            va=w.raw(A[1]).astype(np.int64); at=np.full(64,off,np.int64)
            if 'idxen' in M: at=at+va*w.str[d]
            if 'offen' in M: at=at+va
            for i in np.nonzero(w.X)[0]:
                for c in range(cnt): w.V[k+c][i]=w.load(d,int(at[i])+4*c)
            continue
        if op in('image_load','image_store'):
            k=int(re.match(r'v\[?(\d+)',A[0])[1]); d=w.buf(A[2]); im=w.mem[d]; mask=1
            for m in M:
                if m.startswith('dmask:'): mask=int(m[6:],16)
            q=A[1].strip('[]v'); 
            if ':' in q: q=int(q.split(':')[0]); cx,cy=w.V[q].copy(),w.V[q+1].copy()
            else: cx,cy=[w.raw(t) for t in A[1].strip('[]').split(',')]
            ch=[c for c in range(4) if mask>>c&1]; h,wd=im.shape[:2]
            for i in np.nonzero(w.X)[0]:
                x,y=int(cx[i]),int(cy[i]); ok=x<wd and y<h
                for n_,c in enumerate(ch):
                    if op=='image_load': w.V[k+n_][i]=im[y,x,c] if ok else 0
                    elif ok: im[y,x,c]=w.V[k+n_][i]
            continue
        if op.startswith('image_sample'):
            k=int(re.match(r'v\[?(\d+)',A[0])[1]); d=w.buf(A[2]); im=w.mem[d].view(F); mask=1
            for m in M:
                if m.startswith('dmask:'): mask=int(m[6:],16)
            c=[w.raw(t).view(F) for t in A[1].strip('[]').split(',')]
            h,wd=im.shape[:2]; x=np.clip(np.nan_to_num(c[0].astype(np.float64)),-9,9)*wd-.5; y=np.clip(np.nan_to_num(c[1].astype(np.float64)),-9,9)*h-.5
            w.samples.append((a,op,c[0].copy(),c[1].copy(),w.X.copy()))
            x=np.round(x*256)/256; y=np.round(y*256)/256
            x0=np.floor(x).astype(int);y0=np.floor(y).astype(int);fx=(x-x0)[:,None];fy=(y-y0)[:,None]
            g=lambda X,Y: im[np.clip(Y,0,h-1),np.clip(X,0,wd-1)].astype(np.float64)
            r=((g(x0,y0)*(1-fx)+g(x0+1,y0)*fx)*(1-fy)+(g(x0,y0+1)*(1-fx)+g(x0+1,y0+1)*fx)*fy).astype(F)
            for n_,ch in enumerate([c for c in range(4) if mask>>c&1]): w.wv(f'v{k+n_}',r[:,ch],(),True)
            continue
        if op=='v_readfirstlane_b32': i=int(np.argmax(w.X)) if w.X.any() else 0; w.S[int(A[0][1:])]=int(w.raw(A[1])[i]); continue
        if op=='v_readlane_b32': w.S[int(A[0][1:])]=int(w.raw(A[1])[w.s(A[2])&63]); continue
        if op.startswith('v_cmp'):
            m=re.match(r'v_cmpx?_(\w+)_(\w+)$',op); c,t=m.groups()
            if c=='class': 
                x=w.f(A[1]); k=w.s(A[2]); r=((np.isposinf(x))&bool(k&0x200))|((np.isneginf(x))&bool(k&4)); assert k==0x204
            else:
                if t=='f32': x,y=w.f(A[1]),w.f(A[2])
                elif t=='u64':
                    def p(o):
                        if o.startswith('v['): q=int(o[2:].split(':')[0]); return w.V[q].astype(np.uint64)|w.V[q+1].astype(np.uint64)<<np.uint64(32)
                        return np.full(64,int(o) if o!='-1' else 2**64-1,np.uint64) if not o.startswith('s[') else np.full(64,w.S[int(o[2:].split(':')[0])]|w.S[int(o[2:].split(':')[0])+1]<<32,np.uint64)
                    x,y=p(A[1]),p(A[2])
                else: x,y=w.raw(A[1]),w.raw(A[2]); 
                if t=='i32': x,y=x.view(np.int32),y.view(np.int32)
                r={'eq':x==y,'ne':x!=y,'lt':x<y,'le':x<=y,'gt':x>y,'ge':x>=y}[c]
            r=r&w.X
            w.wm(A[0],r); continue
        nm=op[2:]; D=A[0]
        if nm=='mov_b32': w.wv(D,w.raw(A[1])); continue
        if nm=='cndmask_b32':
            m=w.rm(A[3])
            fl=any(x[0]=='-' and x not in SPEC and not x[1:].isdigit() or 'abs' in x for x in A[1:3])
            x=w.f(A[1]).view(U) if fl else w.raw(A[1]); y=w.f(A[2]).view(U) if fl else w.raw(A[2]); w.wv(D,np.where(m,y,x)); continue
        if nm in('fma_f32','fma_mix_f32'): w.wv(D,fma(w.f(A[1]),w.f(A[2]),w.f(A[3])),M,True); continue
        if nm=='fmac_f32': w.wv(D,fma(w.f(A[1]),w.f(A[2]),w.f(D)),M,True); continue
        if nm=='mad_legacy_f32': w.wv(D,ml(w.f(A[1]),w.f(A[2]))+w.f(A[3]),M,True); continue
        if nm in('mul_legacy_f32','mul_f32','add_f32','sub_f32','subrev_f32','max_f32','min_f32'):
            x,y=w.f(A[1]),w.f(A[2]); r={'mul_legacy_f32':ml(x,y),'mul_f32':x*y,'add_f32':x+y,'sub_f32':x-y,'subrev_f32':y-x,'max_f32':np.fmax(x,y),'min_f32':np.fmin(x,y)}[nm]; w.wv(D,r,M,True); continue
        if nm=='max3_f32': w.wv(D,np.fmax(np.fmax(w.f(A[1]),w.f(A[2])),w.f(A[3])),M,True); continue
        if nm in('rcp_f32','rsq_f32','sqrt_f32','log_f32','exp_f32'):
            x=w.f(A[1]).astype(np.float64); r={'rcp_f32':1/x,'rsq_f32':1/np.sqrt(x),'sqrt_f32':np.sqrt(x),'log_f32':np.log2(x),'exp_f32':np.exp2(x)}[nm]; w.wv(D,r,M,True); continue
        if nm=='cvt_f32_u32':
            x=w.raw(A[1])
            for m in M:
                if m=='src0_sel:WORD_1': x=x>>16
                if m=='src0_sel:WORD_0': x=x&0xffff
            w.wv(D,x.astype(F),(),True); continue
        if nm.startswith('cvt_f32_ubyte'): w.wv(D,((w.raw(A[1])>>(8*int(nm[-1])))&255).astype(F),(),True); continue
        if nm=='cvt_f32_f16': w.wv(D,h2f(w.raw(A[1])),(),True); continue
        if nm=='cvt_u32_f32': w.wv(D,np.clip(np.nan_to_num(np.trunc(w.f(A[1]).astype(np.float64)),posinf=2**32-1),0,2**32-1)); continue
        if nm=='cvt_i32_f32': w.wv(D,np.clip(np.nan_to_num(np.trunc(w.f(A[1]).astype(np.float64))),-2**31,2**31-1)); continue
        x=w.raw(A[1]).astype(np.int64); y=w.raw(A[2]).astype(np.int64); z=w.raw(A[3]).astype(np.int64) if len(A)>3 else None
        for m in M:
            if m=='src1_sel:WORD_0': y=y&0xffff
            elif m.startswith('src'): raise Exception(m)
        if nm=='and_b32': r=x&y
        elif nm=='lshrrev_b32': r=y>>(x&31)
        elif nm=='lshlrev_b32': r=y<<(x&31)
        elif nm=='bfe_u32': r=(x>>(y&31))&((1<<(z&31))-1)
        elif nm=='and_or_b32': r=(x&y)|z
        elif nm=='or3_b32': r=x|y|z
        elif nm=='lshl_add_u32': r=(x<<(y&31))+z
        elif nm=='lshl_or_b32': r=(x<<(y&31))|z
        elif nm=='add_nc_u32': r=x+y
        elif nm=='subrev_nc_u32': r=y-x
        elif nm=='add3_u32': r=x+y+z
        elif nm=='mul_lo_u32': r=x*y
        elif nm=='mul_u32_u24': r=(x&0xffffff)*(y&0xffffff)
        elif nm=='mad_u32_u24': r=(x&0xffffff)*(y&0xffffff)+z
        elif nm=='bfi_b32': r=(x&y)|(~x&z)
        elif nm=='perm_b32':
            by=[(y>>(8*i))&255 for i in range(4)]+[(x>>(8*i))&255 for i in range(4)]; r=np.zeros(64,np.int64); s=int(z[0])
            for i in range(4):
                q=(s>>(8*i))&255; r=r|((by[q] if q<8 else np.zeros(64,np.int64) if q==12 else 1/0)<<(8*i))
        else: raise Exception(op)
        w.wv(D,r)
