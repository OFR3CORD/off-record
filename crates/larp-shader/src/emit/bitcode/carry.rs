//! A folded mesh shader's passes share what they read (`LARP_MESH_CARRY`).
//!
//! [`Module::fold_mesh_wave32`] runs the console's 64 to 128 lanes as 2 to 4 passes of one
//! loop on 32 host threads. Most of what a pass reads depends on neither the thread nor the
//! pass: the lists' words, the views' starts, the draw's constants, the meshlet's header.
//! Every pass reads it again. Such a read cannot move above the loop: most sit in blocks that
//! run conditionally, and a read the program never does may be at an address that is not
//! valid (a root view has no bound).
//!
//! So each such read stays in its block, is done by the first pass that reaches the block,
//! and its values go on to the later passes:
//!
//! ```text
//! B:      (phis, what came before the first such read)
//!         br done ? B.join : B.read
//! B.read: the reads, and what they need of B's own values
//!         br B.join
//! B.join: v = phi [read value, B.read], [value kept from an earlier pass, B]
//!         (the rest of B)
//! ```
//!
//! `done` is `pass != 0` where every branch on the way to B takes the same side in every
//! pass and lane (then a pass that reaches B means pass 0 reached it), and else a flag of
//! B's own that says whether an earlier pass of this thread went through B: a read that pass
//! 0 skipped and a later pass reaches is done then. Kept values and flags are SSA values:
//! phis at the loop's head and wherever paths that did and did not go through B meet.
//!
//! What may be kept: a read (`Effect::Reads`: buffer and texture loads, samples at explicit
//! levels) whose operands depend on neither the thread nor the pass, outside every loop of
//! the program's own (a read in a loop gives one value a round), with all its uses
//! `extractvalue`s in its block. The fold itself guarantees that the program writes no
//! memory (no stores, atomics, group-shared memory or barriers), so what a read gives cannot
//! change between passes.
//!
//! [`Carry::Safe`] is the plain move above the loop with nothing added, kept to what cannot
//! go wrong there. Everything that depends on neither the thread nor the pass and cannot
//! fault moves; a read moves if every pass does it anyway, or if it is a raw load through a
//! root view at an offset that is inside what the layer binds there whatever the draw
//! ([`Reach`]): proved from the offset's own arithmetic (a constant, or an index the
//! translation clamps), never assumed. Reads through the view heap behind a condition stay:
//! the index is clamped into the heap, but a slot the program would not have read may hold a
//! view of any kind, and a raw load through a texture's or a structure's descriptor is not
//! defined. What a moved read gives on a path no pass takes is never used: every use of a
//! value is behind the block that made it (a phi takes it only on an edge from behind that
//! block), and that block has not run.

use std::collections::{HashMap, HashSet};

use super::{Bin, Module, Op, Term, Ty, V, for_each_operand, map_operands, opt, pred, successors};

/// The loop [`Module::fold_mesh_wave32`] built.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MeshFold {
    /// The loop's head: the pass counter's phi and the lane's number in this pass.
    pub(crate) header: usize,
    /// Where every pass ends.
    pub(crate) latch: usize,
    /// The pass counter.
    pub(crate) iter: V,
    /// The thread's number in the group.
    pub(crate) lane: V,
    /// The lane's number in this pass (`lane + 32 * iter`).
    pub(crate) flat: V,
    pub(crate) passes: u32,
}

/// How the passes of a folded mesh shader share their reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Carry {
    /// Every pass reads for itself.
    Off,
    /// What depends on neither the thread nor the pass moves above the loop, a block's
    /// reads behind the block's own condition, worked out there for each of the thread's
    /// passes: a thread reads above the loop exactly what one of its passes would read.
    Guard,
    /// `pass != 0` where that is enough, a flag for a block elsewhere.
    Auto,
    /// A flag for every block.
    Flags,
    /// Not exact, for timing only: everything that depends on neither the thread nor the
    /// pass moves above the loop, reads included, whether the program gets to them or not.
    Hoist,
    /// [`Carry::Hoist`] kept to what is harmless above the loop (the module's notes): no
    /// condition, no phi and no select is added, and no read can leave what its view shows.
    Safe,
}

/// For [`Carry::Safe`]: the bytes the layer keeps readable from offset 0 of a root view,
/// whatever the draw binds there (`larp-gpu`'s `draw.rs`).
#[derive(Debug, Default, Clone)]
pub(crate) struct Reach {
    /// (register, space, class as in `dx.types.ResBind`: 0 a shader resource view, 2 a
    /// constant buffer view), and the bytes; [`Reach::BOUNDED`] for a view in a descriptor
    /// table, whose own size bounds every read.
    pub(crate) views: Vec<((u32, u32, u8), u32)>,
}

impl Reach {
    pub(crate) const BOUNDED: u32 = u32::MAX;

    fn of(&self, view: (u32, u32, u8)) -> Option<u32> {
        self.views.iter().find(|v| v.0 == view).map(|v| v.1)
    }
}

/// What [`Module::carry_mesh_fold_reads`] did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Carried {
    /// Reads in the loop (outside the program's own loops and in them).
    pub(crate) reads: usize,
    /// Reads now done once.
    pub(crate) kept: usize,
    /// Their values that go from pass to pass.
    pub(crate) values: usize,
    /// Blocks split.
    pub(crate) blocks: usize,
    /// Of them, blocks with a flag of their own.
    pub(crate) flags: usize,
    /// Phis added (the joins' included).
    pub(crate) phis: usize,
    /// Reads that depend on neither thread nor pass and stay: in a loop of the program's.
    pub(crate) in_loops: usize,
    /// The same, for another reason (a use that is not an `extractvalue` of its block).
    pub(crate) other: usize,
}

struct Slot {
    ty: Ty,
    /// The block whose end (and every block it dominates until the loop's head) has `def`.
    def_block: usize,
    def: V,
    /// The value before the first pass.
    init: V,
}

struct Ssa<'a> {
    m: &'a mut Module,
    preds: &'a [Vec<usize>],
    memo: HashMap<(usize, usize), V>,
    created: Vec<(u32, usize)>,
}

impl Ssa<'_> {
    /// The slot's value at the end of block `x`.
    fn read_out(&mut self, s: usize, slot: &Slot, x: usize) -> V {
        if x == slot.def_block {
            slot.def
        } else if x == 0 {
            slot.init
        } else {
            self.read_in(s, slot, x)
        }
    }

    /// The slot's value at the start of block `x` (Braun et al., "Simple and Efficient
    /// Construction of Static Single Assignment Form": a phi where paths meet, placed before
    /// its operands are looked up so that loops end).
    fn read_in(&mut self, s: usize, slot: &Slot, x: usize) -> V {
        if let Some(&v) = self.memo.get(&(s, x)) {
            return v;
        }
        let preds = self.preds;
        let v = if preds[x].len() == 1 {
            self.read_out(s, slot, preds[x][0])
        } else {
            let phi = self.m.phi(x, slot.ty);
            self.memo.insert((s, x), phi);
            let mut incoming: Vec<(V, usize)> = Vec::with_capacity(preds[x].len());
            for &p in &preds[x] {
                incoming.push((self.read_out(s, slot, p), p));
            }
            self.m.set_phi(phi, incoming);
            let V::Inst(id) = phi else { unreachable!() };
            self.created.push((id, x));
            phi
        };
        self.memo.insert((s, x), v);
        v
    }
}

impl Module {
    /// The `dx.op` code of instruction `i`, if it is such a call. (This file's own: the lane pairs'
    /// `dx_code` is a scoped source, keyed only for the programs that reach it, and this file is
    /// in every program's key.)
    fn call_code(&self, i: u32) -> Option<i64> {
        match &self.insts[i as usize].op {
            Op::Call(f, args) if self.funcs[*f as usize].name.starts_with("dx.op.") => args.first().and_then(|&a| self.int_value(a)),
            _ => None,
        }
    }

    /// Gives the signature elements that calls of the `dx.op` functions `named` (without their
    /// types) read or write the numbers `to` says, by the number each has; a call for an element
    /// with none is taken away (a store: the caller sees to it that no load names one).
    pub(crate) fn renumber_elements(&mut self, named: &[&str], to: &[Option<u32>]) {
        let mut gone = std::collections::HashSet::new();
        for i in 0..self.insts.len() {
            let Op::Call(f, args) = &self.insts[i].op else { continue };
            let name = self.funcs[*f as usize].name.strip_prefix("dx.op.").unwrap_or_default();
            if !named.contains(&name.split('.').next().unwrap_or_default()) {
                continue;
            }
            let id = args.get(1).and_then(|&a| self.int_value(a)).expect("an element's number is a constant");
            match to[id as usize] {
                Some(new) => {
                    let new = self.i32(new);
                    if let Op::Call(_, args) = &mut self.insts[i].op {
                        args[1] = new;
                    }
                }
                None => {
                    gone.insert(i as u32);
                }
            }
        }
        for block in &mut self.blocks {
            block.body.retain(|i| !gone.contains(i));
        }
    }

    /// See the module's notes. Does nothing to a module the fold did not fold.
    pub(crate) fn carry_mesh_fold_reads(&mut self, mode: Carry) -> Carried {
        self.carry_mesh_fold_reads_within(mode, &Reach::default())
    }

