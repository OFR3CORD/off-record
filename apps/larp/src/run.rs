use std::path::Path;

use anyhow::{Context, Result};

use crate::{Console, Unimplemented};

mod tree_quality;

pub fn run(
    exe: &Path,
    unimplemented: Unimplemented,
    strict: bool,
    execute: bool,
    console: Option<Console>,
    stream_budget: Option<u64>,
    card_budget: Option<u64>,
    title_args: &[String],
) -> Result<()> {
    use std::sync::Arc;
    use larp_hle::{HleResolver, HostPolicy};
    use larp_loader::{BindReport, UnimplementedPolicy, WithTitleDlls};

    // A title that relaunched itself: the old process must be gone first.
    larp_hle::modules::lifecycle::wait_for_previous();
    native_controls_drop_bindings();
    let cfg = larp_core::Config::load()?;
    let original = std::fs::read(exe).with_context(|| format!("reading {}", exe.display()))?;
    let prepared = larp_loader::prepare(&original)?;
    let original_hash = prepared.original_hash.clone();
    let hash = prepared.original_hash.to_hex();
    let build = larp_game::identify(&hash);
    match build {
        Some(build) => println!("build          {} ({hash})", build.label),
        None => println!("build          unknown ({hash})"),
    }

    let title_dir = exe.parent().unwrap_or(Path::new("."));
    // A missing manifest leaves id 0 and no storage quota.
    let manifest =
        std::fs::read_to_string(title_dir.join("MicrosoftGame.config")).unwrap_or_default();
    let title = larp_hle::runtime::Title::from_manifest(&manifest);
    let settings = cfg.data_dir.join(format!("{:08X}", title.id)).join("settings.ini");
    let keep = larp_hle::settings::layer_value(&settings, "keep_graphics_pipelines");
    let keep_env = std::env::var_os("LARP_KEEP_GRAPHICS_PIPELINES");
    larp_hle::modules::d3d12x::configure_graphics_pipeline_residency(keep_graphics_pipelines(
        keep_env.as_deref(),
        keep.as_deref(),
    ));
    let images = cfg.cache_subdir("images")?;
    larp_hle::modules::d3d12x::use_shader_cache(cfg.cache_subdir("shaders")?, pipelines_dir(&cfg, &settings)?);
    // Our replacement shaders, before the title starts.
    larp_hle::modules::d3d12x::shader_replace::open().map_err(anyhow::Error::msg)?;
    // DirectStorage's decoded results, beside the translations.
    larp_hle::modules::dstorage::use_cache(cfg.cache_subdir("dstorage")?);
    // Keep an owner in this scope until the watchdog guard has joined its worker.
    let image = Arc::new(larp_loader::load(&prepared, &images)?);
    // The title's watchdog is fed while a draw or dispatch waits for its
    // pipeline (`larp_gpu::pipeline`, "wait for every pipeline").
    if let Some(heartbeat) = larp_loader::watchdog_heartbeat(image.base(), &original_hash) {
        larp_hle::modules::d3d12x::feed_watchdog_at(heartbeat);
    }

    // The program is mapped from the copy `load` wrote: the file's bytes
    // and their patched copy are not read again, and were held for the
    // whole run (two blocks of 114.7 MB each for the title, in
    // physical memory: one run's memory map).
    drop(prepared);
    larp_hle::runtime::set_main_image(image.base());
    larp_hle::runtime::set_image_path(image.base(), exe);
    larp_hle::modules::kernel::set_title_args(exe, title_args);
    println!(
        "mapped at      {:#x} (preferred {:#x})",
        image.base(),
        image.info().image_base
    );
    let resolver = HleResolver::new(if strict {
        HostPolicy::none()
    } else {
        HostPolicy::default()
    });
    let wanted = |dll: &str| title_dll(&resolver.host, dll);
    let storage = cfg.data_subdir(&format!("{:08X}/storage", title.id))?;
    println!(
        "title          {:08X}, storage {} ({} MB)",
        title.id,
        storage.display(),
        title.storage_bytes >> 20
    );
    // The console's fixed drives: the package as `G:`, temporary files `T:`.
    larp_hle::modules::files::mount_at('G', title_dir);
    let temp = cfg.data_subdir(&format!("{:08X}/temp", title.id))?;
    larp_hle::modules::files::mount_at('T', &temp);
    larp_hle::runtime::set_title(larp_hle::runtime::Title { storage, ..title });
    // The command line's console, else the one chosen in the settings menu
    // (kept beside the settings file), else Series X.
    let chosen = larp_hle::settings::chosen_console(&larp_hle::runtime::title().settings_file());
    larp_hle::settings::console_from_command_line(console.is_some());
    let console = console.unwrap_or(if chosen == Some(true) { Console::SeriesS } else { Console::SeriesX });
    larp_hle::console::set(match console {
        Console::SeriesX => larp_hle::console::Console::SeriesX,
        Console::SeriesS => larp_hle::console::Console::SeriesS,
    });
    println!("console        {}", larp_hle::console::current().name());
    // No output size chosen: the monitor's, where it is smaller than the title's 3840x2160.
    larp_hle::settings::fit_resolution_to_monitor(
        &larp_hle::runtime::title().settings_file(),
        matches!(console, Console::SeriesS),
        monitor_size(),
    );
    larp_hle::cardmem::ask(card_budget.map(|mb| mb << 20));
    let mut dlls = larp_loader::load_title_dlls(image.info(), title_dir, &images, &wanted)?;
    for (name, dll) in &dlls {
        println!("title dll      {name} at {:#x}", dll.base());
        larp_hle::runtime::set_image_path(dll.base(), &title_dir.join(name));
    }
    title_plugins(&mut dlls, title_dir, &images, &wanted);

    let policy = match unimplemented {
        Unimplemented::Trap => UnimplementedPolicy::Trap,
        Unimplemented::Zero => UnimplementedPolicy::ReturnZero,
    };
    let with_dlls = WithTitleDlls {
        inner: &resolver,
        dlls: &dlls,
    };
    // The title's Bink exports go through the movie skipper when
    // LARP_SKIP_BINK / LARP_SKIP_INTRO ask for it (bound as before otherwise).
    let with_dlls = larp_hle::modules::bink::SkipMovies { inner: &with_dlls };
    let show = |name: &str, report: BindReport| {
        println!(
            "bound          {name}: {} hle, {} host, {} title, {} missing",
            report.hle,
            report.host,
            report.title,
            report.missing.len()
        );
        for m in &report.missing {
            println!("  missing      {}!{}", m.dll, m.symbol);
        }
    };
    for (name, dll) in &dlls {
        show(name, dll.bind_imports(&with_dlls, policy)?);
    }
    let exe_name = exe.file_name().unwrap_or_default().to_string_lossy();
    show(&exe_name, image.bind_imports(&with_dlls, policy)?);
    if !execute {
        println!("not executing (pass --execute to start the title)");
        return Ok(());
    }

    // Native PlayStation button prompts (Cross / Circle / Square / Triangle / L1-R2 / Touchpad)
    // and PC Keyboard key-cap prompts:
    //   LARP_PROMPTS=auto (default), chosen once at start:
    //     LARP_CONTROLS=mnk                      -> keyboard key caps
    //     a DualSense/DS4 pad is connected       -> PlayStation prompts
    //     LARP_CONTROLS=pad, or an XInput pad    -> stock Xbox prompts
    //     no controller at all                   -> keyboard key caps
    //   LARP_PROMPTS=playstation|ps|dualsense: force PlayStation prompts
    //   LARP_PROMPTS=keys|keycaps|keyboard|kb: force PC keyboard key-cap prompts
    //   LARP_PROMPTS=xbox: keep stock Xbox prompts
    {
        let style = match prompts_asked(std::env::var_os("LARP_PROMPTS").as_deref()) {
            PromptsAsked::Auto => auto_prompt_style(),
            PromptsAsked::Xbox => None,
            PromptsAsked::Forced(style) => Some(style),
        };
        if let Some(style) = style {
            let label = match style {
                larp_game::prompts::Style::PlayStation => "PlayStation symbols",
                larp_game::prompts::Style::KeyCaps => "Keyboard key caps",
            };
            
            if style == larp_game::prompts::Style::KeyCaps
                && larp_hle::modules::gameinput::mouse::mnk_enabled()
            {
                larp_game::prompts::use_bound_keys(
                    larp_hle::modules::gameinput::mouse::bound_keys(),
                );
            }
            
            if let Some(b) = build {
                match unsafe { larp_game::prompts::hook::install(&image, b.key_prompts, style) } {
                    Ok(()) => println!("prompts        {label}: hook placed"),
                    Err(refused) => println!("prompts        {label}: {refused}"),
                }
            }
        }
        larp_hle::modules::gameinput::install_dualsense_triggers();
    }
    // Reserve a virtual-only cushion below 4 GiB before the host D3D12 device
    // (e.g. AMD `amdxc64.dll`) is created, so the title's 32-bit descriptor
    // heap reservation always fits.
    larp_hle::modules::xmem::reserve_low4g_cushion();
    // Release DualSense adaptive triggers and stop pad rumble if `run` returns
    // normally or unwinds after startup.
    struct PadReleaseGuard;
    impl Drop for PadReleaseGuard {
        fn drop(&mut self) {
            larp_hle::modules::gameinput::shutdown();
        }
    }
    let _pad_release = PadReleaseGuard;
    // Which processors title threads run on, before anything starts one.
    larp_hle::modules::placement::start();
    // The settings file before the hooks that read it.
    larp_hle::settings::load(larp_hle::runtime::title().settings_file());
    let series_s = matches!(console, Console::SeriesS);
    // Supersampling (`LARP_SUPERSAMPLING`, Darner 3054daf6): the title's output above the
    // window's size, filtered down to it at the present (`larp_core::supersample`).
    supersampling(larp_hle::settings::requested_window(), series_s);
    if let Some(res) = larp_hle::settings::requested_resolution() {
        if matches!(res, (3440, 1440) | (5120, 1440)) {
            let legacy = if larp_hle::modules::d3d12x::virtual_hud() {
                anyhow::ensure!(!series_s, "experimental virtual HUD requires Series X");
                let size = larp_hle::modules::d3d12x::selected_virtual_size(res)
                    .context("HUD dimensions exceed supported texture limits")?;
                crate::hud_virtual::install(image.base(), &hash, &original, res)?;
                size
            } else {
                (3840, 2160)
            };
            // SAFETY: the mapped image is live and no title thread has started.
            unsafe { crate::hooks::ultrawide_output(&hash, image.base(), series_s, res, legacy)? };
            let _ = larp_core::NATIVE_OUTPUT.set(res);
            println!("resolution     native SDR display mode {}x{}", res.0, res.1);
        } else {
            crate::hooks::ui_pool_for_resolution(&hash, image.base(), series_s, res);
        }
    } else if matches!(console, Console::SeriesS) {
        larp_hle::modules::d3d12x::set_default_present_cap(1920, 1080);
    }
    drop(original);
    larp_loader::report_crashes();
    larp_loader::log_crashes_to(temp.with_file_name("crashes.log"));
    // A crash inside a driver's compiler names the pipeline being made (Darner d085413c).
    larp_loader::note_crashing_thread(larp_gpu::pipeline::making_on_this_thread);
    larp_hle::modules::kernel::report_host_aborts();
    larp_hle::runtime::use_console_timers();
    // Every thread's stack when the title stops for good (the stall observer).
    larp_hle::modules::d3d12x::stacks_at_stall(larp_loader::dump_stacks);
    // Who runs and who waits in a late frame (`LARP_LATE_FRAMES=<ms>`; on for the test channel).
    if larp_gpu::channel::measuring("LARP_LATE_FRAMES") {
        let ms = std::env::var("LARP_LATE_FRAMES").ok().and_then(|v| v.trim().parse::<u64>().ok()).filter(|&ms| ms > 1);
        larp_loader::watch_late_frames(ms.unwrap_or(0), || {
            let (presents, runs, world, presenter) = larp_gpu::hitch::frame_now();
            larp_loader::LateFrame { presents, runs, world, presenter }
        });
    }
    #[cfg(feature = "diagnostics")]
    diagnostics();
    // Before any hook: it aims the title's instructions at moved arrays, and a detour's copy of some would not follow.
    crate::subrender::recording_threads(&hash, image.base());
    bvh_builder(&image, &hash)?;
    crate::hooks::constant_uploads(&hash, image.base());
    crate::hooks::fence_wait(&hash, image.base());
    crate::hooks::audio_mix_unlock(&hash, image.base());
    crate::hooks::spatial_audio_init(&hash, image.base());
    crate::hooks::capacities(&hash, image.base());
    crate::hooks::range_allocator(&hash, image.base());
    crate::pieces::install(&hash, image.base()).map_err(anyhow::Error::msg)?;
    crate::hooks::stream_pager(&hash, image.base(), stream_budget.map(|mb| mb << 20)).map_err(anyhow::Error::msg)?;
    crate::mips::install(&hash, image.base()).map_err(anyhow::Error::msg)?;
    crate::hooks::streamed_final(&hash, image.base());
    larp_hle::mouselook::install_for(&hash, image.base());
    crate::hooks::render_phases(&hash, image.base());
    crate::hooks::render_phases_create(&hash, image.base());
    crate::hooks::reflex(&hash, image.base());
    crate::hooks::global_tables(&hash, image.base());
    crate::hooks::descriptor_tables(&hash, image.base());
    crate::hooks::wcheap_final(&hash, image.base());
    dlss(&hash, &image)?;
    // The scene at the output's full size with Upscaler off (`native_1440p`, Darner 43f6a740/c87806e6).
    crate::native_1440p::install(&hash, image.base(), matches!(console, Console::SeriesX));
    if larp_hle::modules::d3d12x::virtual_hud()
        && let Some(mode) = larp_game::hooks::hooks(&hash).and_then(|hooks| hooks.upscaler_mode)
        && let Some(&output) = larp_core::NATIVE_OUTPUT.get()
        && crate::hooks::frame_reset_for_hud(image.base(), &mode)
    {
        crate::hud_virtual::configure_live(image.base(), image.base() + mode.reset_request, output);
    }
    crate::hooks::view_pool_free(&hash, image.base());
    crate::hooks::stream_band_choice(&hash, image.base());
    crate::hooks::settings(&hash, image.base());
    // SAFETY: the loaded image is live and no title thread has started.
    unsafe { tree_quality::install(&hash, &image)? };
    crate::hooks::lod_scale(&hash, image.base());
    crate::hooks::first_person(&hash, image.base());
    crate::hooks::turn_limit(&hash, image.base());
    crate::hooks::record_pool(&hash, image.base());
    crate::hooks::rain_height_range(&hash, image.base());
    // The mouse on the world map (the supported build only), before the title runs.
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { larp_hle::mapmouse::install(image.base()) };
    crate::copyback::install(&hash, image.base()).map_err(anyhow::Error::msg)?;
    #[cfg(feature = "diagnostics")]
    crate::hooks::mip_counts(&hash, image.base());
    #[cfg(feature = "diagnostics")]
    crate::hooks::speech(&hash, image.base());
    crate::hooks::video_planes(&hash, image.base());
    crate::heap_events::heap_events(&hash, image.base());
    crate::model_slots::model_slots(&hash, image.base());
    crate::stall_dump::install(&hash, image.base());
    // Ported from Darner (GPL-3.0-or-later), apps/darner/src/run.rs (record guard install).
    crate::record_guard::install(&hash, image.base());
    // The phone's exposure step for a frame (PengVIn 9293224).
    crate::phone_exposure::install(&hash, image.base());
    // SAFETY: the image is mapped and its threads have not started; `identify` compared its hash.
    unsafe { crate::reflections::install(larp_game::identify(&hash).is_some(), image.base()) };
    // Screen effects the title's code makes: aim and speed vignette, lens flare (both on
    // unless their switch says off; `screen_patches`).
    // SAFETY: the mapped title image; no title thread runs yet.
    #[cfg(windows)]
    unsafe {
        screen_patches(image.base(), image.info().size_of_image as usize)
    };
    // The first speed of an object just made (dots in the ray-traced sun shadows of still things,
    // `LARP_FIRST_SPEED`; larp-more-better PR #578).
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { larp_hle::first_speed::install(&hash, image.base()) };
    // Direct 1:1 mouse camera (`LARP_MOUSE_CAMERA=direct`), before the title runs.
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { larp_hle::mousehook::install(image.base()) };
    // Keyboard driving and the vehicle camera auto-center switch (both opt-in).
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { larp_hle::vehicle::install(&hash, image.base()) };
    // The title's script update (the supported build): the features that call its
    // script functions run after it, on the script thread (`larp_hle::scripthook`).
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { larp_hle::scripthook::install(&hash, image.base()) };
    // A row of ours in the title's own settings menu (`LARP_TITLE_MENU`, off by default).
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { larp_hle::titlemenu::install(&hash, image.base()) };
    // Xbox impulse triggers: the title's trigger levels and vehicle feedback
    // (on unless LARP_IMPULSE_TRIGGERS=0).
    // SAFETY: the mapped title image; no title thread runs yet.
    unsafe { larp_hle::impulse::install(&hash, image.base()) };
    // Waking the title's job workers at its main thread's joins
    // (`LARP_JOIN_WAKE`, on by default; ported from jaxe).
    // SAFETY: as above.
    unsafe { larp_hle::joinwake::install(&hash, image.base()) };
    // The trainer (F10 > Trainer, the supported build): its script functions checked and
    // its tick registered on the script update hooked above; it does nothing until
    // an option is turned on.
    larp_hle::trainer::install();
    let late = LateDlls {
        host: resolver.host.clone(),
        title_dir: title_dir.to_owned(),
        cache_dir: images,
        policy,
        mapped: std::sync::Mutex::new(dlls.clone()),
        lock: LoaderLock::default(),
    };
    larp_hle::runtime::set_title_dll_loader(Box::new(move |file| {
        late.load(file, show).map_err(|e| format!("{e:#}"))
    }));
    // Start only after setup succeeds, immediately before title code can run.
    // The guard joins its worker before the mapped image is released.
    let _title_watchdog = quiet_title_watchdog(image.base(), &original_hash);
    // SAFETY: imports are bound; from here on we run title code.
    let main =
        unsafe { image.clone().spawn_main(dlls, larp_hle::modules::placement::title_thread)? };
    let code = main
        .join()
        .map_err(|_| anyhow::anyhow!("title main thread panicked"))??;
    drop(_title_watchdog);
    println!("title exited with {code}");
    if larp_core::leaving::has_foreign_code() {
        // The title's main thread returned. Past here the process would end by the ordinary way.
        larp_hle::modules::lifecycle::end_mods(std::time::Instant::now());
        tracing::info!(code, "larp: ending at once, without the libraries' clean-up (the title returned)");
        larp_core::leaving::leave();
        larp_core::logging::shutdown();
        larp_core::leaving::end_hard(0)
    }
    Ok(())
}

