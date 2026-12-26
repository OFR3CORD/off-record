#[path = "../build_support/wave_probe.rs"]
mod wave_probe;

use larp_shader::emit::wave_rows;

/// The build compiles one probe for each group size the rule covers, with that size as its
/// `THREADS`, under the name and in the folder the layer reads it from.
#[test]
fn the_build_compiles_the_probes_the_layer_reads() {
    let built: Vec<(String, String)> =
        wave_probe::FILES.iter().map(|(define, file)| ((*define).to_owned(), (*file).to_owned())).collect();
    let read: Vec<(String, String)> =
        wave_rows::GROUPS.iter().map(|&threads| (format!("THREADS={threads}"), wave_rows::probe_file(threads))).collect();
    assert_eq!(built, read);
    assert_eq!(wave_probe::FOLDER, wave_rows::PROBE_FOLDER);
    // The control: a list with one size missing, or one name off, is not the layer's.
    assert_ne!(built[..2], read[..]);
    let mut renamed = built.clone();
    renamed[1].1 = "wave-rows-128.dxil".to_owned();
    assert_ne!(renamed, read);
}

/// The source the build compiles is the text the translator carries as the probe.
#[test]
fn the_source_the_build_compiles_is_the_translators_probe() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("shaders")
        .join(wave_probe::SOURCE[0])
        .join(wave_probe::SOURCE[1]);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert_eq!(text, wave_rows::PROBE_HLSL);
    // `-D THREADS=<n>` must reach the group's size: the source takes it nowhere else.
    assert!(text.contains("#ifndef THREADS") && text.contains("[numthreads(THREADS, 1, 1)]"));
}
