//! [`MASKS`](super::MASKS): the algebra of the lane masks (`Module::simplify_masks`).
//!
//! The lowering carries each console block's lane mask as an `i1` and builds the mask of a
//! join from the masks and flags of the ways into it: chains of `select i1 c, i1 a, i1 b`,
//! `and`, `or` and `xor` of `i1`s. A chain asks again what the branches above it have
//! already answered, tests one condition at several depths, and picks between arms that are
//! the same value on this path (`19acd330dacc8f32`: 2,375 such instructions, 1,589 of them
//! selects). [`FACTS`](super::FACTS) and [`GUARDED`](super::GUARDED) replace a condition
//! by its constant where the instruction that reads it stands behind the branch; they do
//! not see a chain made above the branch and read behind it, nor that two chains are one
//! function.
//!
//! Here every `i1` made by `select`, `and`, `or` or `xor` of `i1`s is read as a boolean
//! function of the `i1`s that are not (compares, joins, calls' results: the atoms), held
//! as a reduced ordered decision diagram with complement edges, so two chains that are the
//! same function are one diagram. Per block, the care set is what the branches above it
//! say: a block with one way in, from a conditional branch, has the branch's condition (or
//! its opposite) beside what its dominator has. A function read in a block needs to be
//! right only where the block's care set holds ([`Diagrams::restrict`]).
//!
//! - A chain that something other than a chain reads (a root) is made again in front of
//!   itself from the diagram of its function under its block's care set: one `select` per
//!   diagram node that no instruction above has made, one more for a complement. It is
//!   remade only where that takes fewer instructions than the chain itself still needs;
//!   else the chain stays (and its values serve the diagrams below it).
//! - A reader in a block that knows more than the root's block reads the function under
//!   its own care set, where that is a constant, an atom or a value already made.
//! - Nothing is changed unless the module then has fewer of these instructions: the walk
//!   is done once without making anything, and repeated for real if it gains.
//!
//! Exact: every value read is the same for every input. An atom keeps its instruction and
//! its place; a made `select` stands in front of the chain it replaces, where every atom
//! of the chain is made; a function of atoms is the same value wherever its atoms are
//! (they dominate it, and no path from them to a reader makes them again without passing
//! them). No float is touched. What it rests on: an `i1` atom is one bit, the same for
//! every reader (no instruction the lowering emits carries a flag that would make its
//! result poison; an `undef` `i1` constant is no atom, and a chain that reads one is left
//! as it stands).

use std::collections::HashSet;

use super::super::{Bin, FxHashMap, Inst, Module, Op, Term, V, for_each_operand};
use super::map_operands;

/// The constant edges of a [`Diagrams`]: the terminal, and its complement.
const TRUE: u32 = 0;
const FALSE: u32 = 1;
/// No diagram: an atom, or an instruction of another type.
const NONE: u32 = u32::MAX;
/// How many nodes one operation may add before its chain is left as an atom.
const STEP: usize = 4096;
/// How many nodes a module's diagrams may have.
const MOST: usize = 1 << 20;
/// How deep an operation may recurse (the atoms of one function, top to bottom).
const DEPTH: u32 = 400;

