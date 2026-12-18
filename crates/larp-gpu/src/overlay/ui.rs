//! The overlay's sleek look: a small drawing kit the F10 menu (`larp_hle`'s
//! `settings::look::sleek`) and the performance panels (`super::sleek`) paint with.
//!
//! A picture is premultiplied RGBA on the processor: shapes are smoothed at their edges by their
//! signed distance, and text is Windows' own (Segoe UI Variable where Windows has it, else Segoe
//! UI; Microsoft YaHei UI for Chinese) drawn by GDI white on black, larger than asked, and
//! averaged down into a mask of coverage that is laid over the picture in any colour and
//! strength. The finished picture is straight-alpha RGBA for the overlay's blend pass.
//!
//! The look's measures (one dark translucent surface, hairlines at 8 % white, one calm accent,
//! three sizes of text) are the constants below; the layouts give their lengths at a 1080-line
//! reference and scale them to the output's height.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// An sRGB colour, display values.
pub type Rgb = [u8; 3];

/// The surface: near black, a hint of blue.
pub const SURFACE: Rgb = [11, 11, 13];
/// A raised surface (a dialog, a list over the menu).
pub const RAISED: Rgb = [22, 22, 26];
/// The one accent: a calm blue, for the selection bar, switches that are on and focus.
pub const ACCENT: Rgb = [96, 165, 250];
/// White, for text and hairlines at the strengths below.
pub const WHITE: Rgb = [255, 255, 255];
/// Text's strengths over the surface.
pub const PRIMARY: f32 = 0.92;
pub const MUTED: f32 = 0.55;
pub const FAINT: f32 = 0.34;
/// A hairline's and a quiet fill's strengths.
pub const HAIRLINE: f32 = 0.08;
pub const FILL: f32 = 0.06;
/// A frame slower than half again the median's (the panel's graph), in amber.
pub const WARN: Rgb = [251, 191, 36];

/// The family a text is set in: Segoe UI Variable's Display cut for large figures, its Text cut
/// for the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Face {
    Text,
    Display,
}

/// How a text is set: its family, its size in pixels, its weight (400 regular, 600 semibold),
/// the room added after each character (in hundredths of the size), and whether its digits
/// take one width each (a changing figure keeps its place).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Font {
    pub face: Face,
    pub px: f32,
    pub weight: i32,
    pub track: f32,
    pub tabular: bool,
}

impl Font {
    pub fn new(face: Face, px: f32, weight: i32) -> Font {
        Font { face, px, weight, track: 0.0, tabular: false }
    }

    /// With `track` hundredths of the size after each character.
    pub fn tracked(self, track: f32) -> Font {
        Font { track, ..self }
    }

    /// With digits of one width.
    pub fn tabular(self) -> Font {
        Font { tabular: true, ..self }
    }
}

/// A text drawn: its coverage (one byte a pixel, `w` x `h`), where its baseline is from the
/// mask's top, how far its left edge stands left of the pen, and how far the pen moves.
struct Mask {
    w: u32,
    h: u32,
    ascent: f32,
    left: f32,
    advance: f32,
    cover: Vec<u8>,
}

/// A premultiplied RGBA picture, `w` x `h`, rows top to bottom.
pub struct Canvas {
    pub w: u32,
    pub h: u32,
    px: Vec<[u8; 4]>,
    /// Chinese text: set in Microsoft YaHei UI.
    cjk: bool,
}

impl Canvas {
    /// A clear picture.
    pub fn new(w: u32, h: u32, cjk: bool) -> Canvas {
        Canvas { w, h, px: vec![[0; 4]; (w as usize) * (h as usize)], cjk }
    }

    /// `rgb` at strength `a` over the pixel at `(x, y)` (inside the picture).
    #[inline]
    fn over(&mut self, x: u32, y: u32, rgb: Rgb, a: f32) {
        if a <= 0.0 {
            return;
        }
        let a = a.min(1.0);
        let p = &mut self.px[(y * self.w + x) as usize];
        let keep = 1.0 - a;
        for i in 0..3 {
            p[i] = (f32::from(rgb[i]) * a + f32::from(p[i]) * keep + 0.5) as u8;
        }
        p[3] = (255.0 * a + f32::from(p[3]) * keep + 0.5) as u8;
    }

