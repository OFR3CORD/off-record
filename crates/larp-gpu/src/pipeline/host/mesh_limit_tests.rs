//! The pipelines of the title's mesh programs whose outputs take more than D3D12 allows
//! (`super::within_mesh_limit`), over the title's own programs: ignored, as they are not in the
//! repository. The one command:
//! `LARP_CORPUS=<folder of .cdxil> LARP_CORPUS_PAIRS=<file, a line "<mesh> <pixel>" each>
//! LARP_SHADER_REPLACE=<a build's shader-replace> cargo test --release -p larp-gpu --lib --
//! --ignored --nocapture mesh_limit_tests`

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use larp_shader::emit::{mesh_output_over, pair_fits};
use windows::Win32::Graphics::Direct3D12::*;

use super::super::Shader;
use super::{GraphicsState, Stage, bindings, mesh_pipeline, root_signature, stage_codes, static_samplers};

/// (mesh, pixel) by their files' names, and the programs by theirs.
struct Corpus {
    pairs: Vec<(String, String)>,
    shaders: HashMap<String, Arc<Shader>>,
}

fn corpus() -> Corpus {
    fn files(at: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(at).expect("LARP_CORPUS").flatten() {
            let path = entry.path();
            if path.is_dir() { files(&path, out) } else { out.push(path) }
        }
    }
    // (as `off-record run` does before it translates: a program with a replacement is another case)
    crate::shader_replace::open().expect("the replacements (LARP_SHADER_REPLACE=<folder>, or 0)");
    let var = |name: &str| std::env::var_os(name).unwrap_or_else(|| panic!("{name}"));
    let list = std::fs::read_to_string(var("LARP_CORPUS_PAIRS")).expect("the pairs");
    let pairs: Vec<(String, String)> =
        list.lines().filter_map(|l| l.trim().split_once(' ')).map(|(m, p)| (m.to_owned(), p.to_owned())).collect();
    assert!(!pairs.is_empty());
    let mut all = Vec::new();
    files(Path::new(&var("LARP_CORPUS")), &mut all);
    let mut shaders = HashMap::new();
    for path in all {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let Some((stem, rest)) = name.split_once('.') else { continue };
        let stage = match rest {
            "mesh.cdxil" if pairs.iter().any(|p| p.0 == stem) => "mesh",
            "pixel.cdxil" if pairs.iter().any(|p| p.1 == stem) => "pixel",
            _ => continue,
        };
        shaders.insert(stem.to_owned(), super::super::shader(stage, &std::fs::read(&path).expect("a program")));
    }
    Corpus { pairs, shaders }
}

/// What `HostPipeline::new` makes of the two stages before it makes the pipeline.
fn stages(ms: &Arc<Shader>, ps: &Arc<Shader>, quad: bool) -> (Vec<D3D12_ROOT_PARAMETER1>, Vec<Box<D3D12_DESCRIPTOR_RANGE1>>, Vec<Stage>) {
    bindings(&[(ms, D3D12_SHADER_VISIBILITY_MESH, false), (ps, D3D12_SHADER_VISIBILITY_PIXEL, quad)]).expect("both translate")
}

fn whole(bound: &[Stage]) -> Vec<&[u8]> {
    bound.iter().map(|s| &s.translated().host.dxil[..]).collect()
}