/// The folder compiled pipelines are kept in: `LARP_PIPELINE_CACHE_DIR`,
/// else `pipeline_cache_dir` of the title's settings file (read here, before
/// the title starts), else the cache's `pipelines`. A folder asked for that
/// is inside the source tree or cannot be made is said once, and the
/// cache's is used.
pub(crate) fn pipelines_dir(cfg: &larp_core::Config, settings: &Path) -> Result<std::path::PathBuf> {
    use larp_core::config::{PipelinesFrom, cache_dir_at, pipelines_override};
    let setting = larp_hle::settings::layer_value(settings, "pipeline_cache_dir");
    let env = std::env::var_os("LARP_PIPELINE_CACHE_DIR");
    if let Some((dir, from)) = pipelines_override(env.as_deref(), setting.as_deref()) {
        let by = match from {
            PipelinesFrom::Env => "LARP_PIPELINE_CACHE_DIR".to_owned(),
            PipelinesFrom::Settings => format!("pipeline_cache_dir in {}", settings.display()),
        };
        match cache_dir_at(&dir) {
            Ok(dir) => {
                let fixed = from == PipelinesFrom::Env && pipelines_override(None, setting.as_deref()).is_some();
                println!(
                    "pipelines      kept in {} (from {by}){}",
                    dir.display(),
                    if fixed { "; fixed by the environment: pipeline_cache_dir (LARP_PIPELINE_CACHE_DIR)" } else { "" }
                );
                return Ok(dir);
            }
            Err(e) => tracing::warn!(
                "pipeline cache: {} (from {by}) cannot be used ({e:#}); the cache's pipelines folder is used",
                dir.display()
            ),
        }
    }
    cfg.cache_subdir("pipelines")
}