    /// The rows and columns a box from `(x0, y0)` to `(x1, y1)` touches, grown by `grow`.
    fn span(&self, x0: f32, y0: f32, x1: f32, y1: f32, grow: f32) -> (u32, u32, u32, u32) {
        let c = |v: f32, hi: u32| v.clamp(0.0, hi as f32) as u32;
        (
            c((x0 - grow).floor(), self.w),
            c((y0 - grow).floor(), self.h),
            c((x1 + grow).ceil(), self.w),
            c((y1 + grow).ceil(), self.h),
        )
    }

    /// A rectangle, its edges smoothed where they fall inside a pixel.
    pub fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, rgb: Rgb, a: f32) {
        let (ax, ay, bx, by) = self.span(x0, y0, x1, y1, 0.0);
        for y in ay..by {
            let cy = (y1.min(y as f32 + 1.0) - y0.max(y as f32)).clamp(0.0, 1.0);
            for x in ax..bx {
                let cx = (x1.min(x as f32 + 1.0) - x0.max(x as f32)).clamp(0.0, 1.0);
                self.over(x, y, rgb, a * cx * cy);
            }
        }
    }

    /// A rectangle with its corners rounded by `r`, filled (`stroke` 0) or its outline `stroke`
    /// wide inside its edge.
    #[allow(clippy::too_many_arguments)]
    pub fn round(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, r: f32, rgb: Rgb, a: f32, stroke: f32) {
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let (hx, hy) = ((x1 - x0) / 2.0, (y1 - y0) / 2.0);
        let r = r.min(hx).min(hy).max(0.0);
        let (ax, ay, bx, by) = self.span(x0, y0, x1, y1, 1.0);
        for y in ay..by {
            let py = (y as f32 + 0.5 - cy).abs() - (hy - r);
            for x in ax..bx {
                let px = (x as f32 + 0.5 - cx).abs() - (hx - r);
                // Inside the straight part, well clear of the edges: no distance to work out.
                let d = if px <= 0.0 && py <= 0.0 {
                    px.max(py) - r
                } else {
                    (px.max(0.0).powi(2) + py.max(0.0).powi(2)).sqrt() - r
                };
                let cover = if stroke > 0.0 {
                    (0.5 - d).clamp(0.0, 1.0) - (0.5 - (d + stroke)).clamp(0.0, 1.0)
                } else {
                    (0.5 - d).clamp(0.0, 1.0)
                };
                if cover > 0.0 {
                    self.over(x, y, rgb, a * cover);
                }
            }
        }
    }

    /// A disc of radius `r` around `(cx, cy)`.
    pub fn disc(&mut self, cx: f32, cy: f32, r: f32, rgb: Rgb, a: f32) {
        self.round(cx - r, cy - r, cx + r, cy + r, r, rgb, a, 0.0);
    }

    /// A line `t` wide from `a` to `b`, its ends round.
    pub fn line(&mut self, (ax, ay): (f32, f32), (bx, by): (f32, f32), t: f32, rgb: Rgb, alpha: f32) {
        let (dx, dy) = (bx - ax, by - ay);
        let len2 = (dx * dx + dy * dy).max(1e-6);
        let r = t / 2.0;
        let (x0, y0, x1, y1) = self.span(ax.min(bx), ay.min(by), ax.max(bx), ay.max(by), r + 1.0);
        for y in y0..y1 {
            for x in x0..x1 {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let s = (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0);
                let d = ((px - ax - s * dx).powi(2) + (py - ay - s * dy).powi(2)).sqrt() - r;
                let cover = (0.5 - d).clamp(0.0, 1.0);
                if cover > 0.0 {
                    self.over(x, y, rgb, alpha * cover);
                }
            }
        }
    }

    /// A chevron `h` high pointing right (or left), its middle at `(x, y)`.
    #[allow(clippy::too_many_arguments)]
    pub fn chevron(&mut self, x: f32, y: f32, h: f32, right: bool, t: f32, rgb: Rgb, a: f32) {
        let w = h * 0.5 * if right { 1.0 } else { -1.0 };
        self.line((x - w / 2.0, y - h / 2.0), (x + w / 2.0, y), t, rgb, a);
        self.line((x + w / 2.0, y), (x - w / 2.0, y + h / 2.0), t, rgb, a);
    }

    /// The width `text` takes in `font`.
    pub fn measure(&mut self, text: &str, font: Font) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        mask(text, font, self.cjk).map_or(0.0, |m| m.advance)
    }

    /// `text` in `font`, `rgb` at strength `a`, its pen at `x` and its baseline at `baseline`;
    /// the pen's advance.
    pub fn text(&mut self, x: f32, baseline: f32, text: &str, font: Font, rgb: Rgb, a: f32) -> f32 {
        let Some(m) = mask(text, font, self.cjk) else { return 0.0 };
        let left = (x - m.left).round() as i64;
        let top = (baseline - m.ascent).round() as i64;
        for my in 0..m.h {
            let y = top + i64::from(my);
            if y < 0 || y >= i64::from(self.h) {
                continue;
            }
            for mx in 0..m.w {
                let x = left + i64::from(mx);
                if x < 0 || x >= i64::from(self.w) {
                    continue;
                }
                let c = m.cover[(my * m.w + mx) as usize];
                if c > 0 {
                    self.over(x as u32, y as u32, rgb, a * f32::from(c) / 255.0);
                }
            }
        }
        m.advance
    }

    /// [`Canvas::text`] ending at `right`; where it begins.
    pub fn text_right(&mut self, right: f32, baseline: f32, text: &str, font: Font, rgb: Rgb, a: f32) -> f32 {
        let w = self.measure(text, font);
        self.text(right - w, baseline, text, font, rgb, a);
        right - w
    }

    /// [`Canvas::text`] with a soft dark shadow under it (text over the game with little or no
    /// surface under it).
    #[allow(clippy::too_many_arguments)]
    pub fn text_shadowed(&mut self, x: f32, baseline: f32, text: &str, font: Font, rgb: Rgb, a: f32, shadow: f32) -> f32 {
        if shadow > 0.0 {
            let off = (font.px / 16.0).max(1.0);
            self.text(x + off, baseline + off, text, font, [0, 0, 0], a * shadow * 0.75);
            self.text(x, baseline + off, text, font, [0, 0, 0], a * shadow * 0.45);
        }
        self.text(x, baseline, text, font, rgb, a)
    }

    /// `text` cut with "…" to fit `room`.
    pub fn fitted(&mut self, text: &str, font: Font, room: f32) -> String {
        if self.measure(text, font) <= room {
            return text.to_owned();
        }
        let chars: Vec<char> = text.chars().collect();
        // Halving: the longest start that fits with the ellipsis.
        let (mut lo, mut hi) = (0usize, chars.len());
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let cut = chars[..mid].iter().collect::<String>().trim_end().to_owned() + "…";
            if self.measure(&cut, font) <= room {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        if lo == 0 {
            return String::new();
        }
        chars[..lo].iter().collect::<String>().trim_end().to_owned() + "…"
    }

    /// `text` broken into lines no wider than `room` (by words, or by characters for Chinese).
    pub fn wrap(&mut self, text: &str, font: Font, room: f32) -> Vec<String> {
        let mut lines = Vec::new();
        let mut line = String::new();
        let cjk = text.chars().any(|c| larp_core::i18n::char_width(c) > 1);
        let pieces: Vec<String> =
            if cjk { text.chars().map(String::from).collect() } else { text.split_whitespace().map(|w| format!("{w} ")).collect() };
        for p in pieces {
            let next = format!("{line}{p}");
            if !line.is_empty() && self.measure(next.trim_end(), font) > room {
                lines.push(line.trim_end().to_owned());
                line = p;
            } else {
                line = next;
            }
        }
        if !line.trim().is_empty() {
            lines.push(line.trim_end().to_owned());
        }
        lines
    }

    /// The picture as straight-alpha RGBA, for the overlay.
    pub fn finish(self) -> Vec<[u8; 4]> {
        self.px
            .into_iter()
            .map(|[r, g, b, a]| {
                if a == 0 {
                    return [0, 0, 0, 0];
                }
                let un = |c: u8| ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8;
                [un(r), un(g), un(b), a]
            })
            .collect()
    }
}

