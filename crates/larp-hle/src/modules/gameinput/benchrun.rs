//! The bench run (`LARP_BENCH=city`): from the title's start, unattended, the
//! built-in city route flown once and measured, a summary logged, and the
//! process left, so that the next arm of an A/B can start.
//!
//! Ported from Darner by TrustNo1-Coder (GPL-3.0-or-later),
//! `crates/darner-hle/src/settings/bench_run.rs` at 37d76df6, without its
//! settings advisor (goals, steps, profiles, restarts) and its trainer
//! switch: one fixed flight with the settings the run was started with.
//!
//! Stepped at every pad poll (`script.rs`, slot 0, which the run keeps
//! connected), one step after another:
//! 1. Boot: A pressed for 200 ms every 2 s from 4 s on (the title's start
//!    screens) until the world is shown (`larp_gpu::route::world_since`: the
//!    first second of 500 draws a frame or more). The run ends when 5 minutes
//!    without it pass with no host pipeline queued (time spent making the
//!    world's pipelines on a cold cache does not count), or after 30 minutes
//!    in all.
//! 2. Stand: the bench save loads with the character seated. The left stick is
//!    pushed forward for 2 s at 46 s after the first poll but never sooner
//!    than 10 s after the world is shown, and once more 6 s later.
//! 3. Settle: no host pipeline queued for 5 s (2 minutes at most).
//! 4. Fly: the route with the dev camera, the player held 90 m over it
//!    (`larp_gpu::route::drive`), measuring the title Presents from the end of
//!    the route's opening hold to its end. 5 minutes at most.
//! 5. Leave: the summary (`BENCH RESULT` lines, then `BENCH DONE` or `BENCH
//!    FAILED`), the benchmark record flushed (`larp_gpu::bench`), the pads let
//!    go, the log flushed, and the process ends: exit code 0 when measured, 3
//!    when the flight failed, 4 when the world was not shown.
//!
//! With `LARP_BENCH` unset nothing here runs past one load of a `OnceLock`.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use larp_gpu::route;

/// Boot time with no host pipeline queued before the run gives up.
const WORLD_WAIT: Duration = Duration::from_secs(300);
/// Boot time in all, pipelines or not, before the run gives up.
const BOOT_MOST: Duration = Duration::from_secs(1800);
const STAND_AFTER_START: Duration = Duration::from_secs(46);
const STAND_AFTER_WORLD: Duration = Duration::from_secs(10);
const QUIET: Duration = Duration::from_secs(5);
const SETTLE_MOST: Duration = Duration::from_secs(120);
const FLIGHT_MOST: Duration = Duration::from_secs(300);
/// The player is held this far over the dev camera (the kit's hover height).
const CHAR_Z: f64 = 90.0;
/// The route's opening hold: not measured.
const OPENING_HOLD_S: f64 = 5.0;

/// Whether `LARP_BENCH=city` asked for the run.
pub(super) fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let v = std::env::var("LARP_BENCH").unwrap_or_default();
        match v.trim() {
            "" | "0" | "off" => false,
            "city" | "1" => true,
            other => {
                tracing::warn!(value = other, "LARP_BENCH: not a route (only `city`); no bench run");
                false
            }
        }
    })
}

/// What the run holds on pad slot 0 this poll.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Push {
    pub a: bool,
    pub left_stick: Option<(f32, f32)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    /// `idle`: boot time so far with no host pipeline queued; `last`: the
    /// previous poll.
    Boot { idle: Duration, last: Instant },
    Stand { at: Instant },
    Settle { from: Instant, quiet: Option<Instant> },
    Fly { since: Instant },
    Over,
}

struct Live {
    first: Instant,
    step: Step,
}

static LIVE: Mutex<Option<Live>> = Mutex::new(None);

/// One step at a pad poll: what to hold on the pad.
pub(super) fn tick() -> Push {
    if !wanted() {
        return Push::default();
    }
    route::set_image(crate::runtime::main_image());
    route::driven_step(None);
    let now = Instant::now();
    let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let live = live.get_or_insert_with(|| {
        tracing::info!("BENCH START: the city route, once the world is shown");
        Live { first: now, step: Step::Boot { idle: Duration::ZERO, last: now } }
    });
    advance(live, now, route::pipelines_busy())
}

