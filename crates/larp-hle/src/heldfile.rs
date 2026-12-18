//! File writes tried again while another process holds the file for a moment.
//!
//! An antivirus scanner or the search indexer opens a file it has just seen change, so the next
//! write or rename of it, or of the folder it is in, can fail with "access is denied" (os error
//! 5) or a sharing or lock violation (32, 33) for a few tens of milliseconds. The same write a
//! little later goes through. Idea from Beer-by-Foxhound 7cfbd14 (readmet3xt-lab,
//! GPL-3.0-or-later) as adopted by VODKA 30e05ef (skuza-oss), written again for our saves.

use std::io;
use std::path::Path;
use std::time::Duration;

/// The waits before each try after the first: some 0.8 s in all.
const WAITS: [Duration; 5] = [
    Duration::from_millis(25),
    Duration::from_millis(50),
    Duration::from_millis(100),
    Duration::from_millis(200),
    Duration::from_millis(400),
];

/// Whether `e` is what a write gets while another process holds the file open.
pub(crate) fn held(e: &io::Error) -> bool {
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_LOCK_VIOLATION: i32 = 33;
    e.kind() == io::ErrorKind::PermissionDenied
        || matches!(e.raw_os_error(), Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION))
}

/// Runs `write` (which must be safe to run again after it failed), and again after a short
/// wait while it fails as [`held`]; each try again is logged, `what` naming the write.
pub(crate) fn write<T>(what: &str, path: &Path, write: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    write_waiting(what, path, write, std::thread::sleep)
}

fn write_waiting<T>(
    what: &str,
    path: &Path,
    mut write: impl FnMut() -> io::Result<T>,
    mut sleep: impl FnMut(Duration),
) -> io::Result<T> {
    let mut waits = WAITS.iter();
    loop {
        match write() {
            Err(e) if held(&e) => {
                let Some(&wait) = waits.next() else { return Err(e) };
                tracing::warn!(
                    what,
                    path = %path.display(),
                    %e,
                    wait_ms = wait.as_millis() as u64,
                    "file held by another process: writing again"
                );
                sleep(wait);
            }
            done => return done,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tries(fails: usize, error: impl Fn() -> io::Error) -> (io::Result<()>, usize, Vec<Duration>) {
        let (mut tried, mut slept) = (0, Vec::new());
        let done = write_waiting(
            "test",
            Path::new("x.ini"),
            || {
                tried += 1;
                if tried <= fails { Err(error()) } else { Ok(()) }
            },
            |d| slept.push(d),
        );
        (done, tried, slept)
    }

    #[test]
    fn a_held_file_is_written_again_until_it_is_let_go() {
        let (done, tried, slept) = tries(2, || io::Error::from(io::ErrorKind::PermissionDenied));
        assert!(done.is_ok());
        assert_eq!(tried, 3);
        assert_eq!(slept, WAITS[..2]);
    }

    #[test]
    fn sharing_and_lock_violations_count_as_held() {
        for code in [32, 33] {
            let (done, tried, _) = tries(1, || io::Error::from_raw_os_error(code));
            assert!(done.is_ok(), "os error {code}");
            assert_eq!(tried, 2);
        }
    }

    #[test]
    fn a_file_held_past_the_last_wait_gives_its_error() {
        let (done, tried, slept) = tries(usize::MAX, || io::Error::from(io::ErrorKind::PermissionDenied));
        assert_eq!(done.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(tried, WAITS.len() + 1);
        assert_eq!(slept, WAITS);
    }

    #[test]
    fn other_errors_are_not_tried_again() {
        let (done, tried, slept) = tries(1, || io::Error::from(io::ErrorKind::NotFound));
        assert_eq!(done.unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(tried, 1);
        assert!(slept.is_empty());
    }
}