/// Whether warmed graphics pipelines stay resident: `LARP_KEEP_GRAPHICS_PIPELINES`
/// when set, else `keep_graphics_pipelines` in settings.ini. The variable is read
/// trimmed, as `LARP_PRELOAD` is: cmd's `set LARP_KEEP_GRAPHICS_PIPELINES=1 && ...`
/// leaves `1 `, which was read as off with no word. Any value but `0` or `1` is
/// still off, and is now said.
fn keep_graphics_pipelines(env: Option<&std::ffi::OsStr>, setting: Option<&str>) -> bool {
    let Some(value) = env else {
        return setting == Some("on");
    };
    match value.to_str().map(str::trim) {
        Some("1") => true,
        Some("0") => false,
        _ => {
            tracing::warn!(
                value = ?value,
                "LARP_KEEP_GRAPHICS_PIPELINES: not 0 or 1, graphics pipelines are not kept resident"
            );
            false
        }
    }
}

#[cfg(test)]
mod pipeline_residency_tests {
    use super::keep_graphics_pipelines;
    use std::ffi::OsStr;

    #[test]
    fn residency_is_opt_in_and_environment_overrides_the_settings_file() {
        assert!(!keep_graphics_pipelines(None, None));
        assert!(!keep_graphics_pipelines(None, Some("default")));
        assert!(!keep_graphics_pipelines(None, Some("off")));
        assert!(keep_graphics_pipelines(None, Some("on")));
        assert!(keep_graphics_pipelines(Some(OsStr::new("1")), Some("off")));
        assert!(!keep_graphics_pipelines(Some(OsStr::new("0")), Some("on")));
        assert!(!keep_graphics_pipelines(Some(OsStr::new("invalid")), Some("on")));
    }

    #[test]
    fn the_environment_value_is_read_trimmed() {
        // cmd's `set NAME=1 && larp ...` keeps the space before `&&`.
        assert!(keep_graphics_pipelines(Some(OsStr::new("1 ")), None));
        assert!(keep_graphics_pipelines(Some(OsStr::new(" 1\t")), Some("off")));
        assert!(!keep_graphics_pipelines(Some(OsStr::new("0 ")), Some("on")));
        assert!(!keep_graphics_pipelines(Some(OsStr::new("")), Some("on")));
        assert!(!keep_graphics_pipelines(Some(OsStr::new("11")), None));
    }
}

/// The title's calls into the console's ray-tracing structure builder
/// (`XboxBvhBuilder.dll`) go to `larp_gpu::bvh`, which answers the prebuild with the host's
/// sizes and the build, rehydrate and copy calls with host structures alone (the prebuild with
/// the DLL's own when the host has no ray tracing), and the title's structure memory is the
/// layer's buffers (`crate::hooks::bvh_memory`). Only if all four imports are there and both
/// memory functions are detoured; else no import is touched (a detour placed runs the function
/// as it was), and nothing builds the title's structures.
fn bvh_builder(image: &larp_loader::LoadedImage, hash: &str) -> Result<()> {
    use larp_hle::bvh;
    const DLL: &str = "xboxbvhbuilder";
    const PREBUILD: &str = "?GetRaytracingAccelerationStructurePrebuildInfo@XboxBvhBuilder@@";
    let imports = [
        (PREBUILD, bvh::prebuild as *const () as usize),
        ("?BuildRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@", bvh::build as *const () as usize),
        ("?RehydrateRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@", bvh::rehydrate as *const () as usize),
        ("?CopyRaytracingAccelerationStructure@XboxBvhBuilder@@", bvh::copy as *const () as usize),
    ];
    // All four first: one missing, or bound to nothing (the prebuild's is called without host
    // ray tracing), leaves every slot as it was.
    let bound = |symbol: &str| image.bound_import(DLL, symbol).is_some_and(|(_, at)| at != 0);
    if let Some((missing, _)) = imports.iter().find(|(symbol, _)| !bound(symbol)) {
        tracing::warn!("hook: none for the ray-tracing structure builder: no bound import {missing}");
        return Ok(());
    }
    if !crate::hooks::bvh_memory(hash, image.base()) {
        tracing::warn!("hook: none for the ray-tracing structure builder: its structure memory's functions are not detoured");
        return Ok(());
    }
    let mut console_prebuild = 0;
    for (symbol, entry) in imports {
        let original = image.hook_import(DLL, symbol, entry)?;
        if symbol == PREBUILD {
            console_prebuild = original.unwrap_or(0);
        }
        tracing::debug!("hook: {symbol} (host ray tracing)");
    }
    bvh::now_hooked(console_prebuild);
    Ok(())
}

/// Unless `LARP_UPSCALER=off` (or `0`): the title's FidelityFX upscaler is answered
/// by DLSS, FSR or DittoSR (`larp_gpu::dlss`, `larp_gpu::fsr`): the four
/// FidelityFX imports go to the layer and the title's upscaler pick is
/// detoured to the FidelityFX path. Everything is checked first (the build's
/// hooks, the imports, NGX, AMD's runtime and DittoSR's on the host device);
/// each one missing is said, and with none the title is left as it is.
fn dlss(hash: &str, image: &larp_loader::LoadedImage) -> Result<()> {
    use larp_hle::dlss;
    const DLL: &str = "amd_fidelityfx_loader_xbox";
    let mode = larp_game::hooks::hooks(hash).and_then(|h| h.upscaler_mode);
    if !dlss::wanted() {
        if let Some(mode) = mode {
            crate::hooks::upscaler_mode_pick_only(image.base(), &mode);
        }
        return Ok(());
    }
    let not_used = |why: &str| {
        println!("dlss           not used: {why}");
        dlss::not_used(why);
        if let Some(mode) = mode {
            crate::hooks::upscaler_mode_pick_only(image.base(), &mode);
        }
    };
    let Some(mode) = mode else {
        println!("dlss           not used: no hooks for this build (the upscaler's pick)");
        dlss::not_used("no hooks for this build (the upscaler's pick)");
        return Ok(());
    };
    let imports = [
        ("ffxCreateContext", dlss::create_context as *const () as usize),
        ("ffxDestroyContext", dlss::destroy_context as *const () as usize),
        ("ffxDispatch", dlss::dispatch as *const () as usize),
        ("ffxQuery", dlss::query as *const () as usize),
    ];
    if let Some((missing, _)) = imports.iter().find(|(symbol, _)| image.bound_import(DLL, symbol).is_none()) {
        not_used(&format!("no import {missing}"));
        return Ok(());
    }
    // Each upscaler readied by itself: one missing leaves the other.
    let mut ready = false;
    let (amd, ditto) = (larp_hle::ffx::Library::Amd, larp_hle::ffx::Library::Ditto);
    for (upscaler, name, prepared) in [
        (dlss::DLSS, "DLSS", dlss::prepare()),
        (dlss::FSR, "FSR", larp_hle::fsr::prepare(amd)),
        (dlss::DITTO, "DittoSR", larp_hle::fsr::prepare(ditto)),
    ] {
        match prepared {
            Ok(line) => {
                println!("dlss           {name}: {line}");
                ready = true;
            }
            Err(why) => {
                println!("dlss           {name} not there: {why}");
                dlss::missing(upscaler, &why);
            }
        }
    }
    if !ready {
        not_used("neither DLSS, FSR nor DittoSR is there");
        // #4191: frame generation goes by the layer's upscaler, and the menu
        // still takes it; said here, with what an UPDATE package alone lacks.
        println!("dlss           no frame generation in this run either: it goes by the layer's upscaler");
        if let Some(hint) = std::env::current_exe().ok().as_deref().and_then(Path::parent).and_then(runtimes_hint) {
            println!("dlss           {hint}");
        }
        return Ok(());
    }
    // The imports first: only the FidelityFX path calls them, and it is not
    // taken until the pick is detoured. The console's FidelityFX code is
    // never called.
    for (symbol, entry) in imports {
        image.hook_import(DLL, symbol, entry)?;
        tracing::debug!("hook: {symbol} (LARP_UPSCALER)");
    }
    if crate::hooks::upscaler_mode(image.base(), &mode) {
        // Frame generation goes by the upscaler dispatch's inputs.
        crate::hooks::camera_source(hash, image.base());
        // Each generator's answer: NGX's where DLSS's prepare made it
        // ready, AMD's where its runtime loads (`larp_hle::ffx::prepare`).
        for line in larp_hle::dlssfg::prepare() {
            println!("dlss           {line}");
        }
        apply_rr_patches(hash, image.base());
    }
    Ok(())
}

