//! HDR10 presentation (`LARP_HDR=1`).
//!
//! The title asks the display for its HDR mode (`XDisplayTryEnableHdrMode`,
//! larp-hle `display`). With `LARP_HDR=1` and the Windows display the game
//! is on in HDR, it is told yes with that display's luminance
//! ([`display_info`]), renders its scene in the HDR10 colour space (PQ over
//! BT.2020, R10G10B10A2) and the swap chain, which follows the scene's
//! format, is set to that colour space ([`apply_swap_chain`]). What is laid
//! over it in SDR, the title's interface plane (`crate::planes`) and the
//! layer's panels (`crate::overlay`), is turned into PQ at
//! [`paper_white`] nits.
//!
//! Taken from larpcity/larp `crates/larp-gpu/src/hdr.rs` (GPL-3.0-or-later,
//! itself from Darner's `host/hdr.rs`), with the display picked by the
//! game's window rather than the first output of the first adapter, and the
//! swap chain's support checked before the colour space is set.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
    DXGI_FORMAT, DXGI_FORMAT_R10G10B10A2_UNORM,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_OUTPUT_DESC1, DXGI_SWAP_CHAIN_COLOR_SPACE_SUPPORT_FLAG_PRESENT,
    IDXGIFactory1, IDXGIOutput6, IDXGISwapChain3,
};
use windows::Win32::Graphics::Gdi::{HMONITOR, MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
use windows::core::Interface;

static HDR_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Whether HDR10 output was asked for with `LARP_HDR=1`.
pub fn hdr_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("LARP_HDR").is_ok_and(|v| asked_on(&v))
            || std::env::var("DARNER_HDR").is_ok_and(|v| asked_on(&v))
    })
}

/// Whether a `LARP_HDR` value asks for HDR10: `1`, the spaces around it
/// left out (cmd's `set LARP_HDR=1 && ...` leaves `1 `).
fn asked_on(value: &str) -> bool {
    value.trim() == "1"
}

/// Whether the swap chain presents in HDR10 (PQ over BT.2020) now.
pub fn hdr_active() -> bool {
    HDR_ACTIVE.load(Ordering::Relaxed)
}

/// How bright SDR white (the interface, the layer's panels) is on an HDR10
/// output, in nits (`LARP_HDR_PAPER_WHITE`, 80 to 500, 150 if not given).
pub fn paper_white() -> f32 {
    static NITS: OnceLock<f32> = OnceLock::new();
    *NITS.get_or_init(|| {
        let value = std::env::var("LARP_HDR_PAPER_WHITE").or_else(|_| std::env::var("DARNER_HDR_PAPER_WHITE"));
        paper_white_of(value.ok().as_deref())
    })
}

fn paper_white_of(value: Option<&str>) -> f32 {
    value
        .and_then(|s| s.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(150.0)
        .clamp(80.0, 500.0)
}

/// The monitor the game's window is on, or the primary one before there
/// is a window.
fn monitor() -> HMONITOR {
    if let Some(monitor) = crate::host::shown_monitor() {
        return monitor;
    }
    // SAFETY: a plain query.
    unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }
}

/// The description of the output showing `monitor`, looked for on every
/// adapter; the first output of the first adapter if none shows it.
fn output_desc(monitor: HMONITOR) -> Option<DXGI_OUTPUT_DESC1> {
    // SAFETY: plain DXGI queries.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut first = None;
        let mut a = 0;
        while let Ok(adapter) = factory.EnumAdapters1(a) {
            let mut o = 0;
            while let Ok(output) = adapter.EnumOutputs(o) {
                if let Some(desc) = output
                    .cast::<IDXGIOutput6>()
                    .ok()
                    .and_then(|o6| o6.GetDesc1().ok())
                {
                    if desc.Monitor == monitor {
                        return Some(desc);
                    }
                    first.get_or_insert(desc);
                }
                o += 1;
            }
            a += 1;
        }
        first
    }
}

