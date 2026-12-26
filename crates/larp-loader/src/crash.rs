//! Names the faulting code when title code crashes.
//!
//! A vectored handler sees every exception first, so it only prints the
//! kinds that end a process (access violations and the like, and
//! breakpoints: titles assert with `int3`, fatal without a debugger) as
//! first-chance, since a handler may still take them (ntdll's loader does
//! with its own probes). What nobody handles, of any kind (an uncaught C++
//! exception too), is reported from the unhandled-exception filter
//! (`report_unhandled`, which the runtime calls ahead of the title's own)
//! and appended to the crash log, with the title's last debug output, which
//! often states the reason. Panics of ours go to the crash log too.

use std::ffi::c_void;
use std::fmt::{self, Write as _};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{
    CloseHandle, EXCEPTION_ACCESS_VIOLATION, EXCEPTION_BREAKPOINT, EXCEPTION_ILLEGAL_INSTRUCTION,
    EXCEPTION_INT_DIVIDE_BY_ZERO, EXCEPTION_PRIV_INSTRUCTION, EXCEPTION_STACK_OVERFLOW, HMODULE,
};

use windows_sys::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, CONTEXT, EXCEPTION_POINTERS, IMAGE_RUNTIME_FUNCTION_ENTRY, M128A, RtlLookupFunctionEntry,
    RtlVirtualUnwind, SetUnhandledExceptionFilter, UNW_FLAG_NHANDLER,
};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleFileNameW, GetModuleHandleExW,
};
use windows_sys::Win32::System::Threading::GetCurrentThreadStackLimits;

const EXCEPTION_CONTINUE_SEARCH: i32 = 0;
/// Frames listed per report.
pub(crate) const MAX_FRAMES: usize = 40;

/// Text formatted into fixed storage, for the exception handlers: the
/// faulting thread may hold the heap's lock or have left the heap broken,
/// so nothing a report does allocates (the idea of VODKA 3f1f5ef, by
/// skuza-oss). A write past the end keeps the longest prefix of whole
/// characters and fails; the report goes on with the text cut short.
pub(crate) struct Text<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> Text<N> {
    pub(crate) const fn new() -> Self {
        Self { bytes: [0; N], len: 0 }
    }

    pub(crate) fn as_str(&self) -> &str {
        // Only whole characters are copied in (`write_str`): this never fails.
        std::str::from_utf8(&self.bytes[..self.len]).unwrap_or_default()
    }
}

impl<const N: usize> fmt::Write for Text<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let mut n = s.len().min(N - self.len);
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        self.bytes[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        if n == s.len() { Ok(()) } else { Err(fmt::Error) }
    }
}

impl<const N: usize> fmt::Display for Text<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl<const N: usize> From<&str> for Text<N> {
    fn from(value: &str) -> Self {
        let mut text = Self::new();
        let _ = text.write_str(value);
        text
    }
}

/// `format!` into a [`Text`] of `$size` bytes.
macro_rules! fixed {
    ($size:expr, $($args:tt)*) => {{
        let mut text = Text::<$size>::new();
        let _ = write!(text, $($args)*);
        text
    }};
}

/// The longest line of a report: the first, with the exception's detail.
const LINE: usize = 1536;
/// A place in the code: `module+0xoffset`.
const PLACE: usize = 320;
/// A frame's line: its number and place.
const FRAME: usize = PLACE + 8;
/// What [`memory_at`] says: the protection and the module.
const MEMORY: usize = PLACE + 64;

/// The crash log's NT path (`\??\C:\...`), made at [`log_crashes_to`]: the
/// handlers open the log with it through `NtCreateFile`, which allocates
/// nothing in the process (`CreateFileW` makes the NT form of a path on the
/// heap).
static LOG: std::sync::OnceLock<Vec<u16>> = std::sync::OnceLock::new();

/// The calls the handlers make, declared here (raw-dylib: no import library).
mod raw {
    use std::ffi::c_void;

    #[repr(C)]
    pub(super) struct UnicodeString {
        pub(super) length: u16,
        pub(super) maximum_length: u16,
        pub(super) buffer: *const u16,
    }

    #[repr(C)]
    pub(super) struct ObjectAttributes {
        pub(super) length: u32,
        pub(super) root_directory: *mut c_void,
        pub(super) object_name: *const UnicodeString,
        pub(super) attributes: u32,
        pub(super) security_descriptor: *const c_void,
        pub(super) security_quality_of_service: *const c_void,
    }

    #[repr(C)]
    pub(super) struct IoStatusBlock {
        pub(super) status: usize,
        pub(super) information: usize,
    }

    pub(super) const OBJ_CASE_INSENSITIVE: u32 = 0x40;
    /// `FILE_GENERIC_WRITE` without `FILE_WRITE_DATA`: every write goes to
    /// the end of the file, as std's append mode opens it.
    pub(super) const APPEND_ACCESS: u32 = 0x0012_0116 & !0x2;
    pub(super) const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
    pub(super) const SHARE_ALL: u32 = 0x7;
    pub(super) const FILE_OPEN_IF: u32 = 3;
    pub(super) const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x20;
    pub(super) const FILE_NON_DIRECTORY_FILE: u32 = 0x40;

    #[link(name = "ntdll", kind = "raw-dylib")]
    unsafe extern "system" {
        pub(super) fn NtCreateFile(
            handle: *mut *mut c_void,
            access: u32,
            attributes: *const ObjectAttributes,
            io: *mut IoStatusBlock,
            allocation_size: *const i64,
            file_attributes: u32,
            share: u32,
            disposition: u32,
            options: u32,
            ea: *const c_void,
            ea_length: u32,
        ) -> i32;
    }

    #[link(name = "kernel32", kind = "raw-dylib")]
    unsafe extern "system" {
        pub(super) fn WriteFile(
            handle: *mut c_void,
            buffer: *const u8,
            size: u32,
            written: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
    }
}

/// The NT form of `path`, made absolute: `\??\C:\...`, `\??\UNC\server\...`.
fn nt_path(path: &std::path::Path) -> Option<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let path: Vec<u16> = std::path::absolute(path).ok()?.as_os_str().encode_wide().collect();
    let wide = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let mut nt = wide(r"\??\");
    if let Some(rest) = path.strip_prefix(&wide(r"\\?\")[..]).or_else(|| path.strip_prefix(&wide(r"\\.\")[..])) {
        nt.extend_from_slice(rest);
    } else if let Some(rest) = path.strip_prefix(&wide(r"\\")[..]) {
        nt.extend_from_slice(&wide(r"UNC\"));
        nt.extend_from_slice(rest);
    } else {
        nt.extend_from_slice(&path);
    }
    (nt.len() * 2 <= usize::from(u16::MAX)).then_some(nt)
}

/// Writes all of `bytes` to `handle` with `WriteFile`: no lock, no
/// allocation. Stops at the first failure (a closed pipe, a full disk).
fn write_handle(handle: *mut c_void, mut bytes: &[u8]) {
    while !bytes.is_empty() {
        let mut written = 0u32;
        let n = bytes.len().min(u32::MAX as usize) as u32;
        // SAFETY: `bytes` lives through the synchronous write; a bad handle
        // fails the call.
        let ok = unsafe { raw::WriteFile(handle, bytes.as_ptr(), n, &mut written, null_mut()) };
        if ok == 0 || written == 0 {
            return;
        }
        bytes = &bytes[written as usize..];
    }
}

/// A line to the process's stderr, through its handle: Rust's stderr lock
/// may be held by the thread that faulted, or by one that waits on it.
fn stderr_line(line: &str) {
    use std::os::windows::io::AsRawHandle;
    let handle = std::io::stderr().as_raw_handle();
    write_handle(handle, line.as_bytes());
    write_handle(handle, b"\n");
}

/// The crash log, open to append (made if missing) for one report.
struct LogFile(*mut c_void);

impl LogFile {
    /// Opens it by its NT path ([`LOG`]): nothing allocated.
    fn open() -> Option<Self> {
        Self::open_at(LOG.get()?)
    }

    /// Opens the file of NT path `path` ([`nt_path`]).
    fn open_at(path: &[u16]) -> Option<Self> {
        let bytes = (path.len() * 2) as u16;
        let name = raw::UnicodeString { length: bytes, maximum_length: bytes, buffer: path.as_ptr() };
        let attributes = raw::ObjectAttributes {
            length: size_of::<raw::ObjectAttributes>() as u32,
            root_directory: null_mut(),
            object_name: &name,
            attributes: raw::OBJ_CASE_INSENSITIVE,
            security_descriptor: std::ptr::null(),
            security_quality_of_service: std::ptr::null(),
        };
        let mut io = raw::IoStatusBlock { status: 0, information: 0 };
        let mut handle = null_mut();
        // SAFETY: every pointer is to a live local or to `path`, which
        // outlives the call.
        let status = unsafe {
            raw::NtCreateFile(
                &mut handle,
                raw::APPEND_ACCESS,
                &attributes,
                &mut io,
                std::ptr::null(),
                raw::FILE_ATTRIBUTE_NORMAL,
                raw::SHARE_ALL,
                raw::FILE_OPEN_IF,
                raw::FILE_SYNCHRONOUS_IO_NONALERT | raw::FILE_NON_DIRECTORY_FILE,
                std::ptr::null(),
                0,
            )
        };
        (status >= 0 && !handle.is_null()).then_some(Self(handle))
    }

    fn write(&self, bytes: &[u8]) {
        write_handle(self.0, bytes);
    }

    fn line(&self, line: &str) {
        self.write(line.as_bytes());
        self.write(b"\n");
    }

    /// Each entry's first line.
    fn header(&self) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        self.write(fixed!(64, "unix time {now}, process {}\n", std::process::id()).as_str().as_bytes());
    }
}

impl Drop for LogFile {
    fn drop(&mut self) {
        // SAFETY: the handle `open` made, closed once.
        unsafe { CloseHandle(self.0) };
    }
}

/// Also appends every unhandled-exception report and panic to `file`, so a
/// crash can be read after the console is gone.
pub fn log_crashes_to(file: std::path::PathBuf) {
    let Some(path) = nt_path(&file) else {
        eprintln!("larp: crash log {}: no NT path for it; crashes are only printed", file.display());
        return;
    };
    if LOG.set(path).is_ok() {
        let print = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            print(info);
            append_to_log(&format!(
                "larp: panic on thread {:?}: {info}\n{}",
                std::thread::current().name().unwrap_or("?"),
                title_output()
            ));
        }));
    }
}

