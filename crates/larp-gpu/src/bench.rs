//! The benchmark record (`LARP_BENCH_CSV=<file>`): one CSV row for every
//! title frame the host presents, written by a thread of its own.
//!
//! Ported from Darner by TrustNo1-Coder (GPL-3.0-or-later),
//! `crates/darner-gpu/src/bench.rs` at 37d76df6: its switch, its refusal to
//! overwrite a file (`File::create_new`), its writer thread that never blocks
//! the present thread, its row built in the frame meter (`crate::host`'s
//! `Meter`) and its Δ columns. Darner's record has about 120 columns, most of
//! them of sources larp does not have (its texture queue, pipeline library,
//! census, process memory sampler); this one keeps those larp measures.
//!
//! Why: the frame line is an average over five seconds, so a 300 ms hitch on a
//! three-minute route is a tenth of one average and nothing says which frame
//! it was or where on the route the camera was.
//!
//! Cost. With the switch unset the frame meter holds no [`Recorder`] and
//! nothing here runs. With it set the present thread reads a dozen relaxed
//! atomics per row and hands a plain `Copy` row to `SyncSender::try_send`;
//! formatting and writing happen on the `larp-bench` thread, which sleeps and
//! drains with `try_recv` (a receiver parked in `recv` would make every send
//! wake it: a syscall on the present thread). A full channel drops the row and
//! counts it (`rows_lost`).
//!
//! Deltas. A Δ column is the difference of the source's total between this
//! row and the end of the previous frame's meter work ([`Recorder::rebase`]).
//! The frame line swaps several sources to zero once a second; it does so
//! inside the meter, between this frame's row and its rebase, so each row's
//! difference is of counts that only grew. What lands between the row's
//! read and the swap (microseconds) is in neither row. A source that went back
//! anyway writes 0 ([`deltas`]).
//!
//! The columns, in order (Δ: since the previous row; gauge: at the row):
//!
//! | Column | Unit | Meaning |
//! |---|---|---|
//! | present | count | the title's Present number (`crate::queue`) |
//! | host_row | count | this file's row number, from 1 |
//! | elapsed_ms | ms | since the record started |
//! | frame_ms | ms | since the previous row: the interval of host presents of rendered frames (generated frames are not rows) |
//! | present_ms | ms | this row's host present: from its entry to after the swap chain's `Present` (copy, frame generation, Present) |
//! | prep_ms | ms, Δ | submissions preparing, threads added up |
//! | card_wait_ms | ms, Δ | submitting threads waiting for the card, threads added up (not the card's time) |
//! | present_wait_ms | ms, Δ | presents waiting for the limit of presents ahead |
//! | copies_ms, copies_mb | ms, MB, Δ | title memory copied while preparing |
//! | copyback_ms, copyback_mb | ms, MB, Δ | shader-written ranges compared and copied back |
//! | card_idle_ms | ms, Δ | the card had nothing of ours queued (the card clock; booked when the idle stretch ends, so maybe a row late); empty with the clock off |
//! | draws, dispatches | count, Δ | run on the host |
//! | dropped | count, Δ | draws and dispatches recorded but not run (no host pipeline) |
//! | pipe_queued | count, gauge | host pipelines queued and not made yet |
//! | hitch | 0/1/2 | frame_ms over 50 ms (1), over 100 ms (2) |
//! | vram_used_mb, vram_budget_mb | MB, gauge | the card's own memory in use and the budget, as the writer last read it (every 0.5 s) |
//! | rows_lost | count, Δ | rows dropped because the writer was behind |
//! | tag_seg | u32 | the bench route's part (`crate::route`), 0 none; empty when no route flies |
//! | tag_x, tag_y, tag_z | m | the route camera's position |
//! | tag_heading, tag_speed | degrees, m/s | the route camera's heading and speed |
//!
//! Not here, for want of a source in larp: the card's own time per frame
//! (`crate::cardzones` sums it per five seconds only), the title's time in
//! its Present calls, the texture queue's gauges, pipeline library loads,
//! process memory.

