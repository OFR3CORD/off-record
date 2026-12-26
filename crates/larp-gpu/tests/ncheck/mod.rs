//! The checker's records: what every rig that holds a native program against its reference
//! tells the one command that judges them (a script that counts these lines).
//!
//! A rig calls [`made`] when it has a program's translation, [`reference`] when the reference
//! (the translation as the combined build makes it, or what the game wrote) has run a case,
//! [`candidate`] when a form of the native program has run the same case, and [`timed`] for a
//! pair of card times taken in turns. Each call is one line, tab separated, beginning `NCHECK`,
//! on standard output and, appended, in the file `LARP_NCHECK_OUT` names. The rig's own asserts
//! stay as they are: these lines are counted by the command, which trusts no test's word that
//! it passed. What it makes of them:
//!
//! - a program with no `case` line, or whose lines compare no word, compared nothing: FAIL;
//! - a reference that left its outputs as they were in every case wrote nothing: FAIL (the
//!   blank constants of 12-23, where both programs leave at once);
//! - the control: a candidate's words are also held against the reference's words of the
//!   case before it with outputs of the same sizes. They must differ somewhere, in at least
//!   one case, or the cases cannot tell two outputs apart;
//! - a `made` line whose translation was not made with `LARP_ROOT_CONSTANTS=1` and
//!   `LARP_LICM=1` voids the program's times.
//!
//! No dependency but `std`: the file is taken by path into the rigs of two crates
//! (`native_harness`, the draw rigs, `larp-shader`'s `pair_rig`).
#![allow(dead_code, clippy::too_many_arguments, clippy::cast_precision_loss)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Write as _;

/// The most words of one case's outputs kept for the control of a later case.
const KEPT_WORDS: usize = 8 << 20;
/// The most output shapes a program's earlier references are kept for.
const KEPT_SHAPES: usize = 64;

#[derive(Default)]
struct Program {
    stage: String,
    kind: String,
    cases: u64,
    case: String,
    /// The reference's words of the case at hand.
    reference: Option<Vec<Vec<u32>>>,
    /// How many of them differ from what the outputs held before the run; -1 unknown.
    touched: i64,
    /// By the outputs' sizes: the reference's words of the last earlier case of that shape.
    earlier: HashMap<Vec<usize>, Vec<Vec<u32>>>,
    /// By a case's key (a rig's print of the case's inputs): the reference's words, what was touched and
    /// the case's name, for a test that runs several cases' references before their candidates.
    keyed: HashMap<u64, (Vec<Vec<u32>>, i64, String)>,
    made: bool,
}

thread_local! {
    static PROGRAMS: RefCell<HashMap<String, Program>> = RefCell::new(HashMap::new());
}

/// Whether the checker listens (`LARP_NCHECK_OUT` is set): rigs may skip work done for it alone.
pub fn on() -> bool {
    std::env::var_os("LARP_NCHECK_OUT").is_some()
}

/// Whether the rigs time by themselves a case no test of theirs times (`LARP_NCHECK_AUTOTIME=1`).
pub fn autotime() -> bool {
    std::env::var("LARP_NCHECK_AUTOTIME").is_ok_and(|v| v.trim() == "1")
}

fn line(fields: &[String]) {
    let text = format!("NCHECK\t{}", fields.join("\t"));
    println!("{text}");
    if let Some(path) = std::env::var_os("LARP_NCHECK_OUT")
        && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path)
    {
        let _ = writeln!(f, "{text}");
    }
}

fn clean(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

fn switch(name: &str) -> String {
    std::env::var(name).map_or_else(|_| "unset".to_owned(), |v| clean(v.trim()))
}

fn shape(outputs: &[Vec<u32>]) -> Vec<usize> {
    outputs.iter().map(Vec::len).collect()
}

/// The words of `a` that differ from `b`'s, output by output over the words both have, and
/// the words held against each other; an output only one side has, or of another length,
/// counts every word of the longer as different.
pub fn differing(a: &[Vec<u32>], b: &[Vec<u32>]) -> (u64, u64) {
    let (mut differ, mut words) = (0u64, 0u64);
    for k in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(k).map_or(&[][..], |v| &v[..]), b.get(k).map_or(&[][..], |v| &v[..]));
        differ += x.iter().zip(y).filter(|(p, q)| p != q).count() as u64;
        differ += x.len().abs_diff(y.len()) as u64;
        words += x.len().max(y.len()) as u64;
    }
    (differ, words)
}

