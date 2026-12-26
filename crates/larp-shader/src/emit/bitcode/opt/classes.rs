//! `LARP_CLASS_TESTS=1` (`emit::class_tests`): the console's float class test
//! (`v_cmp_class_f32`) for a mask of classes known at translation, as the tests that mask
//! asks for and no more ([`Module::float_class_test`]).
//!
//! The console's instruction takes a float and ten bits, one per class: signalling NaN,
//! quiet NaN, -infinity, -normal, -denormal, -0, +0, +denormal, +normal, +infinity; its
//! result is the bit of the float's class. The lowering computes the class's number (19
//! operations with the shift and the test of the bit) whatever the mask. The title asks
//! for one or two classes: of the sixteen pixel programs read on 2026-12-23, every mask
//! but one is 0x204, "an infinity", after a reciprocal; the other is 0x1F8, "finite".
//!
//! Read as an unsigned number, a float's bits fall into twelve ranges in a row, one class
//! each ([`RANGES`]); the bits without the sign into six. A mask is a set of ranges, so
//! the test is whether the bits lie in one of a few intervals: a compare for an interval
//! that is one number or touches an end of the numbers, a subtraction and a compare for
//! any other, an `or` between two. Of the forms that say the same ([`Plan::of`]: on the
//! bits or, where the mask asks the same of both signs, on the bits without the sign; the
//! set, or its one gap with the compare turned round) the one with the fewest operations
//! is emitted: 0x204 is `(x & 0x7FFFFFFF) == 0x7F800000`.
//!
//! Classes the value cannot have are not tested: where the bits come out of an `and` that
//! clears the sign, no negative class and no NaN with the sign set; where they are the
//! bits of an absolute value (`FAbs`), no negative number (a NaN's sign is not relied on:
//! a NaN is the same class with either sign). For those classes the mask's bits are set
//! whichever way makes the test shorter.
//!
//! Exact: the result is the mask's bit of the class for every float. No float operation is
//! added, removed or moved; the test reads the float's bits, as the lowering's does.

use super::super::{Bin, Cast, Module, Op, V, pred};

/// The classes' bits in the console's mask.
const S_NAN: u32 = 0;
const Q_NAN: u32 = 1;
const NEG_INF: u32 = 2;
const NEG_NORMAL: u32 = 3;
const NEG_DENORMAL: u32 = 4;
const NEG_ZERO: u32 = 5;
const POS_ZERO: u32 = 6;
const POS_DENORMAL: u32 = 7;
const POS_NORMAL: u32 = 8;
const POS_INF: u32 = 9;

/// The classes of an f32's bits read as an unsigned number: first, last, class.
const RANGES: [(u32, u32, u32); 12] = [
    (0x0000_0000, 0x0000_0000, POS_ZERO),
    (0x0000_0001, 0x007F_FFFF, POS_DENORMAL),
    (0x0080_0000, 0x7F7F_FFFF, POS_NORMAL),
    (0x7F80_0000, 0x7F80_0000, POS_INF),
    (0x7F80_0001, 0x7FBF_FFFF, S_NAN),
    (0x7FC0_0000, 0x7FFF_FFFF, Q_NAN),
    (0x8000_0000, 0x8000_0000, NEG_ZERO),
    (0x8000_0001, 0x807F_FFFF, NEG_DENORMAL),
    (0x8080_0000, 0xFF7F_FFFF, NEG_NORMAL),
    (0xFF80_0000, 0xFF80_0000, NEG_INF),
    (0xFF80_0001, 0xFFBF_FFFF, S_NAN),
    (0xFFC0_0000, 0xFFFF_FFFF, Q_NAN),
];

/// The negative classes of numbers, and for each the positive class of the same size.
const NEGATIVE: [(u32, u32); 4] = [(NEG_INF, POS_INF), (NEG_NORMAL, POS_NORMAL), (NEG_DENORMAL, POS_DENORMAL), (NEG_ZERO, POS_ZERO)];