/// The game's display's HDR luminance `[min, max, max full frame]` in
/// nits, when `LARP_HDR=1` and Windows has that display in HDR; asked once
/// (the title asks when it starts).
pub fn display_info() -> Option<[f32; 3]> {
    static INFO: OnceLock<Option<[f32; 3]>> = OnceLock::new();
    *INFO.get_or_init(|| {
        if !hdr_enabled() {
            return None;
        }
        let Some(d) = output_desc(monitor()) else {
            tracing::warn!("HDR: the display could not be asked; SDR");
            return None;
        };
        let name = String::from_utf16_lossy(&d.DeviceName);
        let name = name.trim_end_matches('\0');
        tracing::info!(
            display = name,
            color_space = d.ColorSpace.0,
            bits = d.BitsPerColor,
            min_nits = d.MinLuminance,
            max_nits = d.MaxLuminance,
            max_full_nits = d.MaxFullFrameLuminance,
            "HDR: the game's display"
        );
        if d.ColorSpace != DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 {
            tracing::warn!(
                display = name,
                "HDR: Windows does not have this display in HDR (Settings, Display, Use HDR); SDR"
            );
            return None;
        }
        let max_nits = std::env::var("LARP_HDR_MAX_NITS").or_else(|_| std::env::var("DARNER_HDR_MAX_NITS"));
        let info = luminance(&d, max_nits.ok().as_deref());
        tracing::info!(
            min = info[0],
            max = info[1],
            max_full = info[2],
            paper_white = paper_white(),
            "HDR: on (HDR10)"
        );
        Some(info)
    })
}

/// `[min, max, max full frame]` from the display's description, with
/// stand-ins for values a display leaves out and `LARP_HDR_MAX_NITS`
/// (200 to 10000) in place of its peak.
fn luminance(d: &DXGI_OUTPUT_DESC1, max_override: Option<&str>) -> [f32; 3] {
    let min = if d.MinLuminance > 0.0 && d.MinLuminance.is_finite() {
        d.MinLuminance
    } else {
        0.001
    };
    let mut max = if d.MaxLuminance > 100.0 && d.MaxLuminance.is_finite() {
        d.MaxLuminance
    } else {
        1000.0
    };
    let mut max_full = if d.MaxFullFrameLuminance > 100.0 && d.MaxFullFrameLuminance.is_finite() {
        d.MaxFullFrameLuminance
    } else {
        max
    };
    if let Some(m) = max_override
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
    {
        max = m.clamp(200.0, 10_000.0);
        max_full = max_full.min(max);
    }
    [min, max, max_full]
}

/// Sets the swap chain's colour space after it is made or its buffers are
/// made again: HDR10 when HDR is on and its buffers are 10 bits (the
/// title's HDR scene), else sRGB.
pub(crate) fn apply_swap_chain(swap_chain: &IDXGISwapChain3, format: DXGI_FORMAT) {
    let want_hdr = display_info().is_some() && format == DXGI_FORMAT_R10G10B10A2_UNORM;
    let cs = if want_hdr {
        DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020
    } else {
        DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709
    };
    // SAFETY: plain calls on a live swap chain whose buffers are not held.
    let supported = unsafe { swap_chain.CheckColorSpaceSupport(cs) }
        .is_ok_and(|s| s & DXGI_SWAP_CHAIN_COLOR_SPACE_SUPPORT_FLAG_PRESENT.0 as u32 != 0);
    let set = supported && unsafe { swap_chain.SetColorSpace1(cs) }.is_ok();
    let was = HDR_ACTIVE.swap(want_hdr && set, Ordering::Relaxed);
    if want_hdr && !set {
        tracing::warn!(
            supported,
            "swap chain: HDR10 not taken; the picture is shown as SDR and looks washed out"
        );
    } else if want_hdr != was {
        tracing::info!(
            hdr = want_hdr,
            format = format.0,
            "swap chain: colour space set"
        );
    }
}