/// What the faulting thread was doing, asked of the layer at a report
/// ([`note_crashing_thread`]).
static THREAD_NOTE: std::sync::OnceLock<ThreadNote> = std::sync::OnceLock::new();

/// A layer's note of what the faulting thread was doing: it gives the text,
/// if there is any, to `say`, borrowed (a fault handler allocates nothing).
pub type ThreadNote = fn(say: &mut dyn FnMut(&str));

/// `note` says, on the faulting thread, what that thread was doing (the
/// pipeline it was making in a driver's compiler, whose frames have no
/// names); its line follows the frames of every report. Ported from Darner
/// d085413c (trustno1-coder, 2026-12-14, GPL-3.0-or-later): the next RX 9000
/// (or other) compiler crash names its shader.
pub fn note_crashing_thread(note: ThreadNote) {
    let _ = THREAD_NOTE.set(note);
}

/// The report's line of [`note_crashing_thread`]'s note, if it says something.
fn thread_note_line(note: &str) -> Option<Text<LINE>> {
    (!note.is_empty()).then(|| fixed!(LINE, "  this thread was making: {note}"))
}

/// Appends a failure that is not an exception (the host GPU's) to the crash
/// log, with the title's last debug output, and prints it.
pub fn log_crash(text: &str) {
    let text = format!("{text}
{}", title_output());
    eprint!("{text}");
    append_to_log(&text);
}

/// Appends an entry to the crash log (outside the handlers: a panic, a
/// failure of the host's).
fn append_to_log(text: &str) {
    let Some(file) = LogFile::open() else { return };
    file.header();
    file.write(text.as_bytes());
    file.write(b"\n");
}

/// The title's last lines of debug output, kept for crash reports.
static SAID: std::sync::Mutex<std::collections::VecDeque<String>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());
const SAID_LINES: usize = 8;

/// Keeps a line of the title's debug output for the next crash report.
pub fn note_title_output(line: &str) {
    if line.is_empty() {
        return;
    }
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.len() == SAID_LINES {
        said.pop_front();
    }
    said.push_back(line.to_owned());
}

/// The kept lines, one per report line; nothing if another thread holds
/// them (it may be the one that faulted).
fn title_output() -> String {
    let Ok(said) = SAID.try_lock() else {
        return String::new();
    };
    said.iter().map(|l| format!("  title said: {l}\n")).collect()
}

/// Installs the handlers; call once before running title code.
pub fn report_crashes() {
    unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the system passes the exception being dispatched.
        unsafe { report_unhandled(info) };
        EXCEPTION_CONTINUE_SEARCH
    }
    // SAFETY: registers handlers that only read the exception they are
    // given; the title's own filter, once it sets one, takes the place of
    // ours and calls `report_unhandled` first.
    unsafe {
        AddVectoredExceptionHandler(0, Some(handler));
        SetUnhandledExceptionFilter(Some(filter));
    }
    #[cfg(feature = "diagnostics")]
    crate::tls_watch::install();
}

/// What the vectored handler reports as it happens.
const FATAL: [i32; 6] = [
    EXCEPTION_ACCESS_VIOLATION,
    EXCEPTION_ILLEGAL_INSTRUCTION,
    EXCEPTION_PRIV_INSTRUCTION,
    EXCEPTION_INT_DIVIDE_BY_ZERO,
    EXCEPTION_STACK_OVERFLOW,
    EXCEPTION_BREAKPOINT,
];

/// Console CPUs are Zen 2: titles use AMD-only instructions Intel CPUs
/// lack. Does their job instead: `clzero` (`0f 01 fc`) zeroes the 64-byte
/// line at `rax`; `monitorx`/`mwaitx` (`0f 01 fa`/`fb`) are wait hints, so
/// a spin loop around them works with mwaitx as a yield.
unsafe fn emulate_amd_only(info: *mut EXCEPTION_POINTERS) -> bool {
    // SAFETY: the system passes valid exception pointers; the faulting
    // instruction's bytes are readable, as the CPU just fetched them.
    unsafe {
        let record = &*(*info).ExceptionRecord;
        let context = &mut *(*info).ContextRecord;
        if record.ExceptionCode != EXCEPTION_ILLEGAL_INSTRUCTION {
            return false;
        }
        let code = context.Rip as *const u8;
        match code.cast::<[u8; 3]>().read_unaligned() {
            [0x0f, 0x01, 0xfc] => ((context.Rax & !63) as *mut u8).write_bytes(0, 64),
            [0x0f, 0x01, 0xfa] => {}
            [0x0f, 0x01, 0xfb] => std::thread::yield_now(),
            _ => {
                // Only bytes inside the faulting instruction's page are read: the next page may
                // not be mapped.
                let room = 0x1000 - (context.Rip as usize & 0xfff);
                let mut bytes = [0u8; 32];
                let n = room.min(bytes.len());
                std::ptr::copy_nonoverlapping(code, bytes.as_mut_ptr(), n);
                if let Some(pass) = clwb_loop(&bytes[..n]) {
                    // A whole write-back loop in one exception (see `clwb_loop`).
                    let limit = *gpr(context, pass.limit);
                    let base = gpr(context, pass.base);
                    *base = if *base <= limit {
                        base.wrapping_add(((limit - *base) / 64 + 1).wrapping_mul(64))
                    } else {
                        base.wrapping_add(64)
                    };
                    let flags = cmp_flags(*base, limit);
                    context.EFlags = context.EFlags & !CMP_FLAGS | flags;
                    context.Rip += pass.len as u64;
                    return true;
                }
                if n >= 15
                    && let Some(len) = clwb_len(bytes[..15].try_into().unwrap_or([0; 15]))
                {
                    // A write-back hint: the PC's memory is coherent, so it has nothing to do.
                    context.Rip += len as u64;
                    return true;
                }
                let Some(len) = sse4a(code, &mut context.Anonymous.FltSave.XmmRegisters) else {
                    return false;
                };
                context.Rip += len as u64;
                return true;
            }
        }
        context.Rip += 3;
    }
    true
}

/// `clwb m8` (`66 [rex] 0f ae /6`, a memory operand), which Intel CPUs before
/// Ice Lake lack: its length, or `None` for any other instruction.
fn clwb_len(code: [u8; 15]) -> Option<usize> {
    let at = if code[1] & 0xf0 == 0x40 { 2 } else { 1 };
    if code[0] != 0x66 || code[at] != 0x0f || code[at + 1] != 0xae {
        return None;
    }
    let modrm = code[at + 2];
    let (mode, rm) = (modrm >> 6, modrm & 7);
    if mode == 3 || (modrm >> 3) & 7 != 6 {
        return None;
    }
    let mut len = at + 3;
    let mut base = rm;
    if rm == 4 {
        base = code[len] & 7;
        len += 1;
    }
    len += match mode {
        0 if rm == 5 || (rm == 4 && base == 5) => 4,
        1 => 1,
        2 => 4,
        _ => 0,
    };
    Some(len)
}