#[cfg(test)]
thread_local! {
    /// Tests: 1 takes the opposite of each branch fact (the control: a wrong care set must
    /// change what a random program shows); 2 accepts a walk that does not gain.
    pub(super) static BREAK: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

fn broken(how: u8) -> bool {
    #[cfg(test)]
    {
        BREAK.with(std::cell::Cell::get) == how
    }
    #[cfg(not(test))]
    {
        let _ = how;
        false
    }
}

/// Reduced ordered decision diagrams with complement edges. An edge is a node's index
/// shifted left once, with bit 0 set for the complement; node 0 is the terminal. A node
/// tests the atom of its level (the higher level nearer the root) and has a `hi` edge,
/// never a complement, and a `lo` edge.
struct Diagrams {
    var: Vec<u32>,
    hi: Vec<u32>,
    lo: Vec<u32>,
    unique: FxHashMap<(u32, u32, u32), u32>,
    ands: FxHashMap<(u32, u32), u32>,
    restricts: FxHashMap<(u32, u32), u32>,
    limit: usize,
    /// The operation under way ran out of nodes or depth: its result is not to be used.
    over: bool,
}

impl Diagrams {
    fn new() -> Self {
        Self {
            var: vec![0],
            hi: vec![TRUE],
            lo: vec![TRUE],
            unique: FxHashMap::default(),
            ands: FxHashMap::default(),
            restricts: FxHashMap::default(),
            limit: STEP,
            over: false,
        }
    }

    /// Before an operation: what it may add.
    fn begin(&mut self) {
        self.over = false;
        self.limit = (self.var.len() + STEP).min(MOST);
    }

    /// After an operation: whether its result is void.
    fn failed(&mut self) -> bool {
        std::mem::take(&mut self.over)
    }

    /// The level an edge's node tests (0: the terminal, below every atom).
    fn level(&self, e: u32) -> u32 {
        self.var[(e >> 1) as usize]
    }

    fn mk(&mut self, v: u32, hi: u32, lo: u32) -> u32 {
        if hi == lo {
            return hi;
        }
        if hi & 1 != 0 {
            return self.mk(v, hi ^ 1, lo ^ 1) ^ 1;
        }
        if let Some(&n) = self.unique.get(&(v, hi, lo)) {
            return n << 1;
        }
        if self.over || self.var.len() >= self.limit {
            self.over = true;
            return TRUE;
        }
        let n = self.var.len() as u32;
        self.var.push(v);
        self.hi.push(hi);
        self.lo.push(lo);
        self.unique.insert((v, hi, lo), n);
        n << 1
    }

    /// `e` where the atom of level `v` is true, and where it is false.
    fn cofactors(&self, e: u32, v: u32) -> (u32, u32) {
        let n = (e >> 1) as usize;
        if n == 0 || self.var[n] != v {
            return (e, e);
        }
        let neg = e & 1;
        (self.hi[n] ^ neg, self.lo[n] ^ neg)
    }

    /// The atom of level `v`.
    fn atom(&mut self, v: u32) -> u32 {
        self.mk(v, TRUE, FALSE)
    }

    fn and(&mut self, f: u32, g: u32, depth: u32) -> u32 {
        if f == FALSE || g == FALSE || f == g ^ 1 {
            return FALSE;
        }
        if f == TRUE || f == g {
            return g;
        }
        if g == TRUE {
            return f;
        }
        let key = if f < g { (f, g) } else { (g, f) };
        if let Some(&r) = self.ands.get(&key) {
            return r;
        }
        if depth > DEPTH {
            self.over = true;
            return TRUE;
        }
        let v = self.level(f).max(self.level(g));
        let (f1, f0) = self.cofactors(f, v);
        let (g1, g0) = self.cofactors(g, v);
        let hi = self.and(f1, g1, depth + 1);
        let lo = self.and(f0, g0, depth + 1);
        let r = self.mk(v, hi, lo);
        if !self.over {
            self.ands.insert(key, r);
        }
        r
    }

    fn or(&mut self, f: u32, g: u32, depth: u32) -> u32 {
        self.and(f ^ 1, g ^ 1, depth) ^ 1
    }

    fn ite(&mut self, c: u32, t: u32, f: u32) -> u32 {
        let a = self.and(c, t, 0);
        let b = self.and(c ^ 1, f, 0);
        self.or(a, b, 0)
    }

    fn xor(&mut self, a: u32, b: u32) -> u32 {
        self.ite(a, b ^ 1, b)
    }

    /// A function that is `f` wherever `care` holds, and has no more nodes on any path than
    /// `f` (Coudert and Madre's restrict): where `care` rules one value of an atom out, `f`
    /// is read at the other.
    fn restrict(&mut self, f: u32, care: u32, depth: u32) -> u32 {
        if care == TRUE || care == FALSE || f >> 1 == 0 {
            return f;
        }
        if f == care {
            return TRUE;
        }
        if f == care ^ 1 {
            return FALSE;
        }
        if let Some(&r) = self.restricts.get(&(f, care)) {
            return r;
        }
        if depth > DEPTH {
            self.over = true;
            return f;
        }
        let (lf, lc) = (self.level(f), self.level(care));
        let r = if lc > lf {
            // `f` does not ask this atom: either value of it may hold.
            let (c1, c0) = self.cofactors(care, lc);
            let either = self.or(c1, c0, depth + 1);
            self.restrict(f, either, depth + 1)
        } else {
            let (f1, f0) = self.cofactors(f, lf);
            let (c1, c0) = self.cofactors(care, lf);
            if c1 == FALSE {
                self.restrict(f0, c0, depth + 1)
            } else if c0 == FALSE {
                self.restrict(f1, c1, depth + 1)
            } else {
                let hi = self.restrict(f1, c1, depth + 1);
                let lo = self.restrict(f0, c0, depth + 1);
                self.mk(lf, hi, lo)
            }
        };
        if !self.over {
            self.restricts.insert((f, care), r);
        }
        r
    }

    /// How many nodes `e` has.
    fn size(&self, e: u32) -> usize {
        let mut seen = HashSet::new();
        let mut stack = vec![e >> 1];
        while let Some(n) = stack.pop() {
            if n != 0 && seen.insert(n) {
                stack.push(self.hi[n as usize] >> 1);
                stack.push(self.lo[n as usize] >> 1);
            }
        }
        seen.len()
    }

    /// Whether node `n` is an atom by itself (its instruction is its value).
    fn is_atom(&self, n: u32) -> bool {
        self.hi[n as usize] == TRUE && self.lo[n as usize] == FALSE
    }
}

/// What the walk over the dominator tree knows where it stands.
struct Walk {
    /// Per diagram node: a value that is the node's function here.
    made: FxHashMap<u32, V>,
    /// Per diagram node: a value that is the complement of its function here.
    made_not: FxHashMap<u32, V>,
    /// What to take out of `made` (`false`) or `made_not` (`true`) on the way up.
    undo: Vec<(bool, u32)>,
    /// Per level: the atom's instruction.
    atoms: Vec<u32>,
    /// The instructions made so far.
    count: u32,
    /// The first instruction a real walk makes (`insts.len()` at its start); a walk that
    /// makes nothing numbers its values the same way.
    base: u32,
    yes: V,
    no: V,
}

impl Walk {
    /// The value of edge `e` here, if no instruction has to be made for it.
    fn value(&self, d: &Diagrams, e: u32) -> Option<V> {
        let n = e >> 1;
        if n == 0 {
            return Some(if e == TRUE { self.yes } else { self.no });
        }
        if e & 1 != 0 {
            return self.made_not.get(&n).copied();
        }
        if d.is_atom(n) {
            return Some(V::Inst(self.atoms[d.var[n as usize] as usize]));
        }
        self.made.get(&n).copied()
    }

    /// How many instructions edge `e` still needs here.
    fn cost(&self, d: &Diagrams, e: u32) -> usize {
        let mut seen: HashSet<(u32, bool)> = HashSet::new();
        let mut stack = vec![(e >> 1, e & 1 != 0)];
        while let Some((n, neg)) = stack.pop() {
            if n == 0 {
                continue;
            }
            if neg {
                if self.made_not.contains_key(&n) || !seen.insert((n, true)) {
                    continue;
                }
                stack.push((n, false));
            } else {
                if d.is_atom(n) || self.made.contains_key(&n) || !seen.insert((n, false)) {
                    continue;
                }
                let lo = d.lo[n as usize];
                stack.push((d.hi[n as usize] >> 1, false));
                stack.push((lo >> 1, lo & 1 != 0));
            }
        }
        seen.len()
    }

    fn note(&mut self, neg: bool, n: u32, v: V) {
        let map = if neg { &mut self.made_not } else { &mut self.made };
        if let std::collections::hash_map::Entry::Vacant(slot) = map.entry(n) {
            slot.insert(v);
            self.undo.push((neg, n));
        }
    }

    fn leave(&mut self, mark: usize) {
        while self.undo.len() > mark {
            let (neg, n) = self.undo.pop().expect("an entry above the mark");
            if neg {
                self.made_not.remove(&n);
            } else {
                self.made.remove(&n);
            }
        }
    }
}

impl Module {
    /// One `select i1` at the end of `body` (`None`: counted only), and its value.
    fn mask_select(&mut self, w: &mut Walk, body: Option<&mut Vec<u32>>, c: V, t: V, f: V) -> V {
        let i = w.base + w.count;
        w.count += 1;
        if let Some(body) = body {
            debug_assert_eq!(i as usize, self.insts.len());
            let ty = self.type_of(c);
            self.insts.push(Inst { ty, op: Op::Select(c, t, f) });
            body.push(i);
        }
        V::Inst(i)
    }

    /// The value of edge `e` here, with the instructions it still needs at the end of
    /// `body` (`None`: counted only).
    fn mask_value(&mut self, d: &Diagrams, w: &mut Walk, mut body: Option<&mut Vec<u32>>, e: u32) -> V {
        let mut stack = vec![(e >> 1, e & 1 != 0)];
        while let Some(&(n, neg)) = stack.last() {
            let this = n << 1 | u32::from(neg);
            if w.value(d, this).is_some() {
                stack.pop();
                continue;
            }
            if neg {
                let Some(x) = w.value(d, n << 1) else {
                    stack.push((n, false));
                    continue;
                };
                let (yes, no) = (w.yes, w.no);
                let v = self.mask_select(w, body.as_mut().map(|b| &mut **b), x, no, yes);
                w.note(true, n, v);
            } else {
                let (hi, lo) = (d.hi[n as usize], d.lo[n as usize]);
                let Some(t) = w.value(d, hi) else {
                    stack.push((hi >> 1, false));
                    continue;
                };
                let Some(f) = w.value(d, lo) else {
                    stack.push((lo >> 1, lo & 1 != 0));
                    continue;
                };
                let c = V::Inst(w.atoms[d.var[n as usize] as usize]);
                let v = self.mask_select(w, body.as_mut().map(|b| &mut **b), c, t, f);
                w.note(false, n, v);
            }
            stack.pop();
        }
        w.value(d, e).expect("the edge was made")
    }

    /// [`MASKS`](super::MASKS): see the module's notes. Whether the module changed.
    pub(super) fn simplify_masks(&mut self) -> bool {
        if self.blocks.is_empty() || self.insts.is_empty() {
            return false;
        }
        let i1 = self.int(1);
        let (yes, no) = (self.bool(true), self.bool(false));
        let tree = self.dominator_tree();
        let n = self.insts.len();
        // Where each instruction stands in the walk (from 1; 0: in no reached block): an
        // atom's level. The later atom is nearer a diagram's root, as the lowering's chains
        // ask the later condition first.
        let mut place = vec![0u32; n];
        let mut atoms = vec![0u32];
        for &b in &tree.order {
            for &i in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                place[i as usize] = atoms.len() as u32;
                atoms.push(i);
            }
        }
        // The chains' functions.
        let mut d = Diagrams::new();
        let mut func = vec![NONE; n];
        let edge = |m: &Module, d: &mut Diagrams, func: &[u32], v: V| -> Option<u32> {
            match v {
                V::Inst(i) if func[i as usize] != NONE => Some(func[i as usize]),
                V::Inst(i) if place[i as usize] != 0 => Some(d.atom(place[i as usize])),
                V::Const(_) => m.int_value(v).map(|k| if k != 0 { TRUE } else { FALSE }),
                _ => None,
            }
        };
        let mut any = false;
        for &b in &tree.order {
            for k in 0..self.blocks[b].body.len() {
                let i = self.blocks[b].body[k] as usize;
                if self.insts[i].ty != i1 {
                    continue;
                }
                d.begin();
                let e = match self.insts[i].op {
                    Op::Select(c, t, f) => {
                        let (Some(c), Some(t), Some(f)) =
                            (edge(self, &mut d, &func, c), edge(self, &mut d, &func, t), edge(self, &mut d, &func, f))
                        else {
                            continue;
                        };
                        d.ite(c, t, f)
                    }
                    Op::Bin(op @ (Bin::And | Bin::Or | Bin::Xor), x, y) => {
                        let (Some(x), Some(y)) = (edge(self, &mut d, &func, x), edge(self, &mut d, &func, y)) else {
                            continue;
                        };
                        match op {
                            Bin::And => d.and(x, y, 0),
                            Bin::Or => d.or(x, y, 0),
                            _ => d.xor(x, y),
                        }
                    }
                    _ => continue,
                };
                if d.failed() {
                    continue;
                }
                func[i] = e;
                any = true;
            }
        }
        if !any {
            return false;
        }
        // The care sets.
        let mut care = vec![TRUE; self.blocks.len()];
        for &b in &tree.order[1..] {
            let mut c = care[tree.idom[b]];
            if let [p] = tree.preds[b][..]
                && let Some(Term::CondBr(cond, t, f)) = self.blocks[p].term
                && t != f
            {
                d.begin();
                if let Some(mut fact) = edge(self, &mut d, &func, cond) {
                    if (f == b) != broken(1) {
                        fact ^= 1;
                    }
                    let both = d.and(c, fact, 0);
                    // (A care set nothing satisfies: a block no run reaches; nothing is
                    // learnt from its branch.)
                    if !d.failed() && both != FALSE {
                        c = both;
                    }
                }
            }
            care[b] = c;
        }
        // The roots: chains that something other than a chain reads.
        let mut root = vec![false; n];
        for &b in &tree.order {
            for &i in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                if func[i as usize] != NONE {
                    continue;
                }
                for_each_operand(&self.insts[i as usize].op, |v| {
                    if let V::Inst(o) = v
                        && func[o as usize] != NONE
                    {
                        root[o as usize] = true;
                    }
                });
            }
            if let Some(Term::CondBr(V::Inst(o), ..)) = self.blocks[b].term
                && func[o as usize] != NONE
            {
                root[o as usize] = true;
            }
        }
        // The chains' instructions something reads: the roots and what they are made of.
        let mut read = vec![false; n];
        let mut todo: Vec<u32> = (0..n as u32).filter(|&i| root[i as usize]).collect();
        let mut chains = 0usize;
        while let Some(i) = todo.pop() {
            if std::mem::replace(&mut read[i as usize], true) {
                continue;
            }
            chains += 1;
            for_each_operand(&self.insts[i as usize].op, |v| {
                if let V::Inst(o) = v
                    && func[o as usize] != NONE
                {
                    todo.push(o);
                }
            });
        }
        let plan = Plan { tree: &tree, func: &func, care: &care, root: &root, atoms: &atoms, yes, no, chains };
        // Once to count, then for real.
        let Some((after, reads)) = self.walk_masks(&mut d, &plan, false) else {
            return false;
        };
        // (A reader that takes a value already there adds nothing, and may leave its chain
        // unread.)
        if !(after < chains || (after == chains && reads) || broken(2)) {
            return false;
        }
        self.walk_masks(&mut d, &plan, true);
        true
    }

    /// The walk of [`Self::simplify_masks`]: gives how many of the chains' instructions the
    /// module has after it, made and kept, and whether a reader took a value under its own
    /// block's care set (`None`: nothing would change). With `real`, the module is changed;
    /// without, nothing is.
    fn walk_masks(&mut self, d: &mut Diagrams, plan: &Plan<'_>, real: bool) -> Option<(usize, bool)> {
        let n = plan.func.len();
        let mut w = Walk {
            made: FxHashMap::default(),
            made_not: FxHashMap::default(),
            undo: Vec::new(),
            atoms: plan.atoms.to_vec(),
            count: 0,
            base: n as u32,
            yes: plan.yes,
            no: plan.no,
        };
        // Per root: the value its readers take (itself where its chain stays).
        let mut settled: Vec<Option<V>> = vec![None; n];
        // The chains' instructions that stay.
        let mut kept = vec![false; n];
        let mut kept_count = 0usize;
        let mut changed = false;
        let mut reads_changed = false;
        // (block, the undo mark to return to: `usize::MAX` on the way down)
        let mut stack = vec![(0usize, usize::MAX)];
        while let Some((b, mark)) = stack.pop() {
            if mark != usize::MAX {
                w.leave(mark);
                continue;
            }
            stack.push((b, w.undo.len()));
            for &child in plan.tree.children[b].iter().rev() {
                stack.push((child, usize::MAX));
            }
            let old = if real { std::mem::take(&mut self.blocks[b].body) } else { self.blocks[b].body.clone() };
            let mut body: Vec<u32> = Vec::with_capacity(if real { old.len() } else { 0 });
            for &i in &old {
                let iu = i as usize;
                if plan.func[iu] == NONE {
                    // A reader that is no chain: each chain it reads, under this block's
                    // care set, where that needs no instruction.
                    if plan.care[b] != TRUE {
                        let mut reads: Vec<(V, V)> = Vec::new();
                        let mut operands: Vec<u32> = Vec::new();
                        for_each_operand(&self.insts[iu].op, |v| {
                            if let V::Inst(o) = v
                                && (o as usize) < n
                                && plan.func[o as usize] != NONE
                            {
                                operands.push(o);
                            }
                        });
                        for o in operands {
                            let f = plan.func[o as usize];
                            d.begin();
                            let h = d.restrict(f, plan.care[b], 0);
                            if !d.failed()
                                && h != f
                                && let Some(v) = w.value(d, h)
                            {
                                reads.push((V::Inst(o), v));
                            }
                        }
                        if !reads.is_empty() {
                            changed = true;
                            reads_changed = true;
                            if real {
                                map_operands(&mut self.insts[iu].op, |v| reads.iter().find(|r| r.0 == v).map_or(v, |r| r.1));
                            }
                        }
                    }
                    body.push(i);
                    continue;
                }
                if plan.root[iu] {
                    let f = plan.func[iu];
                    d.begin();
                    let mut g = d.restrict(f, plan.care[b], 0);
                    if d.failed() || d.size(g) > d.size(f) {
                        g = f;
                    }
                    // What the chain itself still needs: its instructions down to the
                    // roots above it (settled) and to what stays already.
                    let mut cone: Vec<u32> = Vec::new();
                    let mut seen: HashSet<u32> = HashSet::new();
                    let mut todo = vec![i];
                    while let Some(x) = todo.pop() {
                        let xu = x as usize;
                        if kept[xu] || !seen.insert(x) {
                            continue;
                        }
                        cone.push(x);
                        for_each_operand(&self.insts[xu].op, |v| {
                            if let V::Inst(o) = v
                                && (o as usize) < n
                                && plan.func[o as usize] != NONE
                                && settled[o as usize].is_none()
                            {
                                todo.push(o);
                            }
                        });
                    }
                    if w.cost(d, g) < cone.len() {
                        let v = self.mask_value(d, &mut w, if real { Some(&mut body) } else { None }, g);
                        settled[iu] = Some(v);
                        changed = true;
                    } else {
                        for &x in &cone {
                            kept[x as usize] = true;
                            let e = plan.func[x as usize];
                            if e >> 1 != 0 && !(e & 1 == 0 && d.is_atom(e >> 1)) {
                                w.note(e & 1 != 0, e >> 1, V::Inst(x));
                            }
                        }
                        kept_count += cone.len();
                        settled[iu] = Some(V::Inst(i));
                    }
                }
                body.push(i);
            }
            if real {
                self.blocks[b].body = body;
            }
            // The branch at the block's end reads its condition the same way.
            if plan.care[b] != TRUE
                && let Some(Term::CondBr(V::Inst(o), t, f)) = self.blocks[b].term
                && (o as usize) < n
                && plan.func[o as usize] != NONE
            {
                let func = plan.func[o as usize];
                d.begin();
                let h = d.restrict(func, plan.care[b], 0);
                if !d.failed()
                    && h != func
                    && let Some(v) = w.value(d, h)
                {
                    changed = true;
                    reads_changed = true;
                    if real {
                        self.blocks[b].term = Some(Term::CondBr(v, t, f));
                    }
                }
            }
        }
        if !changed {
            return None;
        }
        if real {
            // Every reader of a root that was made again reads the new value.
            let swap = |v: V| match v {
                V::Inst(o) if (o as usize) < n => settled[o as usize].unwrap_or(v),
                _ => v,
            };
            for &b in &plan.tree.order {
                for k in 0..self.blocks[b].phis.len() + self.blocks[b].body.len() {
                    let phis = self.blocks[b].phis.len();
                    let i = if k < phis { self.blocks[b].phis[k] } else { self.blocks[b].body[k - phis] };
                    map_operands(&mut self.insts[i as usize].op, &swap);
                }
                if let Some(Term::CondBr(c, t, f)) = self.blocks[b].term {
                    self.blocks[b].term = Some(Term::CondBr(swap(c), t, f));
                }
            }
        }
        debug_assert!(kept_count <= plan.chains);
        Some((w.count as usize + kept_count, reads_changed))
    }
}

