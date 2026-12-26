//! Shared plumbing for every larp crate and tool.
//!
//! * [`config`]: where the user's files live (never inside the repository).
//! * [`policy`]: the runtime half of rule #1, refusing to write
//!   game-derived data into the source tree.
//! * [`logging`]: one tracing setup for all binaries.

pub mod config;
pub mod i18n;
pub mod leaving;
pub mod logging;
pub mod pad;
pub mod policy;
pub mod supersample;
pub mod switch;
pub mod trimming;

pub use config::Config;
pub use policy::{PolicyError, ensure_outside_repo};

/// The title draws its scene at its output's size, so its own temporal
/// pass only anti-aliases and upscales nothing (`apps/larp`
/// `native_1440p`, before the title runs; Darner bb3dc1ba).
pub static TITLE_SCENE_NATIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Native ultrawide output selected and verified by the runner before GPU startup.
pub static NATIVE_OUTPUT: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();
