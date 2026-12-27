"""compare_forms.py [--plant] <folder> [name]: is every value a shortened shader keeps made as in the whole one?

The folder is what the ignored test `every_translation_passes_the_validator` (larp-shader) writes with LARP_TEST_DUMP:
`<mesh>-<pixel>[-q].{ps,ms}.{whole,short}.dxil`, a mesh program over D3D12's 32 KiB of output and its pixel program, whole
and without what the pixel program does not read. The validator does not see a value read from the wrong place; this does.
Needs dxc (DXC env). WORKERS env: processes (4). Ends with 1 if one differs.

Every instruction gets a mark from its operation, types, constants and its operands' marks, renewed for ROUNDS rounds (for
loops); a signature element stands for its name and place, not its number; a block for the conditions it is run under, not
for the blocks before it (a branch that only made what is left out is gone); a cast that only renames 32 bits for nothing
(the optimiser keeps a phi as a float once nothing reads it as an integer). Equal marks are equal code; different marks may
still be equal values: read the place before calling it a fault.

--plant with a pair's name: faults are planted in copies of that pair's text and each has to be found (and the pair as it
is has to compare equal). Run it after every change to this file."""
import re, sys, glob, os, hashlib, collections, subprocess, tempfile
from multiprocessing import Pool

ELEM={'loadInput':0,'attributeAtVertex':0,'storeVertexOutput':1,'storePrimitiveOutput':2,'storeOutput':1}
ROUNDS=8; LAST={}
def h(x): return hashlib.blake2b(x.encode(),digest_size=8).hexdigest()
def bits(v):
    # a phi's constant of 32 bits, as those bits (a float is written as a double, by digits or as 0x...)
    import struct
    if v.startswith('%') or v=='undef': return v
    if re.fullmatch(r'-?\d+',v): return str(int(v)&0xffffffff)
    d=struct.unpack('>d',bytes.fromhex(v[2:].zfill(16)))[0] if v.startswith('0x') else float(v)
    return str(struct.unpack('>I',struct.pack('>f',d))[0])
def names(t):
    # the signatures' elements, in the order of their numbers, from the metadata
    N={m[1]:m[2] for m in re.finditer(r'^!(\d+) = (?:distinct )?!\{(.*)\}\s*$',t,re.M)}
    def split(b): return re.findall(r'(?:[^,{"]|"[^"]*"|\{[^}]*\})+',b)
    ep=re.search(r'^!dx\.entryPoints = !\{!(\d+)',t,re.M)[1]
    sigs=split(N[ep])[2].strip()
    if sigs=='null': return [[],[],[]]
    out=[]
    for p in split(N[sigs[1:]]):
        p=p.strip(); L=[]
        if p!='null':
            for e in split(N[p[1:]]):
                f=[x.strip() for x in split(N[e.strip()[1:]])]
                # number, name, type, kind, indices, mode, rows, columns, row, column, more
                L.append('|'.join([f[1],f[2],f[3],N[f[4][1:]]]+f[5:10]))
        out.append(L)
    return out
