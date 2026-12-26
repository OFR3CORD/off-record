//! [`HALF_CUT`](super::HALF_CUT) (`LARP_HALF_CUT=1`): a float narrowed to a half toward
//! zero and only ever widened again is cut on its own bits (`Module::cut_halves`).
//!
//! The console keeps some interpolants as halves (`v_interp_p1_f16`, `v_interp_p2_f16`, in
//! round-toward-zero mode). The host interpolates in 32 bits; the lowering narrows the
//! result to a half's bits with 26 integer operations (`Lower::f16_bits`), keeps them in
//! the register's low half, and widens them with `legacyF16ToF32` where they are read as
//! a number. Where every reader of the bits is such a widening, the half's bits are never
//! needed: what is read is the float with the bits a half cannot hold cleared.
//!
//! With `a` the bits without the sign and `e` their exponent field:
//! - `e` from 113 (2^-14) up, below 65536: the low 13 bits of the mantissa cleared;
//! - `e` from 103 to 112 (the half is a denormal, a whole number of 2^-24): the low
//!   `126 - e` bits cleared (14 to 23: the bits below 2^-24);
//! - below 2^-24 (`a < 0x33800000`): zero; f32 denormals with it, as the lowering reads
//!   them as zero;
//! - from 65536 up and finite: 65504, the largest half (the lowering holds the half at
//!   0x7BFF); the minimum with 0x477FE000 does that, and leaves everything below alone;
//! - an infinity: itself;
//! - the sign: kept;
//! - a NaN: the lowering's half for it (sign, 0x7E00, the top ten bits of the payload)
//!   widened by the same `legacyF16ToF32`, so that no rule of ours about a NaN's bits is
//!   in the result: what the card's widening makes of that half, it makes here.
//!
//! 22 operations for the narrowing's 26, the register's merge and each reader's mask and
//! widening (3 to 5 fewer a site in the listings read).
//!
//! Exact for every float: [`tests`] holds the form against the lowering's narrowing
//! followed by the widening by cases (every sign and exponent, with every mantissa where
//! an edge of a mask can fall) and, as a test to run by name, for all 2^32. No float
//! operation is added, removed or moved: the widening of a NaN's half is the same call the
//! reader made. It rests on `legacyF16ToF32` reading the low 16 bits of its argument only,
//! as the lowering's readers already do (the argument's upper half is the register's).
//!
//! The lowering names the narrowings ([`Module::note_half_toward_zero`]); this pass, run
//! before any other changes the module (after the dead code is gone, so that a register
//! nobody reads is no reader), checks each still is what was named: its sign is taken from
//! the bits of the float named.

use super::super::{Attr, Bin, Cast, Inst, Module, Op, Term, V, for_each_operand, pred};
use super::map_operands;

