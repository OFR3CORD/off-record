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
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::Result;

pub fn run(jobs: Option<usize>) -> Result<()> {
    let cfg = larp_core::Config::load()?;
    // The cache's folders, as `run` sets them: the translations, and the
    // pipelines' blobs and lists beside them (or where the title's
    // settings or `LARP_PIPELINE_CACHE_DIR` put them, `run::pipelines_dir`).
    let settings = settings_file(&cfg.game_dir.clone().unwrap_or_default(), &cfg.data_dir);
    crate::run::pipeline_choices(&settings);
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

/// The title's settings file, in the data folder under the title's id, as a play finds it
/// (`run::menu_choices`). A play is told the title's executable and reads the id beside it; a
/// launcher starts a pre-compile without saying where the title is (`LARP_GAME_DIR`), and the id was
/// then 0 and the settings nobody's. Then the one title with settings in the data folder is it.
fn settings_file(title_dir: &Path, data_dir: &Path) -> PathBuf {
    let manifest = std::fs::read_to_string(title_dir.join("MicrosoftGame.config")).unwrap_or_default();
    let id = larp_hle::runtime::Title::from_manifest(&manifest).id;
    let only = if id == 0 { only_title(data_dir) } else { None };
    data_dir.join(only.unwrap_or_else(|| format!("{id:08X}"))).join("settings.ini")
}

/// The folder of the one title with a settings file in the data folder; `None` without one and with several.
fn only_title(data_dir: &Path) -> Option<String> {
    let mut titles = std::fs::read_dir(data_dir).ok()?.flatten().filter_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        let id = name.len() == 8 && name.bytes().all(|b| b.is_ascii_hexdigit());
        (id && entry.path().join("settings.ini").is_file()).then_some(name)
    });
    let first = titles.next()?;
    titles.next().is_none().then_some(first)
}

#[cfg(test)]
mod tests {
    use super::settings_file;

    /// The settings are the title's whose folder is named, and without one the only title's there are
    /// settings of: never a guess between two.
    #[test]
    fn a_pre_compile_finds_the_settings_without_being_told_where_the_title_is() {
        let dir = std::env::temp_dir().join(format!("larp-warm-settings-{}", std::process::id()));
        let (data, title, nowhere) = (dir.join("data"), dir.join("title"), dir.join("nowhere"));
        for made in [&title, &data.join("0123ABCD"), &data.join("logs"), &data.join("00000001")] {
            std::fs::create_dir_all(made).unwrap();
        }
        let config = "<Game><TitleId>0123ABCD</TitleId></Game>";
        std::fs::write(title.join("MicrosoftGame.config"), config).unwrap();
        let at = |id: &str| data.join(id).join("settings.ini");
        assert_eq!(settings_file(&nowhere, &data), at("00000000"), "no settings yet");
        std::fs::write(at("0123ABCD"), "").unwrap();
        std::fs::write(at("logs"), "").unwrap();
        assert_eq!(settings_file(&nowhere, &data), at("0123ABCD"), "the only title with settings");
        std::fs::write(at("00000001"), "").unwrap();
        assert_eq!(settings_file(&nowhere, &data), at("00000000"), "two: neither");
        assert_eq!(settings_file(&title, &data), at("0123ABCD"), "the title is named");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
