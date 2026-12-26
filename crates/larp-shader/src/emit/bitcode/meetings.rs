//! Even meetings: every wave of a thread group passes as many of the group barriers the
//! lowering put in (the meetings of a console wave's two host waves) whichever way it goes.
//!
//! A console wave of 64 lanes runs as two host waves of 32 that tell each other their halves of a
//! wave-wide value through group memory: each writes its dword, all wait at a barrier, both read.
//! In a group of several console waves each wave has dwords of its own, but a barrier waits for
//! the whole group. Behind a branch every lane of one console wave takes, and which another wave
//! of the group does not, the waves then pass a different number of barriers. From there on they
//! are not the same ones for all: a wave waits at a meeting of its own while another already
//! stands at the program's next `s_barrier`, and what lies between is read before it is written.
//! CS_ShadowUnifiedClearRT (eab96ed5d1684967) loses what one quarter of a tile found that way:
//! 62 of 1,464 tiles on an RTX 4080.
//!
//! The way with fewer meetings gets barriers of its own where it is entered, so that each way from
//! such a branch to where the ways meet again has the same number. Which barrier of one way falls
//! together with which of the other does not matter: the dwords are each wave's own, and what the
//! waves share they pass at the program's own barriers, which every wave reaches after the same
//! number again.
//!
//! Left as they are: a branch whose region has a loop with a meeting in it (how often it goes
//! round is not known), and one with an `s_barrier` of the program's in its region (the console's
//! waves wait there for each other too, so all of them take it).

use super::{Module, Op, Term, V, for_each_operand, successors};

/// What a [`Module::even_meetings`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Evened {
    /// Branches whose shorter ways got barriers.
    pub branches: usize,
    /// The barriers put in.
    pub barriers: usize,
    /// Branches with meetings that could not be evened: a loop holds one.
    pub left: usize,
}

/// The operations whose result can differ between the waves of a group whatever they are given.
/// (A first lane, a ballot or a sum over a wave is one value a wave, another in another wave only
/// if what goes in differs.)
const DIFFER: [&str; 9] = [
    "threadId",
    "flattenedThreadIdInGroup",
    "waveGetLaneIndex",
    "waveIsFirstLane",
    "wavePrefix",
    "atomic",
    "bufferUpdateCounter",
    "quad",
    "rayQuery",
];

impl Module {
    /// See the module's notes. `mode`: the barrier mode of the meetings; every other barrier
    /// that makes the group wait is the program's own.
    pub(crate) fn even_meetings(&mut self, mode: i64) -> Evened {
        let mut done = Evened::default();
        loop {
            let (put, left) = self.even_next(mode);
            done.left = left;
            if put == 0 {
                return done;
            }
            done.branches += 1;
            done.barriers += put;
        }
    }

    /// Evens the outermost branch that needs it: the barriers put in, and the branches that
    /// could not be evened if there was none.
    fn even_next(&mut self, mode: i64) -> (usize, usize) {
        let Some((meets, own)) = self.group_waits(mode) else {
            return (0, 0);
        };
        let n = self.blocks.len();
        let order = self.post_order();
        let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
        for &b in &order {
            for &s in successors(self.blocks[b].term).iter() {
                preds[s].push(b);
            }
        }
        // The ways on to the program's last end: the end most blocks lead to. A way that leads only
        // to another is no way to meet the others on: a wave that has ended is waited for no more.
        let leading_to = |end: usize| {
            let mut seen = vec![false; n];
            let mut stack = vec![end];
            while let Some(b) = stack.pop() {
                if !std::mem::replace(&mut seen[b], true) {
                    stack.extend(preds[b].iter().copied());
                }
            }
            seen
        };
        let Some((last, through)) = order
            .iter()
            .filter(|&&b| matches!(self.blocks[b].term, Some(Term::Ret)))
            .map(|&b| (b, leading_to(b)))
            .max_by_key(|(b, seen)| (seen.iter().filter(|&&s| s).count(), *b))
        else {
            return (0, 0);
        };
        let join = self.next_joins(&preds, &through, last);
        let differ = self.differ_by_wave(&order, &join);
        let mut left = 0;
        for &d in order.iter().rev() {
            let Some(Term::CondBr(V::Inst(c), ..)) = self.blocks[d].term else { continue };
            if !through[d] || join[d] == usize::MAX || !differ[c as usize] {
                continue;
            }
            let region = self.between(d, join[d], Some(&through));
            if region.iter().any(|&b| own[b]) || region.iter().all(|&b| meets[b] == 0) {
                continue;
            }
            let Some(ahead) = self.meetings_ahead(&region, &meets) else {
                left += 1;
                continue;
            };
            let mut put = 0;
            for &b in std::iter::once(&d).chain(region.iter().filter(|&&b| b != d)) {
                let Some(Term::CondBr(_, t, f)) = self.blocks[b].term else { continue };
                if t == f || !through[t] || !through[f] || ahead[t] == ahead[f] {
                    continue;
                }
                let short = ahead[t].abs_diff(ahead[f]);
                self.wait_on_the_way(b, if ahead[t] < ahead[f] { t } else { f }, short, mode);
                put += short;
            }
            if put > 0 {
                return (put, 0);
            }
        }
        (0, left)
    }

