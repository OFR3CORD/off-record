//! Our own heap blocks counted in every build but diagnostics ones (which
//! count them in `crate::copystat`): bytes and blocks alive now, by size.
//!
//! The process heap grows through a long run (some 100 MB a minute of
//! play, 4.4 GB after half an hour) and the memory map does not say whose
//! its blocks are: ours (Rust's allocations go to the process heap) or the
//! runtime's and the driver's, which allocate there too. The memory line
//! ([`crate::hostmem`]) says how much of it is ours.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Bytes then blocks alive, by class: under 4 KiB, under 64 KiB, under
/// 1 MiB, larger.
static OWN: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

fn class(size: usize) -> usize {
    match size {
        0..0x1000 => 0,
        0x1000..0x1_0000 => 1,
        0x1_0000..0x10_0000 => 2,
        _ => 3,
    }
}

fn count(size: usize, made: bool) {
    let c = class(size);
    if made {
        OWN[c].fetch_add(size as u64, Relaxed);
        OWN[4 + c].fetch_add(1, Relaxed);
    } else {
        OWN[c].fetch_sub(size as u64, Relaxed);
        OWN[4 + c].fetch_sub(1, Relaxed);
    }
}

/// The binary's allocator (mimalloc, upstream #2100) with every block
/// counted in [`OWN`]: release builds wrap it in this the way diagnostics
/// builds wrap it in `copystat`'s `Counting`. A library never declares the
/// global allocator itself; `apps/larp` does.
pub struct HeapCount<A>(pub A);

// SAFETY: every call goes to the wrapped allocator unchanged; only
// counters are kept beside it.
unsafe impl<A: std::alloc::GlobalAlloc> std::alloc::GlobalAlloc for HeapCount<A> {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        // SAFETY: the caller's contract, passed on.
        let at = unsafe { self.0.alloc(layout) };
        if !at.is_null() {
            count(layout.size(), true);
            sites::made(at, layout.size());
        }
        at
    }

    unsafe fn alloc_zeroed(&self, layout: std::alloc::Layout) -> *mut u8 {
        // SAFETY: the caller's contract, passed on.
        let at = unsafe { self.0.alloc_zeroed(layout) };
        if !at.is_null() {
            count(layout.size(), true);
            sites::made(at, layout.size());
        }
        at
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: std::alloc::Layout) {
        count(layout.size(), false);
        sites::freed(at, layout.size());
        // SAFETY: the caller's contract, passed on.
        unsafe { self.0.dealloc(at, layout) };
    }

    unsafe fn realloc(&self, at: *mut u8, layout: std::alloc::Layout, size: usize) -> *mut u8 {
        // SAFETY: the caller's contract, passed on.
        let moved = unsafe { self.0.realloc(at, layout, size) };
        if !moved.is_null() {
            count(layout.size(), false);
            count(size, true);
            sites::freed(at, layout.size());
            sites::made(moved, size);
        }
        moved
    }
}

/// The line's text: our blocks alive by class. Only counters are read:
/// the process heap's own summary (`HeapSummary`) walks the whole heap
/// under its lock, and with some 4 GB in it that held every thread for
/// 0.8 to 1 s, a hitch at each line (every 30 s).
pub(crate) fn line() -> String {
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let n = |i: usize| OWN[i].load(Relaxed);
    let ours: u64 = (0..4).map(n).sum();
    format!(
        "our heap blocks {:.0} MB in {} (under 4 KiB {:.0} MB, under 64 KiB {:.0} MB, under 1 MiB {:.0} MB, larger {:.0} MB in {})",
        mb(ours),
        (4..8).map(n).sum::<u64>(),
        mb(n(0)),
        mb(n(1)),
        mb(n(2)),
        mb(n(3)),
        n(7),
    )
}

/// Where our live heap blocks were made, sampled (`LARP_HEAP_SITES=1`, a
/// diagnostic for the memory line): one block in 1,024, picked by its
/// address (so its free finds it again without a lookup for the others),
/// keyed by the return addresses of the call that made it. The memory line
/// names the sites holding the most sampled bytes, as module+offset
/// (resolved against the PDB afterwards).
pub(crate) mod sites {
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

    static ON: AtomicBool = AtomicBool::new(false);
    const FRAMES: usize = 14;
    type Frames = [usize; FRAMES];
    struct Book {
        live: HashMap<usize, (u32, usize)>,
        sites: Vec<(Frames, u64, u64)>,
        index: HashMap<Frames, u32>,
    }
    static BOOK: Mutex<Option<Book>> = Mutex::new(None);
    thread_local! {
        static INSIDE: Cell<bool> = const { Cell::new(false) };
    }