/// Why the boot gives up, if it does: `idle` is the boot time with no host
/// pipeline queued, `since` the boot time in all.
fn boot_gives_up(idle: Duration, since: Duration) -> Option<&'static str> {
    if since > BOOT_MOST {
        Some("the world was not shown within 30 minutes")
    } else if idle > WORLD_WAIT {
        Some("the world was not shown within 5 minutes (not counting pipelines being made)")
    } else {
        None
    }
}

/// `busy`: a host pipeline is queued (being made) at this poll.
fn advance(live: &mut Live, now: Instant, busy: bool) -> Push {
    match live.step {
        Step::Boot { idle, last } => {
            if let Some(world) = route::world_since() {
                let at = (live.first + STAND_AFTER_START).max(world + STAND_AFTER_WORLD);
                tracing::info!(after_s = now.duration_since(live.first).as_secs_f64(), "BENCH: the world is shown");
                live.step = Step::Stand { at };
                return Push::default();
            }
            let since = now.duration_since(live.first);
            let idle = if busy { idle } else { idle + now.saturating_duration_since(last) };
            live.step = Step::Boot { idle, last: now };
            if let Some(why) = boot_gives_up(idle, since) {
                leave(live, 4, why, &[]);
                return Push::default();
            }
            let a = since >= Duration::from_secs(4) && since.as_millis() % 2000 < 200;
            Push { a, left_stick: None }
        }
        Step::Stand { at } => {
            let Some(d) = now.checked_duration_since(at) else {
                return Push::default();
            };
            let secs = d.as_secs_f32();
            if secs >= 9.0 {
                live.step = Step::Settle { from: now, quiet: None };
                tracing::info!("BENCH: stood up; waiting for the pipelines to settle");
                return Push::default();
            }
            let push = secs < 2.0 || (6.0..8.0).contains(&secs);
            Push { a: false, left_stick: push.then_some((0.0, 1.0)) }
        }
        Step::Settle { from, quiet } => {
            let quiet = if busy { None } else { Some(quiet.unwrap_or(now)) };
            live.step = Step::Settle { from, quiet };
            let settled = quiet.is_some_and(|q| now.duration_since(q) >= QUIET);
            if settled || now.duration_since(from) >= SETTLE_MOST {
                tracing::info!(settled, waited_s = now.duration_since(from).as_secs_f64(), "BENCH: flying");
                fly(live, now);
            }
            Push::default()
        }
        Step::Fly { since } => {
            if let Some(flight) = route::take_flight() {
                landed(live, flight);
            } else if now.duration_since(since) > FLIGHT_MOST {
                route::stop_driven();
                leave(live, 3, "the flight did not end in 5 minutes", &[]);
            }
            Push::default()
        }
        Step::Over => Push::default(),
    }
}

fn fly(live: &mut Live, now: Instant) {
    let Some(city) = route::city() else {
        leave(live, 3, "the built-in route did not parse", &[]);
        return;
    };
    let how = route::Drive { char_z: CHAR_Z, measure: (OPENING_HOLD_S, city.end()), hold_last: 1.0 };
    if !route::drive(city.clone(), how) {
        route::stop_driven();
        route::drive(city, how);
    }
    live.step = Step::Fly { since: now };
}

fn landed(live: &mut Live, flight: route::Flight) {
    if flight.phase == route::GAVE_UP {
        leave(live, 3, "the route could not start (the character never held its first point)", &[]);
        return;
    }
    let lines = summary(&flight);
    if lines.is_empty() {
        leave(live, 3, "too few frames measured", &[]);
        return;
    }
    leave(live, 0, "", &lines);
}

