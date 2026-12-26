//! The census of console waves cut in two: for a console wave64 compute program on a host of
//! 32-lane waves, which form `emit` took ([`Form`]) and which of its cross-lane operations can
//! give another result than the console's 64 lanes ([`Kind`]). The ladder of forms names each
//! attempt ([`attempt`]), the lowering notes each such operation where it lowers it ([`note`]),
//! and the shader that comes out carries both ([`super::HostShader::waves`], two words, kept in
//! the host's shader cache), so that the offline tool can list every program and the host can
//! say so when a program that is not exact is first used.
//!
//! Nothing here changes a translation.

/// The form a program was taken in. The numbers are the cache's: never reuse one.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Form {
    /// Not a console wave cut in two (another stage, a wave32 program, a host of 64-lane
    /// waves), a stub, or a replacement of ours.
    #[default]
    None = 0,
    /// The program as it is: the two host waves exchange at group barriers, or nothing in it
    /// crosses lanes.
    Whole = 1,
    /// By rule ([`super::by_hash::Rule::LocalWaves`]): each host wave a wave of its own, the
    /// allocation idiom proven.
    LocalRule = 2,
    /// Two console lanes to a host thread: one host wave is the console's.
    LanePairs = 3,
    /// By rule, branches taken by the whole console wave.
    WaveWide = 4,
    /// By rule, the same with first-lane reads of scalars' makings.
    WaveWideMade = 5,
    /// By rule, the console's branches.
    ConsoleBranches = 6,
    /// Early-outs left out, the halves exchange.
    NoEarlyOuts = 7,
    /// Skips left out, the halves exchange.
    NoSkips = 8,
    /// Every skip left out that the code behind cannot see, the halves exchange.
    DeepNoSkips = 9,
    /// Each host wave a wave of its own, the allocation idiom proven (`lower::wave_local`).
    LocalIdiom = 10,
    /// Each host wave a wave of its own, the idiom NOT proven: counts, sums and ballots per
    /// half.
    LocalHalves = 11,
    /// The same with every mask, lane read and lane write per half.
    LocalAny = 12,
    /// Last: branches taken by the whole console wave, at group barriers in branches.
    WidenLast = 13,
    /// The retry behind a lane-mask refusal (wide branches or split joins) and threaded edges.
    Retry = 14,
    /// A host-scoped retry (every lane, AMD).
    EveryLane = 15,
}

impl Form {
    const ALL: [Form; 16] = [
        Form::None, Form::Whole, Form::LocalRule, Form::LanePairs, Form::WaveWide, Form::WaveWideMade,
        Form::ConsoleBranches, Form::NoEarlyOuts, Form::NoSkips, Form::DeepNoSkips, Form::LocalIdiom,
        Form::LocalHalves, Form::LocalAny, Form::WidenLast, Form::Retry, Form::EveryLane,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Form::None => "none",
            Form::Whole => "whole",
            Form::LocalRule => "local-rule",
            Form::LanePairs => "lane-pairs",
            Form::WaveWide => "wave-wide",
            Form::WaveWideMade => "wave-wide-made",
            Form::ConsoleBranches => "console-branches",
            Form::NoEarlyOuts => "no-early-outs",
            Form::NoSkips => "no-skips",
            Form::DeepNoSkips => "deep-no-skips",
            Form::LocalIdiom => "local-idiom",
            Form::LocalHalves => "local-halves",
            Form::LocalAny => "local-any",
            Form::WidenLast => "widen-last",
            Form::Retry => "retry",
            Form::EveryLane => "every-lane",
        }
    }

    /// Whether each host wave runs as a wave of its own in it (no exchange).
    fn local(self) -> bool {
        matches!(self, Form::LocalRule | Form::LocalIdiom | Form::LocalHalves | Form::LocalAny)
    }
}

/// A cross-lane operation whose result can differ from the console's 64 lanes. The numbers
/// are bits of the cache's word: never reuse one.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A first-lane read where not every lane runs, of a value not shown alike in the lanes:
    /// each half reads its own first lane. Differs where the lanes differ and the console's
    /// first lane is in the other half.
    First = 0,
    /// A count, sum, minimum, maximum, OR or AND over the wave, per half.
    Reduce = 1,
    /// A lane mask read as a number, per half (a ballot of 32).
    Ballot = 2,
    /// A read of a numbered lane, taken in the own half.
    LaneRead = 3,
    /// A write of a numbered lane, taken in the own half.
    LaneWrite = 4,
    /// A permute, swizzle or `v_permlane` whose source lane may be outside EXEC or have left:
    /// read as the host lane holds it (the console: 0, or the old value).
    IdleSource = 5,
    /// A stripped form (skips or early-outs left out) without the marks of
    /// `by_hash::STRIPPED_GONE`: a wave with no lane left runs code the console skips.
    NoGoneMarks = 6,
    /// An LDS read under a guard without `by_hash::IDLE_LDS_READS`: a lane outside EXEC
    /// reads at whatever its address register holds.
    IdleLds = 7,
    /// A first-lane read as [`Kind::First`] in a form whose host waves run on their own with
    /// the allocation idiom proven: the idiom's own read of the reserved base is of this kind
    /// and is right per half; another one is not told apart.
    FirstLocal = 8,
}

