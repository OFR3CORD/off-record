//! `LARP_ONE_WAVE_LDS` ([`crate::emit::one_wave_lds`], off by default): a compute group of
//! one host wave of 32 lanes (NVIDIA), where the console's compiler shares LDS between the
//! lanes of its one wave without barriers.
//!
//! Ported from larp-more-better 862f596 (`v0.7.0-experimental`, engine e6c0b95,
//! GPL-3.0-or-later), `crates/larp-shader/src/emit/lower.rs`: `one_wave_lds_meetings` (their
//! v0.6.2 groundwork, larp-frontier lineage 4d2ba45, "single-wave shared-memory merge
//! barriers"), `guarded_lds_fences`, `or_reductions_of`, `first_lane_broadcasts` and their
//! helpers; `candidate_loops` from their `emit/sites.rs`. The lowering that reads these is in
//! `Lower` (`lower.rs`: the block loop's meetings, and `ds`).
//!
//! - [`one_wave_lds_meetings`]: the host's lanes of one wave need not run in step (NVIDIA's
//!   threads are scheduled on their own), so where a lane region that writes LDS rejoins flow
//!   every lane runs and LDS is read later, the group meets (a group barrier).
//! - [`guarded_lds_fences`]: the same for an LDS write only some lanes make (a guard, not a
//!   branch) in flow every lane runs: the group meets before the next LDS access, or before
//!   the block's exit when the next access lies in a lane region.
//! - [`or_reductions_of`]: a dword the group's first thread sets to a constant, that lanes
//!   `ds_or_b32` into and read back in the same block: the read is the constant or-ed with a
//!   wave OR of what the lanes or-ed (`WaveActiveBitOr`), not a load.
//! - [`first_lane_broadcasts`]: LDS the lowest lane of EXEC stores in a branch of its own and
//!   the lanes read back after it: the read is that lane's register (`WaveReadLaneAt`).

use std::collections::{HashMap, HashSet};

use super::{LaneExit, LdsUse, Structured, lds_use, own_loop_tests};
use crate::gfx10::{Fields, Operand};
use crate::ir::{EXEC, Inst, Program, Reg, Value};
use crate::structure::{Atom, Bool};

/// Per block of `p`, a program with its sites substituted: whether it lies in a site's
/// candidate loop, the natural loop of a loop head P (the block holding a `Kind::Proceed`):
/// P and the blocks that reach P's back edges without passing P. Each lane goes around such
/// a loop on its own, as often as its query has candidates: no meeting there.
/// (larp-more-better 862f596, `emit/sites.rs`.)
fn candidate_loops(p: &Program) -> Vec<bool> {
    use super::super::sites::{Kind, Synthetic};
    let n = p.blocks.len();
    let mut inside = vec![false; n];
    let order = crate::ir::reverse_postorder(&p.blocks);
    let mut index = vec![usize::MAX; n];
    for (k, &b) in order.iter().enumerate() {
        index[b] = k;
    }
    for (h, block) in p.blocks.iter().enumerate() {
        let head = block.insts.iter().any(|i| Synthetic::of(&i.machine).is_some_and(|s| s.kind == Kind::Proceed));
        if !head || index[h] == usize::MAX {
            continue;
        }
        inside[h] = true;
        // (a back edge: from a block not before P in reverse postorder)
        let mut work: Vec<usize> =
            block.preds.iter().copied().filter(|&q| index[q] != usize::MAX && index[q] >= index[h]).collect();
        let mut seen = vec![false; n];
        while let Some(b) = work.pop() {
            if b == h || std::mem::replace(&mut seen[b], true) {
                continue;
            }
            inside[b] = true;
            work.extend(p.blocks[b].preds.iter().copied().filter(|&q| index[q] != usize::MAX));
        }
    }
    inside
}

fn successors(st: &Structured, b: usize) -> Vec<usize> {
    match st.exits[b] {
        LaneExit::Jump(t) => vec![t],
        LaneExit::Branch { taken, not_taken, .. } => vec![taken, not_taken],
        LaneExit::End | LaneExit::Indirect => Vec::new(),
    }
}

