//! One tracing setup for every binary.
//!
//! Filter with `LARP_LOG` (falls back to `RUST_LOG`), e.g.
//! `LARP_LOG=larp_loader=trace,info`. A plain release build logs info
//! and above whatever the filter asks for; a build with the `diagnostics`
//! feature can log every level and by default logs the layer's own debug
//! lines too.
//!
//! # Levels
//!
//! - `error`: something failed and has consequences the layer cannot
//!   cover (the device is removed, a call with no fallback fails).
//! - `warn`: something went wrong or is not supported and the layer fell
//!   back in a way that may show (a feature refused, a file missing, a view
//!   left null). Once per kind, with a count if it repeats; never for an
//!   expected event.
//! - `info`, what a release build shows: what is running (build, console,
//!   title, device, the settings and switches in effect, the upscaler),
//!   milestones (the world is running, the title exited), and the periodic
//!   frame line with the presents' timing. A few dozen lines at the start,
//!   then a few lines each report.
//! - `debug`, what a diagnostics build shows: the periodic reports of
//!   counters, once-per-kind notes, the debugging switches' states, and
//!   events that come at most a few hundred times a run.
//! - `trace`: one line per object, call or frame beyond that; shown only
//!   when `LARP_LOG` asks for it.
//!
//! # Form
//!
//! - A message starts with its subject and a colon (`copy queue: ...`,
//!   `pipelines: ...`): the thing it is about, in plain words, not the
//!   module, which the target already names.
//! - Then what happened, in plain words. A report says what it counts and
//!   over what (`per frame`, `since the last line`).
//! - Every number has a label and a unit (`sent 12.3 MB/frame`,
//!   `waited 0.4 ms`); identifiers are fields (`hash=...`).
//! - No history and no commentary: no "as before", run names, or why the
//!   code is as it is. That is for comments.
//! - A count that shows a wrong premise when it is not 0 says `expected 0`.
//! - A long report continues on lines indented two spaces; no line much
//!   past 200 characters.

use std::io::{self, BufWriter, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// The most verbose level this build can log.
const CAP: LevelFilter = if cfg!(feature = "diagnostics") {
    LevelFilter::TRACE
} else {
    LevelFilter::INFO
};

/// The filter without `LARP_LOG`: info, and in a diagnostics build the
/// debug lines of the layer's own crates (every target starting `larp`).
const DEFAULT: &str = if cfg!(feature = "diagnostics") {
    "info,larp=debug"
} else {
    "info"
};

/// Sets up the subscriber. Its lines are written to stderr by a thread of
/// their own (`larp-log`), so a thread that logs never waits for stderr (a
/// pipe the launcher reads, or a file) on the frame's path: a line is
/// formatted on its thread and queued, at most [`QUEUE_CAP`] of them; past
/// that a line is dropped and the count said once the writer catches up.
/// An error is never dropped: it waits until it and every line before it
/// are written (at most [`ERROR_TIMEOUT`], then it is written on its own
/// thread). `LARP_SYNC_LOG=1` writes every line on its own thread, as
/// before. From VODKA 3f1f5ef (skuza-oss, "non-blocking async logger").
pub fn init() {
    let filter = std::env::var("LARP_LOG")
        .or_else(|_| std::env::var("RUST_LOG"))
        .ok()
        .and_then(|v| EnvFilter::try_new(v).ok())
        .unwrap_or_else(|| EnvFilter::new(DEFAULT));
    let writer = AsyncMakeWriter::new();
    let queue = writer.queue.clone();
    if with_writer(filter, writer).try_init().is_ok()
        && let Some(queue) = queue
    {
        let _ = ACTIVE.set(queue);
    }
}

const QUEUE_CAP: usize = 1024;
const BATCH_SIZE: usize = 64;
const FLUSH_TIMEOUT: Duration = Duration::from_millis(500);
const ERROR_TIMEOUT: Duration = Duration::from_millis(250);

static ACTIVE: OnceLock<Arc<Queue>> = OnceLock::new();

/// Waits until the lines logged before this call are written, at most
/// [`FLUSH_TIMEOUT`]: before the process ends on purpose. A stalled pipe
/// does not keep it from ending. Not for a fault handler (it allocates and
/// takes locks): [`wait_drained_lockfree`].
pub fn flush() {
    if let Some(queue) = ACTIVE.get()
        && queue.submitted.load(Ordering::Relaxed) & DIRECT_MODE == 0
    {
        queue.flush(FLUSH_TIMEOUT);
    }
}

/// Stops queueing and gives the writer one [`FLUSH_TIMEOUT`] to write what
/// is queued: the process is ending. The calling thread then writes its
/// own lines to stderr directly if the writer drained; other threads'
/// lines are dropped (they may be ended holding stderr's lock). A second
/// call (the exit watchdog's) does not wait again.
pub fn shutdown() {
    if let Some(queue) = ACTIVE.get() {
        queue.shutdown(FLUSH_TIMEOUT);
    }
}

/// For a native crash handler: waits up to `max_ms` (at most 150) for the
/// lines queued so far to be written, with no allocation, lock or send (the
/// faulting thread may have been in any of them).
pub fn wait_drained_lockfree(max_ms: u64) {
    if let Some(queue) = ACTIVE.get() {
        queue.wait_drained(Duration::from_millis(max_ms.min(150)));
    }
}

/// The writer thread's id, for an exit that ends the other threads: kept
/// alive so a write it is in finishes (ending it could leave stderr's lock
/// taken).
#[cfg(windows)]
pub fn worker_thread_id() -> Option<u32> {
    use std::os::windows::io::{AsRawHandle, RawHandle};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetThreadId(thread: RawHandle) -> u32;
    }
    let worker = ACTIVE.get()?.worker.0.as_ref()?;
    // SAFETY: the queue, which lives for the process, owns the live handle.
    Some(unsafe { GetThreadId(worker.as_raw_handle()) })
}

