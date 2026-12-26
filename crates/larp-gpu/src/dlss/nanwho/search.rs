//! The watch's search (`LARP_NAN_WHO=watch`, awake): the command that writes the non-finite
//! motion vector texels, found with a handful of counts in one frame out of thirteen.
//!
//! Counting around every command costs the frame rate (a pass over the texture each). A
//! stretch of bad texels lasts seconds to minutes and its frames are alike, so the search
//! goes over frames: at most [`BUDGET`] counts are put into one frame (the probe frame), read
//! back [`super::DELAY`] frames later, and the next probe frame looks only where the number
//! changed.
//! 1. Lists: the lists that use the texture, [`LISTS_A_FRAME`] a probe frame, a count before
//!    the first command and one at the close. A list is known again in a later frame by its
//!    sign: the programs of its first four commands (lists recorded side by side change
//!    places from frame to frame, and several begin with the same program: one run
//!    lost two searches of five to that). A list whose first four commands change is not
//!    known again: that step finds nothing.
//! 2. Interval: in the list with that sign, counts at even places between two commands, the
//!    widest step that fits the budget; the part whose two counts differ most is the next
//!    interval. Its ends are commands, known again by their program and how many commands of
//!    that program came before them in the list, not by a bare place, since the order shifts.
//! 3. A part of one command is the writer, once a second probe frame has shown a command of
//!    the same program alone with a difference again: it is said with what it had bound. A
//!    name is given only then; everything else ends as given up, with how far it came.
//!
//! A step that finds nothing (the order shifted, the burst is over) is tried again
//! [`RETRIES`] times and then the search starts anew; [`SEARCHES`] searches at a waking.
//!
//! Nothing here touches the card: the caller records the counts and gives their values.

use std::collections::{HashMap, HashSet};

use super::Op;

/// Counts in a probe frame at the most (the frame's last count at the upscaler included).
pub(super) const BUDGET: u32 = 8;
/// Lists looked at in one probe frame: a count before and one after each.
const LISTS_A_FRAME: u32 = 4;
/// Probe frames over lists with nothing found before the search is given up.
const ROUNDS: u32 = 8;
/// Times a step that found nothing is tried again.
const RETRIES: u32 = 2;
/// Searches at a waking.
pub(super) const SEARCHES: u32 = 3;
/// What a planted command adds to every count after it.
const PLANTED: u32 = 1000;

/// A command of a list: its program and which of that program's commands in the list it is
/// (from 1).
pub(super) type Cmd = (u32, u32);

/// A count placed in the probe frame.
#[derive(Debug)]
pub(super) struct Probe {
    list: u64,
    sign: u32,
    /// Commands of the list before the count.
    index: u32,
    /// The command the count stands before; none at the list's close.
    at: Option<Cmd>,
    /// The count's slot in the frame's buffer; none where the count could not be recorded.
    slot: Option<u32>,
    /// The control's value in place of the card's (`LARP_NAN_WHO_PLANT_CMD`).
    planted: Option<u32>,
    op: Option<Op>,
    heavy: Option<String>,
}

/// A count the caller is to record now.
#[derive(Debug, PartialEq)]
pub(super) struct Pending {
    probe: usize,
    /// The step is one command: what the command has bound is wanted with the count.
    pub(super) single: bool,
}

#[derive(Default)]
struct Walk {
    /// The programs of its first four commands, and the sign they make once all are seen.
    first: Vec<u32>,
    sign: Option<u32>,
    /// Interval phase: counted before its first command, its sign not known yet.
    candidate: bool,
    index: u32,
    seen: HashMap<u32, u32>,
    /// Lists phase: its close is counted.
    tracked: bool,
    inside: bool,
    done: bool,
    since: u32,
    /// The control: the place of the planted command in this list.
    planted_at: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Lists,
    /// In the list with sign `sign` (its first program `first`; `short`: it has four commands
    /// or fewer and is known by that program alone): from the command `from` (none: the
    /// list's first) to the command `to` (none: its close), a count every `step` commands.
    Interval { sign: u32, first: u32, short: bool, from: Option<Cmd>, to: Option<Cmd>, step: u32 },
}