/// A `clwb` write-back loop as the title's compilers build it, one cache line a
/// pass (`base` and `limit` any registers):
///
/// ```text
/// top: clwb [base]
///      add  base, 0x40
///      cmp  base, limit
///      jbe  top
/// ```
///
/// An exception costs about a microsecond and the title writes back whole
/// buffers this way while it loads, so the loop is done in one: `clwb` has
/// nothing to do on the PC, `base` ends past `limit` as the last pass leaves it.
struct ClwbLoop {
    base: u8,
    limit: u8,
    /// Bytes from `clwb` to the instruction after `jbe`.
    len: usize,
}

fn clwb_loop(code: &[u8]) -> Option<ClwbLoop> {
    // clwb [base]: 66 [40|41] 0f ae, ModRM mod 00, reg 6, no SIB or displacement.
    let (rex, at) = match code.get(1)? {
        0x40 | 0x41 => (code[1], 2),
        _ => (0, 1),
    };
    if *code.first()? != 0x66 || code.get(at..at + 2)? != [0x0f, 0xae] {
        return None;
    }
    let modrm = *code.get(at + 2)?;
    let rm = modrm & 7;
    if modrm >> 6 != 0 || (modrm >> 3) & 7 != 6 || rm == 4 || rm == 5 {
        return None;
    }
    let base = rm | (rex & 1) << 3;
    // add base, 0x40: REX.W(+B) 83 /0 ib.
    let add = at + 3;
    if *code.get(add..add + 4)? != [0x48 | base >> 3, 0x83, 0xc0 | (base & 7), 0x40] {
        return None;
    }
    // cmp base, limit: REX.W 39 /r with base in r/m.
    let cmp = add + 4;
    let &[cmp_rex @ 0x48..=0x4f, 0x39, cmp_modrm] = code.get(cmp..cmp + 3)? else {
        return None;
    };
    if cmp_modrm >> 6 != 3 || (cmp_modrm & 7 | (cmp_rex & 1) << 3) != base {
        return None;
    }
    let limit = (cmp_modrm >> 3) & 7 | (cmp_rex & 4) << 1;
    // jbe top.
    let jump = cmp + 3;
    let len = jump + 2;
    if *code.get(jump)? != 0x76 || i64::from(*code.get(jump + 1)? as i8) != -(len as i64) {
        return None;
    }
    (limit != base).then_some(ClwbLoop { base, limit, len })
}

/// The general register numbered `n` as instructions encode it.
fn gpr(context: &mut CONTEXT, n: u8) -> &mut u64 {
    match n & 15 {
        0 => &mut context.Rax,
        1 => &mut context.Rcx,
        2 => &mut context.Rdx,
        3 => &mut context.Rbx,
        4 => &mut context.Rsp,
        5 => &mut context.Rbp,
        6 => &mut context.Rsi,
        7 => &mut context.Rdi,
        8 => &mut context.R8,
        9 => &mut context.R9,
        10 => &mut context.R10,
        11 => &mut context.R11,
        12 => &mut context.R12,
        13 => &mut context.R13,
        14 => &mut context.R14,
        _ => &mut context.R15,
    }
}

/// The status flags `cmp a, b` leaves (CF, PF, AF, ZF, SF, OF) as `EFLAGS` bits.
fn cmp_flags(a: u64, b: u64) -> u32 {
    let r = a.wrapping_sub(b);
    u32::from(a < b)
        | u32::from((r as u8).count_ones().is_multiple_of(2)) << 2
        | (((a ^ b ^ r) >> 4) as u32 & 1) << 4
        | u32::from(r == 0) << 6
        | ((r >> 63) as u32) << 7
        | ((((a ^ b) & (a ^ r)) >> 63) as u32) << 11
}
const CMP_FLAGS: u32 = 0x8d5;

/// SSE4a's `extrq`/`insertq` (register forms, the only ones there are) on
/// the saved XMM registers; returns the instruction's length.
unsafe fn sse4a(code: *const u8, xmm: &mut [M128A; 16]) -> Option<usize> {
    // SAFETY: the caller's code bytes are readable up to the instruction's end.
    let b = |i: usize| unsafe { code.add(i).read() };
    let prefix = b(0);
    let (rex, at) = if b(1) & 0xf0 == 0x40 {
        (b(1), 2)
    } else {
        (0, 1)
    };
    if !matches!(prefix, 0x66 | 0xf2) || b(at) != 0x0f || !matches!(b(at + 1), 0x78 | 0x79) {
        return None;
    }
    let modrm = b(at + 2);
    if modrm >> 6 != 3 {
        return None;
    }
    let dst = usize::from((modrm >> 3) & 7 | (rex & 4) << 1);
    let src = usize::from(modrm & 7 | (rex & 1) << 3);
    let immediate = b(at + 1) == 0x78;
    let (fields, len) = if immediate {
        ((b(at + 3), b(at + 4)), at + 5)
    } else {
        // extrq reads its fields from src's low half, insertq from its high.
        let f = if prefix == 0x66 { xmm[src].Low } else { xmm[src].High as u64 };
        ((f as u8, (f >> 8) as u8), at + 3)
    };
    let (n, at_bit) = (u32::from(fields.0 & 63), u32::from(fields.1 & 63));
    let bits = if n == 0 { 64 } else { n };
    let mask = if bits == 64 { u64::MAX } else { (1u64 << bits) - 1 };
    if prefix == 0x66 {
        // extrq: register form takes its fields from src, works on dst.
        if immediate && (modrm >> 3) & 7 != 0 {
            return None;
        }
        let target = if immediate { src } else { dst };
        xmm[target].Low = (xmm[target].Low >> at_bit) & mask;
    } else {
        let value = (xmm[src].Low & mask) << at_bit;
        xmm[dst].Low = xmm[dst].Low & !(mask << at_bit) | value;
    }
    Some(len)
}

/// Title `int3`s that are only a break for a debugger, after which the title's own code
/// returns as if nothing happened, stepped over as a debugger would (ported from Darner
/// ab62c47). `b99f876b74d4a77f+0x2279daa`: when three or more frames in a row were slow
/// and none of the jobs it lists explains it, the frame-stall watchdog breaks, then jumps
/// to its normal return (`int3; jmp short`). Cards short of memory stall that way while
/// streaming is refused, and players on 6 and 8 GB cards ended there with 0x80000003.
const ALWAYS_STEPPED_OVER: [(&str, &str); 1] = [("larp-image-b99f876b74d4a77f", "+0x2279daa")];

/// Whether `site` (`module+0xoffset`, [`module_of`]) is one of [`ALWAYS_STEPPED_OVER`],
/// with the short jump after its `int3` (`next`) that makes it only a break.
fn always_stepped_over(site: &str, next: u8) -> bool {
    next == 0xeb && ALWAYS_STEPPED_OVER.iter().any(|(image, offset)| site.starts_with(image) && site.ends_with(offset))
}

/// `buf.len()` bytes of this process from `at`, through the kernel, which refuses a page
/// that cannot be read instead of faulting: whether all of them were read.
fn read_own_memory(at: u64, buf: &mut [u8]) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut read = 0usize;
    // SAFETY: a read into our own buffer of its length; the kernel checks the source.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, buf.as_mut_ptr().cast(), buf.len(), &mut read) } != 0;
    ok && read == buf.len()
}

/// Steps over an [`ALWAYS_STEPPED_OVER`] break: whether it was one. Logged once a site.
///
/// # Safety
/// `info` is the exception pointers the system passed to the handler.
unsafe fn step_over_known_break(info: *mut EXCEPTION_POINTERS) -> bool {
    // SAFETY: the system passes valid exception pointers.
    let (record, context) = unsafe { (&*(*info).ExceptionRecord, &mut *(*info).ContextRecord) };
    if record.ExceptionCode != EXCEPTION_BREAKPOINT {
        return false;
    }
    let at = record.ExceptionAddress as usize;
    let mut code = [0u8; 2];
    if !read_own_memory(at as u64, &mut code) || code[0] != 0xcc {
        return false;
    }
    let Some(site) = module_of(at) else { return false };
    if !always_stepped_over(site.as_str(), code[1]) {
        return false;
    }
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
        tracing::warn!(site = site.as_str(), "the title's frame-stall break (int3) was stepped over, as a debugger would");
    }
    context.Rip = at as u64 + 1;
    true
}