enum LogMsg {
    Line(Vec<u8>),
    /// An error; its thread takes it back if it is not written in time.
    Error(Arc<Mutex<Option<Vec<u8>>>>),
    Flush(SyncSender<()>),
}

/// In [`Queue::submitted`]: queueing has stopped ([`shutdown`]). Set in
/// the same operation that reads the count, so no line slips in between.
const DIRECT_MODE: u64 = 1 << 63;

thread_local! {
    /// This thread shut the queue down after it drained: it writes its
    /// lines to stderr itself.
    static DIRECT_STDERR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

struct Queue {
    // Fields drop in order: the channel closes before its reader is joined.
    tx: SyncSender<LogMsg>,
    dropped: Arc<AtomicU64>,
    /// Lines queued (counted before they are sent) and [`DIRECT_MODE`].
    submitted: AtomicU64,
    /// Lines written.
    written: Arc<AtomicU64>,
    worker: ShutdownGuard,
}

struct ShutdownGuard(Option<JoinHandle<()>>);

impl Drop for ShutdownGuard {
    fn drop(&mut self) {
        if let Some(worker) = self.0.take() {
            let _ = worker.join();
        }
    }
}

impl Queue {
    fn start(stderr: impl Write + Send + 'static) -> io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel(QUEUE_CAP);
        let dropped = Arc::new(AtomicU64::new(0));
        let count = dropped.clone();
        let written = Arc::new(AtomicU64::new(0));
        let completed = written.clone();
        let worker = thread::Builder::new()
            .name("larp-log".into())
            .spawn(move || drain(rx, &count, &completed, stderr))?;
        Ok(Self {
            tx,
            dropped,
            submitted: AtomicU64::new(0),
            written,
            worker: ShutdownGuard(Some(worker)),
        })
    }

    /// Counts a line about to be queued: false once queueing has stopped.
    fn reserve(&self) -> bool {
        self.submitted
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| (n & DIRECT_MODE == 0).then_some(n + 1))
            .is_ok()
    }

    fn enqueue_line(&self, buf: Vec<u8>) {
        if self.tx.try_send(LogMsg::Line(buf)).is_err() {
            self.submitted.fetch_sub(1, Ordering::Relaxed);
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Waits until the lines counted so far are written: whether they were
    /// within `timeout`. No allocation and no lock.
    fn wait_drained(&self, timeout: Duration) -> bool {
        let mut target = self.submitted.load(Ordering::Relaxed) & !DIRECT_MODE;
        let start = Instant::now();
        while self.written.load(Ordering::Relaxed) < target {
            if start.elapsed() >= timeout {
                return false;
            }
            thread::yield_now();
            // A dropped or reclaimed line lowers the count; later lines do
            // not raise the target.
            target = target.min(self.submitted.load(Ordering::Relaxed) & !DIRECT_MODE);
        }
        true
    }

    fn shutdown(&self, timeout: Duration) {
        if self.submitted.fetch_or(DIRECT_MODE, Ordering::Relaxed) & DIRECT_MODE == 0 {
            DIRECT_STDERR.set(self.wait_drained(timeout));
        }
    }

    /// Waits until the writer has written everything queued before this
    /// call, `timeout` at most (waiting for a place in the queue included).
    fn flush(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let (ack, done) = mpsc::sync_channel(1);
        let mut msg = LogMsg::Flush(ack);
        loop {
            match self.tx.try_send(msg) {
                Ok(()) => return done.recv_timeout(deadline.saturating_duration_since(Instant::now())).is_ok(),
                Err(TrySendError::Full(again)) if Instant::now() < deadline => {
                    msg = again;
                    thread::sleep(Duration::from_millis(1));
                }
                Err(_) => return false,
            }
        }
    }
}

struct AsyncMakeWriter {
    /// None with `LARP_SYNC_LOG=1`, or when the writer thread did not start.
    queue: Option<Arc<Queue>>,
}

impl AsyncMakeWriter {
    fn new() -> Self {
        let queue = if crate::switch::on("LARP_SYNC_LOG") {
            None
        } else {
            match Queue::start(io::stderr()) {
                Ok(queue) => Some(Arc::new(queue)),
                Err(error) => {
                    eprintln!("logging: the writer thread did not start ({error}); lines are written as they come");
                    None
                }
            }
        };
        Self { queue }
    }

    fn direct(buf: &[u8]) {
        let _ = io::stderr().write_all(buf);
    }

    fn submit(&self, buf: Vec<u8>, urgent: bool) {
        let Some(queue) = &self.queue else {
            return Self::direct(&buf);
        };
        if !queue.reserve() {
            if DIRECT_STDERR.get() {
                Self::direct(&buf);
            }
            return;
        }
        if !urgent {
            queue.enqueue_line(buf);
            return;
        }
        let pending = Arc::new(Mutex::new(Some(buf)));
        let queued = queue.tx.try_send(LogMsg::Error(pending.clone())).is_ok();
        if !queued || !queue.flush(ERROR_TIMEOUT) {
            let buf = pending.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(buf) = buf {
                // Not written yet (the writer skips it now): written here,
                // and only then uncounted.
                Self::direct(&buf);
                queue.submitted.fetch_sub(1, Ordering::Relaxed);
            }
        }
    }
}

impl<'a> MakeWriter<'a> for AsyncMakeWriter {
    type Writer = LineWriter<'a>;

    fn make_writer(&'a self) -> Self::Writer {
        LineWriter { output: self, buf: Vec::with_capacity(256), urgent: false }
    }

    fn make_writer_for(&'a self, meta: &tracing::Metadata<'_>) -> Self::Writer {
        let mut writer = self.make_writer();
        writer.urgent = *meta.level() == tracing::Level::ERROR;
        writer
    }
}

/// One event's text, queued whole when the event is formatted.
struct LineWriter<'a> {
    output: &'a AsyncMakeWriter,
    buf: Vec<u8>,
    urgent: bool,
}

impl Write for LineWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.buf.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for LineWriter<'_> {
    fn drop(&mut self) {
        if !self.buf.is_empty() {
            self.output.submit(std::mem::take(&mut self.buf), self.urgent);
        }
    }
}