    /// Per block: how many meetings it has, and whether it has a barrier of the program's own the
    /// group waits at. None without a meeting.
    fn group_waits(&self, mode: i64) -> Option<(Vec<usize>, Vec<bool>)> {
        let mut meets = vec![0; self.blocks.len()];
        let mut own = vec![false; self.blocks.len()];
        for (b, block) in self.blocks.iter().enumerate() {
            for &i in &block.body {
                let Op::Call(f, args) = &self.insts[i as usize].op else { continue };
                if self.funcs[*f as usize].name != "dx.op.barrier" {
                    continue;
                }
                match args.get(1).and_then(|&m| self.int_value(m)) {
                    Some(m) if m == mode => meets[b] += 1,
                    // (bit 0: the group waits)
                    Some(m) if m & 1 == 0 => {}
                    _ => own[b] = true,
                }
            }
        }
        meets.iter().any(|&m| m > 0).then_some((meets, own))
    }

    /// The blocks reached from the entry, each after those it leads to (but for the ways back of
    /// loops).
    fn post_order(&self) -> Vec<usize> {
        let mut out = Vec::new();
        if self.blocks.is_empty() {
            return out;
        }
        let mut seen = vec![false; self.blocks.len()];
        let mut stack = vec![(0usize, 0usize)];
        seen[0] = true;
        while let Some((b, k)) = stack.pop() {
            match successors(self.blocks[b].term).get(k) {
                Some(&s) => {
                    stack.push((b, k + 1));
                    if !std::mem::replace(&mut seen[s], true) {
                        stack.push((s, 0));
                    }
                }
                None => out.push(b),
            }
        }
        out
    }

