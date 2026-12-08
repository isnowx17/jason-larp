//! larp-shaderbench: draws versions of a pixel program on a draw captured from the game
//! (`LARP_BENCH_CAPTURE`, `crates/larp-gpu/src/bench.rs`), with what the program read there, and says
//! what each takes against the first and whether it draws the same.
//!
//! ```text
//! larp-shaderbench <capture folder> <hash> --stride <bytes> --user <dwords> --vs <dxil> --cover <dxil>
//!     <name>=<dxil> [<name>=<dxil> ...] [--ms <ms a block>] [--rounds <n>] [--area <w>x<h>]
//! ```
//!
//! A row of the area holds every 2x2 quad of the draw once, in order, and the rows repeat it (as many
//! pixels as a 1024x384 area unless `--area` says), so a draw is the program's work and not the draw's
//! own cost; the program reads a quad's records from a table of them that stays in the caches.
//!
//! Each version is the program as the shader tools' benchgen.py harness makes it: its inputs read from
//! the captured pixels, a root signature of the bench's own embedded. The first version is what the
//! others are measured against. Nothing else runs on the card meanwhile, and the versions take turns in
//! every round, so what they take compares from one run to the next.

use std::collections::BTreeMap;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::*;
use windows::core::{BOOL, Interface};

const TILE: u64 = 64 * 1024;

struct Args {
    folder: PathBuf,
    hash: String,
    stride: u32,
    user: u32,
    vs: PathBuf,
    cover: PathBuf,
    versions: Vec<(String, PathBuf)>,
    block_ms: f64,
    rounds: usize,
    debug: bool,
    /// The pixels the area holds about as many of as an area of these sides.
    area: (u32, u32),
}

fn args() -> Result<Args> {
    let mut it = std::env::args().skip(1);
    let folder = PathBuf::from(it.next().ok_or_else(|| anyhow!("no capture folder"))?);
    let hash = it.next().ok_or_else(|| anyhow!("no program hash"))?;
    let (mut stride, mut user, mut vs, mut cover) = (0, 0, None, None);
    let (mut versions, mut block_ms, mut rounds, mut debug, mut area) = (Vec::new(), 4.0, 12, false, (1024, 384));
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or_else(|| anyhow!("{a}: no value"));
        match a.as_str() {
            "--stride" => stride = value()?.parse()?,
            "--user" => user = value()?.parse()?,
            "--vs" => vs = Some(PathBuf::from(value()?)),
            "--cover" => cover = Some(PathBuf::from(value()?)),
            "--ms" => block_ms = value()?.parse()?,
            "--rounds" => rounds = value()?.parse()?,
            "--debug" => debug = true,
            "--area" => {
                let v = value()?;
                let (x, y) = v.split_once('x').ok_or_else(|| anyhow!("--area {v}: <w>x<h>"))?;
                area = (x.parse()?, y.parse()?);
            }
            v => {
                let (name, path) = v.split_once('=').ok_or_else(|| anyhow!("{v}: a version is <name>=<dxil>"))?;
                versions.push((name.to_owned(), PathBuf::from(path)));
            }
        }
    }
    if stride == 0 || stride % 4 != 0 || versions.is_empty() {
        bail!("--stride (a multiple of 4) and at least one version are needed");
    }
    if area.0 < 2 || area.1 < 2 || area.0 > 8192 || area.1 > 8192 {
        bail!("--area {}x{}: from 2x2 to 8192x8192", area.0, area.1);
    }
    let area = (area.0 & !1, area.1 & !1);
    Ok(Args {
        folder,
        hash,
        stride,
        user,
        vs: vs.ok_or_else(|| anyhow!("--vs"))?,
        cover: cover.ok_or_else(|| anyhow!("--cover"))?,
        versions,
        block_ms,
        rounds: rounds.max(1),
        debug,
        area,
    })
}

/// A texture the program sampled: its slot, the kind of view (15: 2D, 23: 2D array), its description.
struct Texture {
    slot: u32,
    kind: u32,
    desc: Option<D3D12_RESOURCE_DESC>,
}

struct Meta {
    null_slot: u32,
    user: Vec<u32>,
    targets: Vec<DXGI_FORMAT>,
    blend: D3D12_BLEND_DESC,
    textures: Vec<Texture>,
    samplers: Vec<(u32, Option<D3D12_SAMPLER_DESC>)>,
}

fn read_meta(path: &Path) -> Result<Meta> {
    let text = std::fs::read_to_string(path).with_context(|| path.display().to_string())?;
    let mut m = Meta {
        null_slot: 0,
        user: Vec::new(),
        targets: Vec::new(),
        blend: D3D12_BLEND_DESC::default(),
        textures: Vec::new(),
        samplers: Vec::new(),
    };
    for line in text.lines() {
        let w: Vec<&str> = line.split_whitespace().collect();
        let field = |name: &str| -> Result<u64> {
            let at = w.iter().position(|x| *x == name).ok_or_else(|| anyhow!("{line}: no {name}"))?;
            Ok(w.get(at + 1).ok_or_else(|| anyhow!("{line}: {name}"))?.parse()?)
        };
        match w.first().copied() {
            Some("heap") => m.null_slot = w[1].parse()?,
            Some("user") => {
                m.user = w[1..].iter().map(|x| u32::from_str_radix(x, 16)).collect::<Result<_, _>>()?;
            }
            Some("targets") => {
                let n: usize = w[1].parse()?;
                m.targets = w[2..2 + n].iter().map(|x| x.parse().map(DXGI_FORMAT)).collect::<Result<_, _>>()?;
            }
            Some("blend") => {
                let v: Vec<i32> = w[1..].iter().map(|x| x.parse()).collect::<Result<_, _>>()?;
                if v.len() != 2 + 8 * 10 {
                    bail!("{line}: a blend of {} numbers", v.len());
                }
                m.blend.AlphaToCoverageEnable = BOOL(v[0]);
                m.blend.IndependentBlendEnable = BOOL(v[1]);
                for i in 0..8 {
                    let r = &v[2 + i * 10..12 + i * 10];
                    m.blend.RenderTarget[i] = D3D12_RENDER_TARGET_BLEND_DESC {
                        BlendEnable: BOOL(r[0]),
                        LogicOpEnable: BOOL(r[1]),
                        SrcBlend: D3D12_BLEND(r[2]),
                        DestBlend: D3D12_BLEND(r[3]),
                        BlendOp: D3D12_BLEND_OP(r[4]),
                        SrcBlendAlpha: D3D12_BLEND(r[5]),
                        DestBlendAlpha: D3D12_BLEND(r[6]),
                        BlendOpAlpha: D3D12_BLEND_OP(r[7]),
                        LogicOp: D3D12_LOGIC_OP(r[8]),
                        RenderTargetWriteMask: r[9] as u8,
                    };
                }
            }
            Some("texture") => {
                let slot = w[1].parse()?;
                let kind = field("kind")? as u32;
                let desc = if w.contains(&"null") {
                    None
                } else {
                    Some(D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION(field("dimension")? as i32),
                        Alignment: 0,
                        Width: field("width")?,
                        Height: field("height")? as u32,
                        DepthOrArraySize: field("depth")? as u16,
                        MipLevels: field("mips")? as u16,
                        Format: DXGI_FORMAT(field("format")? as i32),
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
                        Flags: D3D12_RESOURCE_FLAGS(field("flags")? as i32),
                    })
                };
                m.textures.push(Texture { slot, kind, desc });
            }
            Some("sampler") => {
                let slot = w[1].parse()?;
                let desc = if w[2] == "unknown" {
                    None
                } else {
                    let words: Vec<u32> = w[2..15].iter().map(|x| u32::from_str_radix(x, 16)).collect::<Result<_, _>>()?;
                    let words: [u32; 13] = words.try_into().map_err(|_| anyhow!("{line}: 13 words"))?;
                    // SAFETY: a plain description of 13 dwords, as the game wrote it.
                    Some(unsafe { std::ptr::from_ref(&words).cast::<D3D12_SAMPLER_DESC>().read_unaligned() })
                };
                m.samplers.push((slot, desc));
            }
            _ => {}
        }
    }
    if m.null_slot == 0 {
        bail!("{}: no heap", path.display());
    }
    // A program without targets (a depth or alpha test): the harness writes 1 where it keeps the pixel.
    if m.targets.is_empty() {
        m.targets = vec![DXGI_FORMAT_R8G8B8A8_UNORM];
        m.blend = plain_blend();
    }
    Ok(m)
}