/// What is known of the bits a class test reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Known {
    Nothing,
    /// The bits of an absolute value: no negative number (a NaN may have either sign).
    NoNegativeNumber,
    /// The sign bit is clear.
    SignClear,
}

/// A class test as intervals of the bits.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Plan {
    /// The intervals are of the bits without the sign (which `and` clears first, unless it
    /// is known clear).
    magnitude: bool,
    /// The test holds outside the one interval, not inside.
    outside: bool,
    /// First and last of each, in rising order, none next to another.
    intervals: Vec<(u32, u32)>,
}

impl Plan {
    /// The last number of the domain the intervals are of.
    fn top(&self) -> u32 {
        if self.magnitude { 0x7FFF_FFFF } else { u32::MAX }
    }

    /// The intervals of `ranges` (a prefix of [`RANGES`]) whose class is in `mask`.
    fn intervals(ranges: &[(u32, u32, u32)], mask: u32) -> Vec<(u32, u32)> {
        let mut out: Vec<(u32, u32)> = Vec::new();
        for &(first, last, class) in ranges {
            if mask >> class & 1 == 0 {
                continue;
            }
            match out.last_mut() {
                Some(prev) if prev.1.wrapping_add(1) == first => prev.1 = last,
                _ => out.push((first, last)),
            }
        }
        out
    }

    /// How many operations the plan takes where the sign is `known`.
    fn cost(&self, known: Known) -> usize {
        let top = self.top();
        let each: usize = self
            .intervals
            .iter()
            .map(|&(first, last)| if first == last || first == 0 || last == top { usize::from(!(first == 0 && last == top)) } else { 2 })
            .sum();
        each + self.intervals.len().saturating_sub(1) + usize::from(self.magnitude && known != Known::SignClear)
    }

    /// The shortest plan for `mask` over `ranges` ([`RANGES`]; a test may hand in others).
    fn of(ranges: &[(u32, u32, u32); 12], mask: u32, known: Known) -> Self {
        let mask = mask & 0x3FF;
        // The classes the value cannot have, set each way a shorter test may want them.
        let mut masks = vec![mask];
        if known != Known::Nothing {
            let numbers = NEGATIVE.iter().fold(0u32, |m, &(neg, _)| m | 1 << neg);
            let mirrored = NEGATIVE.iter().fold(mask & !numbers, |m, &(neg, pos)| m | (mask >> pos & 1) << neg);
            masks = vec![mirrored, mask & !numbers, mask | numbers];
        }
        let mut best: Option<(usize, Self)> = None;
        let mut offer = |plan: Self| {
            let cost = plan.cost(known);
            if best.as_ref().is_none_or(|b| cost < b.0) {
                best = Some((cost, plan));
            }
        };
        for &mask in &masks {
            let same_for_both_signs = NEGATIVE.iter().all(|&(neg, pos)| mask >> neg & 1 == mask >> pos & 1);
            for magnitude in [false, true] {
                if magnitude && !(same_for_both_signs || known == Known::SignClear) {
                    continue;
                }
                // (With the sign known clear, the bits are their own magnitude; with a NaN
                // of either sign possible, they are not.)
                if !magnitude && known == Known::SignClear {
                    continue;
                }
                let ranges = if magnitude { &ranges[..6] } else { &ranges[..] };
                let inside = Self::intervals(ranges, mask);
                let gaps = Self::intervals(ranges, !mask);
                if gaps.len() == 1 && inside.len() > 1 {
                    offer(Self { magnitude, outside: true, intervals: gaps });
                }
                offer(Self { magnitude, outside: false, intervals: inside });
            }
        }
        best.expect("the mask itself on the bits, or on the bits without a clear sign").1
    }

    /// Whether the test holds for the bits `x`.
    #[cfg(test)]
    fn holds(&self, x: u32) -> bool {
        let x = if self.magnitude { x & 0x7FFF_FFFF } else { x };
        self.intervals.iter().any(|&(first, last)| first <= x && x <= last) != self.outside
    }
}

