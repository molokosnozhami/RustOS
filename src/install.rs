//! Offline A/B installer. Only provisioned disposable QEMU targets can
//! be opened for writes. Commands run synchronously on the BSP.
use crate::{
    ab::*,
    fs::{self, Blocks, Result, Sector, Volume},
    live, pci,
    storage::{self, Disk},
    usb, Serial,
};
use core::{
    fmt::Write,
    sync::atomic::{AtomicU64, Ordering::SeqCst},
};
static PENDING: AtomicU64 = AtomicU64::new(0);
static MEDIA: AtomicU64 = AtomicU64::new(0);
pub fn changed() {
    MEDIA.fetch_add(1, SeqCst);
}
pub fn installed() -> bool {
    live::mode() == 0 && unsafe { (0x5e30 as *const u8).read() == 1 }
}
pub fn rescue() -> bool {
    installed() && unsafe { (0x5e32 as *const u8).read() == 3 }
}
fn slot() -> u8 {
    unsafe { (0x5e31 as *const u8).read() }
}
fn name(i: u8) -> char {
    (b'A' + i) as char
}
fn nonce() -> u64 {
    (unsafe { core::arch::x86_64::_rdtsc() }) | 1
}
fn record(d: &Disk) -> Result<(Disk, Record)> {
    let mut raw = d.view(0, d.physical(), true)?;
    let r = Record::load(&mut raw)?;
    if r.disk != raw.identity || slot() > 1 || r.valid & (1 << slot()) == 0 {
        return Err(INVALID);
    }
    Ok((raw, r))
}
pub fn mount(d: Disk) -> Result<Disk> {
    if !installed() {
        return Ok(d);
    }
    let (_, r) = record(&d)?;
    let _ = writeln!(
        Serial,
        "Installed {} kernel release {} data LBA={}\r",
        name(slot()),
        option_env!("RUSTOS_RELEASE").unwrap_or("1"),
        r.data()
    );
    d.view(r.data(), r.capacity - r.data(), false)
}
pub fn data(mut v: Volume<Disk>) -> Result<Volume<Disk>> {
    if !installed() {
        return v.protect_boot();
    }
    if !rescue() && matches!(v.metadata(b"/.setup"), Err(fs::MISSING)) {
        for p in [b"/home".as_slice(), b"/etc", b"/apps", b"/boot", b"/bin"] {
            if matches!(v.metadata(p), Err(fs::MISSING)) {
                v.mkdir(p)?
            }
        }
        if matches!(v.metadata(b"/guide.txt"), Err(fs::MISSING)) {
            v.write(b"/guide.txt", include_bytes!("../sdk/desktop/guide.txt"))?;
        }
        v.write(b"/.setup", b"data schema 1")?;
    }
    if !rescue() || v.metadata(b"/bin").is_ok() {
        v.mount_system()?;
    }
    Ok(v)
}
pub fn for_path(v: &Volume<Disk>, path: &[u8]) -> Result<Option<Volume<Disk>>> {
    let Some(cwd) = v.system_cwd(path) else {
        return Ok(None);
    };
    let mut system = system(&v.disk)?;
    system.cd(cwd)?;
    Ok(Some(system))
}
pub fn system(d: &Disk) -> Result<Volume<Disk>> {
    let (mut raw, r) = record(d)?;
    let at = r.start(slot());
    let h = read(&mut raw, at)?;
    let n = u32at(&h, 8) as u64;
    if n >= r.span || fs::crc(&h[..508]) != r.kits[slot() as usize] {
        return Err(BAD);
    }
    let mut sub = d.view(at + 1, n, false)?;
    sub.virtual_capacity = Some(u32at(&h, 12) as u64);
    Volume::mount_read_only(sub)
}
fn local(out: &mut impl Write, fs: &mut Volume<Disk>, args: &[u8], shell: bool) -> Result<()> {
    let (mut raw, mut r) = record(&fs.disk)?;
    match args{
        b""|b"status"=>(),
        b"confirm" if shell && r.phase==TRIED && slot()!=r.active=>{
            verify(&mut raw,r.start(slot()),r.span,r.kits[slot() as usize])?;
            fs.checkpoint()?;
            r.active=slot();r.phase=STABLE;r.reason=0;
            r.save(&mut raw)?;
        }
        b"rollback" if r.valid==3 && slot()==r.active && matches!(r.phase,STABLE|BACK)=>{
            let i=1-r.active;
            verify(&mut raw,r.start(i),r.span,r.kits[i as usize])?;
            r.active=i;r.phase=BACK;r.reason=3;r.save(&mut raw)?;
        }
        _=>return Err("not available: confirm in trial shell; rollback needs previous slot; update via USB Live")
    }
    let _ = writeln!(
        out,
        "Installation {:016x} running={} current={} state={} reason={}",
        r.id,
        name(slot()),
        name(r.active),
        [
            "initial",
            "confirmed",
            "copying",
            "verified",
            "trial",
            "attempted",
            "rollback"
        ][r.phase as usize],
        match r.reason {
            1 => "not confirmed",
            2 => "damaged slot",
            3 => "manual",
            _ => "none",
        }
    );
    for i in 0..2 {
        if r.valid & (1 << i) != 0 {
            let h = read(&mut raw, r.start(i))?;
            let _ = writeln!(
                out,
                "{} release={} kernel={:08x} sh={:08x}",
                name(i),
                u32at(&h, 60),
                u32at(&h, 72),
                u32at(&h, 88)
            );
        }
    }
    Ok(())
}
fn number(s: &[u8]) -> Result<u32> {
    core::str::from_utf8(s)
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or("expected decimal port or code")
}
fn allowed(info: &Sector) -> bool {
    // Serial namespace supplied only by the RW test fixture, never inferred
    // from an empty sector, PCI order, or the absence of a partition table.
    let mut model = [0; 13];
    for (i, b) in model.iter_mut().enumerate() {
        *b = info[54 + (i ^ 1)]
    }
    let mut serial = [0; 6];
    for (i, b) in serial.iter_mut().enumerate() {
        *b = info[20 + (i ^ 1)]
    }
    &model == b"QEMU HARDDISK"
        && &serial == b"R09RW-"
        && info[0] & 128 == 0
        && core::arch::x86_64::__cpuid(1).ecx & (1 << 31) != 0
}
fn controller() -> Result<pci::Device> {
    let mut c = None;
    if pci::find(|d| d.class == 1 && matches!(d.subclass, 1 | 6) && c.replace(*d).is_some())
        .is_some()
    {
        return Err("ambiguous storage controllers");
    }
    c.ok_or("no ATA/AHCI")
}
fn inventory(out: &mut impl Write, c: pci::Device, port: Option<u8>) -> Result<(u32, u32)> {
    let mut sum = 0;
    let mut ids = [0u32; 32];
    let mut selected = None;
    for i in storage::ports(c) {
        match storage::identify(c, i) {
            Ok((disk, info)) => {
                let id = disk.identity;
                let cap = disk.capacity();
                disk.shutdown()?;
                if port.is_none() {
                    storage::describe(out, i, &info, false);
                    let _ = writeln!(
                        out,
                        " id={:08x} {} MiB {}",
                        id,
                        cap / 2048,
                        if allowed(&info) {
                            "candidate: plan required"
                        } else {
                            "refused: not a dedicated RW test disk"
                        }
                    );
                }
                sum = fs::crc_more(fs::crc_more(sum, &[i]), &info);
                ids[i as usize] = id;
                if Some(i) == port {
                    if !allowed(&info) {
                        return Err("not an authorised QEMU RW target");
                    }
                    selected = Some(id)
                }
            }
            Err("no SATA drive") => (),
            Err("disk I/O failed") if c.subclass == 1 => (),
            Err(e) => return Err(e),
        }
    }
    if port.is_none() {
        return Ok((0, 0));
    }
    let id = selected.ok_or("target not found")?;
    if id == 0 || ids.iter().filter(|&&v| v == id).count() != 1 {
        return Err("ambiguous disk identity");
    }
    Ok((sum, id))
}