struct Gpu {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    alloc: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    value: u64,
    event: HANDLE,
    /// Upload buffers the list being recorded reads.
    uploads: Vec<ID3D12Resource>,
}

impl Gpu {
    fn new(debug: bool) -> Result<Gpu> {
        unsafe {
            if debug {
                let mut d: Option<ID3D12Debug> = None;
                D3D12GetDebugInterface(&mut d)?;
                d.ok_or_else(|| anyhow!("no debug layer"))?.EnableDebugLayer();
            }
            let factory: IDXGIFactory6 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
            let adapter: IDXGIAdapter1 = factory.EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE)?;
            let desc = adapter.GetDesc1()?;
            let name = String::from_utf16_lossy(&desc.Description);
            println!("card: {}", name.trim_end_matches('\0'));
            let mut dred: Option<ID3D12DeviceRemovedExtendedDataSettings> = None;
            if D3D12GetDebugInterface(&mut dred).is_ok()
                && let Some(dred) = dred
            {
                dred.SetAutoBreadcrumbsEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
                dred.SetPageFaultEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
            }
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device)?;
            let device = device.ok_or_else(|| anyhow!("no device"))?;
            // The tables are reserved buffers whose unmapped tiles must read zero.
            let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
            device.CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS,
                std::ptr::from_mut(&mut options).cast(),
                size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS>() as u32,
            )?;
            if options.TiledResourcesTier.0 < D3D12_TILED_RESOURCES_TIER_2.0 {
                bail!("the card's unmapped tiles do not read zero (tiled resources tier {})", options.TiledResourcesTier.0);
            }
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                ..Default::default()
            })?;
            let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)?;
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
            let event = CreateEventW(None, false, false, None)?;
            Ok(Gpu { device, queue, alloc, list, fence, value: 0, event, uploads: Vec::new() })
        }
    }

    /// Runs what is recorded and waits for it.
    fn run(&mut self) -> Result<()> {
        unsafe {
            self.list.Close()?;
            messages(&self.device);
            self.queue.ExecuteCommandLists(&[Some(self.list.cast()?)]);
            self.value += 1;
            self.queue.Signal(&self.fence, self.value)?;
            self.fence.SetEventOnCompletion(self.value, self.event)?;
            WaitForSingleObject(self.event, INFINITE);
            messages(&self.device);
            if let Err(e) = self.device.GetDeviceRemovedReason() {
                dred_report(&self.device);
                bail!("the card stopped: {e}");
            }
            self.alloc.Reset()?;
            self.list.Reset(&self.alloc, None)?;
        }
        self.uploads.clear();
        Ok(())
    }

    fn buffer(&self, size: u64, heap: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES) -> Result<ID3D12Resource> {
        let mut r: Option<ID3D12Resource> = None;
        unsafe {
            self.device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &buffer_desc(size),
                state,
                None,
                &mut r,
            )?;
        }
        r.ok_or_else(|| anyhow!("no buffer"))
    }

    /// An upload buffer holding `bytes`, kept until the list runs.
    fn upload(&mut self, bytes: &[u8]) -> Result<ID3D12Resource> {
        let r = self.buffer(bytes.len().max(4) as u64, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ)?;
        unsafe {
            let mut at = std::ptr::null_mut();
            r.Map(0, None, Some(&mut at))?;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), at.cast::<u8>(), bytes.len());
            r.Unmap(0, None);
        }
        self.uploads.push(r.clone());
        Ok(r)
    }
}

/// The debug layer's messages since the last call (`--debug`).
fn messages(device: &ID3D12Device) {
    let Ok(q) = device.cast::<ID3D12InfoQueue>() else { return };
    unsafe {
        for i in 0..q.GetNumStoredMessages() {
            let mut len = 0usize;
            let _ = q.GetMessage(i, None, &mut len);
            let mut buf = vec![0u64; len.div_ceil(8)];
            let m = buf.as_mut_ptr().cast::<D3D12_MESSAGE>();
            if q.GetMessage(i, Some(m), &mut len).is_ok() {
                let text = std::slice::from_raw_parts((*m).pDescription, (*m).DescriptionByteLength.saturating_sub(1));
                println!("  d3d12: {}", String::from_utf8_lossy(text));
            }
        }
        q.ClearStoredMessages();
    }
}

/// Says where the card stopped: the last operation each list finished, and the address of a page fault.
fn dred_report(device: &ID3D12Device) {
    let Ok(dred) = device.cast::<ID3D12DeviceRemovedExtendedData>() else { return };
    unsafe {
        if let Ok(crumbs) = dred.GetAutoBreadcrumbsOutput() {
            let mut node = crumbs.pHeadAutoBreadcrumbNode;
            while !node.is_null() {
                let n = &*node;
                let done = if n.pLastBreadcrumbValue.is_null() { 0 } else { *n.pLastBreadcrumbValue };
                let ops = std::slice::from_raw_parts(n.pCommandHistory, n.BreadcrumbCount as usize);
                if (done as usize) < ops.len() {
                    println!(
                        "  list stopped after {done} of {} operations; the next: {:?}",
                        ops.len(),
                        ops.get(done as usize).map(|o| o.0)
                    );
                }
                node = n.pNext;
            }
        }
        if let Ok(fault) = dred.GetPageFaultAllocationOutput() {
            println!("  page fault at {:#x}", fault.PageFaultVA);
        }
    }
}

