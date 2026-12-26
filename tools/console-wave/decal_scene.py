"""Made-up decals for CS_ProjDecalResolve_Scalarized (e4a9f58e3acfcf7b), and what the console's code leaves of them
(wave.py). Nothing here comes from the title's files.

  LARP_CONSOLE_LISTING=<listing> python -I decal_scene.py <out folder> <seed> <flat|smooth>

flat: every decal texture is one colour; smooth: they vary. 30 decals on three surfaces, one without the vertex value
that lets decals on, and pixels with no surface. The folder is a case of crates/larp-shader/tests/native_decal_resolve.rs."""
import sys,os,struct,math,random,copy
sys.dont_write_bytecode=True
sys.path.insert(0,os.path.dirname(os.path.abspath(__file__)))
import numpy as np, wave as emu
F=np.float32;U=np.uint32
T0,T1,HEAP=0x10000,0x20000,0x40000   # HEAP: slot*32
def fb(x): return struct.unpack('<I',struct.pack('<f',x))[0]
def h(x): return struct.unpack('<H',struct.pack('<e',x))[0]
def hh(a,b): return h(a)|h(b)<<16
class B:
    def __init__(s,n): s.d=[0]*(n//4)
    def u(s,at,*v):
        for i,x in enumerate(v): s.d[at//4+i]=int(x)&0xffffffff
        return s
    def f(s,at,*v): return s.u(at,*[fb(x) for x in v])
def make(seed,smooth):
    r=random.Random(seed); W,H=45+r.randrange(20),35+r.randrange(16); TW,TH=(W+7)//8,(H+7)//8
    views={}   # address -> ('buf',list,stride) | ('img',array)
    slot={}
    sc=0.05
    # surfaces: 0 ground, 1 a raised plate, 2 a plate without the vertex value; and pixels with none
    def surf(x,y):
        if (x-W*.3)**2+(y-H*.5)**2<(H*.22)**2: return 1
        if W*.6<x<W*.8 and H*.2<y<H*.6: return 2
        if x>W*.85 and y>H*.7: return -1
        return 0
    zs=[0.0,0.4,0.2]
    tex={}
    def heap(i): return HEAP+32*i
    # a vertex buffer and an index buffer a surface
    fields=[]
    c1=(0x3f,0x40)
    objs=B(12*3); inst=B(48*3); keyv=B(8*8); rec20=B(416*3); rec180=B(60*4)
    for i in range(3):
        L=max(W,H)*sc*1.3
        vs=[(-.3,-.3,zs[i]),(2*L,-.3,zs[i]+.05*r.random()),(-.3,2*L,zs[i]-.05*r.random()),(2*L,2*L,zs[i])]
        vb=B(0x80+16*4+4*4+4*4)
        vb.u(0, 3|(16//4)<<5|(0x80)<<7, 6|(4//4)<<5|(0x80+64)<<7, 7|(4//4)<<5|(0x80+80)<<7)
        for k,p in enumerate(vs):
            vb.f(0x80+16*k,*p); vb.u(0x80+64+4*k,(255 if i!=2 else 0)<<24|0x112233)
            n=[r.uniform(-.1,.1),r.uniform(-.1,.1),1]; q=[int((c/1.3+1)*511.5) for c in n]; vb.u(0x80+80+4*k,q[0]|q[1]<<10|q[2]<<20)
        ib=B(12+16+8+8); ib.u(0,1,2); ib.u(12,0,0); ib.u(28,0|1<<7|2<<14,1|3<<7|2<<14); ib.u(36,0|1<<16,2|3<<16)
        views[heap(200+i)]=('buf',ib.d,0); views[heap(210+i)]=('buf',vb.d,0)
        objs.u(12*i,0x80000000|200+i,210+i,0|0x40*(0 if seed%3 else 1)); inst.u(48*i+28,i<<16|7).u(48*i+32,1); rec20.u(416*i+356,i); rec180.f(60*i,1.5+r.random(),1.4,2.0)
        views.setdefault('tri',{})[i]=vs
    keyv.u(8,0)
    vis=np.zeros((H,W,4),U); depth=np.zeros((H,W,4),U)
    for y in range(H):
        for x in range(W):
            i=surf(x,y)
            depth[y,x,0]=fb(0.0 if i<0 else 1-1/(5-zs[i]))    # 1/((0+1)-d) = 5 - z
            if i<0: continue
            vs=views['tri'][i]; px,py=(x+.5)*sc,(y+.5)*sc
            for t,(a,b,c) in enumerate(((0,1,2),(1,3,2))):
                (x0,y0,_),(x1,y1,_),(x2,y2,_)=vs[a],vs[b],vs[c]; d=(x1-x0)*(y2-y0)-(x2-x0)*(y1-y0)
                l1=((px-x0)*(y2-y0)-(x2-x0)*(py-y0))/d; l2=((x1-x0)*(py-y0)-(px-x0)*(y1-y0))/d; l0=1-l1-l2
                if min(l0,l1,l2)>=-1e-6: break
            q=lambda v:min(0xffffff,max(0,int(v*0x1000000)))
            nx,ny=int((r.uniform(-.05,.05)+1)*127.5),int((r.uniform(-.05,.05)+1)*127.5)
            vis[y,x]=[t,i<<16|i+1,q(l0)|nx<<24,q(l1)|ny<<24]
    views[T1+96]=('img',vis); views[T0+2368]=('img',depth)
    views[T1+416]=('buf',B(32).u(0,W,H).u(16,*c1).d,0)
    # view constants: world of the plane z=0 under a camera 5 above the middle
    a,b=W*sc/2/5,H*sc/2/5
    cn=B(0x80); cn.f(0x08,1.0,0.0).f(0x10,a,0,0).f(0x1c,0,-b,0).f(0x28,0,0,-1.0).f(0x44,float(W),float(H)).f(0x4c,1/W,1/H)
    views[T1+64]=('buf',cn.d,0)
    views[T0+3456]=('buf',objs.d,12); views[T0+1376]=('buf',inst.d,48); views[T0+960]=('buf',keyv.d,8); views[T0+32]=('buf',rec20.d,416); views[T0+384]=('buf',rec180.d,60)
    # decals
    ND=30; first=3
    dec=B(420*(ND+first)); vw=B(1472*2); boxes=np.zeros((2,ND+first,4),U); mats=B(32*6)
    org,ext=(-1.0,-1.0,-1.0),(W*sc+2,H*sc+2,3.0)
    vw.f(128,*org).f(144,*ext).u(160,first); m=(1<<ND)-1; 
    bits=[0,0,0,0]
    for k in range(ND): bits[(k*5)%128//32]|=0
    for s_ in range(64): vw.f(192+4*s_,r.uniform(.3,1.0)); vw.u(448+16*s_,m&0xffffffff,m>>32,0,0)
    for k in range(ND):
        at=420*(k+first); cx,cy=r.uniform(0,W*sc),r.uniform(0,H*sc); cz=r.choice(zs); rad=r.choice((.12,.3,.6,1.2))
        ang=r.uniform(-3,3); A=(math.cos(ang),math.sin(ang),0); Bx=(-math.sin(ang),math.cos(ang),0); hw,hh_=rad*.7,rad*.7*r.uniform(.5,1)
        dec.f(at,float(k+first)).f(at+12,1.0).f(at+16,0,0,1).u(at+28,r.choice((0,8,16,24))).f(at+32,*A).f(at+48,*Bx)
        dec.u(at+140,r.randrange(1<<32)); dec.u(at+300,hh(0,r.choice((0.0,.3))),hh(r.random(),0))
        for P in (0,0x5c):
            dec.u(at+0x90+P,r.randrange(6),r.randrange(2),r.randrange(1<<32)&0x03030303)
            dec.u(at+0xa0+P,hh(r.uniform(.4,1),r.uniform(.4,1)),hh(r.uniform(.4,1),r.random()),hh(r.uniform(-.2,.5),r.uniform(-.2,.5)))
            dec.u(at+0xb0+P,hh(r.uniform(.3,1),0.02),hh(r.uniform(.5,1),1.0),hh(r.uniform(.3,1),.05),hh(.9,r.choice((0.0,1.0))))
            dec.u(at+0xc0+P,hh(rad,0),hh(r.choice((0.0,.6)),r.random()),hh(1.0,r.uniform(.3,1)),hh(r.uniform(.3,1),r.choice((0.0,1.0))))
            dec.u(at+0xd0+P,hh(r.uniform(.3,1),r.uniform(0,.4)),hh(r.random(),r.choice((0.0,.5))),r.randrange(1<<32))
            dec.f(at+0xdc+P,hh_,hw,1/(2*hw),1/(2*hh_))
        g=lambda v,o,e,n:min(n,max(0,int((v-o)/e*n)))
        for v_ in range(2): boxes[v_,k+first,0]=g(cz,org[2],ext[2],2047)|g(cy,org[1],ext[1],1023)<<11|g(cx,org[0],ext[0],2047)<<21
    views[T0+544]=('buf',dec.d,0); views[T0+1280]=('buf',vw.d,0); views[T0+1888]=('img',boxes)
    masks=[]
    for t in range(TW*TH): masks+= [r.getrandbits(32)&r.getrandbits(32),0,0,0]
    views[T1+128]=('buf',masks,16); views[T1+160]=('buf',[x|y<<16 for y in range(TH) for x in range(TW)],4)
    for i in range(6):
        for j in range(5):
            n=32; c=[r.random() for _ in range(4)]; im=np.zeros((n,n,4),F)
            yy,xx=np.mgrid[0:n,0:n]/n
            for q in range(4): im[...,q]=c[q] if not smooth else .5+.4*np.sin(xx*6*(q+1)+c[q]*6)*np.cos(yy*5+c[(q+1)%4]*6)
            if j==1: im[...,:2]=.5+(im[...,:2]-.5)*.5
            views[heap(300+8*i+j)]=('img',im.view(U))
        mats.u(32*i,300+8*i+0,300+8*i+1,300+8*i+2,0,300+8*i+3,300+8*i+4,r.randrange(1,3)|(127 if smooth else 255)<<16|127<<24,r.randrange(1,3)|127<<16|127<<24)
    views[T0+768]=('buf',mats.d,32)
    cb=B(0x800); cb.f(0x134,.7).f(0x620,.5).f(0x6c0,.3,.9); views[T0+736]=('buf',cb.d,0)
    for a_ in (192,224,256,288,320,352):
        im=np.zeros((H,W,4),F)
        for y in range(H):
            for x in range(W):
                im[y,x]=[r.random() for _ in range(4)]
                if a_==352: im[y,x,3]=r.choice((0,4,9,13,21,29,30))/255+.001
                if a_==320: im[y,x,1:]=[(v+.3)/255 for v in (r.randrange(1700,2300)&255,(r.randrange(1700,2300)&15)<<4|7,r.randrange(110,140))]
        views[T1+a_]=('img',im.view(U))
    del views['tri']
    return W,H,TW,TH,views
OUT=[192,224,256,288,320,352]
def console(sc,swz,trace=None):
    W,H,TW,TH,views=sc; mem={};st={}
    for a,v in views.items():
        if v[0]=='buf': mem[a]=v[1]; st[a]=v[2]
        else: mem[a]=v[1].copy()
    idle={}; n=0
    for t in range(TW*TH):
        w=emu.Wave(mem,st,{4:T0,5:T1,6:HEAP,8:t},swz,trace); n+=emu.run(w)
        for k,v in w.idle.items(): idle[k]=idle.get(k,0)+v
    return {a:mem[T1+a] for a in OUT},idle,n
if __name__=='__main__':
    out,seed,kind=sys.argv[1],int(sys.argv[2]),sys.argv[3]; os.makedirs(out,exist_ok=True)
    sc=make(seed,kind=='smooth'); W,H,TW,TH,views=sc
    res={s:console(sc,s) for s in ('zero','stale')}
    lines=[f'groups {TW*TH}']; lists={}
    slots={}
    for n,(a,v) in enumerate(views.items()):
        s=(a-HEAP)//32 if a>=HEAP else 16+n
        if a<HEAP: lists[(a-T0)//32 if a<T1 else 1024+(a-T1)//32]=s
        fn=f'v{s}.bin'
        if v[0]=='buf':
            np.array(v[1],U).tofile(f'{out}/{fn}'); rw=a in(T1+128,T1+160,T0+3456); lines.append(f'{"raw_rw" if rw else "raw"} {s} {fn}')
        else:
            v[1].tofile(f'{out}/{fn}'); rw=a-T1 in OUT and a>=T1 and a<HEAP; lines.append(f'{"tex_rw" if rw else "tex"} {s} {fn} {v[1].shape[1]} {v[1].shape[0]}' +(f' out{a-T1}' if rw else ''))
    lines.append('lists '+' '.join(str(lists.get(i,999999)) for i in range(2048)))
    for s,(o,idle,n) in res.items():
        for a in OUT: o[a].tofile(f'{out}/{s}{a}.bin')
        print(kind,seed,s,'steps',n,'idle swizzle reads',sum(idle.values()),{hex(k):v for k,v in idle.items()})
    open(f'{out}/scene.txt','w',newline='\n').write('\n'.join(lines)+'\n')
    d=[(a,int((np.abs(res['zero'][0][a].view(F)-res['stale'][0][a].view(F))>1e-5).any(2).sum()),int((np.abs(views[T1+a][1].view(F)-res['zero'][0][a].view(F))>1e-5).any(2).sum())) for a in OUT]
    print('  target: pixels zero/stale differ, pixels changed by the pass',d,'of',W*H)
