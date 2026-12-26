//! `LARP_WAVE_ROWS=1`: the two host waves of a console wave64 compute program numbered by
//! the group index, without the group barrier that numbers them now.
//!
//! A console program of 64-lane waves runs on a 32-lane host as two host waves a console
//! wave. Each host wave has to know which 32 console threads it is
//! (`lower.rs`, `wave_base`): today every thread zeroes a word of group memory, the group
//! meets (a barrier), each wave's first lane adds 32 to the word and the wave takes what
//! it found. That barrier is in every such translation, and a program with one exchange of
//! its own pays two for it (`5964b734`, `c89f7bd3`, `07f451a1`).
//!
//! Where a host wave holds 32 threads in a row of the group (threads `32k` to `32k + 31`,
//! in any order of lanes), the wave's base is the group index of any of its lanes rounded
//! down to 32: no word, no barrier, no atomic. The numbering is one of those the barrier
//! form can give (which wave finds which count there is the waves' own race), so the
//! program is the same.
//!
//! D3D12 does not promise that layout (NVIDIA's 8 x 8 groups do not have it), so:
//! - only programs whose group is one row, `[64, 1, 1]`, `[128, 1, 1]` or `[256, 1, 1]`
//!   ([`GROUPS`]), take the form;
//! - only on a card that was asked at start: the host runs [`PROBE_HLSL`] for each of
//!   those groups, hands what it stored to [`rows_hold`], and tells the translator with
//!   [`set_host_wave_rows`]. Not told, or told no: the barrier form, as before;
//! - only with the switch (`LARP_WAVE_ROWS=1`; off by default).
//!
//! What it rests on, beyond the probe: that the card lays out every compute group of that
//! shape with 32-lane waves as it laid out the probe's (the probe is a program of the same
//! shape, wave size and stage, with wave operations as a translation has; a driver could
//! still choose otherwise for another program, and nothing checks each one).
//!
//! The barrier that goes is also a fence: what a thread did before it, every thread sees
//! after it. So the form is taken only where nothing stands before it that another thread
//! could see or be seen by (`lower.rs` `wave_base`, [`super::bitcode::Module::shared_touch_in`]):
//! the entry block, which is all a thread has run by then, holds no store, no atomic, no
//! load of group memory, no read of a view the program can write and no call with an effect
//! when the numbering is made. A program that has one of those there keeps its barrier.
//!
//! The host's side is `larp-gpu`'s `waverows.rs`: the probe is compiled with the build
//! (`apps/larp/build.rs`, into `shader-replace/probe/`, [`probe_file`]), run once on the host
//! device when the switch is on, and the answer told here before the first translation. The
//! shader cache keys on it through the rules of the programs it changes
//! (`by_hash::rules_for`, [`keyed`]): the cache's own source does not name it. Offline
//! (`off-record translate`) `LARP_HOST_WAVE_ROWS=1` stands for the card's answer.

use std::sync::atomic::{AtomicU8, Ordering};

/// The groups, one row of threads each, that take the form: what the probe is run for.
pub const GROUPS: [u32; 3] = [64, 128, 256];

/// How many groups a probe dispatch should have at least: the layout of one group says
/// nothing of the next.
pub const PROBE_GROUPS: u32 = 64;

/// The probe: a compute program of `THREADS` x 1 x 1 threads (compile once per entry of
/// [`GROUPS`] with `-D THREADS=<n>`, `cs_6_6`), dispatched over `n` groups in x, with a
/// buffer of `2 * THREADS * n` dwords at `u0`. Each thread stores its lane, its wave's
/// lane count, and the lowest and highest group index of its wave.
pub const PROBE_HLSL: &str = include_str!("../../../../shaders/probe/wave_rows.compute.hlsl");

/// The probe's compiled file for a group of `threads`, in the `probe` folder of the
/// replacement shaders' folder (`apps/larp/build.rs` writes it, `larp-gpu` reads it).
pub fn probe_file(threads: u32) -> String {
    format!("wave-rows-{threads}.compute.dxil")
}

