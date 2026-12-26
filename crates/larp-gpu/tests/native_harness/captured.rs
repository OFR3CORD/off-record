//! A pass captured from the game by the replay tool's capture (`LARP_REPLAY`, a diagnostics
//! build), as a scene of this harness: the program's real inputs, and what the game's
//! translation wrote.
//!
//! A capture is a folder with `pass.txt` and `data.bin`. The lines read here:
//!
//! ```text
//! groups 96 192 1                          the dispatch
//! entry <table> <entry> slot <heap slot>   the view at 32 * entry of a table
//! entry <table> <entry> heap <byte> <len>  a constant view in the title's heap (`range` of that byte)
//! entry <table> <entry> direct <at>+<len>  a constant view on a root SRV: its bytes in data.bin
//! slot <slot> srv|uav tex|buf <res> ...    the view in that slot (a buffer's: first byte, bytes)
//! res <res> tex <dimension> <w> <h> <depth> <levels> <format> ...
//! range <res> <byte> <len> <at>+<len> -    a buffer's bytes in data.bin
//! sub <res> <index> <format> <w> <h> <d> <row pitch> <rows> <at>+<len> <after at>+<len> | -
//! ```
//!
//! Left out: the title's own view slots (the scene places the views in slots of its own), the
//! sampler heap (the programs handled here use immediate samplers only) and view descriptions
//! (a view is of its whole texture). A buffer's view begins at its first byte (no shift).

use std::collections::HashMap;
use std::path::Path;

use super::volumes::{RawSub, RawTex};
use super::{Fmt, Scene, Tex, View};

pub struct Captured {
    pub scene: Scene,
    /// What the game wrote, per output in the scene's order: the texture's words.
    pub after: Vec<Vec<u32>>,
}

fn span(s: &str) -> (usize, usize) {
    let (at, len) = s.split_once('+').unwrap_or_else(|| panic!("a span: {s}"));
    (at.parse().unwrap(), len.parse().unwrap())
}

fn n(s: &str) -> u32 {
    s.parse().unwrap_or_else(|_| panic!("a number: {s}"))
}

/// The lines of one kind.
fn of<'a>(lines: &'a [Vec<&'a str>], kind: &'a str) -> impl Iterator<Item = &'a Vec<&'a str>> + 'a {
    lines.iter().filter(move |l| l.first() == Some(&kind))
}

/// The bytes of the range of buffer `res` (any buffer's: `None`) that begins at its byte `byte`.
fn range<'a>(lines: &[Vec<&str>], data: &'a [u8], res: Option<u32>, byte: u32) -> &'a [u8] {
    let l = of(lines, "range").find(|l| res.map_or(true, |r| n(l[1]) == r) && n(l[2]) == byte).unwrap_or_else(|| panic!("no range at byte {byte}"));
    let (at, len) = span(l[4]);
    &data[at..at + len]
}

fn words(bytes: &[u8]) -> Vec<u32> {
    let mut v: Vec<u32> = bytes.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    // a constant view is read by rows of 16 bytes
    v.resize(v.len().next_multiple_of(4), 0);
    v
}

/// The capture in `dir`. `in_heap`: a constant view the title had in its heap is placed in the
/// scene's heap view (`View::InHeap`), as the game's list names it; else in a view of its own.
pub fn load(dir: &Path, in_heap: bool) -> Captured {
    let text = std::fs::read_to_string(dir.join("pass.txt")).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    let data = std::fs::read(dir.join("data.bin")).unwrap();
    let lines: Vec<Vec<&str>> = text.lines().map(|l| l.split_whitespace().collect()).collect();
    let lines = &lines[..];
    let groups = of(lines, "groups").next().expect("groups");
    let slots: HashMap<u32, &Vec<&str>> = of(lines, "slot").map(|l| (n(l[1]), l)).collect();
    let resources: HashMap<u32, &Vec<&str>> = of(lines, "res").map(|l| (n(l[1]), l)).collect();

    let mut entries = Vec::new();
    let mut after = Vec::new();
    for l in of(lines, "entry") {
        let key = (n(l[1]) as u8, n(l[2]) * 32);
        let view = match l[3] {
            "direct" => {
                let (at, len) = span(l[4]);
                View::Raw(words(&data[at..at + len]))
            }
            "heap" => {
                let w = words(range(lines, &data, None, n(l[4])));
                if in_heap { View::InHeap(w) } else { View::Raw(w) }
            }
            "slot" => {
                let s = slots[&n(l[4])];
                let res = n(s[4]);
                match (s[2], s[3]) {
                    ("srv", "buf") => View::Raw(words(range(lines, &data, Some(res), n(s[5])))),
                    (kind, "tex") => {
                        let r = resources[&res];
                        let (volume, w, h, depth, mips, dxgi) = (r[3] == "4", n(r[4]), n(r[5]), n(r[6]), n(r[7]), n(r[8]));
                        let subs: Vec<&Vec<&str>> = of(lines, "sub").filter(|l| n(l[1]) == res).collect();
                        if kind == "uav" {
                            assert!(dxgi == 10 && subs.len() == 1, "{}: an output of format {dxgi}", dir.display());
                            let (at, len) = span(subs[0][9]);
                            let (to, _) = span(subs[0][10]);
                            assert_eq!(len, (w * h * 8) as usize, "the output's rows are packed");
                            after.push(words(&data[to..to + len]));
                            View::RwTex(Tex { fmt: Fmt::Rgba16F, w, h, layers: 1, array: false, mips: 1, words: vec![words(&data[at..at + len])] })
                        } else {
                            let subs = subs
                                .iter()
                                .map(|l| {
                                    let (at, len) = span(l[9]);
                                    RawSub { row_pitch: n(l[7]) as usize, rows: n(l[8]) as usize, bytes: data[at..at + len].to_vec() }
                                })
                                .collect();
                            View::Volume(RawTex { dxgi, volume, w, h, depth, mips, subs })
                        }
                    }
                    other => panic!("{}: a view not made here: {other:?}", dir.display()),
                }
            }
            other => panic!("{}: entry kind {other}", dir.display()),
        };
        entries.push((key, view));
    }
    Captured { scene: Scene { entries, groups: [n(groups[1]), n(groups[2]), n(groups[3])], root_constants: Vec::new() }, after }
}
