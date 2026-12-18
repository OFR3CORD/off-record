//! Ported from Darner (GPL-3.0-or-later), crates/darner-hle/src/modules/dstorage/inflate_fast.rs
//! (v2026.12.08.01).
//!
//! `LARP_INFLATE` (`libdeflate`, the default: Darner measured 580 against
//! 456 MB a second of worker time on a route pass, with no chunk refused;
//! `zlib-rs`: as before): the requests' zlib chunks decoded by libdeflate
//! (through `libdeflater`), which takes a whole stream into a whole buffer
//! in one call and is usually two to three times faster than a streaming
//! inflate. A chunk it does not take whole (bad data, too little room, an
//! empty buffer) goes through zlib-rs as before ([`super::inflate_into`]),
//! so a chunk's result can only come from the faster decoder when both
//! would give it.
//!
//! One difference that is not in the result: libdeflate's fast loop writes
//! whole words, up to 299 bytes past the end of what it has decoded (never
//! past the buffer). A stream that ends short of its buffer can so leave
//! other bytes in that tail than zlib-rs, which leaves it untouched; the
//! game's chunks fill their buffers exactly, and [`SHORT`] counts the ones
//! that do not.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

/// Chunks libdeflate decoded.
pub(super) static DONE: AtomicU64 = AtomicU64::new(0);
/// Chunks libdeflate did not take, decoded by zlib-rs instead.
pub(super) static FELL_BACK: AtomicU64 = AtomicU64::new(0);
/// Chunks libdeflate decoded whose stream ended short of the buffer.
pub(super) static SHORT: AtomicU64 = AtomicU64::new(0);

/// `LARP_INFLATE`, read once: libdeflate first unless it says `zlib-rs`.
/// Said once in the log.
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = match std::env::var("LARP_INFLATE").as_deref().map(str::trim) {
            Err(_) | Ok("" | "libdeflate") => true,
            Ok("zlib-rs") => false,
            Ok(other) => {
                tracing::warn!(value = other, "dstorage: LARP_INFLATE is libdeflate or zlib-rs; using libdeflate");
                true
            }
        };
        tracing::info!(
            "dstorage: zlib chunks decoded by {} (LARP_INFLATE)",
            if on { "libdeflate, zlib-rs when it refuses a chunk" } else { "zlib-rs" }
        );
        on
    })
}

/// `source` inflated into `out` by libdeflate, counted: the bytes written,
/// or `None` for a chunk to decode through zlib-rs instead.
pub(super) fn inflate(source: &[u8], out: &mut [u8]) -> Option<usize> {
    let n = decode(source, out);
    match n {
        Some(n) => {
            DONE.fetch_add(1, Ordering::Relaxed);
            if n < out.len() {
                SHORT.fetch_add(1, Ordering::Relaxed);
            }
        }
        None => {
            FELL_BACK.fetch_add(1, Ordering::Relaxed);
        }
    }
    n
}

/// One call into libdeflate. Its form with the written count accepts a
/// stream shorter than `out` and says how much it wrote; an empty `out` is
/// left to zlib-rs, which tells a valid empty stream from a full buffer.
fn decode(source: &[u8], out: &mut [u8]) -> Option<usize> {
    thread_local! {
        static DECOMPRESSOR: RefCell<libdeflater::Decompressor> =
            RefCell::new(libdeflater::Decompressor::new());
    }
    if out.is_empty() {
        return None;
    }
    DECOMPRESSOR.with_borrow_mut(|d| d.zlib_decompress(source, out).ok()).filter(|&n| n <= out.len())
}

/// The counts since the last call, when libdeflate is in use: one line
/// beside the module's periodic report (diagnostics builds).
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(super) fn report(seconds: f64) {
    if !on() {
        return;
    }
    static LAST: Mutex<[u64; 3]> = Mutex::new([0; 3]);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let now = [DONE.load(Ordering::Relaxed), FELL_BACK.load(Ordering::Relaxed), SHORT.load(Ordering::Relaxed)];
    let d: Vec<u64> = now.iter().zip(last.iter()).map(|(n, l)| n - l).collect();
    *last = now;
    tracing::info!(
        libdeflate = d[0],
        fell_back = d[1],
        short_of_buffer = d[2],
        "dstorage: zlib chunks (LARP_INFLATE=libdeflate), last {seconds:.1} s"
    );
}

#[cfg(test)]
mod tests {
    use super::super::{HRESULT, inflate_into};
    use super::inflate;

    /// What `dstorage::inflate` does with libdeflate on.
    fn through_libdeflate(source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
        match inflate(source, out) {
            Some(n) => Ok(n),
            None => inflate_into(source, out),
        }
    }

    fn compress(plain: &[u8], level: i32) -> Vec<u8> {
        let mut buf = vec![0u8; zlib_rs::compress_bound(plain.len())];
        let (packed, rc) = zlib_rs::compress_slice(&mut buf, plain, zlib_rs::DeflateConfig::new(level));
        assert_eq!(rc, zlib_rs::ReturnCode::Ok);
        packed.to_vec()
    }

