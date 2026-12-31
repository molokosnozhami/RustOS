#![no_std]
extern crate alloc;
#[cfg(test_ca)]
use webpki_roots as _;
#[path = "../../rustos.rs"]
mod os;
use alloc::{boxed::Box, sync::Arc, vec, vec::Vec};
use core::{
    alloc::{GlobalAlloc, Layout},
    cell::UnsafeCell,
    ptr::NonNull,
    time::Duration,
};
use rustls::{
    client::UnbufferedClientConnection,
    pki_types::{ServerName, UnixTime},
    time_provider::TimeProvider,
    unbuffered::ConnectionState as State,
    CertificateError as Cert, ClientConfig, Error, RootCertStore,
};

// Single-threaded RustOS user process. Reserve a bounded, reusable heap
// on the first TLS request, never from the C stack or the GUI surface.
struct Arena(UnsafeCell<linked_list_allocator::Heap>);
unsafe impl Sync for Arena {}
unsafe impl GlobalAlloc for Arena {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        (*self.0.get())
            .allocate_first_fit(l)
            .map_or(core::ptr::null_mut(), NonNull::as_ptr)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        (*self.0.get()).deallocate(NonNull::new_unchecked(p), l)
    }
}
#[global_allocator]
static HEAP: Arena = Arena(UnsafeCell::new(linked_list_allocator::Heap::empty()));
#[derive(Debug)]
struct Clock;
impl TimeProvider for Clock {
    fn current_time(&self) -> Option<UnixTime> {
        let now = u64::try_from(os::realtime_utc()).ok()?;
        Some(UnixTime::since_unix_epoch(Duration::from_secs(now)))
    }
}
// Negative values correspond to sdk/http.h.
const CLOCK: i32 = -307;
const RANDOM: i32 = -308;
const ROOTS: i32 = -309;
const NAME: i32 = -310;
const DATE: i32 = -311;
const FUTURE: i32 = -315;
const CHAIN: i32 = -312;
const PROTOCOL: i32 = -313;
fn classify(error: Error) -> i32 {
    match error {
        Error::FailedToGetCurrentTime => CLOCK,
        Error::FailedToGetRandomBytes => RANDOM,
        Error::InvalidCertificate(Cert::NotValidForName | Cert::NotValidForNameContext { .. }) => {
            NAME
        }
        Error::InvalidCertificate(Cert::Expired | Cert::ExpiredContext { .. }) => DATE,
        Error::InvalidCertificate(Cert::NotValidYet | Cert::NotValidYetContext { .. }) => FUTURE,
        Error::InvalidCertificate(_) | Error::NoCertificatesPresented => CHAIN,
        _ => PROTOCOL,
    }
}
extern "C" {
    fn tls_net(fd: i32, p: *mut u8, n: usize, send: i32, until: i64) -> i32;
}
struct Session {
    conn: UnbufferedClientConnection,
    fd: i32,
    input: Vec<u8>,
    used: usize,
    out: Vec<u8>,
    pending: Vec<u8>,
    off: usize,
}
fn send_all(fd: i32, mut b: &[u8], until: i64) -> Result<(), i32> {
    while !b.is_empty() {
        let n = unsafe { tls_net(fd, b.as_ptr() as *mut u8, b.len(), 1, until) };
        if n <= 0 {
            return Err(if n == 0 { -32 } else { n });
        }
        b = &b[n as usize..];
    }
    Ok(())
}
impl Session {
    fn new(fd: i32, host: &str) -> Result<Self, i32> {
        Clock.current_time().ok_or(CLOCK)?;
        let mut check = [0; 1];
        if os::random_bytes(&mut check) != 1 {
            return Err(RANDOM);
        }
        let name = ServerName::try_from(host).map_err(|_| NAME)?.to_owned();
        let mut roots = RootCertStore::empty();
        #[cfg(not(test_ca))]
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        #[cfg(test_ca)]
        roots
            .add(rustls::pki_types::CertificateDer::from(
                &include_bytes!(env!("RUSTOS_TLS_TEST_CA"))[..],
            ))
            .map_err(|_| ROOTS)?;
        if roots.is_empty() {
            return Err(ROOTS);
        }
        let cfg = ClientConfig::builder_with_details(
            Arc::new(rustls::crypto::ring::default_provider()),
            Arc::new(Clock),
        )
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(classify)?
        .with_root_certificates(roots)
        .with_no_client_auth();
        let conn = UnbufferedClientConnection::new(Arc::new(cfg), name).map_err(classify)?;
        Ok(Self {
            fd,
            conn,
            input: vec![0; 128 * 1024],
            used: 0,
            out: vec![0; 32768],
            pending: Vec::new(),
            off: 0,
        })
    }
    fn pump(&mut self, write: Option<&[u8]>, until: i64) -> Result<i32, i32> {
        loop {
            if os::time_ms() >= until as u64 {
                return Err(-110);
            }
            let step = self.conn.process_tls_records(&mut self.input[..self.used]);
            let mut drop_n = step.discard;
            let mut receive = false;
            let mut finished = None;
            match step.state.map_err(classify)? {
                State::EncodeTlsData(mut a) => {
                    let n = a.encode(&mut self.out).map_err(|_| PROTOCOL)?;
                    send_all(self.fd, &self.out[..n], until)?;
                }
                State::TransmitTlsData(a) => a.done(),
                State::BlockedHandshake => receive = true,
                State::WriteTraffic(mut a) => {
                    if let Some(bytes) = write {
                        let n = a.encrypt(bytes, &mut self.out).map_err(|_| PROTOCOL)?;
                        send_all(self.fd, &self.out[..n], until)?;
                        finished = Some(bytes.len() as i32);
                    } else {
                        receive = true
                    }
                }
                State::ReadTraffic(mut a) => {
                    if write.is_some() {
                        return Err(PROTOCOL);
                    }
                    let record = a.next_record().ok_or(PROTOCOL)?.map_err(classify)?;
                    drop_n += record.discard;
                    self.pending.extend_from_slice(record.payload);
                    if !self.pending.is_empty() {
                        finished = Some(1)
                    }
                }
                State::PeerClosed | State::Closed => {
                    return if write.is_some() {
                        Err(PROTOCOL)
                    } else {
                        Ok(0)
                    }
                }
                _ => return Err(PROTOCOL),
            }
            self.input.copy_within(drop_n..self.used, 0);
            self.used -= drop_n;
            if let Some(n) = finished {
                return Ok(n);
            }
            if receive {
                let buf = &mut self.input[self.used..];
                if buf.is_empty() {
                    return Err(PROTOCOL);
                }
                let n = unsafe { tls_net(self.fd, buf.as_mut_ptr(), buf.len(), 0, until) };
                if n <= 0 {
                    return Err(if n == 0 { -304 } else { n });
                }
                self.used += n as usize;
            }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn tls_new(
    slot: *mut *mut core::ffi::c_void,
    fd: i32,
    p: *const u8,
    n: usize,
) -> i32 {
    if (*HEAP.0.get()).bottom().is_null() {
        let addr = os::pages(256);
        if addr < 0 {
            return addr as i32;
        }
        (*HEAP.0.get()).init(addr as *mut u8, 256 * 4096);
    }
    let Ok(host) = core::str::from_utf8(core::slice::from_raw_parts(p, n)) else {
        return NAME;
    };
    match Session::new(fd, host) {
        Ok(s) => {
            *slot = Box::into_raw(Box::new(s)).cast();
            0
        }
        Err(e) => e,
    }
}
#[no_mangle]
pub unsafe extern "C" fn tls_free(s: *mut core::ffi::c_void) {
    drop(Box::from_raw(s.cast::<Session>()));
}
#[no_mangle]
pub unsafe extern "C" fn tls_write(
    s: *mut core::ffi::c_void,
    p: *const u8,
    n: usize,
    until: i64,
) -> i32 {
    let s = &mut *s.cast::<Session>();
    s.pump(Some(core::slice::from_raw_parts(p, n)), until)
        .unwrap_or_else(|e| e)
}
#[no_mangle]
pub unsafe extern "C" fn tls_read(
    s: *mut core::ffi::c_void,
    p: *mut u8,
    n: usize,
    until: i64,
) -> i32 {
    let s = &mut *s.cast::<Session>();
    if s.pending.is_empty() {
        match s.pump(None, until) {
            Ok(0) => return 0,
            Err(e) => return e,
            _ => {}
        }
    }
    let data = &s.pending[s.off..];
    let len = n.min(data.len());
    core::ptr::copy_nonoverlapping(data.as_ptr(), p, len);
    s.off += len;
    if s.off == s.pending.len() {
        s.pending.clear();
        s.off = 0
    }
    len as i32
}

// Keep the distribution terms with the public trust anchors in /bin/net.
#[no_mangle]
pub static RUSTOS_CA_LICENSE: [u8; include_bytes!("../CCADB-LICENSE").len()] =
    *include_bytes!("../CCADB-LICENSE");
