//! RustOS ABI 1 and explicit Linux static ELF64. Never switch to a half-built address space.
use super::*;
use memory::paging::{LINUX_START, LINUX_END};
pub const ARG_BYTES: usize = 4096;
const MAX_ARGS: usize = 128;
pub const PACK: usize = 16384;
pub const DEFAULT_ENV: &[u8] = b"PATH=/bin\0";
pub const HEAP: usize = BASE + (1 << 38);
pub const LIMIT: usize = 2 * BASE - 18 * PAGE;
const BAD: &str = "ELF: malformed header or table";
const BOUNDS: &str = "ELF: truncated file or invalid offset";
pub const ARGS: &str = "invalid or excessive arguments";

struct File<'a> {
    fs: &'a mut Volume<Disk>,
    cursor: FileCursor,
}
impl File<'_> {
    fn bounds(&self, offset: usize, n: usize) -> Result<()> {
        if offset > self.cursor.len || n > self.cursor.len - offset {
            Err(BOUNDS)
        } else {
            Ok(())
        }
    }
    fn header<const N: usize>(&mut self, mut pos: usize) -> Result<[u8; N]> {
        self.bounds(pos, N)?;
        let mut out = [0; N];
        let mut done = 0;
        while done < N {
            let part = self.cursor.chunk(self.fs, pos)?;
            let n = part.len().min(N - done);
            out[done..done + n].copy_from_slice(&part[..n]);
            done += n;
            pos += n;
        }
        Ok(out)
    }
}
fn u16at(b: &[u8], p: usize) -> usize {
    u16::from_le_bytes(b[p..p + 2].try_into().unwrap()) as usize
}
fn u32at(b: &[u8], p: usize) -> usize {
    u32::from_le_bytes(b[p..p + 4].try_into().unwrap()) as usize
}
fn word(b: &[u8], p: usize) -> usize {
    usize::from_le_bytes(b[p..p + 8].try_into().unwrap())
}

#[derive(Default, Copy, Clone)]
struct Segment {
    start: usize,
    end: usize,
    offset: usize,
    addr: usize,
    size: usize,
    flags: usize,
}

struct Image {
    space: Space,
    ip: usize,
    phdr: usize,
    phnum: usize,
}