def read(f):
    t=open(f,encoding='utf8',errors='replace').read(); N=names(t)
    body=t[t.index('define void @main'):]; body=body[:body.index('\n}')]
    keep=[];lab=['0'];cur='0'
    for l in body.split('\n')[1:]:
        m=re.match(r'; <label>:(\d+)',l)
        if m: cur=m[1];lab.append(cur);continue
        l=re.sub(r'\s*;.*$','',l).strip()
        if not l: continue
        m=re.match(r'%(\d+) = (.*)',l); d,x=(m[1],m[2]) if m else (None,l)
        x=re.sub(r', ![\w.]+ !\d+','',x)
        k=re.search(r'@dx\.op\.(\w+)[^(]*\(i32 \d+, i32 (\d+)',x)
        if k and k[1] in ELEM:
            x=re.sub(r'\(i32 (\d+), i32 \d+',lambda m:'(i32 %s, ELEM<%s>'%(m[1],N[ELEM[k[1]]][int(k[2])]),x,count=1)
        keep.append((d,x,cur))
    # A block stands for the conditions it is run under (the branches it depends on), not for the blocks before it: a branch
    # that only made what is left out may be gone. Marks are renewed in the order of the code, so a chain of any length counts.
    succ={x:[] for x in lab}; cond={}
    for d,x,b in keep:
        if x.startswith('br '):
            succ[b]=re.findall(r'label %(\d+)',x); c=re.match(r'br i1 (\S+),',x); cond[b]=c[1] if c else None
    idx={b:i for i,b in enumerate(lab)}; n=len(lab); full=(1<<n)-1
    pd={b:(1<<idx[b] if not succ[b] else full) for b in lab}; ch=True
    while ch:
        ch=False
        for b in reversed(lab):
            if not succ[b]: continue
            x=full
            for t in succ[b]: x&=pd[t]
            x|=1<<idx[b]
            if x!=pd[b]: pd[b]=x; ch=True
    dep={b:[] for b in lab}
    for a in lab:
        if len(set(succ[a]))<2: continue
        for i,t in enumerate(succ[a]):
            for b in lab:
                if pd[t]>>idx[b]&1 and not(pd[a]>>idx[b]&1 and b!=a): dep[b].append((a,i))
    mark={d:h(re.sub(r'%\d+','%',x)) for d,x,b in keep if d}; bm={b:h('b') for b in lab}
    put=lambda x: re.sub(r'%(\d+)\b',lambda m:mark.get(m[1],'%'),x)
    way=lambda a,i: put(cond[a])+str(i)+bm[a]
    def edge(p,b):
        if len(set(succ[p]))>1: return h('B'+way(p,succ[p].index(b)))
        return bm[p]
    code=collections.defaultdict(list)
    for d,x,b in keep:
        if d: code[b].append((d,x))
    for r in range(ROUNDS):
        for b in lab:
            bm[b]=h('B'+'|'.join(sorted(way(a,i) for a,i in dep[b])))
            for d,x in code[b]:
                y=re.match(r'bitcast (?:i32|float) (%\d+) to (?:i32|float)$',x)
                if y: mark[d]=mark.get(y[1][1:],'%')   # the same 32 bits by another name
                elif x.startswith('phi'):
                    T=x.split('[')[0].split()[1]; T='32' if T in('i32','float') else T
                    mark[d]=h('phi'+T+bm[b]+'|'.join(sorted(put(bits(v) if T=='32' else v)+edge(p,b) for v,p in re.findall(r'\[ ([^,]+), %(\d+) \]',x))))
                else: mark[d]=h(put(x))
    eff=collections.Counter()
    for d,x,b in keep:
        op=re.search(r'@dx\.op\.(\w+)',x)
        if (d is None and not x.startswith('br ')) or (op and re.match(r'atomic|store|bufferStore|rawBufferStore|textureStore|barrier',op[1])):
            e=re.search(r'ELEM<([^>]*)>',x); eff[(e[1] if e else 'effect',put(x)+' @'+bm[b])]+=1
    LAST.clear(); LAST.update({c[1:]:put(c) for b,c in cond.items() if c and c.startswith('%')})
    return N,eff
def conds(f):
    read(f); return dict(LAST)

def text(f):
    """The disassembly beside `f` (.dxil), made if it is not there or older."""
    to = f[:-5] + '.ll'
    if not os.path.exists(to) or os.path.getmtime(to) < os.path.getmtime(f):
        subprocess.run([os.environ.get('DXC', 'dxc'), '-dumpbin', f, '-Fc', to], check=True, capture_output=True)
    return to