    /// Turns the sampling on if `LARP_HEAP_SITES=1`.
    pub(crate) fn start() {
        if std::env::var("LARP_HEAP_SITES").is_ok_and(|v| v.trim() == "1") {
            ON.store(true, Relaxed);
            tracing::info!(
                "heap sites: sampling one block in 1024 of our heap by where it was made (LARP_HEAP_SITES)"
            );
        }
    }

    /// Blocks of 64 KiB or more are all sampled (a few large ones can
    /// hold most of the growth: a list that doubles), the rest one in 1,024
    /// by address. Counted at 1 or 1,024 each accordingly.
    const LARGE: usize = 1 << 16;

    #[inline]
    fn picked(at: *mut u8, size: usize) -> bool {
        size >= LARGE || ((at as usize >> 4).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 54) == 0
    }

    #[inline]
    fn weight(size: usize) -> u64 {
        if size >= LARGE { 1 } else { 1024 }
    }

    /// Runs `f` unless this thread is already inside the book (whose own
    /// allocations come back here).
    fn outside(f: impl FnOnce()) {
        let entered = INSIDE.try_with(|i| !i.replace(true)).unwrap_or(false);
        if !entered {
            return;
        }
        f();
        let _ = INSIDE.try_with(|i| i.set(false));
    }

    #[inline]
    pub(super) fn made(at: *mut u8, size: usize) {
        if !ON.load(Relaxed) || !picked(at, size) {
            return;
        }
        outside(|| {
            let mut frames: Frames = [0; FRAMES];
            // SAFETY: room for FRAMES return addresses.
            let n = unsafe {
                windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace(
                    2,
                    FRAMES as u32,
                    frames.as_mut_ptr().cast(),
                    std::ptr::null_mut(),
                )
            } as usize;
            frames[n.min(FRAMES)..].fill(0);
            let mut book = BOOK.lock().unwrap_or_else(|e| e.into_inner());
            let b = book.get_or_insert_with(|| Book {
                live: HashMap::new(),
                sites: Vec::new(),
                index: HashMap::new(),
            });
            let site = match b.index.get(&frames) {
                Some(&i) => i,
                None => {
                    let i = b.sites.len() as u32;
                    b.sites.push((frames, 0, 0));
                    b.index.insert(frames, i);
                    i
                }
            };
            b.sites[site as usize].1 += size as u64 * weight(size);
            b.sites[site as usize].2 += weight(size);
            if let Some((old, bytes)) = b.live.insert(at as usize, (site, size)) {
                let s = &mut b.sites[old as usize];
                s.1 = s.1.saturating_sub(bytes as u64 * weight(bytes));
                s.2 = s.2.saturating_sub(weight(bytes));
            }
        });
    }

    #[inline]
    pub(super) fn freed(at: *mut u8, size: usize) {
        if !ON.load(Relaxed) || !picked(at, size) {
            return;
        }
        outside(|| {
            let mut book = BOOK.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(b) = book.as_mut()
                && let Some((site, bytes)) = b.live.remove(&(at as usize))
            {
                let s = &mut b.sites[site as usize];
                s.1 = s.1.saturating_sub(bytes as u64 * weight(bytes));
                s.2 = s.2.saturating_sub(weight(bytes));
            }
        });
    }

    /// The sites holding the most bytes by the sample (an estimate of what
    /// they hold), each with its return addresses as
    /// module-base+offset for the main image.
    pub(crate) fn line() -> Option<String> {
        if !ON.load(Relaxed) {
            return None;
        }
        let mut out = String::new();
        outside(|| {
            let top: Vec<(Frames, u64, u64)> = {
                let book = BOOK.lock().unwrap_or_else(|e| e.into_inner());
                let Some(b) = book.as_ref() else { return };
                let mut v: Vec<_> = b.sites.iter().filter(|s| s.1 > 0).cloned().collect();
                v.sort_by(|a, b| b.1.cmp(&a.1));
                v.truncate(12);
                v
            };
            // SAFETY: the main image's handle.
            let base = unsafe {
                windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null())
            } as usize;
            for (frames, bytes, n) in top {
                let at: Vec<String> = frames
                    .iter()
                    .filter(|&&f| f != 0)
                    .map(|&f| {
                        if f >= base && f < base + (256 << 20) {
                            format!("+{:x}", f - base)
                        } else {
                            format!("{f:x}")
                        }
                    })
                    .collect();
                out.push_str(&format!(
                    "
  ~{:.0} MB in ~{} blocks: {}",
                    bytes as f64 / (1 << 20) as f64,
                    n,
                    at.join(" ")
                ));
            }
        });
        Some(out)
    }
}