/// The translation of `hash` is at hand: how it was made. `rooted`: the tables' constant views
/// it reads directly (`direct`) are root constant buffers (`cbvs` of them), as the combined
/// build makes them.
pub fn made(hash: &str, stage: &str, cbvs: usize, srvs: usize, direct: usize) {
    let first = PROGRAMS.with_borrow_mut(|p| {
        let p = p.entry(hash.to_owned()).or_default();
        p.stage = stage.to_owned();
        !std::mem::replace(&mut p.made, true)
    });
    if first {
        line(&[
            "made".into(),
            clean(hash),
            clean(stage),
            switch("LARP_ROOT_CONSTANTS"),
            switch("LARP_LICM"),
            cbvs.to_string(),
            srvs.to_string(),
            direct.to_string(),
        ]);
    }
}

/// The reference of `hash` has run `case`: `kind` says what it is (`translation`, or `game` for
/// what a capture says the game wrote), `before` what the outputs held before the run (where
/// the rig knows), `outputs` the words it left.
pub fn reference(hash: &str, stage: &str, kind: &str, case: &str, before: Option<&[Vec<u32>]>, outputs: &[Vec<u32>]) {
    PROGRAMS.with_borrow_mut(|p| {
        let p = p.entry(hash.to_owned()).or_default();
        p.stage = stage.to_owned();
        p.kind = kind.to_owned();
        p.cases += 1;
        p.case = if case.is_empty() { format!("case {}", p.cases) } else { clean(case) };
        if let Some(last) = p.reference.take()
            && last.iter().map(Vec::len).sum::<usize>() <= KEPT_WORDS
            && (p.earlier.len() < KEPT_SHAPES || p.earlier.contains_key(&shape(&last)))
        {
            p.earlier.insert(shape(&last), last);
        }
        p.touched = before.map_or(-1, |b| differing(outputs, b).0 as i64);
        p.reference = Some(outputs.to_vec());
    });
}

/// [`reference`] of a case the rig can tell again by `key` (a print of all the case's inputs): a
/// candidate run later with the same key ([`candidate_of`]) is held against this run, whatever
/// other cases' references ran in between.
pub fn reference_of(hash: &str, stage: &str, kind: &str, case: &str, key: u64, before: Option<&[Vec<u32>]>, outputs: &[Vec<u32>]) {
    reference(hash, stage, kind, case, before, outputs);
    PROGRAMS.with_borrow_mut(|p| {
        let p = p.entry(hash.to_owned()).or_default();
        if outputs.iter().map(Vec::len).sum::<usize>() <= KEPT_WORDS && (p.keyed.len() < KEPT_SHAPES || p.keyed.contains_key(&key)) {
            p.keyed.insert(key, (outputs.to_vec(), p.touched, p.case.clone()));
        }
    });
}

/// [`candidate`] of the case with `key`: where that case's reference is kept, it is put back as
/// the reference at hand first.
pub fn candidate_of(hash: &str, stage: &str, form: &str, key: u64, outputs: &[Vec<u32>]) -> u64 {
    PROGRAMS.with_borrow_mut(|p| {
        let p = p.entry(hash.to_owned()).or_default();
        if let Some((words, touched, case)) = p.keyed.get(&key) {
            if p.reference.as_ref() != Some(words) {
                if let Some(last) = p.reference.take()
                    && last.iter().map(Vec::len).sum::<usize>() <= KEPT_WORDS
                    && (p.earlier.len() < KEPT_SHAPES || p.earlier.contains_key(&shape(&last)))
                    && &last != words
                {
                    p.earlier.insert(shape(&last), last);
                }
                p.reference = Some(words.clone());
            }
            p.touched = *touched;
            p.case = case.clone();
        }
    });
    candidate(hash, stage, form, outputs)
}

