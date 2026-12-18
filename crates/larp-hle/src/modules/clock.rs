//! The title's wall clock, set for the bench (`LARP_BENCH_CLOCK=HH:MM`, off
//! by default): the title's local time starts at that hour and minute of the
//! current date and runs on at the normal rate.
//!
//! The title (its executable) reads the wall clock through
//! `GetSystemTimeAsFileTime`, `GetSystemTimePreciseAsFileTime`,
//! `GetSystemTime`, `GetLocalTime` (sysinfo API sets), `_time64` and
//! `_ftime64` (CRT time), `_Xtime_get_ticks` (`std::chrono::system_clock`)
//! and `GetDateFormatEx` / `GetTimeFormatEx` with no date given. Without this
//! switch all of them go straight to the host. With it, each adds one offset,
//! fixed at start, to the host's UTC: local time, UTC, CRT and file times stay
//! in step. Conversions of given values (`FileTimeToLocalFileTime`,
//! `_localtime64_s`, `_mktime64`, ...) stay the host's: they use the host's
//! time zone, which is what the shifted values were made with.
//!
//! Left alone: monotonic counters (`QueryPerformanceCounter`,
//! `GetTickCount64`, `_Query_perf_counter`, `MFGetSystemTime`), which pace
//! frames; times of files on disk; and the host side's own clock (log
//! stamps, save names, dstorage stamps), which never goes through here.

use std::sync::atomic::{AtomicI64, Ordering};

use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};

use crate::modules::files::host;
use crate::{HleModule, hle_export};

/// 100 ns ticks in a second, and in a day.
const TICKS_PER_SECOND: i64 = 10_000_000;
const TICKS_PER_DAY: i64 = 86_400 * TICKS_PER_SECOND;
/// 1601-01-01 to 1970-01-01 in 100 ns ticks.
const UNIX_EPOCH_TICKS: i64 = 116_444_736_000_000_000;

/// Added to every wall-clock reading the title makes (100 ns ticks).
static OFFSET: AtomicI64 = AtomicI64::new(0);

/// `LARP_BENCH_CLOCK=HH:MM` as minutes after midnight; `None` for unset,
/// empty, `0` or `off`, and (with a warning) for anything that is not a time.
fn wanted() -> Option<u32> {
    let value = std::env::var("LARP_BENCH_CLOCK").ok()?;
    let parsed = parse_clock(&value);
    if parsed.is_none() && !matches!(value.trim(), "" | "0" | "off") {
        tracing::warn!(value = %value.trim(), "LARP_BENCH_CLOCK: not a time (HH:MM, 00:00 to 23:59); the title's clock is the host's");
    }
    parsed
}