/// The screen effects that patch the title (`LARP_NO_AIM_VIGNETTE=1`,
/// `LARP_NO_LENS_FLARE=1`; each on, as the title has it, without its switch), on
/// the image of `size` bytes at `base`. Its bytes are compared first: another
/// build is left alone. Ported from Darner's `apps/darner/src/picture.rs`
/// (`title_patches`, trustno1-coder), without its weather patch.
///
/// # Safety
/// The image stays mapped, and nothing of it has run yet.
#[cfg(windows)]
unsafe fn screen_patches(base: usize, size: usize) {
    use larp_loader::title_patch::{Patched, apply_aim_vignette, apply_lens_flare};
    let say = |name: &str, what: &str, done: Patched| match done {
        Patched::Done => println!("title patch    {what} ({name})"),
        Patched::Differs => println!("title patch    {name} left out: the title's bytes are not the ones expected (another build?)"),
        Patched::Failed(why) => println!("title patch    {name} left out: {why}"),
    };
    type Apply = unsafe fn(usize, usize) -> Patched;
    let asked: [(&str, &str, Apply); 2] = [
        ("LARP_NO_AIM_VIGNETTE", "no vignette when aiming or moving fast", apply_aim_vignette),
        ("LARP_NO_LENS_FLARE", "no lens flare", apply_lens_flare),
    ];
    for (name, what, apply) in asked {
        if std::env::var(name).as_deref() == Ok("1") {
            // SAFETY: the caller's.
            say(&format!("{name}=1"), what, unsafe { apply(base, size) });
        }
    }
}

/// Applies the title patches for DLSS Ray Reconstruction (`LARP_RR=1`) when
/// NGX confirmed Ray Reconstruction support at startup (Darner e110c35b, 2ab2c2fd,
/// 566b54eb, a89e360f, 570ecabd; Paul Hachmang).
fn apply_rr_patches(hash: &str, base: usize) {
    use larp_hle::dlss;
    if !dlss::rr_ready() {
        return;
    }
    let Some(sites) = larp_game::identify(hash)
        .map(|b| b.rr_patches)
        .filter(|sites| !sites.is_empty())
    else {
        println!("title patch    LARP_RR=1: Ray Reconstruction patches are not known for this build");
        return;
    };
    let quality = larp_hle::settings::rr_reflection_quality();
    dlss::set_reflection_quality(quality);
    let mut applied = 0usize;
    for p in sites {
        // SAFETY: the build hash matches `KNOWN_BUILDS`, `larp_loader::patch` verifies
        // the exact stock bytes before writing, and no title thread has started yet.
        match unsafe { larp_loader::patch(base + p.rva, p.expect, p.write) } {
            Ok(()) => applied += 1,
            Err(e) => {
                tracing::warn!("title patch    LARP_RR=1, {} at title+{:#x} not applied: {e}", p.name, p.rva);
            }
        }
    }
    if applied == sites.len() {
        dlss::set_reflection_routes(true, true);
        let tier = match quality {
            0 => "low (full-grid, adaptive 1/16-1/4 spp)",
            1 => "medium (full-grid, adaptive 1/8-1/2 spp)",
            2 => "high (full-grid, adaptive 1/4-1.00 spp)",
            _ => "ultra (full-grid, 1.00 spp)",
        };
        println!("title patch    LARP_RR=1: {applied} Ray Reconstruction patches applied; reflection_quality={tier}");
    } else {
        println!("title patch    LARP_RR=1: only {applied}/{} Ray Reconstruction patches applied; reflection routes kept stock", sites.len());
    }
}

/// What to say where neither the `fsr` nor the `dlss` folder is in
/// `exe_dir` (off-record.exe's): an UPDATE package extracted into a new folder
/// has neither, and then no upscaler or frame generation of the layer's.
fn runtimes_hint(exe_dir: &Path) -> Option<&'static str> {
    (!exe_dir.join("fsr").is_dir() && !exe_dir.join("dlss").is_dir()).then_some(
        "neither an fsr nor a dlss folder is beside off-record.exe: the FULL package carries both, the UPDATE package neither (it goes over a FULL install)",
    )
}

#[cfg(test)]
mod runtimes_hint_tests {
    /// #4191: the UPDATE package alone has no `fsr` folder.
    #[test]
    fn the_hint_is_given_only_where_both_folders_are_missing() {
        let dir = std::env::temp_dir().join(format!("larp-runtimes-hint-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(super::runtimes_hint(&dir).is_some());
        std::fs::create_dir_all(dir.join("fsr")).unwrap();
        assert!(super::runtimes_hint(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The debugging aids (README): scheduled stack dumps.
#[cfg(feature = "diagnostics")]
fn diagnostics() {
    larp_loader::dump_stacks_on_schedule();
    larp_hle::modules::audio::timing_probe();
}

/// DLLs the host or our runtime provide are never taken from the title.
/// `LARP_CONTROLS=native`: a title plug-in owns the keyboard and mouse, so
/// our bindings file (`LARP_MNK_BINDINGS`) is neither read nor handed on to
/// the title's process environment, where a plug-in could find and change it.
fn native_controls_drop_bindings() {
    use larp_hle::modules::gameinput::mouse::{ControlsMode, controls_mode};
    if controls_mode() != ControlsMode::Native {
        return;
    }
    if std::env::var_os("LARP_MNK_BINDINGS").is_some() {
        println!("controls       native: LARP_MNK_BINDINGS dropped (a plug-in owns keyboard and mouse)");
        tracing::warn!("controls: LARP_CONTROLS=native wins over LARP_MNK_BINDINGS: bindings.ini is not used");
        // SAFETY: at the start, before any thread of ours reads the environment.
        unsafe { std::env::remove_var("LARP_MNK_BINDINGS") };
    } else {
        println!("controls       native: a plug-in owns keyboard and mouse, Off Record's own are off");
    }
}

/// `LARP_TITLE_PLUGINS=<path>[;<path>...]`: DLLs from outside the title's
/// folder (a launcher's mods), each mapped like the title's own DLLs and
/// after them (`larp_loader::load_title_plugin`), so its `DllMain` runs
/// after theirs and before the title's entry point. The title's folder is
/// not touched. One that is missing or does not map is said and left out.
fn title_plugins(
    dlls: &mut Vec<(String, larp_loader::LoadedImage)>,
    title_dir: &Path,
    cache_dir: &Path,
    wanted: &dyn Fn(&str) -> bool,
) {
    let Some(list) = std::env::var_os("LARP_TITLE_PLUGINS") else { return };
    for path in plugin_paths(&list.to_string_lossy()) {
        if !path.is_file() {
            println!("title plugin   {} not found: left out", path.display());
            tracing::warn!(path = %path.display(), "title plug-in not found: left out");
            continue;
        }
        match larp_loader::load_title_plugin(&path, title_dir, cache_dir, dlls, wanted) {
            Ok(new) => {
                let last = new.len().saturating_sub(1);
                for (i, (name, dll)) in new.into_iter().enumerate() {
                    // The plug-in by its own path: it finds its files beside itself.
                    let from = if i == last { path.clone() } else { title_dir.join(&name) };
                    let kind = if i == last { "title plugin" } else { "title dll" };
                    println!("{kind:<14} {name} at {:#x} ({})", dll.base(), from.display());
                    larp_hle::runtime::set_image_path(dll.base(), &from);
                    dlls.push((name, dll));
                }
            }
            Err(e) => {
                println!("title plugin   {}: left out: {e:#}", path.display());
                tracing::warn!(path = %path.display(), "title plug-in left out: {e:#}");
            }
        }
    }
}

/// The paths of a `LARP_TITLE_PLUGINS` list: `;`-separated, blanks and
/// quotes around each trimmed, empty ones skipped.
fn plugin_paths(list: &str) -> Vec<std::path::PathBuf> {
    list.split(';')
        .map(|p| p.trim().trim_matches('"').trim())
        .filter(|p| !p.is_empty())
        .map(std::path::PathBuf::from)
        .collect()
}

#[cfg(test)]
mod plugin_list_tests {
    use super::plugin_paths;
    use std::path::PathBuf;

    #[test]
    fn plugin_list_splits_trims_and_skips_empties() {
        assert_eq!(
            plugin_paths(r#" C:\a\b.dll ;;"D:\c d\e.dll";"#),
            [PathBuf::from(r"C:\a\b.dll"), PathBuf::from(r"D:\c d\e.dll")]
        );
        assert!(plugin_paths("").is_empty());
        assert!(plugin_paths(" ; ").is_empty());
    }
}

fn title_dll(host: &larp_hle::HostPolicy, dll: &str) -> bool {
    !host.allows(dll) && !larp_hle::registry().iter().any(|m| m.serves(dll))
}

/// Title DLLs the title loads itself (`LoadLibrary`) that nothing imports,
/// e.g. The title's upscaler behind its FidelityFX loader.
struct LateDlls {
    host: larp_hle::HostPolicy,
    title_dir: std::path::PathBuf,
    cache_dir: std::path::PathBuf,
    policy: larp_loader::UnimplementedPolicy,
    /// Every title DLL mapped so far, to bind new ones against.
    mapped: std::sync::Mutex<Vec<(String, larp_loader::LoadedImage)>>,
    lock: LoaderLock,
}

impl LateDlls {
    /// Every `LoadLibrary` of the title comes here first. Returns a title
    /// image called `file`, mapping it and the title DLLs it needs first,
    /// binding them and running their `DllMain` on the calling thread, as
    /// the Windows loader would; `None` if `file` is no title image.
    fn load(
        &self,
        file: &str,
        show: impl Fn(&str, larp_loader::BindReport),
    ) -> Result<Option<usize>> {
        use larp_hle::runtime::{forget_image, image_named, set_image_path};
        // Waits while another thread initialises a DLL; a `DllMain` that
        // loads another DLL re-enters.
        self.lock.hold(|| {
            if let Some(base) = image_named(file) {
                return Ok(Some(base));
            }
            let new = {
                let mut mapped = self.mapped.lock().unwrap_or_else(|e| e.into_inner());
                let wanted = |dll: &str| title_dll(&self.host, dll) && image_named(dll).is_none();
                let new = larp_loader::load_title_dll(
                    file,
                    &self.title_dir,
                    &self.cache_dir,
                    &wanted,
                )?;
                let hle = larp_hle::HleResolver::new(self.host.clone());
                let old = larp_loader::WithTitleDlls {
                    inner: &hle,
                    dlls: &mapped,
                };
                let resolver = larp_loader::WithTitleDlls {
                    inner: &old,
                    dlls: &new,
                };
                // As at startup: Bink imports of DLLs loaded later too.
                let resolver = larp_hle::modules::bink::SkipMovies { inner: &resolver };
                for (name, dll) in &new {
                    println!(
                        "title dll      {name} at {:#x} (loaded by the title)",
                        dll.base()
                    );
                    show(name, dll.bind_imports(&resolver, self.policy)?);
                    set_image_path(dll.base(), &self.title_dir.join(name));
                }
                // Visible before their `DllMain`s run, which may load more.
                mapped.extend(new.iter().cloned());
                new
            };
            let failed = new.iter().enumerate().find_map(|(i, (name, dll))| {
                // SAFETY: bound above, dependencies attached first.
                let attached = unsafe { dll.attach() };
                attached
                    .err()
                    .map(|e| (i, e.context(format!("attaching {name}"))))
            });
            let Some((i, error)) = failed else {
                return Ok(new.last().map(|(_, dll)| dll.base()));
            };
            // As `LoadLibrary` does when a `DllMain` fails: detach what this
            // load attached (the failed one too) and unmap all of it.
            let bases: Vec<_> = new.iter().map(|(_, d)| d.base()).collect();
            self.mapped
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|(_, d)| !bases.contains(&d.base()));
            for (_, done) in new[..=i].iter().rev() {
                // SAFETY: attached (or failing to) on this thread just now.
                unsafe { done.detach() };
            }
            for (_, dll) in new {
                forget_image(dll.base());
                // SAFETY: detached, and no title code holds it yet.
                unsafe { dll.unload() };
            }
            Err(error)
        })
    }
}

/// The Windows loader lock's shape: one thread at a time, re-entered by
/// the thread that holds it.
#[derive(Default)]
struct LoaderLock {
    owner: std::sync::Mutex<(Option<std::thread::ThreadId>, usize)>,
    free: std::sync::Condvar,
}

impl LoaderLock {
    fn hold<T>(&self, f: impl FnOnce() -> T) -> T {
        let me = std::thread::current().id();
        let lock = || self.owner.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut owner = lock();
            while owner.0.is_some_and(|o| o != me) {
                owner = self.free.wait(owner).unwrap_or_else(|e| e.into_inner());
            }
            *owner = (Some(me), owner.1 + 1);
        }
        // Released on every path out of `hold`, including a panicking `f`:
        // otherwise a panic inside a DLL load leaves the count at 1 and the
        // owner at a dead thread, and every later `hold` waits forever.
        struct Release<'a>(&'a LoaderLock);
        impl Drop for Release<'_> {
            fn drop(&mut self) {
                let mut owner = self.0.owner.lock().unwrap_or_else(|e| e.into_inner());
                owner.1 -= 1;
                if owner.1 == 0 {
                    owner.0 = None;
                    self.0.free.notify_one();
                }
            }
        }
        let _release = Release(self);
        f()
    }
}

#[cfg(test)]
mod loader_lock_tests {
    use super::LoaderLock;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    /// A panicking closure inside `hold` must not leak the lock: later
    /// `hold`s from other threads must still get in (pre-fix they hang,
    /// because the owner stays `Some(dead thread)` and the count at 1).
    #[test]
    fn hold_releases_the_lock_when_the_closure_panics() {
        let lock = Arc::new(LoaderLock::default());
        let panicked = {
            let lock = lock.clone();
            // Keep the panic message out of the test log.
            let hook = std::panic::take_hook();
            std::panic::set_hook(Box::new(|_| {}));
            let result = std::thread::spawn(move || {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| lock.hold(|| panic!("dll load failed"))))
            })
            .join()
            .expect("the worker thread itself must not panic");
            std::panic::set_hook(hook);
            result
        };
        assert!(panicked.is_err(), "the panic must propagate out of hold");

        let counter = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = mpsc::channel();
        let worker = {
            let lock = lock.clone();
            let counter = counter.clone();
            std::thread::spawn(move || {
                lock.hold(|| {
                    counter.fetch_add(1, Ordering::SeqCst);
                });
                let _ = tx.send(());
            })
        };
        // Fail rather than hang if the lock leaked.
        assert!(
            rx.recv_timeout(Duration::from_secs(2)).is_ok(),
            "hold() deadlocked after a panicking load"
        );
        assert_eq!(counter.load(Ordering::SeqCst), 1);
        let _ = worker.join();
    }
}

/// What `LARP_PROMPTS` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PromptsAsked {
    /// `auto`, and unset, empty or unknown: chosen at start.
    Auto,
    /// `xbox`: the title's own prompts.
    Xbox,
    /// `playstation` (`ps`, `dualsense`) or `keys` (`keycaps`, `keyboard`, `kb`).
    Forced(larp_game::prompts::Style),
}

