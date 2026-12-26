//! A mod's library goes at the end of the game while a thread of it sleeps in its code. So did
//! one mod's plug-in: its reader of a DualSense sleeps 2 s, again and again, nothing
//! tells it to stop, its loader frees the library, and it woke up in nothing (c0000005 in
//! the unloaded library, two closes of three). Each case here is a process of its own that ends that
//! way; its exit code tells. No game and no file of a mod: the library is a copy of a small one of
//! Windows with a sleeping loop written into it.
#![cfg(windows)]

use std::os::windows::ffi::OsStrExt;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;
use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
use windows_sys::Win32::System::Diagnostics::Debug::{
    FlushInstructionCache, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode,
};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleHandleExW, LoadLibraryW,
};
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
use windows_sys::Win32::System::Threading::{CreateThread, GetCurrentProcess, Sleep};

const CASE: &str = "TEST_CODE_GONE";
/// Windows' own code for a crash by an access violation.
const CRASH: i32 = 0xc000_0005_u32 as i32;
/// How long the thread in the library sleeps each time, and how long the process lives on after the
/// library is freed: longer, so it wakes up for certain.
const NAP_MS: u32 = 150;
const AFTER: Duration = Duration::from_millis(600);

fn library(id: u32) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("larp code gone {id}.dll"))
}

/// The library, with a thread in it that sleeps for ever, and an address in its code.
fn mod_with_a_sleeper() -> (usize, usize) {
    let from = std::path::Path::new(&std::env::var_os("SystemRoot").unwrap()).join("System32\\version.dll");
    let copy = library(std::process::id());
    std::fs::copy(from, &copy).unwrap();
    let name: Vec<u16> = copy.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: a library of Windows under another name; nothing in it is called but its entry, further on.
    unsafe {
        let module = LoadLibraryW(name.as_ptr());
        assert!(!module.is_null(), "{}", std::io::Error::last_os_error());
        // The start of its code (an export of it can lead on into another library).
        let at = module as usize + 0x1000;
        let mut code = vec![0x48, 0x83, 0xec, 0x28]; // sub rsp, 28h
        code.push(0xb9); // again: mov ecx, NAP_MS
        code.extend(NAP_MS.to_le_bytes());
        code.extend([0x48, 0xb8]); // mov rax, Sleep
        code.extend((Sleep as *const () as u64).to_le_bytes());
        code.extend([0xff, 0xd0, 0xeb, 0xed]); // call rax; jmp again
        let mut before = 0;
        assert_ne!(VirtualProtect(at as *const _, code.len(), PAGE_EXECUTE_READWRITE, &mut before), 0);
        std::ptr::copy_nonoverlapping(code.as_ptr(), at as *mut u8, code.len());
        VirtualProtect(at as *const _, code.len(), before, &mut before);
        FlushInstructionCache(GetCurrentProcess(), at as *const _, code.len());
        let start = std::mem::transmute::<usize, unsafe extern "system" fn(*mut std::ffi::c_void) -> u32>(at);
        assert!(!CreateThread(std::ptr::null(), 0, Some(start), std::ptr::null(), 0, std::ptr::null_mut()).is_null());
        std::thread::sleep(Duration::from_millis(50));
        (module as usize, at)
    }
}

/// What a mod's loader does at its end: the library is freed, and the process lives on for a while. Whether its
/// code was still there then.
fn end_of_the_mod((module, at): (usize, usize)) -> bool {
    let mut found = std::ptr::null_mut();
    // SAFETY: our own reference to it, given back once; then only a look-up.
    let there = unsafe {
        FreeLibrary(module as HMODULE);
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            at as *const u16,
            &mut found,
        ) != 0
    };
    std::thread::sleep(AFTER);
    there
}

/// One end of a game, by name. Ends the process.
fn case(name: &str) -> ! {
    // SAFETY: this process alone; no window and no report of Windows for the crash that is wanted.
    unsafe { SetErrorMode(SEM_NOGPFAULTERRORBOX | SEM_FAILCRITICALERRORS) };
    static STAYED: AtomicI32 = AtomicI32::new(-1);
    if name.ends_with("with the net") {
        larp_loader::report_crashes();
    }
    let loaded = (!name.starts_with("late")).then(mod_with_a_sleeper);
    let end = move || {
        let stayed = end_of_the_mod(loaded.unwrap_or_else(mod_with_a_sleeper));
        STAYED.store(stayed.into(), Ordering::Release);
    };
    if name == "as before" {
        end();
    } else {
        larp_core::leaving::foreign_code();
        larp_core::leaving::on_goodbye("a mod", end);
        larp_core::leaving::goodbye();
    }
    // The case is the one it says: the code stayed, or it was gone.
    let stayed = STAYED.load(Ordering::Acquire);
    larp_core::leaving::exit(if stayed == i32::from(name == "kept") { 0 } else { 100 + stayed })
}

/// The exit code of one end in a process of its own.
fn ends_with(name: &str) -> i32 {
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_mods_code_stays_until_the_end", "--nocapture"])
        .env(CASE, name)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let code = child.wait().unwrap().code().unwrap();
    let _ = std::fs::remove_file(library(child.id()));
    code
}

#[test]
fn a_mods_code_stays_until_the_end() {
    if let Ok(name) = std::env::var(CASE) {
        case(&name);
    }
    // "as before": freed without larp keeping it, the crash above. "late": loaded only while the mods
    // end, so nobody kept it; the same crash without the net of `report_crashes`, none with it.
    let cases = [("as before", CRASH), ("kept", 0), ("late", CRASH), ("late, with the net", 0)];
    for round in 0..5 {
        let runs: Vec<_> = std::iter::repeat_n(cases, 4)
            .flatten()
            .map(|(name, code)| (name, code, std::thread::spawn(move || ends_with(name))))
            .collect();
        for (name, code, run) in runs {
            assert_eq!(run.join().unwrap(), code, "{name}, round {round}");
        }
    }
}