    /// [`Self::carry_mesh_fold_reads`], with what the layer keeps readable of the root views
    /// (only [`Carry::Safe`] asks).
    pub(crate) fn carry_mesh_fold_reads_within(&mut self, mode: Carry, reach: &Reach) -> Carried {
        let mut out = Carried::default();
        let Some(fold) = self.mesh_fold else {
            return out;
        };
        if mode == Carry::Off {
            return out;
        }
        let n = self.blocks.len();
        if n > 4096 {
            return out;
        }
        let Some(Term::CondBr(_, _, exit)) = self.blocks[fold.latch].term else {
            return out;
        };
        let reached = self.reached();
        let (rpo, preds, idom) = self.analyze();
        let body: Vec<bool> = (0..n).map(|b| reached[b] && b != 0 && b != fold.header && b != fold.latch && b != exit).collect();
        let effects = self.effects();

        // The fold's own conditions, once more: nothing in the loop writes memory, and no
        // block is entered twice from one branch (a phi there would need an entry an edge).
        for b in (0..n).filter(|&b| reached[b]) {
            if let Some(Term::CondBr(_, t, f)) = self.blocks[b].term
                && t == f
            {
                return out;
            }
            if !body[b] {
                continue;
            }
            for &i in &self.blocks[b].body {
                match &self.insts[i as usize].op {
                    Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => return out,
                    Op::Call(f, _) if self.class(&effects, i) == opt::Effect::Writes => {
                        let name = self.funcs[*f as usize].name.as_str();
                        let short = name.strip_prefix("dx.op.").unwrap_or(name);
                        if !(short == "emitIndices" || short.starts_with("storeVertexOutput") || short.starts_with("storePrimitiveOutput")) {
                            return out;
                        }
                    }
                    _ => {}
                }
            }
        }

        // Which body blocks reach which (by one edge or more, inside the loop's body).
        let words = n.div_ceil(64);
        let mut anc = vec![vec![0u64; words]; n];
        let mut changed = true;
        while changed {
            changed = false;
            for &b in &rpo {
                if !body[b] {
                    continue;
                }
                for &p in &preds[b] {
                    if !body[p] {
                        continue;
                    }
                    let mut add = anc[p].clone();
                    add[p / 64] |= 1 << (p % 64);
                    for (w, a) in anc[b].iter_mut().zip(&add) {
                        if *w | a != *w {
                            *w |= a;
                            changed = true;
                        }
                    }
                }
            }
        }
        let reaches = |anc: &[Vec<u64>], from: usize, to: usize| anc[to][from / 64] >> (from % 64) & 1 != 0;
        let in_loop: Vec<bool> = (0..n).map(|b| body[b] && reaches(&anc, b, b)).collect();

        // For a block with phis: the blocks whose branches choose the edge it is entered by
        // (those between its immediate dominator and itself, the dominator included).
        let mut region: Vec<Vec<usize>> = vec![Vec::new(); n];
        for b in (0..n).filter(|&b| body[b] && !self.blocks[b].phis.is_empty()) {
            let stop = idom[b];
            let mut seen = HashSet::new();
            let mut stack: Vec<usize> = preds[b].clone();
            while let Some(x) = stack.pop() {
                if !seen.insert(x) {
                    continue;
                }
                if x != stop && body[x] {
                    stack.extend(preds[x].iter().copied());
                }
            }
            region[b] = seen.into_iter().collect();
        }

        // What depends on the thread or the pass ("varies").
        let mut varies = vec![false; self.insts.len()];
        if let V::Inst(i) = fold.lane {
            varies[i as usize] = true;
        }
        for &i in self.blocks[fold.header].phis.iter().chain(&self.blocks[fold.header].body) {
            varies[i as usize] = true;
        }
        let cond_varies = |m: &Module, varies: &[bool], b: usize| matches!(m.blocks[b].term, Some(Term::CondBr(V::Inst(c), _, _)) if varies[c as usize]);
        let mut changed = true;
        while changed {
            changed = false;
            for &b in &rpo {
                if !(body[b] || b == 0) {
                    continue;
                }
                let phi_choice = region[b].iter().any(|&y| cond_varies(&*self, &varies, y));
                for k in 0..self.blocks[b].phis.len() + self.blocks[b].body.len() {
                    let phis = self.blocks[b].phis.len();
                    let i = if k < phis { self.blocks[b].phis[k] } else { self.blocks[b].body[k - phis] };
                    if varies[i as usize] {
                        continue;
                    }
                    let mut v = k < phis && phi_choice;
                    for_each_operand(&self.insts[i as usize].op, |o| {
                        if let V::Inst(x) = o {
                            v |= varies[x as usize];
                        }
                    });
                    v |= match &self.insts[i as usize].op {
                        Op::Call(..) => {
                            let code = self.call_code(i);
                            let class = self.class(&effects, i);
                            matches!(code, Some(93 | 95 | 96)) || class == opt::Effect::Writes || (class == opt::Effect::Lanes && code != Some(118))
                        }
                        Op::Load(_) => self.class(&effects, i) != opt::Effect::Pure,
                        Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => true,
                        _ => false,
                    };
                    if v {
                        varies[i as usize] = true;
                        changed = true;
                    }
                }
            }
        }

        // Where each instruction is, and which have a use that is not an `extractvalue` of
        // their own block.
        let mut home = vec![usize::MAX; self.insts.len()];
        for b in (0..n).filter(|&b| reached[b]) {
            for &i in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                home[i as usize] = b;
            }
        }
        let mut other_use = vec![false; self.insts.len()];
        for b in (0..n).filter(|&b| reached[b]) {
            for &i in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                let extract = matches!(self.insts[i as usize].op, Op::Extract(..));
                for_each_operand(&self.insts[i as usize].op, |o| {
                    if let V::Inst(x) = o
                        && !(extract && home[x as usize] == b)
                    {
                        other_use[x as usize] = true;
                    }
                });
            }
            if let Some(Term::CondBr(V::Inst(c), _, _)) = self.blocks[b].term {
                other_use[c as usize] = true;
            }
        }
        let is_read = |m: &Module, i: u32| matches!(m.insts[i as usize].op, Op::Call(..)) && m.class(&effects, i) == opt::Effect::Reads;

        if mode == Carry::Guard {
            return self.guard_mesh_fold(fold, &rpo, &idom, &body, &in_loop, &anc, &varies, &other_use, &effects);
        }
        if mode == Carry::Safe {
            return self.safe_mesh_fold(fold, &rpo, &idom, &body, &in_loop, &anc, &varies, &effects, reach);
        }
        if mode == Carry::Hoist {
            let mut above: HashSet<u32> = self.blocks[0].body.iter().copied().collect();
            for &b in &rpo {
                if !body[b] {
                    continue;
                }
                let all = std::mem::take(&mut self.blocks[b].body);
                let mut stay = Vec::with_capacity(all.len());
                for i in all {
                    let read = is_read(&*self, i);
                    out.reads += usize::from(read);
                    let class = self.class(&effects, i);
                    let mut ok = !varies[i as usize] && (class == opt::Effect::Pure || read || self.call_code(i) == Some(118));
                    for_each_operand(&self.insts[i as usize].op, |o| {
                        if let V::Inst(x) = o {
                            ok &= above.contains(&x);
                        }
                    });
                    if ok {
                        self.blocks[0].body.push(i);
                        above.insert(i);
                        out.kept += usize::from(read);
                    } else {
                        stay.push(i);
                    }
                }
                self.blocks[b].body = stay;
            }
            return out;
        }

        // The blocks to split, with their reads.
        struct Plan {
            b: usize,
            read: usize,
            join: usize,
            flag: bool,
            /// Slot, the read's value in `read`, the phi in `join`.
            values: Vec<(usize, V, V)>,
        }
        // (Before any block is split: a split block's branch moves to its join.)
        let branch_varies: Vec<bool> = (0..n).map(|y| body[y] && cond_varies(&*self, &varies, y)).collect();
        let mut slots: Vec<Slot> = Vec::new();
        let mut plans: Vec<Plan> = Vec::new();
        let mut renamed: HashMap<u32, V> = HashMap::new();
        for b in 0..n {
            if !body[b] {
                continue;
            }
            // What of this block could be done again in its read block: a read to keep, or
            // a value without effects, made of such.
            let mut again: HashSet<u32> = HashSet::new();
            let mut keep: HashSet<u32> = HashSet::new();
            let mut first = None;
            for (k, &i) in self.blocks[b].body.iter().enumerate() {
                let read = is_read(&*self, i);
                out.reads += usize::from(read);
                if varies[i as usize] {
                    continue;
                }
                let class = self.class(&effects, i);
                let mut ok = class == opt::Effect::Pure || self.call_code(i) == Some(118) || (read && !other_use[i as usize]);
                for_each_operand(&self.insts[i as usize].op, |o| {
                    if let V::Inst(x) = o
                        && home[x as usize] == b
                        && !again.contains(&x)
                        && !self.blocks[b].phis.contains(&x)
                    {
                        ok = false;
                    }
                });
                if read && in_loop[b] {
                    out.in_loops += 1;
                } else if read && !ok {
                    out.other += 1;
                }
                if !ok {
                    continue;
                }
                again.insert(i);
                if read && !in_loop[b] {
                    keep.insert(i);
                    first.get_or_insert(k);
                }
            }
            let Some(first) = first else {
                continue;
            };
            let tail = self.blocks[b].body.split_off(first);
            let is_value = |m: &Module, i: u32| matches!(m.insts[i as usize].op, Op::Extract(V::Inst(x), _) if keep.contains(&x));
            // What the reads need of the block's own values behind the first read.
            let in_tail: HashSet<u32> = tail.iter().copied().collect();
            let mut needed: HashSet<u32> = HashSet::new();
            for &i in tail.iter().rev() {
                if keep.contains(&i) || needed.contains(&i) {
                    for_each_operand(&self.insts[i as usize].op, |o| {
                        if let V::Inst(x) = o
                            && in_tail.contains(&x)
                        {
                            needed.insert(x);
                        }
                    });
                }
            }
            let (read, join) = (self.new_block(), self.new_block());
            let mut clones: HashMap<u32, V> = HashMap::new();
            let mut values = Vec::new();
            for &i in &tail {
                let value = is_value(&*self, i);
                if !(keep.contains(&i) || needed.contains(&i) || value) {
                    continue;
                }
                let mut op = self.insts[i as usize].op.clone();
                map_operands(&mut op, |v| {
                    if let V::Inst(x) = *v
                        && let Some(&c) = clones.get(&x)
                    {
                        *v = c;
                    }
                });
                let ty = self.insts[i as usize].ty;
                let c = self.push(read, ty, op);
                clones.insert(i, c);
                if value {
                    let phi = self.phi(join, ty);
                    let init = self.undef(ty);
                    slots.push(Slot { ty, def_block: join, def: phi, init });
                    values.push((slots.len() - 1, c, phi));
                    renamed.insert(i, phi);
                }
            }
            let rest: Vec<u32> = tail.into_iter().filter(|&i| !keep.contains(&i) && !is_value(&*self, i)).collect();
            self.blocks[join].body = rest;
            self.blocks[join].term = self.blocks[b].term.take();
            self.terminate(read, Term::Br(join));
            for s in successors(self.blocks[join].term).iter().copied() {
                let phis = self.blocks[s].phis.clone();
                for p in phis {
                    if let Op::Phi(inc) = &mut self.insts[p as usize].op {
                        for (_, from) in inc.iter_mut() {
                            if *from == b {
                                *from = join;
                            }
                        }
                    }
                }
            }
            // A flag where a branch on the way here may go another way in another pass.
            let flag = mode == Carry::Flags || (0..n).any(|y| branch_varies[y] && reaches(&anc, y, b));
            out.kept += keep.len();
            out.values += values.len();
            out.blocks += 1;
            out.flags += usize::from(flag);
            plans.push(Plan { b, read, join, flag, values });
        }
        if plans.is_empty() {
            return out;
        }

        // The reads' values by their new names, everywhere.
        for b in 0..self.blocks.len() {
            let ids: Vec<u32> = self.blocks[b].phis.iter().chain(&self.blocks[b].body).copied().collect();
            for id in ids {
                map_operands(&mut self.insts[id as usize].op, |v| {
                    if let V::Inst(x) = *v
                        && let Some(&to) = renamed.get(&x)
                    {
                        *v = to;
                    }
                });
            }
            if let Some(Term::CondBr(ref mut c, _, _)) = self.blocks[b].term
                && let V::Inst(x) = *c
                && let Some(&to) = renamed.get(&x)
            {
                *c = to;
            }
        }

        // The branches, and the values kept from earlier passes.
        let mut later = None;
        for p in &plans {
            if p.flag {
                continue;
            }
            let zero = self.i32(0);
            let c = *later.get_or_insert_with(|| self.cmp(fold.header, pred::NE, fold.iter, zero));
            self.terminate(p.b, Term::CondBr(c, p.join, p.read));
        }
        // (The flagged blocks' ends come with their flags, below; until then they end
        // nowhere, so give them their two successors now for the predecessor lists.)
        let placeholder = self.bool(false);
        for p in plans.iter().filter(|p| p.flag) {
            self.terminate(p.b, Term::CondBr(placeholder, p.join, p.read));
        }
        let mut preds: Vec<Vec<usize>> = vec![Vec::new(); self.blocks.len()];
        let reached = self.reached();
        for b in (0..self.blocks.len()).filter(|&b| reached[b]) {
            for &s in successors(self.blocks[b].term).iter() {
                preds[s].push(b);
            }
        }
        let i1 = self.int(1);
        let (yes, no) = (self.bool(true), self.bool(false));
        let mut ssa = Ssa { m: &mut *self, preds: &preds, memo: HashMap::new(), created: Vec::new() };
        let mut roots: Vec<u32> = Vec::new();
        for p in &plans {
            if p.flag {
                slots.push(Slot { ty: i1, def_block: p.join, def: yes, init: no });
                let s = slots.len() - 1;
                let done = ssa.read_in(s, &slots[s], p.b);
                ssa.m.terminate(p.b, Term::CondBr(done, p.join, p.read));
            }
            for &(s, clone, phi) in &p.values {
                let before = ssa.read_in(s, &slots[s], p.b);
                ssa.m.set_phi(phi, vec![(clone, p.read), (before, p.b)]);
                let V::Inst(id) = phi else { unreachable!() };
                roots.push(id);
            }
        }
        let created = std::mem::take(&mut ssa.created);

        // Phis that choose between one value and themselves are that value.
        let mut same: HashMap<u32, V> = HashMap::new();
        let resolve = |same: &HashMap<u32, V>, mut v: V| {
            while let V::Inst(x) = v
                && let Some(&to) = same.get(&x)
            {
                v = to;
            }
            v
        };
        let mut changed = true;
        while changed {
            changed = false;
            for &(id, _) in &created {
                if same.contains_key(&id) {
                    continue;
                }
                let Op::Phi(inc) = &self.insts[id as usize].op else { unreachable!() };
                let mut only = None;
                let mut trivial = true;
                for &(v, _) in inc {
                    let v = resolve(&same, v);
                    if v == V::Inst(id) {
                        continue;
                    }
                    match only {
                        None => only = Some(v),
                        Some(o) if o == v => {}
                        Some(_) => trivial = false,
                    }
                }
                if trivial && let Some(v) = only {
                    same.insert(id, v);
                    changed = true;
                }
            }
        }
        // What is left and used, from the joins' phis and the flags' branches back.
        let mut live: HashSet<u32> = HashSet::new();
        let made: HashSet<u32> = created.iter().map(|c| c.0).collect();
        let mut stack: Vec<V> = Vec::new();
        for &id in &roots {
            if let Op::Phi(inc) = &self.insts[id as usize].op {
                stack.extend(inc.iter().map(|x| x.0));
            }
        }
        for p in plans.iter().filter(|p| p.flag) {
            if let Some(Term::CondBr(c, _, _)) = self.blocks[p.b].term {
                stack.push(c);
            }
        }
        while let Some(v) = stack.pop() {
            let V::Inst(x) = resolve(&same, v) else { continue };
            if made.contains(&x)
                && live.insert(x)
                && let Op::Phi(inc) = &self.insts[x as usize].op
            {
                stack.extend(inc.iter().map(|x| x.0));
            }
        }
        for &(id, b) in &created {
            if !live.contains(&id) {
                self.blocks[b].phis.retain(|&p| p != id);
            }
        }
        for &id in live.iter().chain(&roots) {
            map_operands(&mut self.insts[id as usize].op, |v| *v = resolve(&same, *v));
        }
        for p in plans.iter().filter(|p| p.flag) {
            if let Some(Term::CondBr(ref mut c, _, _)) = self.blocks[p.b].term {
                *c = resolve(&same, *c);
            }
        }
        out.phis = live.len() + roots.len();
        out
    }
}