impl File<'_> {
    fn sections(&mut self, h: &[u8]) -> Result<()> {
        let (off, n, names) = (word(h, 40), u16at(h, 60), u16at(h, 62));
        if off == 0 && n == 0 && names == 0 {
            return Ok(());
        }
        if off < 64 || off % 8 != 0 || !(1..=256).contains(&n) || names >= n || u16at(h, 58) != 64 {
            return Err(BAD);
        }
        self.bounds(off, n * 64)?;
        for i in 0..n {
            let sh = self.header::<64>(off + i * 64)?;
            let kind = u32at(&sh, 4);
            let flags = word(&sh, 8);
            if flags & 0x400 != 0 {
                return Err("ELF: TLS unsupported");
            }
            if matches!(kind, 4 | 9 | 19) {
                return Err("ELF: relocation sections unsupported");
            }
            if kind == 6 {
                return Err("ELF: dynamic linking unsupported");
            }
            if kind != 8 {
                self.bounds(word(&sh, 24), word(&sh, 32))?
            }
        }
        Ok(())
    }
    fn image(&mut self, linux: bool) -> Result<Image> {
        let h = self.header::<64>(0)?;
        if &h[..4] != b"\x7fELF" {
            return Err("ELF: invalid magic");
        }
        if h[4] != 2 || h[5] != 1 || h[6] != 1 || u32at(&h, 20) != 1 {
            return Err("ELF: need ELF64 little-endian v1");
        }
        if u16at(&h, 18) != 62 {
            return Err("ELF: need x86-64");
        }
        if u16at(&h, 16) == 3 {
            return Err("ELF: dynamic/PIE unsupported");
        }
        if u16at(&h, 16) != 2 {
            return Err("ELF: need static ET_EXEC");
        }
        let (ip, ph, n) = (word(&h, 24), word(&h, 32), u16at(&h, 56));
        if u16at(&h, 52) != 64
            || u16at(&h, 54) != 56
            || ph < 64
            || ph % 8 != 0
            || !(1..=32).contains(&n)
        {
            return Err(BAD);
        }
        self.bounds(ph, 56 * n)?;
        let mut segments = [Segment::default(); 32];
        let mut count = 0;
        let mut entry = false;
        let mut phdr = None;
        let mut relro = None;
        let (lo, hi) = if linux { (LINUX_START, LINUX_END) } else { (BASE, HEAP) };
        for i in 0..n {
            let p = self.header::<56>(ph + 56 * i)?;
            let flags = u32at(&p, 4);
            match u32at(&p, 0) {
                1 => (),
                2 => return Err("ELF: dynamic linking unsupported"),
                3 => return Err("ELF: interpreter unsupported"),
                7 => return Err("ELF: TLS unsupported"),
                0x6474e551 if flags & 1 != 0 => return Err("ELF: executable stack rejected"),
                0x6474e552 if linux => {
                    let start = word(&p, 16);
                    let end = start.checked_add(word(&p, 40)).ok_or(BAD)?;
                    if flags != 4 || end <= start || !end.is_multiple_of(PAGE)
                        || relro.replace((start, end)).is_some()
                    {
                        return Err("ELF: invalid GNU_RELRO");
                    }
                    self.bounds(word(&p, 8), word(&p, 32))?;
                    continue;
                }
                0 | 4 | 6 | 0x6474e551 => continue,
                _ => return Err("ELF: unsupported program header"),
            }
            let (offset, addr, size, mem, align) = (
                word(&p, 8),
                word(&p, 16),
                word(&p, 32),
                word(&p, 40),
                word(&p, 48),
            );
            if size > mem {
                return Err("ELF: filesz exceeds memsz");
            }
            self.bounds(offset, size)?;
            if (align > 1 && (!align.is_power_of_two() || offset % align != addr % align))
                || addr % PAGE != offset % PAGE
            {
                return Err("ELF: invalid segment alignment");
            }
            if !matches!(flags, 4..=6) {
                return Err("ELF: invalid permissions (W^X)");
            }
            if mem == 0 {
                continue;
            }
            let limit = addr.checked_add(mem).ok_or("ELF: address overflow")?;
            if addr < lo || limit > hi {
                return Err("ELF: outside image address range");
            }
            if linux && ph >= offset && ph + n * 56 <= offset + size {
                if phdr.replace(addr + (ph - offset)).is_some() {
                    return Err("ELF: ambiguous program header mapping");
                }
            }
            let start = addr & !(PAGE - 1);
            let end = limit.next_multiple_of(PAGE);
            if segments[..count]
                .iter()
                .any(|s| start < s.end && end > s.start)
            {
                return Err("ELF: overlapping load pages");
            }
            entry |= flags == 5 && (addr..addr + size).contains(&ip);
            segments[count] = Segment {
                start,
                end,
                offset,
                addr,
                size,
                flags,
            };
            count += 1;
        }
        if linux {
            if !matches!(h[7..9], [0 | 3, 0]) || u32at(&h, 48) != 0 {
                return Err("ELF: need System V or Linux ELF64");
            }
            if phdr.is_none() { return Err("ELF: program headers outside LOAD"); }
            if let Some((a, b)) = relro {
                if !segments[..count].iter().any(|s| s.flags == 6 && a >= s.addr && b <= s.addr + s.size) {
                    return Err("ELF: GNU_RELRO outside RW file bytes");
                }
            }
        } else if h[7..9] != [0xfe, 1] || u32at(&h, 48) != 0 {
            return Err("ELF: missing RustOS ABI v1 marker");
        }
        if !entry {
            return Err("ELF: entry not in executable file bytes");
        }
        self.sections(&h)?;
        let mut space = if linux { Space::new_linux()? } else { Space::new()? };
        for s in &segments[..count] {
            for va in (s.start..s.end).step_by(PAGE) {
                space.map_zero(Virt(va), Access::ReadWrite)?;
                let mut at = va.max(s.addr);
                let end = (va + PAGE).min(s.addr + s.size);
                while at < end {
                    let bytes = self.cursor.chunk(self.fs, s.offset + (at - s.addr))?;
                    let n = (end - at).min(bytes.len());
                    space.copy_out(at, &bytes[..n])?;
                    at += n;
                }
                if s.flags != 6 || relro.is_some_and(|(a, b)| va >= (a & !(PAGE - 1)) && va < b) {
                    space.protect(
                        Virt(va),
                        if s.flags == 5 {
                            Access::Execute
                        } else {
                            Access::Read
                        },
                    )?
                }
                if va % 0x40000 == 0 {
                    checkpoint()
                }
            }
        }
        Ok(Image { space, ip, phdr: phdr.unwrap_or(0), phnum: n })
    }
}

