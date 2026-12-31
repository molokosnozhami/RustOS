//! Create an image or install a verified ELF on the launcher's private copy.
#[allow(dead_code)]
#[path = "../src/ab.rs"]
mod ab;
#[allow(dead_code)]
#[path = "../boot/elf.rs"]
mod elf;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
#[allow(dead_code)]
#[path = "../src/fs.rs"]
mod fs;
mod host_buffer;
mod v1;
use host_buffer::Buffer;

impl fs::Blocks for File {
    fn capacity(&self) -> u64 {
        self.metadata().map_or(0, |m| m.len() / 512)
    }
    fn read(&mut self, lba: u64, buf: &mut fs::Sector) -> fs::Result<()> {
        self.seek(SeekFrom::Start(lba * 512)).map_err(|_| "seek")?;
        self.read_exact(buf).map_err(|_| "read")
    }
    fn write(&mut self, lba: u64, buf: &fs::Sector) -> fs::Result<()> {
        self.seek(SeekFrom::Start(lba * 512)).map_err(|_| "seek")?;
        self.write_all(buf).map_err(|_| "write")
    }
    fn flush(&mut self) -> fs::Result<()> {
        self.sync_data().map_err(|_| "flush")
    }
}

impl fs::Blocks for &mut File {
    fn capacity(&self) -> u64 {
        fs::Blocks::capacity(*self)
    }
    fn read(&mut self, lba: u64, buf: &mut fs::Sector) -> fs::Result<()> {
        fs::Blocks::read(*self, lba, buf)
    }
    fn write(&mut self, lba: u64, buf: &fs::Sector) -> fs::Result<()> {
        fs::Blocks::write(*self, lba, buf)
    }
    fn flush(&mut self) -> fs::Result<()> {
        fs::Blocks::flush(*self)
    }
}

fn matches_kernel(image: &mut File, kernel: &[u8]) -> fs::Result<bool> {
    let mut vol = fs::Volume::mount_read_only(image)?;
    match vol.inspect(fs::KERNEL_PATH, |n, _| Ok(n)) {
        Err(fs::MISSING) => return Ok(false),
        Err(e) => return Err(e),
        Ok(n) if n != kernel.len() => return Ok(false),
        Ok(_) => {}
    }
    let mut pos = 0;
    let mut same = true;
    vol.read(fs::KERNEL_PATH, |part| {
        same &= kernel.get(pos..pos + part.len()) == Some(part);
        pos += part.len();
        Ok(())
    })?;
    Ok(same && pos == kernel.len())
}

fn install(image: &mut File, kernel: &[u8]) -> fs::Result<()> {
    elf::parse(kernel.len(), kernel)?;
    let mut first = [0; 512];
    fs::Blocks::read(image, 1, &mut first)?;
    let managed = &first[8..16] == b"RUSTLDR2";
    if managed && matches_kernel(image, kernel)? {
        return Ok(());
    }
    let mut vol = fs::Volume::mount(&mut *image)?;
    match vol.cd(b"/boot") {
        Ok(()) => (),
        Err(fs::MISSING) => vol.mkdir(b"/boot")?,
        Err(_) => return Err("cannot open /boot as a directory"),
    }
    match vol.inspect(fs::KERNEL_PATH, |_, _| Ok(())) {
        Ok(()) if !managed => {
            return Err("existing user file /boot/kernel.elf, refusing to overwrite")
        }
        Ok(()) | Err(fs::MISSING) => (),
        Err(e) => return Err(e),
    }
    vol.write(fs::KERNEL_PATH, kernel)?;
    vol.checkpoint()?;
    drop(vol);
    if !matches_kernel(image, kernel)? {
        return Err("kernel verification failed");
    }
    Ok(())
}