/// A list's sign: the programs of its first commands, four at the most.
fn sign_of(first: &[u32]) -> u32 {
    first.iter().fold(0x811c_9dc5u32, |h, p| (h ^ p).wrapping_mul(0x0100_0193))
}

/// How far a search came, for a burst that ended before its writer was named.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Reached {
    /// The program of the first command of the list whose counts differed.
    pub(super) list_first: u32,
    /// The interval's ends (none: the list's first command, its close) and its commands.
    pub(super) from: Option<Cmd>,
    pub(super) to: Option<Cmd>,
    pub(super) commands: u32,
    pub(super) texels: i64,
}

/// What a probe frame's counts say.
#[derive(Debug, PartialEq)]
pub(super) enum Outcome {
    /// The next probe frame goes on (a narrower interval, more lists, or the same again).
    Next,
    /// The writer: its command, what it changed, and what it had bound.
    Found { op: Option<Op>, texels: i64, heavy: Option<String>, sign: u32 },
    /// Three searches without one.
    GivenUp,
}

/// The control `LARP_NAN_WHO_PLANT_CMD=1`: one command adds [`PLANTED`] to every count after
/// it in its list. It is a command of one program in the list with one sign, chosen at the
/// first probe frame, and it moves: which of the program's commands it is changes with the
/// frame.
#[derive(Default, Debug)]
pub(super) struct Planted {
    /// The list's sign, the program, and the last of the three of its commands it moves over.
    pub(super) target: Option<(u32, u32, u32)>,
    /// Whether it moves from frame to frame; if not it is the last of the three.
    pub(super) moves: bool,
}

pub(super) struct Search {
    phase: Phase,
    /// The frame the counts are placed in.
    pub(super) probe_frame: u64,
    /// The probe frame is over: its counts are waited for.
    pub(super) waiting: bool,
    probes: Vec<Probe>,
    budget: u32,
    walks: HashMap<u64, Walk>,
    lists_now: u32,
    /// Lists that came to a command in this frame, and how many of them the rounds before
    /// looked at.
    arrivals: u32,
    offset: u32,
    candidates: u32,
    lists_done: HashSet<u32>,
    chosen: Option<u64>,
    rounds: u32,
    retries: u32,
    /// The commands of the interval being searched: a step that does not narrow it counts as
    /// one that found nothing.
    width: u32,
    /// The program of the one command the probe frame before showed alone with a difference.
    once: Option<u32>,
    pub(super) searches: u32,
    pub(super) steps: u32,
    pub(super) planted: Option<Planted>,
    /// Programs of first commands that were their list's first use of the texture.
    pub(super) uncovered: HashSet<u32>,
    /// The narrowest interval any search of this waking came to.
    pub(super) reached: Option<Reached>,
    /// The frames counts were placed in, so far.
    pub(super) probe_frames: u32,
}

impl Search {
    /// `planted`: the control's command, and whether it moves.
    pub(super) fn new(probe_frame: u64, planted: Option<bool>) -> Self {
        Self {
            phase: Phase::Lists,
            probe_frame,
            waiting: false,
            probes: Vec::new(),
            budget: BUDGET,
            walks: HashMap::new(),
            lists_now: 0,
            arrivals: 0,
            offset: 0,
            candidates: 0,
            lists_done: HashSet::new(),
            chosen: None,
            rounds: 0,
            retries: 0,
            width: u32::MAX,
            once: None,
            searches: 0,
            steps: 0,
            planted: planted.map(|moves| Planted { target: None, moves }),
            uncovered: HashSet::new(),
            reached: None,
            probe_frames: 0,
        }
    }

    /// Whether counts are placed in frame `frame`.
    pub(super) fn probing(&self, frame: u64) -> bool {
        !self.waiting && frame == self.probe_frame
    }

    /// Before a command of `list` with program `program` in the probe frame `frame`: the
    /// count to record before it, if one is due.
    #[cfg(test)]
    pub(super) fn at_command(&mut self, frame: u64, list: u64, program: u32) -> Option<Pending> {
        self.at_command_planted(frame, list, program, true)
    }