unsafe extern "system" fn handler(info: *mut EXCEPTION_POINTERS) -> i32 {
    if info.is_null() {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    // SAFETY: the system passes a valid EXCEPTION_POINTERS structure.
    let pointers = unsafe { &*info };
    if pointers.ExceptionRecord.is_null() || pointers.ContextRecord.is_null() {
        return EXCEPTION_CONTINUE_SEARCH;
    }

    // an instruction of the console's CPU this one lacks: emulated, the title goes on
    // SAFETY: the system passed a non-null exception record above.
    if unsafe { (*pointers.ExceptionRecord).ExceptionCode } == EXCEPTION_ILLEGAL_INSTRUCTION {
        // SAFETY: the faulting thread's context, for the exception being dispatched.
        let r = unsafe { crate::console_insn::emulate(&mut *(*info).ContextRecord) };
        if r != 0 {
            return r;
        }
    }
    // SAFETY: the system passes valid exception pointers.
    if unsafe { emulate_amd_only(info) } {
        return -1; // EXCEPTION_CONTINUE_EXECUTION
    }
    // SAFETY: as above.
    if unsafe { step_over_known_break(info) } {
        return -1; // EXCEPTION_CONTINUE_EXECUTION
    }
    // SAFETY: as above.
    if FATAL.contains(&unsafe { (*(*info).ExceptionRecord).ExceptionCode }) {
        // SAFETY: as above.
        unsafe { report("first-chance exception", info, false) };
        // SAFETY: as above.
        if unsafe { code_is_gone(&*info) } {
            // The game is closing with mods: the thread stops here. Returns at once in every other case.
            larp_core::leaving::fault();
        }
        // SAFETY: as above.
        if unsafe { writes_zero(&*(*info).ExceptionRecord) } && stacks_at_kill() {
            crate::stacks::dump_stacks();
        }
    }
    EXCEPTION_CONTINUE_SEARCH
}

/// A thread went on in a library that is not mapped any more: it slept or waited in there. Such a stack
/// cannot be walked, since the unwind tables went with the code; Windows finds no handler and ends the
/// process without asking the unhandled-exception filter ([`report_unhandled`]). A call to a bad
/// address is not that: its return address lies on top of the stack, and the caller may have a handler
/// (a script loader guards what it calls that way).
///
/// # Safety
/// `info` holds the record and context of an exception being dispatched.
unsafe fn code_is_gone(info: &EXCEPTION_POINTERS) -> bool {
    // SAFETY: the caller's promise.
    let (record, context) = unsafe { (&*info.ExceptionRecord, &*info.ContextRecord) };
    const EXECUTE: usize = 8;
    let mut top = [0u8; 8];
    record.ExceptionCode == EXCEPTION_ACCESS_VIOLATION
        && record.NumberParameters >= 2
        && record.ExceptionInformation[0] == EXECUTE
        && module_of(record.ExceptionInformation[1]).is_none()
        && !(read_own_memory(context.Rsp, &mut top) && module_of(u64::from_le_bytes(top) as usize).is_some())
}

/// A write to address 0: how the title kills itself on purpose. Its
/// watchdog (`hooks::HEARTBEAT`) writes there 30 s after the frame loop
/// stops (`+0x23cf683`).
fn writes_zero(record: &windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD) -> bool {
    record.ExceptionCode == EXCEPTION_ACCESS_VIOLATION
        && record.NumberParameters >= 2
        && record.ExceptionInformation[0] == 1
        && record.ExceptionInformation[1] == 0
}

/// `LARP_STACKS_AT_KILL=1`: on the first such write, every other thread's
/// stack, to name what the frame loop was stuck in.
fn stacks_at_kill() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    *ON.get_or_init(|| std::env::var_os("LARP_STACKS_AT_KILL").is_some_and(|v| v == "1"))
        && !DONE.swap(true, std::sync::atomic::Ordering::Relaxed)
}

/// For an unhandled-exception filter: reports the exception that is about
/// to end the process, and appends it to the crash log.
///
/// # Safety
/// `info` comes from the system, for an exception being dispatched.
pub unsafe fn report_unhandled(info: *const EXCEPTION_POINTERS) {
    // A closing game with mods: no crash of it.
    larp_core::leaving::fault();
    // SAFETY: forwarded from the caller.
    unsafe { report("unhandled exception", info, true) };
    // The log writer thread may still hold the last lines before the crash
    // (the logger queues them); give it up to 150 ms with no lock or
    // allocation, since the faulting thread may hold either.
    larp_core::logging::wait_drained_lockfree(150);
}

/// The bytes at `at` as hex, as many as the longest x86 instruction (15),
/// but none past the end of `at`'s page: the next page may not be mapped.
/// For an instruction the CPU refused, they name it (`0f 01 fd` is
/// `rdpru`), which the address alone does not.
///
/// # Safety
/// `at`'s page is readable.
unsafe fn instruction_bytes(at: usize) -> Text<48> {
    let n = (0x1000 - (at & 0xfff)).min(15);
    // SAFETY: `n` bytes from `at` stay inside its page, which the caller
    // says is readable.
    let bytes = unsafe { std::slice::from_raw_parts(at as *const u8, n) };
    let mut text = Text::new();
    for (i, byte) in bytes.iter().enumerate() {
        let _ = write!(text, "{}{byte:02x}", if i == 0 { "" } else { " " });
    }
    text
}

/// The NUL-terminated string at `at`, up to `N` bytes of it, invalid UTF-8
/// shown as U+FFFD.
///
/// # Safety
/// `at` is a readable C string.
unsafe fn c_text<const N: usize>(at: *const std::ffi::c_char) -> Text<N> {
    let mut bytes = [0u8; N];
    let mut len = 0;
    while len < N {
        // SAFETY: the caller's string, read up to its NUL.
        let byte = unsafe { at.add(len).cast::<u8>().read() };
        if byte == 0 {
            break;
        }
        bytes[len] = byte;
        len += 1;
    }
    let mut text = Text::new();
    for part in bytes[..len].utf8_chunks() {
        if text.write_str(part.valid()).is_err()
            || (!part.invalid().is_empty() && text.write_char(char::REPLACEMENT_CHARACTER).is_err())
        {
            break;
        }
    }
    text
}

/// MSVC's code for a C++ `throw`, and its magic first parameter.
const CPP_EXCEPTION: i32 = 0xE06D_7363_u32 as i32;
const CPP_MAGIC: usize = 0x1993_0520;

/// What a thrown type's name and value can take up in a report.
const THROWN: usize = 768;

/// What a C++ throw threw: the decorated name of its type, then its value
/// where that names the cause (an integer, e.g. an HRESULT; a standard
/// exception's message).
///
/// # Safety
/// `p` are the parameters of a live MSVC throw (`p[0]` the magic).
unsafe fn thrown(p: &[usize]) -> Option<Text<THROWN>> {
    if p.len() < 4 || p[0] != CPP_MAGIC || p[2] == 0 || p[3] == 0 {
        return None;
    }

    // A corrupted count must not make the crash handler walk an unbounded
    // array while the process is already failing.
    const MAX_CATCHABLE_TYPES: usize = 64;
    let rva = |at: usize| -> Option<usize> {
        if at == 0 {
            return None;
        }
        let value = unsafe { (at as *const u32).read_unaligned() } as usize;
        (value != 0).then_some(value)
    };

    // SAFETY: for a live MSVC throw, ThrowInfo + 12 holds the catchable-type
    // array RVA relative to the image base in p[3].
    let types = p[3].checked_add(rva(p[2].checked_add(12)?)?)?;
    let count = unsafe { (types as *const u32).read_unaligned() } as usize;
    if count == 0 || count > MAX_CATCHABLE_TYPES {
        return None;
    }

    let name = |i: usize| -> Option<Text<256>> {
        let entry = types.checked_add(4usize.checked_add(i.checked_mul(4)?)?)?;
        let catchable = p[3].checked_add(rva(entry)?)?;
        let descriptor = p[3].checked_add(rva(catchable.checked_add(4)?)?)?;
        let at = descriptor.checked_add(16)?;
        // SAFETY: a live catchable type points to its TypeDescriptor; the
        // decorated name begins after the two pointer-sized header fields.
        Some(unsafe { c_text(at as *const std::ffi::c_char) })
    };

    // Do not read the first entry until the array's count has been checked.
    let first = name(0)?;
    let mut text = Text::<THROWN>::from(first.as_str());
    match first.as_str() {
        // int, unsigned, long (HRESULT), unsigned long
        ".H" | ".I" | ".J" | ".K" if p[1] != 0 => {
            let value = unsafe { (p[1] as *const u32).read_unaligned() };
            let _ = write!(text, " = {value:#010x}");
        }
        // std::exception keeps its message after the table pointer.
        _ if p[1] != 0 && (0..count).any(|i| name(i).is_some_and(|n| n.as_str() == ".?AVexception@std@@")) => {
            let at = p[1].checked_add(std::mem::size_of::<usize>())?;
            // SAFETY: the object is a live std::exception; its message
            // pointer follows the vtable pointer.
            let message = unsafe { (at as *const *const std::ffi::c_char).read_unaligned() };
            if !message.is_null() {
                // SAFETY: a std::exception's message is a C string.
                let _ = write!(text, ": {}", unsafe { c_text::<THROWN>(message) });
            }
        }
        _ => {}
    }
    Some(text)
}

/// What an access violation's detail can take up in a report.
const DETAIL: usize = 800;

