//! The local RT shadow replacements (CS_TraceShadowRays): how each lane of a tile
//! gets the tile's atlas entry, and how the 64-thread Full joins its two waves.
//! Text checks of `shaders/replace` (per-program files, outside the translator's key).
use std::path::Path;

fn read(name: &str) -> Option<String> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../shaders/replace");
    dir.is_dir().then(|| std::fs::read_to_string(dir.join(name)).unwrap())
}

/// The four 32-thread programs wrote a tile's atlas entry to a groupshared slot and
/// read it back with no barrier, so a lane could read another lane's entry or a stale
/// one. The entry now comes from the register of the lane that allocated the tile, and
/// is 0 (below 256: no atlas store) where that lane has left (larp-performance
/// d9f96a2, from Vodka #1614; the same lanes as funk-larp e22008b).
#[test]
fn tile_entries_come_from_the_allocating_lane_while_it_runs() {
    let Some(hlsli) = read("trace_shadow_rays.hlsli") else { return };
    assert!(hlsli.contains("uint shadow_rays_tile_entry(uint entry, uint leader)"));
    assert!(hlsli.contains("bool live = (WaveActiveBallot(true).x & (1u << leader)) != 0u;"));
    assert!(hlsli.contains("return live ? value : 0u;"));
    for (hash, leader, slot) in [
        ("002e93a6cc2aa355", "0u", "_79[512u]"),
        ("0e64f14fae060d04", "_261 << 3u", "_91[_19578]"),
        ("96ccb14ef981fd85", "_237 << 3u", "_92[_22651]"),
        ("dbdbf36298727135", "0u", "_77[512u]"),
    ] {
        let text = read(&format!("{hash}.compute.hlsl")).unwrap();
        let call = format!("shadow_rays_tile_entry(tile_entry, {leader})");
        assert!(text.contains(&call), "{hash}: {call}");
        assert!(text.contains("uint tile_entry = 0u;"), "{hash}: an entry for lanes that allocate nothing");
        assert!(!text.contains(slot), "{hash}: {slot} is still read");
        assert!(text.contains("[WaveSize(32)]"), "{hash}: the leaders are lanes of a 32-lane wave");
    }
}

/// The Full runs one tile as two 32-lane waves, each of which could see itself
/// uniform while the tile is not: their statistics are joined through groupshared
/// memory behind a barrier before the tile's decision (Vodka #2460, by d9f96a2).
#[test]
fn the_full_programs_two_waves_decide_a_tile_together() {
    let Some(full) = read("07c93bfb77fecebb.compute.hlsl") else { return };
    assert!(full.contains("groupshared ShadowTileStats shadowHalves[2];"));
    assert!(full.contains("ShadowTileStats tile = shadow_tile_stats("));
    assert!(full.contains("[WaveSize(32)]") && full.contains("[numthreads(64, 1, 1)]"));
    assert!(!full.contains("_79[1154u]"), "the wave offset no longer comes from a groupshared counter");
}