// ----------------------------------------------------------------------- text, by GDI

thread_local! {
    static GDI: RefCell<Option<Gdi>> = const { RefCell::new(None) };
}

/// The mask of `text` in `font`, drawn on this thread's GDI (kept: labels repeat).
fn mask(text: &str, font: Font, cjk: bool) -> Option<Rc<Mask>> {
    if text.is_empty() {
        return None;
    }
    GDI.with(|g| {
        let mut g = g.borrow_mut();
        if g.is_none() {
            *g = Gdi::new();
        }
        g.as_mut()?.cached(text, font, cjk)
    })
}

/// A memory DC with a 32-bit picture to draw text into, the fonts made so far, the families
/// Windows has, and the texts drawn so far.
struct Gdi {
    dc: windows_sys::Win32::Graphics::Gdi::HDC,
    bits: *mut u8,
    bitmap: windows_sys::Win32::Graphics::Gdi::HBITMAP,
    bw: u32,
    bh: u32,
    fonts: HashMap<(&'static str, u32, i32), windows_sys::Win32::Graphics::Gdi::HFONT>,
    /// Each family asked for and whether Windows gave it.
    found: HashMap<&'static str, bool>,
    cache: HashMap<(bool, Face, u32, i32, i32, bool, String), Rc<Mask>>,
}

impl Drop for Gdi {
    fn drop(&mut self) {
        use windows_sys::Win32::Graphics::Gdi::{DeleteDC, DeleteObject};
        // SAFETY: our DC, deleted first so that nothing of ours is selected into a live one,
        // then the bitmap and the fonts we made; none is used after.
        unsafe {
            DeleteDC(self.dc);
            DeleteObject(self.bitmap);
            for &f in self.fonts.values() {
                DeleteObject(f);
            }
        }
    }
}

/// How much larger than asked a text is drawn before it is averaged down.
const TIMES: u32 = 4;

impl Gdi {
    fn new() -> Option<Gdi> {
        use windows_sys::Win32::Graphics::Gdi::*;
        let (bw, bh) = (4096u32, 512u32);
        // SAFETY: a memory DC and a DIB section of our own, selected into it for its life.
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = bw as i32;
            bi.bmiHeader.biHeight = -(bh as i32);
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            bi.bmiHeader.biCompression = BI_RGB;
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            SelectObject(dc, bitmap);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, 0x00FF_FFFF);
            SetTextAlign(dc, TA_BASELINE | TA_LEFT);
            Some(Gdi {
                dc,
                bits: bits.cast(),
                bitmap,
                bw,
                bh,
                fonts: HashMap::new(),
                found: HashMap::new(),
                cache: HashMap::new(),
            })
        }
    }

    /// The family to ask Windows for: Segoe UI Variable's cut if Windows has it, else Segoe UI.
    fn family(&mut self, face: Face, cjk: bool) -> &'static str {
        if cjk {
            return "Microsoft YaHei UI";
        }
        let wanted = match face {
            Face::Text => "Segoe UI Variable Text",
            Face::Display => "Segoe UI Variable Display",
        };
        if !self.found.contains_key(wanted) {
            let got = self.select(wanted, 20, 400) && self.face_now() == wanted;
            self.found.insert(wanted, got);
        }
        if self.found[wanted] { wanted } else { "Segoe UI" }
    }

    /// The family of the font selected, as Windows names it.
    fn face_now(&self) -> String {
        use windows_sys::Win32::Graphics::Gdi::GetTextFaceW;
        let mut name = [0u16; 64];
        // SAFETY: our DC; the buffer and its length.
        let n = unsafe { GetTextFaceW(self.dc, name.len() as i32, name.as_mut_ptr()) };
        String::from_utf16_lossy(&name[..(n.max(0) as usize).min(name.len())]).trim_end_matches('\0').to_owned()
    }

    /// Selects `family` at `px` pixels (the em) and `weight`; false if it cannot be made.
    fn select(&mut self, family: &'static str, px: u32, weight: i32) -> bool {
        use windows_sys::Win32::Graphics::Gdi::*;
        let key = (family, px, weight);
        let font = match self.fonts.get(&key) {
            Some(&f) => f,
            None => {
                let name: Vec<u16> = family.encode_utf16().chain([0]).collect();
                // SAFETY: a plain font creation; kept for the thread's life.
                let f = unsafe {
                    CreateFontW(
                        -(px as i32),
                        0,
                        0,
                        0,
                        weight,
                        0,
                        0,
                        0,
                        u32::from(DEFAULT_CHARSET),
                        u32::from(OUT_TT_PRECIS),
                        u32::from(CLIP_DEFAULT_PRECIS),
                        u32::from(ANTIALIASED_QUALITY),
                        u32::from(VARIABLE_PITCH | FF_SWISS),
                        name.as_ptr(),
                    )
                };
                if f.is_null() {
                    return false;
                }
                self.fonts.insert(key, f);
                f
            }
        };
        // SAFETY: our DC and a font of ours.
        unsafe { SelectObject(self.dc, font) };
        true
    }

    fn cached(&mut self, text: &str, font: Font, cjk: bool) -> Option<Rc<Mask>> {
        let key = (cjk, font.face, (font.px * 4.0).round() as u32, font.weight, (font.track * 100.0).round() as i32, font.tabular, text.to_owned());
        if let Some(m) = self.cache.get(&key) {
            return Some(m.clone());
        }
        if self.cache.len() > 4000 {
            self.cache.clear();
        }
        let m = Rc::new(self.draw(text, font, cjk)?);
        self.cache.insert(key, m.clone());
        Some(m)
    }

    /// The width of one UTF-16 unit, or of a run of them, in the font selected.
    fn extent(&self, units: &[u16]) -> i32 {
        use windows_sys::Win32::Graphics::Gdi::GetTextExtentPoint32W;
        let mut sz = windows_sys::Win32::Foundation::SIZE::default();
        // SAFETY: our DC; the units and their count.
        unsafe { GetTextExtentPoint32W(self.dc, units.as_ptr(), units.len() as i32, &mut sz) };
        sz.cx.max(0)
    }

    /// Draws `text` large, white on black, and averages it down into its mask.
    fn draw(&mut self, text: &str, font: Font, cjk: bool) -> Option<Mask> {
        use windows_sys::Win32::Graphics::Gdi::*;
        let family = self.family(font.face, cjk);
        let wide: Vec<u16> = text.encode_utf16().collect();
        let px = font.px.max(1.0);
        // Large enough that the letters keep their shapes when averaged down, small enough to
        // fit the picture (a long line at 4K is drawn less large).
        let mut times = TIMES.min((self.bh / (px.ceil() as u32 * 2).max(1)).max(1));
        let (mut places, mut width, mut ascent, mut descent);
        loop {
            if !self.select(family, (px * times as f32).round() as u32, font.weight) {
                return None;
            }
            let extra = (font.track / 100.0 * px * times as f32).round() as i32;
            // SAFETY: our DC.
            unsafe { SetTextCharacterExtra(self.dc, extra) };
            let mut tm: TEXTMETRICW = unsafe { std::mem::zeroed() };
            // SAFETY: our DC with the font selected; the metrics are ours.
            unsafe { GetTextMetricsW(self.dc, &mut tm) };
            (ascent, descent) = (tm.tmAscent, tm.tmDescent);
            // Each unit's place: digits in cells of the widest digit's width (a figure that
            // changes keeps its size), the rest as the font sets them.
            let tab = font.tabular && wide.iter().any(|u| (0x30..=0x39).contains(u)) && !wide.iter().any(|u| (0xD800..0xE000).contains(u));
            if tab {
                let cell = (0x30u16..=0x39).map(|d| self.extent(&[d])).max().unwrap_or(0);
                let mut x = 0;
                let mut at = Vec::with_capacity(wide.len());
                for &u in &wide {
                    let own = self.extent(&[u]);
                    let room = if (0x30..=0x39).contains(&u) { cell + extra } else { own };
                    at.push(x + (room - own) / 2);
                    x += room;
                }
                (places, width) = (Some(at), x);
            } else {
                (places, width) = (None, self.extent(&wide));
            }
            // (The extra room after the last character is not the text's.)
            if extra > 0 && !wide.is_empty() {
                width -= extra;
            }
            let pad = 3 * times as i32;
            if times == 1 || (width + 2 * pad) as u32 <= self.bw {
                break;
            }
            times -= 1;
        }
        let pad = 3 * times as i32;
        let lw = ((width + 2 * pad).max(1) as u32).min(self.bw);
        let lh = ((ascent + descent + 2 * pad).max(1) as u32).min(self.bh);
        let base = pad + ascent;
        // SAFETY: our DC and its DIB's memory (bw x bh x 4 bytes), the string and its length.
        unsafe {
            for row in 0..lh {
                std::ptr::write_bytes(self.bits.add((row * self.bw * 4) as usize), 0, (lw * 4) as usize);
            }
            match &places {
                Some(at) => {
                    for (u, &x) in wide.iter().zip(at) {
                        TextOutW(self.dc, pad + x, base, u, 1);
                    }
                }
                None => {
                    TextOutW(self.dc, pad, base, wide.as_ptr(), wide.len() as i32);
                }
            }
            GdiFlush();
        }
        let (w, h) = (lw.div_ceil(times), lh.div_ceil(times));
        let mut sum = vec![0u32; (w * h) as usize];
        for row in 0..lh {
            // SAFETY: inside the DIB's rows drawn above.
            let src = unsafe { std::slice::from_raw_parts(self.bits.add((row * self.bw * 4) as usize), (lw * 4) as usize) };
            let out = &mut sum[((row / times) * w) as usize..][..w as usize];
            for col in 0..lw as usize {
                let p = &src[col * 4..col * 4 + 3];
                out[col / times as usize] += u32::from(p[0].max(p[1]).max(p[2]));
            }
        }
        let whole = (times * times * 255) as f32;
        // (Thin strokes averaged down look faint: lifted a little.)
        let cover = sum.iter().map(|&v| ((v as f32 / whole).powf(0.85) * 255.0).round() as u8).collect();
        let t = times as f32;
        Some(Mask { w, h, ascent: base as f32 / t, left: pad as f32 / t, advance: width as f32 / t, cover })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rounded_box_is_solid_inside_clear_outside_and_smooth_at_its_corner() {
        let mut c = Canvas::new(40, 40, false);
        c.round(4.0, 4.0, 36.0, 36.0, 8.0, WHITE, 1.0, 0.0);
        let px = c.finish();
        let at = |x: usize, y: usize| px[y * 40 + x][3];
        assert_eq!(at(20, 20), 255);
        assert_eq!(at(1, 1), 0);
        // The corner's pixel at the box's own corner is outside the rounding.
        assert_eq!(at(4, 4), 0);
        assert!(at(6, 6) > 0 && at(6, 6) < 255, "{}", at(6, 6));
    }

    #[test]
    fn text_is_drawn_and_measured_and_its_digits_keep_one_width() {
        let mut c = Canvas::new(200, 40, false);
        let f = Font::new(Face::Text, 15.0, 400);
        let w = c.measure("Settings", f);
        assert!(w > 30.0 && w < 120.0, "{w}");
        c.text(4.0, 28.0, "Settings", f, WHITE, 1.0);
        assert!(c.px.iter().any(|p| p[3] > 128));
        let t = Font::new(Face::Display, 40.0, 600).tabular();
        assert_eq!(c.measure("111", t), c.measure("888", t));
        assert!(c.fitted("a long line of text that does not fit", f, 60.0).ends_with('…'));
    }
}