// Internal modes for the locked, disposable copy used by rustfs.sh.
fn put(image: &mut File, path: &[u8], data: &[u8], replace: bool) -> fs::Result<()> {
    let mut vol = fs::Volume::mount(&mut *image)?.protect_boot()?;
    if path.starts_with(b"/bin/") && vol.metadata(b"/bin") == Err(fs::MISSING) {
        vol.mkdir(b"/bin")?
    }
    if replace || vol.metadata(path) == Err(fs::MISSING) {
        vol.write(path, data)?;
        vol.checkpoint()?;
    }
    drop(vol);
    let mut verify = fs::Volume::mount_read_only(image)?;
    let mut pos = 0;
    verify.read(path, |part| {
        if data.get(pos..pos + part.len()) != Some(part) {
            return Err("verification failed or existing file differs");
        }
        pos += part.len();
        Ok(())
    })?;
    if pos != data.len() {
        return Err("verification failed or existing file differs");
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1).peekable();
    let path = args.next().ok_or("missing output file")?;
    let mut sectors = fs::DEFAULT_SECTORS;
    let mut import = None;
    let mut kernel = None;
    // Keep the template self-contained. No dependency on loose build files.
    if let Some(mode) = args.peek().cloned() {
        if mode == "--usb-live" {
            args.next();
            let root = args.next().ok_or("missing Live root")?;
            let data = args.next().ok_or("missing data image")?;
            if !std::fs::metadata(&root)?.is_file() || !std::fs::metadata(&data)?.is_file() {
                return Err("regular Live images only".into());
            }
            let mut out = File::options().write(true).create_new(true).open(path)?;
            let mut seed = std::fs::read(&root)?;
            let size = seed.len();
            if size < 181 * 512
                || size % 512 != 0
                || size / 512 > u32::MAX as usize
                || &seed[520..528] != b"RUSTLDR2"
            {
                return Err("invalid template".into());
            }
            seed.truncate((seed.iter().rposition(|b| *b != 0).unwrap() + 1).next_multiple_of(4096));
            if seed.len() % 4096 != 0 || seed.len() >= 0x80000000 {
                return Err("invalid seed size".into());
            }
            let mut header = [0u8; 512];
            header[..8].copy_from_slice(b"RLIVEE01");
            header[8..12].copy_from_slice(&((seed.len() / 512) as u32).to_le_bytes());
            header[12..16].copy_from_slice(&((size / 512) as u32).to_le_bytes());
            header[16..20].copy_from_slice(&fs::crc(&seed).to_le_bytes());
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos();
            header[24..40].copy_from_slice(&stamp.to_le_bytes());
            let mut extra = File::open(data)?;
            let meta = extra.metadata()?;
            if !meta.is_file() || meta.len() % 512 != 0 {
                return Err("regular data image only".into());
            }
            fs::Volume::mount_read_only(&mut extra)?;
            extra.rewind()?;
            header[40..48].copy_from_slice(&(meta.len() / 512).to_le_bytes());
            // The loader growth fixture intentionally has no user programs.
            let mut v = fs::Volume::mount_read_only(File::open(root)?)?;
            if v.metadata(b"/bin/sh").is_ok() {
                ab::manifest(&mut v, &mut header)?;
                let version: u32 = std::env::var("RUSTOS_RELEASE")
                    .unwrap_or_else(|_| "1".into())
                    .parse()?;
                header[60..64].copy_from_slice(&version.to_le_bytes());
            }
            fs::seal(&mut header);
            let mut boot = seed[..65536].to_vec();
            boot[509] = 0x80;
            out.write_all(&boot)?;
            out.write_all(&header)?;
            out.write_all(&seed)?;
            std::io::copy(&mut extra, &mut out)?;
            out.sync_all()?;
            println!(
                "USB Live seed={} KiB data LBA={}",
                seed.len() / 1024,
                129 + seed.len() / 512
            );
            return Ok(());
        }
        if mode == "--check" || mode == "--get-point" {
            let image = File::open(&path)?;
            if !image.metadata()?.is_file() {
                return Err("regular image only".into());
            }
            let mut vol = fs::Volume::mount_read_only(image)?;
            if mode == "--get-point" {
                args.next();
                let key = args
                    .next()
                    .ok_or("missing ID")?
                    .to_string_lossy()
                    .parse::<u64>()?;
                let mut out = std::io::stdout().lock();
                vol.export_point(key, |b| out.write_all(b).map_err(|_| "output"))?;
                out.flush()?;
                return Ok(());
            }
            println!(
                "RustFS v{} journal: {} valid banks",
                vol.version(),
                if vol.recovered { 1 } else { 2 }
            );
            let mut seen = std::collections::HashSet::new();
            let mut owners = std::collections::HashSet::new();
            let [entries, temp, points, recycled, lost, generation] =
                vol.audit(|id| seen.insert(id), |id| owners.insert(id))?;
            println!("generation={generation} entries={entries} temporary={temp} recovery={points} recycled={recycled} lost={lost}");
            for index in 0..points {
                let mut path = [0; 1024];
                let (key, bytes, n, pin) = vol.point(index as usize, &mut path)?;
                println!(
                    "#{key} {:?} {bytes} B pinned={pin}",
                    String::from_utf8_lossy(&path[..n])
                );
            }
            if vol.recovered {
                return Err("one invalid journal bank; inspect a copy".into());
            }
            return Ok(());
        }
        if mode == "--put-copy" || mode == "--get" || mode == "--apps-copy" || mode == "--base-copy"
        {
            args.next();
            let mut image = std::fs::OpenOptions::new()
                .read(true)
                .write(mode != "--get")
                .open(&path)?;
            if !image.metadata()?.is_file() {
                return Err("expected regular image".into());
            }
            let arg = args.next().ok_or("missing path")?;
            if mode == "--get" {
                let mut vol = fs::Volume::mount_read_only(image)?;
                let mut out = std::io::stdout().lock();
                vol.read(arg.as_encoded_bytes(), |part| {
                    out.write_all(part).map_err(|_| "output")
                })?;
                out.flush()?;
            } else {
                if mode == "--put-copy" {
                    let dest = args.next().ok_or("missing destination")?;
                    put(
                        &mut image,
                        dest.as_encoded_bytes(),
                        &std::fs::read(arg)?,
                        true,
                    )?;
                } else {
                    let apps = [
                        "hello", "count", "copy", "box", "sh", "net", "startx", "tiles", "pixels",
                        "raster", "play", "sound",
                    ];
                    let count = if mode == "--base-copy" { 3 } else { apps.len() };
                    if mode == "--apps-copy" {
                        put(
                            &mut image,
                            b"/guide.txt",
                            include_bytes!("../sdk/desktop/guide.txt"),
                            false,
                        )?;
                    }
                    for name in &apps[..count] {
                        let data = std::fs::read(std::path::Path::new(&arg).join(name))?;
                        put(&mut image, format!("/bin/{name}").as_bytes(), &data, false)?;
                    }
                }
                image.sync_all()?;
            }
            return Ok(());
        }
        if mode == "--check-system" || mode == "--install-system" {
            args.next();
            let template = File::open(args.next().ok_or("missing template")?)?;
            if args.next().is_some() {
                return Err("unexpected option".into());
            }
            let mut source = fs::Volume::mount_read_only(template)?;
            source.inspect(fs::KERNEL_PATH, elf::parse)?;
            let mut bytes = Vec::new();
            source.read(fs::KERNEL_PATH, |part| {
                bytes.extend_from_slice(part);
                Ok(())
            })?;
            let update = mode == "--install-system";
            let mut image = std::fs::OpenOptions::new()
                .read(true)
                .write(update)
                .open(path)?;
            if update {
                install(&mut image, &bytes)?;
                image.sync_all()?;
            } else if !matches_kernel(&mut image, &bytes)? {
                std::process::exit(1);
            }
            return Ok(());
        }
    }
    while let Some(opt) = args.next() {
        if opt == "--from-v1" {
            import = Some(args.next().ok_or("missing v1 path")?);
        } else if opt == "--kernel" {
            kernel = Some(std::fs::read(args.next().ok_or("missing ELF path")?)?);
        } else if opt == "--sectors" {
            sectors = args
                .next()
                .ok_or("missing sector count")?
                .to_str()
                .ok_or("invalid count")?
                .parse()?;
        } else {
            return Err("unknown option".into());
        }
    }
    let mut image = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)?;
    let meta = image.metadata()?;
    if !meta.is_file() || meta.len() != 0 || sectors > fs::LBA48_SECTORS {
        return Err("expected empty file and valid LBA48 disk size".into());
    }
    image.set_len(sectors * 512)?;
    fs::format_new(&mut image, sectors)?;
    if let Some(old) = import {
        let mut source = File::open(old)?;
        let entries = v1::import(&mut source, &mut fs::Volume::mount(&mut image)?)?;
        let mut check = fs::Volume::mount(&mut image)?;
        if check.space()?.2 as usize != entries.len() {
            return Err("entry count changed".into());
        }
        for (path, data) in &entries {
            if let Some(expected) = data {
                let mut actual = Vec::new();
                check.read(path, |part| {
                    actual.extend_from_slice(part);
                    Ok(())
                })?;
                if actual != *expected {
                    return Err("file verification failed".into());
                }
            } else {
                check.cd(path)?;
            }
        }
        println!(
            "RustFS v{} — перенесено и проверено записей: {}",
            check.version(),
            entries.len()
        );
    }
    if let Some(bytes) = kernel {
        install(&mut image, &bytes)?;
    }
    image.sync_all()?;
    Ok(())
}