/// What [`Module::walk_masks`] works from.
struct Plan<'a> {
    tree: &'a super::Tree,
    /// Per instruction: its function's edge, or [`NONE`].
    func: &'a [u32],
    /// Per block: its care set's edge.
    care: &'a [u32],
    /// Per instruction: a chain that something other than a chain reads.
    root: &'a [bool],
    /// Per level: the atom's instruction.
    atoms: &'a [u32],
    yes: V,
    no: V,
    /// How many chain instructions the module has that something reads.
    chains: usize,
}

#[cfg(test)]
mod tests {
    use super::super::model::{Bench, Rng, Shown, is_mask_op, run};
    use super::super::{ALL, MASKS};
    use super::*;

    /// How many `i1` inputs the random programs read: every setting of them is run.
    const INPUTS: u32 = 9;

    /// What the module shows where input `k` is bit `k` of `inputs`.
    fn shown(m: &Module, inputs: u64) -> Shown {
        run(m, &|name, a| match name {
            "arg.i1" => inputs >> (a[0] & 63) & 1,
            "arg.i32" => 0x1000 + a[0],
            _ => panic!("the programs call nothing else: {name}"),
        })
    }

    /// The module after the pass and the dead code's removal, and whether the pass changed it.
    fn passed(mut f: Bench) -> (Bench, bool) {
        let did = f.m.simplify_masks();
        let effects = f.m.effects();
        f.m.drop_dead_insts(&effects);
        (f, did)
    }