/// The lane regions of a program: blocks not in `all` joined with their neighbours not in
/// `all`, and per region whether it reads or writes LDS.
struct LdsRegions {
    of: Vec<usize>,
    reads: Vec<bool>,
    writes: Vec<bool>,
}

fn lds_regions(p: &Program, st: &Structured, all: &[bool]) -> LdsRegions {
    let n = st.exits.len();
    let mut region: Vec<usize> = (0..n).collect();
    fn find(region: &mut [usize], mut b: usize) -> usize {
        while region[b] != b {
            region[b] = region[region[b]];
            b = region[b];
        }
        b
    }
    for b in 0..n {
        for t in successors(st, b) {
            if !all[b] && !all[t] {
                let (x, y) = (find(&mut region, b), find(&mut region, t));
                region[x] = y;
            }
        }
    }
    let of: Vec<usize> = (0..n).map(|b| find(&mut region, b)).collect();
    let mut reads = vec![false; n];
    let mut writes = vec![false; n];
    for (b, block) in p.blocks.iter().enumerate().take(n) {
        if all[b] {
            continue;
        }
        for i in &block.insts {
            let name = i.name();
            if !matches!(i.fields, Fields::Ds { .. }) || name.starts_with("ds_swizzle") || name.contains("permute") {
                continue;
            }
            if name.starts_with("ds_read") {
                reads[of[b]] = true;
            } else {
                writes[of[b]] = true;
            }
        }
    }
    LdsRegions { of, reads, writes }
}

/// Whether `inst` reads LDS: a read, or an atomic that returns the old value.
fn lds_reads(inst: &Inst) -> bool {
    let name = inst.name();
    match lds_use(inst) {
        LdsUse::Read => true,
        LdsUse::Write => {
            matches!(inst.fields, Fields::Ds { .. })
                && (name.contains("_rtn") || name.starts_with("ds_append") || name.starts_with("ds_consume"))
        }
        LdsUse::Barrier | LdsUse::None => false,
    }
}

/// Per IR block: whether the group meets at its start. A block every lane runs once (`all`
/// and not the test of a loop each lane leaves on its own) entered from a lane region that
/// writes LDS, from where LDS is read later, outside a candidate loop.
pub(in crate::emit) fn one_wave_lds_meetings(p: &Program, st: &Structured, all: Option<&[bool]>) -> Vec<bool> {
    let (Some(all), Some(tests)) = (all, own_loop_tests(st)) else {
        return Vec::new();
    };
    let n = st.exits.len();
    let once: Vec<bool> = (0..n).map(|b| all[b] && !tests[b]).collect();
    let regions = lds_regions(p, st, &once);
    let candidates = candidate_loops(p);
    let mut later: Vec<bool> = p.blocks[..n].iter().map(|blk| blk.insts.iter().any(lds_reads)).collect();
    let mut changed = true;
    while changed {
        changed = false;
        for b in (0..n).rev() {
            if !later[b] && successors(st, b).iter().any(|&t| later[t]) {
                later[b] = true;
                changed = true;
            }
        }
    }
    let mut meet = vec![false; n];
    for b in (0..n).filter(|&b| !once[b] && regions.writes[regions.of[b]]) {
        for t in successors(st, b) {
            if once[t] && later[t] && !candidates.get(t).copied().unwrap_or(false) {
                meet[t] = true;
            }
        }
    }
    meet
}

/// [`guarded_lds_fences`]: where the group meets after an LDS write only some lanes make.
#[derive(Default)]
pub(in crate::emit) struct WaveFences {
    /// (block, instruction): before this LDS access.
    pub(in crate::emit) before: HashSet<(usize, usize)>,
    /// Per IR block: before its exit.
    pub(in crate::emit) exit: Vec<bool>,
}