/// The folder of [`probe_file`] inside the replacement shaders' folder.
pub const PROBE_FOLDER: &str = "probe";

/// Whether what the probe stored (`words`, for `groups` groups of `threads` threads) shows
/// every host wave to be 32 threads in a row: 32 lanes, group indices `32k` to `32k + 31`,
/// each lane number once. `Err` says what was found instead.
pub fn rows_hold(threads: u32, groups: u32, words: &[u32]) -> Result<(), String> {
    if !GROUPS.contains(&threads) || groups == 0 {
        return Err(format!("no probe of {groups} groups of {threads} threads"));
    }
    if words.len() != (2 * threads * groups) as usize {
        return Err(format!("{} dwords for {groups} groups of {threads} threads", words.len()));
    }
    for group in 0..groups {
        // Per row of 32: the lanes seen.
        let mut lanes = vec![0u32; (threads / 32) as usize];
        for index in 0..threads {
            let at = (2 * (group * threads + index)) as usize;
            let (lane, count) = (words[at] & 0xFFFF, words[at] >> 16);
            let (lowest, highest) = (words[at + 1] & 0xFFFF, words[at + 1] >> 16);
            let row = index & !31;
            if count != 32 {
                return Err(format!("group {group}, thread {index}: a wave of {count} lanes"));
            }
            if lowest != row || highest != row + 31 {
                return Err(format!("group {group}, thread {index}: its wave holds threads {lowest} to {highest}, not {row} to {}", row + 31));
            }
            if lane >= 32 || lanes[(row / 32) as usize] >> lane & 1 != 0 {
                return Err(format!("group {group}, thread {index}: lane {lane} twice in its wave, or no lane of 32"));
            }
            lanes[(row / 32) as usize] |= 1 << lane;
        }
        // (32 threads, each a lane below 32, none twice: all 32.)
    }
    Ok(())
}

/// What the host found: 0 not told (taken as no), 1 rows, 2 not.
static HOST_WAVE_ROWS: AtomicU8 = AtomicU8::new(0);

/// Tells the translator whether the card's one-row compute groups hold a host wave of 32
/// in 32 threads in a row: `true` only when [`rows_hold`] was `Ok` for every entry of
/// [`GROUPS`]. Before the first translation and before the shader cache's identity is
/// taken, which must key on it.
pub fn set_host_wave_rows(rows: bool) {
    tell(&HOST_WAVE_ROWS, rows);
}

/// Whether the host said its one-row groups are rows of waves ([`set_host_wave_rows`]; no
/// where it was not told).
pub fn host_wave_rows() -> bool {
    told(&HOST_WAVE_ROWS)
}

fn tell(cell: &AtomicU8, rows: bool) {
    cell.store(if rows { 1 } else { 2 }, Ordering::Relaxed);
}

fn told(cell: &AtomicU8) -> bool {
    cell.load(Ordering::Relaxed) == 1
}

#[cfg(test)]
thread_local! {
    /// Tests: [`usable`]'s switch and host answer as asked on this thread.
    pub(crate) static TEST_WAVE_ROWS: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether the switch is on and the host found rows: what every program of [`GROUPS`] is
/// then translated by, and keyed on.
fn on() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_WAVE_ROWS.get() {
        return on;
    }
    asked() && host_wave_rows()
}

/// `LARP_WAVE_ROWS=1`: whether the form was asked for. The host runs the probe only then.
pub fn asked() -> bool {
    static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| std::env::var("LARP_WAVE_ROWS").is_ok_and(|v| v.trim() == "1"))
}

/// Whether a program of `threads` in host waves of 32 numbers its waves by the group
/// index: the switch is on, the host found rows, and the group is one of [`GROUPS`]. (And
/// nothing another thread could see stands before the numbering: `lower.rs` `wave_base`.)
pub(crate) fn usable(threads: Option<[u32; 3]>) -> bool {
    let Some([x, 1, 1]) = threads else { return false };
    GROUPS.contains(&x) && on()
}