/// The summary lines of a measured flight: the whole window, then each part.
/// Empty with too few frames.
fn summary(flight: &route::Flight) -> Vec<String> {
    let Some(all) = route::Measure::of(flight.samples.iter().map(|s| s.1)) else {
        return Vec::new();
    };
    let mut lines = vec![format!("all: {} (player held {}‰)", all.text(), flight.body_permille)];
    if let Some(city) = route::city() {
        for (i, (name, from, to)) in city.parts().enumerate() {
            let seg = i as u32 + 1;
            if let Some(m) = route::Measure::of(flight.samples.iter().filter(|s| s.0 == seg).map(|s| s.1)) {
                lines.push(format!("{name} ({from}-{to} s): {}", m.text()));
            }
        }
    }
    lines
}

/// Logs the outcome and ends the process from a thread of its own (the poll
/// thread holds the pad source's lock here).
fn leave(live: &mut Live, code: i32, why: &str, lines: &[String]) {
    live.step = Step::Over;
    for line in lines {
        tracing::info!("BENCH RESULT {line}");
    }
    if code == 0 {
        tracing::info!("BENCH DONE ok");
    } else {
        tracing::warn!("BENCH FAILED {why}");
    }
    let _ = std::thread::Builder::new().name("larp-bench: leave".into()).spawn(move || {
        larp_gpu::bench::flush(Duration::from_secs(3));
        super::shutdown();
        larp_core::logging::flush();
        std::process::exit(code);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_has_the_window_and_each_part() {
        let mut samples: Vec<(u32, f32)> = std::iter::repeat_n((1, 20.0), 200).collect();
        samples.extend(std::iter::repeat_n((2, 40.0), 100));
        samples.extend(std::iter::repeat_n((0, 30.0), 10));
        let lines = summary(&route::Flight { phase: route::DONE, body_permille: 998, samples });
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines[0].starts_with("all: fps ") && lines[0].ends_with("frames 310 (player held 998‰)"), "{}", lines[0]);
        assert!(lines[1].starts_with("fast (5-74.2 s): fps 50.0,"), "{}", lines[1]);
        assert!(lines[2].starts_with("slow (78.6-170.1 s): fps 25.0,"), "{}", lines[2]);
        assert!(summary(&route::Flight { phase: route::DONE, body_permille: 0, samples: vec![(1, 5.0)] }).is_empty());
    }

    #[test]
    fn boot_presses_a_then_stands_up_after_the_world() {
        let t0 = Instant::now();
        let mut live = Live { first: t0, step: Step::Boot { idle: Duration::ZERO, last: t0 } };
        let s = Duration::from_secs;
        let ms = Duration::from_millis;
        assert_eq!(advance(&mut live, t0 + ms(2_100), false), Push::default(), "no presses before 4 s");
        assert!(advance(&mut live, t0 + ms(6_100), false).a);
        assert!(!advance(&mut live, t0 + ms(6_300), false).a);
        // Stand: never before 46 s after the first poll.
        live.step = Step::Stand { at: t0 + s(46) };
        assert_eq!(advance(&mut live, t0 + s(40), false), Push::default());
        assert_eq!(advance(&mut live, t0 + s(47), false).left_stick, Some((0.0, 1.0)));
        assert_eq!(advance(&mut live, t0 + s(50), false).left_stick, None);
        assert_eq!(advance(&mut live, t0 + s(53), false).left_stick, Some((0.0, 1.0)));
        advance(&mut live, t0 + s(56), false);
        assert!(matches!(live.step, Step::Settle { .. }));
    }

    #[test]
    fn boot_does_not_count_time_spent_making_pipelines() {
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let mut live = Live { first: t0, step: Step::Boot { idle: Duration::ZERO, last: t0 } };
        // 20 minutes of pipelines being made, then 4 idle minutes, polled every second.
        for i in 1..=1440 {
            advance(&mut live, t0 + s(i), i <= 1200);
        }
        assert_eq!(live.step, Step::Boot { idle: s(240), last: t0 + s(1440) });

        assert_eq!(boot_gives_up(s(240), s(1440)), None);
        assert!(boot_gives_up(s(301), s(301)).is_some_and(|w| w.contains("5 minutes")));
        assert_eq!(boot_gives_up(s(0), s(1799)), None, "pipelines all along: still waiting");
        assert!(boot_gives_up(s(0), s(1801)).is_some_and(|w| w.contains("30 minutes")));
    }
}
