use crate::editor::{self, Editor, FIRST};
use crate::fs::{Result, Volume};
use crate::{idle, outb, storage::Disk, tasks, Serial, VgaText};
use crate::{memory, Buffer};

mod monitor;
const COMMAND_BUFFER_SIZE: usize = 512;

pub(crate) struct Console<'a> {
    pub(crate) pty: Option<memory::Shared<Pty>>,
    vga: &'a mut VgaText,
    serial: &'a Serial,
    keyboard: Keyboard,
    last_cr: bool,
    pub(crate) root: u32,
    pub(crate) foreground: u32,
    pub(crate) editing: Option<(u64, [u8; crate::fs::NAME])>,
    raw: bool,
    line: [u8; 1024],
    filled: usize,
    taken: usize,
    complete: bool,
    disk_status: &'static str,
}

impl Console<'_> {
    pub(crate) fn reset_display(&mut self) {
        self.vga.clear();
        self.keyboard = Keyboard::new();
    }
    pub(crate) fn owns(&self, pid: u32) -> bool {
        tasks::apps::group(pid) == self.foreground
    }
    pub(crate) fn set_raw(&mut self, raw: bool) {
        self.raw = raw;
        self.filled = 0;
        self.taken = 0;
        self.complete = false;
    }
    pub(crate) fn give(&mut self, group: u32, raw: bool) {
        if self.foreground != 0 && self.raw && self.foreground != self.root {
            self.app_write(b"\x1b[0m\x1b[?25h")
        }
        self.foreground = group;
        self.set_raw(raw);
    }
    pub(crate) fn maintenance(&mut self, fs: &mut Volume<Disk>, line: &[u8]) -> Result<()> {
        let (cmd, args) = split(line);
        match cmd {
            b"hw" => crate::hardware::report(self, args, Some(fs.version())),
            b"install" => {
                if let Err(e) = crate::install::command(self, Some(fs), args, true) {
                    self.error(e)
                }
                Ok(())
            }
            b"usb" => {
                if let Err(e) = crate::usb::command(self, Some(fs), args) {
                    self.error(e)
                }
                Ok(())
            }
            b"edit" => edit(self, fs, required(args)?),
            b"recover" => {
                if let Err(e) = recover(self, fs, args) {
                    self.error(e)
                }
                Ok(())
            }
            b"cpu" => {
                crate::smp::report_user(self);
                Ok(())
            }
            b"disk" => {
                self.write_str(self.disk_status);
                Ok(())
            }
            b"memtest" => {
                memory::self_test()?;
                self.write_str("PASS memtest\n");
                Ok(())
            }
            b"reboot" => {
                self.write_str("Rebooting...\n");
                unsafe { outb(0x64, 0xfe) }
                Ok(())
            }
            _ => Err("unsupported maintenance operation"),
        }
    }
    pub(crate) fn read_tty(&mut self, dst: &mut [u8]) -> Option<Result<usize>> {
        if self.raw {
            return self.app_read().map(|r| {
                r.map(|b| {
                    if let Some(v) = b {
                        dst[0] = v;
                        1
                    } else {
                        0
                    }
                })
            });
        }
        let mut budget = usize::MAX;
        if let Err(e) = self.fill_line(&mut budget)? {
            return Some(Err(e));
        }
        let count = (self.filled - self.taken).min(dst.len());
        dst[..count].copy_from_slice(&self.line[self.taken..self.taken + count]);
        self.taken += count;
        if self.taken == self.filled {
            self.set_raw(false)
        }
        Some(Ok(count))
    }
    fn fill_line(&mut self, budget: &mut usize) -> Option<Result<()>> {
        while !self.complete {
            match self.next_input(budget)? {
                Err(e) => return Some(Err(e)),
                Ok(None) => self.complete = true,
                Ok(Some(8 | 127)) => {
                    if self.filled > 0 {
                        self.filled -= 1;
                        while self.filled > 0 && self.line[self.filled] & 0xc0 == 0x80 {
                            self.filled -= 1
                        }
                        self.app_write(b"\x08 \x08");
                    }
                }
                Ok(Some(b)) => {
                    self.line[self.filled] = b;
                    self.filled += 1;
                    self.app_write(&[b]);
                    self.complete = b == b'\n' || self.filled == self.line.len();
                }
            }
        }
        Some(Ok(()))
    }

    // Some(true) = READ would complete (including a zero-byte Ctrl-D).
    // None asks the supervisor for another turn, not another input IRQ.
    // Reuse the per-console line buffer; it is swapped together with a PTY.
    pub(crate) fn tty_ready(&mut self) -> Result<Option<bool>> {
        if self.complete {
            return Ok(Some(true));
        }
        let mut budget = 64;
        if self.raw {
            if let Some(byte) = self.next_input(&mut budget) {
                let b = byte?;
                self.line[0] = b.unwrap_or_default();
                self.filled = usize::from(b.is_some());
                self.complete = true;
            }
        } else if let Some(result) = self.fill_line(&mut budget) {
            result?;
        }
        Ok((self.complete || budget != 0).then_some(self.complete))
    }

    pub(crate) fn app_write(&mut self, data: &[u8]) {
        if let Some(p) = &self.pty {
            p.borrow_mut().send(data);
            return;
        }
        for &b in data {
            self.write_byte(b);
        }
    }

    // Raw byte stream. Ctrl-D gives a zero-byte read. Keep bytes following
    // it for the next command. No user pointer survives a blocked read.
    pub(crate) fn app_read(&mut self) -> Option<Result<Option<u8>>> {
        if self.raw && self.complete {
            let b = (self.filled != 0).then_some(self.line[0]);
            self.set_raw(true);
            return Some(Ok(b));
        }
        let mut budget = usize::MAX;
        self.next_input(&mut budget)
    }
    fn next_input(&mut self, budget: &mut usize) -> Option<Result<Option<u8>>> {
        *budget = budget.checked_sub(1)?;
        if let Some(p) = &self.pty {
            return p.borrow_mut().get().map(|b| Ok((b != 4).then_some(b)));
        }
        loop {
            if let Some(b) = self.keyboard.pending() {
                return Some(Ok(Some(b)));
            }
            match idle::pop()? {
                idle::Input::Serial(4) => return Some(Ok(None)),
                idle::Input::Serial(b'\n') if self.last_cr => self.last_cr = false,
                idle::Input::Serial(b) => {
                    self.last_cr = b == b'\r';
                    return Some(Ok(Some(if self.last_cr { b'\n' } else { b })));
                }
                idle::Input::Scan(code) => match self.keyboard.decode(code) {
                    Some(Key::Character(4)) => return Some(Ok(None)),
                    Some(Key::Character(b)) => return Some(Ok(Some(b))),
                    Some(Key::Enter) => return Some(Ok(Some(b'\n'))),
                    Some(Key::Backspace) => return Some(Ok(Some(8))),
                    None => (),
                },
                idle::Input::Mouse(_) | idle::Input::PointerLost => (),
                idle::Input::Overflow => return Some(Err("input overflow")),
            }
            *budget = budget.checked_sub(1)?;
        }
    }
    fn write_byte(&mut self, byte: u8) {
        if !crate::video::active() {
            self.vga.write_byte(byte);
        }
        if byte == b'\n' {
            self.serial.write_byte(b'\r');
        }
        self.serial.write_byte(byte);
    }

    fn put_char(&mut self, ch: char) {
        match ch {
            '\n' | ' '..='~' => self.write_byte(ch as u8),
            ch if ch.is_control() => self.write_byte(b'?'),
            _ => {
                self.app_write(ch.encode_utf8(&mut [0; 4]).as_bytes());
            }
        }
    }

    fn bytes(&mut self, text: &[u8]) {
        self.write_str(core::str::from_utf8(text).unwrap_or("[not UTF-8]\n"));
    }

    fn write_str(&mut self, text: &str) {
        for (i, ch) in text.chars().enumerate() {
            if i % 128 == 127 {
                tasks::checkpoint();
            }
            self.put_char(ch);
        }
    }

    fn number(&mut self, value: u64) {
        if value >= 10 {
            self.number(value / 10);
        }
        self.write_byte(b'0' + (value % 10) as u8);
    }

    fn clear(&mut self) {
        self.vga.clear();
        self.serial.write_str("\x1b[2J\x1b[H");
    }

    fn error(&mut self, msg: &str) {
        self.write_str("error: ");
        self.write_str(msg);
        self.write_byte(b'\n');
    }

    fn read_line<'b>(
        &mut self,
        buf: &'b mut [u8],
        mut volume: Option<&mut Volume<Disk>>,
        mut editing: Option<(&mut Editor<'_>, &[u8], &mut Autosave)>,
    ) -> &'b [u8] {
        let editor_mode = editing.is_some();
        let mut length = 0usize;
        let mut displayed = 0usize;
        let mut invalid = false;
        let mut escape = 0;
        loop {
            if let (Some((doc, path, timer)), Some(fs)) = (editing.as_mut(), volume.as_deref_mut())
            {
                if doc.pending && idle::now() >= timer.due {
                    let before = idle::now();
                    self.write_byte(b'\n');
                    match doc.snapshot(fs, path) {
                        Ok(key) => {
                            self.write_str("recovery #");
                            self.number(key);
                            self.write_str(" on disk, original unchanged; ms=");
                            self.number((idle::now() - before) * idle::TICK_MS);
                            self.write_byte(b'\n');
                        }
                        Err(e) => self.error(e),
                    }
                    timer.first = idle::now();
                    timer.due = timer.first + 500;
                    self.write_str("edit> ");
                    self.bytes(&buf[..displayed]);
                }
            }
            if length % 64 == 63 {
                tasks::checkpoint();
            }
            let key = match self
                .keyboard
                .pending()
                .map(idle::Input::Serial)
                .or_else(idle::pop)
            {
                Some(idle::Input::Serial(b)) => {
                    let skip = self.last_cr && b == b'\n';
                    self.last_cr = b == b'\r';
                    if skip {
                        continue;
                    }
                    match Key::from_serial(b).or({
                        if matches!(b, 6 | 19 | 27) {
                            Some(Key::Character(b))
                        } else {
                            None
                        }
                    }) {
                        Some(k) => Some(k),
                        None => {
                            invalid = true;
                            continue;
                        }
                    }
                }
                Some(idle::Input::Scan(code)) => self.keyboard.decode(code),
                Some(idle::Input::Mouse(_) | idle::Input::PointerLost) => continue,
                Some(idle::Input::Overflow) => {
                    invalid = true;
                    self.keyboard = Keyboard::new();
                    self.error("input queue overflow");
                    continue;
                }
                None => None,
            };
            match key {
                Some(Key::Character(27)) => escape = 1,
                Some(Key::Character(b)) if escape != 0 => {
                    escape = match (escape, b) {
                        (1, b'[') => 2,
                        (2, b'5' | b'6') => b,
                        (2, b'R' | b'E') => {
                            self.write_str(if b == b'R' { "[RU] " } else { "[EN] " });
                            0
                        }
                        (b'5' | b'6', b'~') if editor_mode && length == 0 && !invalid => {
                            self.write_byte(b'\n');
                            return if escape == b'5' { b":b" } else { b":n" };
                        }
                        _ => 0,
                    };
                }
                Some(Key::Character(6 | 19)) if editor_mode && length == 0 && !invalid => {
                    if matches!(key, Some(Key::Character(19))) {
                        self.write_byte(b'\n');
                        return b":w";
                    }
                    buf[..3].copy_from_slice(b":/ ");
                    length = 3;
                    displayed = 3;
                    self.write_str(":/ ");
                }
                Some(Key::Character(b)) if length < buf.len() => {
                    buf[length] = b;
                    length += 1;
                    // Hold an incomplete serial UTF-8 character until the last byte.
                    match core::str::from_utf8(&buf[displayed..length]) {
                        Ok(s) => {
                            let ch = s.chars().next().unwrap();
                            if ch.is_control() {
                                invalid = true;
                            } else {
                                self.put_char(ch);
                            }
                            displayed = length;
                        }
                        Err(e) if e.error_len().is_some() => invalid = true,
                        Err(_) => (),
                    }
                }
                Some(Key::Character(_)) => invalid = true,
                Some(Key::Backspace) if length > 0 => {
                    if displayed != length {
                        length = displayed;
                        continue;
                    }
                    length -= 1;
                    while length > 0 && buf[length] & 0xc0 == 0x80 {
                        length -= 1;
                    }
                    displayed = length;
                    self.vga.backspace();
                    self.serial.write_str("\x08 \x08");
                }
                Some(Key::Backspace) => (),
                Some(Key::Enter) => {
                    self.write_byte(b'\n');
                    if !invalid && displayed == length {
                        return &buf[..length];
                    }
                    self.error("line discarded (printable UTF-8 only, up to 512 bytes)");
                    invalid = false;
                    length = 0;
                    displayed = 0;
                    self.write_str("retry> ");
                }
                None => {
                    if self.editing.is_some() {
                        if let Some(fs) = volume.as_deref_mut() {
                            if tasks::apps::editor_step(fs, self) {
                                continue;
                            }
                        }
                    }
                    tasks::service(u64::MAX, volume.as_deref_mut(), false);
                    monitor::notices(self);
                }
            }
        }
    }
}