/// Form `form` of the native program of `hash` has run the case its reference ran last:
/// counts the words that differ, runs the control and writes the case's line. Returns the
/// words that differ; `u64::MAX` when no reference ran first (the line says so, and the
/// command fails the program).
pub fn candidate(hash: &str, stage: &str, form: &str, outputs: &[Vec<u32>]) -> u64 {
    let (fields, differ) = PROGRAMS.with_borrow_mut(|p| {
        let p = p.entry(hash.to_owned()).or_default();
        let head = vec!["case".to_owned(), clean(hash), clean(stage), clean(form)];
        let Some(reference) = &p.reference else {
            let rest = ["none", "no reference ran before this candidate", "0", "0", "-1", "-1", "-1"].map(str::to_owned);
            return ([head, rest.to_vec()].concat(), u64::MAX);
        };
        let (differ, words) = differing(outputs, reference);
        // The control: this case's candidate against an earlier case's reference.
        let (control, control_words) = match p.earlier.get(&shape(reference)) {
            Some(other) => {
                let (d, w) = differing(outputs, other);
                (d as i64, w as i64)
            }
            None => (-1, -1),
        };
        let rest = vec![
            p.kind.clone(),
            p.case.clone(),
            words.to_string(),
            differ.to_string(),
            p.touched.to_string(),
            control.to_string(),
            control_words.to_string(),
        ];
        ([head, rest].concat(), differ)
    });
    line(&fields);
    differ
}

/// Card times of one dispatch or draw of form `form` and of its reference, taken in turns:
/// each `[median, least, most]` in milliseconds. `size` names the case (`2560x1440`), `work`
/// orders the sizes (groups, pixels or meshlets), `source` says who asked (`test` for a
/// test's own timing, `auto` for the rig's).
pub fn timed(hash: &str, stage: &str, form: &str, size: &str, work: u64, native: [f64; 3], translation: [f64; 3], source: &str) {
    let ms = |v: f64| format!("{v:.6}");
    line(&[
        "time".into(),
        clean(hash),
        clean(stage),
        clean(form),
        clean(size),
        work.to_string(),
        ms(native[0]),
        ms(native[1]),
        ms(native[2]),
        ms(translation[0]),
        ms(translation[1]),
        ms(translation[2]),
        clean(source),
        switch("LARP_ROOT_CONSTANTS"),
        switch("LARP_LICM"),
    ]);
}

/// `[median, least, most]` of `samples` (emptied of nothing; sorted in place).
pub fn spread(samples: &mut [f64]) -> [f64; 3] {
    assert!(!samples.is_empty(), "no time taken");
    samples.sort_by(f64::total_cmp);
    [samples[samples.len() / 2], samples[0], samples[samples.len() - 1]]
}

/// What the game's loader (`larp_gpu::shader_replace::apply`) says of a compiled native program:
/// `game` is its answer on the translation's own interface, as a pipeline asks first (`direct`,
/// `plain` for the form it took, `refused`), `lists` its answer for the plain form on the
/// interface through the lists (`plain` or `refused`), `why` the loader's own words.
pub fn loader(hash: &str, stage: &str, game: &str, lists: &str, has_direct: bool, why: &str) {
    line(&["loader".into(), clean(hash), clean(stage), clean(game), clean(lists), u8::from(has_direct).to_string(), clean(why)]);
}

/// A remark on a program for the command's table (a rig's refusal, a case left out).
pub fn note(hash: &str, text: &str) {
    line(&["note".into(), clean(hash), clean(text)]);
}

/// The self-test of the counting itself, with no card: of a reference of `words` words, a
/// copy must differ in no word, a copy with one word left as it was before in one, and a
/// copy with a wrong last word in one, the last. Panics otherwise. The rigs' self-tests on
/// the card (`ncheck_selftest.rs`) do the same with three compiled programs.
pub fn count_selftest() {
    let before = vec![vec![0x7fc0_deadu32; 64]];
    let good: Vec<Vec<u32>> = vec![(0..64u32).map(|i| i.wrapping_mul(0x9e37_79b9) | 1).collect()];
    assert_eq!(differing(&good, &good), (0, 64));
    let mut unwritten = good.clone();
    unwritten[0][19] = before[0][19];
    assert_eq!(differing(&unwritten, &good), (1, 64), "a word left unwritten is not seen");
    let mut last = good.clone();
    last[0][63] ^= 1;
    assert_eq!(differing(&last, &good), (1, 64), "a wrong last word is not seen");
    assert_eq!(differing(&[good[0][..63].to_vec()], &good), (1, 64), "an output a word short passes");
    assert_eq!(differing(&[], &good), (64, 64), "an output that is not there passes");
    assert_eq!(differing(&good, &before).0, 64, "the reference's own writes are not seen");
}