    /// Per block on the ways to `last`: the first block every such way from it comes to
    /// (`usize::MAX` for `last` and the blocks on none).
    fn next_joins(&self, preds: &[Vec<usize>], through: &[bool], last: usize) -> Vec<usize> {
        // the blocks as a walk back from `last` leaves them: `last` itself comes last
        let mut order = Vec::new();
        let mut at = vec![usize::MAX; self.blocks.len()];
        let mut seen = vec![false; self.blocks.len()];
        let mut stack = vec![(last, 0usize)];
        seen[last] = true;
        while let Some((b, k)) = stack.pop() {
            match preds[b].get(k) {
                Some(&p) => {
                    stack.push((b, k + 1));
                    if !std::mem::replace(&mut seen[p], true) {
                        stack.push((p, 0));
                    }
                }
                None => {
                    at[b] = order.len();
                    order.push(b);
                }
            }
        }
        let mut join = vec![usize::MAX; self.blocks.len()];
        join[last] = last;
        loop {
            let mut changed = false;
            for &b in order.iter().rev().skip(1) {
                let mut new = usize::MAX;
                for &s in successors(self.blocks[b].term).iter().filter(|&&s| through[s]) {
                    if join[s] == usize::MAX {
                        continue;
                    }
                    let (mut x, mut y) = (if new == usize::MAX { s } else { new }, s);
                    while x != y {
                        if at[x] < at[y] {
                            x = join[x];
                        } else {
                            y = join[y];
                        }
                    }
                    new = x;
                }
                if new != join[b] {
                    join[b] = new;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        join[last] = usize::MAX;
        join
    }

    /// Per instruction: whether two waves of a group can get another value from it.
    fn differ_by_wave(&self, order: &[usize], join: &[usize]) -> Vec<bool> {
        let mut differ = vec![false; self.insts.len()];
        let named = |f: u32, what: &str| self.funcs[f as usize].name.strip_prefix("dx.op.").is_some_and(|n| n.starts_with(what));
        let source = |i: u32| match &self.insts[i as usize].op {
            // (a ballot of a constant says which lanes stand there)
            Op::Call(f, args) if named(*f, "waveActiveBallot") => matches!(args.get(1), Some(V::Const(_))),
            Op::Call(f, _) => DIFFER.iter().any(|d| named(*f, d)),
            Op::AtomicRmw(..) | Op::CmpXchg(..) => true,
            _ => false,
        };
        // The branches a joined value depends on the way taken at.
        let mut parted: Vec<Vec<u32>> = vec![Vec::new(); self.blocks.len()];
        for &d in order {
            let Some(Term::CondBr(V::Inst(c), ..)) = self.blocks[d].term else { continue };
            let end = join[d];
            for b in self.between(d, end, None).into_iter().chain((end != usize::MAX).then_some(end)) {
                if !self.blocks[b].phis.is_empty() {
                    parted[b].push(c);
                }
            }
        }
        for &b in order {
            for &i in self.blocks[b].body.iter().filter(|&&i| source(i)) {
                differ[i as usize] = true;
            }
        }
        loop {
            let mut changed = false;
            for &b in order.iter().rev() {
                let by_way = parted[b].iter().any(|&c| differ[c as usize]);
                let block = &self.blocks[b];
                for (&i, phi) in block.phis.iter().map(|i| (i, true)).chain(block.body.iter().map(|i| (i, false))) {
                    if !differ[i as usize] && (phi && by_way || self.reads_one(i, &differ)) {
                        differ[i as usize] = true;
                        changed = true;
                    }
                }
            }
            if !changed {
                return differ;
            }
        }
    }

    fn reads_one(&self, i: u32, differ: &[bool]) -> bool {
        let mut any = false;
        for_each_operand(&self.insts[i as usize].op, |v| any |= matches!(v, V::Inst(x) if differ[x as usize]));
        any
    }

    /// The blocks a wave can pass from branch `d` before it comes to `end`, of those in `of`.
    fn between(&self, d: usize, end: usize, of: Option<&[bool]>) -> Vec<usize> {
        let mut seen = vec![false; self.blocks.len()];
        let mut out = Vec::new();
        let mut stack = successors(self.blocks[d].term).to_vec();
        while let Some(b) = stack.pop() {
            if b == end || of.is_some_and(|of| !of[b]) || std::mem::replace(&mut seen[b], true) {
                continue;
            }
            out.push(b);
            stack.extend_from_slice(&successors(self.blocks[b].term));
        }
        out
    }

    /// Per block: the meetings on the longest way through `region` from it (0 outside). None if
    /// one lies in a loop there.
    fn meetings_ahead(&self, region: &[usize], meets: &[usize]) -> Option<Vec<usize>> {
        let mut inside = vec![false; self.blocks.len()];
        for &b in region {
            inside[b] = true;
        }
        for &b in region.iter().filter(|&&b| meets[b] > 0) {
            // (does it come to itself again without leaving?)
            let mut seen = vec![false; self.blocks.len()];
            let mut stack = successors(self.blocks[b].term).to_vec();
            while let Some(x) = stack.pop() {
                if x == b {
                    return None;
                }
                if inside[x] && !std::mem::replace(&mut seen[x], true) {
                    stack.extend_from_slice(&successors(self.blocks[x].term));
                }
            }
        }
        // (loops without one add nothing however often they go round)
        let mut ahead = vec![0; self.blocks.len()];
        loop {
            let mut changed = false;
            for &b in region {
                let on = successors(self.blocks[b].term).iter().filter(|&&s| inside[s]).map(|&s| ahead[s]).max();
                let here = meets[b] + on.unwrap_or(0);
                if ahead[b] != here {
                    ahead[b] = here;
                    changed = true;
                }
            }
            if !changed {
                return Some(ahead);
            }
        }
    }

    /// `count` barriers on the way from block `from` to `to`.
    fn wait_on_the_way(&mut self, from: usize, to: usize, count: usize, mode: i64) {
        let barrier = self.funcs.iter().position(|f| f.name == "dx.op.barrier").expect("there are meetings") as u32;
        let way = self.new_block();
        let (op, mode) = (self.i32(80), self.i32(mode as u32));
        for _ in 0..count {
            self.call(way, V::Func(barrier), vec![op, mode]);
        }
        self.terminate(way, Term::Br(to));
        if let Some(Term::CondBr(c, t, f)) = self.blocks[from].term {
            let turn = |x: usize| if x == to { way } else { x };
            self.blocks[from].term = Some(Term::CondBr(c, turn(t), turn(f)));
        }
        for k in 0..self.blocks[to].phis.len() {
            let p = self.blocks[to].phis[k] as usize;
            if let Op::Phi(incoming) = &mut self.insts[p].op {
                for (_, block) in incoming.iter_mut().filter(|x| x.1 == from) {
                    *block = way;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Attr, Bin, Module, Term, V, pred};
    use super::Evened;

    const MEETING: i64 = 9;

    /// A module with `waits` calls of the barrier by block, blocks ending as `ends` says, and the
    /// branch condition: the thread's number under 8 (`apart`) or a constant buffer's value.
    fn module(waits: &[(usize, i64)], ends: &[Option<(usize, usize)>], apart: bool) -> Module {
        let mut m = Module::default();
        let (void, i32t) = (m.void(), m.int(32));
        let barrier = m.func_ty(void, vec![i32t, i32t]);
        let barrier = m.function("dx.op.barrier", barrier, Some(Attr::NoDuplicate), false);
        let read = m.func_ty(i32t, vec![i32t]);
        let name = if apart { "dx.op.flattenedThreadIdInGroup.i32" } else { "dx.op.groupId.i32" };
        let read = m.function(name, read, Some(Attr::ReadNone), false);
        for _ in ends {
            m.new_block();
        }
        let op = m.i32(96);
        let x = m.call(0, read, vec![op]);
        let eight = m.i32(8);
        let c = m.cmp(0, pred::ULT, x, eight);
        for &(b, mode) in waits {
            let (op, mode) = (m.i32(80), m.i32(mode as u32));
            m.call(b, barrier, vec![op, mode]);
        }
        for (b, end) in ends.iter().enumerate() {
            m.terminate(
                b,
                match *end {
                    None => Term::Ret,
                    Some((t, f)) if t == f => Term::Br(t),
                    Some((t, f)) => Term::CondBr(c, t, f),
                },
            );
        }
        m
    }

    /// The barriers on each way from the entry to the end, for modules without loops.
    fn ways(m: &Module) -> Vec<usize> {
        fn go(m: &Module, b: usize, so_far: usize, out: &mut Vec<usize>) {
            let here = m.blocks[b].body.iter().filter(|&&i| matches!(&m.insts[i as usize].op, super::Op::Call(f, _) if m.funcs[*f as usize].name == "dx.op.barrier")).count();
            match m.blocks[b].term {
                Some(Term::Br(t)) => go(m, t, so_far + here, out),
                Some(Term::CondBr(_, t, f)) => {
                    go(m, t, so_far + here, out);
                    go(m, f, so_far + here, out);
                }
                _ => out.push(so_far + here),
            }
        }
        let mut out = Vec::new();
        go(m, 0, 0, &mut out);
        out
    }

    #[test]
    fn the_shorter_way_waits_as_often() {
        // 0 -> 1 (two meetings) or straight to 2
        let mut m = module(&[(1, MEETING), (1, MEETING), (2, 11)], &[Some((1, 2)), Some((2, 2)), None], true);
        let two = m.i32(2);
        let (a, b) = (m.i32(5), m.i32(6));
        let i32t = m.int(32);
        let joined = m.phi(2, i32t);
        m.set_phi(joined, vec![(a, 1), (b, 0)]);
        m.bin(2, Bin::Add, joined, two);
        assert_eq!(ways(&m), [3, 1]);
        assert_eq!(m.even_meetings(MEETING), Evened { branches: 1, barriers: 2, left: 0 });
        assert_eq!(ways(&m), [3, 3]);
        // the value of the short way comes over the block put in
        let V::Inst(p) = joined else { unreachable!() };
        let super::Op::Phi(incoming) = &m.insts[p as usize].op else { unreachable!() };
        assert_eq!(incoming.iter().map(|x| x.1).collect::<Vec<_>>(), [1, 3]);
        assert_eq!(m.even_meetings(MEETING), Evened::default(), "nothing is left to do");
    }

    #[test]
    fn ways_inside_ways_are_evened_too() {
        // 0 -> 1 -> (2, one meeting | 3) -> 4 (one meeting) -> 5, or 0 -> 5
        let mut m = module(
            &[(2, MEETING), (4, MEETING)],
            &[Some((1, 5)), Some((2, 3)), Some((4, 4)), Some((4, 4)), Some((5, 5)), None],
            true,
        );
        m.even_meetings(MEETING);
        assert_eq!(ways(&m), [2, 2, 2]);
    }

    #[test]
    fn what_all_waves_decide_alike_stays() {
        let mut m = module(&[(1, MEETING)], &[Some((1, 2)), Some((2, 2)), None], false);
        assert_eq!(m.even_meetings(MEETING), Evened::default());
        assert_eq!(ways(&m), [1, 0]);
        // and what holds a barrier of the program's own
        let mut m = module(&[(1, MEETING), (1, 11)], &[Some((1, 2)), Some((2, 2)), None], true);
        assert_eq!(m.even_meetings(MEETING), Evened::default());
        // and a way that ends before the others
        let mut m = module(&[(2, MEETING)], &[Some((1, 2)), None, None], true);
        assert_eq!(m.even_meetings(MEETING).barriers, 0);
    }

    #[test]
    fn a_meeting_in_a_loop_is_left_and_counted() {
        // 0 -> 1 (a meeting; again, or on) -> 2, or 0 -> 2
        let mut m = module(&[(1, MEETING)], &[Some((1, 2)), Some((1, 2)), None], true);
        let done = m.even_meetings(MEETING);
        assert_eq!((done.barriers, done.left > 0), (0, true));
    }
}