#[cfg(test)]
thread_local! {
    /// Tests: 1 clears 12 bits where 13 are due (the control: must be seen).
    pub(super) static BREAK: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

/// How many low mantissa bits a normal half cannot hold.
fn dropped_bits() -> u32 {
    #[cfg(test)]
    if BREAK.with(std::cell::Cell::get) == 1 {
        return 12;
    }
    13
}

impl Module {
    /// The lowering: `bits` (an `i32`) holds in its low 16 bits the half of the f32 `of`,
    /// narrowed toward zero by `Lower::f16_bits`.
    pub(crate) fn note_half_toward_zero(&mut self, bits: V, of: V) {
        if let V::Inst(i) = bits {
            self.narrowed.push((i, of));
        }
    }

    /// The bits (an `i32`) `r`'s sign is taken from, if `r` is a narrowing of `of` as
    /// `Lower::f16_bits` ends it: `or(.., and(lshr(bitcast(of), 16), 0x8000))`.
    fn narrowed_from(&self, r: u32, of: V) -> Option<V> {
        let op = |v: V| match v {
            V::Inst(i) => Some(&self.insts[i as usize].op),
            _ => None,
        };
        let &Op::Bin(Bin::Or, _, sign) = &self.insts[r as usize].op else { return None };
        let &Op::Bin(Bin::And, top, k) = op(sign)? else { return None };
        if self.int_value(k) != Some(0x8000) {
            return None;
        }
        let &Op::Bin(Bin::LShr, bits, k) = op(top)? else { return None };
        if self.int_value(k) != Some(16) {
            return None;
        }
        match op(bits)? {
            &Op::Cast(Cast::Bitcast, f) if f == of => Some(bits),
            _ => None,
        }
    }

    /// A constant whose low 16 bits are all set (`all`) or all clear.
    fn low_half_mask(&self, v: V, all: bool) -> bool {
        matches!(v, V::Const(_)) && self.int_value(v).is_some_and(|k| k as u32 & 0xFFFF == if all { 0xFFFF } else { 0 })
    }

    /// Whether `v` has nothing in its low 16 bits: a constant without, or an `and` with one.
    fn low_half_clear(&self, v: V) -> bool {
        if self.low_half_mask(v, false) {
            return true;
        }
        let V::Inst(i) = v else { return false };
        matches!(self.insts[i as usize].op, Op::Bin(Bin::And, a, b) if self.low_half_mask(a, false) || self.low_half_mask(b, false))
    }

    /// [`HALF_CUT`](super::HALF_CUT): see the module's notes. Whether the module changed.
    pub(super) fn cut_halves(&mut self) -> bool {
        if self.narrowed.is_empty() {
            return false;
        }
        let named = std::mem::take(&mut self.narrowed);
        let reached = self.reached();
        let n = self.insts.len();
        // Who reads each instruction's value, and where each instruction stands.
        let mut readers: Vec<Vec<u32>> = vec![Vec::new(); n];
        let mut block_of = vec![usize::MAX; n];
        let mut branched_on = vec![false; n];
        for (b, blk) in self.blocks.iter().enumerate().filter(|(b, _)| reached[*b]) {
            for &i in blk.phis.iter().chain(&blk.body) {
                block_of[i as usize] = b;
                for_each_operand(&self.insts[i as usize].op, |v| {
                    if let V::Inst(o) = v {
                        readers[o as usize].push(i);
                    }
                });
            }
            if let Some(Term::CondBr(V::Inst(c), ..)) = blk.term {
                branched_on[c as usize] = true;
            }
        }
        let (i32t, f32t) = (self.int(32), self.float());
        // (narrowing, the bits of its float, the widenings of it)
        let mut sites: Vec<(u32, V, Vec<u32>)> = Vec::new();
        'named: for &(r, of) in &named {
            if block_of[r as usize] == usize::MAX || self.insts[r as usize].ty != i32t || sites.iter().any(|s| s.0 == r) {
                continue;
            }
            let Some(bits) = self.narrowed_from(r, of) else { continue };
            // Every reader of the half's bits, through the masks and the register's merge
            // that keep them where they are, must be a widening.
            let mut widenings: Vec<u32> = Vec::new();
            let mut seen: Vec<u32> = Vec::new();
            let mut todo = vec![r];
            while let Some(v) = todo.pop() {
                if seen.contains(&v) {
                    continue;
                }
                seen.push(v);
                if branched_on[v as usize] {
                    continue 'named;
                }
                for &u in &readers[v as usize] {
                    let me = V::Inst(v);
                    match &self.insts[u as usize].op {
                        &Op::Bin(Bin::And, a, b) if self.low_half_mask(if a == me { b } else { a }, true) => todo.push(u),
                        &Op::Bin(Bin::Or, a, b) if a != b && self.low_half_clear(if a == me { b } else { a }) => todo.push(u),
                        Op::Call(f, args)
                            if self.funcs[*f as usize].name == "dx.op.legacyF16ToF32" && args.len() == 2 && args[1] == me =>
                        {
                            if !widenings.contains(&u) {
                                widenings.push(u);
                            }
                        }
                        _ => continue 'named,
                    }
                }
            }
            if !widenings.is_empty() {
                sites.push((r, bits, widenings));
            }
        }
        if sites.is_empty() {
            return false;
        }
        let binary = {
            let ty = self.func_ty(i32t, vec![i32t; 3]);
            self.ptr(ty);
            self.function("dx.op.binary.i32", ty, Some(Attr::ReadNone), false)
        };
        let mut cut: Vec<Option<V>> = vec![None; n];
        for (r, bits, widenings) in sites {
            let Op::Call(widen, _) = self.insts[widenings[0] as usize].op else { unreachable!() };
            let b = block_of[r as usize];
            let at = self.blocks[b].body.iter().position(|&i| i == r).expect("the narrowing is in its block") + 1;
            let mut made: Vec<u32> = Vec::new();
            let mut push = |m: &mut Module, ty, op| {
                let i = m.insts.len() as u32;
                m.insts.push(Inst { ty, op });
                made.push(i);
                V::Inst(i)
            };
            let k = |m: &mut Module, v: u32| m.i32(v);
            let (i1, no_sign, k23) = (self.int(1), k(self, 0x7FFF_FFFF), k(self, 23));
            let a = push(self, i32t, Op::Bin(Bin::And, bits, no_sign));
            let e = push(self, i32t, Op::Bin(Bin::LShr, a, k23));
            // The bits to clear: 126 - e, from 13 (a normal half) to 24.
            let (umax, umin, lowest, highest) = (k(self, 39), k(self, 40), k(self, 102), k(self, 126 - dropped_bits()));
            let t = push(self, i32t, Op::Call(widen_id(binary), vec![umax, e, lowest]));
            let t = push(self, i32t, Op::Call(widen_id(binary), vec![umin, t, highest]));
            let k126 = k(self, 126);
            let d = push(self, i32t, Op::Bin(Bin::Sub, k126, t));
            let ones = k(self, u32::MAX);
            let mask = push(self, i32t, Op::Bin(Bin::Shl, ones, d));
            let kept = push(self, i32t, Op::Bin(Bin::And, a, mask));
            // Below 2^-24: nothing.
            let (least, zero) = (k(self, 0x3380_0000), k(self, 0));
            let tiny = push(self, i1, Op::Cmp(pred::IULT, a, least));
            let kept = push(self, i32t, Op::Select(tiny, zero, kept));
            // 65504 at most; an infinity itself.
            let most = k(self, 0x477F_E000);
            let kept = push(self, i32t, Op::Call(widen_id(binary), vec![umin, kept, most]));
            let infinity = k(self, 0x7F80_0000);
            let special = push(self, i1, Op::Cmp(pred::IUGE, a, infinity));
            let kept = push(self, i32t, Op::Select(special, a, kept));
            let sign_bit = k(self, 0x8000_0000);
            let sign = push(self, i32t, Op::Bin(Bin::And, bits, sign_bit));
            let finite = push(self, i32t, Op::Bin(Bin::Or, kept, sign));
            let finite = push(self, f32t, Op::Cast(Cast::Bitcast, finite));
            // A NaN: the lowering's half of it, widened as the readers widen.
            let (k16, k13, high, payload) = (k(self, 16), k(self, 13), k(self, 0xFE00), k(self, 0x3FF));
            let top = push(self, i32t, Op::Bin(Bin::LShr, bits, k16));
            let top = push(self, i32t, Op::Bin(Bin::And, top, high));
            let low = push(self, i32t, Op::Bin(Bin::LShr, bits, k13));
            let low = push(self, i32t, Op::Bin(Bin::And, low, payload));
            let half = push(self, i32t, Op::Bin(Bin::Or, top, low));
            let code = k(self, 131);
            let widened = push(self, f32t, Op::Call(widen, vec![code, half]));
            let is_nan = push(self, i1, Op::Cmp(pred::IUGT, a, infinity));
            let value = push(self, f32t, Op::Select(is_nan, widened, finite));
            self.blocks[b].body.splice(at..at, made);
            for w in widenings {
                cut[w as usize] = Some(value);
            }
        }
        // The widenings' readers read the cut float.
        let swap = |v: V| match v {
            V::Inst(o) if (o as usize) < n => cut[o as usize].unwrap_or(v),
            _ => v,
        };
        for b in (0..self.blocks.len()).filter(|&b| reached[b]) {
            for k in 0..self.blocks[b].phis.len() + self.blocks[b].body.len() {
                let phis = self.blocks[b].phis.len();
                let i = if k < phis { self.blocks[b].phis[k] } else { self.blocks[b].body[k - phis] };
                map_operands(&mut self.insts[i as usize].op, &swap);
            }
        }
        true
    }
}