/// The meetings after a guarded LDS write in a block every lane runs once: before the next
/// LDS access of such a block, or before the exit to a lane region that accesses LDS. None
/// where a program barrier or a meeting of [`one_wave_lds_meetings`] (`meet`) lies between.
pub(in crate::emit) fn guarded_lds_fences(
    p: &Program,
    st: &Structured,
    all: Option<&[bool]>,
    meet: &[bool],
) -> WaveFences {
    let (Some(all), Some(tests)) = (all, own_loop_tests(st)) else {
        return WaveFences::default();
    };
    let n = st.exits.len();
    let candidates = candidate_loops(p);
    let once: Vec<bool> = (0..n).map(|b| all[b] && !tests[b]).collect();
    let fenced: Vec<bool> = (0..n).map(|b| once[b] && !candidates.get(b).copied().unwrap_or(false)).collect();
    let regions = lds_regions(p, st, &once);
    let accesses = |t: usize| !once[t] && (regions.reads[regions.of[t]] || regions.writes[regions.of[t]]);
    let mut fences = WaveFences { before: HashSet::new(), exit: vec![false; n] };
    let mut dirty_in = vec![false; n];
    let mut changed = true;
    while changed {
        changed = false;
        for b in 0..n {
            let mut dirty = dirty_in[b] && !meet.get(b).copied().unwrap_or(false);
            if fenced[b] {
                for (i, inst) in p.blocks[b].insts.iter().enumerate() {
                    let used = lds_use(inst);
                    match used {
                        LdsUse::Barrier => dirty = false,
                        LdsUse::Read | LdsUse::Write => {
                            if dirty {
                                fences.before.insert((b, i));
                            }
                            dirty = used == LdsUse::Write && st.guards[b][i].is_some();
                        }
                        LdsUse::None => {}
                    }
                }
                if dirty && successors(st, b).into_iter().any(accesses) {
                    fences.exit[b] = true;
                    dirty = false;
                }
            }
            for t in successors(st, b) {
                if dirty && !dirty_in[t] {
                    dirty_in[t] = true;
                    changed = true;
                }
            }
        }
    }
    fences
}

fn value_defs(p: &Program) -> HashMap<Value, (usize, usize)> {
    let mut defs = HashMap::new();
    for (b, blk) in p.blocks.iter().enumerate() {
        for (i, inst) in blk.insts.iter().enumerate() {
            for &(_, v) in &inst.writes {
                defs.insert(v, (b, i));
            }
        }
    }
    defs
}

/// [`or_reductions_of`]: LDS reads that are a wave OR, and the ORs that make it.
#[derive(Default)]
pub(in crate::emit) struct OrReductions {
    /// (block, instruction) of a `ds_read_b32`: its dword and the constant the first thread
    /// set it to.
    pub(in crate::emit) reads: HashMap<(usize, usize), (u32, u32)>,
    /// (block, instruction) of a `ds_or_b32`: its dword, and whether it is the block's first
    /// OR of that dword.
    pub(in crate::emit) ors: HashMap<(usize, usize), (u32, bool)>,
}

/// The `ds_read_b32`s of one dword after `ds_or_b32`s of it in the same block, outside loops,
/// where the only other write of the dword is the group's first thread's constant in the
/// entry block. `threads`: the group's size; `init_dwords`: the title's LDS (the first
/// thread's write); `dwords`: the dwords a read may name.
pub(in crate::emit) fn or_reductions_of(
    p: &Program,
    st: &Structured,
    threads: [u32; 3],
    init_dwords: u32,
    dwords: u32,
) -> OrReductions {
    let mut found = OrReductions::default();
    let defs = value_defs(p);
    let mut writes: Vec<((usize, usize), Option<Vec<u32>>, bool)> = Vec::new();
    for (b, blk) in p.blocks.iter().enumerate() {
        for (i, inst) in blk.insts.iter().enumerate() {
            if lds_use(inst) != LdsUse::Write {
                continue;
            }
            let plain_or = inst.name() == "ds_or_b32" && matches!(inst.fields, Fields::Ds { dst: None, .. });
            let slots = if plain_or {
                ds_dwords(p, st, &defs, (b, i), "ds_or", dwords)
            } else {
                ds_dwords(p, st, &defs, (b, i), "ds_write", dwords)
            };
            writes.push(((b, i), slots, plain_or));
        }
    }
    let in_loop = |from: usize| {
        let mut seen = vec![false; p.blocks.len()];
        let mut open: Vec<usize> = p.blocks[from].exit.successors().to_vec();
        while let Some(b) = open.pop() {
            if b == from {
                return true;
            }
            if !std::mem::replace(&mut seen[b], true) {
                open.extend(p.blocks[b].exit.successors());
            }
        }
        false
    };
    for (b, blk) in p.blocks.iter().enumerate().skip(1) {
        for (r, inst) in blk.insts.iter().enumerate() {
            if inst.name() != "ds_read_b32" {
                continue;
            }
            let Some(&[slot]) = ds_dwords(p, st, &defs, (b, r), "ds_read", dwords).as_deref() else {
                continue;
            };
            let ors: Vec<usize> = writes
                .iter()
                .filter(|&&((wb, wi), ref slots, plain_or)| {
                    wb == b && wi < r && plain_or && slots.as_deref() == Some(&[slot])
                })
                .map(|&((_, wi), _, _)| wi)
                .collect();
            let others: Vec<(usize, usize)> = writes
                .iter()
                .filter(|&&((wb, wi), ref slots, _)| {
                    !(wb == b && ors.contains(&wi)) && slots.as_ref().is_none_or(|s| s.contains(&slot))
                })
                .map(|&(at, _, _)| at)
                .collect();
            let [(0, init)] = others[..] else {
                continue;
            };
            if ors.is_empty() || in_loop(b) || in_loop(0) {
                continue;
            }
            let Some(k) = first_thread_constants(p, threads, init_dwords, 0, init)
                .and_then(|c| c.into_iter().find(|&(bytes, _)| bytes / 4 == slot).map(|(_, k)| k))
            else {
                continue;
            };
            found.reads.insert((b, r), (slot, k));
            for (n, &i) in ors.iter().enumerate() {
                found.ors.insert((b, i), (slot, n == 0));
            }
        }
    }
    found
}

