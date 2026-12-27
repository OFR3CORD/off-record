//! Diagnostics: which commands of a host list read or write what a shader
//! before them in the list wrote through an unordered access view, with no
//! barrier recorded between that orders such a write.
//!
//! The console runs a list in order, so a barrier the title leaves out
//! costs it nothing there; on the host nothing orders the two commands
//! (D3D12: work with no barrier between may overlap). The only place known
//! is the distant windows' cull (`crate::barriers::Wait::WindowCull`), found by what it
//! did to the picture. This counts the others by pair of programs.
//!
//! What is counted is what the views say, not what the shaders do: a program
//! that may store counts as writing every unordered view it names, and a
//! texture's view counts as the whole texture. So a pair here is a candidate
//! to read by hand, and a program that is in none has no such neighbour,
//! as far as the views are seen: not those a program picks from the heap by
//! index, nor a write in an earlier list of the same submission.

use std::collections::HashMap;
use std::sync::Mutex;

/// What a view is of: title memory `[start, end)`, or a texture by the
/// title's resource (a placed one by its memory's address).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ViewKey {
    Range(u64, u64),
    Texture(usize),
}

impl ViewKey {
    /// Whether the two name memory in common.
    pub(crate) fn meets(&self, other: &ViewKey) -> bool {
        match (self, other) {
            (ViewKey::Range(a, b), ViewKey::Range(c, d)) => a < d && c < b,
            (ViewKey::Texture(a), ViewKey::Texture(b)) => a == b,
            _ => false,
        }
    }
}

/// How the later command of a pair uses what the earlier one wrote.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub(crate) enum Use {
    /// Through an unordered access view, by a program that may store.
    Unordered,
    /// The same, by a program that stores nothing.
    UnorderedRead,
    /// Through a shader resource or constant view of a buffer.
    Buffer,
    /// Through a shader resource view of a texture.
    Texture,
    /// As the record of an indirect execution.
    Record,
}

/// A command as the count takes it: its pipeline (a number that stands for
/// it), whether it is a dispatch, whether its program may store.
#[derive(Clone, Copy)]
pub(crate) struct Command {
    pub(crate) program: usize,
    pub(crate) dispatch: bool,
    pub(crate) stores: bool,
}

/// The writes of one host list no barrier has ordered yet.
#[derive(Default)]
pub(crate) struct Stores {
    open: Vec<(ViewKey, usize, bool)>,
}

/// Two commands with no barrier between them: the programs of the earlier and the
/// later, whether both are dispatches, and the later one's use.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Pair {
    pub(crate) writer: usize,
    pub(crate) reader: usize,
    pub(crate) dispatches: bool,
    pub(crate) how: Use,
}

impl Stores {
    /// A global barrier: every write before it is ordered, if its first half
    /// covers a shader's unordered write.
    pub(crate) fn global(&mut self, barrier: &crate::barriers::Global) {
        if barrier.orders_stores() {
            self.open.clear();
        }
    }

    /// A barrier of texture `resource`.
    pub(crate) fn texture(&mut self, resource: usize) {
        self.open.retain(|o| o.0 != ViewKey::Texture(resource));
    }

    /// A command that uses `uses` and names the unordered views
    /// `unordered`: the pairs it makes with the writes not ordered, each
    /// once, and its own writes after them.
    pub(crate) fn command(&mut self, command: Command, unordered: &[ViewKey], uses: &[(ViewKey, Use)]) -> Vec<Pair> {
        let mut pairs: Vec<Pair> = Vec::new();
        if self.open.is_empty() && !command.stores {
            return pairs;
        }
        let through = if command.stores { Use::Unordered } else { Use::UnorderedRead };
        let all = unordered.iter().map(|&k| (k, through)).chain(uses.iter().copied());
        for (key, how) in all {
            for &(written, writer, dispatch) in &self.open {
                if written.meets(&key) {
                    let pair = Pair { writer, reader: command.program, dispatches: dispatch && command.dispatch, how };
                    if !pairs.contains(&pair) {
                        pairs.push(pair);
                    }
                }
            }
        }
        if command.stores {
            for &key in unordered {
                let write = (key, command.program, command.dispatch);
                if !self.open.contains(&write) {
                    self.open.push(write);
                }
            }
        }
        pairs
    }
}

/// What is known of a pair since the last report: how often, and the two
/// programs' names.
struct Seen {
    times: u64,
    names: [String; 2],
}

static PAIRS: Mutex<Option<HashMap<Pair, Seen>>> = Mutex::new(None);

/// Counts `pairs`; `name` gives a pipeline's shaders.
pub(crate) fn count(pairs: &[Pair], name: impl Fn(usize) -> String) {
    if pairs.is_empty() {
        return;
    }
    let mut all = PAIRS.lock().unwrap_or_else(|e| e.into_inner());
    let all = all.get_or_insert_with(HashMap::new);
    for pair in pairs {
        all.entry(*pair)
            .or_insert_with(|| Seen { times: 0, names: [name(pair.writer), name(pair.reader)] })
            .times += 1;
    }
}