/// A function value's index.
fn widen_id(f: V) -> u32 {
    let V::Func(i) = f else { unreachable!("a declared function") };
    i
}

#[cfg(test)]
mod tests {
    use super::super::model::{Bench, half_to_f32, run};
    use super::*;

    /// `Lower::f16_bits` toward zero, on the bits.
    fn narrow_model(x: u32) -> u32 {
        let (sign, a) = (x >> 16 & 0x8000, x & 0x7FFF_FFFF);
        let mut normal = a.wrapping_sub(0x3800_0000) >> 13;
        if normal >= 0x7C00 {
            normal = 0x7BFF;
        }
        if a == 0x7F80_0000 {
            normal = 0x7C00;
        }
        let e = a >> 23;
        let s = 126u32.wrapping_sub(e).min(31);
        let mant = if e == 0 { 0 } else { a & 0x7F_FFFF | 0x80_0000 };
        let mut r = if a < 0x3880_0000 { mant >> s } else { normal };
        if a > 0x7F80_0000 {
            r = a >> 13 & 0x3FF | 0x7E00;
        }
        r | sign
    }

    /// The pass's form, on the bits (`cleared`: 13, or the control's 12).
    fn cut_model(x: u32, cleared: u32) -> u32 {
        let a = x & 0x7FFF_FFFF;
        if a > 0x7F80_0000 {
            return half_to_f32(x >> 16 & 0xFE00 | x >> 13 & 0x3FF);
        }
        let d = 126 - (a >> 23).clamp(102, 126 - cleared);
        let mut kept = if a < 0x3380_0000 { 0 } else { a & u32::MAX << d };
        kept = kept.min(0x477F_E000);
        if a >= 0x7F80_0000 {
            kept = a;
        }
        kept | x & 0x8000_0000
    }

