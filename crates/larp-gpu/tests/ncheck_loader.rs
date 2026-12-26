//! Every compiled native program of a build, shown to the game's own loader
//! (`larp_gpu::shader_replace::apply`, with its `declared` and `with_direct`) as a pipeline
//! shows it: on the program's translation, and on its translation through the lists. A file
//! the loader refuses never runs in the game (the translation does, silently), and no rig
//! shows that: a bare `register(t128, space1)` compiles and passes every comparison. Here it
//! is a line the checker's command fails the program on:
//!
//! - refused on the translation's interface: the game runs the translation;
//! - a `direct/` form exists and the loader took the plain file: the direct form was refused
//!   (a table the program has not, or no room in the root signature) and the game runs the
//!   slower plain form;
//! - the plain form refused on the interface through the lists: the pipelines that have no
//!   room for root views (and the quad mask variants) lose the replacement.
//!
//! No card is used. The host is taken as one PC's (NVIDIA, waves of 32, the heap of
//! 1,000,000 views), as `larp-shader`'s pair rig takes it.
//!
//! ```text
//! set LARP_SHADER_REPLACE=<the build's target\shader-replace>
//! set LARP_NCHECK_CORPUS=<folder with <hash>.<stage>.cdxil>[;<folder>...]
//! set LARP_NCHECK_NATIVES=<hash>.<stage>[,<hash>.<stage>...]     (default: every file of the folder)
//! cargo test -p larp-gpu --test ncheck_loader -- --ignored --nocapture
//! ```
#![cfg(windows)]
#![allow(clippy::too_many_lines)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use larp_shader::emit;
use tracing::span::{Attributes, Id, Record};

#[path = "ncheck/mod.rs"]
mod ncheck;

/// The loader's warnings and its `shader replaced` lines, as text.
struct Lines(Arc<Mutex<Vec<String>>>);

impl tracing::Subscriber for Lines {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() <= tracing::Level::INFO
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        struct Text(String);
        impl tracing::field::Visit for Text {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    self.0 = format!("{value:?}");
                }
            }
        }
        let mut text = Text(String::new());
        event.record(&mut text);
        if *event.metadata().level() <= tracing::Level::WARN {
            self.0.lock().unwrap_or_else(|e| e.into_inner()).push(text.0);
        }
    }
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

const STAGES: [&str; 4] = ["compute", "pixel", "vertex", "mesh"];

/// `<hash>.<stage>` of a file named `<16 hex>.<stage>.dxil`.
fn named(file: &str) -> Option<(String, &'static str)> {
    let (hash, rest) = file.split_once('.')?;
    let stage = STAGES.into_iter().find(|s| rest == format!("{s}.dxil") || rest == *s)?;
    (hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then(|| (hash.to_owned(), stage))
}

#[test]
#[ignore = "needs a build's shader-replace folder (LARP_SHADER_REPLACE) and the console containers (LARP_NCHECK_CORPUS)"]
fn the_games_loader_takes_every_native_program_in_the_form_meant() {
    let folder = PathBuf::from(std::env::var_os("LARP_SHADER_REPLACE").expect("LARP_SHADER_REPLACE=<the build's shader-replace folder>"));
    let corpus: Vec<PathBuf> = std::env::var("LARP_NCHECK_CORPUS").expect("LARP_NCHECK_CORPUS=<folders of console containers>").split(';').filter(|s| !s.is_empty()).map(PathBuf::from).collect();
    let mut natives: Vec<(String, &'static str)> = match std::env::var("LARP_NCHECK_NATIVES") {
        Ok(list) if !list.trim().is_empty() => list.split(',').filter_map(|n| named(n.trim())).collect(),
        _ => std::fs::read_dir(&folder).expect("the folder").flatten().filter_map(|e| named(&e.file_name().to_string_lossy())).collect(),
    };
    natives.sort();
    natives.dedup();
    assert!(!natives.is_empty(), "no native program named, and none in {}", folder.display());

    emit::set_host_max_wave(32);
    emit::set_host_nvidia(true);
    larp_gpu::descriptor::translate_as_host(999_999);
    larp_gpu::shader_replace::open().expect("the folder reads");

    let mut bad = Vec::new();
    for (hash, stage) in &natives {
        let file = format!("{hash}.{stage}");
        let has_direct = folder.join("direct").join(format!("{file}.dxil")).is_file();
        let Some(console) = corpus.iter().find_map(|c| std::fs::read(c.join(format!("{file}.cdxil"))).ok()) else {
            ncheck::loader(hash, stage, "unknown", "unknown", has_direct, "no console container in LARP_NCHECK_CORPUS: the loader could not be asked");
            bad.push(file);
            continue;
        };
        let lines = Arc::new(Mutex::new(Vec::new()));
        let (game, lists) = tracing::subscriber::with_default(Lines(lines.clone()), || {
            // As `pipeline.rs` asks (`Shader::translated`): a program with a replacement is
            // translated through the lists, and the loader is shown that translation; the
            // direct form's root views are added to it (`with_direct`). (The translation with
            // root views of its own has no table left for a view it reads directly alone, and
            // the loader would refuse there a direct form the game takes: 03546d9c, 5b2ce592,
            // 47ec4323, b0e293b1.)
            let game = match emit::translate_with_lists(&console) {
                Ok(mut host) => match larp_gpu::shader_replace::apply(hash, stage, &mut host, false) {
                    Some(path) if is_direct(path) => "direct",
                    Some(_) => "plain",
                    None => "refused",
                },
                Err(_) => "untranslated",
            };
            // Then the plain form on the translation through the lists (`lists_translated`).
            let lists = match emit::translate_with_lists(&console) {
                Ok(mut host) => match larp_gpu::shader_replace::apply(hash, stage, &mut host, true) {
                    Some(_) => "plain",
                    None => "refused",
                },
                Err(_) => "untranslated",
            };
            (game, lists)
        });
        let why = lines.lock().unwrap_or_else(|e| e.into_inner()).join(" | ");
        ncheck::loader(hash, stage, game, lists, has_direct, &why);
        if game == "refused" || lists == "refused" || (has_direct && game != "direct") {
            bad.push(file);
        }
    }
    println!("{} native programs shown to the loader, {} not taken as meant", natives.len(), bad.len());
    assert!(bad.is_empty(), "the loader does not take these as meant: {bad:?}");
}

/// Whether the file the loader took lies in a `direct` folder.
fn is_direct(path: &Path) -> bool {
    path.components().any(|c| c.as_os_str() == "direct")
}