fn buffer_desc(size: u64) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Alignment: 0,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_NONE,
    }
}

fn transition(r: &ID3D12Resource, before: D3D12_RESOURCE_STATES, after: D3D12_RESOURCE_STATES) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                // SAFETY: a borrowed pointer; the barrier never releases it.
                pResource: unsafe { std::mem::transmute_copy(r) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

fn copy_location(r: &ID3D12Resource, sub: Option<u32>, footprint: Option<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: a borrowed pointer; the location never releases it.
        pResource: unsafe { std::mem::transmute_copy(r) },
        Type: if footprint.is_some() { D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT } else { D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX },
        Anonymous: match footprint {
            Some(f) => D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: f },
            None => D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: sub.unwrap_or(0) },
        },
    }
}

/// A buffer holding `words` (byte offset, value) and `fill` everywhere else, at least `span` bytes:
/// committed where it is small, else reserved, the tiles that hold words mapped each to a tile of its
/// own and every other tile to one shared tile of `fill`. A program reading where the capture saw
/// nothing reads `fill` there, and never leaves the buffer: a root view has no bounds of its own.
fn memory(gpu: &mut Gpu, words: &BTreeMap<u32, u32>, span: u64, fill: u32) -> Result<ID3D12Resource> {
    let end = words.keys().next_back().map_or(0, |&o| u64::from(o) + 4).max(span);
    let size = end.div_ceil(TILE).max(1) * TILE;
    let pattern = |bytes: &mut [u8]| {
        for c in bytes.chunks_exact_mut(4) {
            c.copy_from_slice(&fill.to_le_bytes());
        }
    };
    if size <= 64 << 20 {
        let mut bytes = vec![0u8; size as usize];
        pattern(&mut bytes);
        for (&o, &v) in words {
            bytes[o as usize..o as usize + 4].copy_from_slice(&v.to_le_bytes());
        }
        let r = gpu.buffer(size, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON)?;
        let up = gpu.upload(&bytes)?;
        unsafe { gpu.list.CopyBufferRegion(&r, 0, &up, 0, size) };
        return Ok(r);
    }
    let tiles: Vec<u64> = words.keys().map(|&o| u64::from(o) / TILE).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let all = (size / TILE) as u32;
    // A tile the words do not touch, to write the shared tile through.
    let free = (0..u64::from(all)).rev().find(|t| tiles.binary_search(t).is_err()).ok_or_else(|| anyhow!("no free tile"))?;
    let mut r: Option<ID3D12Resource> = None;
    let mut heap: Option<ID3D12Heap> = None;
    unsafe {
        gpu.device.CreateReservedResource(&buffer_desc(size), D3D12_RESOURCE_STATE_COMMON, None, &mut r)?;
        gpu.device.CreateHeap(
            &D3D12_HEAP_DESC {
                SizeInBytes: (tiles.len() as u64 + 1) * TILE,
                Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                Alignment: TILE,
                Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
            },
            &mut heap,
        )?;
    }
    let (r, heap) = (r.ok_or_else(|| anyhow!("no reserved buffer"))?, heap.ok_or_else(|| anyhow!("no heap"))?);
    let region = |x: u32, tiles: u32| {
        (
            D3D12_TILED_RESOURCE_COORDINATE { X: x, Y: 0, Z: 0, Subresource: 0 },
            D3D12_TILE_REGION_SIZE { NumTiles: tiles, UseBox: false.into(), Width: 0, Height: 0, Depth: 0 },
        )
    };
    unsafe {
        // Every tile to heap tile 0, the shared one.
        let (c, z) = region(0, all);
        gpu.queue.UpdateTileMappings(
            &r,
            1,
            Some(&c),
            Some(&z),
            &heap,
            1,
            Some(&D3D12_TILE_RANGE_FLAG_REUSE_SINGLE_TILE),
            Some(&0),
            Some(&all),
            D3D12_TILE_MAPPING_FLAG_NONE,
        );
        // The tiles with words to heap tiles 1.. .
        let n = tiles.len() as u32;
        if n > 0 {
            let (coords, sizes): (Vec<_>, Vec<_>) = tiles.iter().map(|&t| region(t as u32, 1)).unzip();
            let flags = vec![D3D12_TILE_RANGE_FLAG_NONE; n as usize];
            let offsets: Vec<u32> = (1..=n).collect();
            let counts = vec![1u32; n as usize];
            gpu.queue.UpdateTileMappings(
                &r,
                n,
                Some(coords.as_ptr()),
                Some(sizes.as_ptr()),
                &heap,
                n,
                Some(flags.as_ptr()),
                Some(offsets.as_ptr()),
                Some(counts.as_ptr()),
                D3D12_TILE_MAPPING_FLAG_NONE,
            );
        }
    }
    // The upload: the shared tile, then the tiles with words.
    let mut bytes = vec![0u8; (tiles.len() + 1) * TILE as usize];
    pattern(&mut bytes);
    for (&o, &v) in words {
        let i = 1 + tiles.binary_search(&(u64::from(o) / TILE)).unwrap_or(0);
        let at = i * TILE as usize + (u64::from(o) % TILE) as usize;
        bytes[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    let up = gpu.upload(&bytes)?;
    unsafe {
        gpu.list.CopyBufferRegion(&r, free * TILE, &up, 0, TILE);
        for (i, &t) in tiles.iter().enumerate() {
            gpu.list.CopyBufferRegion(&r, t * TILE, &up, (i as u64 + 1) * TILE, TILE);
        }
    }
    // The heap must outlive the buffer: kept with the uploads' lifetime is not enough.
    std::mem::forget(heap);
    Ok(r)
}

fn view_format(f: DXGI_FORMAT) -> DXGI_FORMAT {
    match f {
        DXGI_FORMAT_R32G32B32A32_TYPELESS => DXGI_FORMAT_R32G32B32A32_FLOAT,
        DXGI_FORMAT_R32G32B32_TYPELESS => DXGI_FORMAT_R32G32B32_FLOAT,
        DXGI_FORMAT_R16G16B16A16_TYPELESS => DXGI_FORMAT_R16G16B16A16_FLOAT,
        DXGI_FORMAT_R32G32_TYPELESS => DXGI_FORMAT_R32G32_FLOAT,
        DXGI_FORMAT_R32G8X24_TYPELESS | DXGI_FORMAT_D32_FLOAT_S8X24_UINT => DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS,
        DXGI_FORMAT_R10G10B10A2_TYPELESS => DXGI_FORMAT_R10G10B10A2_UNORM,
        DXGI_FORMAT_R8G8B8A8_TYPELESS => DXGI_FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_R16G16_TYPELESS => DXGI_FORMAT_R16G16_FLOAT,
        DXGI_FORMAT_R32_TYPELESS | DXGI_FORMAT_D32_FLOAT => DXGI_FORMAT_R32_FLOAT,
        DXGI_FORMAT_R24G8_TYPELESS | DXGI_FORMAT_D24_UNORM_S8_UINT => DXGI_FORMAT_R24_UNORM_X8_TYPELESS,
        DXGI_FORMAT_R8G8_TYPELESS => DXGI_FORMAT_R8G8_UNORM,
        DXGI_FORMAT_R16_TYPELESS | DXGI_FORMAT_D16_UNORM => DXGI_FORMAT_R16_UNORM,
        DXGI_FORMAT_R8_TYPELESS => DXGI_FORMAT_R8_UNORM,
        DXGI_FORMAT_BC1_TYPELESS => DXGI_FORMAT_BC1_UNORM,
        DXGI_FORMAT_BC2_TYPELESS => DXGI_FORMAT_BC2_UNORM,
        DXGI_FORMAT_BC3_TYPELESS => DXGI_FORMAT_BC3_UNORM,
        DXGI_FORMAT_BC4_TYPELESS => DXGI_FORMAT_BC4_UNORM,
        DXGI_FORMAT_BC5_TYPELESS => DXGI_FORMAT_BC5_UNORM,
        DXGI_FORMAT_B8G8R8A8_TYPELESS => DXGI_FORMAT_B8G8R8A8_UNORM,
        DXGI_FORMAT_B8G8R8X8_TYPELESS => DXGI_FORMAT_B8G8R8X8_UNORM,
        DXGI_FORMAT_BC6H_TYPELESS => DXGI_FORMAT_BC6H_UF16,
        DXGI_FORMAT_BC7_TYPELESS => DXGI_FORMAT_BC7_UNORM,
        f => f,
    }
}

fn is_depth(f: DXGI_FORMAT) -> bool {
    matches!(
        f,
        DXGI_FORMAT_R32G8X24_TYPELESS
            | DXGI_FORMAT_D32_FLOAT_S8X24_UINT
            | DXGI_FORMAT_R24G8_TYPELESS
            | DXGI_FORMAT_D24_UNORM_S8_UINT
            | DXGI_FORMAT_D32_FLOAT
            | DXGI_FORMAT_D16_UNORM
    )
}

/// A texture as the game's slot held it, filled with bytes that read as finite numbers in any format.
fn texture(gpu: &mut Gpu, desc: &D3D12_RESOURCE_DESC, seed: &mut u64) -> Result<ID3D12Resource> {
    let mut desc = *desc;
    desc.SampleDesc = DXGI_SAMPLE_DESC { Count: 1, Quality: 0 };
    let depth = is_depth(desc.Format) || (desc.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL.0) != 0;
    let mut r: Option<ID3D12Resource> = None;
    unsafe {
        gpu.device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            D3D12_HEAP_FLAG_NONE,
            &desc,
            if depth { D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE } else { D3D12_RESOURCE_STATE_COPY_DEST },
            None,
            &mut r,
        )?;
    }
    let r = r.ok_or_else(|| anyhow!("no texture"))?;
    if depth {
        return Ok(r);
    }
    let subs = u32::from(desc.MipLevels.max(1))
        * if desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D { 1 } else { u32::from(desc.DepthOrArraySize.max(1)) };
    let mut layouts = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); subs as usize];
    let mut total = 0u64;
    unsafe {
        gpu.device.GetCopyableFootprints(&desc, 0, subs, 0, Some(layouts.as_mut_ptr()), None, None, Some(&mut total));
    }
    let mut bytes = vec![0u8; total as usize];
    for chunk in bytes.chunks_mut(8) {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        for (b, s) in chunk.iter_mut().zip(seed.to_le_bytes()) {
            *b = s & 0x3f;
        }
    }
    let up = gpu.upload(&bytes)?;
    unsafe {
        for (i, l) in layouts.iter().enumerate() {
            gpu.list.CopyTextureRegion(&copy_location(&r, Some(i as u32), None), 0, 0, 0, &copy_location(&up, None, Some(*l)), None);
        }
        gpu.list.ResourceBarrier(&[transition(&r, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE)]);
    }
    Ok(r)
}