    fn masks_of(f: &Bench) -> usize {
        f.count(&is_mask_op)
    }

    /// What block `b` shows first: the argument of its first call with an effect.
    fn first_shown(f: &Bench, b: usize) -> V {
        f.m.blocks[b]
            .body
            .iter()
            .find_map(|&i| match &f.m.insts[i as usize].op {
                Op::Call(func, args) if f.m.funcs[*func as usize].name.starts_with("show.") => Some(args[0]),
                _ => None,
            })
            .expect("the block shows something")
    }

    #[test]
    fn a_chain_made_above_a_branch_is_read_as_what_the_branch_says() {
        let build = || {
            let mut f = Bench::new();
            let (c, a, x) = (f.arg_i1(0, 0), f.arg_i1(0, 1), f.arg_i1(0, 2));
            let mask = f.m.select(0, c, a, x);
            let (then, other) = (f.m.new_block(), f.m.new_block());
            f.m.terminate(0, Term::CondBr(c, then, other));
            for b in [then, other] {
                f.show(b, mask);
                f.m.terminate(b, Term::Ret);
            }
            (f, a, x, then, other)
        };
        let (plain, ..) = build();
        let (f, a, x, then, other) = build();
        let (f, did) = passed(f);
        assert!(did);
        assert_eq!(first_shown(&f, then), a, "behind the branch taken the mask is its first arm");
        assert_eq!(first_shown(&f, other), x, "behind the branch not taken it is its second");
        assert_eq!(masks_of(&f), 0, "and nothing reads the select");
        for inputs in 0..8 {
            assert_eq!(shown(&plain.m, inputs), shown(&f.m, inputs));
        }
    }