/// `LARP_PROMPTS`, as [`larp_core::switch::word`] reads it.
fn prompts_asked(value: Option<&std::ffi::OsStr>) -> PromptsAsked {
    use larp_game::prompts::Style;
    let words = [
        "auto",
        "playstation",
        "ps",
        "dualsense",
        "keys",
        "keycaps",
        "keyboard",
        "kb",
        "xbox",
    ];
    match larp_core::switch::word_in("LARP_PROMPTS", value, &words) {
        Some("xbox") => PromptsAsked::Xbox,
        Some("playstation" | "ps" | "dualsense") => PromptsAsked::Forced(Style::PlayStation),
        Some("keys" | "keycaps" | "keyboard" | "kb") => PromptsAsked::Forced(Style::KeyCaps),
        _ => PromptsAsked::Auto,
    }
}

/// The prompt style `LARP_PROMPTS=auto` picks, once at start: key caps when
/// mouse & keyboard is asked for (`LARP_CONTROLS=mnk`) or no controller is
/// connected, PlayStation symbols for a DualSense/DS4, else the stock Xbox
/// prompts (`None`).
fn auto_prompt_style() -> Option<larp_game::prompts::Style> {
    use larp_hle::modules::gameinput;
    let mode = gameinput::mouse::controls_mode();
    let style = pick_prompt_style(
        mode,
        gameinput::playstation_pad_present,
        gameinput::xinput_pad_present,
    );
    tracing::info!(
        controls = mode.word(),
        style = match style {
            Some(larp_game::prompts::Style::KeyCaps) => "key caps",
            Some(larp_game::prompts::Style::PlayStation) => "PlayStation",
            None => "Xbox",
        },
        "prompts: LARP_PROMPTS=auto picked the button style"
    );
    style
}

/// [`auto_prompt_style`]'s choice; the pad checks are asked only when needed
/// (an empty XInput slot is slow to answer). With `LARP_CONTROLS=native` a
/// title plug-in draws its own prompts: the stock Xbox ones are kept.
fn pick_prompt_style(
    mode: larp_hle::modules::gameinput::mouse::ControlsMode,
    playstation_pad: impl FnOnce() -> bool,
    xinput_pad: impl FnOnce() -> bool,
) -> Option<larp_game::prompts::Style> {
    use larp_game::prompts::Style;
    use larp_hle::modules::gameinput::mouse::ControlsMode;
    if mode == ControlsMode::Native {
        None
    } else if mode == ControlsMode::Mnk {
        Some(Style::KeyCaps)
    } else if playstation_pad() {
        Some(Style::PlayStation)
    } else if mode == ControlsMode::Pad || xinput_pad() {
        None
    } else {
        Some(Style::KeyCaps)
    }
}

#[cfg(test)]
mod prompt_style_tests {
    use super::{PromptsAsked, pick_prompt_style, prompts_asked};
    use larp_game::prompts::Style;
    use larp_hle::modules::gameinput::mouse::ControlsMode;
    use std::ffi::OsStr;

    #[test]
    fn prompts_variable_maps_each_word_to_its_style() {
        let asked = |v: &str| prompts_asked(Some(OsStr::new(v)));
        assert_eq!(prompts_asked(None), PromptsAsked::Auto, "unset");
        assert_eq!(asked("auto"), PromptsAsked::Auto);
        assert_eq!(asked("xbox"), PromptsAsked::Xbox);
        for v in ["playstation", "ps", "dualsense", " PS "] {
            assert_eq!(asked(v), PromptsAsked::Forced(Style::PlayStation), "{v:?}");
        }
        for v in ["keys", "keycaps", "keyboard", "kb", "Keys\r"] {
            assert_eq!(asked(v), PromptsAsked::Forced(Style::KeyCaps), "{v:?}");
        }
    }

    #[test]
    fn prompts_variable_reads_empty_and_unknown_as_auto() {
        for v in ["", "key", "playstation5", "1"] {
            let asked = prompts_asked(Some(OsStr::new(v)));
            assert_eq!(asked, PromptsAsked::Auto, "{v:?}");
        }
    }

    #[test]
    fn mouse_and_keyboard_asked_for_shows_key_caps_even_with_pads() {
        assert_eq!(pick_prompt_style(ControlsMode::Mnk, || true, || true), Some(Style::KeyCaps));
    }

    #[test]
    fn playstation_pad_shows_playstation_symbols() {
        assert_eq!(pick_prompt_style(ControlsMode::Auto, || true, || false), Some(Style::PlayStation));
        assert_eq!(pick_prompt_style(ControlsMode::Pad, || true, || false), Some(Style::PlayStation));
    }

    #[test]
    fn xbox_pad_or_pad_mode_keeps_xbox_prompts() {
        assert_eq!(pick_prompt_style(ControlsMode::Auto, || false, || true), None);
        assert_eq!(pick_prompt_style(ControlsMode::Pad, || false, || false), None);
    }

    #[test]
    fn no_controller_shows_key_caps() {
        assert_eq!(pick_prompt_style(ControlsMode::Auto, || false, || false), Some(Style::KeyCaps));
    }

    #[test]
    fn native_controls_keep_xbox_prompts_without_asking_about_pads() {
        let style = pick_prompt_style(
            ControlsMode::Native,
            || panic!("PlayStation check asked"),
            || panic!("XInput check asked"),
        );
        assert_eq!(style, None);
    }