pub fn load(fs: &mut Volume<Disk>, args: &[u8], env: &[u8]) -> Result<(Space, Context)> {
    load_profile(fs, args, env, false)
}

pub fn load_linux(fs: &mut Volume<Disk>, args: &[u8], env: &[u8]) -> Result<(Space, Context)> {
    if !idle::has_syscall() { return Err("ELF: CPU lacks SYSCALL"); }
    load_profile(fs, args, env, true)
}

fn load_profile(fs: &mut Volume<Disk>, args: &[u8], env: &[u8], linux: bool) -> Result<(Space, Context)> {
    if args.len() > PACK
        || env.len() > ARG_BYTES
        || (!env.is_empty() && env.last() != Some(&0))
        || args.last() != Some(&0)
        || args.first() == Some(&0)
    {
        return Err(ARGS);
    }
    let mut argv = [0usize; MAX_ARGS + 80];
    let mut argc = 0;
    let mut start = 0;
    for (i, &v) in args.iter().enumerate() {
        if v == 0 {
            if argc == MAX_ARGS {
                return Err(ARGS);
            }
            argv[1 + argc] = start;
            argc += 1;
            start = i + 1;
        }
    }
    let cmd = &args[..args.iter().position(|&b| b == 0).unwrap()];
    if cmd.len() > 512 {
        return Err(ARGS);
    }
    let mut path = [0u8; 517];
    let path = if cmd.contains(&b'/') {
        cmd
    } else {
        path[..5].copy_from_slice(b"/bin/");
        path[5..5 + cmd.len()].copy_from_slice(cmd);
        &path[..5 + cmd.len()]
    };
    let mut system = crate::install::for_path(fs, path)?;
    let is_system = system.is_some();
    let fs = system.as_mut().unwrap_or(fs);
    let (id, _, dir) = fs.metadata(path)?;
    if dir {
        return Err("is a directory");
    }
    if !is_system && apps::writing(id) {
        return Err("executable busy");
    }
    let cursor = fs.open_cursor(path)?;
    let Image { mut space, ip, phdr, phnum } = File { fs, cursor }.image(linux)?;
    let top = space.map_stack(16)?.0;

    let envp = top - env.len();
    let strings = envp - args.len();
    space.copy_out(envp, env)?;
    space.copy_out(strings, args)?;
    argv[0] = argc;
    for off in &mut argv[1..=argc] {
        *off += strings;
    }
    let mut words = argc + 2;
    let mut off = 0;
    for (i, b) in env.iter().enumerate() {
        if *b == 0 {
            if words >= argc + 66 {
                return Err(ARGS);
            }
            argv[words] = envp + off;
            words += 1;
            off = i + 1;
        }
    }
    words += 1; // envp terminator
    if linux {
        // Only facts about this static image. No invented UID, entropy,
        // CPU capabilities, VDSO, dynamic loader or system identity.
        for pair in [[3, phdr], [4, 56], [5, phnum], [6, PAGE], [9, ip], [0, 0]] {
            argv[words..words + 2].copy_from_slice(&pair);
            words += 2;
        }
    } else {
        words += 1; // native ABI reserved zero
    }
    let sp = (strings - 8 * words) & !15;
    for (i, v) in argv[..words].iter().enumerate() {
        space.copy_out(sp + i * 8, &v.to_le_bytes())?;
    }
    Ok((space, Context::new(ip, sp, 0)))
}