impl Module {
    /// What is known of the sign of the bits `x`, from the instruction that makes them.
    fn class_known(&self, x: V) -> Known {
        let V::Inst(i) = x else { return Known::Nothing };
        match &self.insts[i as usize].op {
            &Op::Bin(Bin::And, a, b)
                if [a, b].iter().any(|&k| matches!(k, V::Const(_)) && self.int_value(k).is_some_and(|k| k as u32 & 0x8000_0000 == 0)) =>
            {
                Known::SignClear
            }
            &Op::Cast(Cast::Bitcast, V::Inst(f)) => match &self.insts[f as usize].op {
                Op::Call(func, args)
                    if self.funcs[*func as usize].name == "dx.op.unary.f32" && args.first().and_then(|&code| self.int_value(code)) == Some(6) =>
                {
                    Known::NoNegativeNumber
                }
                _ => Known::Nothing,
            },
            _ => Known::Nothing,
        }
    }

    /// Whether the class of the f32 whose bits are `x` (an `i32`) is among `mask`'s (bit k:
    /// class k, as `v_cmp_class_f32` numbers them), as an `i1` made at the end of `block`.
    pub(crate) fn float_class_test(&mut self, block: usize, x: V, mask: u32) -> V {
        let known = self.class_known(x);
        let plan = Plan::of(&RANGES, mask, known);
        self.class_plan(block, x, &plan, known)
    }

