//! A measurement of pixel programs in the title's own draws: each mesh draw of
//! a pipeline whose pixel program is listed is drawn again, right after the
//! title's, with that program and with each variant of it, in turn, under
//! the card's timestamps (`crate::cardzones`). Every variant runs the same
//! draw of the same frame on the same data, so what they take compares
//! without the scene, the time of day or the camera in between.
//!
//! - `LARP_BENCH_PS=<hash>[,<hash>...]`: the pixel programs (the hashes the
//!   log prints, 16 hex digits).
//! - `LARP_BENCH_VARIANTS=<folder>[;<folder>...]`: each folder holds variant
//!   `n` (from 1) as `<hash>.pixel.dxil`, and in `heap-2097152\` for the wide
//!   view heap, as the replacement folder does. Variant 0 is the pipeline's
//!   own pixel program.
//! - `LARP_BENCH_DIR=<folder>`: a file named `now` there starts a measure;
//!   the file is removed.
//! - `LARP_BENCH_FRAMES` (30): the frames a measure lasts.
//! - `LARP_BENCH_DRAWS` (4): draws of each program measured a frame.
//! - `LARP_BENCH_REPEATS` (8) and `LARP_BENCH_ROUNDS` (2): each round draws
//!   every variant in turn, `REPEATS` times each.
//!
//! The card's time report (`LARP_CARD_TIMES=1`, which a measure needs) lists
//! each variant as `bench <hash> v<n>`. The repeats write neither depth nor
//! stencil, and their depth test also passes at the depth the title's draw
//! left (`GraphicsState::bench`): they shade the pixels the draw left
//! visible, every variant the same ones.

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::ID3D12PipelineState;

use crate::host::HostList;

struct Config {
    hashes: Vec<String>,
    variants: Vec<PathBuf>,
    /// `LARP_BENCH_CAPTURE`: the capture's folder (its programs in, what they read out).
    capture: Option<PathBuf>,
    dir: Option<PathBuf>,
    frames: u64,
    draws: u32,
    repeats: u32,
    rounds: u32,
}

fn number(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).filter(|&n| n > 0).unwrap_or(default)
}

fn config() -> Option<&'static Config> {
    static CONFIG: OnceLock<Option<Config>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let hashes: Vec<String> = std::env::var("LARP_BENCH_PS")
                .ok()?
                .split(',')
                .map(|h| h.trim().trim_start_matches("0x").to_ascii_lowercase())
                .filter(|h| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()))
                .collect();
            let capture = std::env::var_os("LARP_BENCH_CAPTURE").map(PathBuf::from);
            if hashes.is_empty() || (capture.is_none() && !crate::cardzones::times()) {
                tracing::warn!(
                    "bench: LARP_BENCH_PS needs program hashes, and LARP_CARD_TIMES=1 or LARP_BENCH_CAPTURE; no measure"
                );
                return None;
            }
            let variants = std::env::var("LARP_BENCH_VARIANTS")
                .unwrap_or_default()
                .split(';')
                .map(str::trim)
                .filter(|f| !f.is_empty())
                .map(PathBuf::from)
                .collect();
            let c = Config {
                hashes,
                variants,
                capture,
                dir: std::env::var_os("LARP_BENCH_DIR").map(PathBuf::from),
                frames: number("LARP_BENCH_FRAMES", 30),
                draws: number("LARP_BENCH_DRAWS", 4) as u32,
                repeats: number("LARP_BENCH_REPEATS", 8) as u32,
                rounds: number("LARP_BENCH_ROUNDS", 2) as u32,
            };
            tracing::info!(
                programs = ?c.hashes,
                variants = ?c.variants,
                dir = ?c.dir,
                frames = c.frames,
                draws = c.draws,
                repeats = c.repeats,
                rounds = c.rounds,
                capture = ?c.capture,
                "bench: on"
            );
            Some(c)
        })
        .as_ref()
}

/// A pipeline with pixel program `hash` gets the measure's pipelines.
pub(crate) fn wanted(hash: &str) -> bool {
    config().is_some_and(|c| c.hashes.iter().any(|h| h == hash))
}

/// The code of each variant of program `hash` (from 1), `None` where its
/// folder has none.
pub(crate) fn variant_code(hash: &str) -> Vec<Option<Vec<u8>>> {
    let Some(c) = config() else { return Vec::new() };
    let wide = larp_shader::emit::view_heap_limit() == (1 << 21) - 1;
    c.capture
        .as_ref()
        .map_or(&c.variants[..], std::slice::from_ref)
        .iter()
        .map(|folder| {
            let name = format!("{hash}.pixel.dxil");
            let path = if wide { folder.join("heap-2097152").join(&name) } else { folder.join(&name) };
            match std::fs::read(&path) {
                Ok(code) => Some(code),
                Err(e) => {
                    tracing::warn!(path = %path.display(), error = %e, "bench: a variant cannot be read, left out");
                    None
                }
            }
        })
        .collect()
}