/// The writer thread: writes what comes in batches, flushing stderr after
/// each, until the channel closes.
fn drain(rx: Receiver<LogMsg>, dropped: &AtomicU64, written: &AtomicU64, stderr: impl Write) {
    let mut stderr = BufWriter::new(stderr);
    loop {
        let first = rx.recv().ok();
        let closed = first.is_none();
        let mut ack = None;
        let mut events = 0;
        for msg in first.into_iter().chain(rx.try_iter()).take(BATCH_SIZE) {
            match msg {
                LogMsg::Line(buf) => {
                    events += 1;
                    let _ = stderr.write_all(&buf);
                }
                LogMsg::Error(pending) => {
                    let Some(buf) = pending.lock().unwrap_or_else(|e| e.into_inner()).take() else {
                        continue;
                    };
                    events += 1;
                    let _ = stderr.write_all(&buf);
                    break;
                }
                LogMsg::Flush(done) => {
                    ack = Some(done);
                    break;
                }
            }
        }
        let count = dropped.swap(0, Ordering::Relaxed);
        if count != 0 {
            let _ = writeln!(stderr, "[logging: dropped {count} lines while the output was slow]");
        }
        let _ = stderr.flush();
        written.fetch_add(events, Ordering::Relaxed);
        if let Some(done) = ack {
            let _ = done.send(());
        }
        if closed {
            return;
        }
    }
}

