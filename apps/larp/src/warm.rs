//! `off-record warm`: the pipelines of the game's earlier runs made for the
//! pipeline cache with no game (`larp_gpu` `pipeline::warm`), the work a
//! run's start otherwise does while the game's menu is held. The cache is
//! set up as `run` sets it up, from the same environment (`launch.ps1
//! -Warm`), and the host device is made the same way, so the translations
//! and the blobs' names are the run's.
//!
//! Standard output gets `warm <made>/<of>` lines (a launcher's progress),
//! then one `warm done` line with the counts; the log goes to standard
//! error as in a run.

use std::io::Write;
use std::time::Instant;

use anyhow::Result;

pub fn run(jobs: Option<usize>) -> Result<()> {
    let cfg = larp_core::Config::load()?;
    // The cache's folders, as `run` sets them: the translations, and the
    // pipelines' blobs and lists beside them (or where the title's
    // settings or `LARP_PIPELINE_CACHE_DIR` put them, `run::pipelines_dir`).
    let title_dir = cfg.game_dir.clone().unwrap_or_default();
    let manifest =
        std::fs::read_to_string(title_dir.join("MicrosoftGame.config")).unwrap_or_default();
    let title = larp_hle::runtime::Title::from_manifest(&manifest);
    let settings = cfg.data_dir.join(format!("{:08X}", title.id)).join("settings.ini");
    larp_hle::modules::d3d12x::use_shader_cache(
        cfg.cache_subdir("shaders")?,
        crate::run::pipelines_dir(&cfg, &settings)?,
    );
    // Our replacement shaders, which some translations take.
    larp_hle::modules::d3d12x::shader_replace::open().map_err(anyhow::Error::msg)?;
    let began = Instant::now();
    let mut out = std::io::stdout().lock();
    let mut last = (u64::MAX, u64::MAX);
    let w = larp_hle::modules::d3d12x::warm(jobs, |made, of| {
        if (made, of) != last {
            last = (made, of);
            let _ = writeln!(out, "warm {made}/{of}");
            let _ = out.flush();
        }
    });
    drop(out);
    let secs = began.elapsed().as_secs_f64();
    tracing::info!(?w, secs, "off-record warm: done");
    println!(
        "warm done: {} listed, {} pipelines, {} on disk already, {} compiled, {} failed, {secs:.1} s",
        w.listed,
        w.queued,
        w.passed_over,
        w.compiled + w.loaded,
        w.failed
    );
    Ok(())
}