/// The last frame (presented count) of the measure going on.
static UNTIL: AtomicU64 = AtomicU64::new(0);

/// At each frame presented: a `now` file in the bench folder starts a measure.
pub(crate) fn frame() {
    let Some(c) = config() else { return };
    let Some(dir) = &c.dir else { return };
    if std::fs::remove_file(dir.join("now")).is_ok() {
        let now = crate::queue::presented();
        if c.capture.is_some() {
            let mut st = CAPTURE.lock().unwrap_or_else(|e| e.into_inner());
            st.pending = c.hashes.clone();
            CAPTURING.store(true, Relaxed);
            tracing::info!(programs = ?st.pending, "bench: capture starts");
            return;
        }
        UNTIL.store(now + 1 + c.frames, Relaxed);
        tracing::info!(from = now + 1, frames = c.frames, "bench: measure starts");
    }
}

/// A measure or a capture is going on for the frame being recorded.
#[inline(always)]
pub(crate) fn on() -> bool {
    UNTIL.load(Relaxed) > crate::queue::presented() || CAPTURING.load(Relaxed)
}

/// The bench is in capture mode (`LARP_BENCH_CAPTURE`).
pub(crate) fn capture_on() -> bool {
    config().is_some_and(|c| c.capture.is_some())
}

/// One more draw of program `hash` measured in this frame, if it has room.
pub(crate) fn take(hash: &str) -> bool {
    let Some(c) = config() else { return false };
    static TAKEN: Mutex<Vec<(String, u64, u32)>> = Mutex::new(Vec::new());
    let frame = crate::queue::presented();
    let mut taken = TAKEN.lock().unwrap_or_else(|e| e.into_inner());
    match taken.iter_mut().find(|(h, _, _)| h == hash) {
        Some((_, f, n)) if *f == frame => {
            if *n >= c.draws {
                return false;
            }
            *n += 1;
        }
        Some(entry) => *entry = (hash.to_owned(), frame, 1),
        None => taken.push((hash.to_owned(), frame, 1)),
    }
    true
}

/// The repeats of a draw: for each round, each of `pipelines` (variant 0
/// first) under a card mark of its own, `draw` with it `REPEATS` times.
pub(crate) fn run(list: &HostList, hash: &str, pipelines: &[ID3D12PipelineState], mut draw: impl FnMut(&ID3D12PipelineState)) {
    let Some(c) = config() else { return };
    let short = &hash[..hash.len().min(16)];
    for _ in 0..c.rounds {
        for (v, pso) in pipelines.iter().enumerate() {
            let key = key(short, v);
            crate::cardzones::mark(list, key, || Cow::Owned(format!("bench {short} v{v}")));
            list.keep(pso);
            for _ in 0..c.repeats {
                draw(pso);
            }
        }
    }
    // The title's work after it goes under a mark of its own.
    crate::cardzones::mark(list, key(short, usize::MAX), || Cow::Borrowed("bench end"));
}

/// A mark key of its own for variant `v` of program `hash`.
fn key(hash: &str, v: usize) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    ("larp bench", hash, v).hash(&mut h);
    h.finish()
}

// The capture (`LARP_BENCH_CAPTURE=<folder>`): at a `now`, the next draw of each program is drawn once more
// with `<folder>\<hash>.pixel.dxil`, a version of it that logs what it reads (made by the shader tools'
// benchgen.py) into a buffer every view heap shows at the loop report's slot. A few frames later what it
// logged is written to `<folder>\<hash>.loads.bin` (records of kind, slot, byte offset and value, one for
// each distinct read), `<hash>.pixels.bin` (a record per pixel shaded: its inputs) and `<hash>.meta.txt`
// (the user data, the targets and blend, and each texture's and sampler's description): what the
// stand-alone bench (larp-shaderbench) draws the program with.

/// Bytes of the log's parts, as benchgen.py lays them out.
const LOG_LOADS: usize = 4096;
const LOG_LOADS_END: usize = LOG_LOADS + (32 << 20);
const LOG_PIXELS: usize = LOG_LOADS_END;
const LOG_PIXELS_END: usize = LOG_PIXELS + (64 << 20);