    #[test]
    fn mnk_never_asks_about_pads() {
        let style = pick_prompt_style(
            ControlsMode::Mnk,
            || panic!("PlayStation check asked"),
            || panic!("XInput check asked"),
        );
        assert_eq!(style, Some(Style::KeyCaps));
    }
}

/// Supersampling (`LARP_SUPERSAMPLING`) for this run, from the Resolution
/// asked (`window`): decided and said at the start, after the settings are
/// read and before the title runs. Ported from Darner 3054daf6
/// (trustno1-coder, GPL-3.0-or-later).
fn supersampling(window: Option<(u32, u32)>, series_s: bool) {
    let factor = std::env::var("LARP_SUPERSAMPLING").ok();
    let max = std::env::var("LARP_SUPERSAMPLING_MAX").ok();
    let plan = larp_core::supersample::plan(larp_core::supersample::Asked {
        factor: factor.as_deref(),
        window,
        series_s,
        max: max.as_deref(),
        streamline: larp_gpu::slfg::streamline_asked_now(),
    });
    match plan {
        larp_core::supersample::Plan::Off => {}
        larp_core::supersample::Plan::LeftOut(why) => {
            println!("supersampling  left out: {why}");
            tracing::warn!("supersampling: left out: {why}");
        }
        larp_core::supersample::Plan::On(s) => {
            larp_core::supersample::set(s);
            println!(
                "supersampling  {}x: the title renders {}x{}, filtered down to the {}x{} window{}",
                s.factor,
                s.output.0,
                s.output.1,
                s.window.0,
                s.window.1,
                if s.capped { format!(" (capped: {:.2}x each way)", s.effective()) } else { String::new() }
            );
        }
    }
}

/// Whether a choice of the settings menu may change a pipeline the title makes. A play start sets
/// the choice's variable, a pre-compile (`off-record warm`) only where it may ([`pipeline_choices`]):
/// with a variable on the wrong side either the first play refuses the list the pre-compile wrote,
/// or a play takes a list whose pipelines are not its own. The second is the worse one: a new row
/// is [`Pipelines`](Changes::Pipelines) until the code read says otherwise.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Changes {
    /// It may: the variable is part of the warm list's identity, and the pre-compile sets it too.
    Pipelines,
    /// It does not: the variable is in the list's `RUNTIME_ONLY` (`larp_gpu` `pipeline::manifest`).
    NoPipeline,
}
use Changes::{NoPipeline, Pipelines};

/// The settings menu's choices handed over as variables: the choice's key, its variable, its side,
/// and the variable's value for the choice's (`None`: nothing handed over).
type MenuChoice = (&'static str, &'static str, Changes, fn(&str) -> Option<&'static str>);
const MENU_CHOICES: &[MenuChoice] = &[
    ("controls", "LARP_CONTROLS", NoPipeline, |v| match v {
        "mnk" => Some("mnk"),
        "pad" => Some("pad"),
        _ => None,
    }),
    ("prompts", "LARP_PROMPTS", NoPipeline, |v| match v {
        "xbox" => Some("xbox"),
        "playstation" => Some("playstation"),
        "keys" => Some("keys"),
        _ => None,
    }),
    ("ds_triggers", "LARP_DS_TRIGGERS", NoPipeline, |v| match v {
        "0" => Some("0"),
        "1" => Some("1"),
        _ => None,
    }),
    ("ds_trigger_strength", "LARP_DS_TRIGGER_STRENGTH", NoPipeline, |v| match v {
        "medium" => Some("medium"),
        "weak" => Some("weak"),
        "off" => Some("off"),
        _ => None,
    }),
    ("ds_lightbar", "LARP_DS_LIGHTBAR", NoPipeline, |v| match v {
        "off" => Some("off"),
        "blue" => Some("blue"),
        "red" => Some("red"),
        "amber" => Some("amber"),
        "magenta" => Some("magenta"),
        "white" => Some("white"),
        _ => None,
    }),
    ("ds_haptics", "LARP_DS_HAPTICS", NoPipeline, |v| match v {
        "0" => Some("0"),
        "1" => Some("1"),
        _ => None,
    }),
    ("haptics_gain", "LARP_HAPTICS_GAIN_DB", NoPipeline, |v| match v {
        "0" => Some("0"),
        "4" => Some("4"),
        "6" => Some("6"),
        "8" => Some("8"),
        "10" => Some("10"),
        "12" => Some("12"),
        "14" => Some("14"),
        _ => None,
    }),
    ("mfg_unlocker", "LARP_MFG_UNLOCKER", NoPipeline, |v| (v == "1").then_some("1")),
    ("fg_backend", "LARP_FG_BACKEND", NoPipeline, |v| (v == "streamline").then_some("streamline")),
    ("perf_overlay", "LARP_PERF_OVERLAY", NoPipeline, |v| match v {
        "mini" => Some("mini"),
        "1" | "medium" => Some("medium"),
        _ => None,
    }),
    ("advisor", "LARP_NO_ADVISOR", NoPipeline, |v| (v == "0").then_some("1")),
    ("stretch", "LARP_STRETCH", NoPipeline, |v| (v == "1").then_some("1")),
    // Shader compile speed (`larp_gpu` `make::CompileSpeed`); normal hands nothing over.
    ("shader_compile_speed", "LARP_COMPILE_SPEED", NoPipeline, |v| match v {
        "fast" => Some("fast"),
        "max" => Some("max"),
        _ => None,
    }),
    // Ray-traced sun shadow rays (`larp_gpu::sun_rays`); default hands nothing over.
    ("sun_shadow_rays", "LARP_SUN_RAYS", Pipelines, sun_rays_setting),
    // Fuller ray-traced reflections (`crate::reflections`); off hands nothing over.
    ("fuller_reflections", "LARP_RT_REFLECTIONS", NoPipeline, fuller_reflections_setting),
    // DLSS Ray Reconstruction (`larp_gpu::dlss::rr`); off hands nothing over.
    ("ray_reconstruction", "LARP_RR", Pipelines, |v| (v == "1").then_some("1")),
    // The tables' constants as root constant buffers (`larp_shader::emit::rooted_constants`); default leaves
    // it to [`ROOT_CONSTANTS`].
    ("root_constants", "LARP_ROOT_CONSTANTS", Pipelines, |v| (v == "0").then_some("0")),
    // The title's own settings menu with its graphics page (`larp_hle::titlemenu`), a test; off hands nothing over.
    ("title_menu", "LARP_TITLE_MENU", NoPipeline, title_menu_setting),
    // Supersampling (`larp_core::supersample`, Darner 3054daf6).
    ("supersampling", "LARP_SUPERSAMPLING", NoPipeline, |v| match v {
        "1.25" => Some("1.25"),
        "1.5" => Some("1.5"),
        "2" => Some("2"),
        _ => None,
    }),
    ("display_mode", "LARP_DISPLAY_MODE", NoPipeline, |v| (v == "borderless").then_some("borderless")),
    ("panel_corner", "LARP_PANEL_CORNER", NoPipeline, |v| match v {
        "top-right" => Some("top-right"),
        "bottom-left" => Some("bottom-left"),
        "bottom-right" => Some("bottom-right"),
        _ => None,
    }),
    ("panel_opacity", "LARP_PANEL_OPACITY", NoPipeline, |v| match v {
        "0" => Some("0"),
        "25" => Some("25"),
        "75" => Some("75"),
        "100" => Some("100"),
        _ => None,
    }),
    ("panel_small_detail", "LARP_PANEL_SMALL_DETAIL", NoPipeline, |v| (v == "0").then_some("0")),
    ("panel_gpu_temp", "LARP_PANEL_GPU_TEMP", NoPipeline, |v| (v == "1").then_some("1")),
    ("panel_scale", "LARP_PANEL_SCALE", NoPipeline, |v| match v {
        "50" => Some("50"),
        "60" => Some("60"),
        "70" => Some("70"),
        "80" => Some("80"),
        "90" => Some("90"),
        "110" => Some("110"),
        "120" => Some("120"),
        "130" => Some("130"),
        "140" => Some("140"),
        "150" => Some("150"),
        _ => None,
    }),
    ("panel_color", "LARP_PANEL_COLOR", NoPipeline, |v| match v {
        "plum" => Some("plum"),
        "graphite" => Some("graphite"),
        "navy" => Some("navy"),
        "petrol" => Some("petrol"),
        "forest" => Some("forest"),
        "wine" => Some("wine"),
        "violet" => Some("violet"),
        "brown" => Some("brown"),
        "midnight" => Some("midnight"),
        _ => None,
    }),
];

/// What the settings menu's file hands over as variables, read here for a play ([`menu_choices`]) and a
/// pre-compile ([`pipeline_choices`]) alike: each choice on a side `wanted` says, unless `fixed` says that the
/// environment has its variable or, for Ray Reconstruction, `refused` says why this run does without it.
fn menu_chosen(
    settings: &Path,
    wanted: impl Fn(Changes) -> bool,
    fixed: impl Fn(&str) -> bool,
    refused: impl Fn() -> Option<&'static str>,
) -> Vec<(&'static str, &'static str)> {
    let mut chosen = Vec::new();
    for &(key, var, changes, to) in MENU_CHOICES {
        if !wanted(changes) || fixed(var) {
            continue;
        }
        let Some(to) = larp_hle::settings::menu_value(settings, key).as_deref().and_then(to) else { continue };
        if var == "LARP_RR"
            && let Some(why) = refused()
        {
            println!("settings       menu: Ray Reconstruction not used in this run: {why}");
            continue;
        }
        chosen.push((var, to));
    }
    chosen
}

/// Sets the variables of [`menu_chosen`]. Before any thread of ours reads the environment.
fn take_menu_choices(settings: &Path, wanted: impl Fn(Changes) -> bool) {
    let fixed = |var: &str| std::env::var_os(var).is_some();
    let refused = || rr_refused(upscaler_chosen(settings).as_deref(), larp_hle::dlss::nvidia_card);
    for (var, to) in menu_chosen(settings, wanted, fixed, refused) {
        // SAFETY: at the start, before any thread of ours reads the environment.
        unsafe { std::env::set_var(var, to) };
        larp_hle::settings::set_by_menu(var);
        println!("settings       menu: {var}={to}");
    }
}

/// The start options chosen in the settings menu (its own file beside the
/// title's settings file, `larp_hle::settings`): each variable the
/// environment does not set is set from it, each budget the command line
/// does not give is taken from it. Run before the advisor, mods and title.
pub fn menu_choices(exe: &Path, stream: Option<u64>, card: Option<u64>) -> (Option<u64>, Option<u64>) {
    let Ok(cfg) = larp_core::Config::load() else { return (stream, card) };
    let title_dir = exe.parent().unwrap_or(Path::new("."));
    let manifest = std::fs::read_to_string(title_dir.join("MicrosoftGame.config")).unwrap_or_default();
    let title = larp_hle::runtime::Title::from_manifest(&manifest);
    let Ok(storage) = cfg.data_subdir(&format!("{:08X}/storage", title.id)) else { return (stream, card) };
    let settings = storage.with_file_name("settings.ini");
    let value = |key: &str| larp_hle::settings::menu_value(&settings, key);
    take_menu_choices(&settings, |_| true);
    file_pipeline_choices(&settings);
    own_pipeline_defaults();
    // The settings file's fuller reflections (`crate::reflections`), unless LARP_RT_REFLECTIONS is set
    // (by the environment, or just above by the menu's switch).
    if std::env::var_os("LARP_RT_REFLECTIONS").is_none()
        && larp_hle::settings::layer_value(&settings, "rt_reflections").is_some_and(|v| v.trim().eq_ignore_ascii_case("full"))
    {
        // SAFETY: at the start, before any thread of ours reads the environment.
        unsafe { std::env::set_var("LARP_RT_REFLECTIONS", "full") };
        println!("settings       rt_reflections: LARP_RT_REFLECTIONS=full");
    }
    let budget = |key: &str| value(key).and_then(|v| crate::parse_budget_mb(&v).ok());
    (stream.or_else(|| budget("stream_budget")), card.or_else(|| budget("card_budget")))
}

/// The settings file's choices that change pipelines, each unless its variable is set.
fn file_pipeline_choices(settings: &Path) {
    // The settings file's anisotropic filtering (`larp_gpu::aniso`), unless LARP_ANISO is set.
    if std::env::var_os("LARP_ANISO").is_none()
        && let Some(to) = larp_hle::settings::layer_value(settings, "anisotropic_filtering").as_deref().and_then(aniso_setting)
    {
        // SAFETY: at the start, before any thread of ours reads the environment.
        unsafe { std::env::set_var("LARP_ANISO", to) };
        println!("settings       anisotropic_filtering: LARP_ANISO={to}");
    }
    // The settings file's sun shadow rays (`larp_gpu::sun_rays`), unless LARP_SUN_RAYS is set
    // (by the environment, or just above by the menu's row).
    if std::env::var_os("LARP_SUN_RAYS").is_none()
        && let Some(to) = larp_hle::settings::layer_value(settings, "rt_sun_shadow_rays").as_deref().and_then(sun_rays_setting)
    {
        // SAFETY: at the start, before any thread of ours reads the environment.
        unsafe { std::env::set_var("LARP_SUN_RAYS", to) };
        println!("settings       rt_sun_shadow_rays: LARP_SUN_RAYS={to}");
    }
}

/// For `off-record warm`: of what [`menu_choices`] takes over for a play, the choices that change
/// pipelines, in its order, so that the pre-compile makes and lists the play's pipelines.
/// `settings`: the title's settings file. Before any thread of ours reads the environment.
pub fn pipeline_choices(settings: &Path) {
    take_menu_choices(settings, |changes| changes == Pipelines);
    file_pipeline_choices(settings);
    own_pipeline_defaults();
}

/// What a play and a pre-compile ask of `LARP_ROOT_CONSTANTS` where neither the environment nor the
/// settings menu says anything: `nvidia` (on with an NVIDIA card, off with every other) or `0` (off).
/// It stands here and not in the translator, whose text is in the shader cache's key: shaders prepared
/// under either word stay good when this one changes.
const ROOT_CONSTANTS: &str = "0";

/// The same for `LARP_ROOT_LISTS` (the lists of the tables' views as constants,
/// `larp_shader::emit::rooted_lists`): `nvidia` or `0`. Said even where it is `0`: the shader cache's
/// key holds the word, so shaders prepared with it stay good.
const ROOT_LISTS: &str = "0";

/// `LARP_ROOT_LISTS` beside `constants`, what stands for `LARP_ROOT_CONSTANTS`: where those are off,
/// by the menu's Off or by the environment, the lists are off too.
fn root_lists_beside(constants: &str) -> &'static str {
    if constants.trim() == "0" { "0" } else { ROOT_LISTS }
}