    #[test]
    fn a_chain_that_asks_one_condition_twice_is_one_select() {
        let build = || {
            let mut f = Bench::new();
            // (The condition after the arms: the later atom is the one a diagram asks first.)
            let (a, x, c) = (f.arg_i1(0, 1), f.arg_i1(0, 2), f.arg_i1(0, 0));
            let inner = f.m.select(0, c, a, x);
            let outer = f.m.select(0, c, inner, x);
            let no = f.m.bool(false);
            let again = f.m.select(0, c, outer, no);
            let again = f.m.select(0, c, again, x);
            f.show(0, again);
            f.m.terminate(0, Term::Ret);
            f
        };
        let plain = build();
        assert_eq!(masks_of(&plain), 4);
        let (f, did) = passed(build());
        assert!(did);
        assert_eq!(masks_of(&f), 1, "c ? a : x");
        for inputs in 0..8 {
            assert_eq!(shown(&plain.m, inputs), shown(&f.m, inputs));
        }
    }

    #[test]
    fn arms_that_are_one_value_need_no_select() {
        let build = || {
            let mut f = Bench::new();
            let (c, a) = (f.arg_i1(0, 0), f.arg_i1(0, 1));
            let with = f.m.bin(0, Bin::And, a, c);
            let no = f.m.bool(false);
            let without = f.m.select(0, c, no, a);
            let either = f.m.bin(0, Bin::Or, with, without);
            f.show(0, either);
            f.m.terminate(0, Term::Ret);
            (f, a)
        };
        let (plain, _) = build();
        let (f, a) = build();
        let (f, did) = passed(f);
        assert!(did);
        assert_eq!(first_shown(&f, 0), a, "(a and c) or (a and not c) is a");
        assert_eq!(masks_of(&f), 0);
        for inputs in 0..4 {
            assert_eq!(shown(&plain.m, inputs), shown(&f.m, inputs));
        }
    }