/// `HH:MM` (one or two digits of hour, two of minute) as minutes after midnight.
pub(crate) fn parse_clock(value: &str) -> Option<u32> {
    let (h, m) = value.trim().split_once(':')?;
    let digits = |s: &str, len: std::ops::RangeInclusive<usize>| {
        (len.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u32>().ok())
            .flatten()
    };
    let (h, m) = (digits(h, 1..=2)?, digits(m, 2..=2)?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// The shift that makes the local time `local_now` (100 ns ticks since
/// 1601-01-01 local, a midnight) read `minutes` after midnight of its own date.
pub(crate) fn offset_for(local_now: i64, minutes: u32) -> i64 {
    i64::from(minutes) * 60 * TICKS_PER_SECOND - local_now.rem_euclid(TICKS_PER_DAY)
}

fn ticks(ft: FILETIME) -> i64 {
    ((u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)) as i64
}

fn filetime(ticks: i64) -> FILETIME {
    let t = ticks as u64;
    FILETIME {
        dwLowDateTime: t as u32,
        dwHighDateTime: (t >> 32) as u32,
    }
}

fn host_precise_utc() -> i64 {
    let mut ft = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    host!("kernel32.dll", "GetSystemTimePreciseAsFileTime": extern "system" fn(*mut FILETIME))(&mut ft);
    ticks(ft)
}

fn host_local(utc: i64) -> i64 {
    let mut local = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let ok = host!("kernel32.dll", "FileTimeToLocalFileTime": extern "system" fn(*const FILETIME, *mut FILETIME) -> i32)(&filetime(utc), &mut local);
    if ok == 0 { utc } else { ticks(local) }
}

fn system_time(ticks: i64) -> SYSTEMTIME {
    let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    host!("kernel32.dll", "FileTimeToSystemTime": extern "system" fn(*const FILETIME, *mut SYSTEMTIME) -> i32)(&filetime(ticks), &mut st);
    st
}

/// The shifted UTC now (100 ns ticks since 1601).
fn now_utc() -> i64 {
    host_precise_utc() + OFFSET.load(Ordering::Relaxed)
}

#[allow(non_snake_case)]
extern "system" fn GetSystemTimeAsFileTime(out: *mut FILETIME) {
    let mut ft = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    host!("kernel32.dll", "GetSystemTimeAsFileTime": extern "system" fn(*mut FILETIME))(&mut ft);
    // SAFETY: the title passes a FILETIME to fill (4-byte aligned at best).
    unsafe { out.write_unaligned(filetime(ticks(ft) + OFFSET.load(Ordering::Relaxed))) };
}

#[allow(non_snake_case)]
extern "system" fn GetSystemTimePreciseAsFileTime(out: *mut FILETIME) {
    // SAFETY: as above.
    unsafe { out.write_unaligned(filetime(now_utc())) };
}

#[allow(non_snake_case)]
extern "system" fn GetSystemTime(out: *mut SYSTEMTIME) {
    // SAFETY: the title passes a SYSTEMTIME to fill.
    unsafe { out.write_unaligned(system_time(now_utc())) };
}

#[allow(non_snake_case)]
extern "system" fn GetLocalTime(out: *mut SYSTEMTIME) {
    // SAFETY: as above.
    unsafe { out.write_unaligned(system_time(host_local(now_utc()))) };
}

/// The shifted local time when the caller gives none (`NULL` date or time).
fn or_local_now(given: *const SYSTEMTIME, slot: &mut SYSTEMTIME) -> *const SYSTEMTIME {
    if given.is_null() {
        *slot = system_time(host_local(now_utc()));
        slot
    } else {
        given
    }
}

#[allow(non_snake_case)]
extern "system" fn GetDateFormatEx(
    locale: *const u16,
    flags: u32,
    date: *const SYSTEMTIME,
    format: *const u16,
    out: *mut u16,
    len: i32,
    calendar: *const u16,
) -> i32 {
    let mut now: SYSTEMTIME = unsafe { std::mem::zeroed() };
    let date = or_local_now(date, &mut now);
    host!("kernel32.dll", "GetDateFormatEx": extern "system" fn(*const u16, u32, *const SYSTEMTIME, *const u16, *mut u16, i32, *const u16) -> i32)(
        locale, flags, date, format, out, len, calendar,
    )
}

#[allow(non_snake_case)]
extern "system" fn GetTimeFormatEx(
    locale: *const u16,
    flags: u32,
    time: *const SYSTEMTIME,
    format: *const u16,
    out: *mut u16,
    len: i32,
) -> i32 {
    let mut now: SYSTEMTIME = unsafe { std::mem::zeroed() };
    let time = or_local_now(time, &mut now);
    host!("kernel32.dll", "GetTimeFormatEx": extern "system" fn(*const u16, u32, *const SYSTEMTIME, *const u16, *mut u16, i32) -> i32)(
        locale, flags, time, format, out, len,
    )
}

/// `time_t _time64(time_t*)`: seconds since 1970 (UTC).
extern "C" fn _time64(out: *mut i64) -> i64 {
    let seconds = (now_utc() - UNIX_EPOCH_TICKS).div_euclid(TICKS_PER_SECOND);
    if !out.is_null() {
        // SAFETY: the title passes a time_t to fill, or NULL.
        unsafe { out.write_unaligned(seconds) };
    }
    seconds
}

/// `struct __timeb64 { time_t time; unsigned short millitm; short timezone; short dstflag; }`.
#[repr(C)]
struct Timeb64 {
    time: i64,
    millitm: u16,
    timezone: i16,
    dstflag: i16,
}

/// `void _ftime64(struct __timeb64*)`: the host's zone fields, the shifted time.
extern "C" fn _ftime64(out: *mut Timeb64) {
    host!("ucrtbase.dll", "_ftime64": extern "C" fn(*mut Timeb64))(out);
    let since = now_utc() - UNIX_EPOCH_TICKS;
    // SAFETY: the title passes a __timeb64 to fill; the host just filled it.
    unsafe {
        (*out).time = since.div_euclid(TICKS_PER_SECOND);
        (*out).millitm = (since.rem_euclid(TICKS_PER_SECOND) / 10_000) as u16;
    }
}

/// `long long _Xtime_get_ticks()`: `std::chrono::system_clock`, 100 ns since 1970.
#[allow(non_snake_case)]
extern "C" fn _Xtime_get_ticks() -> i64 {
    host!("msvcp140.dll", "_Xtime_get_ticks": extern "C" fn() -> i64)()
        + OFFSET.load(Ordering::Relaxed)
}

/// The module when `LARP_BENCH_CLOCK` sets a time; `None` (the host's clock,
/// nothing bound here) otherwise.
pub(crate) fn module() -> Option<HleModule> {
    let minutes = wanted()?;
    let local_now = host_local(host_precise_utc());
    let offset = offset_for(local_now, minutes);
    OFFSET.store(offset, Ordering::Relaxed);
    let start = system_time(local_now + offset);
    tracing::info!(
        "LARP_BENCH_CLOCK: the title's clock starts at {:04}-{:02}-{:02} {:02}:{:02} local ({:+.2} h from the host's)",
        start.wYear,
        start.wMonth,
        start.wDay,
        start.wHour,
        start.wMinute,
        offset as f64 / (3600.0 * TICKS_PER_SECOND as f64),
    );
    Some(HleModule {
        name: "clock",
        dlls: &[
            "kernel32.dll",
            "kernelbase.dll",
            "api-ms-win-core-sysinfo-*",
            "api-ms-win-core-datetime-*",
            "ucrtbase.dll",
            "api-ms-win-crt-time-*",
            "msvcp140.dll",
        ],
        exports: vec![
            hle_export!(GetSystemTimeAsFileTime),
            hle_export!(GetSystemTimePreciseAsFileTime),
            hle_export!(GetSystemTime),
            hle_export!(GetLocalTime),
            hle_export!(GetDateFormatEx),
            hle_export!(GetTimeFormatEx),
            hle_export!(_time64),
            hle_export!(_ftime64),
            hle_export!(_Xtime_get_ticks),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 3600 * TICKS_PER_SECOND;
    const MINUTE: i64 = 60 * TICKS_PER_SECOND;
    /// 2026-12-18 00:00 (days since 1601-01-01 times a day).
    const DEC_18: i64 = 155_579 * TICKS_PER_DAY;

    #[test]
    fn times_parse_as_minutes_after_midnight() {
        assert_eq!(parse_clock("13:00"), Some(13 * 60));
        assert_eq!(parse_clock("7:05"), Some(7 * 60 + 5));
        assert_eq!(parse_clock("07:05"), Some(7 * 60 + 5));
        assert_eq!(parse_clock("00:00"), Some(0));
        assert_eq!(parse_clock("23:59"), Some(23 * 60 + 59));
        // cmd keeps the space in `set LARP_BENCH_CLOCK=13:00 && ...`.
        assert_eq!(parse_clock(" 13:00 \r\n"), Some(13 * 60));
        for bad in ["", "0", "off", "24:00", "12:60", "13", "13:0", "13:000", "-1:00", "+1:00", "1:2:3", "ab:cd", "13 :00"] {
            assert_eq!(parse_clock(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_shift_lands_on_the_wanted_time_of_the_same_date() {
        for (now, wanted) in [
            (DEC_18 + 20 * HOUR + 7 * MINUTE + 3 * TICKS_PER_SECOND + 1234, 13 * 60),
            (DEC_18 + 6 * HOUR, 13 * 60),
            (DEC_18 + 13 * HOUR, 13 * 60),
            // Just before midnight to just after it: back almost a day, same date.
            (DEC_18 + 24 * HOUR - 1, 0),
            // Just after midnight to the day's last minute: on almost a day, same date.
            (DEC_18 + 1, 23 * 60 + 59),
        ] {
            let shifted = now + offset_for(now, wanted);
            assert_eq!(shifted.div_euclid(TICKS_PER_DAY), DEC_18 / TICKS_PER_DAY, "date kept for {now} -> {wanted}");
            assert_eq!(shifted.rem_euclid(TICKS_PER_DAY), i64::from(wanted) * MINUTE, "time of day for {now} -> {wanted}");
        }
    }

    #[test]
    fn the_shifted_clock_runs_on_past_midnight() {
        let start = DEC_18 + 19 * HOUR + 50 * MINUTE;
        let offset = offset_for(start, 23 * 60 + 59);
        // Two minutes of play later: 00:01 the next day.
        let later = start + 2 * MINUTE + offset;
        assert_eq!(later.div_euclid(TICKS_PER_DAY), DEC_18 / TICKS_PER_DAY + 1);
        assert_eq!(later.rem_euclid(TICKS_PER_DAY), MINUTE);
        // The offset is fixed: elapsed time is the host's, to the tick.
        assert_eq!((start + 12_345 + offset) - (start + offset), 12_345);
    }

    #[test]
    fn filetimes_round_trip_through_the_two_halves() {
        for t in [0, 1, DEC_18 + 13 * HOUR + 1, i64::from(u32::MAX) + 7] {
            assert_eq!(ticks(filetime(t)), t);
        }
    }
}