    /// Every sign and exponent with the mantissas where an edge can fall: none, all, one
    /// bit, all below a bit, all from a bit up, all but one, a bit with the lowest and with
    /// the highest.
    fn cases() -> Vec<u32> {
        let mut xs = Vec::new();
        for sign in 0..2u32 {
            for e in 0..256u32 {
                let mut ms = vec![0, 1, 2, 3, 0x7F_FFFF, 0x7F_FFFE, 0x55_5555, 0x2A_AAAA];
                for b in 0..23 {
                    let bit = 1u32 << b;
                    ms.extend([bit, bit - 1, 0x7F_FFFF ^ (bit - 1), 0x7F_FFFF ^ bit, bit | 1, bit | 0x40_0000]);
                }
                xs.extend(ms.into_iter().map(|m| sign << 31 | e << 23 | m));
            }
        }
        xs
    }

    #[test]
    fn the_cut_is_the_narrowing_widened_by_cases() {
        let xs = cases();
        assert!(xs.len() > 70_000);
        for &x in &xs {
            assert_eq!(cut_model(x, 13), half_to_f32(narrow_model(x) & 0xFFFF), "{x:#010x}");
        }
        // The control: one bit fewer cleared is seen by the same cases.
        assert!(xs.iter().any(|&x| cut_model(x, 12) != half_to_f32(narrow_model(x) & 0xFFFF)));
    }

    /// All 2^32 floats (about a minute in a release build; run by name).
    #[test]
    #[ignore = "all 2^32 inputs: run by name, in release"]
    fn the_cut_is_the_narrowing_widened_for_every_float() {
        for x in 0..=u32::MAX {
            assert_eq!(cut_model(x, 13), half_to_f32(narrow_model(x) & 0xFFFF), "{x:#010x}");
        }
    }

    /// `Lower::f16_bits` toward zero, instruction for instruction, and its note.
    fn narrowing(f: &mut Bench, c: usize, float: V) -> V {
        let m = &mut f.m;
        let (i32t, k) = (m.int(32), |m: &mut Module, v: u32| m.i32(v));
        let x = m.cast(c, Cast::Bitcast, float, i32t);
        let (k13, k16, k31) = (k(m, 13), k(m, 16), k(m, 31));
        let t = m.bin(c, Bin::LShr, x, k16);
        let mask = k(m, 0x8000);
        let sign = m.bin(c, Bin::And, t, mask);
        let mask = k(m, 0x7FFF_FFFF);
        let a = m.bin(c, Bin::And, x, mask);
        let bias = k(m, 0x3800_0000);
        let rebased = m.bin(c, Bin::Sub, a, bias);
        let normal = m.bin(c, Bin::LShr, rebased, k13);
        let (inf, big) = (k(m, 0x7C00), k(m, 0x7BFF));
        let over = m.cmp(c, pred::IUGE, normal, inf);
        let normal = m.select(c, over, big, normal);
        let infinity = k(m, 0x7F80_0000);
        let is_inf = m.cmp(c, pred::EQ, a, infinity);
        let normal = m.select(c, is_inf, inf, normal);
        let k23 = k(m, 23);
        let e = m.bin(c, Bin::LShr, a, k23);
        let k126 = k(m, 126);
        let s = m.bin(c, Bin::Sub, k126, e);
        let far = m.cmp(c, pred::IUGT, s, k31);
        let s = m.select(c, far, k31, s);
        let (frac, hidden, zero) = (k(m, 0x7F_FFFF), k(m, 0x80_0000), k(m, 0));
        let mant = m.bin(c, Bin::And, a, frac);
        let mant = m.bin(c, Bin::Or, mant, hidden);
        let f32_denormal = m.cmp(c, pred::EQ, e, zero);
        let mant = m.select(c, f32_denormal, zero, mant);
        let den = m.bin(c, Bin::LShr, mant, s);
        let min_normal = k(m, 0x3880_0000);
        let small = m.cmp(c, pred::IULT, a, min_normal);
        let r = m.select(c, small, den, normal);
        let is_nan = m.cmp(c, pred::IUGT, a, infinity);
        let payload = m.bin(c, Bin::LShr, a, k13);
        let (low10, quiet) = (k(m, 0x3FF), k(m, 0x7E00));
        let payload = m.bin(c, Bin::And, payload, low10);
        let nan = m.bin(c, Bin::Or, payload, quiet);
        let r = m.select(c, is_nan, nan, r);
        let r = m.bin(c, Bin::Or, r, sign);
        m.note_half_toward_zero(r, float);
        r
    }