    /// [`Self::at_command`]; `live`: the control's burst is on (its command writes only then).
    pub(super) fn at_command_planted(&mut self, frame: u64, list: u64, program: u32, live: bool) -> Option<Pending> {
        let mut ordinal = None;
        let walk = match self.walks.entry(list) {
            std::collections::hash_map::Entry::Occupied(walk) => walk.into_mut(),
            std::collections::hash_map::Entry::Vacant(walk) => {
                ordinal = Some(self.arrivals);
                self.arrivals += 1;
                walk.insert(Walk::default())
            }
        };
        if walk.first.len() < 4 {
            walk.first.push(program);
            if walk.first.len() == 4 {
                walk.sign = Some(sign_of(&walk.first));
            }
        }
        let seen = walk.seen.entry(program).or_insert(0);
        *seen += 1;
        let cmd = (program, *seen);
        let index = walk.index;
        walk.index += 1;
        if let Some(planted) = &mut self.planted {
            match (planted.target, walk.sign) {
                // (a command with two of its program before it, far enough into a list)
                (None, Some(sign)) if index >= 25 && cmd.1 >= 3 => planted.target = Some((sign, program, cmd.1)),
                _ => {}
            }
            if let Some((sign, p, last)) = planted.target
                && live
                && walk.sign == Some(sign)
                && program == p
                && cmd.1 == last - if planted.moves { (frame % 3) as u32 } else { 0 }
            {
                walk.planted_at = Some(index);
            }
        }
        let mut single = false;
        let want = match self.phase {
            Phase::Lists => {
                // The lists as they come, four a probe frame, past those the rounds before took.
                let new = ordinal.is_some_and(|o| o >= self.offset && o < self.offset + LISTS_A_FRAME) && self.budget >= 2;
                if new {
                    walk.tracked = true;
                    self.lists_now += 1;
                    // (its close's count is kept back)
                    self.budget -= 1;
                }
                new
            }
            Phase::Interval { sign, first, short, from, to, step } => {
                single = step == 1;
                let steps = |walk: &mut Walk, budget: u32| {
                    walk.since += 1;
                    if walk.since >= step && budget >= 2 {
                        walk.since = 0;
                        true
                    } else {
                        false
                    }
                };
                if walk.done || self.chosen.is_some_and(|c| c != list) {
                    false
                } else if walk.inside {
                    if to == Some(cmd) {
                        walk.inside = false;
                        walk.done = true;
                        true
                    } else {
                        steps(walk, self.budget)
                    }
                } else if let Some(from) = from {
                    // (one count is kept back for the end)
                    if walk.sign == Some(sign) && from == cmd && self.budget >= 2 {
                        self.chosen = Some(list);
                        walk.inside = true;
                        walk.since = 0;
                        self.budget -= 1;
                        true
                    } else {
                        false
                    }
                } else if index == 0 {
                    // From the list's first command: every list that begins with the program is
                    // counted there (two at the most), and the one whose sign it is goes on.
                    if program == first && self.candidates < 2 && self.budget >= 3 {
                        self.candidates += 1;
                        walk.candidate = true;
                        walk.since = 0;
                        if short {
                            self.chosen = Some(list);
                            walk.inside = true;
                            self.budget -= 1;
                        }
                        true
                    } else {
                        false
                    }
                } else if walk.candidate {
                    match walk.sign {
                        // (its sign is not known yet; with a step under four the counts
                        // among its first commands are taken all the same)
                        None if step < 4 => steps(walk, self.budget),
                        None => {
                            walk.since += 1;
                            false
                        }
                        Some(s) if s == sign => {
                            self.chosen = Some(list);
                            walk.inside = true;
                            self.budget -= 1;
                            steps(walk, self.budget)
                        }
                        Some(_) => {
                            walk.done = true;
                            false
                        }
                    }
                } else {
                    false
                }
            }
        };
        if !want {
            return None;
        }
        self.budget = self.budget.saturating_sub(1);
        // (the planted command at this very place runs after the count)
        let planted = self.planted.is_some().then(|| if walk.planted_at.is_some_and(|at| at < index) { PLANTED } else { 0 });
        self.probes.push(Probe { list, sign: 0, index, at: Some(cmd), slot: None, planted, op: None, heavy: None });
        Some(Pending { probe: self.probes.len() - 1, single })
    }