    /// A small xorshift: the tests need no random crate.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    fn text(len: usize, seed: u64) -> Vec<u8> {
        const WORDS: &[&str] = &[
            "the", "stream", "of", "a", "chunk", "texture", "vehicle", "street", "light", "shadow", "and", "to",
            "decoded", "buffer", "\n", "model", "{", "}", "position", "=", "0.25,", "1.0,", "name:", "walk",
        ];
        let mut rng = Rng(seed);
        let mut out = Vec::with_capacity(len + 16);
        while out.len() < len {
            out.extend_from_slice(WORDS[(rng.next() % WORDS.len() as u64) as usize].as_bytes());
            out.push(b' ');
        }
        out.truncate(len);
        out
    }

    /// Low-entropy binary: small steps of a few walking values, with runs.
    fn binary(len: usize, seed: u64) -> Vec<u8> {
        let mut rng = Rng(seed);
        let mut out = Vec::with_capacity(len);
        let mut walk = [0u16; 4];
        while out.len() < len {
            let r = rng.next();
            if r % 8 == 0 {
                out.extend(std::iter::repeat_n(0u8, (r >> 8) as usize % 64));
            }
            for (i, w) in walk.iter_mut().enumerate() {
                *w = w.wrapping_add(((r >> (16 + 8 * i)) & 7) as u16).wrapping_sub(3);
                out.extend_from_slice(&w.to_le_bytes());
            }
        }
        out.truncate(len);
        out
    }

    /// Random bytes with repeated stretches.
    fn mixed(len: usize, seed: u64) -> Vec<u8> {
        let mut rng = Rng(seed);
        let mut out = Vec::with_capacity(len);
        while out.len() < len {
            let r = rng.next();
            let run = 16 + (r >> 32) as usize % 4096;
            if r % 3 == 0 && out.len() > run {
                let from = out.len() - run;
                out.extend_from_within(from..from + run);
            } else {
                out.extend((0..run).map(|_| rng.next() as u8));
            }
        }
        out.truncate(len);
        out
    }

    /// Both paths into buffers of `room` bytes: same result, same bytes.
    fn same(packed: &[u8], room: usize) -> Result<usize, HRESULT> {
        let mut a = vec![0u8; room];
        let mut b = vec![0u8; room];
        let ra = inflate_into(packed, &mut a);
        let rb = through_libdeflate(packed, &mut b);
        assert_eq!(ra, rb, "room {room}");
        if let Ok(n) = ra {
            assert!(a[..n] == b[..n], "room {room}: bytes differ");
        }
        ra
    }

    #[test]
    fn inflate_libdeflate_matches_zlib_rs() {
        let plains: Vec<Vec<u8>> =
            vec![Vec::new(), b"short".to_vec(), text(64 << 10, 1), mixed(1 << 20, 2), binary(300_000, 3)];
        for plain in &plains {
            for level in [0, 1, 6, 9] {
                let packed = compress(plain, level);
                assert_eq!(same(&packed, plain.len()), Ok(plain.len()), "level {level}");
                // A stream that ends short of its buffer passes on both.
                assert_eq!(same(&packed, plain.len() + 100), Ok(plain.len()), "level {level}");
                if !plain.is_empty() {
                    // libdeflate itself took it, not the fallback.
                    let mut out = vec![0u8; plain.len()];
                    assert_eq!(inflate(&packed, &mut out), Some(plain.len()));
                    assert!(out == *plain);
                }
            }
        }
        // A stream made by libdeflate's own compressor, too.
        let plain = text(200_000, 4);
        let mut packer = libdeflater::Compressor::new(libdeflater::CompressionLvl::best());
        let mut packed = vec![0u8; packer.zlib_compress_bound(plain.len())];
        let n = packer.zlib_compress(&plain, &mut packed).unwrap();
        assert_eq!(same(&packed[..n], plain.len()), Ok(plain.len()));
    }

    #[test]
    fn inflate_libdeflate_refuses_what_zlib_rs_refuses() {
        let plain = mixed(100_000, 5);
        let packed = compress(&plain, 6);
        // Too little room.
        assert!(same(&packed, plain.len() - 1).is_err());
        // Truncated streams.
        for cut in [0, 1, 2, 6, packed.len() / 2, packed.len() - 4, packed.len() - 1] {
            assert!(same(&packed[..cut], plain.len()).is_err(), "cut at {cut}");
        }
        // Corrupted streams: a byte of the header, the data and the checksum.
        for at in [0, 1, packed.len() / 3, packed.len() / 2, packed.len() - 1] {
            let mut bad = packed.clone();
            bad[at] ^= 0x5a;
            assert!(same(&bad, plain.len()).is_err(), "corrupted at {at}");
        }
        // An empty buffer: only a valid empty stream fits, decided by zlib-rs.
        let empty = compress(&[], 6);
        assert_eq!(same(&empty, 0), Ok(0));
        assert!(same(&packed, 0).is_err());
        assert_eq!(inflate(&empty, &mut []), None);
    }
}