fn access_violation_detail(
    record: &windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD,
) -> Text<DETAIL> {
    if record.NumberParameters < 2 {
        return fixed!(
            DETAIL,
            " (access violation details unavailable: {} exception parameter(s))",
            record.NumberParameters
        );
    }

    let p = record.ExceptionInformation;
    let kind = match p[0] {
        0 => "read",
        1 => "write",
        _ => "execute",
    };
    fixed!(DETAIL, " ({kind} {:#x}: {})", p[1], memory_at(p[1]))
}

/// Reports the exception `info` describes: to the crash log first (when
/// `to_file`, with the title's last output), then to stderr, each a whole
/// pass, so that a stderr pipe nobody reads cannot keep the report from
/// the file. Nothing here allocates or waits for a lock ([`Text`]); each
/// line goes out as it is made, so a fault while unwinding keeps the lines
/// before it.
///
/// # Safety
/// See [`report_unhandled`].
unsafe fn report(what: &str, info: *const EXCEPTION_POINTERS, to_file: bool) {
    if to_file && let Some(file) = LogFile::open() {
        file.header();
        // SAFETY: forwarded from the caller.
        unsafe { report_lines(what, info, true, &mut |l| file.line(l)) };
        file.write(b"\n");
    }
    // SAFETY: as above.
    unsafe { report_lines(what, info, to_file, &mut stderr_line) };
}

/// The report's lines, each given to `line`; the title's last output
/// after them when `title_said`.
///
/// # Safety
/// See [`report_unhandled`].
unsafe fn report_lines(what: &str, info: *const EXCEPTION_POINTERS, title_said: bool, line: &mut dyn FnMut(&str)) {
    if info.is_null() {
        line(fixed!(LINE, "larp: {what}: null exception pointers").as_str());
        return;
    }
    // SAFETY: the system passes a valid EXCEPTION_POINTERS structure.
    let pointers = unsafe { &*info };
    if pointers.ExceptionRecord.is_null() || pointers.ContextRecord.is_null() {
        line(fixed!(LINE, "larp: {what}: exception record or context is null").as_str());
        return;
    }
    // SAFETY: both pointers were checked above and come from the system.
    let (record, context) = unsafe { (&*pointers.ExceptionRecord, &*pointers.ContextRecord) };
    if record.ExceptionCode == EXCEPTION_STACK_OVERFLOW {
        // What is left of the stack may not hold the whole report's buffers:
        // the place and the stack pointer only.
        line(
            fixed!(
                { PLACE + 160 },
                "larp: {what} {:#010x} at {} (rsp {:#x}; the stack is used up, so no frames)",
                record.ExceptionCode as u32,
                location(record.ExceptionAddress as usize),
                context.Rsp
            )
            .as_str(),
        );
        return;
    }
    // SAFETY: as above.
    unsafe { report_details(what, record, context, title_said, line) };
}

/// [`report_lines`] of an exception other than a stack overflow.
///
/// # Safety
/// `record` and `context` are the exception being dispatched.
#[inline(never)]
unsafe fn report_details(
    what: &str,
    record: &windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD,
    context: &CONTEXT,
    title_said: bool,
    line: &mut dyn FnMut(&str),
) {
    let code = record.ExceptionCode;
    let at = record.ExceptionAddress as usize;
    let p = record.ExceptionInformation;
    let detail: Text<DETAIL> = if code == EXCEPTION_ACCESS_VIOLATION {
        access_violation_detail(record)
    } else if code == CPP_EXCEPTION && record.NumberParameters >= 4 && p[0] == CPP_MAGIC {
        // SAFETY: the exception record has the four parameters required for an MSVC throw.
        match unsafe { thrown(&p) } {
            Some(thrown) => fixed!(DETAIL, " (C++ {thrown} thrown)"),
            None => " (C++ exception metadata unavailable)".into(),
        }
    } else if code == EXCEPTION_ILLEGAL_INSTRUCTION || code == EXCEPTION_PRIV_INSTRUCTION {
        // SAFETY: the CPU refused the instruction at `at`, so it fetched it.
        fixed!(DETAIL, " (code {})", unsafe { instruction_bytes(at) })
    } else {
        Text::new()
    };
    line(fixed!(LINE, "larp: {what} {:#010x} at {}{detail}", code as u32, location(at)).as_str());
    line(
        fixed!(
            256,
            "  rax {:#x} rbx {:#x} rcx {:#x} rdx {:#x} rsi {:#x} rdi {:#x} rsp {:#x} rbp {:#x}",
            context.Rax,
            context.Rbx,
            context.Rcx,
            context.Rdx,
            context.Rsi,
            context.Rdi,
            context.Rsp,
            context.Rbp
        )
        .as_str(),
    );
    line(
        fixed!(
            256,
            "  r8 {:#x} r9 {:#x} r10 {:#x} r11 {:#x} r12 {:#x} r13 {:#x} r14 {:#x} r15 {:#x}",
            context.R8,
            context.R9,
            context.R10,
            context.R11,
            context.R12,
            context.R13,
            context.R14,
            context.R15
        )
        .as_str(),
    );
    let (mut low, mut high) = (0, 0);
    // SAFETY: writes the current thread's stack bounds.
    unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
    let mut i = 0;
    walk_frames(*context, low, high, |pc| {
        line(fixed!(FRAME, "  #{i:<2} {}", location(pc as usize)).as_str());
        i += 1;
        true
    });
    if let Some(note) = THREAD_NOTE.get() {
        note(&mut |text| {
            if let Some(l) = thread_note_line(text) {
                line(l.as_str());
            }
        });
    }
    // A breakpoint is a title assertion. One of them fires on a pointer
    // read from the thread's static block (the texture-request job's lists
    // at +0x188 to +0x1C8): the words
    // there say how wide the write that spoiled it was.
    if code as u32 == 0x8000_0003 {
        if let Some(index) = crate::tls::title_tls_index() {
            let array: usize;
            // SAFETY: the thread's TLS array pointer, a plain load.
            unsafe { std::arch::asm!("mov {}, gs:[0x58]", out(reg) array, options(nostack, readonly, preserves_flags)) };
            // SAFETY: the array has the title's slot; its block, if the
            // thread has one, is larger than the words read.
            let block = if array == 0 { 0 } else { unsafe { ((array + index as usize * 8) as *const usize).read() } };
            if block != 0 {
                let mut words = Text::<256>::new();
                for (n, at) in (0x180..0x1D0).step_by(8).enumerate() {
                    // SAFETY: as above.
                    let word = unsafe { ((block + at) as *const u64).read() };
                    let _ = write!(words, "{}{word:#x}", if n == 0 { "" } else { " " });
                }
                line(fixed!(LINE, "  the title's thread-local block at {block:#x}, +0x180 to +0x1c8: {words}").as_str());
                // (A diagnostics build's own lines: it allocates.)
                #[cfg(feature = "diagnostics")]
                line(&crate::tls_watch::at_assertion(block));
            }
        }
    }
    // Another thread may hold the lines (it may be the one that faulted):
    // then there are none.
    if title_said && let Ok(said) = SAID.try_lock() {
        for l in said.iter() {
            line(fixed!(LINE, "  title said: {l}").as_str());
        }
    }
}

/// Return addresses of the faulting thread's frames, from the faulting
/// instruction up, by the unwind data of each image (the Windows loader
/// registered it for title images too). Code without unwind data (our
/// thunks, leaf functions) is taken to have its return address at `rsp`.
#[cfg(feature = "diagnostics")]
pub(crate) fn unwind(context: CONTEXT) -> Vec<u64> {
    let (mut low, mut high) = (0, 0);
    // SAFETY: writes the current thread's stack bounds.
    unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
    let mut frames = Vec::with_capacity(MAX_FRAMES);
    walk_frames(context, low, high, |pc| {
        frames.push(pc);
        true
    });
    frames
}

/// A `CONTEXT` at the 16-byte alignment the unwind and capture functions need.
#[repr(C, align(16))]
pub(crate) struct Aligned16(pub(crate) CONTEXT);

