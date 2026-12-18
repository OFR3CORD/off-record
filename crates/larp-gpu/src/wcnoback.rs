//! Skip of big copy-backs (`LARP_WC_NO_BACK=1`), from Darner e62f53e4 by
//! trustno1-coder (Darner by TrustNo1, GPL-3.0-or-later): what shaders write into a big title buffer of the
//! title's write-combined heap, whose host copy is in the card's memory,
//! stays on the card. It is not compared, fetched and merged back into
//! title memory after the submission (`crate::shadow::Shadow::gpu_writes`
//! declares no write for it, so `crate::host`'s `declared_writes` has
//! nothing of it to bring back).
//!
//! Why: write-combined memory is what the CPU writes and the GPU reads; read
//! back, it is uncached on the console too, and results the CPU reads go to
//! cacheable memory. In Darner's gameplay frame seven of the eight largest
//! compared ranges, about 360 of 730 MB a frame, lay there. Copying it back
//! was also what made skinned clothes and skin stretch and explode (Darner
//! #214: the fault with it off, clean with it on).
//!
//! What it risks: the title's CPU reading what shaders wrote there reads
//! older bytes; a page the CPU writes goes up whole from title memory and so
//! takes back what shaders wrote in the same page since. Small buffers
//! (exposure and other results the title reads back lie in copies of 64-256
//! bytes) keep their copy-back: only buffers of the cutoff or more are left
//! ([`cutoff`], 1 MiB as Darner's launcher sets it).
//!
//! Off unless `LARP_WC_NO_BACK=1` here (Darner ships it on, with its
//! launcher's `LARP_WC_NO_BACK_MIN_KB=1024`): on only once an A/B shows it
//! helps and nothing the title reads goes stale.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Darner's launcher's cutoff, in KiB.
const DEFAULT_MIN_KB: u64 = 1024;

/// The smallest buffer whose shader writes stay on the card, in bytes;
/// `None`: the switch is off (unset or `LARP_WC_NO_BACK=0`).
/// `LARP_WC_NO_BACK_MIN_BYTES`, else `LARP_WC_NO_BACK_MIN_KB`, else 1 MiB.
pub(crate) fn cutoff() -> Option<u64> {
    static CUTOFF: OnceLock<Option<u64>> = OnceLock::new();
    *CUTOFF.get_or_init(|| {
        let var = |k: &str| std::env::var(k).ok();
        let cutoff = cutoff_from(
            var("LARP_WC_NO_BACK").as_deref(),
            var("LARP_WC_NO_BACK_MIN_BYTES").as_deref(),
            var("LARP_WC_NO_BACK_MIN_KB").as_deref(),
        );
        match cutoff {
            Some(min) => tracing::info!(
                min_kb = min / 1024,
                "write-combined buffers: what shaders write in a big one's card copy stays on the card (LARP_WC_NO_BACK=1)"
            ),
            None => tracing::info!("write-combined buffers: what shaders write is copied back, every size (LARP_WC_NO_BACK=1 leaves big ones)"),
        }
        cutoff
    })
}

/// [`cutoff`] from the variables' values.
fn cutoff_from(switch: Option<&str>, min_bytes: Option<&str>, min_kb: Option<&str>) -> Option<u64> {
    if !switch.is_some_and(|v| v.trim() == "1") {
        return None;
    }
    let number = |v: Option<&str>| v.and_then(|v| v.trim().parse::<u64>().ok());
    Some(number(min_bytes).unwrap_or_else(|| number(min_kb).unwrap_or(DEFAULT_MIN_KB) * 1024))
}

/// Whether what shaders write into a title buffer's copy stays on the card:
/// the copy is in the card's memory (`on_card`), of `len` bytes from the
/// cutoff on, and all of `[start, start + len)` lies in the title's
/// write-combined heap.
pub(crate) fn leaves(on_card: bool, start: u64, len: u64) -> bool {
    on_card && leaves_by(cutoff(), len) && crate::regions::in_wc_heap(start as usize, len as usize)
}

fn leaves_by(cutoff: Option<u64>, len: u64) -> bool {
    cutoff.is_some_and(|min| len >= min)
}

/// Bytes shaders were declared to write that stayed on the card (since the
/// start), and the declarations.
static LEFT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// `len` bytes of shader writes stayed on the card.
pub(crate) fn left(len: u64) {
    LEFT[0].fetch_add(len, Relaxed);
    if LEFT[1].fetch_add(1, Relaxed) == 0 {
        tracing::info!("write-combined title memory: shader writes into a big buffer stay on the card (LARP_WC_NO_BACK)");
    }
}

/// What [`left`] counted: bytes and declarations since the start.
#[allow(dead_code)]
pub(crate) fn counts() -> [u64; 2] {
    [LEFT[0].load(Relaxed), LEFT[1].load(Relaxed)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_and_darners_1_mib_cutoff_when_on() {
        assert_eq!(cutoff_from(None, None, None), None);
        assert_eq!(cutoff_from(Some("1"), None, None), Some(1 << 20));
        assert_eq!(cutoff_from(Some(" 0 "), None, Some("64")), None);
        assert_eq!(cutoff_from(Some("1"), None, Some("64")), Some(64 << 10));
        // Bytes go before KiB.
        assert_eq!(cutoff_from(Some("1"), Some("256"), Some("64")), Some(256));
        assert_eq!(cutoff_from(Some("1"), Some("x"), None), Some(1 << 20));
    }

    #[test]
    fn only_buffers_of_the_cutoff_or_more_are_left() {
        assert!(leaves_by(Some(1 << 20), 1 << 20));
        assert!(leaves_by(Some(1 << 20), 200 << 20));
        assert!(!leaves_by(Some(1 << 20), (1 << 20) - 1));
        assert!(!leaves_by(Some(1 << 20), 256));
        assert!(!leaves_by(None, 200 << 20));
    }

    #[test]
    fn not_on_the_card_or_outside_the_heap_is_copied_back() {
        // No copy on the card: never left, whatever its size.
        assert!(!leaves(false, 0x1_0000_0000, 64 << 20));
        // On the card but in no write-combined heap of the title's (none
        // lies at the bottom of the address space): copied back.
        assert!(!leaves(true, 0x1000, 64 << 20));
    }
}
