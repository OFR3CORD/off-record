/// The wave-rows probe (`larp_shader::emit::wave_rows`): where its source lies under
/// `shaders/`, and what the build compiles it into under the replacements' output folder,
/// one file for each group size the rule covers. `larp_gpu`'s `waverows.rs` reads them by
/// `wave_rows::probe_file`; `tests/wave_probe.rs` holds the two lists together.
pub(crate) const SOURCE: [&str; 2] = ["probe", "wave_rows.compute.hlsl"];

/// The folder of the compiled probes in the replacements' output folder.
pub(crate) const FOLDER: &str = "probe";

/// Each compiled probe: the define that sets its group size, and its file's name.
pub(crate) const FILES: [(&str, &str); 3] = [
    ("THREADS=64", "wave-rows-64.compute.dxil"),
    ("THREADS=128", "wave-rows-128.compute.dxil"),
    ("THREADS=256", "wave-rows-256.compute.dxil"),
];
