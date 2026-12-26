//! Prints the binding interface of the translations of console compute programs and saves
//! each translation's DXIL, for writing a replacement by hand (`shaders/replace/README.md`).
//!
//! ```text
//! set LARP_REPL_CORPUS=<folder with <hash>.compute.cdxil>
//! set LARP_PROBE=<hash>,<hash>,...
//! cargo test --release -p larp-gpu --test native_probe -- --ignored --nocapture
//! ```
//!
//! The DXIL goes to `target\native-harness\<hash>.translated.dxil` (`dxc -dumpbin` lists it).
#![cfg(windows)]

mod native_harness;
use native_harness::*;

#[test]
#[ignore = "needs a D3D12 card and the title's console containers (LARP_REPL_CORPUS, LARP_PROBE)"]
fn translations_and_their_interfaces() {
    let gpu = Gpu::new();
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/native-harness");
    std::fs::create_dir_all(&out).unwrap();
    for hash in std::env::var("LARP_PROBE").expect("LARP_PROBE: hashes, comma separated").split(',') {
        let t = translate_as_card(&gpu, &console_program(hash));
        println!("{hash}: translation {} bytes", t.dxil.len());
        println!("  user data {:?}", t.user_data);
        println!("  root SRVs {:?}; root CBVs {:?}; root UAVs {:?}", t.root_srvs, t.root_cbvs, t.root_uavs);
        println!("  direct constants {:?}", t.direct_constants);
        println!("  samplers {:?}; static {:?}", t.samplers, t.static_samplers);
        std::fs::write(out.join(format!("{hash}.translated.dxil")), &t.dxil).unwrap();
    }
}
