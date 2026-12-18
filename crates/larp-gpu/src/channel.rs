//! Which channel of the launcher's this install plays: what the launcher
//! wrote as `channel = test` in `launcher.ini` at the install's root, the
//! folder above the one with the executable (`bin`). Measurements that
//! cost the card or the processor something are on by default for the test
//! channel only (`crate::cardzones::times`; the app's model-slot watch),
//! each with a switch of its own that decides instead.
//!
//! Read once and kept: the launcher writes the file before the start.

use std::sync::OnceLock;

/// Whether the launcher's choices at the install's root say the test
/// channel. False where the file is not there or cannot be read.
pub fn test() -> bool {
    static TEST: OnceLock<bool> = OnceLock::new();
    *TEST.get_or_init(|| {
        let Some(root) = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent()?.parent().map(|p| p.to_path_buf()))
        else {
            return false;
        };
        std::fs::read_to_string(root.join("launcher.ini")).is_ok_and(|text| says_test(&text))
    })
}

/// Whether one of the layer's own measurements runs: the switch `name`
/// decides where it is set (anything but `0` turns it on); where it is
/// not, on for the test channel ([`test`]) and off for main, so the main
/// channel's play build measures nothing.
pub fn measuring(name: &str) -> bool {
    match std::env::var(name) {
        Ok(v) => v.trim() != "0",
        Err(_) => test(),
    }
}

/// Whether `text`, a `launcher.ini`, has a line `channel = test` (any case
/// of `test`, spaces around either side); lines that begin with `;` are
/// comments.
fn says_test(text: &str) -> bool {
    text.lines().any(|l| {
        let l = l.trim();
        !l.starts_with(';')
            && l.split_once('=').is_some_and(|(k, v)| {
                k.trim() == "channel" && v.trim().eq_ignore_ascii_case("test")
            })
    })
}

#[cfg(test)]
mod tests {
    use super::says_test;

    #[test]
    fn the_test_channel() {
        assert!(says_test("channel = test\n"));
        assert!(says_test("[launcher]\r\nchannel=TEST\r\nupdates = on\r\n"));
        assert!(says_test("  channel   =   Test  "));
    }

    #[test]
    fn not_the_test_channel() {
        assert!(!says_test(""));
        assert!(!says_test("channel = main\n"));
        assert!(!says_test("; channel = test\nchannel = main\n"));
        assert!(!says_test("channels = test\n"));
        assert!(!says_test("channel = tests\n"));
        assert!(!says_test("channel test\n"));
    }
}