fn scan(
    dst: &mut Disk,
    src: &mut impl Blocks,
    r: &Record,
    fresh: bool,
    init: &Initial,
    n: u64,
) -> Result<u32> {
    let mut digest = 0;
    for l in 0..r.capacity {
        let b = read(dst, l)?;
        if b == [0; 512] {
            continue;
        }
        digest = fs::crc_more(fs::crc_more(digest, &l.to_le_bytes()), &b);
        if r.phase != INIT {
            continue;
        }
        if fresh {
            return Err("not empty: nonzero sector; no writes");
        }
        let ok = if l < 128 {
            b == boot_sector(src, l)?
        } else if l < BASE {
            Record::decode(&b, r.capacity).is_some_and(|x| {
                x.id == r.id && x.disk == r.disk && x.phase == INIT && x.kits == r.kits
            })
        } else if l <= BASE + n {
            b == read(src, 128 + l - BASE)?
        } else {
            init.pages
                .iter()
                .flatten()
                .any(|(at, s)| l == r.data() + at && &b == s)
        };
        if !ok {
            return Err("foreign bytes in unfinished installation");
        }
    }
    Ok(digest)
}
fn prepare(
    out: &mut impl Write,
    src: &mut impl Blocks,
    d: &mut Disk,
    c: pci::Device,
    inventory_crc: u32,
    port: u8,
    apply: Option<(u64, u32)>,
) -> Result<()> {
    let h = *live::header();
    let kit = u32at(&h, 508);
    if verify(src, 128, src.capacity(), kit)? != h {
        return Err(BAD);
    }
    Volume::mount_read_only(view(src, 128, &h))?
        .inspect(fs::KERNEL_PATH, crate::kernel_elf::parse)?;
    let n = u32at(&h, 8) as u64;
    let boot = boot_crc(src, 129)?;
    let cap = d.capacity();
    if cap < BASE + MIN_DATA {
        return Err("disk too small");
    }
    let (r, fresh) = match Record::load(d) {
        Ok(x) => (x, false),
        Err(INVALID) => (
            Record {
                seq: 0,
                id: nonce(),
                capacity: cap,
                span: span(n),
                disk: d.identity,
                active: 0,
                phase: INIT,
                valid: 0,
                reason: 0,
                kits: [kit, 0],
                boot,
            },
            true,
        ),
        Err(e) => return Err(e),
    };
    if r.disk != d.identity
        || (r.phase == INIT && (r.kits[0] != kit || r.boot != boot || r.span != span(n)))
    {
        return Err("wrong disk or incomplete install needs original kit");
    }
    let initial = r.phase == INIT;
    if r.data() + MIN_DATA > cap || n >= r.span {
        return Err("insufficient space for slots and data");
    }
    if !initial {
        if matches!(r.phase, TRIED | TRIAL) {
            return Err("finish pending trial first");
        }
        if read(d, 0)?[509] != 64 || boot_crc(d, 0)? != r.boot {
            return Err("installed loader mismatch");
        }
        let current = verify(d, r.start(r.active), r.span, r.kits[r.active as usize])?;
        if u32at(&current, 60) == u32at(&h, 60) {
            return Err("same release already active");
        }
        let data = d.view(r.data(), cap - r.data(), false)?;
        if !matches!(Volume::mount_read_only(data)?.version(), 2 | 3) {
            return Err("unsupported migration");
        }
    }
    let i = if initial { 0 } else { 1 - r.active };
    let op = if fresh {
        "NEW"
    } else if initial {
        "RESUME"
    } else {
        "UPDATE"
    };
    let _ = writeln!(
        out,
        "{op} port={port} id={:08x} release={} -> {} ({} KiB)",
        r.disk,
        u32at(&h, 60),
        name(i),
        n / 2
    );
    let _ = writeln!(
        out,
        "BIOS 0..127 / records 128..129; slots {} KiB each",
        r.span / 2
    );
    let _ = writeln!(
        out,
        "A {}..{} B {}..{} DATA {}..{} ({} KiB)",
        BASE,
        r.start(1) - 1,
        r.start(1),
        r.data() - 1,
        r.data(),
        cap - 1,
        (cap - r.data()) / 2
    );
    let mut init = Initial::default();
    fs::format_new(&mut init, cap - r.data())?;
    let _ = writeln!(out, "Checking all {} sectors...", cap);
    let mut key = fs::crc_more(inventory_crc, &[c.bus, c.slot, c.function, c.subclass]);
    key = fs::crc_more(key, &scan(d, src, &r, fresh, &init, n)?.to_le_bytes());
    key = fs::crc_more(key, &kit.to_le_bytes());
    let epoch = MEDIA.load(SeqCst);
    key = fs::crc_more(key, &epoch.to_le_bytes());
    key = fs::crc_more(key, &[port]);
    if let Some((ticket, code)) = apply {
        if ticket == 0 || ticket != ((key as u64) << 32 | code as u64) {
            return Err("confirmation expired: review again");
        }
    } else {
        let code = 100000 + (nonce() % 900000) as u32;
        PENDING.store((key as u64) << 32 | code as u64, SeqCst);
        let _ = writeln!(out, "No writes. After apply: no cancel. Type:");
        let _ = writeln!(out, "install apply {port} {code}");
        return Ok(());
    }

    if verify(src, 128, src.capacity(), kit)? != h {
        return Err(BAD);
    }
    // Release the single AHCI DMA list before probing any other port.
    d.view(0, cap, false)?.shutdown()?;
    if inventory(out, c, Some(port))? != (inventory_crc, r.disk) {
        return Err("inventory changed");
    }
    let (fresh_disk, info) = storage::identify(c, port)?;
    *d = fresh_disk;
    if d.identity != r.disk || d.capacity() != cap || !allowed(&info) || read(src, 128)? != h {
        return Err("media changed");
    }
    if epoch != MEDIA.load(SeqCst) {
        return Err("device changed");
    }
    // No target mutations above this line. First retire any older fallback
    // occupying the destination, keeping the confirmed slot untouched.
    let mut dst = d.view(0, cap, true)?;
    commit(out, src, &mut dst, r, &h, &init)
}
pub fn command(
    out: &mut impl Write,
    fs: Option<&mut Volume<Disk>>,
    args: &[u8],
    shell: bool,
) -> Result<()> {
    if installed() {
        return local(out, fs.ok_or("data volume unavailable")?, args, shell);
    }
    let ticket = PENDING.swap(0, SeqCst);
    if live::mode() == 0 {
        return Err("requires USB Live or installed A/B system");
    }
    if args == b"cancel" {
        let _ = writeln!(out, "Cancelled. No writes.");
        return Ok(());
    }
    let c = controller()?;
    let _ = writeln!(
        out,
        "Source USB Live RO release={} BIOS={:02x} root RAM/none",
        live::word(60),
        live::bios_drive()
    );
    let _ = writeln!(
        out,
        "{} PCI {:02x}:{:02x}.{}; USB and mounted volumes excluded",
        if c.subclass == 1 { "ATA" } else { "SATA" },
        c.bus,
        c.slot,
        c.function
    );
    if args.is_empty() || args == b"status" {
        usb::report(out, false);
        inventory(out, c, None)?;
        let _ = writeln!(out, "Read only. Type install plan PORT or install cancel");
        return Ok(());
    }
    let mut a = args
        .split(u8::is_ascii_whitespace)
        .filter(|p| !p.is_empty());
    let op = a.next().ok_or("plan PORT")?;
    let p = u8::try_from(number(a.next().ok_or("missing port")?)?).map_err(|_| "bad port")?;
    let apply = match op {
        b"plan" => None,
        b"apply" => Some((ticket, number(a.next().ok_or("missing code")?)?)),
        _ => return Err("install [plan PORT | apply PORT CODE | cancel]"),
    };
    if a.next().is_some() {
        return Err("extra arguments");
    }
    let (sum, id) = inventory(out, c, Some(p))?;
    let (mut d, info) = storage::identify(c, p)?;
    let result = if d.identity != id || !allowed(&info) {
        Err("target changed")
    } else {
        usb::kit(|src| prepare(out, src, &mut d, c, sum, p, apply))
    };
    d.shutdown()?;
    let m = crate::memory::stats();
    let _ = writeln!(
        out,
        "RAM used={} KiB peak={} KiB",
        m.info.usable / 1024 - (m.free * 4) as u64,
        m.info.usable / 1024 - ((m.info.managed - m.peak) * 4) as u64
    );
    result
}