pub fn run(vga: &mut VgaText, serial: &Serial, disk: Result<Disk>) -> ! {
    let status = match &disk {
        Ok(d) => d.status(),
        Err(e) => *e,
    };
    let c = &mut Console {
        pty: None,
        vga,
        serial,
        keyboard: Keyboard::new(),
        last_cr: false,
        root: 0,
        foreground: 0,
        raw: false,
        line: [0; 1024],
        filled: 0,
        taken: 0,
        complete: false,
        disk_status: status,
        editing: None,
    };
    if disk.is_ok() {
        c.write_str(status);
    }
    let mut launch_desktop = crate::video::mode().is_some();
    if crate::live::mode() != 0 {
        c.write_str("Live: RAM changes are temporary. Type hw for COM1 report, usb for devices.\n");
        if crate::live::mode() == 1 && !launch_desktop {
            c.write_str("VBE failed: text console / COM1\n");
        }
        if let Err(e) = crate::usb::ready() {
            c.write_str("USB unavailable: ");
            c.write_str(e);
            c.write_str("; console via PS/2 or COM1\n");
            launch_desktop = false;
        }
    }
    let mut volume = disk.and_then(Volume::mount).and_then(crate::install::data);
    match &volume {
        Ok(v) if v.recovered => c.write_str("RustFS: warning, only one valid journal bank\n"),
        Ok(_) => c.write_str("RustFS mounted on /\n"),
        Err(_) if crate::live::mode() == 3 => c.write_str("Live diagnostics: no automount\n"),
        Err(e) => {
            c.write_str("\nRustFS unavailable: ");
            c.write_str(e);
            c.write_byte(b'\n');
        }
    }

    let mut line = [0; COMMAND_BUFFER_SIZE];
    if let Some(fs) = volume.as_mut().ok().filter(|_| !crate::install::rescue()) {
        if fs.point(0, &mut [0; 1024]).is_ok() {
            c.write_str("Documents available: recover (desktop Alt+R)\n");
        }
        if launch_desktop {
            if let Err(e) = tasks::apps::run(fs, c, b"/bin/startx") {
                c.error(e)
            }
        }
        if let Err(e) = tasks::apps::run(fs, c, b"/bin/sh") {
            if e == "program not found" {
                c.write_str("/bin/sh absent, using built-in console\n");
            } else {
                c.error(e)
            }
        }
    }
    c.write_str("\nRustOS rescue. Type 'help' or 'shell'.\n\n");
    loop {
        monitor::notices(c);
        c.write_str("rustos$ ");
        let input = c.read_line(&mut line, volume.as_mut().ok(), None);
        if let Err(e) = execute(c, trim(input), status, &mut volume) {
            c.error(e);
        }
    }
}