/// The LDS reads after a branch only the lowest lane of EXEC takes, which stores registers to
/// constant dwords there: per read, the block whose branch it is. Each lane's register already
/// held the value the lowest lane stored (where it came from), so the read is that lane's
/// register. Not in a console wave64 program.
pub(in crate::emit) fn first_lane_broadcasts(p: &Program, st: &Structured, dwords: u32) -> HashMap<(usize, usize), usize> {
    let mut found = HashMap::new();
    if p.wave64 {
        return found;
    }
    let defs = value_defs(p);
    for b in 0..st.exits.len() {
        let [one, two] = p.blocks[b].preds[..] else {
            continue;
        };
        for (w, x) in [(one, two), (two, one)] {
            if !first_lane_branch(p, st, &defs, w, x, b) {
                continue;
            }
            let Some(stored) = constant_stores(p, st, &defs, x, dwords) else {
                continue;
            };
            for (i, inst) in p.blocks[b].insts.iter().enumerate() {
                match lds_use(inst) {
                    LdsUse::Read if broadcast_read(p, st, &defs, (b, i), x, &stored, dwords) => {
                        found.insert((b, i), w);
                    }
                    LdsUse::Read | LdsUse::None => {}
                    LdsUse::Write | LdsUse::Barrier => break,
                }
            }
        }
    }
    found
}

/// Whether `w` branches to `x` (whose only way on is `b`) for the lowest lane of EXEC alone,
/// and past it to `b` for the others.
fn first_lane_branch(p: &Program, st: &Structured, defs: &HashMap<Value, (usize, usize)>, w: usize, x: usize, b: usize) -> bool {
    if p.blocks[x].preds != [w] || st.exits[x] != LaneExit::Jump(b) || st.wide.contains(&w) || st.left.contains_key(&w) {
        return false;
    }
    let LaneExit::Branch { when, taken, not_taken } = st.exits[w] else {
        return false;
    };
    let Some((Atom::Lane(c), lo, hi)) = st.bools.node(when) else {
        return false;
    };
    (taken, not_taken) == (b, x) && (lo, hi) == (Bool::TRUE, Bool::FALSE) && lowest_lane_test(p, st, defs, w, c)
}