    /// The count asked for is recorded in `slot` (none: it could not be), before command `op`.
    pub(super) fn placed(&mut self, pending: Pending, slot: Option<u32>, op: Op, heavy: Option<String>) {
        if let Some(probe) = self.probes.get_mut(pending.probe) {
            probe.slot = slot;
            probe.op = Some(op);
            probe.heavy = heavy;
        }
    }

    /// At the close of `list` in the probe frame: whether a count is due there. The caller
    /// records it and calls [`Self::closed`].
    pub(super) fn at_close(&self, list: u64) -> bool {
        let Some(walk) = self.walks.get(&list) else { return false };
        walk.tracked || walk.inside
    }

    pub(super) fn closed(&mut self, list: u64, slot: Option<u32>) {
        let Some(walk) = self.walks.remove(&list) else { return };
        let planted = self.planted.is_some().then(|| if walk.planted_at.is_some() { PLANTED } else { 0 });
        let sign = walk.sign.unwrap_or_else(|| sign_of(&walk.first));
        self.probes.push(Probe { list, sign, index: walk.index, at: None, slot, planted, op: None, heavy: None });
    }

    /// A list closed with no count due: its walk is over.
    pub(super) fn forget(&mut self, list: u64) {
        self.walks.remove(&list);
    }

    fn next_frame(&mut self, frame: u64) {
        self.probe_frames += 1;
        self.probe_frame = frame;
        self.waiting = false;
        self.probes.clear();
        self.walks.clear();
        self.budget = BUDGET;
        self.lists_now = 0;
        self.arrivals = 0;
        self.candidates = 0;
        self.chosen = None;
    }

    /// Keeps the narrowest interval reached.
    fn reach(&mut self, reached: Reached) {
        if self.reached.is_none_or(|r| reached.commands < r.commands) {
            self.reached = Some(reached);
        }
    }

    fn failed(&mut self, frame: u64) -> Outcome {
        self.searches += 1;
        if self.searches >= SEARCHES {
            return Outcome::GivenUp;
        }
        self.phase = Phase::Lists;
        self.once = None;
        self.lists_done.clear();
        self.offset = 0;
        self.rounds = 0;
        self.retries = 0;
        self.next_frame(frame);
        Outcome::Next
    }