fn trim(s: &[u8]) -> &[u8] {
    s.trim_ascii()
}

fn split(s: &[u8]) -> (&[u8], &[u8]) {
    let end = s
        .iter()
        .position(u8::is_ascii_whitespace)
        .unwrap_or(s.len());
    (&s[..end], s[end..].trim_ascii_start())
}

fn required(path: &[u8]) -> Result<&[u8]> {
    if path.is_empty() {
        Err("path required")
    } else {
        Ok(path)
    }
}

fn memory_status(c: &mut Console, verbose: bool) {
    // Fit the full report on an 80x25 display without clearing serial history.
    if verbose {
        c.vga.clear();
    }
    let st = memory::stats();
    let m = st.info;
    let used = m.managed - st.free;
    let reserved = m.low + m.partial + st.image as u64;
    let mut item = |label: &str, n: u64, unit: &str| {
        c.write_str(label);
        c.number(n);
        c.write_str(unit);
        c.write_byte(b'\n');
    };
    item("BIOS usable RAM: ", m.usable / 1024, " KiB");
    item("Free: ", st.free as u64 * 4, " KiB");
    item(
        "Kernel image + stacks + busy frames: ",
        (st.image / 1024 + 192 + 48 + 32 + 4 * used) as u64,
        " KiB",
    );
    item(
        "Used incl. low reserve: ",
        (reserved + used as u64 * 4096).div_ceil(1024),
        " KiB",
    );
    if !verbose {
        if m.high != 0 {
            item("Above 4 GiB excluded: ", m.high, " B");
        }
        return;
    }
    item(
        "Reserved/gaps below last low RAM: ",
        m.low_top - (m.usable - m.high),
        " B",
    );
    item("Low reserve: ", m.low, " B");
    item("Partial pages excluded: ", m.partial, " B");
    item("Above 4 GiB excluded: ", m.high, " B");
    item("Managed: ", m.managed as u64, " pages");
    item("Free frames: ", st.free as u64, " pages");
    item("Busy frames: ", used as u64, " pages");
    item("Peak busy: ", st.peak as u64, " pages");
    item("Frame metadata: ", m.meta_pages as u64 * 4, " KiB");
    item("Page tables: ", st.tables as u64 * 4, " KiB");
    item("Heap committed: ", st.heap_pages as u64 * 4, " KiB");
    item("Heap live: ", st.heap_bytes as u64, " B");
    item("Heap reusable slots: ", st.slack as u64, " B");
    item(
        "Heap overhead + rounding: ",
        (st.heap_pages * 4096 - st.heap_bytes - st.slack) as u64,
        " B",
    );
    item("Heap peak live: ", st.heap_peak as u64, " B");
    item(
        "Heap peak committed: ",
        st.heap_peak_pages as u64 * 4,
        " KiB",
    );
    item("Kernel image incl. BSS: ", st.image as u64 / 1024, " KiB");
    item(
        "Stack high water (low): ",
        memory::stack_peak() as u64,
        " B",
    );
    item(
        "Mapped device memory: ",
        (4096 + st.mmio) as u64 / 1024,
        " KiB MMIO",
    );
    c.write_str(if st.nx {
        "WP on, NX on\n"
    } else {
        "WP on, NX unavailable\n"
    });
}