fn bytecode(code: &[u8]) -> D3D12_SHADER_BYTECODE {
    D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() }
}

#[allow(clippy::too_many_arguments)]
fn pipeline(
    gpu: &Gpu,
    root: &ID3D12RootSignature,
    vs: &[u8],
    ps: &[u8],
    targets: &[DXGI_FORMAT],
    blend: D3D12_BLEND_DESC,
    cover: bool,
) -> Result<ID3D12PipelineState> {
    let face = |pass, func| D3D12_DEPTH_STENCILOP_DESC {
        StencilFailOp: D3D12_STENCIL_OP_KEEP,
        StencilDepthFailOp: D3D12_STENCIL_OP_KEEP,
        StencilPassOp: pass,
        StencilFunc: func,
    };
    let (pass, func, write) = if cover {
        (D3D12_STENCIL_OP_REPLACE, D3D12_COMPARISON_FUNC_ALWAYS, 0xff)
    } else {
        (D3D12_STENCIL_OP_KEEP, D3D12_COMPARISON_FUNC_EQUAL, 0)
    };
    let mut rtv = [DXGI_FORMAT_UNKNOWN; 8];
    rtv[..targets.len()].copy_from_slice(targets);
    let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root.clone())),
        VS: bytecode(vs),
        PS: bytecode(ps),
        BlendState: blend,
        SampleMask: u32::MAX,
        RasterizerState: D3D12_RASTERIZER_DESC {
            FillMode: D3D12_FILL_MODE_SOLID,
            CullMode: D3D12_CULL_MODE_NONE,
            DepthClipEnable: true.into(),
            ..Default::default()
        },
        DepthStencilState: D3D12_DEPTH_STENCIL_DESC {
            DepthEnable: false.into(),
            DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ZERO,
            DepthFunc: D3D12_COMPARISON_FUNC_ALWAYS,
            StencilEnable: true.into(),
            StencilReadMask: 0xff,
            StencilWriteMask: write,
            FrontFace: face(pass, func),
            BackFace: face(pass, func),
        },
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        NumRenderTargets: targets.len() as u32,
        RTVFormats: rtv,
        DSVFormat: DXGI_FORMAT_D24_UNORM_S8_UINT,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    };
    let made = unsafe { gpu.device.CreateGraphicsPipelineState(&desc) };
    unsafe { ManuallyDrop::drop(&mut desc.pRootSignature) };
    Ok(made?)
}

