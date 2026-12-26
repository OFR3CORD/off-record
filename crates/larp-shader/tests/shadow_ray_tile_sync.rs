//! The shared tile handoff of the checkerboard local-shadow tracer (559d9f0184e15fe3): the
//! lane that makes the tile's atlas entry stores it in group memory, and every lane reads it
//! back to place its pixel. The store must reach the readers: a group barrier stands between
//! them, at function scope, so that every thread of the group meets it. Without it an 8 x 8
//! atlas tile can be placed by a stale entry or dropped.
//!
//! From larpcity/larp 5c252054 (#313) by Sophia / TaylorIsBlue (GPL-3.0-or-later): its test of
//! this program. Its four sibling programs are covered here by `shadow_tile_entries.rs`.

const SYNC: &str = "GroupMemoryBarrierWithGroupSync();";

fn body(source: &str) -> String {
    let (_, main) = source.split_once("void comp_main()").expect("compute body");
    let (body, _) = main.split_once("[WaveSize(32)]").expect("entry point");
    body.lines().map(|line| line.split("//").next().unwrap_or("").trim()).collect()
}

fn depth(code: &str) -> usize {
    code.matches('{').count() - code.matches('}').count()
}

/// Whether `write` comes before a barrier at brace depth `level` and `read` only after it.
fn ordered(code: &str, write: &str, read: &str, level: usize) -> bool {
    let Some((before, after)) = code.split_once(SYNC) else {
        return false;
    };
    let Some((_, pending)) = before.split_once(write) else {
        return false;
    };
    depth(before) == level && !pending.contains(read) && after.contains(read)
}

#[test]
fn checkerboard_tracer_reads_its_tile_entry_after_a_barrier() {
    let code = body(include_str!("../../../shaders/replace/559d9f0184e15fe3.compute.hlsl"));
    assert!(ordered(&code, "_67[0u] = _5529;", "_67[0u]", 1));
}