/// Whether `c` is `v_cmp_eq_u32 0, v_mbcnt_lo_u32_b32(exec_lo, 0)` in `w`, both unguarded and
/// with the same EXEC: the lowest lane of EXEC.
fn lowest_lane_test(p: &Program, st: &Structured, defs: &HashMap<Value, (usize, usize)>, w: usize, c: Value) -> bool {
    let plain = |v: &crate::gfx10::Valu| v.dpp.is_none() && v.sdwa.is_none() && v.neg == 0 && v.abs == 0;
    let zero = |o: &Operand| matches!(*o, Operand::Const(k) if crate::resource::inline(k) == Some(0));
    let Some(&(cb, ci)) = defs.get(&c) else {
        return false;
    };
    let cmp = &p.blocks[cb].insts[ci];
    let Fields::Valu(cv) = &cmp.fields else {
        return false;
    };
    if cb != w || !matches!(cmp.name(), "v_cmp_eq_u32" | "v_cmpx_eq_u32") || !plain(cv) || st.guards[cb][ci].is_some() {
        return false;
    }
    let counted = match cv.src.as_slice() {
        [z, Operand::Vector { reg, .. }] | [Operand::Vector { reg, .. }, z] if zero(z) => cmp.read(Reg::V(*reg)),
        _ => None,
    };
    let Some(&(mb, mi)) = counted.and_then(|m| defs.get(&m)) else {
        return false;
    };
    let mbcnt = &p.blocks[mb].insts[mi];
    let Fields::Valu(mv) = &mbcnt.fields else {
        return false;
    };
    let exec = mbcnt.read(Reg::S(EXEC));
    mb == w
        && mi < ci
        && mbcnt.name() == "v_mbcnt_lo_u32_b32"
        && plain(mv)
        && matches!(mv.src.as_slice(), [Operand::Scalar { code: EXEC, dwords: 1 }, z] if zero(z))
        && st.guards[mb][mi].is_none()
        && exec.is_some()
        && exec == cmp.read(Reg::S(EXEC))
}

/// (byte offset, dwords) per element of a DS access `op` (`ds_read`, `ds_write`, `ds_or`).
fn ds_elements(inst: &Inst, op: &str) -> Option<Vec<(u32, u32)>> {
    let Fields::Ds { offset0, offset1, .. } = &inst.fields else {
        return None;
    };
    let name = inst.name();
    let rest = name.strip_prefix(op)?;
    let width = match name.rsplit('_').next() {
        Some("b64") => 2,
        Some("b96") => 3,
        Some("b128") => 4,
        _ => 1,
    };
    if rest.starts_with('2') {
        let scale = 4 * width * if name.contains("st64") { 64 } else { 1 };
        Some(vec![(u32::from(*offset0) * scale, width), (u32::from(*offset1) * scale, width)])
    } else if matches!(rest, "_b32" | "_b64" | "_b96" | "_b128") {
        Some(vec![(u32::from(*offset0) | u32::from(*offset1) << 8, width)])
    } else {
        None
    }
}

/// The dwords (below `dwords`) a DS access `op` at `(b, i)` touches, its address a constant.
fn ds_dwords(
    p: &Program,
    st: &Structured,
    defs: &HashMap<Value, (usize, usize)>,
    (b, i): (usize, usize),
    op: &str,
    dwords: u32,
) -> Option<Vec<u32>> {
    let inst = &p.blocks[b].insts[i];
    let Fields::Ds { addr: Some(Operand::Vector { reg, .. }), .. } = &inst.fields else {
        return None;
    };
    let base = lds_constant(p, st, &[], defs, inst.read(Reg::V(*reg))?, (b, i))?;
    let mut all = Vec::new();
    for (off, w) in ds_elements(inst, op)? {
        for k in 0..w {
            let at = base.checked_add(off)?.checked_add(4 * k)?;
            if at % 4 != 0 || at / 4 >= dwords {
                return None;
            }
            all.push(at / 4);
        }
    }
    Some(all)
}