/// [`unwind`] for any thread of the process, its stack being `low..high`:
/// gives each frame's address to `frame`, up to `MAX_FRAMES` of them or
/// until it says no more. Allocates nothing (the reports call it in a
/// fault handler; another thread may be suspended holding the heap).
pub(crate) fn walk_frames(context: CONTEXT, low: usize, high: usize, mut frame: impl FnMut(u64) -> bool) {
    // `RtlVirtualUnwind` writes the context with 16-byte aligned stores, and
    // windows-sys declares `CONTEXT` without that alignment: a by-value copy on
    // the stack can land 8 bytes off and fault (seen in a debug build).
    let mut aligned = Aligned16(context);
    let context = &mut aligned.0;
    if !frame(context.Rip) {
        return;
    }
    for _ in 1..MAX_FRAMES {
        // Stop where reading the stack would fault inside this handler.
        let rsp = context.Rsp as usize;
        if rsp < low || rsp + 8 > high {
            break;
        }
        let mut image = 0;
        // SAFETY: looks up the function table entry covering `Rip`, if any.
        let entry = unsafe { RtlLookupFunctionEntry(context.Rip, &mut image, null_mut()) };
        if entry.is_null() {
            // SAFETY: `rsp` is inside this thread's stack.
            context.Rip = unsafe { (rsp as *const u64).read() };
            context.Rsp += 8;
        } else {
            // A function that keeps a frame register is unwound through it:
            // RtlVirtualUnwind reads the stack at that register. Walking a
            // thread that was stopped anywhere (`stacks::dump_stacks`), the
            // register can hold anything, and the read faulted inside ntdll.
            // Stop where it does not point into this thread's stack.
            // SAFETY: `entry` is the table entry the lookup gave for `image`;
            // its unwind information lies in that image, the frame register
            // in the low four bits of its fourth byte.
            let frame_register = unsafe {
                let info = image as usize + (*entry).Anonymous.UnwindInfoAddress as usize;
                (info as *const u8).add(3).read() & 0x0F
            };
            if frame_register != 0 {
                let value = register(context, frame_register) as usize;
                if value < low || value >= high {
                    break;
                }
            }
            let (mut data, mut establisher) = (null_mut(), 0);
            // SAFETY: `entry` belongs to `image`; the context is our copy.
            unsafe {
                RtlVirtualUnwind(
                    UNW_FLAG_NHANDLER,
                    image,
                    context.Rip,
                    entry,
                    context,
                    &mut data,
                    &mut establisher,
                    null_mut(),
                )
            };
        }
        if context.Rip == 0 || !frame(context.Rip) {
            break;
        }
    }
}

/// The general register an unwind code numbers `n` (0 rax .. 15 r15).
fn register(context: &CONTEXT, n: u8) -> u64 {
    match n {
        1 => context.Rcx,
        2 => context.Rdx,
        3 => context.Rbx,
        4 => context.Rsp,
        5 => context.Rbp,
        6 => context.Rsi,
        7 => context.Rdi,
        8 => context.R8,
        9 => context.R9,
        10 => context.R10,
        11 => context.R11,
        12 => context.R12,
        13 => context.R13,
        14 => context.R14,
        15 => context.R15,
        _ => context.Rax,
    }
}

/// More than the largest stack frame of the title's code (393,352 bytes, at +0x3ec5190): what stands
/// behind a stack's copy for [`unwind_copy`], all zeros and never written. (Of a run's 130 modules read
/// 12-25, one has a larger frame: the driver's shader compiler, `nvgpucomp64.dll`, 792,552 bytes.
/// [`frame_reach`] is what ends the walk before any of them reads past the copy; this stands behind it.)
pub(crate) const COPY_SLACK: usize = 512 << 10;

/// How far above its base (`rsp`, or what the frame register says) undoing the function whose unwind
/// data `entry` of `image` names can read a stack: its pushes, allocations and return address, and the
/// registers it saved, of all its chained parts. `None` where the data are of a kind not known here.
///
/// # Safety
/// `entry` is a function table entry of `image`, which is mapped.
unsafe fn frame_reach(image: usize, entry: *const IMAGE_RUNTIME_FUNCTION_ENTRY) -> Option<usize> {
    // SAFETY: the caller's.
    let mut info = unsafe { (*entry).Anonymous.UnwindInfoAddress } as usize;
    let (mut grown, mut saved) = (0usize, 0usize);
    for _ in 0..32 {
        // (An entry that stands for another one.)
        if info == 0 || info & 1 != 0 {
            return None;
        }
        let at = (image + info) as *const u8;
        // SAFETY: the unwind information of a function of `image`: a head of four bytes, then the codes
        // it counts, two bytes each, an even number of them, then the chained entry its flags tell of.
        unsafe {
            let (kind, codes) = (at.read(), usize::from(at.add(2).read()));
            if !matches!(kind & 7, 1 | 2) {
                return None;
            }
            let word = |i: usize| if i < codes { usize::from(at.add(4 + 2 * i).cast::<u16>().read_unaligned()) } else { 0 };
            let double = |i: usize| word(i) | word(i + 1) << 16;
            let mut i = 0;
            while i < codes {
                let (code, more) = (word(i) >> 8 & 15, word(i) >> 12);
                i += match (code, more) {
                    // A push.
                    (0, _) => {
                        grown += 8;
                        1
                    }
                    // An allocation: in eighths, or whole.
                    (1, 0) => {
                        grown += word(i + 1) * 8;
                        2
                    }
                    (1, _) => {
                        grown += double(i + 1);
                        3
                    }
                    (2, _) => {
                        grown += more * 8 + 8;
                        1
                    }
                    // The frame register is set.
                    (3, _) => 1,
                    // A register saved, near and far; the same of a vector.
                    (4, _) => {
                        saved = saved.max(word(i + 1) * 8 + 8);
                        2
                    }
                    (5, _) => {
                        saved = saved.max(double(i + 1) + 8);
                        3
                    }
                    (6, _) => 2,
                    (7, _) => 3,
                    (8, _) => {
                        saved = saved.max(word(i + 1) * 16 + 16);
                        2
                    }
                    (9, _) => {
                        saved = saved.max(double(i + 1) + 16);
                        3
                    }
                    // What the processor pushes at an interrupt.
                    (10, _) => {
                        grown += 48;
                        1
                    }
                    _ => return None,
                };
            }
            if kind >> 3 & 4 == 0 {
                return Some((grown + 8).max(saved));
            }
            let chained = at.add(4 + 2 * codes.next_multiple_of(2)).cast::<IMAGE_RUNTIME_FUNCTION_ENTRY>().read_unaligned();
            info = chained.Anonymous.UnwindInfoAddress as usize;
        }
    }
    None
}

/// [`walk_frames`] over a copy of a thread's stack: `copy` holds the bytes
/// from `context.Rsp` up (`len` of them, then [`COPY_SLACK`]), taken while the
/// thread was suspended. Every address the unwind data makes it read is
/// then in the copy, never in a live stack the thread may have grown or
/// left (walking live threads read reserved stack pages and faulted).
/// Registers that point into the copied range are moved into the copy; a
/// frame register that points elsewhere ends the walk, and so does a function
/// whose frame does not lie in the copy whole ([`frame_reach`]): the unwinder
/// reads a frame's far end at once, however large it is.
pub(crate) fn unwind_copy(context: CONTEXT, copy: &[u8], len: usize, frames: &mut Vec<u64>) {
    let mut aligned = Aligned16(context);
    let context = &mut aligned.0;
    frames.push(context.Rip);
    let (real_lo, buf_lo) = (context.Rsp as usize, copy.as_ptr() as usize);
    let (real_hi, buf_hi) = (real_lo + len, buf_lo + len);
    let moved = |x: u64| -> u64 {
        let x = x as usize;
        (if x >= real_lo && x < real_hi { x - real_lo + buf_lo } else { x }) as u64
    };
    let move_all = |c: &mut CONTEXT| {
        for r in [
            &mut c.Rbx, &mut c.Rbp, &mut c.Rsi, &mut c.Rdi, &mut c.R12, &mut c.R13, &mut c.R14,
            &mut c.R15,
        ] {
            *r = moved(*r);
        }
    };
    context.Rsp = buf_lo as u64;
    move_all(context);
    while frames.len() < MAX_FRAMES {
        let rsp = context.Rsp as usize;
        if rsp < buf_lo || rsp + 8 > buf_hi {
            break;
        }
        let mut image = 0;
        // SAFETY: looks up the function table entry covering `Rip`, if any.
        let entry = unsafe { RtlLookupFunctionEntry(context.Rip, &mut image, null_mut()) };
        if entry.is_null() {
            // SAFETY: `rsp` is inside the copy.
            context.Rip = unsafe { (rsp as *const u64).read_unaligned() };
            context.Rsp += 8;
        } else {
            // SAFETY: as in `walk_frames`.
            let frame_register = unsafe {
                let info = image as usize + (*entry).Anonymous.UnwindInfoAddress as usize;
                (info as *const u8).add(3).read()
            };
            // The frame's base: `rsp`, or the frame register less what it was set above `rsp` by.
            let (frame_register, above) = (frame_register & 0x0F, usize::from(frame_register >> 4) * 16);
            let (mut base, mut lowest) = (rsp, rsp);
            if frame_register != 0 {
                let register = match frame_register {
                    1 => &mut context.Rcx,
                    2 => &mut context.Rdx,
                    3 => &mut context.Rbx,
                    5 => &mut context.Rbp,
                    6 => &mut context.Rsi,
                    7 => &mut context.Rdi,
                    8 => &mut context.R8,
                    9 => &mut context.R9,
                    10 => &mut context.R10,
                    11 => &mut context.R11,
                    12 => &mut context.R12,
                    13 => &mut context.R13,
                    14 => &mut context.R14,
                    15 => &mut context.R15,
                    _ => break,
                };
                *register = moved(*register);
                let at = *register as usize;
                if at < buf_lo + above || at >= buf_hi {
                    break;
                }
                // (Before the register is set, the unwinder goes by `rsp`.)
                (base, lowest) = (rsp.max(at - above), rsp.min(at - above));
            }
            // SAFETY: as above, `entry` of `image`.
            let reach = unsafe { frame_reach(image as usize, entry) };
            if lowest < buf_lo || reach.is_none_or(|reach| reach > buf_hi - base) {
                break;
            }
            let (mut data, mut frame) = (null_mut(), 0);
            // SAFETY: `entry` belongs to `image`; the context is our copy, and
            // the function's whole frame lies in the bytes copied.
            unsafe {
                RtlVirtualUnwind(
                    UNW_FLAG_NHANDLER,
                    image,
                    context.Rip,
                    entry,
                    context,
                    &mut data,
                    &mut frame,
                    null_mut(),
                )
            };
            move_all(context);
        }
        if context.Rip == 0 {
            break;
        }
        frames.push(context.Rip);
    }
}