struct Log {
    buffer: windows::Win32::Graphics::Direct3D12::ID3D12Resource,
    data: usize,
}

// SAFETY: D3D12 objects are free-threaded; `data` is a persistent mapping.
unsafe impl Send for Log {}
// SAFETY: as above.
unsafe impl Sync for Log {}

fn log() -> Option<&'static Log> {
    static LOG: OnceLock<Option<Log>> = OnceLock::new();
    LOG.get_or_init(|| {
        let (buffer, data) = crate::host::host()?.shared_buffer(crate::hostmem::Pool::Diagnostics, LOG_PIXELS_END as u64)?;
        crate::host::name(&buffer, || "bench capture log".into());
        Some(Log { buffer, data: data as usize })
    })
    .as_ref()
}

/// Shows the capture's log in view heap `heap` at the loop report's slot, if `first_dynamic`, the heap's
/// first dynamic slot, puts that slot where shaders know it (as `crate::loopreport::show`).
pub(crate) fn show(heap: &crate::descriptor::host::HostHeap, first_dynamic: u32) {
    if !capture_on() || larp_shader::emit::loop_report() {
        return;
    }
    let slot = larp_shader::emit::loop_report_slot();
    if first_dynamic + 1 != slot {
        tracing::warn!(first_dynamic, slot, "bench: the capture's log is not shown in a view heap whose slots lie elsewhere");
        return;
    }
    if let Some(log) = log() {
        heap.raw_uav_at(slot, &log.buffer, 0, LOG_PIXELS_END as u64);
    }
}

#[derive(Default)]
struct CaptureState {
    /// Programs to capture at their next draw.
    pending: Vec<String>,
    /// The program captured and the frame it was drawn in, until written.
    flight: Option<(String, u64)>,
}

static CAPTURE: Mutex<CaptureState> = Mutex::new(CaptureState { pending: Vec::new(), flight: None });
static CAPTURING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// What the pipelines of each program measured are drawn with: written into the capture.
static STATES: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// Notes the targets, blend and samples of a pipeline of program `hash` (its first only).
pub(crate) fn note_state(hash: &str, state: impl FnOnce() -> String) {
    if !capture_on() {
        return;
    }
    let mut states = STATES.lock().unwrap_or_else(|e| e.into_inner());
    if !states.iter().any(|(h, _)| h == hash) {
        states.push((hash.to_owned(), state()));
    }
}

/// The samplers made, by the descriptor they were made at, in a capture.
static SAMPLERS: Mutex<Option<std::collections::HashMap<usize, [u32; 13]>>> = Mutex::new(None);

/// A sampler was made at descriptor `at` (`crate::descriptor::host::make`).
pub(crate) fn sampler_made(at: usize, desc: &windows::Win32::Graphics::Direct3D12::D3D12_SAMPLER_DESC) {
    if !capture_on() {
        return;
    }
    // SAFETY: a plain description of 13 dwords.
    let words = unsafe { std::ptr::from_ref(desc).cast::<[u32; 13]>().read_unaligned() };
    SAMPLERS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(at, words);
}

/// At a draw of program `hash` with `pipelines` (the second the capture's): draws it with the capture's
/// program if the program waits for one, and writes a capture the card is surely done with. True if it drew.
pub(crate) fn capture(
    list: &HostList,
    hash: &str,
    pipelines: &[ID3D12PipelineState],
    view: Option<&crate::descriptor::host::HostHeap>,
    sampler: Option<&crate::descriptor::host::HostHeap>,
    draw: impl FnOnce(&ID3D12PipelineState),
) -> bool {
    let Some(log) = log() else { return false };
    let mut st = CAPTURE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((captured, frame)) = &st.flight {
        if crate::queue::presented() < frame + 4 {
            return false;
        }
        write_capture(log, captured, view, sampler);
        st.flight = None;
    }
    let Some(at) = st.pending.iter().position(|h| h == hash) else {
        if st.pending.is_empty() {
            CAPTURING.store(false, Relaxed);
        }
        return false;
    };
    if pipelines.len() < 2 {
        return false;
    }
    st.pending.remove(at);
    // SAFETY: the log's mapping; the card is done with the last capture (above) and no other program writes it.
    unsafe { std::ptr::write_bytes(log.data as *mut u8, 0, LOG_LOADS) };
    list.keep(&pipelines[1]);
    draw(&pipelines[1]);
    st.flight = Some((hash.to_owned(), crate::queue::presented()));
    tracing::info!(hash, "bench: captured a draw");
    true
}