/// Constant LDS byte address of VGPR `v` at `(b, i)`, if defined by a plain `v_mov_b32` of a
/// constant in an unguarded all-lane block or earlier in the same block under the same guard.
fn lds_constant(
    p: &Program,
    st: &Structured,
    all: &[bool],
    defs: &HashMap<Value, (usize, usize)>,
    v: Value,
    at: (usize, usize),
) -> Option<u32> {
    let &(db, di) = defs.get(&v)?;
    let d = p.blocks.get(db)?.insts.get(di)?;
    let Fields::Valu(vv) = &d.fields else { return None };
    if d.name() != "v_mov_b32" || vv.dpp.is_some() || vv.sdwa.is_some() || vv.abs != 0 || vv.neg != 0 {
        return None;
    }
    let k = match *vv.src.first()? {
        Operand::Const(c) => crate::resource::inline(c)?,
        Operand::Literal(x) => x,
        _ => return None,
    };
    let guard = |(b, i): (usize, usize)| st.guards.get(b).and_then(|g| g.get(i)).copied();
    let there = guard((db, di))?;
    let unguarded = there.is_none() && all.get(db).copied().unwrap_or(false);
    let same = db == at.0 && di < at.1 && Some(there) == guard(at);
    (unguarded || same).then_some(k)
}

/// What the unguarded LDS writes of block `x` store: the value of each dword, by dword.
fn constant_stores(
    p: &Program,
    st: &Structured,
    defs: &HashMap<Value, (usize, usize)>,
    x: usize,
    dwords: u32,
) -> Option<HashMap<u32, Value>> {
    let mut stored = HashMap::new();
    for (i, inst) in p.blocks[x].insts.iter().enumerate() {
        match lds_use(inst) {
            LdsUse::None | LdsUse::Read => continue,
            LdsUse::Barrier => return None,
            LdsUse::Write => {}
        }
        if st.guards[x][i].is_some() {
            return None;
        }
        let Fields::Ds { data, .. } = &inst.fields else {
            return None;
        };
        let slots = ds_dwords(p, st, defs, (x, i), "ds_write", dwords)?;
        let run = |reg: u8, n: usize| {
            (0..n).map(|k| u8::try_from(k).ok().and_then(|k| reg.checked_add(k))).collect::<Option<Vec<u8>>>()
        };
        let regs = match *data.as_slice() {
            [Operand::Vector { reg, .. }] => run(reg, slots.len())?,
            [Operand::Vector { reg: r0, .. }, Operand::Vector { reg: r1, .. }] => {
                [run(r0, slots.len() / 2)?, run(r1, slots.len() / 2)?].concat()
            }
            _ => return None,
        };
        for (slot, reg) in slots.into_iter().zip(regs) {
            stored.insert(slot, inst.read(Reg::V(reg))?);
        }
    }
    Some(stored)
}

/// Whether the LDS read at `(b, i)` reads only dwords `x` stored, into registers that held the
/// stored value already (or join it from `x`).
fn broadcast_read(
    p: &Program,
    st: &Structured,
    defs: &HashMap<Value, (usize, usize)>,
    (b, i): (usize, usize),
    x: usize,
    stored: &HashMap<u32, Value>,
    dwords: u32,
) -> bool {
    let inst = &p.blocks[b].insts[i];
    let Fields::Ds { dst: Some(Operand::Vector { reg: dst, .. }), .. } = &inst.fields else {
        return false;
    };
    let Some(slots) = ds_dwords(p, st, defs, (b, i), "ds_read", dwords) else {
        return false;
    };
    let from_x = p.blocks[b].preds.iter().position(|&q| q == x);
    slots.into_iter().enumerate().all(|(k, slot)| {
        let reg = u8::try_from(k).ok().and_then(|k| dst.checked_add(k));
        let (Some(&value), Some(old)) = (stored.get(&slot), reg.and_then(|r| inst.read(Reg::V(r)))) else {
            return false;
        };
        same_value(p, st, defs, old, value)
            || p.blocks[b].phis.iter().any(|phi| {
                phi.value == old
                    && from_x.and_then(|k| phi.args.get(k)).is_some_and(|&arg| same_value(p, st, defs, arg, value))
            })
    })
}