/// `module+rva`, or the bare address.
pub fn locate(address: usize) -> String {
    location(address).as_str().to_owned()
}

/// [`locate`] into fixed storage, for the handlers.
fn location(address: usize) -> Text<PLACE> {
    module_of(address).unwrap_or_else(|| fixed!(PLACE, "{address:#x}"))
}

fn module_of(address: usize) -> Option<Text<PLACE>> {
    let mut module: HMODULE = std::ptr::null_mut();
    // SAFETY: looks up the module containing `address`; no reference taken.
    let found = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            address as *const u16,
            &mut module,
        )
    };
    if found == 0 {
        return None;
    }
    let mut path = [0u16; 260];
    // SAFETY: `module` is a loaded module; the buffer length is passed.
    let len = unsafe { GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) };
    let path = &path[..(len as usize).min(path.len())];
    let name = path.rsplit(|&c| c == u16::from(b'\\')).next().unwrap_or(path);
    let mut text = Text::new();
    for c in char::decode_utf16(name.iter().copied()) {
        let _ = text.write_char(c.unwrap_or(char::REPLACEMENT_CHARACTER));
    }
    let _ = write!(text, "+{:#x}", address - module as usize);
    Some(text)
}

/// What is at `address`, for an access violation there: nothing, memory
/// reserved but never committed, a guard page, or the protection the access
/// broke (with the module, for an image's pages). Each points at a different
/// cause: a wild pointer, an allocation whose commit failed, a stack
/// overrun, a write to code or constants.
fn memory_at(address: usize) -> Text<MEMORY> {
    use windows_sys::Win32::System::Memory::{
        MEM_FREE, MEM_IMAGE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE,
        PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY, PAGE_GUARD,
        PAGE_NOACCESS, PAGE_READONLY, PAGE_READWRITE, PAGE_WRITECOPY, VirtualQuery,
    };
    // SAFETY: a zeroed MEMORY_BASIC_INFORMATION is valid.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: reads the address space's bookkeeping, not `address` itself.
    let n = unsafe { VirtualQuery(address as *const _, &mut info, size_of_val(&info)) };
    if n == 0 {
        // Above the process's address space: Windows reports a
        // non-canonical address as all ones.
        return "outside the address space".into();
    }
    let protect: Text<32> = match info.State {
        MEM_FREE => return "nothing mapped there".into(),
        MEM_RESERVE => return "reserved, never committed".into(),
        _ if info.Protect & PAGE_GUARD != 0 => return "a guard page".into(),
        _ => match info.Protect & 0xff {
            PAGE_NOACCESS => "no access".into(),
            PAGE_READONLY => "read-only".into(),
            PAGE_READWRITE => "read-write".into(),
            PAGE_WRITECOPY => "copy-on-write".into(),
            PAGE_EXECUTE => "execute-only".into(),
            PAGE_EXECUTE_READ => "read-execute".into(),
            PAGE_EXECUTE_READWRITE => "read-write-execute".into(),
            PAGE_EXECUTE_WRITECOPY => "copy-on-write, executable".into(),
            _ => fixed!(32, "protection {:#x}", info.Protect),
        },
    };
    match module_of(address) {
        Some(module) if info.Type == MEM_IMAGE => fixed!(MEMORY, "{protect}, in {module}"),
        _ => protect.as_str().into(),
    }
}

#[cfg(test)]
mod tests {
    /// Darner d085413c (trustno1-coder, GPL-3.0-or-later).
    #[test]
    fn the_crashing_threads_note_is_a_line_only_when_it_says_something() {
        use super::{Text, thread_note_line};
        assert_eq!(
            thread_note_line("[compute a567b9ef845fb680]").as_ref().map(Text::as_str),
            Some("  this thread was making: [compute a567b9ef845fb680]")
        );
        assert!(thread_note_line("").is_none());
    }

    #[test]
    fn the_frame_stall_break_is_always_stepped_over() {
        use super::always_stepped_over;
        assert!(always_stepped_over("larp-image-b99f876b74d4a77f.dll+0x2279daa", 0xeb));
        assert!(!always_stepped_over("larp-image-b99f876b74d4a77f.dll+0x2279daa", 0xe8));
        assert!(!always_stepped_over("larp-image-b99f876b74d4a77f.dll+0x3e42541", 0xeb));
        assert!(!always_stepped_over("larp-image-0000000000000000.dll+0x2279daa", 0xeb));
    }

    use super::*;

    #[repr(C, align(8))]
    struct ThrowStorage([u8; 128]);

    fn put_u32(storage: &mut ThrowStorage, offset: usize, value: u32) {
        // SAFETY: callers use offsets within the 128-byte test buffer.
        unsafe {
            storage
                .0
                .as_mut_ptr()
                .add(offset)
                .cast::<u32>()
                .write_unaligned(value);
        }
    }

    #[test]
    fn access_violation_without_two_parameters_has_no_memory_detail() {
        let mut record: windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD =
            // SAFETY: EXCEPTION_RECORD is a C record; zero is a valid empty value.
            unsafe { std::mem::zeroed() };
        for count in [0, 1] {
            record.NumberParameters = count;
            assert_eq!(
                access_violation_detail(&record).as_str(),
                format!(" (access violation details unavailable: {count} exception parameter(s))")
            );
        }
    }

    #[test]
    fn thrown_rejects_null_throw_metadata() {
        let parameters = [CPP_MAGIC, 0, 0, 0];
        assert!(unsafe { thrown(&parameters) }.is_none());
    }

    #[test]
    fn thrown_rejects_empty_catchable_type_array() {
        let mut storage = ThrowStorage([0; 128]);
        let base = storage.0.as_mut_ptr() as usize;
        put_u32(&mut storage, 12, 32); // ThrowInfo::pCatchableTypeArray RVA.
        put_u32(&mut storage, 32, 0); // Empty catchable type array.
        let parameters = [CPP_MAGIC, 0, base, base];

        assert!(unsafe { thrown(&parameters) }.is_none());
    }

    #[test]
    fn thrown_handles_null_std_exception_object() {
        let mut storage = ThrowStorage([0; 128]);
        let base = storage.0.as_mut_ptr() as usize;
        put_u32(&mut storage, 12, 32); // ThrowInfo::pCatchableTypeArray RVA.
        put_u32(&mut storage, 32, 1); // One catchable type.
        put_u32(&mut storage, 36, 48); // CatchableType RVA.
        put_u32(&mut storage, 52, 64); // TypeDescriptor RVA.
        let name = b".?AVexception@std@@\0";
        // SAFETY: the name and its NUL terminator fit in the test buffer.
        unsafe {
            std::ptr::copy_nonoverlapping(
                name.as_ptr(),
                storage.0.as_mut_ptr().add(80),
                name.len(),
            );
        }
        let parameters = [CPP_MAGIC, 0, base, base];

        assert_eq!(
            unsafe { thrown(&parameters) }.as_ref().map(Text::as_str),
            Some(".?AVexception@std@@")
        );
    }
}


#[cfg(test)]
mod handler_tests {
    use super::*;

    #[test]
    fn handler_ignores_null_exception_pointers() {
        assert_eq!(
            unsafe { handler(std::ptr::null_mut()) },
            EXCEPTION_CONTINUE_SEARCH
        );
    }
}


#[cfg(test)]
mod handler_record_tests {
    use super::*;

