//! jason-larp: the title's `clzero` loops done with plain stores.
//!
//! The title zeroes memory with `clzero`, an instruction of the console's
//! processor that Intel's lack. There each one raises an illegal-instruction
//! exception that [`crate::console_insn`] does the work of: a whole loop of
//! one form per exception, every 64-byte line of the other form an exception
//! of its own, and on a thread that has not asked lately a `VirtualQuery` of
//! the memory first, which takes milliseconds in the title's large heaps. The
//! render thread clears its frame state this way all through a frame.
//!
//! Before any title code runs, each loop's `clzero` and the instruction after
//! it become a call to a thunk of ours that zeroes the same line with plain
//! stores and then runs that instruction: registers, flags and memory end as
//! the console leaves them, and nothing is raised. Two forms, matched by
//! their bytes up to the loop's branch back to its start:
//!
//! ```text
//! 1: clzero          0F 01 FC        call thunk   E8 rel32
//!    add rax, 0x40   48 83 C0 40     nop          66 90
//!    cmp rax, R      REX 39 ModRM
//!    jb 1b           72 F4
//!
//! 1: mov rax, P      REX 89 ModRM
//!    add P, 0x40     REX 83 ModRM 40
//!    clzero          0F 01 FC        call thunk   E8 rel32
//!    cmp P, R        REX 39 ModRM    nop          90
//!    jb 1b           72 F1
//! ```
//!
//! A thunk is `push r11; mov r11, rax; and r11, -64`, eight `mov qword
//! [r11 + 8k], 0`, `pop r11`, the instruction it replaced, `ret`: the line is
//! the one `clzero` clears (the address in RAX rounded down), and the
//! replaced `add` or `cmp` sets the flags last, as it did. Nothing in the
//! title branches into the bytes rewritten (checked against every branch in
//! the build). Plain stores are as ordered as any; the title fences after
//! its loops. Not done on a host that has `clzero` (CPUID 8000_0008h EBX
//! bit 0), nor with `LARP_ZERO_LOOPS=0`; a loop of another form stays with
//! the exception handler.

/// `clzero`.
const CLZERO: [u8; 3] = [0x0F, 0x01, 0xFC];
/// The bytes each thunk takes in our block (79 used).
const THUNK_SIZE: usize = 96;

/// A loop's `clzero`: its offset in the code, how many bytes from it the
/// call replaces, and the instruction after it that the thunk runs.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Site {
    at: usize,
    replaced: usize,
    after: Vec<u8>,
}

/// The register a REX prefix and a ModRM field name (`high`: the REX bit
/// that extends the field).
fn reg(rex: u8, field: u8, high: u8) -> u8 {
    (field & 7) | if rex & high != 0 { 8 } else { 0 }
}

/// The first form at `i`: `clzero; add rax, 0x40; cmp rax, R; jb` back.
fn standard(code: &[u8], i: usize) -> Option<Site> {
    let c = code.get(i..i + 12)?;
    let (rex, modrm) = (c[7], c[9]);
    let matched = c[..3] == CLZERO
        && c[3..7] == [0x48, 0x83, 0xC0, 0x40]
        && (rex == 0x48 || rex == 0x4C)
        && c[8] == 0x39
        && modrm & 0xC7 == 0xC0
        && reg(rex, modrm >> 3, 4) != 0
        && c[10..12] == [0x72, 0xF4];
    matched.then(|| Site { at: i, replaced: 7, after: c[3..7].to_vec() })
}

/// The second form, its `clzero` at `i`: `mov rax, P; add P, 0x40; clzero;
/// cmp P, R; jb` back to the `mov`.
fn rotated(code: &[u8], i: usize) -> Option<Site> {
    let c = code.get(i.checked_sub(7)?..i + 8)?;
    let (mov_rex, mov_rm) = (c[0], c[2]);
    let (add_rex, add_rm) = (c[3], c[5]);
    let (cmp_rex, cmp_rm) = (c[10], c[12]);
    let p = reg(mov_rex, mov_rm >> 3, 4);
    let matched = (mov_rex == 0x48 || mov_rex == 0x4C)
        && c[1] == 0x89
        && mov_rm & 0xC7 == 0xC0
        && p != 0
        && (add_rex == 0x48 || add_rex == 0x49)
        && c[4] == 0x83
        && add_rm & 0xF8 == 0xC0
        && reg(add_rex, add_rm, 1) == p
        && c[6] == 0x40
        && c[7..10] == CLZERO
        && cmp_rex & 0xFA == 0x48
        && c[11] == 0x39
        && cmp_rm & 0xC0 == 0xC0
        && reg(cmp_rex, cmp_rm, 1) == p
        && reg(cmp_rex, cmp_rm >> 3, 4) != p
        && c[13..15] == [0x72, 0xF1];
    matched.then(|| Site { at: i, replaced: 6, after: c[10..13].to_vec() })
}

/// The loops in `code`, by their `clzero`.
fn find(code: &[u8]) -> Vec<Site> {
    let mut sites = Vec::new();
    let mut i = 0;
    while i + CLZERO.len() <= code.len() {
        if code[i] == CLZERO[0] && code[i + 1..i + 3] == CLZERO[1..] {
            if let Some(site) = standard(code, i).or_else(|| rotated(code, i)) {
                sites.push(site);
            }
        }
        i += 1;
    }
    sites
}

/// A site's thunk: the line at RAX zeroed, then `after`, then `ret`.
fn thunk(after: &[u8]) -> Vec<u8> {
    // push r11; mov r11, rax; and r11, -64
    let mut t = vec![0x41, 0x53, 0x49, 0x89, 0xC3, 0x49, 0x83, 0xE3, 0xC0];
    // mov qword [r11], 0
    t.extend([0x49, 0xC7, 0x03, 0, 0, 0, 0]);
    for k in 1..8u8 {
        // mov qword [r11 + 8k], 0
        t.extend([0x49, 0xC7, 0x43, 8 * k, 0, 0, 0, 0]);
    }
    // pop r11
    t.extend([0x41, 0x5B]);
    t.extend_from_slice(after);
    t.push(0xC3);
    t
}

