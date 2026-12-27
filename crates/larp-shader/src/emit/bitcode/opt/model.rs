//! Tests only: one thread of a module run on the CPU, for the tests that hold a module
//! against itself after a pass (`masks.rs` and the other rules of 2026-12-23): integers,
//! `i1`s and f32s as bits, branches, joins, and calls. A call of a function without an
//! effect asks the test for its value (`"arg.i1"`, a sample, a load); a call with one is
//! written down with its arguments, in order: that list is what a pass must keep.

#![allow(dead_code)]

use std::collections::HashMap;

use super::super::{Attr, Bin, Cast, Const, Module, Op, Term, TypeDef, V, pred};

/// What a thread showed: each call with an effect, by name, with its arguments' bits.
pub(super) type Shown = Vec<(String, Vec<u64>)>;

/// A half's bits as an f32's (`dx.op.legacyF16ToF32` as this model has it: exact, a NaN
/// keeping its payload at the top of the mantissa).
pub(super) fn half_to_f32(h: u32) -> u32 {
    let (sign, e, m) = ((h & 0x8000) << 16, h >> 10 & 0x1F, h & 0x3FF);
    sign | match (e, m) {
        (0, 0) => 0,
        (0, _) => {
            // A denormal half: m * 2^-24.
            let shift = m.leading_zeros() - 21;
            let m = (m << shift) & 0x3FF;
            (113 - shift) << 23 | m << 13
        }
        (31, _) => 0x7F80_0000 | m << 13,
        _ => (e + 112) << 23 | m << 13,
    }
}

fn width(m: &Module, v: V) -> u32 {
    match m.types[m.type_of(v).0 as usize] {
        TypeDef::Int(n) => n,
        TypeDef::Float => 32,
        TypeDef::Half => 16,
        _ => 64,
    }
}

fn is_float(m: &Module, v: V) -> bool {
    matches!(m.types[m.type_of(v).0 as usize], TypeDef::Float)
}

fn low(bits: u32, x: u64) -> u64 {
    if bits >= 64 { x } else { x & ((1 << bits) - 1) }
}

fn signed(bits: u32, x: u64) -> i64 {
    if bits < 64 && x >> (bits - 1) & 1 != 0 { (x | !((1 << bits) - 1)) as i64 } else { x as i64 }
}

/// The operations of `dx.op` this model knows by their code; `None`: ask the test.
fn known(name: &str, code: u64, a: &[u64]) -> Option<u64> {
    let f = |k: usize| f32::from_bits(a[k] as u32);
    let bits = |x: f32| u64::from(x.to_bits());
    Some(match (name, code) {
        ("dx.op.binary.i32", 37) => u64::from((a[1] as i32).max(a[2] as i32) as u32),
        ("dx.op.binary.i32", 38) => u64::from((a[1] as i32).min(a[2] as i32) as u32),
        ("dx.op.binary.i32", 39) => u64::from((a[1] as u32).max(a[2] as u32)),
        ("dx.op.binary.i32", 40) => u64::from((a[1] as u32).min(a[2] as u32)),
        // Ubfe(width, offset, value)
        ("dx.op.tertiary.i32", 52) => {
            let (w, o, x) = (a[1] as u32 & 31, a[2] as u32 & 31, a[3] as u32);
            u64::from(if w == 0 { 0 } else { (x >> o) & (u32::MAX >> (32 - w)) })
        }
        ("dx.op.legacyF16ToF32", 131) => u64::from(half_to_f32(a[1] as u32 & 0xFFFF)),
        ("dx.op.unary.f32", 6) => a[1] & 0x7FFF_FFFF,
        // Saturate: a NaN is 0.
        ("dx.op.unary.f32", 7) => bits(if f(1).is_nan() { 0.0 } else { f(1).clamp(0.0, 1.0) }),
        // FMax, FMin: the operand that is no NaN.
        ("dx.op.binary.f32", 35) => bits(if f(1).is_nan() || f(1) < f(2) { if f(2).is_nan() { f(1) } else { f(2) } } else { f(1) }),
        ("dx.op.binary.f32", 36) => bits(if f(1).is_nan() || f(1) > f(2) { if f(2).is_nan() { f(1) } else { f(2) } } else { f(1) }),
        _ => return None,
    })
}