    #[test]
    fn a_chain_with_nothing_to_gain_and_one_of_an_undefined_value_stay() {
        let mut f = Bench::new();
        let (c, a, x) = (f.arg_i1(0, 0), f.arg_i1(0, 1), f.arg_i1(0, 2));
        let mask = f.m.select(0, c, a, x);
        f.show(0, mask);
        // (An undefined arm is no atom: this select is not read as a function, though with
        // any one value for the arm it would be `c`.)
        let i1 = f.m.int(1);
        let undefined = f.m.undef(i1);
        let loose = f.m.select(0, c, undefined, c);
        f.show(0, loose);
        f.m.terminate(0, Term::Ret);
        let before = (f.m.insts.len(), f.m.blocks[0].body.clone());
        assert!(!f.m.simplify_masks());
        assert_eq!((f.m.insts.len(), f.m.blocks[0].body.clone()), before);
    }

    /// Random structured code from block `b` on: inputs, chains of `select`, `and`, `or`
    /// and `xor` over the `i1`s usable here (those of the blocks above among them),
    /// constants as arms, values shown as they are and as the condition of an `i32` select,
    /// branches on them with and without a second side, joins of `i1`s. Gives the block the
    /// code ends in.
    fn code(f: &mut Bench, r: &mut Rng, mut b: usize, usable: &mut Vec<V>, depth: u32) -> usize {
        let pick = |f: &mut Bench, r: &mut Rng, usable: &[V]| match r.below(8) {
            0 => f.m.bool(r.below(2) == 0),
            _ => usable[r.below(usable.len() as u32) as usize],
        };
        for _ in 0..3 + r.below(7) {
            match r.below(if depth == 0 { 8 } else { 11 }) {
                0 => {
                    let k = r.below(INPUTS);
                    let v = f.arg_i1(b, k);
                    usable.push(v);
                }
                1..=5 => {
                    let (x, y, z) = (pick(f, r, usable), pick(f, r, usable), pick(f, r, usable));
                    let v = match r.below(6) {
                        0 => f.m.bin(b, Bin::And, x, y),
                        1 => f.m.bin(b, Bin::Or, x, y),
                        2 => f.m.bin(b, Bin::Xor, x, y),
                        _ => f.m.select(b, x, y, z),
                    };
                    usable.push(v);
                }
                6 => {
                    let v = pick(f, r, usable);
                    f.show(b, v);
                }
                7 => {
                    let v = pick(f, r, usable);
                    let (one, other) = (f.arg_i32(b, r.below(4)), f.arg_i32(b, 4 + r.below(4)));
                    let picked = f.m.select(b, v, one, other);
                    f.show(b, picked);
                }
                _ => {
                    let c = pick(f, r, usable);
                    let two_sided = r.below(3) != 0;
                    let (then, join) = (f.m.new_block(), f.m.new_block());
                    let other = if two_sided { f.m.new_block() } else { join };
                    // (Either way round: the fact of a block is the condition or its opposite.)
                    let term = if r.below(2) == 0 { Term::CondBr(c, then, other) } else { Term::CondBr(c, other, then) };
                    f.m.terminate(b, term);
                    let mut inside = usable.clone();
                    let then_end = code(f, r, then, &mut inside, depth - 1);
                    f.m.terminate(then_end, Term::Br(join));
                    let mut incoming = vec![(*inside.last().expect("a value"), then_end)];
                    if two_sided {
                        let mut inside = usable.clone();
                        let other_end = code(f, r, other, &mut inside, depth - 1);
                        f.m.terminate(other_end, Term::Br(join));
                        incoming.push((*inside.last().expect("a value"), other_end));
                    } else {
                        incoming.push((*usable.last().expect("a value"), b));
                    }
                    if r.below(2) == 0 {
                        let i1 = f.m.int(1);
                        let joined = f.m.phi(join, i1);
                        f.m.set_phi(joined, incoming);
                        usable.push(joined);
                    }
                    b = join;
                }
            }
        }
        b
    }