    fn class_plan(&mut self, block: usize, x: V, plan: &Plan, known: Known) -> V {
        let top = plan.top();
        let x = if plan.magnitude && known != Known::SignClear {
            let m = self.i32(0x7FFF_FFFF);
            self.bin(block, Bin::And, x, m)
        } else {
            x
        };
        let mut result: Option<V> = None;
        for &(first, last) in &plan.intervals {
            let test = if first == 0 && last == top {
                self.bool(!plan.outside)
            } else if first == last {
                let k = self.i32(first);
                self.cmp(block, if plan.outside { pred::NE } else { pred::EQ }, x, k)
            } else if first == 0 {
                let k = self.i32(last);
                self.cmp(block, if plan.outside { pred::IUGT } else { pred::IULE }, x, k)
            } else if last == top {
                let k = self.i32(first);
                self.cmp(block, if plan.outside { pred::IULT } else { pred::IUGE }, x, k)
            } else {
                let (k, span) = (self.i32(first), self.i32(last - first));
                let from = self.bin(block, Bin::Sub, x, k);
                self.cmp(block, if plan.outside { pred::IUGT } else { pred::IULE }, from, span)
            };
            result = Some(match result {
                Some(r) => self.bin(block, Bin::Or, r, test),
                None => test,
            });
        }
        // (No interval: no class asked; outside none: every class.)
        result.unwrap_or_else(|| self.bool(plan.outside))
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::Term;
    use super::super::model::{Bench, run};
    use super::*;

    /// The class of the bits `x`, as the lowering's full test numbers it (`lower.rs`,
    /// `compare`: the exponent, the mantissa, the quiet bit and the sign).
    fn class_of(x: u32) -> u32 {
        let (e, m, negative) = (x >> 23 & 0xFF, x & 0x7F_FFFF, x >> 31 != 0);
        if e == 0xFF && m != 0 {
            return if x & 0x40_0000 != 0 { Q_NAN } else { S_NAN };
        }
        let positive = if e == 0xFF {
            POS_INF
        } else if e != 0 {
            POS_NORMAL
        } else if m == 0 {
            POS_ZERO
        } else {
            POS_DENORMAL
        };
        if negative { 11 - positive } else { positive }
    }

    /// The lowering's full test, instruction for instruction (`lower.rs`, `compare`).
    fn full_test(m: &mut Module, c: usize, x: V, mask: V) -> V {
        let k = |m: &mut Module, v: u32| m.i32(v);
        let (k_exp, k_sign, k_emax, mant, quiet) = (k(m, 23), k(m, 31), k(m, 0xFF), k(m, 0x7F_FFFF), k(m, 0x40_0000));
        let e = m.bin(c, Bin::LShr, x, k_exp);
        let e = m.bin(c, Bin::And, e, k_emax);
        let mm = m.bin(c, Bin::And, x, mant);
        let neg = m.bin(c, Bin::LShr, x, k_sign);
        let zero = k(m, 0);
        let (e0, emax) = (m.cmp(c, pred::EQ, e, zero), m.cmp(c, pred::EQ, e, k_emax));
        let m0 = m.cmp(c, pred::EQ, mm, zero);
        let q = m.bin(c, Bin::And, x, quiet);
        let q = m.cmp(c, pred::NE, q, zero);
        let (normal, inf, zero_c, denorm) = (k(m, 8), k(m, 9), k(m, 6), k(m, 7));
        let t = m.select(c, m0, zero_c, denorm);
        let t = m.select(c, e0, t, normal);
        let t = m.select(c, emax, inf, t);
        let eleven = k(m, 11);
        let mirrored = m.bin(c, Bin::Sub, eleven, t);
        let is_neg = m.cmp(c, pred::NE, neg, zero);
        let t = m.select(c, is_neg, mirrored, t);
        let (one, snan) = (k(m, 1), k(m, 0));
        let nan_class = m.select(c, q, one, snan);
        let yes = m.bool(true);
        let nan = m.bin(c, Bin::Xor, m0, yes);
        let nan = m.bin(c, Bin::And, nan, emax);
        let t = m.select(c, nan, nan_class, t);
        let bit = m.bin(c, Bin::LShr, mask, t);
        let bit = m.bin(c, Bin::And, bit, one);
        m.cmp(c, pred::NE, bit, zero)
    }

    /// Bits at and beside both ends of every class's range, and inside it: where a test
    /// made of intervals with those ends can differ from the class, it differs here (both
    /// are constant between two ends).
    fn cases() -> Vec<u32> {
        let mut xs = Vec::new();
        for &(first, last, _) in &RANGES {
            for x in [first, first.wrapping_add(1), first / 2 + last / 2, last.wrapping_sub(1), last, first.wrapping_sub(1), last.wrapping_add(1)] {
                xs.push(x);
            }
        }
        // (and a few of no particular place: 1.0, -1.0, 65504.0, a small denormal, pi)
        xs.extend([0x3F80_0000, 0xBF80_0000, 0x477F_E000, 0x0000_0400, 0x4049_0FDB, 0x7FA0_0000, 0xFFE0_0001]);
        xs
    }

    /// Whether bits `x` can be what a class test reads where `known` holds.
    fn possible(known: Known, x: u32) -> bool {
        match known {
            Known::Nothing => true,
            Known::NoNegativeNumber => x >> 31 == 0 || matches!(class_of(x), S_NAN | Q_NAN),
            Known::SignClear => x >> 31 == 0,
        }
    }

    /// The first mask, sign knowledge and bits for which the plan over `ranges` is not the
    /// mask's bit of the class.
    fn first_wrong(ranges: &[(u32, u32, u32); 12]) -> Option<(u32, Known, u32)> {
        for mask in 0..1024 {
            for known in [Known::Nothing, Known::NoNegativeNumber, Known::SignClear] {
                let plan = Plan::of(ranges, mask, known);
                for x in cases() {
                    if possible(known, x) && plan.holds(x) != (mask >> class_of(x) & 1 != 0) {
                        return Some((mask, known, x));
                    }
                }
            }
        }
        None
    }

    #[test]
    fn every_mask_is_the_bit_of_the_class_at_every_end_of_every_range() {
        assert_eq!(first_wrong(&RANGES), None);
        // The ranges are the classes: in a row, nothing between two, all of the bits.
        assert_eq!((RANGES[0].0, RANGES[11].1), (0, u32::MAX));
        for pair in RANGES.windows(2) {
            assert_eq!(pair[0].1 + 1, pair[1].0);
        }
        for &(first, last, class) in &RANGES {
            assert!(first <= last);
            for x in [first, first / 2 + last / 2, last] {
                assert_eq!(class_of(x), class, "{x:#010x}");
            }
        }
    }

    /// The control: with the infinity's range one too long, or the denormals one too
    /// short, the same walk over the cases must find a wrong answer.
    #[test]
    fn control_a_range_one_off_is_seen() {
        let mut long_inf = RANGES;
        long_inf[3].1 += 1;
        long_inf[4].0 += 1;
        assert!(first_wrong(&long_inf).is_some());
        let mut short_denormal = RANGES;
        short_denormal[7].1 -= 1;
        short_denormal[8].0 -= 1;
        assert!(first_wrong(&short_denormal).is_some());
    }

    /// A module that shows the short test and the lowering's full test of `arg.i32(0)`
    /// (read through `and 0x7FFFFFFF` where `clear`), and how many instructions the short
    /// one took.
    fn both(mask: u32, clear: bool) -> (Bench, usize) {
        let mut f = Bench::new();
        let mut x = f.arg_i32(0, 0);
        if clear {
            let m = f.m.i32(0x7FFF_FFFF);
            x = f.m.bin(0, Bin::And, x, m);
        }
        let before = f.m.blocks[0].body.len();
        let short = f.m.float_class_test(0, x, mask);
        let took = f.m.blocks[0].body.len() - before;
        let k = f.m.i32(mask);
        let full = full_test(&mut f.m, 0, x, k);
        f.show(0, short);
        f.show(0, full);
        f.m.terminate(0, Term::Ret);
        (f, took)
    }

    #[test]
    fn the_emitted_test_is_the_lowerings_full_test_for_every_mask() {
        let mut most = 0;
        for mask in 0..1024u32 {
            for clear in [false, true] {
                let (f, took) = both(mask, clear);
                most = most.max(took);
                for x in cases() {
                    let shown = run(&f.m, &|_, _| u64::from(x));
                    assert_eq!(shown.len(), 2);
                    assert_eq!(shown[0].1, shown[1].1, "mask {mask:#x}, sign clear {clear}, bits {x:#010x}");
                    let read = if clear { x & 0x7FFF_FFFF } else { x };
                    assert_eq!(shown[1].1[0], u64::from(mask >> class_of(read) & 1), "the full test is the class's bit");
                }
            }
        }
        // (The full test is 19 operations without the shift and the test of the bit.)
        assert!(most < 19, "no mask takes as many as the full test: {most}");
    }

    #[test]
    fn the_titles_masks_take_two_operations() {
        // "an infinity": on the bits without the sign, one compare.
        let (f, took) = both(0x204, false);
        assert_eq!(took, 2);
        let made: Vec<&Op> = f.m.blocks[0].body[1..3].iter().map(|&i| &f.m.insts[i as usize].op).collect();
        assert!(matches!(made[0], Op::Bin(Bin::And, ..)) && matches!(made[1], Op::Cmp(pred::EQ, ..)), "{made:?}");
        // "finite" (0x1F8): below the infinity.
        assert_eq!(both(0x1F8, false).1, 2);
        // with the sign clear already, the compare alone; "a NaN" too.
        assert_eq!(both(0x204, true).1, 1);
        assert_eq!(both(0x003, false).1, 2);
        // no class and every class: a constant.
        assert_eq!(both(0, false).1, 0);
        assert_eq!(both(0x3FF, false).1, 0);
    }

    #[test]
    fn an_absolute_value_has_no_negative_number_but_a_nan_of_either_sign() {
        // "+infinity" alone of an absolute value: as "an infinity", without the `and`
        // only if the sign were known clear; a NaN with its sign set is no infinity.
        let plan = Plan::of(&RANGES, 1 << POS_INF, Known::NoNegativeNumber);
        assert!(plan.holds(0x7F80_0000) && !plan.holds(0xFFC0_0000) && !plan.holds(0x7FC0_0000) && !plan.holds(0x3F80_0000));
        assert_eq!(plan.cost(Known::NoNegativeNumber), 1, "{plan:?}");
        let alone = Plan::of(&RANGES, 1 << POS_INF, Known::Nothing);
        assert!(!alone.holds(0xFF80_0000), "with nothing known, -infinity is not +infinity");
    }
}