/// Whether the translation of `program` on this host may take the form, so that its entry
/// in the shader cache is keyed on the host's answer (`by_hash::rules_for`): a console
/// wave64 compute program in host waves of 32 whose group is one of [`GROUPS`], with the
/// switch on and rows found. Every other program's key, and every key where the form is
/// off or the card said no, is what it was.
pub(crate) fn keyed(program: &crate::native::NativeProgram, host_wave32: bool) -> bool {
    let crate::native::StageIo::Cs(cs) = program.io else { return false };
    host_wave32 && program.wave64 && usable(Some(cs.threads))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the probe stores where the wave of thread `index` in a group is `wave(index)`:
    /// (lane, lane count, lowest, highest).
    fn stored(threads: u32, groups: u32, wave: &dyn Fn(u32, u32) -> (u32, u32, u32, u32)) -> Vec<u32> {
        let mut words = Vec::new();
        for group in 0..groups {
            for index in 0..threads {
                let (lane, count, lowest, highest) = wave(group, index);
                words.extend([lane | count << 16, lowest | highest << 16]);
            }
        }
        words
    }

    /// Rows: thread `i` is lane `i % 32` of the wave of threads `i - i % 32` on.
    fn rows(_: u32, i: u32) -> (u32, u32, u32, u32) {
        (i % 32, 32, i & !31, (i & !31) + 31)
    }

    #[test]
    fn rows_of_32_hold_for_every_group_shape_and_any_order_of_lanes() {
        for threads in GROUPS {
            assert_eq!(rows_hold(threads, PROBE_GROUPS, &stored(threads, PROBE_GROUPS, &rows)), Ok(()));
            // lanes in another order inside the row: still a row
            let turned = |_: u32, i: u32| (31 - i % 32, 32, i & !31, (i & !31) + 31);
            assert_eq!(rows_hold(threads, 3, &stored(threads, 3, &turned)), Ok(()));
        }
    }

    /// The control: every layout that is not rows of 32 must be refused.
    #[test]
    fn a_wrong_layout_is_caught() {
        let refused = |what: &str, threads: u32, wave: &dyn Fn(u32, u32) -> (u32, u32, u32, u32)| {
            let answer = rows_hold(threads, 4, &stored(threads, 4, wave));
            assert!(answer.is_err(), "{what} was taken for rows");
        };
        // An 8 x 8 kind of split: one wave takes the even threads, the other the odd.
        refused("waves of every other thread", 64, &|_, i| (i / 2, 32, i % 2, 62 + i % 2));
        // One wave of 64 lanes.
        refused("a wave of 64", 64, &|_, i| (i, 64, 0, 63));
        // Rows, but not on a multiple of 32 (a wave from thread 16 on, the group's ends in another).
        refused("rows that start at 16", 128, &|_, i| {
            let first = if i < 16 { 0 } else { (i - 16) / 32 * 32 + 16 };
            (i.wrapping_sub(first) % 32, 32, first, first + 31)
        });
        // Rows, with one lane number given twice.
        refused("a lane twice", 64, &|_, i| (if i == 5 { 4 } else { i % 32 }, 32, i & !31, (i & !31) + 31));
        // Rows in every group but the last.
        refused("one group laid out otherwise", 256, &|g, i| if g == 3 { (i / 2 % 32, 32, i % 2, 254 + i % 2) } else { rows(g, i) });
        // Waves of 16.
        refused("waves of 16", 64, &|_, i| (i % 16, 16, i & !15, (i & !15) + 15));
        // A buffer of another size, a group shape that never takes the form.
        assert!(rows_hold(64, 4, &stored(64, 3, &rows)).is_err());
        assert!(rows_hold(96, 1, &stored(96, 1, &rows)).is_err());
    }

    #[test]
    fn only_one_row_groups_with_the_switch_and_the_hosts_answer_take_the_form() {
        // Not told by a host, no switch: never.
        assert!(!host_wave_rows());
        assert!(!usable(Some([64, 1, 1])));
        TEST_WAVE_ROWS.set(Some(true));
        assert!(usable(Some([64, 1, 1])) && usable(Some([128, 1, 1])) && usable(Some([256, 1, 1])));
        assert!(!usable(Some([8, 8, 1])), "an 8 x 8 group is no row");
        assert!(!usable(Some([32, 1, 1])) && !usable(Some([96, 1, 1])) && !usable(Some([64, 2, 1])) && !usable(None));
        TEST_WAVE_ROWS.set(None);
    }

    #[test]
    fn the_probe_is_for_a_wave_of_32_in_a_one_row_group() {
        assert!(PROBE_HLSL.contains("[WaveSize(32)]") && PROBE_HLSL.contains("[numthreads(THREADS, 1, 1)]"));
        // What `rows_hold` reads is what the probe stores: two dwords a thread, in this order.
        assert!(PROBE_HLSL.contains("words[at] = lane | count << 16;"));
        assert!(PROBE_HLSL.contains("words[at + 1] = lowest | highest << 16;"));
        assert!(PROBE_HLSL.contains("uint at = 2 * (group.x * THREADS + index);"));
    }

    /// One compiled probe a group size, each under a name of its own.
    #[test]
    fn each_group_size_has_a_probe_file_of_its_own() {
        let names: Vec<String> = GROUPS.iter().map(|&t| probe_file(t)).collect();
        assert_eq!(names, ["wave-rows-64.compute.dxil", "wave-rows-128.compute.dxil", "wave-rows-256.compute.dxil"]);
    }

    fn cs(wave64: bool, threads: [u32; 3]) -> crate::native::NativeProgram {
        crate::native::NativeProgram {
            stage: crate::native::HwStage::Cs,
            wave64,
            vgprs: 0,
            layout: Vec::new(),
            used: Vec::new(),
            io: crate::native::StageIo::Cs(crate::native::ComputeIo { rsrc2: 0, threads }),
            code: 0xBF81_0000u32.to_le_bytes().to_vec(),
        }
    }

    /// The key takes the answer only for the programs the form can change, only where the
    /// switch and the card say yes.
    #[test]
    fn only_the_programs_the_form_can_change_are_keyed_on_the_answer() {
        TEST_WAVE_ROWS.set(Some(true));
        for threads in GROUPS {
            assert!(keyed(&cs(true, [threads, 1, 1]), true), "{threads}");
            assert!(!keyed(&cs(true, [threads, 1, 1]), false), "{threads} on a host of 64-lane waves");
            assert!(!keyed(&cs(false, [threads, 1, 1]), true), "{threads}, a console wave32 program");
        }
        assert!(!keyed(&cs(true, [8, 8, 1]), true));
        let mut pixel = cs(true, [64, 1, 1]);
        pixel.stage = crate::native::HwStage::Ps;
        pixel.io = crate::native::StageIo::None;
        assert!(!keyed(&pixel, true));
        // The control: the same programs with the form off (no switch, or the card said no).
        TEST_WAVE_ROWS.set(Some(false));
        for threads in GROUPS {
            assert!(!keyed(&cs(true, [threads, 1, 1]), true), "{threads} keyed with the form off");
        }
        TEST_WAVE_ROWS.set(None);
    }

    /// Told no, or told nothing: no. Only a yes is a yes. (On a cell of its own: the host's
    /// answer is the process's, and other tests read it.)
    #[test]
    fn only_a_yes_from_the_host_is_rows() {
        let cell = AtomicU8::new(0);
        assert!(!told(&cell), "not told is no");
        tell(&cell, false);
        assert!(!told(&cell));
        tell(&cell, true);
        assert!(told(&cell));
        tell(&cell, false);
        assert!(!told(&cell), "a later no takes the yes back");
    }
}