    fn program(seed: u64) -> Bench {
        let mut f = Bench::new();
        let mut r = Rng::of(seed);
        let mut usable = vec![f.arg_i1(0, 0), f.arg_i1(0, 1)];
        let end = code(&mut f, &mut r, 0, &mut usable, 3);
        let last = *usable.last().expect("a value");
        f.show(end, last);
        f.m.terminate(end, Term::Ret);
        f
    }

    /// Whether the program of `seed` shows the same before and after `pass`, for every
    /// setting of its inputs.
    fn same(seed: u64, after: &Bench) -> Result<(), String> {
        let plain = program(seed);
        for inputs in 0..1u64 << INPUTS {
            let (a, b) = (shown(&plain.m, inputs), shown(&after.m, inputs));
            if a != b {
                return Err(format!("seed {seed}, inputs {inputs:#x}: {a:?} became {b:?}"));
            }
        }
        Ok(())
    }

    #[test]
    fn random_programs_show_the_same_with_fewer_mask_instructions() {
        let (mut before, mut after, mut changed, mut ran) = (0, 0, 0, 0);
        for seed in 1..=400u64 {
            let mut plain = program(seed);
            let effects = plain.m.effects();
            plain.m.drop_dead_insts(&effects);
            ran += shown(&plain.m, seed).len();
            let (made, did) = passed(program(seed));
            same(seed, &made).unwrap();
            changed += usize::from(did);
            before += masks_of(&plain);
            after += masks_of(&made);
            // The pass among the others, as a translation has it.
            let mut whole = program(seed);
            whole.m.optimise(ALL | MASKS);
            same(seed, &whole).unwrap();
        }
        println!("{changed} of 400 programs changed; mask instructions {before} -> {after}; {ran} values shown");
        assert!(ran > 1000, "the programs show values: {ran}");
        assert!(changed > 40, "the pass finds work in the programs: {changed}");
        assert!(after < before, "and they get shorter: {before} -> {after}");
    }

    /// The control: the same programs with each branch's fact taken the wrong way round
    /// (and a walk taken whether it gains or not) must show something else. Were this to
    /// pass with the facts wrong, the test above would prove nothing about them.
    #[test]
    fn control_wrong_branch_facts_are_seen() {
        let mut differ = 0;
        for seed in 1..=100u64 {
            BREAK.set(1);
            let (made, _) = passed(program(seed));
            BREAK.set(0);
            differ += usize::from(same(seed, &made).is_err());
        }
        assert!(differ > 5, "wrong facts change what {differ} of 100 programs show");
    }
}