/// Runs the module's one function as one thread. `arg(name, arguments)` gives the value of
/// a call without an effect that [`known`] does not have (for component `k` of a call that
/// gives a structure, `name` ends in `.k`); it must be a function of its arguments.
pub(super) fn run(m: &Module, arg: &dyn Fn(&str, &[u64]) -> u64) -> Shown {
    let mut vals: HashMap<u32, u64> = HashMap::new();
    // Calls that give a structure: what was called, for the `extractvalue`s.
    let mut structs: HashMap<u32, (String, Vec<u64>)> = HashMap::new();
    let get = |vals: &HashMap<u32, u64>, v: V| -> u64 {
        match v {
            V::Inst(i) => *vals.get(&i).unwrap_or_else(|| panic!("%{i} is read before it is made")),
            V::Const(c) => match m.consts[c as usize].1 {
                Const::Int(x) => low(width(m, v), x as u64),
                Const::Float(b) => u64::from(b),
                // (Any bits: a pass must not come to depend on them.)
                Const::Undef => low(width(m, v), 0x5a5a_5a5a),
                Const::Aggregate(_) => 0,
            },
            _ => panic!("a value the model does not have: {v:?}"),
        }
    };
    let mut shown = Shown::new();
    let (mut b, mut from) = (0usize, usize::MAX);
    for _ in 0..100_000 {
        let joined: Vec<(u32, u64)> = m.blocks[b]
            .phis
            .iter()
            .map(|&p| {
                let Op::Phi(inc) = &m.insts[p as usize].op else { unreachable!() };
                let mut of = inc.iter().filter(|x| x.1 == from);
                let (Some(x), None) = (of.next(), of.next()) else { panic!("block {b}: %{p} has not one value from block {from}") };
                (p, get(&vals, x.0))
            })
            .collect();
        vals.extend(joined);
        for &i in &m.blocks[b].body {
            let me = V::Inst(i);
            let x = match &m.insts[i as usize].op {
                &Op::Bin(op, l, r) if is_float(m, me) => {
                    let (l, r) = (f32::from_bits(get(&vals, l) as u32), f32::from_bits(get(&vals, r) as u32));
                    u64::from(
                        match op {
                            Bin::Add => l + r,
                            Bin::Sub => l - r,
                            Bin::Mul => l * r,
                            Bin::SDiv => l / r,
                            _ => panic!("a float operation the model does not have: {op:?}"),
                        }
                        .to_bits(),
                    )
                }
                &Op::Bin(op, l, r) => {
                    let n = width(m, me);
                    let (l, r) = (get(&vals, l), get(&vals, r));
                    low(
                        n,
                        match op {
                            Bin::Add => l.wrapping_add(r),
                            Bin::Sub => l.wrapping_sub(r),
                            Bin::Mul => l.wrapping_mul(r),
                            Bin::UDiv => l.checked_div(r).unwrap_or(0),
                            Bin::URem => l.checked_rem(r).unwrap_or(0),
                            Bin::Shl => if r >= u64::from(n) { 0 } else { l << r },
                            Bin::LShr => if r >= u64::from(n) { 0 } else { l >> r },
                            Bin::AShr => (signed(n, l) >> r.min(u64::from(n) - 1)) as u64,
                            Bin::And => l & r,
                            Bin::Or => l | r,
                            Bin::Xor => l ^ r,
                            Bin::SDiv => panic!("a signed division"),
                        },
                    )
                }
                &Op::Cast(op, v) => {
                    let (from_bits, to) = (width(m, v), width(m, me));
                    let x = get(&vals, v);
                    match op {
                        Cast::Bitcast | Cast::ZExt => x,
                        Cast::Trunc => low(to, x),
                        Cast::SExt => low(to, signed(from_bits, x) as u64),
                        Cast::FpToUi => u64::from(f32::from_bits(x as u32) as u32),
                        Cast::FpToSi => u64::from(f32::from_bits(x as u32) as i32 as u32),
                        Cast::UiToFp => u64::from((x as u32 as f32).to_bits()),
                        Cast::SiToFp => u64::from((x as u32 as i32 as f32).to_bits()),
                    }
                }
                &Op::Cmp(p, l, r) if p < 32 => {
                    let (l, r) = (f32::from_bits(get(&vals, l) as u32), f32::from_bits(get(&vals, r) as u32));
                    let unordered = l.is_nan() || r.is_nan();
                    u64::from(match p {
                        pred::OEQ => l == r,
                        pred::OGT => l > r,
                        pred::OGE => l >= r,
                        pred::OLT => l < r,
                        pred::OLE => l <= r,
                        pred::ONE => !unordered && l != r,
                        pred::ORD => !unordered,
                        pred::UNO => unordered,
                        pred::UEQ => unordered || l == r,
                        pred::UGT => unordered || l > r,
                        pred::UGE => unordered || l >= r,
                        pred::ULT => unordered || l < r,
                        pred::ULE => unordered || l <= r,
                        pred::UNE => unordered || l != r,
                        _ => panic!("a float compare the model does not have: {p}"),
                    })
                }
                &Op::Cmp(p, l, r) => {
                    let n = width(m, l);
                    let (l, r) = (get(&vals, l), get(&vals, r));
                    let (sl, sr) = (signed(n, l), signed(n, r));
                    u64::from(match p {
                        pred::EQ => l == r,
                        pred::NE => l != r,
                        pred::IUGT => l > r,
                        pred::IUGE => l >= r,
                        pred::IULT => l < r,
                        pred::IULE => l <= r,
                        pred::SGT => sl > sr,
                        pred::SGE => sl >= sr,
                        pred::SLT => sl < sr,
                        pred::SLE => sl <= sr,
                        _ => panic!("a compare the model does not have: {p}"),
                    })
                }
                &Op::Select(c, t, f) => {
                    if get(&vals, c) != 0 {
                        get(&vals, t)
                    } else {
                        get(&vals, f)
                    }
                }
                &Op::Extract(V::Inst(s), k) => {
                    let (name, args) = structs.get(&s).expect("a component of a call's result");
                    arg(&format!("{name}.{k}"), args)
                }
                Op::Call(f, args) => {
                    let func = &m.funcs[*f as usize];
                    let a: Vec<u64> = args.iter().map(|&x| get(&vals, x)).collect();
                    let result = m.insts[i as usize].ty;
                    if !matches!(func.attr, Some(Attr::ReadNone | Attr::ReadOnly)) {
                        shown.push((func.name.clone(), a));
                        0
                    } else if matches!(m.types[result.0 as usize], TypeDef::Struct(..)) {
                        structs.insert(i, (func.name.clone(), a));
                        0
                    } else {
                        match known(&func.name, a.first().copied().unwrap_or(0), &a) {
                            Some(x) => x,
                            None => low(width(m, me), arg(&func.name, &a)),
                        }
                    }
                }
                op => panic!("an instruction the model does not have: {op:?}"),
            };
            vals.insert(i, x);
        }
        from = b;
        b = match m.blocks[b].term {
            Some(Term::Br(t)) => t,
            Some(Term::CondBr(c, t, f)) => {
                if get(&vals, c) != 0 {
                    t
                } else {
                    f
                }
            }
            Some(Term::Ret) => return shown,
            None => panic!("block {b} does not end"),
        };
    }
    panic!("the thread did not return");
}