impl Kind {
    const ALL: [Kind; 9] = [
        Kind::First, Kind::Reduce, Kind::Ballot, Kind::LaneRead, Kind::LaneWrite, Kind::IdleSource,
        Kind::NoGoneMarks, Kind::IdleLds, Kind::FirstLocal,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Kind::First => "first-lane",
            Kind::Reduce => "reduce",
            Kind::Ballot => "ballot",
            Kind::LaneRead => "lane-read",
            Kind::LaneWrite => "lane-write",
            Kind::IdleSource => "idle-source",
            Kind::NoGoneMarks => "no-gone-marks",
            Kind::IdleLds => "idle-lds",
            Kind::FirstLocal => "first-lane-local",
        }
    }

    const fn bit(self) -> u32 {
        1 << self as u32
    }
}

/// What a program's [`Report`] comes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    /// Not a console wave cut in two.
    NotSplit,
    /// The console's 64 lanes, by construction or by proof.
    Exact,
    /// Exact in what it computes; lanes outside EXEC touch what the console's do not (time,
    /// reads outside the group's memory): [`Kind::NoGoneMarks`], [`Kind::IdleLds`] alone.
    Idle,
    /// Only first-lane reads per half of values not shown alike, or reads of lanes outside
    /// EXEC: the console's result wherever the lanes agree.
    Unproven,
    /// A decision, count or lane read per half used as data: half-tile results.
    Approximate,
}

impl Verdict {
    pub fn name(self) -> &'static str {
        match self {
            Verdict::NotSplit => "not-split",
            Verdict::Exact => "exact",
            Verdict::Idle => "idle",
            Verdict::Unproven => "unproven",
            Verdict::Approximate => "APPROXIMATE",
        }
    }
}

/// One program's census.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Report {
    pub form: Form,
    /// The [`Kind`]s met, a bit each.
    pub kinds: u32,
    /// How many places (at most 4,095 are counted).
    pub sites: u32,
    /// The console code offset of the first such place (20 bits are kept).
    pub first: u32,
    /// The group barriers the translation added so that its two host waves meet (exchanges,
    /// LDS meetings, the marks' answers), as lowered, before the clean-up passes; at most
    /// 4,095 are counted. The cost of an exact form that is not lane pairs.
    pub barriers: u32,
}

impl Report {
    /// The two words the shader carries: form in bits 0-7, kinds in 8-19, sites in 20-31; the
    /// first place's offset in bits 0-19, the barriers in 20-31.
    pub fn pack(self) -> [u32; 2] {
        [
            self.form as u32 | (self.kinds & 0xfff) << 8 | self.sites.min(0xfff) << 20,
            self.first & 0xf_ffff | self.barriers.min(0xfff) << 20,
        ]
    }

    pub fn unpack(w: [u32; 2]) -> Report {
        let form = Form::ALL.get((w[0] & 0xff) as usize).copied().unwrap_or(Form::None);
        Report { form, kinds: w[0] >> 8 & 0xfff, sites: w[0] >> 20, first: w[1] & 0xf_ffff, barriers: w[1] >> 20 }
    }

    pub fn has(&self, k: Kind) -> bool {
        self.kinds & k.bit() != 0
    }

    pub fn kinds(&self) -> impl Iterator<Item = Kind> + '_ {
        Kind::ALL.into_iter().filter(|k| self.has(*k))
    }

    pub fn verdict(&self) -> Verdict {
        const DATA: u32 = Kind::Reduce.bit() | Kind::Ballot.bit() | Kind::LaneRead.bit() | Kind::LaneWrite.bit();
        const UNPROVEN: u32 = Kind::First.bit() | Kind::IdleSource.bit() | Kind::FirstLocal.bit();
        if self.form == Form::None {
            Verdict::NotSplit
        } else if self.kinds & DATA != 0 || matches!(self.form, Form::LocalHalves | Form::LocalAny) {
            Verdict::Approximate
        } else if self.kinds & UNPROVEN != 0 {
            Verdict::Unproven
        } else if self.kinds != 0 {
            Verdict::Idle
        } else {
            Verdict::Exact
        }
    }

    /// One line: `verdict form=.. kinds=a,b sites=n first=0x..`.
    pub fn text(&self) -> String {
        let kinds: Vec<&str> = self.kinds().map(Kind::name).collect();
        let mut s = format!("{} form={}", self.verdict().name(), self.form.name());
        if !kinds.is_empty() {
            s.push_str(&format!(" kinds={} sites={} first={:#x}", kinds.join(","), self.sites, self.first));
        }
        s.push_str(&format!(" barriers={}", self.barriers));
        s
    }
}

#[derive(Clone, Copy)]
struct Attempt {
    form: Form,
    /// A stripped form (skips or early-outs left out).
    stripped: bool,
}