use std::io::Write;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError};
use std::time::{Duration, Instant};

/// The counters a row takes differences of, in [`Counters`] order: µs
/// preparing, µs waiting for the card, µs presents waited, copies µs and
/// bytes, copy-back µs and bytes, card idle µs, draws, dispatches, dropped.
pub(crate) const COUNTERS: usize = 11;
pub(crate) type Counters = [u64; COUNTERS];

const HEADER: &str = "present,host_row,elapsed_ms,frame_ms,present_ms,prep_ms,card_wait_ms,present_wait_ms,\
copies_ms,copies_mb,copyback_ms,copyback_mb,card_idle_ms,draws,dispatches,dropped,pipe_queued,hitch,\
vram_used_mb,vram_budget_mb,rows_lost,tag_seg,tag_x,tag_y,tag_z,tag_heading,tag_speed";

/// Rows the writer may be behind before rows are dropped.
const ROWS_QUEUED: usize = 4096;
/// How long the writer sleeps between drains.
const SLEEP: Duration = Duration::from_millis(50);
/// How often the writer reads the card's memory.
const VRAM_EVERY: Duration = Duration::from_millis(500);

/// One row as the present thread hands it over.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Row {
    present: u64,
    host_row: u64,
    elapsed_us: u64,
    frame_us: u64,
    present_us: u64,
    d: Counters,
    card_clock: bool,
    pipe_queued: u64,
    tags: [u32; 6],
}

/// The record's sink, set up once from the environment.
struct Sink {
    tx: SyncSender<Row>,
    started: Instant,
    lost: AtomicU64,
    /// Rows sent, and rows written and flushed.
    sent: AtomicU64,
    written: AtomicU64,
}

static SINK: OnceLock<Option<Sink>> = OnceLock::new();

fn sink() -> Option<&'static Sink> {
    SINK.get_or_init(|| {
        let path = std::env::var_os("LARP_BENCH_CSV").filter(|p| !p.is_empty())?;
        let file = match std::fs::File::create_new(&path) {
            Ok(file) => file,
            Err(e) => {
                tracing::warn!(path = %std::path::Path::new(&path).display(), %e, "bench record: not made (an existing file is never overwritten)");
                return None;
            }
        };
        let (tx, rx) = std::sync::mpsc::sync_channel(ROWS_QUEUED);
        let spawned = std::thread::Builder::new().name("larp-bench".into()).spawn(move || writer(rx, file));
        if let Err(e) = spawned {
            tracing::warn!(%e, "bench record: its thread did not start");
            return None;
        }
        tracing::info!(path = %std::path::Path::new(&path).display(), "bench record: one row per presented frame");
        Some(Sink {
            tx,
            started: Instant::now(),
            lost: AtomicU64::new(0),
            sent: AtomicU64::new(0),
            written: AtomicU64::new(0),
        })
    })
    .as_ref()
}