/// A small random number source (xorshift), the same on every machine.
pub(super) struct Rng(pub u64);

impl Rng {
    pub(super) fn of(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x2545_f491_4f6c_dd1d) | 1)
    }

    pub(super) fn word(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 >> 11
    }

    /// A number below `n`.
    pub(super) fn below(&mut self, n: u32) -> u32 {
        (self.word() % u64::from(n)) as u32
    }
}

/// A module with one function and its first block, and the calls the tests build with.
pub(super) struct Bench {
    pub m: Module,
    arg_i1: V,
    arg_i32: V,
    arg_f32: V,
    show_i1: V,
    show_i32: V,
    show_f32: V,
}

impl Bench {
    pub(super) fn new() -> Self {
        let mut m = Module::default();
        let (i1, i32t, f32t, void) = (m.int(1), m.int(32), m.float(), m.void());
        let function = |m: &mut Module, name: &str, ret, param, attr| {
            let ty = m.func_ty(ret, vec![param]);
            m.ptr(ty);
            m.function(name, ty, Some(attr), false)
        };
        let arg_i1 = function(&mut m, "arg.i1", i1, i32t, Attr::ReadNone);
        let arg_i32 = function(&mut m, "arg.i32", i32t, i32t, Attr::ReadNone);
        let arg_f32 = function(&mut m, "arg.f32", f32t, i32t, Attr::ReadNone);
        let show_i1 = function(&mut m, "show.i1", void, i1, Attr::NoUnwind);
        let show_i32 = function(&mut m, "show.i32", void, i32t, Attr::NoUnwind);
        let show_f32 = function(&mut m, "show.f32", void, f32t, Attr::NoUnwind);
        let main = m.func_ty(void, vec![]);
        m.ptr(main);
        m.function("main", main, None, true);
        let first = m.new_block();
        assert_eq!(first, 0);
        Self { m, arg_i1, arg_i32, arg_f32, show_i1, show_i32, show_f32 }
    }

    /// Input `k` as an `i1`, an `i32` or an f32: whatever the test's `arg` gives for it.
    pub(super) fn arg_i1(&mut self, b: usize, k: u32) -> V {
        let k = self.m.i32(k);
        self.m.call(b, self.arg_i1, vec![k])
    }

    pub(super) fn arg_i32(&mut self, b: usize, k: u32) -> V {
        let k = self.m.i32(k);
        self.m.call(b, self.arg_i32, vec![k])
    }

    pub(super) fn arg_f32(&mut self, b: usize, k: u32) -> V {
        let k = self.m.i32(k);
        self.m.call(b, self.arg_f32, vec![k])
    }