/// An sRGB display value (0 to 1) as PQ over BT.2020 with white at
/// `paper_white` nits: what an SDR colour laid over an HDR10 picture is.
pub(crate) fn srgb_to_pq(rgb: [f32; 3], paper_white: f32) -> [f32; 3] {
    let lin = rgb.map(|c| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    let bt2020 = [
        0.627_403_9 * lin[0] + 0.329_283 * lin[1] + 0.043_313_1 * lin[2],
        0.069_097_3 * lin[0] + 0.919_540_4 * lin[1] + 0.011_362_3 * lin[2],
        0.016_391_4 * lin[0] + 0.088_013_3 * lin[1] + 0.895_595_3 * lin[2],
    ];
    bt2020.map(|c| linear_to_pq(c * paper_white))
}

/// Nits as a PQ value (SMPTE ST 2084).
fn linear_to_pq(nits: f32) -> f32 {
    const M1: f32 = 0.159_301_76;
    const M2: f32 = 78.843_75;
    const C1: f32 = 0.835_937_5;
    const C2: f32 = 18.851_563;
    const C3: f32 = 18.6875;
    let y = (nits / 10_000.0).clamp(0.0, 1.0).powf(M1);
    ((C1 + C2 * y) / (1.0 + C3 * y)).powf(M2)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every display as larp sees it (`cargo test -p larp-gpu --lib
    /// hdr::tests::the_displays -- --ignored --nocapture`): what the title is
    /// told with `LARP_HDR=1`.
    #[test]
    #[ignore = "reads this PC's displays"]
    fn the_displays() {
        // SAFETY: plain DXGI queries.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().unwrap();
            let mut a = 0;
            while let Ok(adapter) = factory.EnumAdapters1(a) {
                let mut o = 0;
                while let Ok(output) = adapter.EnumOutputs(o) {
                    if let Some(d) = output
                        .cast::<IDXGIOutput6>()
                        .ok()
                        .and_then(|o6| o6.GetDesc1().ok())
                    {
                        let name = String::from_utf16_lossy(&d.DeviceName);
                        let r = d.DesktopCoordinates;
                        println!(
                            "{}: {}x{} at {},{}; colour space {} ({}), {} bits; min {} nits, max {}, max full frame {}; told {:?}",
                            name.trim_end_matches('\0'),
                            r.right - r.left,
                            r.bottom - r.top,
                            r.left,
                            r.top,
                            d.ColorSpace.0,
                            if d.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 {
                                "HDR"
                            } else {
                                "SDR"
                            },
                            d.BitsPerColor,
                            d.MinLuminance,
                            d.MaxLuminance,
                            d.MaxFullFrameLuminance,
                            luminance(&d, None),
                        );
                    }
                    o += 1;
                }
                a += 1;
            }
        }
    }

    #[test]
    fn hdr_is_asked_for_by_1_with_spaces_around_it() {
        for v in ["1", "1 ", " 1", "\t1\r\n"] {
            assert!(asked_on(v), "{v:?} asks for HDR");
        }
        for v in ["", "0", " 0 ", "10", "on"] {
            assert!(!asked_on(v), "{v:?} does not");
        }
    }

    #[test]
    fn paper_white_defaults_and_clamps() {
        assert_eq!(paper_white_of(None), 150.0);
        assert_eq!(paper_white_of(Some(" 300 ")), 300.0);
        assert_eq!(paper_white_of(Some("20")), 80.0);
        assert_eq!(paper_white_of(Some("9000")), 500.0);
        assert_eq!(paper_white_of(Some("bright")), 150.0);
    }

    #[test]
    fn pq_meets_its_reference_points() {
        // ST 2084: 0 nits is 0, 10000 is 1, 100 nits about 0.508.
        assert!(linear_to_pq(0.0) < 1e-4);
        assert!((linear_to_pq(10_000.0) - 1.0).abs() < 1e-4);
        assert!((linear_to_pq(100.0) - 0.508).abs() < 2e-3);
    }

    #[test]
    fn sdr_white_is_paper_white_and_black_stays_black() {
        let white = srgb_to_pq([1.0; 3], 200.0);
        let want = linear_to_pq(200.0);
        for c in white {
            assert!((c - want).abs() < 1e-3, "{white:?}");
        }
        assert!(srgb_to_pq([0.0; 3], 200.0).iter().all(|&c| c < 1e-4));
    }

    #[test]
    fn luminance_fills_gaps_and_takes_the_override() {
        let mut d = DXGI_OUTPUT_DESC1 {
            MinLuminance: 0.0,
            MaxLuminance: 0.0,
            MaxFullFrameLuminance: 0.0,
            ..Default::default()
        };
        assert_eq!(luminance(&d, None), [0.001, 1000.0, 1000.0]);
        d.MinLuminance = 0.05;
        d.MaxLuminance = 600.0;
        d.MaxFullFrameLuminance = 400.0;
        assert_eq!(luminance(&d, None), [0.05, 600.0, 400.0]);
        assert_eq!(luminance(&d, Some("300")), [0.05, 300.0, 300.0]);
    }
}