def one(f):
    """(name, more, lost, two of them, effects compared, elements left out) of a short form."""
    s = 1 if '.ms.' in f else 0
    (N1, e1), (N0, e0) = read(text(f)), read(text(f.replace('.short.', '.whole.')))
    k1 = set(N1[s])
    extra = [k for k in e1 if e1[k] > e0.get(k, 0)]
    lost = [k for k in e0 if e0[k] > e1.get(k, 0) and not (s == 1 and k[0] != 'effect' and k[0] not in k1)]
    if any(n not in N0[s] for n in N1[s]): extra.append(('an element the whole form has not', ''))
    return os.path.basename(f), len(extra), len(lost), [str(k)[:160] for k in (extra + lost)[:2]], sum(e1.values()), len(N0[s]) - len(N1[s])

# --plant
def diff(short,whole,s):
    (N1,e1),(N0,e0)=read(short),read(whole); k1=set(N1[s])
    x=[k for k in e1 if e1[k]>e0.get(k,0)]; l=[k for k in e0 if e0[k]>e1.get(k,0) and not(s==1 and k[0]!='effect' and k[0] not in k1)]
    return len(x),len(l)

def plants(base):
    """Faults planted in the pair `base`; how many were missed (or told where there is none)."""
    for form in ('ms.short', 'ms.whole', 'ps.short', 'ps.whole'): text(f'{base}.{form}.dxil')
    T=tempfile.mkdtemp(); q=T+'/x.ll'; miss=0
    def say(what,r,want):
        nonlocal miss
        ok=(r==(0,0))!=want; miss+=not ok; print(' ','ok ' if ok else 'BAD',what,r,flush=True)
    def plant(what,L,i,new,s,other,which):
        M=L[:]; M[i]=new; open(q,'w',encoding='utf8').write('\n'.join(M))
        say(what+' line %d'%(i+1),diff(q,other,s) if which=='short' else diff(other,q,s),True)
    def feeds(L):
        # the lines that reach a store of the outputs this file has (so that a planted fault can show)
        at={};dep={};roots=[]
        for i,l in enumerate(L):
            m=re.match(r'  %(\d+) = ',l)
            if m: at[m[1]]=i
            if 'call void @dx.op.store' in l or 'bufferStore' in l: roots.append(i)
        seen=set(); w=roots[:]
        while w:
            i=w.pop()
            if i in seen: continue
            seen.add(i); body=L[i].split(' = ',1)[-1].split(' ;')[0]
            w+=[at[v] for v in re.findall(r'%(\d+)\b',body) if v in at]
        return seen
    for st,s in (('ms',1),('ps',0)):
        f,w=base+f'.{st}.short.ll',base+f'.{st}.whole.ll'; print(st); L=open(f,encoding='utf8').read().split('\n'); W=open(w,encoding='utf8').read().split('\n')
        say('as it is',diff(f,w,s),False); live=feeds(L)
        # 1 a packed 16-bit value read from its neighbour's place: the high half where the low one belongs, and the other way
        n=0
        for i in sorted(live):
            m=re.match(r'  %(\d+) = and i32 (%\d+), 65535',L[i]) or re.match(r'  %(\d+) = lshr i32 (%\d+), 16$',L[i].split(' ;')[0].rstrip())
            if m and n<3:
                n+=1; plant('neighbour half',L,i,f'  %{m[1]} = lshr i32 {m[2]}, 16' if ' and ' in L[i] else f'  %{m[1]} = and i32 {m[2]}, 65535',s,w,'short')
        # 2 a packed value stored under / read from the next column of its element
        n=0
        for i in sorted(live):
            m=re.search(r'(@dx\.op\.(?:loadInput|storeVertexOutput)\.f32\(i32 \d+, i32 \d+, i32 \d+, i8 )(\d)',L[i])
            if m and n<2: n+=1; plant('neighbour column',L,i,L[i].replace(m[0],m[1]+str(int(m[2])^1),1),s,w,'short')
        # 3 a phi's two values changed about; a phi's constant changed
        n=k=0
        for i in sorted(live):
            m=re.match(r'(  %\d+ = phi \w+ )\[ ([^,]+), (%\d+) \], \[ ([^,]+), (%\d+) \]\s*$',L[i])
            if not m or m[2]==m[4]: continue
            if n<3: n+=1; plant('phi the wrong way round',L,i,f'{m[1]}[ {m[4]}, {m[3]} ], [ {m[2]}, {m[5]} ]',s,w,'short')
            if k<2 and not m[2].startswith('%') and ('float' in m[1] or 'i32' in m[1]): k+=1; plant('phi constant',L,i,f'{m[1]}[ {"2.000000e+00" if "float" in m[1] else "7"}, {m[3]} ], [ {m[4]}, {m[5]} ]',s,w,'short')
        # 4 a branch turned round
        n=0
        for i,l in enumerate(L):
            m=re.match(r'  br i1 (%\d+), label (%\d+), label (%\d+)(.*)',l)
            if m and n<3: n+=1; plant('branch turned round',L,i,f'  br i1 {m[1]}, label {m[3]}, label {m[2]}{m[4]}',s,w,'short')
        # 5 a cast that is no relabelling taken for one
        n=0
        for i in sorted(live):
            if n<2 and re.search(r'= (uitofp|sitofp) i32 %\d+ to float',L[i]): n+=1; plant('conversion as bitcast',L,i,re.sub(r'(uitofp|sitofp)','bitcast',L[i],count=1),s,w,'short')
        # 6 in a block under a condition the short form has lost: a kept output of the whole form takes a value chosen by that condition
        if s==1:
            cond=lambda M:{h for h in conds(M)}
            have=set(conds(f).values()); lost={c for c,h in conds(w).items() if h not in have}
            print('   conditions of branches the short form has lost:',len(lost)); N1=names('\n'.join(L)); N0=names('\n'.join(W)); kept=set(N1[1]); done=0
            blk=None; br={}; lab='0'; phis=[]
            for i,l in enumerate(W):
                m=re.match(r'; <label>:(\d+)',l)
                if m: lab=m[1]
                m=re.match(r'  br i1 %(\d+), label %(\d+), label %(\d+)',l)
                if m and m[1] in lost: br[lab]=(m[2],m[3])
            arms={a for v in br.values() for a in v}|set(br)
            lab='0'
            for i,l in enumerate(W):
                m=re.match(r'  %(\d+) = phi (?:float|i32) (.*)',l)
                if m and set(re.findall(r', %(\d+) \]',m[2]))&arms: phis.append(m[1])
            st=[i for i,l in enumerate(W) if (m:=re.search(r'storeVertexOutput\.f32\(i32 171, i32 (\d+)',l)) and N0[1][int(m[1])] in kept]
            print('   phis chosen by them:',len(phis))
            for v in phis[:4]:
                i=st[done*7%len(st)]; fl=any(l.startswith(f'  %{v} = phi float') for l in W); use=v if fl else '999999'
                new=re.sub(r'(i8 \d+, float )[^,]+,',r'\g<1>%'+use+',',W[i],count=1); assert new!=W[i]
                plant(f'kept output takes %{v}, chosen by a lost condition,',W,i,new if fl else f'  %999999 = bitcast i32 %{v} to float\n'+new,s,f,'whole'); done+=1
    os.path.exists(q) and os.remove(q); os.rmdir(T)
    print('missed or wrong:', miss)
    return miss

if __name__ == '__main__':
    args = [a for a in sys.argv[1:] if a != '--plant']
    if '--plant' in sys.argv: sys.exit(1 if plants(os.path.join(args[0], args[1])) else 0)
    files = sorted(glob.glob(os.path.join(args[0], (args[1] if len(args) > 1 else '') + '*.short.dxil')), key=os.path.getsize, reverse=True)
    bad = kept = 0; left = collections.Counter()
    with Pool(min(int(os.environ.get('WORKERS', '4')), len(files) or 1)) as pool:
        for name, more, lost, some, k, out in pool.imap_unordered(one, files):
            kept += k; left[out] += 1
            if more or lost: bad += 1; print(name, 'more', more, 'lost', lost, some, flush=True)
    print('compared', len(files), 'different', bad, '; effects and outputs compared', kept, '; programs by elements left out', dict(sorted(left.items())))
    sys.exit(1 if bad or not files else 0)