/// Whether `a` and `b` are one value, or plain unguarded moves of the same constant or register.
fn same_value(p: &Program, st: &Structured, defs: &HashMap<Value, (usize, usize)>, a: Value, b: Value) -> bool {
    let moved = |v: Value| -> Option<(Option<u32>, Option<Value>)> {
        let &(db, di) = defs.get(&v)?;
        let d = &p.blocks[db].insts[di];
        let Fields::Valu(x) = &d.fields else {
            return None;
        };
        if d.name() != "v_mov_b32"
            || x.dpp.is_some()
            || x.sdwa.is_some()
            || x.neg != 0
            || x.abs != 0
            || st.guards[db][di].is_some()
        {
            return None;
        }
        match *x.src.first()? {
            Operand::Const(c) => Some((Some(crate::resource::inline(c)?), None)),
            Operand::Literal(k) => Some((Some(k), None)),
            Operand::Scalar { code, dwords: 1 } => Some((None, Some(d.read(Reg::S(code))?))),
            Operand::Vector { reg, .. } => Some((None, Some(d.read(Reg::V(reg))?))),
            _ => None,
        }
    };
    a == b || moved(a).is_some_and(|x| moved(b) == Some(x))
}

/// The constant LDS stores of the `ds_write` at `(b, i)` the group's first thread alone makes
/// (EXEC set by `v_cmpx_eq_u32 0, <thread id>` before it; the id made of the thread inputs
/// `v0..v2` or-ed, every dimension over 1 among them): (byte address, value) per element, each
/// below `lds_dwords`. As `Lower::first_thread_init` finds them (Darner's port), as a free
/// function for [`or_reductions_of`].
fn first_thread_constants(p: &Program, threads: [u32; 3], lds_dwords: u32, b: usize, i: usize) -> Option<Vec<(u32, u32)>> {
    let insts = &p.blocks[b].insts;
    let Fields::Ds { addr, data, .. } = &insts[i].fields else {
        return None;
    };
    let addr = addr.as_ref();
    let elements = ds_elements(&insts[i], "ds_write")?;
    let j = (0..i).rev().find(|&j| insts[j].write(Reg::S(EXEC)).is_some())?;
    let Fields::Valu(cmp) = &insts[j].fields else { return None };
    if insts[j].name() != "v_cmpx_eq_u32" {
        return None;
    }
    let place = match cmp.src.as_slice() {
        [Operand::Const(128), Operand::Vector { reg, .. }] | [Operand::Vector { reg, .. }, Operand::Const(128)] => {
            insts[j].read(Reg::V(*reg))?
        }
        _ => return None,
    };
    let input = |v: Value| {
        p.inputs.iter().find(|i| i.1 == v).and_then(|i| match i.0 {
            Reg::V(c @ 0..=2) => u8::try_from(c).ok(),
            _ => None,
        })
    };
    let mut parts: Vec<u8> = Vec::new();
    let mut open = vec![place];
    while let Some(v) = open.pop() {
        if let Some(c) = input(v) {
            parts.push(c);
            continue;
        }
        let made = p.blocks.iter().flat_map(|blk| &blk.insts).find(|k| k.writes.iter().any(|w| w.1 == v))?;
        let Fields::Valu(or) = &made.fields else { return None };
        if made.name() != "v_or_b32" || or.sdwa.is_some() || or.dpp.is_some() {
            return None;
        }
        for op in &or.src {
            let Operand::Vector { reg, .. } = op else { return None };
            open.push(made.read(Reg::V(*reg))?);
        }
        if parts.len() + open.len() > 3 {
            return None;
        }
    }
    if (0..3u8).any(|c| threads[usize::from(c)] > 1 && !parts.contains(&c)) {
        return None;
    }
    let constant = |op: &Operand| -> Option<u32> {
        let Operand::Vector { reg, .. } = *op else { return None };
        let k = (j + 1..i).rev().find(|&k| insts[k].write(Reg::V(reg)).is_some())?;
        let Fields::Valu(mov) = &insts[k].fields else { return None };
        if insts[k].name() != "v_mov_b32" || mov.sdwa.is_some() || mov.dpp.is_some() {
            return None;
        }
        match mov.src.as_slice() {
            [Operand::Const(c)] => crate::resource::inline(*c),
            [Operand::Literal(x)] => Some(*x),
            _ => None,
        }
    };
    let at = constant(addr?)?;
    let mut out = Vec::new();
    for (e, &(off, w)) in elements.iter().enumerate() {
        if w != 1 {
            return None;
        }
        let bytes = at.checked_add(off)?;
        if bytes % 4 != 0 || bytes / 4 >= lds_dwords {
            return None;
        }
        out.push((bytes, constant(data.get(e)?)?));
    }
    Some(out)
}