    /// Shows `v` (an `i1`, an `i32` or an f32): an effect a pass must keep.
    pub(super) fn show(&mut self, b: usize, v: V) {
        let f = match self.m.types[self.m.type_of(v).0 as usize] {
            TypeDef::Int(1) => self.show_i1,
            TypeDef::Int(32) => self.show_i32,
            TypeDef::Float => self.show_f32,
            ref t => panic!("nothing shows a {t:?}"),
        };
        self.m.call(b, f, vec![v]);
    }

    /// How many instructions the reached blocks hold that `count` takes.
    pub(super) fn count(&self, take: &dyn Fn(&Module, u32) -> bool) -> usize {
        let reached = self.m.reached();
        (0..self.m.blocks.len())
            .filter(|&b| reached[b])
            .flat_map(|b| self.m.blocks[b].body.iter())
            .filter(|&&i| take(&self.m, i))
            .count()
    }
}

/// Whether `i` is an `i1` made by `select`, `and`, `or` or `xor`.
pub(super) fn is_mask_op(m: &Module, i: u32) -> bool {
    matches!(m.types[m.insts[i as usize].ty.0 as usize], TypeDef::Int(1))
        && matches!(m.insts[i as usize].op, Op::Select(..) | Op::Bin(Bin::And | Bin::Or | Bin::Xor, ..))
}

/// Not a pass: what DLSS Ray Reconstruction's water and glass resolves do with a bright sample
/// (`emit/lower/reflection_color.rs`), here since only this module can run a module's code.
mod bright_reflections {
    use super::super::super::Term;
    use super::{Bench, run};
    use crate::emit::lower::reflection_color::{glint_scale, own_light};

    /// The light the resolve keeps of `own`, among eight neighbours of which `counts` says whether each is a ray's.
    fn kept(own: [f32; 3], around: [([f32; 3], bool); 8]) -> [f32; 3] {
        let mut t = Bench::new();
        let light = [0, 1, 2].map(|k| t.arg_f32(0, k));
        let near: Vec<_> = (0..8u32)
            .map(|n| ([0, 1, 2].map(|k| t.arg_f32(0, 3 + 3 * n + k)), t.arg_i1(0, 100 + n)))
            .collect();
        let (light, top) = own_light(&mut t.m, 0, light);
        let scale = glint_scale(&mut t.m, 0, top, &near);
        for ch in light {
            let ch = t.m.bin(0, super::Bin::Mul, ch, scale);
            t.show(0, ch);
        }
        t.m.terminate(0, Term::Ret);
        let shown = run(&t.m, &|name, a| {
            let k = a[0] as usize;
            match name {
                "arg.i1" => u64::from(around[k - 100].1),
                _ if k < 3 => u64::from(own[k].to_bits()),
                _ => u64::from(around[(k - 3) / 3].0[(k - 3) % 3].to_bits()),
            }
        });
        [0, 1, 2].map(|k| f32::from_bits(shown[k].1[0] as u32))
    }

    #[test]
    fn a_sunlit_cloud_stays_and_a_lone_glint_is_bounded() {
        let all = |v: f32| [([v; 3], true); 8];
        let close = |a: [f32; 3], b: [f32; 3]| (0..3).all(|k| (a[k] - b[k]).abs() <= b[k].abs() * 1e-5);
        // Inside a cloud: as it is, and an endless pixel as bright as the cloud.
        assert!(close(kept([256.0; 3], all(256.0)), [256.0; 3]));
        assert!(close(kept([f32::INFINITY; 3], all(256.0)), [256.0; 3]));
        // Alone among dark ones: 48 in its own hue.
        assert!(close(kept([480.0, 240.0, 120.0], all(1.0)), [48.0, 24.0, 12.0]));
        // Up to 48: untouched, whatever is around it.
        assert_eq!(kept([48.0, 3.0, 0.5], all(0.0)), [48.0, 3.0, 0.5]);
        // No number: black. Below nothing: nothing.
        assert_eq!(kept([f32::NAN, 5.0, 5.0], all(256.0)), [0.0; 3]);
        assert_eq!(kept([-1.0, 5.0, 5.0], all(256.0)), [0.0, 5.0, 5.0]);
        // Half of the neighbours a cloud (its edge): their mean. What is no ray's, no number or endless does not count.
        let mut edge = all(200.0);
        (0..4).for_each(|n| edge[n].0 = [0.0; 3]);
        assert!(close(kept([200.0; 3], edge), [100.0; 3]));
        (0..4).for_each(|n| edge[n].1 = false);
        assert!(close(kept([200.0; 3], edge), [200.0; 3]));
        edge = all(200.0);
        (edge[0].0, edge[1].0) = ([f32::NAN; 3], [f32::INFINITY; 3]);
        assert!(close(kept([200.0; 3], edge), [200.0; 3]));
        assert!(close(kept([200.0; 3], [([200.0; 3], false); 8]), [48.0; 3]));
    }
}