/// Sets [`ROOT_CONSTANTS`] and [`ROOT_LISTS`], for a play ([`menu_choices`]) and a pre-compile
/// ([`pipeline_choices`]) alike. Before any thread of ours reads the environment, and after the
/// menu's choices.
fn own_pipeline_defaults() {
    let ask = |var: &'static str, word: &'static str| -> String {
        if let Some(said) = std::env::var_os(var) {
            return said.to_string_lossy().into_owned();
        }
        // SAFETY: at the start, before any thread of ours reads the environment.
        unsafe { std::env::set_var(var, word) };
        // (Not the player's own setting of the variable: the menu's row stays free to choose.)
        larp_hle::settings::set_by_menu(var);
        println!("settings       default: {var}={word}");
        word.to_owned()
    };
    let constants = ask("LARP_ROOT_CONSTANTS", ROOT_CONSTANTS);
    ask("LARP_ROOT_LISTS", root_lists_beside(&constants));
}

/// The menu's `sun_shadow_rays` or the settings file's `rt_sun_shadow_rays` as `LARP_SUN_RAYS` takes it: 1, 2 or 4;
/// `default`, nothing and anything else leave the layer's own count (`larp_gpu::sun_rays::DEFAULT`).
fn sun_rays_setting(value: &str) -> Option<&'static str> {
    match larp_gpu::sun_rays::SunRays::parse(value)?.count() {
        1 => Some("1"),
        2 => Some("2"),
        _ => Some("4"),
    }
}

#[cfg(test)]
mod sun_rays_setting_tests {
    use super::sun_rays_setting;

    #[test]
    fn only_one_two_and_four_set_the_sun_shadow_rays() {
        assert_eq!(sun_rays_setting("1"), Some("1"));
        assert_eq!(sun_rays_setting(" 2 "), Some("2"));
        assert_eq!(sun_rays_setting("4"), Some("4"));
        for other in ["default", "", "0", "3", "8", "on", "high"] {
            assert_eq!(sun_rays_setting(other), None, "{other}");
        }
    }
}
/// The upscaler this run starts with, as written: the environment's, else the settings file's.
fn upscaler_chosen(settings: &Path) -> Option<String> {
    std::env::var("LARP_UPSCALER").ok().filter(|v| !v.trim().is_empty()).or_else(|| larp_hle::settings::layer_value(settings, "upscaler"))
}

/// Why the menu's Ray Reconstruction is not handed over, if it is not. The start could fall back to DLSS
/// or FSR by itself, but with `LARP_RR=1` every shader would be made in Ray Reconstruction's form for
/// nothing, and `LARP_RT_REFLECTIONS` left out. The default upscaler is DLSS where the card has it.
fn rr_refused(upscaler: Option<&str>, nvidia: impl Fn() -> bool) -> Option<&'static str> {
    let upscaler = upscaler.map(|u| u.trim().to_ascii_lowercase());
    if !matches!(upscaler.as_deref(), None | Some("" | "default" | "dlss" | "1")) {
        return Some("it needs the DLSS upscaler, and another one is chosen");
    }
    (!nvidia()).then_some("it needs an NVIDIA RTX card, and Windows names none")
}

#[cfg(test)]
mod rr_refused_tests {
    use super::rr_refused;

    #[test]
    fn ray_reconstruction_needs_dlss_and_an_nvidia_card() {
        for dlss in [None, Some("default"), Some("dlss"), Some(" DLSS "), Some("1")] {
            assert_eq!(rr_refused(dlss, || true), None, "{dlss:?}");
            assert!(rr_refused(dlss, || false).is_some_and(|why| why.contains("NVIDIA")), "{dlss:?}");
        }
        for other in ["fsr", "off", "dittosr", "0", "2", "3"] {
            // (The card is not asked for where the upscaler already says no.)
            assert!(rr_refused(Some(other), || unreachable!()).is_some_and(|why| why.contains("DLSS upscaler")), "{other}");
        }
    }
}

/// The menu's `title_menu` as `LARP_TITLE_MENU` takes it: only On (`1`) says anything, and it
/// asks for the title's graphics page with F10's own rows on it (no test run's words): whoever turns
/// the page on finds both in one place.
fn title_menu_setting(value: &str) -> Option<&'static str> {
    (value == "1").then_some("ours")
}

#[cfg(test)]
mod title_menu_setting_tests {
    use super::title_menu_setting;

    #[test]
    fn only_on_asks_for_the_page_with_our_rows() {
        assert_eq!(title_menu_setting("1"), Some("ours"));
        for other in ["0", "", "off", "default", "graphics", "ours", "2"] {
            assert_eq!(title_menu_setting(other), None, "{other}");
        }
    }
}

/// The menu's `fuller_reflections` as `LARP_RT_REFLECTIONS` takes it: only On (`1`) says anything.
fn fuller_reflections_setting(value: &str) -> Option<&'static str> {
    (value == "1").then_some("full")
}

#[cfg(test)]
mod fuller_reflections_setting_tests {
    use super::fuller_reflections_setting;