    /// A program as the lowering makes an interpolant: input 0 narrowed, merged into the
    /// low half of a register (input 1 its old value), read back through a mask and
    /// widened, the float shown; with `raw`, the register's bits are shown too.
    fn interpolant(raw: bool) -> Bench {
        let mut f = Bench::new();
        let (float, old) = (f.arg_f32(0, 0), f.arg_i32(0, 1));
        let half = narrowing(&mut f, 0, float);
        let (high, low) = (f.m.i32(0xFFFF_0000), f.m.i32(0xFFFF));
        let old = f.m.bin(0, Bin::And, old, high);
        let new = f.m.bin(0, Bin::And, half, low);
        let register = f.m.bin(0, Bin::Or, old, new);
        let read = f.m.bin(0, Bin::And, register, low);
        let (f32t, i32t) = (f.m.float(), f.m.int(32));
        let ty = f.m.func_ty(f32t, vec![i32t, i32t]);
        f.m.ptr(ty);
        let widen = f.m.function("dx.op.legacyF16ToF32", ty, Some(Attr::ReadNone), false);
        let code = f.m.i32(131);
        let wide = f.m.call(0, widen, vec![code, read]);
        f.show(0, wide);
        // (a second reader, of the register as it is: the merge is no mask)
        let again = f.m.call(0, widen, vec![code, register]);
        f.show(0, again);
        if raw {
            f.show(0, register);
        }
        f.m.terminate(0, Term::Ret);
        f
    }

    fn shown(f: &Bench, x: u32) -> Vec<(String, Vec<u64>)> {
        run(&f.m, &|name, _| if name == "arg.f32" { u64::from(x) } else { 0x1234_5678 })
    }

    fn narrowing_selects(f: &Bench) -> usize {
        f.count(&|m, i| matches!(m.insts[i as usize].op, Op::Select(..)))
    }

    #[test]
    fn an_interpolant_only_widened_is_cut_and_shows_the_same_bits() {
        let plain = interpolant(false);
        let mut f = interpolant(false);
        assert!(f.m.cut_halves());
        let effects = f.m.effects();
        f.m.drop_dead_insts(&effects);
        assert_eq!(narrowing_selects(&plain), 6);
        assert_eq!(narrowing_selects(&f), 3, "the narrowing is gone: the cut has three selects");
        assert!(f.count(&|_, _| true) < plain.count(&|_, _| true), "and the program is shorter");
        for x in cases() {
            let (a, b) = (shown(&plain, x), shown(&f, x));
            assert_eq!(a.len(), 2);
            assert_eq!(a, b, "{x:#010x}");
            assert_eq!(a[0].1[0], u64::from(half_to_f32(narrow_model(x) & 0xFFFF)), "the model is the lowering's narrowing: {x:#010x}");
        }
    }

    #[test]
    fn a_half_whose_bits_something_reads_stays() {
        let mut f = interpolant(true);
        let before = (f.m.insts.len(), f.m.blocks[0].body.clone());
        assert!(!f.m.cut_halves());
        assert_eq!((f.m.insts.len(), f.m.blocks[0].body.clone()), before);
    }

    /// The control: the same program cut one bit short must show another float somewhere.
    #[test]
    fn control_a_cut_one_bit_short_is_seen() {
        let plain = interpolant(false);
        let mut f = interpolant(false);
        BREAK.set(1);
        let did = f.m.cut_halves();
        BREAK.set(0);
        assert!(did);
        assert!(cases().into_iter().any(|x| shown(&plain, x) != shown(&f, x)));
    }
}