fn execute(
    c: &mut Console,
    line: &[u8],
    status: &str,
    volume: &mut Result<Volume<Disk>>,
) -> Result<()> {
    let (cmd, args) = split(line);
    match cmd {
        b"" => (),
        b"help" => c.write_str(
            "help  clear  ascii  mem [-v]  memtest  disk  df  cpu  hw  usb  recover  reboot\n\
             pwd  ls [path]  cd [dir]  mkdir dir  rmdir dir\n\
             touch file  cat file  edit file  mv old new  rm file\n\
             echo text > file   echo text >> file\n\
             write file text    append file text\n\
             ps  top [-1]  tasks help  tasks demo  wait PID\n\
             kill [-9] PID  stop PID  cont PID  wake PID\n\
             PATH=/bin: hello [args]  count [file]  copy source dest\n",
        ),
        b"ps" | b"top" | b"tasks" | b"kill" | b"wait" | b"stop" | b"cont" | b"wake" => {
            monitor::command(c, cmd, args, volume.as_mut().ok())?
        }
        b"clear" => c.clear(),
        b"ascii" => c.write_str("  /\\_/\\\n ( o.o )  rust-os\n  > ^ <\n"),
        b"mem" => match args {
            b"" => memory_status(c, false),
            b"-v" => memory_status(c, true),
            _ => return Err("usage: mem [-v]"),
        },
        b"memtest" if args.is_empty() => {
            memory::self_test()?;
            c.write_str("PASS 4096 allocations, 8 spaces, DMA, OOM rollback, no leaks\n");
        }
        #[cfg(feature = "memory-test")]
        b"memlimit" => memory::limit(if args == b"off" {
            None
        } else {
            Some(number(args)?)
        }),
        #[cfg(feature = "memory-test")]
        b"memfault" => memory::fault_test(args)?,
        b"disk" => c.write_str(status),
        b"hw" => crate::hardware::report(c, args, volume.as_ref().ok().map(|v| v.version()))?,
        b"install" => crate::install::command(c, volume.as_mut().ok(), args, false)?,
        b"usb" => crate::usb::command(c, volume.as_mut().ok(), args)?,
        b"reboot" if args.is_empty() => {
            c.write_str("Rebooting...\n");
            unsafe {
                outb(0x64, 0xfe);
            }
        }
        b"echo" if !args.contains(&b'>') => {
            c.bytes(args);
            c.write_byte(b'\n');
        }
        _ => {
            let fs = volume.as_mut().map_err(|e| *e)?;
            match cmd {
                b"shell" => {
                    tasks::apps::run(fs, c, b"/bin/sh")?;
                }
                b"df" => {
                    let (total, free, nodes) = fs.space()?;
                    c.write_str("RustFS v");
                    c.number(fs.version());
                    c.write_str(" | blocks (512 B): ");
                    c.number(total);
                    c.write_str(" total, ");
                    c.number(total - free);
                    c.write_str(" used, ");
                    c.number(free);
                    c.write_str(" free | entries: ");
                    c.number(nodes);
                    c.write_byte(b'\n');
                }
                b"pwd" => {
                    fs.pwd(|s| c.bytes(s))?;
                    c.write_byte(b'\n');
                }
                b"ls" => fs.ls(args, |name, dir, size| {
                    c.bytes(name);
                    if dir {
                        c.write_str("/\n");
                    } else {
                        c.write_str("  ");
                        c.number(size as u64);
                        c.write_str(" B\n");
                    }
                })?,
                b"cd" => fs.cd(args)?,
                b"mkdir" => fs.mkdir(required(args)?)?,
                b"touch" => fs.touch(required(args)?)?,
                b"cat" => cat(c, fs, required(args)?)?,
                b"rm" | b"rmdir" => fs.remove(required(args)?, cmd == b"rmdir")?,
                b"mv" => {
                    let (from, to) = split(args);
                    fs.rename(required(from)?, required(to)?)?;
                }
                b"echo" | b"write" | b"append" => {
                    let (path, text, append) = if cmd == b"echo" {
                        let pos = args.iter().position(|&b| b == b'>').unwrap();
                        let append = args[pos..].starts_with(b">>");
                        (
                            trim(&args[pos + 1 + append as usize..]),
                            trim(&args[..pos]),
                            append,
                        )
                    } else {
                        let (path, text) = split(args);
                        (path, text, cmd == b"append")
                    };
                    let mut line = [0; COMMAND_BUFFER_SIZE + 1];
                    line[..text.len()].copy_from_slice(text);
                    line[text.len()] = b'\n';
                    let path = required(path)?;
                    if append {
                        fs.append(path, &line[..=text.len()])?;
                    } else {
                        fs.write(path, &line[..=text.len()])?;
                    }
                }
                b"edit" => edit(c, fs, required(args)?)?,
                b"recover" => recover(c, fs, args)?,
                b"cpu" => crate::smp::report_user(c),
                _ => {
                    use core::fmt::Write;
                    let (pid, code) = tasks::apps::run(fs, c, line)?;
                    monitor::notices(c);
                    let _ = writeln!(c, "PID {} exit {}", pid, code);
                }
            }
        }
    }
    Ok(())
}