/// Waits up to `most` for the rows sent so far to be written and flushed
/// (the bench run's end, before the process leaves).
pub fn flush(most: Duration) {
    let Some(s) = SINK.get().and_then(Option::as_ref) else { return };
    let began = Instant::now();
    let want = s.sent.load(Ordering::Acquire);
    while s.written.load(Ordering::Acquire) < want && began.elapsed() < most {
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The frame meter's part of the record: the counters at the last rebase and
/// the last row's moment.
pub(crate) struct Recorder {
    sink: &'static Sink,
    base: Counters,
    last: Option<Instant>,
    rows: u64,
}

impl Recorder {
    /// `Some` when `LARP_BENCH_CSV` names a file that could be made.
    pub(crate) fn new() -> Option<Recorder> {
        let sink = sink()?;
        Some(Recorder { sink, base: crate::host::bench_counters().0, last: None, rows: 0 })
    }

    /// A row for title Present `present`, whose host present began at `entered`, now.
    pub(crate) fn row(&mut self, present: u64, entered: Instant, now: Instant) {
        let (counters, card_clock) = crate::host::bench_counters();
        let us = |d: Duration| d.as_micros().min(u128::from(u64::MAX)) as u64;
        self.rows += 1;
        let tags = std::array::from_fn(|i| crate::route::TAGS[i].load(Ordering::Relaxed));
        let row = Row {
            present,
            host_row: self.rows,
            elapsed_us: us(now.saturating_duration_since(self.sink.started)),
            frame_us: self.last.map_or(0, |l| us(now.saturating_duration_since(l))),
            present_us: us(now.saturating_duration_since(entered)),
            d: deltas(&counters, &self.base),
            card_clock,
            pipe_queued: crate::pipeline::making(),
            tags,
        };
        self.last = Some(now);
        if self.sink.tx.try_send(row).is_ok() {
            self.sink.sent.fetch_add(1, Ordering::Release);
        } else {
            self.sink.lost.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// After the frame meter's work (whose lines swap some counters to zero):
    /// the base of the next row's differences.
    pub(crate) fn rebase(&mut self) {
        self.base = crate::host::bench_counters().0;
    }
}

/// The differences of `now` against `base`; 0 for a source that went back.
fn deltas(now: &Counters, base: &Counters) -> Counters {
    std::array::from_fn(|i| now[i].saturating_sub(base[i]))
}

/// The row as CSV text (with its line end), `vram` as (used, budget) bytes.
fn text(row: &Row, lost: u64, vram: Option<(u64, u64)>) -> String {
    use std::fmt::Write as _;
    let ms = |us: u64| us as f64 / 1e3;
    let mb = |b: u64| b as f64 / 1e6;
    let d = &row.d;
    let hitch = match row.frame_us {
        us if us > 100_000 => 2,
        us if us > 50_000 => 1,
        _ => 0,
    };
    let mut s = String::with_capacity(256);
    let _ = write!(
        s,
        "{},{},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{:.1},{:.3},{:.1},",
        row.present,
        row.host_row,
        ms(row.elapsed_us),
        ms(row.frame_us),
        ms(row.present_us),
        ms(d[0]),
        ms(d[1]),
        ms(d[2]),
        ms(d[3]),
        mb(d[4]),
        ms(d[5]),
        mb(d[6]),
    );
    if row.card_clock {
        let _ = write!(s, "{:.3}", ms(d[7]));
    }
    let _ = write!(s, ",{},{},{},{},{},", d[8], d[9], d[10], row.pipe_queued, hitch);
    if let Some((used, budget)) = vram {
        let _ = write!(s, "{:.1},{:.1}", mb(used), mb(budget));
    } else {
        s.push(',');
    }
    let _ = write!(s, ",{lost},");
    if row.tags[0] != u32::MAX {
        let f = |i: usize| f32::from_bits(row.tags[i]);
        let _ = write!(s, "{},{},{},{},{},{}", row.tags[0], f(1), f(2), f(3), f(4), f(5));
    } else {
        s.push_str(",,,,,");
    }
    s.push('\n');
    s
}

/// The `larp-bench` thread: drains the rows, writes and flushes them.
fn writer(rx: Receiver<Row>, file: std::fs::File) {
    let mut out = std::io::BufWriter::with_capacity(1 << 20, file);
    let mut ok = writeln!(out, "{HEADER}").is_ok();
    let mut vram: Option<(u64, u64)> = None;
    let mut vram_at: Option<Instant> = None;
    let mut lost_seen = 0;
    loop {
        std::thread::sleep(SLEEP);
        if vram_at.is_none_or(|at| at.elapsed() >= VRAM_EVERY) {
            vram_at = Some(Instant::now());
            vram = crate::host::host_if_initialized()
                .and_then(|h| h.video_memory_groups())
                .map(|[own, _]| (own[1], own[0]));
        }
        let Some(sink) = SINK.get().and_then(Option::as_ref) else { continue };
        let mut wrote = 0u64;
        loop {
            match rx.try_recv() {
                Ok(row) => {
                    let lost = sink.lost.load(Ordering::Relaxed);
                    ok &= out.write_all(text(&row, lost - lost_seen, vram).as_bytes()).is_ok();
                    lost_seen = lost;
                    wrote += 1;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    let _ = out.flush();
                    return;
                }
            }
        }
        if wrote > 0 {
            ok &= out.flush().is_ok();
            sink.written.fetch_add(wrote, Ordering::Release);
            if !ok {
                tracing::warn!("bench record: a write failed; rows may be missing");
                ok = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deltas_take_what_grew_and_write_zero_for_what_went_back() {
        let base = [10, 20, 30, 0, 0, 0, 0, 0, 100, 5, 7];
        let now = [15, 20, 25, 1, 2, 3, 4, 5, 160, 5, 7];
        assert_eq!(deltas(&now, &base), [5, 0, 0, 1, 2, 3, 4, 5, 60, 0, 0]);
    }

    /// The frame line swaps a counter to zero between a row and its rebase:
    /// the next row counts only what came after, and nothing twice.
    #[test]
    fn a_swap_between_row_and_rebase_is_counted_once() {
        let mut total = 1_000u64; // the source as the meter sees it
        let base = [total; COUNTERS];
        total += 250; // frame 1's work
        let row1 = deltas(&[total; COUNTERS], &base);
        total = 0; // the frame line takes it
        let base = [total; COUNTERS]; // rebase after the meter
        total += 40; // frame 2's work
        let row2 = deltas(&[total; COUNTERS], &base);
        assert_eq!((row1[0], row2[0]), (250, 40));
    }

    #[test]
    fn a_row_reads_as_the_header_says() {
        let mut row = Row {
            present: 7,
            host_row: 3,
            elapsed_us: 1_500_000,
            frame_us: 120_000,
            present_us: 2_500,
            d: [8_000, 4_000, 0, 1_000, 2_000_000, 500, 1_000_000, 3_000, 900, 40, 2],
            card_clock: true,
            pipe_queued: 5,
            tags: [1, 2.5f32.to_bits(), (-3.0f32).to_bits(), 10.0f32.to_bits(), 90.0f32.to_bits(), 20.0f32.to_bits()],
        };
        let cols = HEADER.split(',').count();
        let line = text(&row, 0, Some((8_000_000_000, 14_000_000_000)));
        let cells: Vec<&str> = line.trim_end().split(',').collect();
        assert_eq!(cells.len(), cols, "{line}");
        let at = |name: &str| cells[HEADER.split(',').position(|h| h == name).unwrap()];
        assert_eq!((at("present"), at("frame_ms"), at("prep_ms"), at("copies_mb")), ("7", "120.000", "8.000", "2.0"));
        assert_eq!((at("card_idle_ms"), at("draws"), at("pipe_queued"), at("hitch")), ("3.000", "900", "5", "2"));
        assert_eq!((at("vram_used_mb"), at("vram_budget_mb"), at("rows_lost")), ("8000.0", "14000.0", "0"));
        assert_eq!((at("tag_seg"), at("tag_x"), at("tag_y"), at("tag_speed")), ("1", "2.5", "-3", "20"));
        // Unknown cells are empty, the column count stays.
        row.card_clock = false;
        row.tags[0] = u32::MAX;
        row.frame_us = 60_000;
        let line = text(&row, 4, None);
        let cells: Vec<&str> = line.trim_end_matches('\n').split(',').collect();
        assert_eq!(cells.len(), cols, "{line}");
        let at = |name: &str| cells[HEADER.split(',').position(|h| h == name).unwrap()];
        assert_eq!((at("card_idle_ms"), at("vram_used_mb"), at("tag_seg"), at("tag_speed")), ("", "", "", ""));
        assert_eq!((at("hitch"), at("rows_lost")), ("1", "4"));
    }
}