fn with_writer(filter: EnvFilter, writer: AsyncMakeWriter) -> impl tracing::Subscriber + Send + Sync {
    tracing_subscriber::registry()
        .with(CAP)
        .with(filter)
        .with(tracing_subscriber::fmt::layer().with_target(true).with_writer(writer))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Output that hands what it gets to the test, and can stall its first
    /// write until the test lets it go.
    #[derive(Clone)]
    struct Out {
        bytes: Arc<Mutex<Vec<u8>>>,
        gate: Arc<Mutex<Option<Arc<std::sync::Barrier>>>>,
    }

    impl Out {
        fn new(stalled: bool) -> (Self, Option<Arc<std::sync::Barrier>>) {
            let gate = stalled.then(|| Arc::new(std::sync::Barrier::new(2)));
            (Self { bytes: Arc::default(), gate: Arc::new(Mutex::new(gate.clone())) }, gate)
        }

        fn text(&self) -> String {
            String::from_utf8_lossy(&self.bytes.lock().unwrap()).into_owned()
        }
    }

    impl Write for Out {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let gate = self.gate.lock().unwrap().take();
            if let Some(gate) = gate {
                gate.wait();
                gate.wait();
            }
            self.bytes.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// A queue whose writer is stalled in its first write ("stall") until
    /// the test passes the returned barrier.
    fn stalled() -> (Arc<Queue>, Out, Arc<std::sync::Barrier>) {
        let (out, gate) = Out::new(true);
        let gate = gate.unwrap();
        let queue = Arc::new(Queue::start(out.clone()).unwrap());
        assert!(queue.reserve());
        queue.enqueue_line(b"stall\n".to_vec());
        gate.wait();
        (queue, out, gate)
    }

    #[test]
    fn a_full_queue_drops_lines_without_waiting_and_says_how_many() {
        let (queue, out, gate) = stalled();
        let writer = AsyncMakeWriter { queue: Some(queue.clone()) };
        let start = Instant::now();
        for _ in 0..QUEUE_CAP + 50 {
            writer.make_writer().write_all(b"info\n").unwrap();
        }
        let took = start.elapsed();
        assert_eq!(queue.dropped.load(Ordering::Relaxed), 50);
        gate.wait();
        assert!(took < Duration::from_millis(500), "{took:?}");
        assert!(queue.flush(FLUSH_TIMEOUT));
        let text = out.text();
        assert_eq!(text.matches("info\n").count(), QUEUE_CAP);
        assert_eq!(text.matches("[logging: dropped 50 lines while the output was slow]\n").count(), 1);
        assert!(queue.wait_drained(Duration::ZERO));
    }

    #[test]
    fn an_error_waits_for_the_lines_before_it_and_is_never_dropped() {
        let (out, _) = Out::new(false);
        let queue = Arc::new(Queue::start(out.clone()).unwrap());
        let writer = AsyncMakeWriter { queue: Some(queue.clone()) };
        let sub = with_writer(EnvFilter::new("info"), writer);
        tracing::subscriber::with_default(sub, || {
            for i in 0..100 {
                tracing::info!("line {i}");
            }
            tracing::error!("the failure");
            // Written, with every line before it, when the call returns.
            let text = out.text();
            assert_eq!(text.matches("line ").count(), 100);
            assert!(text.contains("the failure"));
        });
    }

    #[test]
    fn an_error_the_writer_cannot_take_in_time_is_written_once_by_its_thread() {
        let (queue, out, gate) = stalled();
        let writer = AsyncMakeWriter { queue: Some(queue.clone()) };
        let start = Instant::now();
        writer.submit(b"pending error\n".to_vec(), true);
        assert!(start.elapsed() >= ERROR_TIMEOUT);
        gate.wait();
        assert!(queue.flush(FLUSH_TIMEOUT));
        assert!(queue.wait_drained(Duration::ZERO));
        // Written to the real stderr by its thread; the writer skipped it.
        assert!(!out.text().contains("pending error"));
    }

    #[test]
    fn shutdown_stops_queueing_and_waits_for_what_was_queued() {
        let (out, _) = Out::new(false);
        let queue = Queue::start(out.clone()).unwrap();
        assert!(queue.reserve());
        queue.enqueue_line(b"before\n".to_vec());
        queue.shutdown(FLUSH_TIMEOUT);
        assert!(DIRECT_STDERR.get());
        assert!(out.text().contains("before\n"));
        assert!(!queue.reserve());
        // A second shutdown does not wait again.
        queue.shutdown(FLUSH_TIMEOUT);
        DIRECT_STDERR.set(false);
    }

    #[test]
    fn a_stalled_shutdown_is_bounded_and_drops_later_lines_of_other_threads() {
        let (queue, out, gate) = stalled();
        let writer = AsyncMakeWriter { queue: Some(queue.clone()) };
        let done = std::thread::scope(|s| {
            s.spawn(|| {
                let start = Instant::now();
                queue.shutdown(Duration::from_millis(20));
                assert!(!DIRECT_STDERR.get());
                writer.submit(b"after shutdown\n".to_vec(), false);
                start.elapsed()
            })
            .join()
            .unwrap()
        });
        assert!(done < Duration::from_secs(2));
        gate.wait();
        assert!(queue.wait_drained(FLUSH_TIMEOUT));
        assert_eq!(out.text(), "stall\n");
        assert_eq!(queue.submitted.load(Ordering::Relaxed), DIRECT_MODE | 1);
    }
}