/// `f` of every item, on a few threads, in the items' order.
fn on_threads<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..6 {
            s.spawn(|| {
                while let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                    && let Some(item) = items.get(i)
                {
                    let r = f(item);
                    done.lock().unwrap().push((i, r));
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap();
    assert_eq!(done.len(), items.len());
    done.sort_by_key(|d| d.0);
    done.into_iter().map(|d| d.1).collect()
}

type Key = (String, String, bool);

/// The two short codes of every pair, a pixel program also as its quad mask variant.
fn short(c: &Corpus) -> BTreeMap<Key, [Vec<u8>; 2]> {
    let keys: Vec<Key> = c.pairs.iter().flat_map(|(m, p)| [false, true].map(|q| (m.clone(), p.clone(), q))).collect();
    let made = on_threads(&keys, |(m, p, quad)| {
        let (_params, _ranges, bound) = stages(&c.shaders[m], &c.shaders[p], *quad);
        let whole = whole(&bound);
        assert!(mesh_output_over(whole[0]), "{m}: not over the limit");
        let codes = stage_codes(&bound, whole);
        let [Cow::Owned(ms), Cow::Owned(ps)] = &codes[..] else { panic!("{m} with {p}, quad {quad}: not two short stages") };
        [ms.clone(), ps.clone()]
    });
    keys.into_iter().zip(made).collect()
}

/// Every pair gets two short stages that belong together, element by element; the mesh stage is
/// within the limit. A pixel program of several mesh programs is the same beside each, and each of
/// those the one made for it. A short mesh stage beside another pixel program that reads more
/// does not pass for a pair (the control: such pairs are among them).
#[test]
#[ignore = "needs the title's programs (LARP_CORPUS, LARP_CORPUS_PAIRS)"]
fn every_pair_over_the_limit_gets_two_short_stages_that_belong_together() {
    let c = corpus();
    let made = short(&c);
    for ((m, p, quad), [ms, ps]) in &made {
        assert!(!mesh_output_over(ms), "{m} with {p}, quad {quad}: still over the limit");
        assert_eq!(pair_fits(ms, ps), Ok(()), "{m} with {p}, quad {quad}");
    }
    // Asked again, in the other order: what is made does not hang on what was made before.
    for ((m, p, quad), codes) in made.iter().rev().step_by(7) {
        let (_params, _ranges, bound) = stages(&c.shaders[m], &c.shaders[p], *quad);
        let again = stage_codes(&bound, whole(&bound));
        assert!(again.iter().zip(codes).all(|(a, b)| a[..] == b[..]), "{m} with {p}, quad {quad}: made otherwise the second time");
    }
    let (mut shared, mut others, mut refused) = (0, 0, 0);
    for ((m, p, quad), [ms, ps]) in &made {
        for ((m2, p2, quad2), [_, ps2]) in &made {
            if quad != quad2 {
                continue;
            }
            if p == p2 && m < m2 {
                shared += 1;
                assert!(ps == ps2, "{p}, quad {quad}: another program beside {m} than beside {m2}");
            }
            if m == m2 && p != p2 {
                others += 1;
                refused += usize::from(pair_fits(ms, ps2).is_err());
            }
        }
    }
    eprintln!(
        "{} pairs; {shared} times one pixel program beside two mesh programs; a mesh stage beside another of its pixel \
         programs than its own: {refused} of {others} are no pair",
        made.len()
    );
    assert!(shared > 0 && refused > 0, "the control shows nothing");
}

/// Both stages are short or both whole: where one of them has other code than its own translation,
/// where there is no pixel stage and where the outputs fit, both stay as they are.
#[test]
#[ignore = "needs the title's programs (LARP_CORPUS, LARP_CORPUS_PAIRS)"]
fn a_short_stage_never_stands_beside_a_whole_one() {
    let c = corpus();
    let (m, p) = &c.pairs[0];
    let untouched = |bound: &[Stage], code: Vec<&[u8]>, why: &str| {
        let codes = stage_codes(bound, code.clone());
        assert_eq!(codes.len(), code.len());
        for (made, own) in codes.iter().zip(&code) {
            assert!(matches!(made, Cow::Borrowed(b) if std::ptr::eq(*b, *own)), "{why}: a stage was changed");
        }
    };
    let (_params, _ranges, mut bound) = stages(&c.shaders[m], &c.shaders[p], false);
    // (its code asked for before the marks below say that another is bound)
    let own: Vec<Vec<u8>> = whole(&bound).into_iter().map(<[u8]>::to_vec).collect();
    let own = || own.iter().map(|c| &c[..]).collect::<Vec<_>>();
    assert!(stage_codes(&bound, own()).iter().all(|c| matches!(c, Cow::Owned(_))), "the pair as it is");
    for stage in 0..2 {
        bound[stage].lists = true;
        untouched(&bound, own(), "a stage that reads through the lists");
        bound[stage].lists = false;
    }
    untouched(&bound[..1], own()[..1].to_vec(), "no pixel stage");
    let short: Vec<Vec<u8>> = stage_codes(&bound, own()).into_iter().map(Cow::into_owned).collect();
    untouched(&bound, short.iter().map(|c| &c[..]).collect(), "a mesh program within the limit");
}

/// The software device makes a pipeline of every pair of short stages, and refuses a short mesh
/// stage beside a pixel program that reads what it lacks. (How many of the whole pairs it makes is
/// said, not asked for.)
#[test]
#[ignore = "needs the title's programs (LARP_CORPUS, LARP_CORPUS_PAIRS); the software device"]
fn the_software_device_makes_a_pipeline_of_every_short_pair() {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};
    // SAFETY: plain DXGI and D3D12 calls with valid out pointers.
    let device = unsafe {
        let warp: IDXGIAdapter = CreateDXGIFactory1::<IDXGIFactory4>().expect("factory").EnumWarpAdapter().expect("WARP");
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&warp, D3D_FEATURE_LEVEL_12_0, &mut device).expect("the software device");
        device.expect("the software device")
    };
    if crate::host::mesh_shaders_supported(&device) != Some(true) {
        panic!("this software device has no mesh shaders at shader model 6.6: nothing shown");
    }
    let c = corpus();
    let made = short(&c);
    let pipeline = |(m, p, quad): &Key, ms: &[u8], ps: &[u8]| -> windows::core::Result<ID3D12PipelineState> {
        let (params, _ranges, bound) = stages(&c.shaders[m], &c.shaders[p], *quad);
        let samplers: Vec<D3D12_STATIC_SAMPLER_DESC> = bound
            .iter()
            .zip([D3D12_SHADER_VISIBILITY_MESH, D3D12_SHADER_VISIBILITY_PIXEL])
            .flat_map(|(s, visibility)| static_samplers(&s.translated().host, visibility))
            .collect();
        let (root, _) = root_signature(&device, &params, &samplers, false)?;
        let code = |c: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: c.as_ptr().cast(), BytecodeLength: c.len() };
        // (no targets and no depth: only the stages are asked about)
        let mut g = GraphicsState::default();
        g.depth.DepthEnable = false.into();
        mesh_pipeline(&device, &root, code(ms), code(ps), &g, u32::MAX, false, "mesh limit test")
    };
    let keys: Vec<(&Key, &[Vec<u8>; 2])> = made.iter().collect();
    let failed: Vec<String> = on_threads(&keys, |(key, [ms, ps])| pipeline(key, ms, ps).err().map(|e| format!("{key:?}: {e}")))
        .into_iter()
        .flatten()
        .collect();
    let whole_taken = on_threads(&keys, |(key, _)| {
        let (_params, _ranges, bound) = stages(&c.shaders[&key.0], &c.shaders[&key.1], key.2);
        let code = whole(&bound);
        pipeline(key, code[0], code[1]).is_ok()
    });
    eprintln!(
        "short pairs made: {} of {}; whole pairs made: {}",
        keys.len() - failed.len(),
        keys.len(),
        whole_taken.iter().filter(|&&t| t).count()
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
    // The control: beside a pixel program that reads what the mesh stage lacks.
    let wrong: Vec<(&Key, &Vec<u8>, &Vec<u8>)> = keys
        .iter()
        .flat_map(|(key, [ms, _])| keys.iter().filter(move |(k, _)| k.0 == key.0 && k.2 == key.2).map(move |(k, [_, ps])| (*k, ms, ps)))
        .filter(|(_, ms, ps)| pair_fits(ms, ps).is_err_and(|e| e.starts_with("no output")))
        .take(8)
        .collect();
    let refused = on_threads(&wrong, |(key, ms, ps)| pipeline(key, ms, ps).is_err()).into_iter().filter(|&r| r).count();
    eprintln!("a short mesh stage beside a pixel program that reads what it lacks: {refused} of {} refused", wrong.len());
    assert!(!wrong.is_empty() && refused == wrong.len(), "the software device does not look at the pair: the test above shows little");
}