fn write_capture(
    log: &Log,
    hash: &str,
    view: Option<&crate::descriptor::host::HostHeap>,
    sampler: Option<&crate::descriptor::host::HostHeap>,
) {
    use std::fmt::Write as _;
    let Some(dir) = config().and_then(|c| c.capture.clone()) else { return };
    let base = log.data as *const u8;
    // SAFETY: the log's mapping, LOG_PIXELS_END bytes; the card is done writing it.
    let word = |at: usize| unsafe { base.add(at).cast::<u32>().read_volatile() };
    let (load_bytes, pixel_bytes) = (word(0) as usize, word(4) as usize);
    let loads_kept = load_bytes.min(LOG_LOADS_END - LOG_LOADS) / 16;
    let pixels_kept = pixel_bytes.min(LOG_PIXELS_END - LOG_PIXELS);
    let mut loads = std::collections::BTreeMap::<(u32, u32, u32), u32>::new();
    let mut differing = 0u64;
    for r in 0..loads_kept {
        let at = LOG_LOADS + r * 16;
        let (kind, slot, offset, value) = (word(at), word(at + 4), word(at + 8), word(at + 12));
        if let Some(old) = loads.insert((kind, slot, offset), value)
            && old != value
        {
            differing += 1;
        }
    }
    let mut bytes = Vec::with_capacity(loads.len() * 16);
    for (&(kind, slot, offset), &value) in &loads {
        for w in [kind, slot, offset, value] {
            bytes.extend_from_slice(&w.to_le_bytes());
        }
    }
    let written = std::fs::write(dir.join(format!("{hash}.loads.bin")), &bytes).and_then(|()| {
        // SAFETY: as above.
        let pixels = unsafe { std::slice::from_raw_parts(base.add(LOG_PIXELS), pixels_kept) };
        std::fs::write(dir.join(format!("{hash}.pixels.bin")), pixels)
    });
    let mut meta = String::new();
    let _ = writeln!(meta, "hash {hash}");
    let _ = writeln!(meta, "heap {}", larp_shader::emit::view_heap_limit());
    let _ = writeln!(
        meta,
        "log loads {} kept {loads_kept} distinct {} differing {differing} pixel_bytes {pixel_bytes} kept {pixels_kept}",
        load_bytes / 16,
        loads.len()
    );
    let _ = write!(meta, "user");
    for i in 0..64 {
        let _ = write!(meta, " {:08x}", word(64 + i * 4));
    }
    let _ = writeln!(meta);
    if let Some((_, state)) = STATES.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(h, _)| h == hash) {
        let _ = writeln!(meta, "{state}");
    }
    let samplers = SAMPLERS.lock().unwrap_or_else(|e| e.into_inner());
    let mut seen = std::collections::BTreeSet::new();
    for &(kind, slot, _) in loads.keys() {
        if !matches!(kind, 15 | 19 | 23) || !seen.insert((kind, slot)) {
            continue;
        }
        if kind == 19 {
            let words = sampler.and_then(|h| samplers.as_ref()?.get(&h.cpu(slot).ptr).copied());
            match words {
                Some(w) => {
                    let _ = writeln!(meta, "sampler {slot} {}", w.map(|w| format!("{w:08x}")).join(" "));
                }
                None => {
                    let _ = writeln!(meta, "sampler {slot} unknown");
                }
            }
            continue;
        }
        match view.and_then(|h| h.kept_resource(slot)) {
            Some(r) => {
                // SAFETY: a live resource the slot holds.
                let d = unsafe { r.GetDesc() };
                let _ = writeln!(
                    meta,
                    "texture {slot} kind {kind} dimension {} width {} height {} depth {} mips {} format {} samples {} flags {}",
                    d.Dimension.0, d.Width, d.Height, d.DepthOrArraySize, d.MipLevels, d.Format.0, d.SampleDesc.Count, d.Flags.0
                );
            }
            None => {
                let _ = writeln!(meta, "texture {slot} kind {kind} null");
            }
        }
    }
    let written = written.and_then(|()| std::fs::write(dir.join(format!("{hash}.meta.txt")), meta));
    match written {
        Ok(()) => tracing::info!(
            hash,
            loads = loads.len(),
            pixels_bytes = pixels_kept,
            overflow = load_bytes > LOG_LOADS_END - LOG_LOADS || pixel_bytes > LOG_PIXELS_END - LOG_PIXELS,
            differing,
            "bench: capture written"
        ),
        Err(e) => tracing::warn!(hash, error = %e, "bench: the capture cannot be written"),
    }
}