    #[test]
    fn only_on_asks_for_the_fuller_reflections() {
        assert_eq!(fuller_reflections_setting("1"), Some("full"));
        for other in ["0", "", "off", "default", "2"] {
            assert_eq!(fuller_reflections_setting(other), None, "{other}");
        }
    }
}
/// The settings file's `anisotropic_filtering` as `LARP_ANISO` takes it: 2, 4, 8 or 16 (an `x`
/// after it allowed); `default`, off and anything else leave the title's own filtering.
fn aniso_setting(value: &str) -> Option<&'static str> {
    match value.trim().trim_end_matches(['x', 'X']) {
        "2" => Some("2"),
        "4" => Some("4"),
        "8" => Some("8"),
        "16" => Some("16"),
        _ => None,
    }
}

#[cfg(test)]
mod menu_choice_tests {
    use super::{Changes, MENU_CHOICES, ROOT_CONSTANTS, ROOT_LISTS, menu_chosen, root_lists_beside};
    use larp_hle::modules::d3d12x::changes_no_pipeline;

    /// A pre-compile takes from the menu's file what a play takes and what changes pipelines, Ray
    /// Reconstruction among it: else the next play makes the pipelines, or at least their list, a second time.
    #[test]
    fn a_pre_compile_takes_the_plays_choices_that_change_pipelines() {
        let dir = std::env::temp_dir().join(format!("larp-menu-chosen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let settings = dir.join("settings.ini");
        let file = "ray_reconstruction = 1\nsun_shadow_rays = 4\ndisplay_mode = borderless\ntitle_menu = 1\npanel_scale = 80\n";
        std::fs::write(dir.join("menu_style.ini"), file).unwrap();
        let play = |fixed: &str, refused: Option<&'static str>| menu_chosen(&settings, |_| true, |v| v == fixed, || refused);
        let warm = |fixed: &str, refused: Option<&'static str>| {
            menu_chosen(&settings, |c| c == Changes::Pipelines, |v| v == fixed, || refused)
        };
        assert_eq!(warm("", None), [("LARP_SUN_RAYS", "4"), ("LARP_RR", "1")]);
        // Without Ray Reconstruction where the play goes without it, and nothing the environment has.
        assert_eq!(warm("", Some("another upscaler")), [("LARP_SUN_RAYS", "4")]);
        assert_eq!(warm("LARP_RR", None), [("LARP_SUN_RAYS", "4")]);
        for (fixed, refused) in [("", None), ("", Some("another upscaler")), ("LARP_RR", None), ("LARP_SUN_RAYS", None)] {
            let mut of_play = play(fixed, refused);
            assert!(of_play.contains(&("LARP_DISPLAY_MODE", "borderless")));
            of_play.retain(|(var, _)| !changes_no_pipeline(var));
            assert_eq!(warm(fixed, refused), of_play, "{fixed} {refused:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Root constants: the menu's Off hands `0` over, and the menu cannot ask for more than the
    /// program does by itself, which never asks for them with a card that is not NVIDIA's.
    #[test]
    fn root_constants_can_be_turned_off_in_the_menu_and_not_on() {
        let to = MENU_CHOICES.iter().find(|c| c.0 == "root_constants").expect("its row").3;
        assert_eq!([to("0"), to(""), to("1"), to("nvidia")], [Some("0"), None, None, None]);
        assert!(["nvidia", "0"].contains(&ROOT_CONSTANTS), "{ROOT_CONSTANTS}");
    }

    /// The menu's Off for the constants turns the lists off as well; with them on, by whatever word,
    /// the lists are what the program asks for by itself, never more than with an NVIDIA card.
    #[test]
    fn root_lists_go_off_with_the_constants() {
        assert_eq!([root_lists_beside("0"), root_lists_beside(" 0 ")], ["0", "0"]);
        assert_eq!([root_lists_beside("nvidia"), root_lists_beside("1")], [ROOT_LISTS, ROOT_LISTS]);
        assert!(["nvidia", "0"].contains(&ROOT_LISTS), "{ROOT_LISTS}");
    }

    /// Each row's side is the warm list's: a row said to change no pipeline whose variable is in the
    /// list's identity makes the first play after a pre-compile refuse the list; the other way round
    /// a play would take a list made with another choice.
    #[test]
    fn every_menu_choice_stands_on_the_side_the_warm_list_takes_it_on() {
        for &(key, var, changes, _) in MENU_CHOICES {
            assert_eq!(changes_no_pipeline(var), changes == Changes::NoPipeline, "{key}: {var} is {changes:?} here");
        }
    }

    /// A new row of the settings menu that is read at the start has to be decided on here: one with
    /// a variable by a row of [`MENU_CHOICES`] (which says its side), one without by its name below.
    #[test]
    fn every_menu_row_read_at_the_start_is_decided_on() {
        // No variable: `off-record run`'s own numbers for memory, a preset that writes other options, and whether
        // the panel is shown (`larp_gpu` `overlay::panels`).
        const WITHOUT: [&str; 4] = ["stream_budget", "card_budget", "graphics_preset", "panel_shown"];
        for (key, first) in larp_hle::settings::menu_start_rows() {
            match first.filter(|f| f.starts_with("LARP_")) {
                Some(var) => assert!(
                    MENU_CHOICES.iter().any(|c| c.0 == key && c.1 == var),
                    "the menu's new row {key} ({var}): add it to MENU_CHOICES and say whether it may change a pipeline"
                ),
                None => assert!(WITHOUT.contains(&key), "the menu's new row {key} has no variable: may it change a pipeline?"),
            }
        }
    }
}

#[cfg(test)]
mod aniso_setting_tests {
    use super::aniso_setting;

    #[test]
    fn only_the_steps_set_anisotropic_filtering() {
        assert_eq!(aniso_setting("16"), Some("16"));
        assert_eq!(aniso_setting(" 8x "), Some("8"));
        assert_eq!(aniso_setting("4"), Some("4"));
        assert_eq!(aniso_setting("2X"), Some("2"));
        assert_eq!(aniso_setting("default"), None);
        assert_eq!(aniso_setting("off"), None);
        assert_eq!(aniso_setting("1"), None);
        assert_eq!(aniso_setting("32"), None);
    }
}

/// `LARP_TITLE_WATCHDOG=0`: the title's watchdog is told to quit. It ends
/// the process when its heartbeat has not changed for 30 one-second ticks,
/// by writing to address 0 (`+0x23cf683`, which reads as a crash); larp
/// feeds the heartbeat while a draw waits for its pipeline, but a stall
/// elsewhere (stream-in, a long driver call) still trips it. In
/// VIctory-NVIDIA every run on an RTX 5060 Laptop that ended at
/// `+0x23cf683` had stood 30 s with its frames stopped first. The flag is
/// set again every half second, as the title may clear it while it starts.
/// Off by default: with it a real hang stays a hang instead of ending.
struct QuietTitleWatchdog {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for QuietTitleWatchdog {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        if let Some(worker) = self.worker.take() {
            // Wake the worker immediately; joining guarantees it can no longer
            // touch the mapped image when run returns and drops it.
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

fn quiet_title_watchdog(base: usize, hash: &blake3::Hash) -> Option<QuietTitleWatchdog> {
    if !std::env::var("LARP_TITLE_WATCHDOG").is_ok_and(|v| v.trim() == "0") {
        return None;
    }
    let Some(flag) = larp_loader::watchdog_quit_flag(base, hash) else {
        eprintln!(
            "LARP_TITLE_WATCHDOG=0: the title's watchdog is not where it is in the supported build; left alone"
        );
        return None;
    };
    eprintln!("LARP_TITLE_WATCHDOG=0: the title's 30 s watchdog is told to quit");
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let worker_stop = std::sync::Arc::clone(&stop);
    let worker = std::thread::Builder::new()
        .name("larp-watchdog-off".to_owned())
        .spawn(move || {
            // SAFETY: the guard joins this worker before the mapped image is
            // dropped, so this writable byte remains valid for the worker's life.
            let byte = unsafe { &*(flag as *const std::sync::atomic::AtomicU8) };
            while !worker_stop.load(std::sync::atomic::Ordering::Acquire) {
                byte.fetch_or(1, std::sync::atomic::Ordering::SeqCst);
                std::thread::park_timeout(std::time::Duration::from_millis(500));
            }
        });
    match worker {
        Ok(worker) => Some(QuietTitleWatchdog {
            stop,
            worker: Some(worker),
        }),
        Err(error) => {
            eprintln!(
                "LARP_TITLE_WATCHDOG=0: the title's watchdog could not be told to quit: {error}"
            );
            None
        }
    }
}

#[cfg(test)]
mod quiet_title_watchdog_tests {
    use super::QuietTitleWatchdog;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    #[test]
    fn dropping_the_guard_stops_and_joins_its_worker() {
        let stop = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let worker_finished = Arc::clone(&finished);
        let worker = std::thread::spawn(move || {
            while !worker_stop.load(Ordering::Acquire) {
                std::thread::park();
            }
            worker_finished.store(true, Ordering::Release);
        });

        drop(QuietTitleWatchdog {
            stop,
            worker: Some(worker),
        });
        assert!(finished.load(Ordering::Acquire));
    }
}

/// The primary monitor's mode, in pixels (not scaled by the DPI).
#[cfg(windows)]
fn monitor_size() -> Option<(u32, u32)> {
    use windows_sys::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
    // SAFETY: plain data.
    let mut mode: DEVMODEW = unsafe { std::mem::zeroed() };
    mode.dmSize = size_of::<DEVMODEW>() as u16;
    // SAFETY: the primary display (null name) into a sized structure.
    let ok = unsafe { EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut mode) } != 0;
    (ok && mode.dmPelsWidth > 0 && mode.dmPelsHeight > 0).then_some((mode.dmPelsWidth, mode.dmPelsHeight))
}

#[cfg(not(windows))]
fn monitor_size() -> Option<(u32, u32)> {
    None
}