    /// The probe frame's counts are known (`value` gives a slot's count): what they say. The
    /// next probe frame is `frame`.
    pub(super) fn evaluate(&mut self, frame: u64, value: impl Fn(u32) -> Option<u32>) -> Outcome {
        self.steps += 1;
        let values: Vec<Option<i64>> =
            self.probes.iter().map(|p| p.planted.or_else(|| p.slot.and_then(&value)).map(i64::from)).collect();
        match self.phase {
            Phase::Lists => {
                // Per list: the count before its first command and the one at its close.
                let mut best: Option<(i64, u32, u32, u32)> = None;
                let mut looked = 0;
                for (i, first) in self.probes.iter().enumerate().filter(|(_, p)| p.at.is_some()) {
                    let close = self.probes.iter().position(|p| p.list == first.list && p.at.is_none());
                    let (Some(before), Some(after)) = (values[i], close.and_then(|c| values[c])) else { continue };
                    let close = &self.probes[close.expect("found above")];
                    looked += 1;
                    self.lists_done.insert(close.sign);
                    let texels = after - before;
                    if texels != 0 && best.is_none_or(|b| texels.abs() > b.0.abs()) {
                        best = Some((texels, close.sign, first.at.map_or(0, |c| c.0), close.index));
                    }
                }
                match best {
                    Some((texels, sign, first, commands)) => {
                        self.reach(Reached { list_first: first, from: None, to: None, commands, texels });
                        let (short, step) = (commands <= 4, commands.div_ceil(BUDGET - 3).max(1));
                        self.width = u32::MAX;
                        self.phase = Phase::Interval { sign, first, short, from: None, to: None, step };
                        self.retries = 0;
                        self.next_frame(frame);
                        Outcome::Next
                    }
                    None => {
                        self.rounds += 1;
                        self.offset += LISTS_A_FRAME;
                        // (no list left to look at, or too many rounds: this search is over)
                        if looked == 0 || self.rounds >= ROUNDS {
                            return self.failed(frame);
                        }
                        self.next_frame(frame);
                        Outcome::Next
                    }
                }
            }
            Phase::Interval { sign, first, short, .. } => {
                let chosen = self.chosen;
                let mut order: Vec<usize> =
                    (0..self.probes.len()).filter(|&i| values[i].is_some() && Some(self.probes[i].list) == chosen).collect();
                order.sort_by_key(|&i| self.probes[i].index);
                let best = order
                    .windows(2)
                    .map(|w| (values[w[1]].expect("kept above") - values[w[0]].expect("kept above"), w[0], w[1]))
                    .filter(|(texels, ..)| *texels != 0)
                    .max_by_key(|(texels, ..)| texels.abs());
                let Some((texels, a, b)) = best else {
                    self.retries += 1;
                    if self.retries > RETRIES {
                        return self.failed(frame);
                    }
                    self.next_frame(frame);
                    return Outcome::Next;
                };
                let commands = self.probes[b].index - self.probes[a].index;
                if commands <= 1 {
                    // Once is not enough for a name: the same step again, and a command of the
                    // same program must stand alone with a difference a second time.
                    let program = self.probes[a].at.map(|c| c.0);
                    if program.is_none() || self.once != program {
                        if self.once.is_some() {
                            self.retries += 1;
                            if self.retries > RETRIES {
                                return self.failed(frame);
                            }
                        }
                        self.once = program;
                        self.next_frame(frame);
                        return Outcome::Next;
                    }
                    self.searches += 1;
                    let probe = &mut self.probes[a];
                    let _ = sign;
                    return Outcome::Found { op: probe.op, texels, heavy: probe.heavy.take(), sign: first };
                }
                // (a command among the list's first four is not known before the sign is: from
                // the list's first, then)
                let early = self.probes[a].index < 4;
                let from = if early { None } else { self.probes[a].at };
                let to = self.probes[b].at;
                let commands = if early { self.probes[b].index } else { commands };
                if commands >= self.width {
                    self.retries += 1;
                    if self.retries > RETRIES {
                        return self.failed(frame);
                    }
                    self.next_frame(frame);
                    return Outcome::Next;
                }
                self.width = commands;
                self.once = None;
                self.reach(Reached { list_first: first, from, to, commands, texels });
                let step = commands.div_ceil(BUDGET - if early { 3 } else { 2 }).max(1);
                self.phase = Phase::Interval { sign, first, short, from, to, step };
                self.retries = 0;
                self.next_frame(frame);
                Outcome::Next
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame of the title: lists of commands by program. `writer`: the list and the place of
    /// the command that writes `texels` bad texels. Plays the probe frame and gives the counts.
    fn play(search: &mut Search, frame: u64, lists: &[Vec<u32>], writer: Option<(usize, usize, i64)>) -> Vec<i64> {
        let mut counts = Vec::new();
        let mut total = 0;
        for (l, list) in lists.iter().enumerate() {
            for (i, &program) in list.iter().enumerate() {
                if let Some(pending) = search.at_command(frame, l as u64, program) {
                    counts.push(total);
                    let op = Op { program, kind: "draw", counts: [i as u32, 0, 0, 0] };
                    let heavy = pending.single.then(|| format!("bound of {program} at {i}"));
                    search.placed(pending, Some(counts.len() as u32 - 1), op, heavy);
                }
                if let Some((wl, wi, texels)) = writer
                    && wl == l
                    && wi == i
                {
                    total += texels;
                }
            }
            if search.at_close(l as u64) {
                counts.push(total);
                search.closed(l as u64, Some(counts.len() as u32 - 1));
            } else {
                search.forget(l as u64);
            }
        }
        assert!(counts.len() as u32 <= BUDGET, "{} counts in a frame", counts.len());
        counts
    }

    fn lists() -> Vec<Vec<u32>> {
        // Six lists; the fourth has 7,000 commands of 40 programs in runs of 175.
        let mut lists: Vec<Vec<u32>> = (0..6).map(|l| (0..300).map(|i| 100 * (l + 1) + i / 50).collect()).collect();
        lists[3] = (0..7000).map(|i| 400 + i / 175).collect();
        lists
    }

    fn run(writer: impl Fn(u64) -> Option<(usize, usize, i64)>, lists_of: impl Fn(u64) -> Vec<Vec<u32>>) -> (Outcome, u32) {
        let mut search = Search::new(0, None);
        let mut frame = 0;
        loop {
            let counts = play(&mut search, frame, &lists_of(frame), writer(frame));
            search.waiting = true;
            frame += 13;
            let outcome = search.evaluate(frame, |slot| counts.get(slot as usize).map(|&c| c as u32));
            if outcome != Outcome::Next {
                return (outcome, search.steps);
            }
            assert!(search.steps < 200, "the search does not end");
        }
    }

    #[test]
    fn the_one_command_among_seven_thousand_is_found_in_a_few_steps() {
        let (outcome, steps) = run(|_| Some((3, 4321, 77)), |_| lists());
        let Outcome::Found { op: Some(op), texels, heavy, sign } = outcome else { panic!("{outcome:?}") };
        assert_eq!((op.program, op.counts[0], texels, sign), (400 + 4321 / 175, 4321, 77, 400));
        assert_eq!(heavy.as_deref(), Some("bound of 424 at 4321"));
        assert!(steps <= 9, "{steps} steps");
    }

    #[test]
    fn nothing_written_names_nobody() {
        // The control: the same frames with no writer end with the search given up.
        let (outcome, _) = run(|_| None, |_| lists());
        assert_eq!(outcome, Outcome::GivenUp);
    }

    #[test]
    fn a_writer_in_the_last_list_is_reached_over_two_probe_frames() {
        let (outcome, _) = run(|_| Some((5, 7, 3)), |_| lists());
        let Outcome::Found { op: Some(op), .. } = outcome else { panic!("{outcome:?}") };
        assert_eq!((op.program, op.counts[0]), (600, 7));
    }

    #[test]
    fn commands_put_in_before_the_writer_do_not_lose_it() {
        // The order shifts: from frame to frame other programs' commands come and go before
        // the writer, which stays the 122nd command of program 424 in its list.
        let shifted = |frame: u64| {
            let mut all = lists();
            let extra = (frame / 13 % 4) as usize * 9;
            // (the list's first commands stay: they are the list's sign)
            let mut list: Vec<u32> = all[3][..6].to_vec();
            list.extend(std::iter::repeat_n(399, extra));
            list.extend(all[3].iter().skip(6));
            all[3] = list;
            all
        };
        let writer = |frame: u64| Some((3, 4321 + (frame / 13 % 4) as usize * 9, 5));
        let (outcome, _) = run(writer, shifted);
        let Outcome::Found { op: Some(op), .. } = outcome else { panic!("{outcome:?}") };
        assert_eq!(op.program, 424);
    }

    #[test]
    fn lists_that_begin_alike_and_change_places_are_told_apart() {
        // Five lists begin with the same program and differ from their second command on; the
        // order they come in turns with every probe frame. The writer is in one of them.
        let alike = |frame: u64| {
            let mut lists: Vec<Vec<u32>> = (0..5u32)
                .map(|l| std::iter::once(900).chain((0..400).map(move |i| 910 + l * 10 + i / 80)).collect())
                .collect();
            lists.rotate_left((frame / 13 % 5) as usize);
            lists
        };
        // (the writer's list is the one whose second program is 940; its place turns)
        let writer = |frame: u64| Some(((3 + 5 - (frame / 13 % 5) as usize) % 5, 222, 9));
        let (outcome, steps) = run(writer, alike);
        let Outcome::Found { op: Some(op), texels, .. } = outcome else { panic!("{outcome:?}") };
        assert_eq!((op.program, op.counts[0], texels), (940 + 221 / 80, 222, 9));
        assert!(steps <= 12, "{steps} steps");
    }

    #[test]
    fn a_writer_among_a_list_s_first_commands_is_found() {
        let (outcome, _) = run(|_| Some((2, 1, 4)), |_| lists());
        let Outcome::Found { op: Some(op), .. } = outcome else { panic!("{outcome:?}") };
        assert_eq!((op.program, op.counts[0]), (300, 1));
    }

    #[test]
    fn a_command_seen_alone_once_is_not_named() {
        // The writer writes up to the first probe frame that shows it alone and never again:
        // no name, and how far the search came is kept. The control is the first test, where
        // it goes on writing and is named.
        let mut search = Search::new(0, None);
        let mut frame = 0;
        let lists = lists();
        let mut alone_at = None;
        let outcome = loop {
            let writer = alone_at.is_none().then_some((3, 4321, 77));
            let counts = play(&mut search, frame, &lists, writer);
            search.waiting = true;
            frame += 13;
            let outcome = search.evaluate(frame, |slot| counts.get(slot as usize).map(|&c| c as u32));
            if search.once.is_some() && alone_at.is_none() {
                alone_at = Some(frame);
            }
            if outcome != Outcome::Next {
                break outcome;
            }
        };
        assert!(alone_at.is_some(), "the search came to the one command");
        assert_eq!(outcome, Outcome::GivenUp);
        assert_eq!(search.reached.map(|r| r.commands), Some(2));
    }

    #[test]
    fn a_burst_that_ends_early_leaves_how_far_the_search_came() {
        // The writer stops after three probe frames: the search gives up, and says the list
        // and the interval it had come to. The control is `nothing_written_names_nobody`,
        // which reaches nothing.
        let mut search = Search::new(0, None);
        let mut frame = 0;
        let lists = lists();
        let outcome = loop {
            let writer = (frame < 3 * 13).then_some((3, 4321, 77));
            let counts = play(&mut search, frame, &lists, writer);
            search.waiting = true;
            frame += 13;
            let outcome = search.evaluate(frame, |slot| counts.get(slot as usize).map(|&c| c as u32));
            if outcome != Outcome::Next {
                break outcome;
            }
        };
        assert_eq!(outcome, Outcome::GivenUp);
        let reached = search.reached.expect("an interval was reached");
        assert_eq!((reached.list_first, reached.texels), (400, 77));
        assert!(reached.commands < 1200 && reached.from.is_some_and(|f| f.0 <= 424) && reached.to.is_some_and(|t| t.0 >= 424), "{reached:?}");
    }

    #[test]
    fn a_planted_command_that_stays_is_named_exactly() {
        let mut search = Search::new(0, Some(false));
        let mut frame = 0;
        let lists = lists();
        let outcome = loop {
            let counts = play(&mut search, frame, &lists, None);
            search.waiting = true;
            frame += 13;
            let outcome = search.evaluate(frame, |slot| counts.get(slot as usize).map(|&c| c as u32));
            if outcome != Outcome::Next {
                break outcome;
            }
            assert!(search.steps < 200);
        };
        let target = search.planted.as_ref().and_then(|p| p.target).expect("a command was planted");
        let Outcome::Found { op: Some(op), .. } = outcome else { panic!("{outcome:?}") };
        // (list 0's command 25 is the 26th of its program)
        assert_eq!((op.program, op.counts[0], target.2), (target.1, 25, 26));
    }

    #[test]
    fn a_planted_command_that_moves_is_named_by_its_program() {
        let mut search = Search::new(0, Some(true));
        let mut frame = 0;
        let lists = lists();
        let outcome = loop {
            let counts = play(&mut search, frame, &lists, None);
            search.waiting = true;
            frame += 13;
            let outcome = search.evaluate(frame, |slot| counts.get(slot as usize).map(|&c| c as u32));
            if outcome != Outcome::Next {
                break outcome;
            }
            assert!(search.steps < 200);
        };
        let target = search.planted.as_ref().and_then(|p| p.target).expect("a command was planted");
        let Outcome::Found { op: Some(op), texels, .. } = outcome else { panic!("{outcome:?}") };
        assert_eq!((op.program, texels), (target.1, i64::from(PLANTED)));
    }
}