/// How many operations deep [`Module::most`] looks.
const MOST_DEPTH: u32 = 8;

/// A block's condition above the loop: none (it always runs), or a bit for each pass.
#[derive(Clone)]
enum Guard {
    Always,
    Bits(Vec<V>),
}

impl Module {
    fn is_handle(&self, ty: Ty) -> bool {
        matches!(&self.types[ty.0 as usize], super::TypeDef::Struct(Some(n), _) if n == "dx.types.Handle")
    }

    fn is_scalar(&self, ty: Ty) -> bool {
        matches!(&self.types[ty.0 as usize], super::TypeDef::Int(_) | super::TypeDef::Half | super::TypeDef::Float | super::TypeDef::Double)
    }

    /// The most the 32-bit value `v` can be, from the arithmetic that makes it: constants,
    /// masks, the translation's clamps (`UMin`, `Ubfe`), shifts by constants, sums and
    /// products that cannot wrap. `u32::MAX` for anything else, and past `depth` operations
    /// ([`MOST_DEPTH`]: an offset's own few; the walk has no memory of what it has seen).
    fn most(&self, v: V, depth: u32) -> u64 {
        const ALL: u64 = u32::MAX as u64;
        let V::Inst(x) = v else {
            return self.int_k(v).map_or(ALL, |(bits, k)| if bits <= 32 { k } else { ALL });
        };
        if depth == 0 {
            return ALL;
        }
        let d = depth - 1;
        // A shift's count, if it is a constant below 32.
        let count = |m: &Module, by: V| m.int_k(by).map(|k| k.1).filter(|&k| k < 32);
        match &self.insts[x as usize].op {
            Op::Bin(op, a, b) => {
                let (most_a, most_b) = (self.most(*a, d), self.most(*b, d));
                match op {
                    // (A sum or product past 32 bits wraps to anything.)
                    Bin::Add => (most_a + most_b).min(ALL),
                    Bin::Mul => most_a.saturating_mul(most_b).min(ALL),
                    Bin::And => most_a.min(most_b),
                    Bin::Or | Bin::Xor => match most_a.max(most_b) {
                        0 => 0,
                        m => u64::MAX >> m.leading_zeros(),
                    },
                    Bin::Shl => count(self, *b).map_or(ALL, |k| (most_a << k).min(ALL)),
                    Bin::LShr => count(self, *b).map_or(most_a, |k| most_a >> k),
                    _ => ALL,
                }
            }
            Op::Select(_, t, f) => self.most(*t, d).max(self.most(*f, d)),
            Op::Call(_, args) => match (self.call_code(x), args.as_slice()) {
                // UMin(a, b), UMax(a, b).
                (Some(40), &[_, a, b]) => self.most(a, d).min(self.most(b, d)),
                (Some(39), &[_, a, b]) => self.most(a, d).max(self.most(b, d)),
                // Ubfe(width, offset, value): `width & 31` bits of the value.
                (Some(52), &[_, width, _, _]) => self.int_k(width).map_or(ALL, |(_, w)| (1u64 << (w & 31)) - 1),
                _ => ALL,
            },
            _ => ALL,
        }
    }

    /// The root view the handle `h` is of, as (register, space, class): one made from a
    /// binding of a single register, annotated or not. None for a handle from the view heap
    /// and for anything else.
    fn root_binding(&self, mut h: V) -> Option<(u32, u32, u8)> {
        for _ in 0..4 {
            let V::Inst(x) = h else { return None };
            let Op::Call(_, args) = &self.insts[x as usize].op else { return None };
            match self.call_code(x)? {
                // annotateHandle(handle, properties)
                216 => h = *args.get(1)?,
                // createHandleFromBinding({ first, last, space, class }, index, non-uniform)
                217 => {
                    let V::Const(c) = *args.get(1)? else { return None };
                    let super::Const::Aggregate(fields) = &self.consts[c as usize].1 else { return None };
                    let field = |k: usize| match self.consts[*fields.get(k)? as usize].1 {
                        super::Const::Int(x) => Some(x),
                        _ => None,
                    };
                    let (first, last, space, class) = (field(0)?, field(1)?, field(2)?, field(3)?);
                    if first != last || self.int_value(*args.get(2)?) != Some(first) {
                        return None;
                    }
                    return Some((u32::try_from(first).ok()?, u32::try_from(space).ok()?, u8::try_from(class).ok()?));
                }
                _ => return None,
            }
        }
        None
    }

    /// Whether the read `id` is harmless wherever it is done ([`Carry::Safe`]): a raw load
    /// or a constant buffer load through a root view, all of whose bytes lie inside what
    /// the layer keeps readable there ([`Reach`]) for every value its offset can take.
    fn harmless_read(&self, id: u32, reach: &Reach) -> bool {
        let Op::Call(_, args) = &self.insts[id as usize].op else { return false };
        let within = |view: Option<(u32, u32, u8)>, class: u8, end: Option<u64>| {
            let Some(view) = view.filter(|v| v.2 == class) else { return false };
            match reach.of(view) {
                Some(Reach::BOUNDED) => true,
                Some(bytes) => end.is_some_and(|end| end <= u64::from(bytes)),
                None => false,
            }
        };
        match (self.call_code(id), args.as_slice()) {
            // rawBufferLoad(handle, byte offset, element offset, mask, alignment): a raw
            // buffer's (no element offset), up to the last component its mask names.
            (Some(139), &[_, handle, at, element, mask, _]) => {
                if !matches!(element, V::Const(_)) || self.int_value(element).is_some() {
                    return false;
                }
                let Some(mask) = self.int_value(mask).map(|m| m as u64 & 15).filter(|&m| m != 0) else { return false };
                let bytes = 4 * u64::from(64 - mask.leading_zeros());
                within(self.root_binding(handle), 0, Some(self.most(at, MOST_DEPTH) + bytes))
            }
            // cbufferLoadLegacy(handle, register): the 16 bytes of a register named by a
            // constant; of a root constant buffer of ours also by one plus a number with a bound
            // (the rows it begins before its view, `USER_DIRECT_ROWS`: at most 15).
            (Some(59), &[_, handle, register]) => {
                let view = self.root_binding(handle);
                let row = match self.int_k(register) {
                    Some((_, row)) => Some(row),
                    None if view.is_some_and(|v| v.1 == crate::emit::shader::ROOT_CBV_SPACE) => Some(self.most(register, MOST_DEPTH)),
                    None => None,
                };
                within(view, 2, row.map(|row| 16 * row + 16))
            }
            _ => false,
        }
    }

    /// [`Carry::Safe`]. See the module's notes; the analysis is the caller's.
    #[allow(clippy::too_many_arguments)]
    fn safe_mesh_fold(
        &mut self,
        fold: MeshFold,
        rpo: &[usize],
        idom: &[usize],
        body: &[bool],
        in_loop: &[bool],
        anc: &[Vec<u64>],
        varies: &[bool],
        effects: &[opt::Effect],
        reach: &Reach,
    ) -> Carried {
        let mut out = Carried::default();
        let n = body.len();
        let reaches = |from: usize, to: usize| anc[to][from / 64] >> (from % 64) & 1 != 0;
        // The blocks every pass of every thread runs: the first, and from a block that is
        // one, a block all its ways lead to with no way out of the pass before it.
        let mut always = vec![false; n];
        for &b in rpo {
            if !body[b] {
                continue;
            }
            let i = idom[b];
            always[b] = if i == fold.header {
                matches!(self.blocks[fold.header].term, Some(Term::Br(first)) if first == b)
            } else if in_loop[b] || i >= n || !body[i] || in_loop[i] || !always[i] {
                false
            } else {
                match self.blocks[i].term {
                    Some(Term::Br(next)) => next == b,
                    Some(Term::CondBr(_, t, f)) => {
                        let leaves = |m: &Module, s: usize| {
                            let mut seen = HashSet::new();
                            let mut stack = vec![s];
                            while let Some(x) = stack.pop() {
                                if x == b || !seen.insert(x) {
                                    continue;
                                }
                                for &y in successors(m.blocks[x].term).iter() {
                                    if y >= n || !body[y] {
                                        return true;
                                    }
                                    stack.push(y);
                                }
                            }
                            false
                        };
                        let leads = |m: &Module, s: usize| s < n && body[s] && (s == b || reaches(s, b)) && !leaves(m, s);
                        leads(&*self, t) && leads(&*self, f)
                    }
                    _ => false,
                }
            };
        }
        let mut above: HashSet<u32> = self.blocks[0].body.iter().copied().collect();
        for &b in rpo {
            if !body[b] {
                continue;
            }
            let all = std::mem::take(&mut self.blocks[b].body);
            let mut stay = Vec::with_capacity(all.len());
            for id in all {
                let class = self.class(effects, id);
                let read = matches!(self.insts[id as usize].op, Op::Call(..)) && class == opt::Effect::Reads;
                out.reads += usize::from(read);
                let mut ready = !varies[id as usize];
                for_each_operand(&self.insts[id as usize].op, |o| {
                    if let V::Inst(x) = o {
                        ready &= above.contains(&x);
                    }
                });
                let code = self.call_code(id);
                let pure = class == opt::Effect::Pure || code == Some(118);
                let moves = ready
                    && if always[b] {
                        // What pass 0 does here in any case, done before it.
                        pure || read
                    } else if matches!(code, Some(139 | 59)) {
                        self.harmless_read(id, reach)
                    } else {
                        // A plain value that cannot fault: no division, no load, no handle
                        // (a handle is made where its reads are).
                        let traps = matches!(self.insts[id as usize].op, Op::Bin(Bin::UDiv | Bin::SDiv | Bin::URem, ..) | Op::Load(_) | Op::Gep(..));
                        pure && !traps && self.is_scalar(self.insts[id as usize].ty)
                    };
                if !moves {
                    if read && !varies[id as usize] {
                        if in_loop[b] {
                            out.in_loops += 1;
                        } else {
                            out.other += 1;
                        }
                    }
                    stay.push(id);
                    continue;
                }
                self.blocks[0].body.push(id);
                above.insert(id);
                if read {
                    out.kept += 1;
                } else {
                    out.values += 1;
                }
            }
            self.blocks[b].body = stay;
        }
        out
    }