    #[test]
    fn handler_ignores_missing_record_or_context() {
        let mut record: windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD =
            // SAFETY: EXCEPTION_RECORD is a C record; zero is a valid empty value.
            unsafe { std::mem::zeroed() };
        let mut context: CONTEXT =
            // SAFETY: CONTEXT is a C record; zero is a valid empty value.
            unsafe { std::mem::zeroed() };

        let mut pointers = EXCEPTION_POINTERS {
            ExceptionRecord: &mut record,
            ContextRecord: std::ptr::null_mut(),
        };
        assert_eq!(
            unsafe { handler(&mut pointers) },
            EXCEPTION_CONTINUE_SEARCH
        );

        pointers.ExceptionRecord = std::ptr::null_mut();
        pointers.ContextRecord = &mut context;
        assert_eq!(
            unsafe { handler(&mut pointers) },
            EXCEPTION_CONTINUE_SEARCH
        );
    }
}

#[cfg(test)]
mod clwb_loop_tests {
    use super::*;
    use windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD;

    #[repr(align(32))]
    struct AlignedCode([u8; 32]);

    #[repr(align(16))]
    struct AlignedContext(CONTEXT);

    #[test]
    fn clwb_loop_does_not_overflow_near_u64_max() {
        // clwb [rax]; add rax, 0x40; cmp rax, rdx; jbe -13
        let mut code = AlignedCode([0u8; 32]);
        let loop_bytes = [
            0x66, 0x0f, 0xae, 0x30, 0x48, 0x83, 0xc0, 0x40, 0x48, 0x39, 0xd0, 0x76, 0xf3,
        ];
        code.0[..loop_bytes.len()].copy_from_slice(&loop_bytes);

        let mut record: EXCEPTION_RECORD = unsafe { std::mem::zeroed() };
        record.ExceptionCode = EXCEPTION_ILLEGAL_INSTRUCTION;

        let mut ctx = AlignedContext(unsafe { std::mem::zeroed() });
        ctx.0.Rip = code.0.as_ptr() as u64;
        ctx.0.Rax = 0;
        ctx.0.Rdx = u64::MAX - 63;

        let mut ptrs = EXCEPTION_POINTERS {
            ExceptionRecord: &mut record,
            ContextRecord: &mut ctx.0,
        };

        assert!(unsafe { emulate_amd_only(&mut ptrs) });
        assert_eq!(ctx.0.Rip, code.0.as_ptr() as u64 + loop_bytes.len() as u64);
        assert_eq!(ctx.0.Rax, 0);
    }
}

#[cfg(test)]
mod report_tests {
    use super::*;
    use windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD;

    /// Counts the heap allocations of the thread that set its count (other
    /// tests and the harness allocate on their own threads meanwhile).
    struct CountAllocations;
    thread_local! {
        static ALLOCS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    }

    #[global_allocator]
    static ALLOCATOR: CountAllocations = CountAllocations;

    // SAFETY: every call goes to the system allocator unchanged.
    unsafe impl std::alloc::GlobalAlloc for CountAllocations {
        unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
            let _ = ALLOCS.try_with(|n| n.set(n.get().map(|v| v + 1)));
            // SAFETY: as above.
            unsafe { std::alloc::System.alloc(layout) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
            // SAFETY: as above.
            unsafe { std::alloc::System.dealloc(ptr, layout) }
        }
    }

    #[test]
    fn text_keeps_whole_characters_and_says_when_it_was_cut() {
        let mut text = Text::<8>::new();
        assert!(write!(text, "{}", 0x1234).is_ok());
        assert_eq!(text.as_str(), "4660");
        // "é" is two bytes: one is left after "abc", so it is left out.
        assert!(text.write_str("abc\u{e9}").is_err());
        assert_eq!(text.as_str(), "4660abc");
        assert!(text.write_str("x").is_ok());
        assert!(text.write_str("y").is_err());
        assert_eq!(text.as_str(), "4660abcx");
        assert_eq!(fixed!(16, "{:#x} {:<3}|", 255, "ok").as_str(), "0xff ok |");
        assert_eq!(Text::<4>::from("long text").as_str(), "long");
        assert_eq!(fixed!(4, "{}", Text::<8>::from("abcdef")).as_str(), "abcd");
    }

    fn say_what_we_make(say: &mut dyn FnMut(&str)) {
        say("[compute a567b9ef845fb680]");
    }

    /// Every kind of report, made with the heap counted: nothing allocated,
    /// and the lines say what the old `String` report said.
    #[test]
    fn a_report_is_made_without_the_heap() {
        note_title_output("first");
        note_title_output("second");
        note_crashing_thread(say_what_we_make);
        // A C++ throw of an HRESULT (`.J`), as `tests::thrown_*` build one.
        #[repr(C, align(8))]
        struct Image([u8; 128]);
        let mut image = Image([0; 128]);
        for (at, value) in [(12, 32u32), (32, 1), (36, 48), (52, 64)] {
            image.0[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        image.0[80..83].copy_from_slice(b".J\0");
        let base = image.0.as_ptr() as usize;
        let hresult = 0x8007_000e_u32;
        let readable = 0u64;

        // SAFETY: C records; zero is a valid empty value.
        let mut record: EXCEPTION_RECORD = unsafe { std::mem::zeroed() };
        let mut context = Aligned16(unsafe { std::mem::zeroed() });
        record.ExceptionAddress = report_unhandled as *const () as *mut _;
        // A zero stack pointer ends the walk at the faulting frame.
        context.0.Rip = record.ExceptionAddress as u64;
        context.0.Rbx = 0xb0b;
        let cases: [(i32, u32, [usize; 4], &str); 5] = [
            (EXCEPTION_ACCESS_VIOLATION, 2, [0, &raw const readable as usize, 0, 0], ": read-write)"),
            (CPP_EXCEPTION, 4, [CPP_MAGIC, &raw const hresult as usize, base, base], " (C++ .J = 0x8007000e thrown)"),
            (EXCEPTION_ILLEGAL_INSTRUCTION, 0, [0; 4], " (code "),
            (EXCEPTION_STACK_OVERFLOW, 0, [0; 4], "the stack is used up"),
            (0xc000_0374_u32 as i32, 0, [0; 4], "larp: unhandled exception 0xc0000374 at "),
        ];
        for (code, count, parameters, says) in cases {
            record.ExceptionCode = code;
            record.NumberParameters = count;
            record.ExceptionInformation[..4].copy_from_slice(&parameters);
            let info = EXCEPTION_POINTERS { ExceptionRecord: &mut record, ContextRecord: &mut context.0 };
            let mut lines = Text::<4096>::new();
            ALLOCS.set(Some(0));
            // SAFETY: the record and context above, live through the call.
            unsafe { report_lines("unhandled exception", &info, true, &mut |l| { let _ = writeln!(lines, "{l}"); }) };
            assert_eq!(ALLOCS.replace(None), Some(0), "{code:#x}: allocated");
            let lines = lines.as_str();
            assert!(lines.starts_with(&format!("larp: unhandled exception {:#010x} at ", code as u32)), "{lines}");
            assert!(lines.contains(says), "{code:#x}: {lines}");
            if code == EXCEPTION_STACK_OVERFLOW {
                assert_eq!(lines.lines().count(), 1, "{lines}");
                continue;
            }
            assert!(lines.contains("\n  rax 0x0 rbx 0xb0b rcx 0x0"), "{lines}");
            assert!(lines.contains(&format!("\n  #0  {}\n", locate(context.0.Rip as usize))), "{lines}");
            assert!(!lines.contains("  #1 "), "{lines}");
            assert!(lines.contains("\n  this thread was making: [compute a567b9ef845fb680]\n"), "{lines}");
            assert!(lines.ends_with("\n  title said: first\n  title said: second\n"), "{lines}");
        }
    }

    #[test]
    fn nt_paths_name_drive_unc_and_verbatim_paths() {
        let nt = |p: &str| String::from_utf16(&nt_path(std::path::Path::new(p)).unwrap()).unwrap();
        assert_eq!(nt(r"C:\data\crashes.log"), r"\??\C:\data\crashes.log");
        assert_eq!(nt(r"\\server\share\crashes.log"), r"\??\UNC\server\share\crashes.log");
        assert_eq!(nt(r"\\?\C:\data\crashes.log"), r"\??\C:\data\crashes.log");
        assert!(nt("crashes.log").starts_with(r"\??\") && nt("crashes.log").ends_with(r"\crashes.log"));
    }

    /// The handlers' log file: made when missing, appended to, by its NT path.
    #[test]
    fn the_log_file_is_made_then_appended_to() {
        let path = std::env::temp_dir().join(format!("larp-crash-log-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let nt = nt_path(&path).unwrap();
        for text in ["first report", "second report"] {
            let file = LogFile::open_at(&nt).expect("opened");
            file.header();
            file.line(text);
        }
        let log = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let lines: Vec<&str> = log.lines().collect();
        assert_eq!(lines.len(), 4, "{log}");
        assert!(lines[0].starts_with("unix time ") && lines[0].ends_with(&format!(", process {}", std::process::id())));
        assert_eq!((lines[1], lines[3]), ("first report", "second report"));
    }
}