fn plain_blend() -> D3D12_BLEND_DESC {
    let mut b = D3D12_BLEND_DESC::default();
    for r in &mut b.RenderTarget {
        *r = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: false.into(),
            LogicOpEnable: false.into(),
            SrcBlend: D3D12_BLEND_ONE,
            DestBlend: D3D12_BLEND_ZERO,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE,
            DestBlendAlpha: D3D12_BLEND_ZERO,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            LogicOp: D3D12_LOGIC_OP_NOOP,
            RenderTargetWriteMask: 0xf,
        };
    }
    b
}

/// How a target's pixels differ from the first version's: bits only in the sign of a zero, a NaN on one
/// side, or numbers apart (the largest gap, in the format's units: 1 for an 8-bit unorm step).
#[derive(Default)]
struct Differ {
    pixels: usize,
    zero_sign: usize,
    nan: usize,
    apart: usize,
    largest: f64,
}

fn half(h: u16) -> f64 {
    let (sign, exp, frac) = (h >> 15, (h >> 10) & 0x1f, h & 0x3ff);
    let v = match exp {
        0 => f64::from(frac) * 2f64.powi(-24),
        0x1f => {
            if frac == 0 {
                f64::INFINITY
            } else {
                f64::NAN
            }
        }
        e => (1.0 + f64::from(frac) / 1024.0) * 2f64.powi(i32::from(e) - 15),
    };
    if sign == 1 { -v } else { v }
}

/// A pixel's components as numbers, and whether the format is floating point.
fn components(format: DXGI_FORMAT, px: &[u8]) -> (Vec<f64>, bool) {
    match format {
        DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R16G16_FLOAT | DXGI_FORMAT_R16_FLOAT => {
            (px.chunks_exact(2).map(|c| half(u16::from_le_bytes([c[0], c[1]]))).collect(), true)
        }
        DXGI_FORMAT_R32G32B32A32_FLOAT | DXGI_FORMAT_R32G32_FLOAT | DXGI_FORMAT_R32_FLOAT | DXGI_FORMAT_R11G11B10_FLOAT => {
            (px.chunks_exact(4).map(|c| f64::from(f32::from_le_bytes([c[0], c[1], c[2], c[3]]))).collect(), true)
        }
        DXGI_FORMAT_R10G10B10A2_UNORM => {
            let v = u32::from_le_bytes([px[0], px[1], px[2], px[3]]);
            (vec![f64::from(v & 1023) / 4.0, f64::from((v >> 10) & 1023) / 4.0, f64::from((v >> 20) & 1023) / 4.0, f64::from(v >> 30) * 85.0], false)
        }
        _ => (px.iter().map(|&b| f64::from(b)).collect(), false),
    }
}

fn differ(format: DXGI_FORMAT, out: &[u8], first: &[u8], bpp: usize) -> Differ {
    let mut d = Differ::default();
    for (a, b) in out.chunks(bpp).zip(first.chunks(bpp)) {
        if a == b {
            continue;
        }
        d.pixels += 1;
        let ((x, float), (y, _)) = (components(format, a), components(format, b));
        let (mut zero_sign, mut nan, mut gap) = (false, false, 0f64);
        for (p, q) in x.iter().zip(&y) {
            if p.to_bits() == q.to_bits() {
                continue;
            }
            if p.is_nan() || q.is_nan() {
                nan = true;
            } else if *p == 0.0 && *q == 0.0 {
                zero_sign = true;
            } else if float {
                gap = gap.max(((p - q) / q.abs().max(p.abs()).max(1e-30)).abs());
            } else {
                gap = gap.max((p - q).abs());
            }
        }
        if nan {
            d.nan += 1;
        } else if gap > 0.0 {
            d.apart += 1;
            d.largest = d.largest.max(gap);
        } else if zero_sign {
            d.zero_sign += 1;
        }
    }
    d
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    if v.is_empty() { 0.0 } else { v[v.len() / 2] }
}