    /// [`Carry::Guard`]. See the enum's notes; the analysis is the caller's.
    #[allow(clippy::too_many_arguments)]
    fn guard_mesh_fold(
        &mut self,
        fold: MeshFold,
        rpo: &[usize],
        idom: &[usize],
        body: &[bool],
        in_loop: &[bool],
        anc: &[Vec<u64>],
        varies: &[bool],
        other_use: &[bool],
        effects: &[opt::Effect],
    ) -> Carried {
        let mut out = Carried::default();
        let n = body.len();
        let passes = fold.passes as usize;
        let reaches = |from: usize, to: usize| anc[to][from / 64] >> (from % 64) & 1 != 0;
        let V::Inst(flat) = fold.flat else { return out };
        // The thread's lane in each pass.
        let mut flats = vec![fold.lane];
        for k in 1..passes {
            let step = self.i32(32 * k as u32);
            flats.push(self.bin(0, Bin::Add, fold.lane, step));
        }
        let no = self.bool(false);
        let mut above: HashSet<u32> = self.blocks[0].body.iter().copied().collect();
        // Handles that could be made above the loop (they stay where they are, and are made
        // again beside a moved read that needs them: a handle cannot go through a phi).
        let mut handles: HashSet<u32> = HashSet::new();
        let mut guards: Vec<Option<Guard>> = vec![None; n];
        let mut cur = 0usize;
        // Where a moved instruction went, if behind a condition; and each such block's
        // (block before, block behind).
        let mut placed: HashMap<u32, usize> = HashMap::new();
        let mut diamonds: HashMap<usize, (usize, usize)> = HashMap::new();
        let mut fu_clones: HashMap<(u32, usize), V> = HashMap::new();

        for &b in rpo {
            if !body[b] {
                continue;
            }
            // The block's condition.
            let i = idom[b];
            let guard = if i == fold.header {
                Some(Guard::Always)
            } else if in_loop[b] || i >= n || !body[i] || in_loop[i] {
                None
            } else if let Some(parent) = guards[i].clone() {
                match self.blocks[i].term {
                    Some(Term::Br(_)) => Some(parent),
                    Some(Term::CondBr(c, t, f)) => {
                        let (rt, rf) = (t == b || reaches(t, b), f == b || reaches(f, b));
                        // Nothing on a side that leads here may leave the pass before here.
                        let leaves = |m: &Module, s: usize| {
                            let mut seen = HashSet::new();
                            let mut stack = vec![s];
                            while let Some(x) = stack.pop() {
                                if x == b || !seen.insert(x) {
                                    continue;
                                }
                                for &y in successors(m.blocks[x].term).iter() {
                                    if y >= n || !body[y] {
                                        return true;
                                    }
                                    stack.push(y);
                                }
                            }
                            false
                        };
                        if (rt && leaves(&*self, t)) || (rf && leaves(&*self, f)) || !(rt || rf) {
                            None
                        } else if rt && rf {
                            Some(parent)
                        } else {
                            // The branch's condition for each pass: uniform and made above
                            // the loop, or made of the lane's number and such values.
                            let mut bits: Option<Vec<V>> = Some(Vec::new());
                            for k in 0..passes {
                                let bit = self.guard_condition(c, k, cur, flat, &flats, varies, &above, effects, &mut fu_clones);
                                match (bit, &mut bits) {
                                    (Some(v), Some(all)) => all.push(v),
                                    _ => bits = None,
                                }
                            }
                            bits.map(|bits| {
                                let bits: Vec<V> = bits
                                    .into_iter()
                                    .enumerate()
                                    .map(|(k, v)| {
                                        let v = if rt { v } else { self.cmp(cur, pred::EQ, v, no) };
                                        match &parent {
                                            Guard::Always => v,
                                            Guard::Bits(p) => self.bin(cur, Bin::And, p[k], v),
                                        }
                                    })
                                    .collect();
                                Guard::Bits(bits)
                            })
                        }
                    }
                    _ => None,
                }
            } else {
                None
            };
            guards[b] = guard.clone();

            // What of the block moves.
            let all = std::mem::take(&mut self.blocks[b].body);
            let mut stay = Vec::with_capacity(all.len());
            let mut dest: Option<usize> = None;
            let mut made: HashMap<u32, V> = HashMap::new();
            for id in all {
                let read = matches!(self.insts[id as usize].op, Op::Call(..)) && self.class(effects, id) == opt::Effect::Reads;
                out.reads += usize::from(read);
                if varies[id as usize] {
                    stay.push(id);
                    continue;
                }
                let class = self.class(effects, id);
                let ty = self.insts[id as usize].ty;
                let mut ready = true;
                for_each_operand(&self.insts[id as usize].op, |o| {
                    if let V::Inst(x) = o {
                        ready &= above.contains(&x) || handles.contains(&x);
                    }
                });
                let pure = class == opt::Effect::Pure;
                if ready && pure && self.is_handle(ty) {
                    handles.insert(id);
                    stay.push(id);
                    continue;
                }
                let first_lane = self.call_code(id) == Some(118);
                let plain = self.is_scalar(ty) || !other_use[id as usize];
                let traps = matches!(self.insts[id as usize].op, Op::Bin(Bin::UDiv | Bin::SDiv | Bin::URem, ..) | Op::Load(_) | Op::Gep(..));
                let guarded = guard.is_some() && ready && plain && (pure || first_lane || read);
                // (Without a condition: only what cannot fault and reads nothing.)
                let free = guard.is_none() && ready && pure && !traps && self.is_scalar(ty) && !matches!(self.insts[id as usize].op, Op::Call(..));
                if !(guarded || free) {
                    if read && in_loop[b] {
                        out.in_loops += 1;
                    } else if read {
                        out.other += 1;
                    }
                    stay.push(id);
                    continue;
                }
                // Where to: straight above the loop, or behind the block's condition.
                let to = match (&guard, guarded) {
                    (Some(Guard::Bits(bits)), true) => *dest.get_or_insert_with(|| {
                        let mut any = bits[0];
                        for k in 1..bits.len() {
                            if !bits[..k].contains(&bits[k]) {
                                any = self.bin(cur, Bin::Or, any, bits[k]);
                            }
                        }
                        let (then, next) = (self.new_block(), self.new_block());
                        self.terminate(cur, Term::CondBr(any, then, next));
                        self.terminate(then, Term::Br(next));
                        diamonds.insert(then, (cur, next));
                        cur = next;
                        out.blocks += 1;
                        then
                    }),
                    _ => cur,
                };
                // The handles it needs, made beside it.
                let mut needs: Vec<u32> = Vec::new();
                for_each_operand(&self.insts[id as usize].op, |o| {
                    if let V::Inst(x) = o
                        && handles.contains(&x)
                    {
                        needs.push(x);
                    }
                });
                for h in needs {
                    let copy = self.handle_copy(h, to, &handles, &mut made);
                    map_operands(&mut self.insts[id as usize].op, |v| {
                        if *v == V::Inst(h) {
                            *v = copy;
                        }
                    });
                }
                self.blocks[to].body.push(id);
                above.insert(id);
                if diamonds.contains_key(&to) {
                    placed.insert(id, to);
                }
                if read {
                    out.kept += 1;
                } else {
                    out.values += 1;
                }
            }
            self.blocks[b].body = stay;
        }
        self.terminate(cur, Term::Br(fold.header));
        let header_phis = self.blocks[fold.header].phis.clone();
        for p in header_phis {
            if let Op::Phi(inc) = &mut self.insts[p as usize].op {
                for (_, from) in inc.iter_mut() {
                    if *from == 0 {
                        *from = cur;
                    }
                }
            }
        }

        // Values made behind a condition and used elsewhere: a phi behind the condition.
        let mut wanted: Vec<u32> = Vec::new();
        let mut seen: HashSet<u32> = HashSet::new();
        for b in 0..self.blocks.len() {
            let mut note = |v: V| {
                if let V::Inst(x) = v
                    && let Some(&at) = placed.get(&x)
                    && at != b
                    && seen.insert(x)
                {
                    wanted.push(x);
                }
            };
            for &id in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                for_each_operand(&self.insts[id as usize].op, &mut note);
            }
            if let Some(Term::CondBr(c, _, _)) = self.blocks[b].term {
                note(c);
            }
        }
        let mut renamed: HashMap<u32, V> = HashMap::new();
        let mut fill: Vec<(V, u32, usize, usize)> = Vec::new();
        for x in wanted {
            let then = placed[&x];
            let (before, next) = diamonds[&then];
            let ty = self.insts[x as usize].ty;
            debug_assert!(self.is_scalar(ty));
            let phi = self.phi(next, ty);
            renamed.insert(x, phi);
            fill.push((phi, x, then, before));
        }
        for b in 0..self.blocks.len() {
            let ids: Vec<u32> = self.blocks[b].phis.iter().chain(&self.blocks[b].body).copied().collect();
            for id in ids {
                map_operands(&mut self.insts[id as usize].op, |v| {
                    if let V::Inst(x) = *v
                        && let Some(&to) = renamed.get(&x)
                        && placed[&x] != b
                    {
                        *v = to;
                    }
                });
            }
            if let Some(Term::CondBr(ref mut c, _, _)) = self.blocks[b].term
                && let V::Inst(x) = *c
                && let Some(&to) = renamed.get(&x)
            {
                *c = to;
            }
        }
        out.phis = fill.len();
        for (phi, x, then, before) in fill {
            let ty = self.insts[x as usize].ty;
            let nothing = match &self.types[ty.0 as usize] {
                super::TypeDef::Int(_) => self.int_const(ty, 0),
                _ => self.undef(ty),
            };
            self.set_phi(phi, vec![(V::Inst(x), then), (nothing, before)]);
        }
        out
    }

    /// The branch condition `c` for pass `k`, as a value above the loop (made in `cur` where
    /// it has to be made), or none: uniform and above the loop already, or made of the
    /// lane's number and such values by instructions without effects.
    #[allow(clippy::too_many_arguments)]
    fn guard_condition(
        &mut self,
        c: V,
        k: usize,
        cur: usize,
        flat: u32,
        flats: &[V],
        varies: &[bool],
        above: &HashSet<u32>,
        effects: &[opt::Effect],
        clones: &mut HashMap<(u32, usize), V>,
    ) -> Option<V> {
        let V::Inst(x) = c else { return Some(c) };
        if x == flat {
            return Some(flats[k]);
        }
        if !varies[x as usize] {
            return above.contains(&x).then_some(c);
        }
        if let Some(&v) = clones.get(&(x, k)) {
            return Some(v);
        }
        let mut op = self.insts[x as usize].op.clone();
        if matches!(op, Op::Phi(_) | Op::Load(_) | Op::Gep(..) | Op::Bin(Bin::UDiv | Bin::SDiv | Bin::URem, ..)) || self.class(effects, x) != opt::Effect::Pure {
            return None;
        }
        let mut operands = Vec::new();
        for_each_operand(&op, |o| operands.push(o));
        let mut mapped = Vec::with_capacity(operands.len());
        for o in operands {
            mapped.push(self.guard_condition(o, k, cur, flat, flats, varies, above, effects, clones)?);
        }
        let mut next = mapped.into_iter();
        map_operands(&mut op, |v| *v = next.next().unwrap());
        let ty = self.insts[x as usize].ty;
        let v = self.push(cur, ty, op);
        clones.insert((x, k), v);
        Some(v)
    }

    /// The handle `h` made again in block `to` (with the handles it is made of).
    fn handle_copy(&mut self, h: u32, to: usize, handles: &HashSet<u32>, made: &mut HashMap<u32, V>) -> V {
        if let Some(&v) = made.get(&h) {
            return v;
        }
        let mut op = self.insts[h as usize].op.clone();
        let mut inner: Vec<u32> = Vec::new();
        for_each_operand(&op, |o| {
            if let V::Inst(x) = o
                && handles.contains(&x)
            {
                inner.push(x);
            }
        });
        for x in inner {
            let copy = self.handle_copy(x, to, handles, made);
            map_operands(&mut op, |v| {
                if *v == V::Inst(x) {
                    *v = copy;
                }
            });
        }
        let ty = self.insts[h as usize].ty;
        let v = self.push(to, ty, op);
        made.insert(h, v);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::super::Attr;
    use super::*;

    /// What one thread of a module does: its outputs in order (the `dx.op` code and the
    /// arguments) and the addresses it reads, in order.
    #[derive(Debug, Default, PartialEq, Eq)]
    struct Run {
        outputs: Vec<(i64, Vec<i64>)>,
        reads: Vec<i64>,
    }

    /// Runs the module as thread `lane` over its integer operations, its branches, its raw
    /// buffer loads (`memory(address)`; component 0) and its outputs.
    fn run(m: &Module, lane: i64, memory: &dyn Fn(i64) -> i64) -> Run {
        let mut vals: HashMap<u32, i64> = HashMap::new();
        let get = |vals: &HashMap<u32, i64>, v: V| match v {
            V::Inst(i) => *vals.get(&i).unwrap_or_else(|| panic!("%{i} is read before it is made")),
            _ => m.int_value(v).unwrap_or(0x5a5a_5a5a),
        };
        let mut out = Run::default();
        let (mut b, mut prev) = (0usize, usize::MAX);
        for _ in 0..200_000 {
            let incoming: Vec<(u32, i64)> = m.blocks[b]
                .phis
                .iter()
                .map(|&p| {
                    let Op::Phi(inc) = &m.insts[p as usize].op else { unreachable!() };
                    let entries: Vec<&(V, usize)> = inc.iter().filter(|(_, from)| *from == prev).collect();
                    assert_eq!(entries.len(), 1, "block {b}: phi %{p} has {} entries for its predecessor {prev}", entries.len());
                    (p, get(&vals, entries[0].0))
                })
                .collect();
            vals.extend(incoming);
            for &i in &m.blocks[b].body {
                let x = match &m.insts[i as usize].op {
                    Op::Bin(op, l, r) => {
                        let (l, r) = (get(&vals, *l) as u32, get(&vals, *r) as u32);
                        i64::from(match op {
                            Bin::Add => l.wrapping_add(r),
                            Bin::Sub => l.wrapping_sub(r),
                            Bin::Mul => l.wrapping_mul(r),
                            Bin::Shl => l.wrapping_shl(r),
                            Bin::LShr => l.wrapping_shr(r),
                            Bin::And => l & r,
                            Bin::Or => l | r,
                            Bin::Xor => l ^ r,
                            _ => panic!("an operation the test does not model"),
                        })
                    }
                    Op::Cmp(p, l, r) => {
                        let (l, r) = (get(&vals, *l) as u32, get(&vals, *r) as u32);
                        i64::from(match *p {
                            pred::EQ => l == r,
                            pred::NE => l != r,
                            pred::IUGT => l > r,
                            pred::IUGE => l >= r,
                            pred::IULT => l < r,
                            pred::IULE => l <= r,
                            _ => panic!("a compare the test does not model"),
                        })
                    }
                    Op::Select(c, t, f) => {
                        if get(&vals, *c) != 0 {
                            get(&vals, *t)
                        } else {
                            get(&vals, *f)
                        }
                    }
                    // (Component k of a read: the dword read, plus k.)
                    Op::Extract(v, k) => get(&vals, *v) + i64::from(*k),
                    Op::Call(_, args) => match m.int_value(args[0]) {
                        Some(96) => lane,
                        Some(118) => get(&vals, args[1]),
                        Some(40) => i64::from((get(&vals, args[1]) as u32).min(get(&vals, args[2]) as u32)),
                        // A read: the handle's number (0 for the plain number the first
                        // tests read through) above the byte it reads.
                        Some(139) => {
                            let at = get(&vals, args[1]) << 32 | get(&vals, args[2]);
                            out.reads.push(at);
                            memory(at)
                        }
                        Some(59) => {
                            let at = get(&vals, args[1]) << 32 | get(&vals, args[2]) * 16;
                            out.reads.push(at);
                            memory(at)
                        }
                        // Handles: a root view's by register and class, the view heap's by slot.
                        Some(217) => {
                            let (register, _, class) = m.root_binding(V::Inst(i)).expect("a root view's handle");
                            root_handle(register, class)
                        }
                        Some(216) => get(&vals, args[1]),
                        Some(218) => HEAP_HANDLES + get(&vals, args[1]),
                        Some(code @ (169 | 171)) => {
                            out.outputs.push((code, args[1..].iter().map(|&a| get(&vals, a)).collect()));
                            0
                        }
                        Some(168) => 0,
                        code => panic!("a call the test does not model: {code:?}"),
                    },
                    op => panic!("an instruction the test does not model: {op:?}"),
                };
                vals.insert(i, x);
            }
            prev = b;
            b = match m.blocks[b].term {
                Some(Term::Br(t)) => t,
                Some(Term::CondBr(c, t, f)) => {
                    if get(&vals, c) != 0 {
                        t
                    } else {
                        f
                    }
                }
                Some(Term::Ret) => return out,
                None => panic!("block {b} does not end"),
            };
        }
        panic!("lane {lane} did not return");
    }

    /// The number [`run`] gives the handle of the root view at `register` (class 0: a shader
    /// resource view; 2: a constant buffer view), and the first of those it gives the view
    /// heap's handles.
    fn root_handle(register: u32, class: u8) -> i64 {
        0x1000 * (1 + i64::from(class)) + i64::from(register)
    }
    const HEAP_HANDLES: i64 = 0x10_0000;

    /// The root views of a test program (all in space 1), the registers the layer's are at.
    const LISTS: u32 = 252;
    const SHIFTS: u32 = 253;
    const ROOT: u32 = 3;
    const DIRECT: u32 = 128;
    const CONSTANTS: u32 = 129;

    /// What the test's layer keeps readable of them: the lists' view bounds itself, the
    /// others show this many bytes.
    fn test_reach() -> Reach {
        Reach {
            views: vec![((LISTS, 1, 0), Reach::BOUNDED), ((SHIFTS, 1, 0), 1024), ((ROOT, 1, 0), 256), ((DIRECT, 1, 0), 96), ((CONSTANTS, 1, 2), 64)],
        }
    }

    /// What a program with views reads through: the functions and the root views' handles.
    #[derive(Clone, Copy)]
    struct Views {
        load: V,
        constants_load: V,
        from_heap: V,
        annotate: V,
        umin: V,
        raw: V,
        lists: V,
        shifts: V,
        root: V,
        direct: V,
        constants: V,
    }

    /// A mesh program under construction: the functions it calls and the thread's number.
    struct Fx {
        m: Module,
        i32t: Ty,
        load: V,
        emit: V,
        first: V,
        use_first: bool,
        tid: V,
        views: Option<Views>,
    }

    fn fx() -> Fx {
        let mut m = Module::default();
        let (i32t, void, i8t) = (m.int(32), m.void(), m.int(8));
        let function = |m: &mut Module, name: &str, ret: Ty, params: Vec<Ty>, attr: Attr| {
            let ty = m.func_ty(ret, params);
            m.ptr(ty);
            m.function(name, ty, Some(attr), false)
        };
        let counts = function(&mut m, "dx.op.setMeshOutputCounts", void, vec![i32t; 3], Attr::NoUnwind);
        let flat = function(&mut m, "dx.op.flattenedThreadIdInGroup.i32", i32t, vec![i32t], Attr::ReadNone);
        let ret = m.named_struct("dx.types.ResRet.i32", vec![i32t; 5]);
        // (The handle is a plain number here: nothing in these tests looks at it.)
        let load = function(&mut m, "dx.op.rawBufferLoad.i32", ret, vec![i32t, i32t, i32t, i32t, i8t, i32t], Attr::ReadOnly);
        let emit = function(&mut m, "dx.op.emitIndices", void, vec![i32t; 5], Attr::NoUnwind);
        let first = function(&mut m, "dx.op.waveReadLaneFirst.i32", i32t, vec![i32t; 2], Attr::NoUnwind);
        let b = m.new_block();
        assert_eq!(b, 0);
        let (c168, c128, c96) = (m.i32(168), m.i32(128), m.i32(96));
        m.call(0, counts, vec![c168, c128, c128]);
        let tid = m.call(0, flat, vec![c96]);
        Fx { m, i32t, load, emit, first, use_first: true, tid, views: None }
    }

    /// [`fx`] with root views and the view heap to read through, their handles made as the
    /// translation makes them (from a binding, annotated).
    fn fx_views() -> Fx {
        let mut f = fx();
        let m = &mut f.m;
        let (i32t, i8t, i1t) = (m.int(32), m.int(8), m.int(1));
        let handle = m.named_struct("dx.types.Handle", vec![i32t]);
        let bind = m.named_struct("dx.types.ResBind", vec![i32t, i32t, i32t, i8t]);
        let props = m.named_struct("dx.types.ResourceProperties", vec![i32t, i32t]);
        let ret = m.named_struct("dx.types.ResRet.f32", vec![i32t; 5]);
        let row = m.named_struct("dx.types.CBufRet.i32", vec![i32t; 4]);
        let function = |m: &mut Module, name: &str, ret: Ty, params: Vec<Ty>, attr: Attr| {
            let ty = m.func_ty(ret, params);
            m.ptr(ty);
            m.function(name, ty, Some(attr), false)
        };
        let from_binding = function(&mut *m, "dx.op.createHandleFromBinding", handle, vec![i32t, bind, i32t, i1t], Attr::ReadNone);
        let from_heap = function(&mut *m, "dx.op.createHandleFromHeap", handle, vec![i32t, i32t, i1t, i1t], Attr::ReadNone);
        let annotate = function(&mut *m, "dx.op.annotateHandle", handle, vec![i32t, handle, props], Attr::ReadNone);
        let load = function(&mut *m, "dx.op.rawBufferLoad.f32", ret, vec![i32t, handle, i32t, i32t, i8t, i32t], Attr::ReadOnly);
        let constants_load = function(&mut *m, "dx.op.cbufferLoadLegacy.i32", row, vec![i32t, handle, i32t], Attr::ReadOnly);
        let umin = function(&mut *m, "dx.op.binary.i32", i32t, vec![i32t; 3], Attr::ReadNone);
        let (eleven, thirteen, zero) = (m.i32(11), m.i32(13), m.i32(0));
        let raw = m.aggregate(props, &[eleven, zero]);
        let buffer = m.aggregate(props, &[thirteen, zero]);
        let view = |m: &mut Module, register: u32, class: u8| {
            let (r, space, kind, no) = (m.i32(register), m.i32(1), m.i8(class), m.bool(false));
            let binding = m.aggregate(bind, &[r, r, space, kind]);
            let (c217, c216) = (m.i32(217), m.i32(216));
            let h = m.call(0, from_binding, vec![c217, binding, r, no]);
            m.call(0, annotate, vec![c216, h, if class == 2 { buffer } else { raw }])
        };
        let (lists, shifts, root, direct) = (view(&mut *m, LISTS, 0), view(&mut *m, SHIFTS, 0), view(&mut *m, ROOT, 0), view(&mut *m, DIRECT, 0));
        let constants = view(&mut *m, CONSTANTS, 2);
        f.views = Some(Views { load, constants_load, from_heap, annotate, umin, raw, lists, shifts, root, direct, constants });
        f
    }

    impl Fx {
        /// The dword at byte `at` of the program's buffer.
        fn read(&mut self, b: usize, at: V) -> V {
            let (c139, zero, undef, mask, four) = (self.m.i32(139), self.m.i32(0), self.m.undef(self.i32t), self.m.i8(1), self.m.i32(4));
            let r = self.m.call(b, self.load, vec![c139, zero, at, undef, mask, four]);
            self.m.extract(b, r, 0)
        }

        /// The dword at byte `at` of the view `handle` is of.
        fn read_view(&mut self, b: usize, handle: V, at: V) -> V {
            let v = self.views.expect("a program with views");
            let (c139, undef, mask, four) = (self.m.i32(139), self.m.undef(self.i32t), self.m.i8(1), self.m.i32(4));
            let r = self.m.call(b, v.load, vec![c139, handle, at, undef, mask, four]);
            self.m.extract(b, r, 0)
        }

        /// The handle of the raw view at slot `index` of the view heap, made in block `b`.
        fn heap_view(&mut self, b: usize, index: V) -> V {
            let v = self.views.expect("a program with views");
            let (c218, c216, no) = (self.m.i32(218), self.m.i32(216), self.m.bool(false));
            let h = self.m.call(b, v.from_heap, vec![c218, index, no, no]);
            self.m.call(b, v.annotate, vec![c216, h, v.raw])
        }

        /// The second dword of register `register` of the program's constant buffer view.
        fn read_constants(&mut self, b: usize, register: u32) -> V {
            let v = self.views.expect("a program with views");
            let (c59, r) = (self.m.i32(59), self.m.i32(register));
            let row = self.m.call(b, v.constants_load, vec![c59, v.constants, r]);
            self.m.extract(b, row, 1)
        }

        /// `min(x, most)`, unsigned, as the translation clamps an index.
        fn umin(&mut self, b: usize, x: V, most: u32) -> V {
            let v = self.views.expect("a program with views");
            let (c40, most) = (self.m.i32(40), self.m.i32(most));
            self.m.call(b, v.umin, vec![c40, x, most])
        }

        /// An output that shows `values` (the primitive's row first).
        fn show(&mut self, b: usize, values: [V; 4]) {
            let c169 = self.m.i32(169);
            self.m.call(b, self.emit, vec![c169, values[0], values[1], values[2], values[3]]);
        }

        /// The program folded to `passes` passes, with its reads shared as `mode` says.
        fn folded(mut self, passes: u32, mode: Carry) -> (Module, Carried) {
            assert!(self.m.fold_mesh_wave32(passes, self.i32t), "the program folds");
            let carried = self.m.carry_mesh_fold_reads(mode);
            (self.m, carried)
        }
    }

    fn memory(salt: i64) -> impl Fn(i64) -> i64 {
        move |at| {
            let x = (at as u64 ^ (salt as u64) << 32).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            ((x >> 40) & 0xff) as i64
        }
    }

    /// The same program with its reads shared and not: every thread writes the same outputs
    /// in the same order, reads nothing the plain program does not read, and no address more
    /// often. Gives the reads of all threads, plain and shared.
    fn same_outputs(build: &dyn Fn() -> Fx, passes: u32, mode: Carry, what: &str) -> (usize, usize, Carried) {
        let (plain, _) = build().folded(passes, Carry::Off);
        let (shared, carried) = build().folded(passes, mode);
        let mut reads = (0, 0);
        for salt in 0..3 {
            let mem = memory(salt);
            for lane in 0..32 {
                let (a, b) = (run(&plain, lane, &mem), run(&shared, lane, &mem));
                assert_eq!(a.outputs, b.outputs, "{what}: {mode:?}, memory {salt}, lane {lane}: other outputs");
                let mut left: HashMap<i64, usize> = HashMap::new();
                for &at in &a.reads {
                    *left.entry(at).or_default() += 1;
                }
                for &at in &b.reads {
                    let n = left.get_mut(&at).unwrap_or_else(|| panic!("{what}: {mode:?}, lane {lane}: a read at {at} the program does not do"));
                    assert!(*n > 0, "{what}: {mode:?}, lane {lane}: the address {at} is read more often");
                    *n -= 1;
                }
                reads.0 += a.reads.len();
                reads.1 += b.reads.len();
            }
        }
        (reads.0, reads.1, carried)
    }

    /// `if (cond) { then } ` around what `then` builds, from block `b`; gives the block
    /// behind it.
    fn when(f: &mut Fx, b: usize, cond: V, then: &dyn Fn(&mut Fx, usize)) -> usize {
        let (inside, after) = (f.m.new_block(), f.m.new_block());
        f.m.terminate(b, Term::CondBr(cond, inside, after));
        then(f, inside);
        f.m.terminate(inside, Term::Br(after));
        after
    }

    #[test]
    fn a_read_every_pass_does_alike_is_done_once() {
        let build = || {
            let mut f = fx();
            let k = f.m.i32(64);
            let x = f.read(0, k);
            let y = f.read(0, x);
            let tid = f.tid;
            f.show(0, [tid, x, y, tid]);
            f.m.terminate(0, Term::Ret);
            f
        };
        for passes in 2..=4 {
            let (plain, shared, c) = same_outputs(&build, passes, Carry::Guard, "straight");
            assert_eq!((c.reads, c.kept, c.blocks, c.phis), (2, 2, 0, 0), "above the loop, behind no condition");
            assert_eq!((plain, shared), (3 * 32 * 2 * passes as usize, 3 * 32 * 2));
            for mode in [Carry::Auto, Carry::Flags] {
                let (plain, shared, c) = same_outputs(&build, passes, mode, "straight");
                assert_eq!((c.reads, c.kept, c.values, c.blocks), (2, 2, 2, 1));
                assert_eq!(c.flags, usize::from(mode == Carry::Flags));
                assert_eq!(plain, 3 * 32 * 2 * passes as usize);
                assert_eq!(shared, 3 * 32 * 2, "one read of each a thread, whatever the passes");
            }
        }
    }

    #[test]
    fn a_read_pass_0_skipped_is_done_by_the_pass_that_gets_there() {
        // Lanes 40 and up read: a thread's pass 0 never does, its later passes may.
        let build = || {
            let mut f = fx();
            let (k40, k16) = (f.m.i32(40), f.m.i32(16));
            let tid = f.tid;
            let late = f.m.cmp(0, pred::IUGE, tid, k40);
            let after = when(&mut f, 0, late, &|f, b| {
                let x = f.read(b, k16);
                let tid = f.tid;
                f.show(b, [tid, x, x, x]);
            });
            f.m.terminate(after, Term::Ret);
            f
        };
        let (plain, shared, c) = same_outputs(&build, 4, Carry::Auto, "skipped by pass 0");
        assert_eq!((c.kept, c.blocks, c.flags), (1, 1, 1), "a flag: the branch depends on the lane");
        // Threads 0 to 7 read in passes 2 and 3, threads 8 to 31 in passes 1, 2 and 3.
        assert_eq!(plain, 3 * (8 * 2 + 24 * 3));
        assert_eq!(shared, 3 * 32, "each thread reads once, in the first pass that gets there");
        // Above the loop: behind `lane + 32 k >= 40` for some pass k, which every thread has.
        let (plain, shared, c) = same_outputs(&build, 4, Carry::Guard, "skipped by pass 0");
        assert_eq!((c.kept, c.blocks, plain, shared), (1, 1, 3 * (8 * 2 + 24 * 3), 3 * 32));
        // With two passes only the threads 8 and up get there: the others must not read.
        let (plain, shared, c) = same_outputs(&build, 2, Carry::Guard, "skipped by pass 0");
        assert_eq!((c.kept, plain, shared), (1, 3 * 24, 3 * 24));
        // And a thread's value is the read one, not the loop head's undefined one.
        let (m, _) = build().folded(4, Carry::Auto);
        let r = run(&m, 0, &memory(1));
        assert_eq!(r.reads, vec![16]);
        assert_eq!(r.outputs, vec![(169, vec![64, memory(1)(16), memory(1)(16), memory(1)(16)]), (169, vec![96, memory(1)(16), memory(1)(16), memory(1)(16)])]);
    }

    #[test]
    fn a_branch_that_goes_one_way_for_all_needs_no_flag() {
        let build = || {
            let mut f = fx();
            let (k0, k8, one) = (f.m.i32(0), f.m.i32(8), f.m.i32(1));
            let head = f.read(0, k0);
            let bit = f.m.bin(0, Bin::And, head, one);
            let on = f.m.cmp(0, pred::NE, bit, k0);
            let after = when(&mut f, 0, on, &|f, b| {
                let x = f.read(b, k8);
                let tid = f.tid;
                f.show(b, [tid, x, x, x]);
            });
            f.m.terminate(after, Term::Ret);
            f
        };
        let (plain, shared, c) = same_outputs(&build, 4, Carry::Auto, "uniform branch");
        assert_eq!((c.kept, c.blocks, c.flags), (2, 2, 0));
        assert!(shared * 4 == plain && shared > 0);
        let (_, _, c) = same_outputs(&build, 4, Carry::Flags, "uniform branch");
        assert_eq!((c.kept, c.blocks, c.flags), (2, 2, 2));
        let (plain, shared, c) = same_outputs(&build, 4, Carry::Guard, "uniform branch");
        assert_eq!((c.kept, c.blocks), (2, 1), "the second read behind the branch's condition, made of the first");
        assert!(shared * 4 == plain && shared > 0);
    }

    #[test]
    fn reads_that_differ_by_thread_pass_or_round_stay() {
        let build = || {
            let mut f = fx();
            let (k0, k4, two) = (f.m.i32(0), f.m.i32(4), f.m.i32(2));
            let tid = f.tid;
            // By the lane's number: every pass reads its own.
            let at = f.m.bin(0, Bin::Shl, tid, two);
            let own = f.read(0, at);
            // In a loop of the program's own: a value a round.
            let (round, after) = (f.m.new_block(), f.m.new_block());
            f.m.terminate(0, Term::Br(round));
            let i = f.m.phi(round, f.i32t);
            let at = f.m.bin(round, Bin::Shl, i, two);
            let x = f.read(round, at);
            let fixed = f.read(round, k4);
            f.show(round, [tid, x, fixed, own]);
            let one = f.m.i32(1);
            let next = f.m.bin(round, Bin::Add, i, one);
            let three = f.m.i32(3);
            let more = f.m.cmp(round, pred::IULT, next, three);
            f.m.set_phi(i, vec![(k0, 0), (next, round)]);
            f.m.terminate(round, Term::CondBr(more, round, after));
            f.m.terminate(after, Term::Ret);
            f
        };
        let (plain, shared, c) = same_outputs(&build, 2, Carry::Auto, "varying");
        assert_eq!((c.reads, c.kept, c.in_loops, c.blocks), (3, 0, 2, 0));
        assert_eq!(plain, shared);
        let (plain, shared, c) = same_outputs(&build, 2, Carry::Guard, "varying");
        assert_eq!((c.reads, c.kept, c.blocks), (3, 0, 0));
        assert_eq!(plain, shared);
    }

    #[test]
    fn a_value_chosen_by_a_lanes_branch_is_not_taken_for_the_same_in_every_pass() {
        // at = lane < 40 ? 8 : 12, as a phi of two constants; the read behind it must stay.
        let build = || {
            let mut f = fx();
            let (k40, k8, k12) = (f.m.i32(40), f.m.i32(8), f.m.i32(12));
            let tid = f.tid;
            let low = f.m.cmp(0, pred::IULT, tid, k40);
            let (a, b, join) = (f.m.new_block(), f.m.new_block(), f.m.new_block());
            f.m.terminate(0, Term::CondBr(low, a, b));
            f.m.terminate(a, Term::Br(join));
            f.m.terminate(b, Term::Br(join));
            let at = f.m.phi(join, f.i32t);
            f.m.set_phi(at, vec![(k8, a), (k12, b)]);
            let x = f.read(join, at);
            f.show(join, [tid, x, x, x]);
            f.m.terminate(join, Term::Ret);
            f
        };
        for mode in [Carry::Auto, Carry::Guard] {
            let (plain, shared, c) = same_outputs(&build, 4, mode, "phi of a lane's branch");
            assert_eq!((c.kept, c.blocks), (0, 0));
            assert_eq!(plain, shared);
        }
    }

    #[test]
    fn a_module_that_is_not_folded_is_left_alone() {
        let mut f = fx();
        let k = f.m.i32(64);
        let x = f.read(0, k);
        let tid = f.tid;
        f.show(0, [tid, x, x, x]);
        f.m.terminate(0, Term::Ret);
        let before = (f.m.blocks.len(), f.m.insts.len());
        assert_eq!(f.m.carry_mesh_fold_reads(Carry::Auto), Carried::default());
        assert_eq!((f.m.blocks.len(), f.m.insts.len()), before);
    }

    /// A small random number source (xorshift), the same on every machine.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self, n: u32) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            ((self.0 >> 20) % u64::from(n)) as u32
        }
    }

    /// Random structured code from block `b` on: reads at fixed and at lane-dependent
    /// addresses, arithmetic, outputs, branches on uniform and on lane-dependent values
    /// (with a value chosen by the branch), loops of the program's own, early returns.
    /// `fixed` and `any` are the values usable here (the first: made of constants and of
    /// reads at such only, under whatever branches). Gives the block the code ends in.
    fn random_code(f: &mut Fx, r: &mut Rng, mut b: usize, fixed: &mut Vec<V>, any: &mut Vec<V>, depth: u32, may_return: bool) -> usize {
        let pick = |r: &mut Rng, pool: &[V]| pool[r.next(pool.len() as u32) as usize];
        for _ in 0..2 + r.next(5) {
            match r.next(if depth == 0 { 7 } else { 10 }) {
                0 | 1 => {
                    // A read at a fixed address: a multiple of four below 256; in a
                    // program with views, through one of them.
                    let at = pick(r, &fixed[..]);
                    let x = match f.views {
                        Some(v) => view_read(f, r, b, at, v),
                        None => {
                            let mask = f.m.i32(0xfc);
                            let at = f.m.bin(b, Bin::And, at, mask);
                            f.read(b, at)
                        }
                    };
                    fixed.push(x);
                    any.push(x);
                }
                2 => {
                    let (at, mask) = (pick(r, &any[..]), f.m.i32(0xfc));
                    let at = f.m.bin(b, Bin::And, at, mask);
                    let x = match f.views {
                        Some(v) => f.read_view(b, v.lists, at),
                        None => f.read(b, at),
                    };
                    any.push(x);
                }
                3 => {
                    let op = [Bin::Add, Bin::Xor, Bin::Mul, Bin::Sub][r.next(4) as usize];
                    let (x, y) = (pick(r, &fixed[..]), pick(r, &fixed[..]));
                    let v = f.m.bin(b, op, x, y);
                    fixed.push(v);
                    any.push(v);
                }
                4 => {
                    let (x, y) = (pick(r, &any[..]), pick(r, &any[..]));
                    let v = f.m.bin(b, Bin::Add, x, y);
                    any.push(v);
                }
                5 => {
                    let x = pick(r, &fixed[..]);
                    let c118 = f.m.i32(118);
                    let v = if f.use_first { f.m.call(b, f.first, vec![c118, x]) } else { f.m.bin(b, Bin::Or, x, c118) };
                    fixed.push(v);
                    any.push(v);
                }
                6 => {
                    let tid = f.tid;
                    let values = [tid, pick(r, &any[..]), pick(r, &any[..]), pick(r, &fixed[..])];
                    f.show(b, values);
                }
                7 | 8 => {
                    // A branch, on a uniform or a lane's value, with a value from each side.
                    let uniform = r.next(2) == 0;
                    let x = if uniform { pick(r, &fixed[..]) } else { pick(r, &any[..]) };
                    let (k, mask) = (f.m.i32(8 + r.next(100)), f.m.i32(127));
                    let low = f.m.bin(b, Bin::And, x, mask);
                    let cond = f.m.cmp(b, pred::IULT, low, k);
                    let (then, other, join) = (f.m.new_block(), f.m.new_block(), f.m.new_block());
                    f.m.terminate(b, Term::CondBr(cond, then, other));
                    let (mut fixed_a, mut any_a, mut fixed_b, mut any_b) = (fixed.clone(), any.clone(), fixed.clone(), any.clone());
                    let end_a = random_code(f, r, then, &mut fixed_a, &mut any_a, depth - 1, false);
                    let end_b = random_code(f, r, other, &mut fixed_b, &mut any_b, depth - 1, false);
                    f.m.terminate(end_a, Term::Br(join));
                    f.m.terminate(end_b, Term::Br(join));
                    let chosen = f.m.phi(join, f.i32t);
                    f.m.set_phi(chosen, vec![(*fixed_a.last().unwrap(), end_a), (*fixed_b.last().unwrap(), end_b)]);
                    // (Chosen by a uniform branch between fixed values: fixed itself.)
                    if uniform {
                        fixed.push(chosen);
                    }
                    any.push(chosen);
                    b = join;
                }
                _ => {
                    if may_return && r.next(3) == 0 {
                        // An early return for some lanes.
                        let (x, k, mask) = (pick(r, &any[..]), f.m.i32(20), f.m.i32(127));
                        let low = f.m.bin(b, Bin::And, x, mask);
                        let cond = f.m.cmp(b, pred::IULT, low, k);
                        let (gone, on) = (f.m.new_block(), f.m.new_block());
                        f.m.terminate(b, Term::CondBr(cond, gone, on));
                        f.m.terminate(gone, Term::Ret);
                        b = on;
                    } else {
                        // A loop of two or three rounds.
                        let (round, after) = (f.m.new_block(), f.m.new_block());
                        f.m.terminate(b, Term::Br(round));
                        let i = f.m.phi(round, f.i32t);
                        let (mut fixed_in, mut any_in) = (fixed.clone(), any.clone());
                        any_in.push(i);
                        let end = random_code(f, r, round, &mut fixed_in, &mut any_in, depth - 1, false);
                        let (zero, one, rounds) = (f.m.i32(0), f.m.i32(1), f.m.i32(2 + r.next(2)));
                        let next = f.m.bin(end, Bin::Add, i, one);
                        let more = f.m.cmp(end, pred::IULT, next, rounds);
                        f.m.set_phi(i, vec![(zero, b), (next, end)]);
                        f.m.terminate(end, Term::CondBr(more, round, after));
                        b = after;
                    }
                }
            }
        }
        b
    }

    /// A read in block `b` through one of the program's views, at an address made of the
    /// uniform value `x`: inside what the view shows for every `x`, or not; through the
    /// view heap at a slot made of `x`.
    fn view_read(f: &mut Fx, r: &mut Rng, b: usize, x: V, v: Views) -> V {
        // Any multiple of four below 64 KiB.
        let (k257, mask) = (f.m.i32(257), f.m.i32(0xfffc));
        let wide = f.m.bin(b, Bin::Mul, x, k257);
        let wide = f.m.bin(b, Bin::And, wide, mask);
        match r.next(9) {
            // The lists: the view bounds whatever is read.
            0 => f.read_view(b, v.lists, wide),
            // The heap tables, the index clamped (by a mask, by a minimum) or not.
            1 => {
                let (c255, two) = (f.m.i32(255), f.m.i32(2));
                let index = f.m.bin(b, Bin::And, x, c255);
                let at = f.m.bin(b, Bin::Shl, index, two);
                f.read_view(b, v.shifts, at)
            }
            2 => {
                let two = f.m.i32(2);
                let index = f.umin(b, x, 255);
                let at = f.m.bin(b, Bin::Shl, index, two);
                f.read_view(b, v.shifts, at)
            }
            3 => f.read_view(b, v.shifts, wide),
            // The title's root view and a table's constants, at fixed offsets inside what
            // they show and past it.
            4 => {
                let at = f.m.i32([0, 16, 96, 252, 256, 400][r.next(6) as usize]);
                f.read_view(b, v.root, at)
            }
            5 => {
                let at = f.m.i32([0, 48, 92, 96][r.next(4) as usize]);
                f.read_view(b, v.direct, at)
            }
            6 => f.read_constants(b, [0, 3, 4][r.next(3) as usize]),
            // The view heap, the slot clamped as the translation clamps it.
            _ => {
                let (c0xfc, most) = (f.m.i32(0xfc), 999);
                let index = f.umin(b, x, most);
                let h = f.heap_view(b, index);
                let at = f.m.bin(b, Bin::And, x, c0xfc);
                f.read_view(b, h, at)
            }
        }
    }

    fn random_program(seed: u64, first_lane: bool) -> Fx {
        random_program_of(fx(), seed, first_lane)
    }

    fn random_program_of(mut f: Fx, seed: u64, first_lane: bool) -> Fx {
        // (The fold refuses an early return beside waveReadLaneFirst: a program has the
        // first-lane reads or the returns.)
        f.use_first = first_lane;
        let mut r = Rng(seed.wrapping_mul(0x2545_f491_4f6c_dd1d) | 1);
        let mut fixed = vec![f.m.i32(0), f.m.i32(4), f.m.i32(0x48), f.m.i32(0x1234)];
        let mut any = fixed.clone();
        any.push(f.tid);
        let end = random_code(&mut f, &mut r, 0, &mut fixed, &mut any, 3, !first_lane);
        let tid = f.tid;
        let last = *any.last().unwrap();
        f.show(end, [tid, last, last, last]);
        f.m.terminate(end, Term::Ret);
        f
    }

    #[test]
    fn random_programs_write_the_same_and_read_no_more() {
        let (mut plain, mut shared, mut kept, mut flags, mut plain_blocks) = (0, 0, 0, 0, 0);
        let (mut guard_plain, mut guard_shared, mut guard_kept, mut guard_blocks) = (0, 0, 0, 0);
        for seed in 1..=400u64 {
            for first_lane in [true, false] {
                let build = || random_program(seed, first_lane);
                let (a, b, c) = same_outputs(&build, 2 + (seed % 3) as u32, Carry::Guard, &format!("seed {seed}, first lane {first_lane}"));
                guard_plain += a;
                guard_shared += b;
                guard_kept += c.kept;
                guard_blocks += c.blocks;
            }
        }
        println!("guard: {guard_kept} reads moved, {guard_blocks} conditions, reads {guard_plain} plain, {guard_shared} shared");
        assert!(guard_kept > 100 && guard_blocks > 10 && guard_shared < guard_plain);
        for seed in 1..=400u64 {
            for first_lane in [true, false] {
                for mode in [Carry::Auto, Carry::Flags] {
                    let passes = 2 + (seed % 3) as u32;
                    let build = || random_program(seed, first_lane);
                    let (a, b, c) = same_outputs(&build, passes, mode, &format!("seed {seed}, first lane {first_lane}"));
                    plain += a;
                    shared += b;
                    kept += c.kept;
                    flags += c.flags;
                    plain_blocks += c.blocks - c.flags;
                }
            }
        }
        assert!(kept > 2000 && flags > 200 && plain_blocks > 200, "the programs exercise the pass: {kept} reads kept, {flags} flags, {plain_blocks} blocks without");
        assert!(shared * 10 < plain * 9, "reads go: {plain} plain, {shared} shared");
    }

    /// What [`Carry::Safe`] promises of the program `build` makes, moved as `mode` says:
    /// every thread writes the same outputs in the same order, and a read the plain program
    /// does not do (or not as often) is through a root view and inside what `reach` says the
    /// view shows. Gives the reads of all threads, plain and moved; or what went wrong.
    fn harmless(build: &dyn Fn() -> Fx, passes: u32, mode: Carry, reach: &Reach) -> Result<(usize, usize, Carried), String> {
        let (plain, _) = build().folded(passes, Carry::Off);
        let mut f = build();
        assert!(f.m.fold_mesh_wave32(passes, f.i32t), "the program folds");
        let carried = f.m.carry_mesh_fold_reads_within(mode, reach);
        let moved = f.m;
        let mut reads = (0, 0);
        for salt in 0..3 {
            let mem = memory(salt);
            for lane in 0..32 {
                let (a, b) = (run(&plain, lane, &mem), run(&moved, lane, &mem));
                if a.outputs != b.outputs {
                    return Err(format!("memory {salt}, lane {lane}: other outputs"));
                }
                let mut left: HashMap<i64, usize> = HashMap::new();
                for &at in &a.reads {
                    *left.entry(at).or_default() += 1;
                }
                for &key in &b.reads {
                    if let Some(n) = left.get_mut(&key)
                        && *n > 0
                    {
                        *n -= 1;
                        continue;
                    }
                    let (handle, at) = (key >> 32, (key & 0xffff_ffff) as u64);
                    let (view, bytes) = match handle {
                        0x1000..=0x1fff => (Some(((handle - 0x1000) as u32, 1, 0u8)), 4),
                        0x3000..=0x3fff => (Some(((handle - 0x3000) as u32, 1, 2u8)), 16),
                        _ => (None, 4),
                    };
                    match view.and_then(|v| reach.of(v)) {
                        Some(Reach::BOUNDED) => {}
                        Some(shown) if at + bytes <= u64::from(shown) => {}
                        Some(shown) => return Err(format!("lane {lane}: a read of {bytes} bytes at {at} through {handle:#x}, which shows {shown}")),
                        None => return Err(format!("lane {lane}: a read through {handle:#x} at {at} that the program does not do")),
                    }
                }
                reads.0 += a.reads.len();
                reads.1 += b.reads.len();
            }
        }
        Ok((reads.0, reads.1, carried))
    }

    /// Lanes 100 and up read through every kind of view, at offsets inside what the view
    /// shows and past it: with two passes no thread gets there, with four the threads 4 and
    /// up do in their last pass.
    fn reads_behind_a_lanes_branch() -> Fx {
        let mut f = fx_views();
        let v = f.views.unwrap();
        let (k8, k100) = (f.m.i32(8), f.m.i32(100));
        // (Every pass reads this one.)
        let x = f.read_view(0, v.lists, k8);
        let tid = f.tid;
        let late = f.m.cmp(0, pred::IUGE, tid, k100);
        let after = when(&mut f, 0, late, &|f, b| {
            let v = f.views.unwrap();
            let (k92, k96, k252, k256, k257, wide, two, k0) = (f.m.i32(92), f.m.i32(96), f.m.i32(252), f.m.i32(256), f.m.i32(257), f.m.i32(0xfffc), f.m.i32(2), f.m.i32(0));
            let far = f.m.bin(b, Bin::Mul, x, k257);
            let far = f.m.bin(b, Bin::And, far, wide);
            let index = f.umin(b, x, 255);
            let clamped = f.m.bin(b, Bin::Shl, index, two);
            let slot = f.umin(b, x, 999);
            let heap = f.heap_view(b, slot);
            let values = [
                f.read_view(b, v.root, k252),
                f.read_view(b, v.root, k256),
                f.read_view(b, v.shifts, clamped),
                f.read_view(b, v.shifts, far),
                f.read_view(b, v.direct, k92),
                f.read_view(b, v.direct, k96),
                f.read_view(b, v.lists, far),
                f.read_view(b, heap, k0),
                f.read_constants(b, 3),
                f.read_constants(b, 4),
            ];
            let tid = f.tid;
            for pair in values.chunks(2) {
                f.show(b, [tid, pair[0], pair[1], x]);
            }
        });
        f.m.terminate(after, Term::Ret);
        f
    }

    #[test]
    fn safe_moves_a_read_behind_a_condition_only_inside_what_its_view_shows() {
        let reach = test_reach();
        let (root, shifts, direct, lists, constants) = (root_handle(ROOT, 0), root_handle(SHIFTS, 0), root_handle(DIRECT, 0), root_handle(LISTS, 0), root_handle(CONSTANTS, 2));
        for passes in [2, 4] {
            let (plain, moved, c) = harmless(&reads_behind_a_lanes_branch, passes, Carry::Safe, &reach).unwrap();
            // The read every pass does, and of the eight behind the branch the four that
            // are inside their views for every value of their offsets.
            assert_eq!((c.reads, c.kept, c.other, c.in_loops), (9, 5, 4, 0), "{passes} passes");
            assert_eq!((c.blocks, c.flags, c.phis), (0, 0, 0), "nothing is added");
            // Plain: the first read in every pass, and the eight raw reads and two rows of
            // constants in the last pass of the threads 4 and up, if there are four passes.
            let behind = if passes == 4 { 3 * 28 * 10 } else { 0 };
            assert_eq!(plain, 3 * 32 * passes as usize + behind);
            // Moved: each thread reads the five once and the constants' row 3 once, and what
            // stays as often as before.
            assert_eq!(moved, 3 * 32 * 6 + behind / 10 * 5);
            let (m, _) = {
                let mut f = reads_behind_a_lanes_branch();
                assert!(f.m.fold_mesh_wave32(passes, f.i32t));
                let c = f.m.carry_mesh_fold_reads_within(Carry::Safe, &reach);
                (f.m, c)
            };
            // Thread 0 never gets behind the branch: it reads what moved, and nothing else.
            let mem = memory(1);
            let r = run(&m, 0, &mem);
            let x = mem(lists << 32 | 8);
            let far = i64::from((x as u32).wrapping_mul(257) & 0xfffc);
            let mut expected = vec![lists << 32 | 8, root << 32 | 252, shifts << 32 | (x.min(255) << 2), direct << 32 | 92, lists << 32 | far, constants << 32 | 48];
            let mut got = r.reads.clone();
            expected.sort_unstable();
            got.sort_unstable();
            assert_eq!(got, expected, "{passes} passes");
            assert!(r.outputs.is_empty());
        }
        // The control: the plain move reads past the root view and through the view heap.
        let hoisted = harmless(&reads_behind_a_lanes_branch, 2, Carry::Hoist, &reach);
        assert!(hoisted.is_err(), "the check finds what the plain move does: {hoisted:?}");
        // And with nothing known of the views, only the read every pass does moves.
        let (_, _, c) = harmless(&reads_behind_a_lanes_branch, 2, Carry::Safe, &Reach::default()).unwrap();
        assert_eq!((c.reads, c.kept, c.other), (9, 1, 8));
    }

    #[test]
    fn safe_moves_a_view_heap_read_every_pass_does() {
        let build = || {
            let mut f = fx_views();
            let k16 = f.m.i32(16);
            let v = f.views.unwrap();
            let slot = f.read_view(0, v.lists, k16);
            let slot = f.umin(0, slot, 999);
            let heap = f.heap_view(0, slot);
            let x = f.read_view(0, heap, k16);
            let tid = f.tid;
            f.show(0, [tid, x, x, x]);
            f.m.terminate(0, Term::Ret);
            f
        };
        for passes in 2..=4 {
            let (plain, moved, c) = harmless(&build, passes, Carry::Safe, &Reach::default()).unwrap();
            assert_eq!((c.reads, c.kept, c.other), (2, 2, 0), "pass 0 reads them in any case");
            assert_eq!((plain, moved), (3 * 32 * 2 * passes as usize, 3 * 32 * 2));
        }
    }

    #[test]
    fn the_most_an_offset_can_be_is_read_from_its_arithmetic() {
        let mut f = fx_views();
        let v = f.views.unwrap();
        let (k8, two, k255, k60, k5, k31) = (f.m.i32(8), f.m.i32(2), f.m.i32(255), f.m.i32(60), f.m.i32(5), f.m.i32(31));
        let x = f.read_view(0, v.lists, k8);
        assert_eq!(f.m.most(x, MOST_DEPTH), u64::from(u32::MAX), "a value read: anything");
        assert_eq!(f.m.most(k60, MOST_DEPTH), 60);
        let masked = f.m.bin(0, Bin::And, x, k255);
        assert_eq!(f.m.most(masked, MOST_DEPTH), 255);
        let shifted = f.m.bin(0, Bin::Shl, masked, two);
        assert_eq!(f.m.most(shifted, MOST_DEPTH), 1020);
        let clamped = f.umin(0, x, 2_097_151);
        let at = f.m.bin(0, Bin::Shl, clamped, two);
        assert_eq!(f.m.most(at, MOST_DEPTH), 0x7f_fffc, "the heap tables' last dword");
        let sum = f.m.bin(0, Bin::Add, at, k60);
        assert_eq!(f.m.most(sum, MOST_DEPTH), 0x7f_fffc + 60);
        let down = f.m.bin(0, Bin::LShr, x, k5);
        assert_eq!(f.m.most(down, MOST_DEPTH), u64::from(u32::MAX >> 5));
        let words = f.m.bin(0, Bin::Shl, down, two);
        assert_eq!(f.m.most(words, MOST_DEPTH), u64::from(u32::MAX >> 5) << 2);
        // What can wrap is anything: a sum past 32 bits, a shift that loses bits, a
        // difference.
        let wrapped = f.m.bin(0, Bin::Add, x, k60);
        assert_eq!(f.m.most(wrapped, MOST_DEPTH), u64::from(u32::MAX));
        let lost = f.m.bin(0, Bin::Shl, x, k31);
        assert_eq!(f.m.most(lost, MOST_DEPTH), u64::from(u32::MAX));
        let less = f.m.bin(0, Bin::Sub, masked, k60);
        assert_eq!(f.m.most(less, MOST_DEPTH), u64::from(u32::MAX));
        let either = f.m.select(0, f.tid, masked, shifted);
        assert_eq!(f.m.most(either, MOST_DEPTH), 1020);
        // A handle's view: the register, the space and the class, through the annotation;
        // none for the view heap's.
        assert_eq!(f.m.root_binding(v.shifts), Some((SHIFTS, 1, 0)));
        assert_eq!(f.m.root_binding(v.constants), Some((CONSTANTS, 1, 2)));
        let heap = f.heap_view(0, masked);
        assert_eq!(f.m.root_binding(heap), None);
    }

    #[test]
    fn safe_random_programs_write_the_same_and_no_read_leaves_its_view() {
        let reach = test_reach();
        let (mut plain, mut moved, mut kept, mut stay, mut values) = (0, 0, 0, 0, 0);
        let mut hoist_caught = 0;
        for seed in 1..=400u64 {
            for first_lane in [true, false] {
                let passes = 2 + (seed % 3) as u32;
                let build = || random_program_of(fx_views(), seed, first_lane);
                let (a, b, c) = harmless(&build, passes, Carry::Safe, &reach).unwrap_or_else(|why| panic!("seed {seed}, first lane {first_lane}: {why}"));
                assert_eq!((c.blocks, c.flags, c.phis), (0, 0, 0), "nothing is added");
                plain += a;
                moved += b;
                kept += c.kept;
                stay += c.other + c.in_loops;
                values += c.values;
                // The control: the same check on the plain move.
                hoist_caught += usize::from(harmless(&build, passes, Carry::Hoist, &reach).is_err());
            }
        }
        println!("safe: {kept} reads moved, {stay} stay, {values} values moved; reads {plain} plain, {moved} moved; the plain move caught in {hoist_caught} of 800 programs");
        assert!(kept > 200 && stay > 50 && values > 500, "the programs exercise the pass: {kept} reads moved, {stay} stay, {values} values");
        assert!(hoist_caught > 10, "the check finds the plain move's reads: {hoist_caught} programs");
    }
}