fn cat(c: &mut Console, fs: &mut Volume<Disk>, path: &[u8]) -> Result<()> {
    // A code point may straddle a sector boundary.
    let mut utf8 = [0; 4];
    let mut n = 0;
    fs.read(path, |part| {
        for &b in part {
            if n == 0 && b.is_ascii() {
                c.put_char(b as char);
                continue;
            }
            utf8[n] = b;
            n += 1;
            match core::str::from_utf8(&utf8[..n]) {
                Ok(s) => {
                    c.write_str(s);
                    n = 0;
                }
                Err(e) if e.error_len().is_none() && n < 4 => (),
                Err(_) => return Err("not UTF-8"),
            }
        }
        Ok(())
    })?;
    if n == 0 {
        Ok(())
    } else {
        Err("incomplete UTF-8")
    }
}

fn number(s: &[u8]) -> Result<usize> {
    core::str::from_utf8(s)
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .ok_or("expected line number")
}

fn recover(c: &mut Console, fs: &mut Volume<Disk>, args: &[u8]) -> Result<()> {
    let (action, args) = split(args);
    let mut buf = [0; 1024];
    if action.is_empty() || action == b"list" {
        for i in 0.. {
            match fs.point(i, &mut buf) {
                Ok((key, len, n, pin)) => {
                    c.write_str("#");
                    c.number(key);
                    c.write_str(" ");
                    c.bytes(&buf[..n]);
                    c.write_str(" ");
                    c.number(len as u64);
                    c.write_str(if pin {
                        " B pinned\n"
                    } else {
                        " B independent\n"
                    })
                }
                Err(crate::fs::MISSING) => {
                    if i == 0 {
                        c.write_str("No recovery points\n")
                    }
                    break;
                }
                Err(e) => return Err(e),
            }
        }
        c.write_str("recover view ID [offset] | recover copy ID NEW | recover drop ID yes | leave for later: no action\n");
        return Ok(());
    }
    let (key, dest) = split(args);
    let key = number(key)? as u64;
    match action {
        b"view" => {
            let n = fs.preview(
                key,
                if dest.is_empty() || dest == b"0" {
                    0
                } else {
                    number(dest)?
                },
                &mut buf,
            )?;
            for b in &mut buf[..n] {
                if *b < 32 && !matches!(*b, b'\n' | b'\t') {
                    *b = b'.'
                }
            }
            c.bytes(&buf[..n]);
            c.write_byte(b'\n')
        }
        b"copy" => fs.restore(key, required(dest)?)?,
        b"drop" if dest == b"yes" => fs.discard_point(key)?,
        _ => return Err("use recover for help; deletion requires yes"),
    }
    Ok(())
}
#[derive(Default)]
struct Autosave {
    first: u64,
    due: u64,
}
fn edit(c: &mut Console, fs: &mut Volume<Disk>, path: &[u8]) -> Result<()> {
    let mut pending = Buffer::<u8, { editor::PENDING }>::filled(0)?;
    let mut timer = Autosave::default();
    let mut doc = Editor::open(fs, path, &mut pending[..])?;
    let mut input = [0; COMMAND_BUFFER_SIZE];
    let mut page = Buffer::<u8, { editor::PAGE }>::filled(0)?;
    let mut current = FIRST;
    let mut next = FIRST;
    let mut history = [FIRST; 64];
    let mut depth = 0;
    let mut show = true;
    c.write_str("edit: type to append, :p [N] show, :n next, :b back\n");
    c.write_str("PgUp/PgDn pages, Ctrl-F or :/ TEXT find from page, Ctrl-S save\n");
    c.write_str(":r N text replace, :i N text insert, :d N delete, :: literal colon\n");
    c.write_str(":mem RAM, :info position, :w save, :wq save & exit, :q quit, :q! discard\n");
    loop {
        if show {
            let (len, after) = match doc.page(fs, current, &mut page) {
                Ok(result) => result,
                Err(e) => {
                    // A bad page must not throw away unsaved edits.
                    c.error(e);
                    show = false;
                    next = current;
                    continue;
                }
            };
            for (i, line) in page[..len].split_inclusive(|&b| b == b'\n').enumerate() {
                c.number((current.line + i) as u64);
                c.write_str(" | ");
                c.bytes(line);
            }
            if len != 0 && page[len - 1] != b'\n' {
                c.write_byte(b'\n');
            }
            next = after;
            if next.offset < doc.length {
                c.write_str("-- more (:n) --\n");
            }
            show = false;
        }
        c.write_str("edit> ");
        let line = c.read_line(&mut input, Some(fs), Some((&mut doc, path, &mut timer)));
        let (op, args) = split(line);
        match line {
            b":q!" => return doc.discard(fs),
            b":q" if !doc.dirty => return doc.discard(fs),
            b":q" => c.error("unsaved changes, use :wq or :q!"),
            b":mem" => memory_status(c, true),
            b":info" => {
                c.number(doc.length as u64);
                c.write_str(" B, page offset ");
                c.number(current.offset as u64);
                c.write_str(", line ");
                c.number(current.line as u64);
                c.write_str(", draft ");
                c.number(doc.spilled() as u64);
                c.write_str(" B on disk");
                if doc.dirty {
                    c.write_str(" (unsaved)");
                    if doc.point != 0 {
                        c.write_str(" recovery #");
                        c.number(doc.point)
                    }
                    if doc.pending {
                        c.write_str(" newer edits unprotected")
                    }
                }
                c.write_byte(b'\n');
            }
            b":w" | b":wq" => match tasks::measure_save(|| doc.save(fs, path)) {
                Ok(()) => {
                    c.write_str("saved\n");
                    if line == b":wq" {
                        return Ok(());
                    }
                }
                Err(e) => c.error(e),
            },
            b":n" => {
                if next.offset == current.offset {
                    match doc.page(fs, current, &mut page) {
                        Ok((_, pos)) => next = pos,
                        Err(e) => {
                            c.error(e);
                            continue;
                        }
                    }
                }
                if next.offset >= doc.length {
                    c.write_str("end of file\n");
                    continue;
                }
                if depth == history.len() {
                    history.rotate_left(1);
                    depth -= 1;
                }
                history[depth] = current;
                depth += 1;
                current = next;
                show = true;
            }
            b":b" => {
                if depth > 0 {
                    depth -= 1;
                    current = history[depth];
                } else {
                    current = FIRST;
                }
                show = true;
            }
            _ if op == b":/" => match doc.find(fs, current, args) {
                Ok(pos) => {
                    if depth == history.len() {
                        history.rotate_left(1);
                        depth -= 1;
                    }
                    history[depth] = current;
                    depth += 1;
                    current = pos;
                    show = true;
                }
                Err(e) => c.error(e),
            },
            b":p" => show = true,
            _ if op == b":p" || op == b":g" => match number(args).and_then(|n| doc.line(fs, n)) {
                Ok(pos) if pos.offset < doc.length || pos.line == 1 => {
                    current = pos;
                    depth = 0;
                    show = true;
                }
                Ok(_) => c.error("no such line"),
                Err(e) => c.error(e),
            },
            _ => {
                let first = !doc.pending;
                let mut reset = false;
                let change = if !line.starts_with(b":") || line.starts_with(b"::") {
                    doc.change(fs, b"append", 0, line.strip_prefix(b":").unwrap_or(line))
                } else if matches!(op, b":i" | b":r" | b":d") {
                    let (num, value) = split(args);
                    if op == b":d" && !value.is_empty() {
                        Err("usage: :d N")
                    } else {
                        number(num).and_then(|n| {
                            reset = n < current.line || (current.continued && n == current.line);
                            doc.change(fs, op, n, value)
                        })
                    }
                } else {
                    Err("unknown editor command")
                };
                if let Err(e) = change {
                    c.error(e);
                } else {
                    if first {
                        timer.first = idle::now()
                    }
                    timer.due = (idle::now() + 500).min(timer.first + 3000);
                    if reset {
                        current = FIRST;
                        depth = 0;
                    }
                    next = current;
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Key {
    Character(u8),
    Backspace,
    Enter,
}

impl Key {
    fn from_serial(byte: u8) -> Option<Self> {
        match byte {
            b'\r' | b'\n' => Some(Self::Enter),
            8 | 127 => Some(Self::Backspace),
            b' '..=b'~' | 0x80..=0xf4 => Some(Self::Character(byte)),
            _ => None,
        }
    }
}

struct Keyboard {
    shift: bool,
    ctrl: bool,
    extended: bool,
    ru: bool,
    seq: [u8; 8],
    pos: usize,
    n: usize,
}
impl Keyboard {
    const fn new() -> Self {
        Self {
            shift: false,
            ctrl: false,
            extended: false,
            ru: false,
            seq: [0; 8],
            pos: 0,
            n: 0,
        }
    }
    fn pending(&mut self) -> Option<u8> {
        if self.pos == self.n {
            return None;
        }
        let b = self.seq[self.pos];
        self.pos += 1;
        Some(b)
    }
    fn send(&mut self, s: &[u8]) -> Option<Key> {
        self.seq[..s.len()].copy_from_slice(s);
        self.n = s.len();
        self.pos = 0;
        self.pending().map(Key::Character)
    }
    fn decode(&mut self, k: u8) -> Option<Key> {
        if k == 0xe0 {
            self.extended = true;
            return None;
        }
        let ext = core::mem::take(&mut self.extended);
        let release = k & 128 != 0;
        let code = k & 127;
        if matches!(code, 0x2a | 0x36) {
            self.shift = !release;
            return None;
        }
        if code == 0x1d {
            self.ctrl = !release;
            return None;
        }
        if release {
            return None;
        }
        if ext {
            return self.send(match code {
                0x48 => b"\x1b[A",
                0x50 => b"\x1b[B",
                0x4b if self.ctrl => b"\x1b[1;5D",
                0x4d if self.ctrl => b"\x1b[1;5C",
                0x4b => b"\x1b[D",
                0x4d => b"\x1b[C",
                0x47 => b"\x1b[H",
                0x4f => b"\x1b[F",
                0x53 => b"\x1b[3~",
                0x49 => b"\x1b[5~",
                0x51 => b"\x1b[6~",
                _ => return None,
            });
        }
        if code == 0x3c {
            self.ru = !self.ru;
            return self.send(if self.ru { b"\x1b[R" } else { b"\x1b[E" });
        }
        if self.ctrl {
            if let Some(b @ b'a'..=b'z') = keymap(code, false) {
                return Some(Key::Character(b - 96));
            }
        }
        if self.ru {
            let ch = match code {
                0x29 => Some('ё'),
                0x10..=0x1b => "йцукенгшщзхъ".chars().nth((code - 0x10) as usize),
                0x1e..=0x28 => "фывапролджэ".chars().nth((code - 0x1e) as usize),
                0x2c..=0x34 => "ячсмитьбю".chars().nth((code - 0x2c) as usize),
                _ => None,
            };
            if let Some(mut ch) = ch {
                if self.shift {
                    ch = ch.to_uppercase().next().unwrap()
                }
                return self.send(ch.encode_utf8(&mut [0u8; 4]).as_bytes());
            }
        }
        match code {
            0x0e => Some(Key::Backspace),
            0x1c => Some(Key::Enter),
            0x01 => Some(Key::Character(27)),
            code => keymap(code, self.shift).map(Key::Character),
        }
    }
}

pub(crate) fn keymap(scancode: u8, shift: bool) -> Option<u8> {
    let normal = match scancode {
        0x02..=0x0a => {
            (if shift { b"!@#$%^&*(" } else { b"123456789" })[(scancode - 0x02) as usize]
        }
        0x0b => {
            if shift {
                b')'
            } else {
                b'0'
            }
        }
        0x2b => {
            if shift {
                b'|'
            } else {
                b'\\'
            }
        }
        0x29 => {
            if shift {
                b'~'
            } else {
                b'`'
            }
        }
        0x0c => {
            if shift {
                b'_'
            } else {
                b'-'
            }
        }
        0x0d => {
            if shift {
                b'+'
            } else {
                b'='
            }
        }
        0x10..=0x19 => b"qwertyuiop"[(scancode - 0x10) as usize],
        0x1e..=0x26 => b"asdfghjkl"[(scancode - 0x1e) as usize],
        0x2c..=0x32 => b"zxcvbnm"[(scancode - 0x2c) as usize],
        0x39 => b' ',
        0x33 => {
            if shift {
                b'<'
            } else {
                b','
            }
        }
        0x34 => {
            if shift {
                b'>'
            } else {
                b'.'
            }
        }
        0x35 => {
            if shift {
                b'?'
            } else {
                b'/'
            }
        }
        0x27 => {
            if shift {
                b':'
            } else {
                b';'
            }
        }
        0x28 => {
            if shift {
                b'"'
            } else {
                b'\''
            }
        }
        0x1a => {
            if shift {
                b'{'
            } else {
                b'['
            }
        }
        0x1b => {
            if shift {
                b'}'
            } else {
                b']'
            }
        }
        0x0f => b'\t',
        _ => return None,
    };

    if shift && normal.is_ascii_lowercase() {
        Some(normal - b'a' + b'A')
    } else {
        Some(normal)
    }
}

// Save canonical input AND foreground group per graphical terminal.
// Only the serialised supervisor continuation switches this state.
pub(crate) struct Pty {
    pub root: u32,
    pub foreground: u32,
    pub size: u64,
    raw: bool,
    line: [u8; 1024],
    filled: usize,
    taken: usize,
    complete: bool,
    input: Buffer<u8, 4096>,
    n: usize,
    pos: usize,
    output: Buffer<u8, 16384>,
    pub ready: usize,
}
impl Pty {
    pub fn new() -> Result<Self> {
        Ok(Self {
            root: 0,
            foreground: 0,
            size: 25 << 16 | 80,
            raw: true,
            line: [0; 1024],
            filled: 0,
            taken: 0,
            complete: false,
            input: Buffer::filled(0)?,
            n: 0,
            pos: 0,
            output: Buffer::filled(0)?,
            ready: 0,
        })
    }
    pub fn swap(&mut self, c: &mut Console) {
        use core::mem::swap;
        swap(&mut self.root, &mut c.root);
        swap(&mut self.foreground, &mut c.foreground);
        swap(&mut self.raw, &mut c.raw);
        swap(&mut self.line, &mut c.line);
        swap(&mut self.filled, &mut c.filled);
        swap(&mut self.taken, &mut c.taken);
        swap(&mut self.complete, &mut c.complete);
    }
    pub fn send(&mut self, b: &[u8]) -> usize {
        let n = b.len().min(self.output.len() - self.ready);
        self.output[self.ready..self.ready + n].copy_from_slice(&b[..n]);
        self.ready += n;
        n
    }
    pub fn drain(&mut self, b: &mut [u8]) -> usize {
        let n = self.ready.min(b.len());
        b[..n].copy_from_slice(&self.output[..n]);
        self.output.copy_within(n..self.ready, 0);
        self.ready -= n;
        n
    }
    pub fn feed(&mut self, b: &[u8]) -> bool {
        if self.n + b.len() > 4096 {
            return false;
        }
        for &c in b {
            self.input[(self.pos + self.n) % 4096] = c;
            self.n += 1
        }
        true
    }
    fn get(&mut self) -> Option<u8> {
        if self.n == 0 {
            return None;
        }
        self.n -= 1;
        let b = self.input[self.pos];
        self.pos = (self.pos + 1) % 4096;
        Some(b)
    }
}