fn main() -> Result<()> {
    let a = args()?;
    let meta = read_meta(&a.folder.join(format!("{}.meta.txt", a.hash)))?;
    let loads = std::fs::read(a.folder.join(format!("{}.loads.bin", a.hash)))?;
    let pixels = std::fs::read(a.folder.join(format!("{}.pixels.bin", a.hash)))?;
    let stride = a.stride as usize;

    // The memory the program read: by view (t252, t253, a raw view's slot), byte offset to value.
    let mut views: BTreeMap<(u32, u32), BTreeMap<u32, u32>> = BTreeMap::new();
    for r in loads.chunks_exact(16) {
        let w = |i: usize| u32::from_le_bytes(r[i * 4..i * 4 + 4].try_into().unwrap());
        let (kind, slot, offset, value) = (w(0), w(1), w(2), w(3));
        if matches!(kind, 10 | 252 | 253) {
            views.entry((kind, slot)).or_default().insert(offset & !3, value);
        }
    }
    views.entry((252, 0)).or_default();
    views.entry((253, 0)).or_default();

    // The pixels by 2x2 quad, in the order the screen had them. A quad's pixels that the draw did not
    // shade still run (for derivatives), as they did in the game; they read a zero record.
    let records = pixels.len() / stride;
    let word = |rec: &[u8], i: usize| u32::from_le_bytes(rec[i * 4..i * 4 + 4].try_into().unwrap());
    let mut by_quad: BTreeMap<(u32, u32), [Option<usize>; 4]> = BTreeMap::new();
    for (i, rec) in pixels.chunks_exact(stride).enumerate() {
        let (x, y) = (word(rec, 0), word(rec, 1));
        by_quad.entry((y >> 1, x >> 1)).or_default()[((y & 1) * 2 + (x & 1)) as usize] = Some(i);
    }
    let quads: Vec<[Option<usize>; 4]> = by_quad.into_values().collect();
    if quads.is_empty() {
        bail!("no pixels: no usable capture");
    }
    let full = quads.iter().filter(|q| q.iter().all(Option::is_some)).count();

    // The area: a row of every quad once (the program reads quad x / 2's records), the rows repeating it.
    // The table of records: four a quad, a record's first dword saying the pixel is shaded.
    let quads = &quads[..quads.len().min(8192)];
    let w = (quads.len() * 2) as u32;
    let h = ((u64::from(a.area.0) * u64::from(a.area.1) / u64::from(w)) as u32 & !1).clamp(2, 16384);
    let laid = quads.len() * (h / 2) as usize;
    let mut screen = vec![0u8; (quads.len() * 4 + 4) * stride];
    let mut per_row = 0usize;
    for (i, q) in quads.iter().enumerate() {
        for (k, rec) in q.iter().enumerate() {
            let Some(r) = rec else { continue };
            let at = (i * 4 + k) * stride;
            screen[at..at + stride].copy_from_slice(&pixels[r * stride..(r + 1) * stride]);
            screen[at..at + 4].copy_from_slice(&1u32.to_le_bytes());
            per_row += 1;
        }
    }
    let shaded = per_row * (h / 2) as usize;
    println!(
        "{}: {records} pixels in {} quads ({full} whole), {:.1} times over {w}x{h}: {shaded} pixels a draw; {} words read in {} views, {} textures, {} samplers",
        a.hash,
        quads.len(),
        laid as f64 / quads.len() as f64,
        views.values().map(BTreeMap::len).sum::<usize>(),
        views.len(),
        meta.textures.len(),
        meta.samplers.len()
    );

    let mut gpu = Gpu::new(a.debug)?;
    let dev = gpu.device.clone();

    // The heaps, as large as the game's: the program indexes them by the game's slots.
    let view_count = meta.null_slot + 1;
    let view_heap: ID3D12DescriptorHeap = unsafe {
        dev.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: view_count,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        })?
    };
    let sampler_heap: ID3D12DescriptorHeap = unsafe {
        dev.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER,
            NumDescriptors: 2048,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        })?
    };
    let view_step = unsafe { dev.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) } as usize;
    let sampler_step = unsafe { dev.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER) } as usize;
    let view_cpu = unsafe { view_heap.GetCPUDescriptorHandleForHeapStart() }.ptr;
    let sampler_cpu = unsafe { sampler_heap.GetCPUDescriptorHandleForHeapStart() }.ptr;
    let at_view = |slot: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: view_cpu + slot as usize * view_step };
    let at_sampler = |slot: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: sampler_cpu + slot as usize * sampler_step };
    let raw_view = |r: Option<&ID3D12Resource>, bytes: u64, slot: u32| unsafe {
        dev.CreateShaderResourceView(
            r,
            Some(&D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        FirstElement: 0,
                        NumElements: (bytes / 4).max(1) as u32,
                        StructureByteStride: 0,
                        Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                    },
                },
            }),
            at_view(slot),
        )
    };
    {
        const BLOCK: u32 = 65536;
        let block: ID3D12DescriptorHeap = unsafe {
            dev.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: BLOCK,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
                NodeMask: 0,
            })?
        };
        let start = unsafe { block.GetCPUDescriptorHandleForHeapStart() }.ptr;
        let null = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, PlaneSlice: 0, ResourceMinLODClamp: 0.0 },
            },
        };
        for i in 0..BLOCK as usize {
            unsafe {
                dev.CreateShaderResourceView(None, Some(&null), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start + i * view_step })
            };
        }
        let mut at = 0;
        while at < view_count {
            let n = (view_count - at).min(BLOCK);
            unsafe {
                dev.CopyDescriptorsSimple(
                    n,
                    at_view(at),
                    D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start },
                    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                )
            };
            at += n;
        }
    }
    raw_view(None, 4, meta.null_slot);
    let point = D3D12_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_POINT,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        MaxAnisotropy: 1,
        ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
        MaxLOD: f32::MAX,
        ..Default::default()
    };
    for s in 0..2048 {
        unsafe { dev.CreateSampler(&point, at_sampler(s)) };
    }
    let mut unknown_samplers = 0;
    for (slot, desc) in &meta.samplers {
        match desc {
            Some(d) => unsafe { dev.CreateSampler(d, at_sampler(*slot)) },
            None => unknown_samplers += 1,
        }
    }

    // The memory: the table views as root views, the raw views at their slots.
    //
    // The program clamps a t252 offset below 2 GiB and a t253 offset to the null slot's, and a root view
    // has no bounds: both tables span all of that. A t252 word the capture did not see reads
    // CONSTANTS_IN_HEAP at offset 0: as a view, the heap view (bounded by its descriptor); as a texture
    // slot ((word << 5) >> 5), slot 0, a null texture.
    let mut kept: Vec<ID3D12Resource> = Vec::new();
    let mut tables = [None, None];
    for ((kind, slot), words) in &views {
        let r = match kind {
            252 => memory(&mut gpu, words, 1 << 31, 1 << 31)?,
            253 => memory(&mut gpu, words, (u64::from(meta.null_slot) + 1) * 4, 0)?,
            _ => memory(&mut gpu, words, 0, 0)?,
        };
        let size = unsafe { r.GetDesc() }.Width;
        match kind {
            252 => tables[0] = Some(r.clone()),
            253 => tables[1] = Some(r.clone()),
            _ => raw_view(Some(&r), size, *slot),
        }
        kept.push(r);
    }
    let [Some(t252), Some(t253)] = tables else { bail!("no table views") };

    // The textures, at their slots.
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut null_textures = 0;
    for t in &meta.textures {
        let Some(desc) = t.desc.as_ref().filter(|d| d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D) else {
            null_textures += 1;
            continue;
        };
        let r = texture(&mut gpu, desc, &mut seed).with_context(|| format!("texture at slot {}", t.slot))?;
        let array = t.kind == 23;
        let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: view_format(desc.Format),
            ViewDimension: if array { D3D12_SRV_DIMENSION_TEXTURE2DARRAY } else { D3D12_SRV_DIMENSION_TEXTURE2D },
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: if array {
                D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2DArray: D3D12_TEX2D_ARRAY_SRV {
                        MostDetailedMip: 0,
                        MipLevels: u32::MAX,
                        FirstArraySlice: 0,
                        ArraySize: u32::from(desc.DepthOrArraySize.max(1)),
                        PlaneSlice: 0,
                        ResourceMinLODClamp: 0.0,
                    },
                }
            } else {
                D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: u32::MAX, PlaneSlice: 0, ResourceMinLODClamp: 0.0 },
                }
            },
        };
        unsafe { dev.CreateShaderResourceView(&r, Some(&view), at_view(t.slot)) };
        kept.push(r);
    }

    // The pixels' inputs, a root view too: it spans 2 GiB, so that a version laid out for another table
    // reads zero past this one instead of stopping the card.
    let screen_words: BTreeMap<u32, u32> = screen
        .chunks_exact(4)
        .enumerate()
        .filter_map(|(i, c)| {
            let v = u32::from_le_bytes(c.try_into().unwrap());
            (v != 0).then_some((i as u32 * 4, v))
        })
        .collect();
    let screen_buffer = memory(&mut gpu, &screen_words, 1 << 31, 0)?;

    // The targets and the stencil that keeps the pixels shaded.
    let rtv_heap: ID3D12DescriptorHeap = unsafe {
        dev.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
            NumDescriptors: 8,
            ..Default::default()
        })?
    };
    let dsv_heap: ID3D12DescriptorHeap = unsafe {
        dev.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_DSV,
            NumDescriptors: 1,
            ..Default::default()
        })?
    };
    let rtv_step = unsafe { dev.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV) } as usize;
    let rtv0 = unsafe { rtv_heap.GetCPUDescriptorHandleForHeapStart() };
    let dsv = unsafe { dsv_heap.GetCPUDescriptorHandleForHeapStart() };
    let mut targets = Vec::new();
    for (i, f) in meta.targets.iter().enumerate() {
        let mut r: Option<ID3D12Resource> = None;
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Alignment: 0,
            Width: u64::from(w),
            Height: h,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: *f,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        };
        unsafe {
            dev.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
                None,
                &mut r,
            )?;
        }
        let r = r.ok_or_else(|| anyhow!("no target"))?;
        let rtv = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: rtv0.ptr + i * rtv_step };
        unsafe {
            dev.CreateRenderTargetView(&r, None, rtv);
            // A target's first use is a clear (its compression state is undefined before).
            gpu.list.ClearRenderTargetView(rtv, &[0.0f32; 4], None);
        }
        targets.push((r, desc));
    }
    let _stencil = {
        let mut r: Option<ID3D12Resource> = None;
        unsafe {
            dev.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Alignment: 0,
                    Width: u64::from(w),
                    Height: h,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: DXGI_FORMAT_D24_UNORM_S8_UINT,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
                },
                D3D12_RESOURCE_STATE_DEPTH_WRITE,
                None,
                &mut r,
            )?;
            let r = r.ok_or_else(|| anyhow!("no stencil"))?;
            dev.CreateDepthStencilView(&r, None, dsv);
            r
        }
    };

    // The programs.
    let read = |p: &Path| std::fs::read(p).with_context(|| p.display().to_string());
    let vs = read(&a.vs)?;
    let cover = read(&a.cover)?;
    let codes: Vec<Vec<u8>> = a.versions.iter().map(|(_, p)| read(p)).collect::<Result<_>>()?;
    let root: ID3D12RootSignature = unsafe { dev.CreateRootSignature(0, &codes[0])? };
    messages(&dev);
    // The stencil pass has a root signature of its own (cover.ps.hlsl's): the pixels' view and their layout.
    let cover_root: ID3D12RootSignature = unsafe { dev.CreateRootSignature(0, &cover)? };
    let cover_pso = pipeline(&gpu, &cover_root, &vs, &cover, &[], plain_blend(), true)?;
    let mut psos = Vec::new();
    for ((name, _), code) in a.versions.iter().zip(&codes) {
        psos.push(pipeline(&gpu, &root, &vs, code, &meta.targets, meta.blend, false).with_context(|| format!("version {name}"))?);
    }
    gpu.run()?;
    println!(
        "{} versions ready; {} textures null, {} samplers not known (drawn with a point sampler)",
        psos.len(),
        null_textures,
        unknown_samplers
    );

    let user: Vec<u32> = meta.user.iter().copied().take(a.user as usize).collect();
    let bench_cb = [w, a.stride, h, quads.len() as u32];
    let viewport = D3D12_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: w as f32, Height: h as f32, MinDepth: 0.0, MaxDepth: 1.0 };
    let scissor = RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 };
    let bind = |gpu: &Gpu| unsafe {
        let l = &gpu.list;
        // The heaps before a root signature that indexes them.
        l.SetDescriptorHeaps(&[Some(view_heap.clone()), Some(sampler_heap.clone())]);
        l.SetGraphicsRootSignature(&root);
        l.SetGraphicsRoot32BitConstants(0, user.len() as u32, user.as_ptr().cast(), 0);
        l.SetGraphicsRootShaderResourceView(1, t252.GetGPUVirtualAddress());
        l.SetGraphicsRootShaderResourceView(2, t253.GetGPUVirtualAddress());
        l.SetGraphicsRootShaderResourceView(3, screen_buffer.GetGPUVirtualAddress());
        l.SetGraphicsRoot32BitConstants(4, 4, bench_cb.as_ptr().cast(), 0);
        l.OMSetRenderTargets(meta.targets.len() as u32, Some(&rtv0), true, Some(&dsv));
        l.OMSetStencilRef(1);
        l.RSSetViewports(&[viewport]);
        l.RSSetScissorRects(&[scissor]);
        l.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    };

    // The stencil: 1 where the draw shaded.
    unsafe {
        gpu.list.ClearDepthStencilView(dsv, D3D12_CLEAR_FLAG_STENCIL | D3D12_CLEAR_FLAG_DEPTH, 1.0, 0, None);
    }
    unsafe {
        let l = &gpu.list;
        l.SetGraphicsRootSignature(&cover_root);
        l.SetGraphicsRootShaderResourceView(0, screen_buffer.GetGPUVirtualAddress());
        l.SetGraphicsRoot32BitConstants(1, 4, bench_cb.as_ptr().cast(), 0);
        l.OMSetRenderTargets(0, None, false, Some(&dsv));
        l.OMSetStencilRef(1);
        l.RSSetViewports(&[viewport]);
        l.RSSetScissorRects(&[scissor]);
        l.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    }
    unsafe {
        gpu.list.SetPipelineState(&cover_pso);
        gpu.list.DrawInstanced(3, 1, 0, 0);
    }
    gpu.run().context("the stencil pass")?;

    // Timestamps: two a block.
    let blocks = a.rounds * psos.len() + 1;
    let mut query: Option<ID3D12QueryHeap> = None;
    unsafe {
        dev.CreateQueryHeap(
            &D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: blocks as u32 * 2, NodeMask: 0 },
            &mut query,
        )?;
    }
    let query = query.ok_or_else(|| anyhow!("no query heap"))?;
    let stamps = gpu.buffer(blocks as u64 * 16, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST)?;
    let ticks = unsafe { gpu.queue.GetTimestampFrequency()? } as f64;
    let block = |gpu: &Gpu, pso: &ID3D12PipelineState, draws: u32, at: u32| unsafe {
        gpu.list.EndQuery(&query, D3D12_QUERY_TYPE_TIMESTAMP, at * 2);
        gpu.list.SetPipelineState(pso);
        for _ in 0..draws {
            gpu.list.DrawInstanced(3, 1, 0, 0);
        }
        gpu.list.EndQuery(&query, D3D12_QUERY_TYPE_TIMESTAMP, at * 2 + 1);
    };
    let read_ms = |gpu: &Gpu, at: usize| -> Result<f64> {
        unsafe {
            let mut p = std::ptr::null_mut();
            stamps.Map(0, None, Some(&mut p))?;
            let t = std::slice::from_raw_parts(p.cast::<u64>(), blocks * 2);
            let ms = t[at * 2 + 1].saturating_sub(t[at * 2]) as f64 * 1000.0 / ticks;
            stamps.Unmap(0, None);
            let _ = gpu;
            Ok(ms)
        }
    };
    let resolve = |gpu: &Gpu, first: u32, count: u32| unsafe {
        gpu.list.ResolveQueryData(&query, D3D12_QUERY_TYPE_TIMESTAMP, first * 2, count * 2, &stamps, u64::from(first) * 16);
    };

    // Warm the card, and size the blocks from the first version's draw; no submission runs long.
    let last = (blocks - 1) as u32;
    let mut slowest = 0f64;
    for (v, pso) in psos.iter().enumerate() {
        bind(&gpu);
        block(&gpu, pso, 1, last);
        resolve(&gpu, last, 1);
        gpu.run().with_context(|| format!("a first draw of version {}", a.versions[v].0))?;
        slowest = slowest.max(read_ms(&gpu, last as usize)?);
    }
    // The card's clocks settle under load: about 0.4 s of the first version, 25 ms a submission.
    let warm = ((25.0 / slowest.max(1e-4)).round() as u32).clamp(1, 200);
    let (mut warmed, mut one) = (0.0, slowest);
    for _ in 0..200 {
        bind(&gpu);
        block(&gpu, &psos[0], warm, last);
        resolve(&gpu, last, 1);
        gpu.run()?;
        let t = read_ms(&gpu, last as usize)?;
        warmed += t;
        one = t / f64::from(warm);
        if warmed >= 400.0 {
            break;
        }
    }
    let one = one.max(1e-4);
    let draws = ((a.block_ms / one).round() as u32).clamp(1, 20000);
    println!("{:.4} ms a draw of the first version; {draws} draws a block, {} rounds", one, a.rounds);

    // The rounds: every version once a round, in an order that turns.
    let n = psos.len();
    let mut times: Vec<Vec<f64>> = vec![Vec::new(); n];
    for r in 0..a.rounds {
        bind(&gpu);
        for i in 0..n {
            let v = (r + i) % n;
            block(&gpu, &psos[v], draws, (r * n + v) as u32);
        }
        resolve(&gpu, (r * n) as u32, n as u32);
        gpu.run()?;
        for (v, t) in times.iter_mut().enumerate() {
            t.push(read_ms(&gpu, r * n + v)? / f64::from(draws));
        }
    }

    // What each version draws, against the first.
    let mut drawn: Vec<Vec<Vec<u8>>> = Vec::new();
    for pso in &psos {
        let mut outs = Vec::new();
        for (i, (_, desc)) in targets.iter().enumerate() {
            unsafe {
                gpu.list.ClearRenderTargetView(D3D12_CPU_DESCRIPTOR_HANDLE { ptr: rtv0.ptr + i * rtv_step }, &[0.0f32; 4], None);
            }
            let _ = desc;
        }
        bind(&gpu);
        unsafe {
            gpu.list.SetPipelineState(pso);
            gpu.list.DrawInstanced(3, 1, 0, 0);
        }
        let mut backs = Vec::new();
        for (r, desc) in &targets {
            let mut layout = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let (mut rows, mut row, mut total) = (0u32, 0u64, 0u64);
            unsafe {
                dev.GetCopyableFootprints(desc, 0, 1, 0, Some(&mut layout), Some(&mut rows), Some(&mut row), Some(&mut total));
            }
            let back = gpu.buffer(total, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST)?;
            unsafe {
                gpu.list.ResourceBarrier(&[transition(r, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                gpu.list.CopyTextureRegion(&copy_location(&back, None, Some(layout)), 0, 0, 0, &copy_location(r, Some(0), None), None);
                gpu.list.ResourceBarrier(&[transition(r, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_RENDER_TARGET)]);
            }
            backs.push((back, layout, rows, row));
        }
        gpu.run()?;
        for (back, layout, rows, row) in backs {
            let mut bytes = Vec::with_capacity((rows as u64 * row) as usize);
            unsafe {
                let mut p = std::ptr::null_mut();
                back.Map(0, None, Some(&mut p))?;
                for y in 0..rows as usize {
                    let line = std::slice::from_raw_parts(p.cast::<u8>().add(y * layout.Footprint.RowPitch as usize), row as usize);
                    bytes.extend_from_slice(line);
                }
                back.Unmap(0, None);
            }
            outs.push(bytes);
        }
        drawn.push(outs);
    }

    let base = median(&mut times[0].clone());
    println!("{:<14} {:>12} {:>14} {:>10}   output against {}", "version", "ms a draw", "against first", "iqr", a.versions[0].0);
    for (v, (name, _)) in a.versions.iter().enumerate() {
        let mut t = times[v].clone();
        let m = median(&mut t);
        // The middle half of the rounds: what one round to the next varies, without the odd one out.
        let spread = (t[t.len() * 3 / 4] - t[t.len() / 4]) / m * 100.0;
        let against = if v == 0 { "-".to_owned() } else { format!("{:+.1} %", (m - base) / base * 100.0) };
        let mut differs = Vec::new();
        for (i, (out, first)) in drawn[v].iter().zip(&drawn[0]).enumerate() {
            let bpp = (out.len() / (w as usize * h as usize)).max(1);
            let d = differ(meta.targets[i], out, first, bpp);
            if d.pixels > 0 {
                let mut how = Vec::new();
                if d.zero_sign > 0 {
                    how.push(format!("{} a zero's sign", d.zero_sign));
                }
                if d.nan > 0 {
                    how.push(format!("{} NaN", d.nan));
                }
                if d.apart > 0 {
                    let unit = if components(meta.targets[i], &out[..bpp]).1 { "relative" } else { "steps" };
                    how.push(format!("{} apart (at most {:.3e} {unit})", d.apart, d.largest));
                }
                differs.push(format!("target {i}: {} pixels: {}", d.pixels, how.join(", ")));
            }
        }
        let differ = differs;
        let output = if v == 0 {
            "-".to_owned()
        } else if differ.is_empty() {
            "the same".to_owned()
        } else {
            differ.join(", ")
        };
        println!("{name:<14} {m:>12.5} {against:>14} {spread:>9.1}%   {output}");
    }
    drop(kept);
    unsafe {
        let _ = CloseHandle(gpu.event);
    }
    Ok(())
}
