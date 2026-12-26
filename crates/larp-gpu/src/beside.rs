//! Something of the layer's own that takes long to make (a shader of ours and its pipeline: the
//! driver took 8.4 s for one), made once on a thread of its own, so
//! that no frame of the title waits for it: until it is there, whoever wants it goes on without.

use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub(crate) struct Beside<T> {
    begun: AtomicBool,
    made: OnceLock<Option<T>>,
}

impl<T: Send + Sync + 'static> Beside<T> {
    pub(crate) const fn new() -> Self {
        Self { begun: AtomicBool::new(false), made: OnceLock::new() }
    }

    /// Has it made, if nobody has yet; returns at once. `make` says itself why it made nothing.
    pub(crate) fn begin(&'static self, what: &'static str, make: impl FnOnce() -> Option<T> + Send + 'static) {
        if self.begun.swap(true, Relaxed) {
            return;
        }
        let began = std::time::Instant::now();
        let work = move || {
            let made = make();
            tracing::info!(ms = began.elapsed().as_millis() as u64, there = made.is_some(), "{what}: made beside the picture, no frame waited");
            let _ = self.made.set(made);
        };
        if let Err(e) = std::thread::Builder::new().name("larp-beside".into()).spawn(work) {
            tracing::warn!("{what}: not made in this run, no thread for it ({e})");
            let _ = self.made.set(None);
        }
    }

    /// Whether it was tried and there is none.
    pub(crate) fn failed(&self) -> bool {
        matches!(self.made.get(), Some(None))
    }

    /// It, once it is made; never waits.
    pub(crate) fn get(&self) -> Option<&T> {
        self.made.get()?.as_ref()
    }
}

/// What of the layer's own a switch or the title can want for the first time in the middle of play, made
/// ahead at the first present (`format`: the back buffer's), one after the other on a thread of its own:
/// the panel's and the toasts' blending, the drawing of a picture that is not simply copied (exposure,
/// another shape of window, planes over the first), each for this format and the other two an output
/// mode can switch to, and the depth planes written by shaders. Whoever wants one before it is there
/// makes it on the spot, as ever.
pub(crate) fn ahead(host: &'static crate::host::Host, format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT) {
    use windows::Win32::Graphics::Dxgi::Common::*;
    static BEGUN: AtomicBool = AtomicBool::new(false);
    if BEGUN.swap(true, Relaxed) {
        return;
    }
    let work = move || {
        let began = std::time::Instant::now();
        let mut last = began;
        let mut part = || {
            let now = std::time::Instant::now();
            now.duration_since(std::mem::replace(&mut last, now)).as_millis() as u64
        };
        let mut formats = vec![format];
        formats.extend([DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT].into_iter().filter(|&f| f != format));
        for &f in &formats {
            crate::overlay::prewarm(host, f);
        }
        let panel = part();
        for &f in &formats {
            crate::planes::prewarm(&host.device, f);
        }
        let picture = part();
        crate::host::prewarm_depth_planes();
        tracing::info!(
            panel_ms = panel,
            picture_ms = picture,
            depth_ms = part(),
            "the layer's own passes that play can ask for: made ahead, beside the picture"
        );
    };
    if let Err(e) = std::thread::Builder::new().name("larp-ahead".into()).spawn(work) {
        tracing::debug!("the layer's own passes are made when first wanted, no thread to make them ahead ({e})");
    }
}

/// What is kept in `made` under `key`, else what `make` gives, kept from then on. Nothing is locked
/// while it is made, so that one who wants another key never waits; two who want the same key at once
/// make it twice and the first one kept is given to both.
pub(crate) fn kept<K: PartialEq, V: Clone>(made: &Mutex<Vec<(K, V)>>, key: K, make: impl FnOnce() -> V) -> V {
    let lock = || made.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, v)) = lock().iter().find(|m| m.0 == key) {
        return v.clone();
    }
    let new = make();
    let mut made = lock();
    if let Some((_, v)) = made.iter().find(|m| m.0 == key) {
        return v.clone();
    }
    made.push((key, new.clone()));
    new
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    fn there<T: Send + Sync + 'static>(b: &'static Beside<T>) {
        let until = Instant::now() + Duration::from_secs(10);
        while b.made.get().is_none() {
            assert!(Instant::now() < until, "never made");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn nobody_waits_while_it_is_made_and_it_is_made_once() {
        static B: Beside<u32> = Beside::new();
        static MADE: AtomicU32 = AtomicU32::new(0);
        let (go, wait) = channel::<()>();
        B.begin("test", move || {
            wait.recv().expect("the word to go on");
            Some(MADE.fetch_add(1, Relaxed) + 7)
        });
        // Still being made: nothing there, and asking (and asking for it again) comes back at once.
        for _ in 0..100 {
            assert_eq!(B.get(), None);
            B.begin("test", || unreachable!("made twice"));
        }
        go.send(()).expect("its thread");
        there(&B);
        assert_eq!((B.get(), MADE.load(Relaxed)), (Some(&7), 1));
    }

    #[test]
    fn what_cannot_be_made_stays_away_and_is_not_tried_again() {
        static B: Beside<u32> = Beside::new();
        B.begin("test", || None);
        there(&B);
        B.begin("test", || unreachable!("tried again"));
        assert_eq!(B.get(), None);
        assert!(B.failed());
    }

    #[test]
    fn one_key_is_there_while_another_is_made() {
        let made = Mutex::new(vec![(1, "one")]);
        let two = kept(&made, 2, || {
            // (With the list held here, this would never come back.)
            assert_eq!(kept(&made, 1, || unreachable!("made again")), "one");
            "two"
        });
        assert_eq!((two, kept(&made, 2, || unreachable!("made again"))), ("two", "two"));
        // Made twice at once: the first one kept is given to both.
        let three = kept(&made, 3, || {
            assert_eq!(kept(&made, 3, || "first"), "first");
            "second"
        });
        assert_eq!((three, made.lock().unwrap().len()), ("first", 3));
    }
}
