//! Replacement programs read a ray query's committed triangle (its barycentrics, face,
//! instance, geometry, primitive) only behind a test that the query committed a triangle
//! hit. DXR leaves those getters undefined for any other status; a program that reads them
//! on a miss and selects the result away afterwards still leaves the driver free to return
//! anything, and the console's own walk keeps the committed triangle and instance at 0 on a
//! miss, which the guarded forms keep as their miss values.
//!
//! Ported from VODKA d6710c4 by skuzadev ("Guard triangle-only ray query reads across
//! replacement shaders", crediting Vados2343 for #3699 and LiquidChrist), GPL-3.0-or-later; the
//! guards in our copies are made from our own texts, which differ from VODKA's.
#![allow(clippy::too_many_lines)]

use std::collections::HashSet;
use std::path::Path;

/// A call of a committed triangle getter: `<query>.CommittedTriangle*` / `Instance*` /
/// `Geometry*` / `Primitive*` / `Object*` / `World*`; the status and t are read freely.
fn triangle_getter(code: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(at) = code[from..].find(".Committed") {
        let at = from + at;
        let rest = &code[at + ".Committed".len()..];
        if ["Triangle", "Instance", "Geometry", "Primitive", "Object", "World"].iter().any(|k| rest.starts_with(k)) {
            return Some(at);
        }
        from = at + 1;
    }
    None
}

/// The variables set to `<query>.CommittedStatus() == COMMITTED_TRIANGLE_HIT`.
fn hit_variables(lines: &[&str]) -> HashSet<String> {
    lines
        .iter()
        .filter_map(|l| {
            let l = l.trim().trim_start_matches("bool ");
            let (name, value) = l.split_once(" = ")?;
            let value = value.trim_end_matches(';').trim_matches(|c| c == '(' || c == ')');
            (value.ends_with(".CommittedStatus() == COMMITTED_TRIANGLE_HIT") && !name.contains(' '))
                .then(|| name.to_string())
        })
        .collect()
}

/// The line numbers (from 1) of triangle getters with no hit test in an enclosing `if` (the
/// test itself or a variable holding it). A `?:` is not taken as a guard: the guards are `if`s.
fn unguarded(text: &str) -> Vec<usize> {
    let lines: Vec<&str> = text.lines().collect();
    let hits = hit_variables(&lines);
    let guard = |header: &str| {
        let h = header.trim().trim_start_matches("[branch]").trim();
        let h = h.strip_prefix("else ").unwrap_or(h);
        h.strip_prefix("if (").and_then(|c| c.strip_suffix(')')).is_some_and(|c| {
            c.contains("COMMITTED_TRIANGLE_HIT") || hits.contains(c.trim())
        })
    };
    let mut open: Vec<String> = Vec::new();
    let mut previous = String::new();
    let mut bad = Vec::new();
    for (n, line) in lines.iter().enumerate() {
        let code = line.split("//").next().unwrap_or_default();
        if triangle_getter(code).is_some() && !open.iter().any(|h| guard(h)) {
            bad.push(n + 1);
        }
        for c in code.chars() {
            match c {
                '{' => open.push(previous.clone()),
                '}' => {
                    open.pop();
                }
                _ => {}
            }
        }
        let t = code.trim();
        if !t.is_empty() && t != "{" {
            previous = t.to_string();
        }
    }
    bad
}

#[test]
fn the_checker_finds_reads_outside_a_hit_test() {
    let miss_read = "\
if (_801)
{
    uint _821 = _770.CommittedStatus();
    float2 _826 = _770.CommittedTriangleBarycentrics();
    _835 = _821 == 1u;
}
_q = _hit ? _q1.CommittedInstanceIndex() : 0u;";
    assert_eq!(unguarded(miss_read), [4, 7]);
    let guarded = "\
if (_801)
{
    _835 = _770.CommittedStatus() == COMMITTED_TRIANGLE_HIT;
}
[branch]
if (_835)
{
    float2 _826 = _770.CommittedTriangleBarycentrics();
    // _770.CommittedPrimitiveIndex() in a comment
}
if (rq.CommittedStatus() == COMMITTED_TRIANGLE_HIT)
{
    rq1_id = rq.CommittedInstanceID();
}";
    assert_eq!(unguarded(guarded), Vec::<usize>::new());
    let select = "float _t = (rq.CommittedStatus() == COMMITTED_TRIANGLE_HIT) ? rq.CommittedObjectRayOrigin().x : 0.0f;";
    assert_eq!(unguarded(select), [1]);
}

#[test]
fn replacements_read_the_committed_triangle_only_on_a_hit() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    let mut found = 0;
    let mut bad = Vec::new();
    for entry in std::fs::read_dir(&dir).expect("shaders/replace") {
        let path = entry.expect("entry").path();
        if path.extension().is_none_or(|e| e != "hlsl") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("replacement text");
        if text.contains(".CommittedTriangle") {
            found += 1;
        }
        let lines = unguarded(&text);
        if !lines.is_empty() {
            bad.push(format!("{}: lines {:?}", path.file_name().unwrap().to_string_lossy(), lines));
        }
    }
    // 13 of these programs read a committed triangle unguarded before the guards went in.
    assert!(found >= 13, "only {found} replacements read a committed triangle");
    assert!(bad.is_empty(), "triangle getters read without a hit test:\n{}", bad.join("\n"));
}