/// How many pairs a report names.
const NAMED: usize = 40;

/// The pairs since the last report, a frame: by use, dispatches apart from
/// draws, then the most frequent ones by name.
pub(crate) fn report(frames: f64) {
    let Some(pairs) = PAIRS.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return;
    };
    let mut kinds: std::collections::BTreeMap<(bool, Use), (u64, u64)> = Default::default();
    for (pair, seen) in &pairs {
        let kind = kinds.entry((pair.dispatches, pair.how)).or_default();
        kind.0 += seen.times;
        kind.1 += 1;
    }
    for ((dispatches, how), (times, programs)) in kinds {
        tracing::debug!(
            "  written through an unordered view and used by a later command with no barrier between ({}, {how:?}): {:.1} a \
             frame, {programs} pairs of programs",
            if dispatches { "both dispatches" } else { "with a draw" },
            times as f64 / frames,
        );
    }
    let mut named: Vec<(&Pair, &Seen)> = pairs.iter().filter(|(p, _)| p.dispatches || p.how != Use::Unordered).collect();
    named.sort_by_key(|(_, seen)| std::cmp::Reverse(seen.times));
    for (pair, seen) in named.into_iter().take(NAMED) {
        tracing::debug!(
            "    no barrier between: {:.2} a frame, {:?}{}: {} -> {}",
            seen.times as f64 / frames,
            pair.how,
            if pair.dispatches { "" } else { " (with a draw)" },
            seen.names[0],
            seen.names[1],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::barriers::{ACCESS_UNORDERED_ACCESS, FULL, Global, SYNC_ALL, SYNC_COPY};

    const WRITER: Command = Command { program: 1, dispatch: true, stores: true };
    const READER: Command = Command { program: 2, dispatch: true, stores: false };
    const BUFFER: ViewKey = ViewKey::Range(0x1000, 0x1100);

    fn pair(how: Use) -> Pair {
        Pair { writer: 1, reader: 2, dispatches: true, how }
    }

    /// A buffer written through an unordered view and read through a shader
    /// resource view: a pair until a barrier that covers the write stands
    /// between, however the barrier is made; one that covers a copy alone
    /// orders nothing here.
    #[test]
    fn a_buffer_read_after_a_write_is_a_pair_until_a_barrier_orders_the_write() {
        let mut stores = Stores::default();
        let read = [(ViewKey::Range(0x1080, 0x1090), Use::Buffer)];
        assert_eq!(stores.command(WRITER, &[BUFFER], &[]), []);
        assert_eq!(stores.command(READER, &[], &read), [pair(Use::Buffer)]);
        stores.global(&Global { sync: [SYNC_COPY, SYNC_ALL], access: [0x400, 0] });
        stores.texture(0x77);
        assert_eq!(stores.command(READER, &[], &read), [pair(Use::Buffer)]);
        stores.global(&Global { sync: [0x80, 0x80], access: [ACCESS_UNORDERED_ACCESS, ACCESS_UNORDERED_ACCESS] });
        assert_eq!(stores.command(READER, &[], &read), []);
        stores.command(WRITER, &[BUFFER], &[]);
        stores.global(&FULL);
        assert_eq!(stores.command(READER, &[], &read), []);
    }

    /// Bytes beside the write, and another texture, make none; the same
    /// texture does until a barrier names it.
    #[test]
    fn only_shared_memory_makes_a_pair() {
        let mut stores = Stores::default();
        stores.command(WRITER, &[BUFFER, ViewKey::Texture(5)], &[]);
        let beside = [(ViewKey::Range(0x1100, 0x1200), Use::Buffer), (ViewKey::Texture(6), Use::Texture)];
        assert_eq!(stores.command(READER, &[], &beside), []);
        let same = [(ViewKey::Texture(5), Use::Texture)];
        assert_eq!(stores.command(READER, &[], &same), [pair(Use::Texture)]);
        stores.texture(5);
        assert_eq!(stores.command(READER, &[], &same), []);
        // The barrier of the texture left the buffer's write open.
        assert_eq!(stores.command(READER, &[BUFFER], &[]), [pair(Use::UnorderedRead)]);
    }

    /// A command does not pair with itself, and a second one that writes the
    /// same view pairs once.
    #[test]
    fn a_command_pairs_with_those_before_it_alone() {
        let mut stores = Stores::default();
        assert_eq!(stores.command(WRITER, &[BUFFER], &[(BUFFER, Use::Buffer)]), []);
        let again = stores.command(WRITER, &[BUFFER], &[]);
        assert_eq!(again, [Pair { writer: 1, reader: 1, dispatches: true, how: Use::Unordered }]);
        let draw = Command { program: 2, dispatch: false, stores: false };
        assert_eq!(stores.command(draw, &[], &[(BUFFER, Use::Record)]), [Pair { dispatches: false, ..pair(Use::Record) }]);
    }
}