thread_local! {
    static ATTEMPT: std::cell::Cell<Attempt> =
        const { std::cell::Cell::new(Attempt { form: Form::Whole, stripped: false }) };
    static NOTES: std::cell::Cell<Report> =
        const { std::cell::Cell::new(Report { form: Form::None, kinds: 0, sites: 0, first: 0, barriers: 0 }) };
}

/// Runs `f`, one attempt of the ladder at a program, as `form`; `stripped`: on a program with
/// skips or early-outs left out. What was set before holds again after it.
pub(super) fn attempt<R>(form: Form, stripped: bool, f: impl FnOnce() -> R) -> R {
    let was = ATTEMPT.replace(Attempt { form, stripped });
    let r = f();
    ATTEMPT.set(was);
    r
}

/// The form of the attempt under way.
pub(super) fn form() -> Form {
    ATTEMPT.get().form
}

/// Before a program is lowered: no notes.
pub(super) fn begin() {
    NOTES.set(Report::default());
}

/// The lowering met `kind` at console offset `offset`. Counted only for a console wave cut in
/// two (`split`). Per-half results of a form whose idiom is proven are the idiom's own and
/// are not noted; its first-lane reads are, as [`Kind::FirstLocal`].
pub(super) fn note(split: bool, kind: Kind, offset: usize) {
    if !split {
        return;
    }
    let form = form();
    let kind = match kind {
        Kind::Reduce | Kind::Ballot if matches!(form, Form::LocalRule | Form::LocalIdiom) => return,
        Kind::First if matches!(form, Form::LocalRule | Form::LocalIdiom) => Kind::FirstLocal,
        k => k,
    };
    let mut r = NOTES.get();
    if r.sites == 0 {
        r.first = offset as u32;
    }
    r.kinds |= kind.bit();
    r.sites = r.sites.saturating_add(1);
    NOTES.set(r);
}

/// The lowering added a group barrier of its own.
pub(super) fn barrier() {
    let mut r = NOTES.get();
    r.barriers = r.barriers.saturating_add(1);
    NOTES.set(r);
}

/// After a program is lowered: its two words. `split`: a console wave64 compute program on a
/// host of 32-lane waves that came out for 32 lanes; `marks`: with the marks of
/// `by_hash::STRIPPED_GONE`.
pub(super) fn take(split: bool, marks: bool) -> [u32; 2] {
    let mut r = NOTES.take();
    if !split {
        return Report::default().pack();
    }
    let a = ATTEMPT.get();
    r.form = a.form;
    if a.stripped && !marks {
        r.kinds |= Kind::NoGoneMarks.bit();
    }
    debug_assert!(!r.form.local() || r.form != Form::None);
    r.pack()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_carry_the_report() {
        for form in Form::ALL {
            let r = Report { form, kinds: Kind::First.bit() | Kind::IdleLds.bit(), sites: 7, first: 0x1a8, barriers: 9 };
            assert_eq!(Report::unpack(r.pack()), r);
            assert_eq!(Form::ALL[form as usize], form);
        }
        assert_eq!(Report::unpack([0, 0]).verdict(), Verdict::NotSplit);
        assert_eq!(Report::unpack([0xff, 0]).form, Form::None);
    }

    #[test]
    fn a_per_half_form_is_never_exact() {
        let v = |form, kinds: u32| Report { form, kinds, sites: 1, first: 0, barriers: 0 }.verdict();
        assert_eq!(v(Form::Whole, 0), Verdict::Exact);
        assert_eq!(v(Form::LanePairs, 0), Verdict::Exact);
        assert_eq!(v(Form::LocalIdiom, 0), Verdict::Exact);
        assert_eq!(v(Form::LocalHalves, 0), Verdict::Approximate);
        assert_eq!(v(Form::LocalAny, 0), Verdict::Approximate);
        assert_eq!(v(Form::Whole, Kind::First.bit()), Verdict::Unproven);
        assert_eq!(v(Form::NoSkips, Kind::NoGoneMarks.bit()), Verdict::Idle);
        assert_eq!(v(Form::NoSkips, Kind::NoGoneMarks.bit() | Kind::Reduce.bit()), Verdict::Approximate);
    }

    #[test]
    fn an_idiom_form_keeps_its_own_counts_out() {
        attempt(Form::LocalIdiom, false, || {
            begin();
            note(true, Kind::Reduce, 0x10);
            note(true, Kind::First, 0x20);
            let r = Report::unpack(take(true, false));
            assert_eq!((r.form, r.kinds, r.sites, r.first), (Form::LocalIdiom, Kind::FirstLocal.bit(), 1, 0x20));
            assert_eq!(r.barriers, 0);
        });
        attempt(Form::LocalHalves, true, || {
            begin();
            note(true, Kind::Reduce, 0x10);
            note(false, Kind::Ballot, 0x14);
            let r = Report::unpack(take(true, false));
            assert_eq!(r.kinds, Kind::Reduce.bit() | Kind::NoGoneMarks.bit());
            assert_eq!(Report::unpack(take(false, false)), Report::default());
        });
    }
}