/// Whether the host processor has `clzero` itself.
#[cfg(windows)]
fn host_has_clzero() -> bool {
    use core::arch::x86_64::__cpuid;
    #[allow(unused_unsafe)]
    // SAFETY: CPUID exists on every x86-64 processor.
    let (max, ebx) = unsafe { (__cpuid(0x8000_0000).eax, __cpuid(0x8000_0008).ebx) };
    max >= 0x8000_0008 && ebx & 1 != 0
}

/// Turns the `clzero` loops of the image at `base` into calls to thunks of
/// ours ([`thunk`]). Returns how many were.
///
/// # Safety
/// `base` is the image `info` describes, mapped and not yet running.
#[cfg(windows)]
pub(crate) unsafe fn redirect(base: usize, info: &larp_pe::ImageInfo) -> anyhow::Result<usize> {
    use anyhow::bail;
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, VirtualProtect};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    const SCN_MEM_EXECUTE: u32 = 0x2000_0000;

    if std::env::var("LARP_ZERO_LOOPS").is_ok_and(|v| v.trim() == "0") || host_has_clzero() {
        return Ok(0);
    }
    let mut sites = Vec::new();
    for section in info.sections.iter().filter(|s| s.characteristics & SCN_MEM_EXECUTE != 0) {
        let start = base + section.rva as usize;
        // SAFETY: the section is part of the mapped image, and readable.
        let code = unsafe { std::slice::from_raw_parts(start as *const u8, section.virtual_size as usize) };
        sites.extend(find(code).into_iter().map(|site| (start + site.at, site)));
    }
    if sites.is_empty() {
        return Ok(0);
    }
    let len = (sites.len() * THUNK_SIZE).next_multiple_of(4096);
    let block = crate::tls::near_block(base, info.size_of_image as usize, len)? as usize;
    for (k, (_, site)) in sites.iter().enumerate() {
        let code = thunk(&site.after);
        // SAFETY: our block, writable, `THUNK_SIZE` bytes a thunk.
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), (block + k * THUNK_SIZE) as *mut u8, code.len()) };
    }
    let mut old = 0;
    // SAFETY: our block.
    unsafe {
        if VirtualProtect(block as _, len, PAGE_EXECUTE_READ, &mut old) == 0 {
            bail!("VirtualProtect(zeroing thunks) failed: {}", std::io::Error::last_os_error());
        }
        FlushInstructionCache(GetCurrentProcess(), block as _, len);
    }
    let (mut first, mut second) = (0, 0);
    for (k, (at, site)) in sites.iter().enumerate() {
        let Ok(rel) = i32::try_from((block + k * THUNK_SIZE) as i64 - (*at + 5) as i64) else {
            bail!("zeroing thunk out of reach of {at:#x}");
        };
        let mut bytes = vec![0xE8];
        bytes.extend(rel.to_le_bytes());
        bytes.extend(if site.replaced == 7 { &[0x66, 0x90][..] } else { &[0x90][..] });
        // SAFETY: the site's bytes in the image's code, made writable for
        // the copy; no title code runs yet.
        unsafe {
            if VirtualProtect(*at as _, bytes.len(), PAGE_EXECUTE_READWRITE, &mut old) == 0 {
                bail!("VirtualProtect(code) failed: {}", std::io::Error::last_os_error());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), *at as *mut u8, bytes.len());
            VirtualProtect(*at as _, bytes.len(), old, &mut old);
            FlushInstructionCache(GetCurrentProcess(), *at as _, bytes.len());
        }
        if site.replaced == 7 {
            first += 1;
        } else {
            second += 1;
        }
    }
    tracing::info!(
        loops = sites.len(),
        whole_line = first,
        rotated = second,
        "clzero loops: done with plain stores, no exception each (LARP_ZERO_LOOPS=0 leaves them to the handler)"
    );
    Ok(sites.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_both_forms_and_nothing_else() {
        // From the build: a standard loop (limit r10), a rotated one (P r10,
        // limit r11), and clzero's bytes inside a call's displacement.
        let mut code = vec![0x90; 4];
        code.extend([0x0F, 0x01, 0xFC, 0x48, 0x83, 0xC0, 0x40, 0x4C, 0x39, 0xD0, 0x72, 0xF4]);
        let rotated_at = code.len() + 7;
        code.extend([0x4C, 0x89, 0xD0, 0x49, 0x83, 0xC2, 0x40, 0x0F, 0x01, 0xFC, 0x4D, 0x39, 0xDA, 0x72, 0xF1]);
        code.extend([0x48, 0x89, 0xCF, 0xE8, 0x46, 0x0F, 0x01, 0xFC, 0x48, 0x83, 0xC7, 0x50]);
        let sites = find(&code);
        assert_eq!(
            sites,
            vec![
                Site { at: 4, replaced: 7, after: vec![0x48, 0x83, 0xC0, 0x40] },
                Site { at: rotated_at, replaced: 6, after: vec![0x4D, 0x39, 0xDA] },
            ]
        );
    }

    #[test]
    fn thunk_zeroes_the_line_then_runs_the_instruction() {
        let t = thunk(&[0x48, 0x83, 0xC0, 0x40]);
        assert!(t.len() <= THUNK_SIZE);
        assert_eq!(&t[t.len() - 5..], &[0x48, 0x83, 0xC0, 0x40, 0xC3]);
    }
}
