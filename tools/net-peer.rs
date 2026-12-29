//! Deterministic peer for one private QEMU socket LAN. No external traffic.
use std::{
    io::{Read, Write},
    net::TcpListener,
    os::unix::net::UnixStream,
    time::Duration,
};
const MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];
const GUEST: [u8; 6] = [0x52, 0x54, 0, 0x12, 0x34, 0x56];
const HOST: [u8; 4] = [10, 7, 0, 1];
const VM: [u8; 4] = [10, 7, 0, 2];
fn sum(b: &[u8]) -> u16 {
    let mut n: u32 = b
        .chunks(2)
        .map(|p| u16::from_be_bytes([p[0], *p.get(1).unwrap_or(&0)]) as u32)
        .sum();
    while n > 65535 {
        n = (n >> 16) + (n & 65535);
    }
    !(n as u16)
}
fn ether(proto: u16) -> Vec<u8> {
    let mut b = GUEST.to_vec();
    b.extend(MAC);
    b.extend(proto.to_be_bytes());
    b
}
fn ip(proto: u8, d: &[u8]) -> Vec<u8> {
    let mut h = vec![0x45, 0];
    h.extend((20 + d.len() as u16).to_be_bytes());
    h.extend([0, 1, 64, 0, 64, proto, 0, 0]);
    h.extend(HOST);
    h.extend(VM);
    let ck = sum(&h);
    h[10..12].copy_from_slice(&ck.to_be_bytes());
    let mut b = ether(0x800);
    b.extend(h);
    b.extend(d);
    b
}
fn tcp(port: u16, seq: u32, ack: u32, flags: u8, data: &[u8]) -> Vec<u8> {
    let mut h = port.to_be_bytes().to_vec();
    h.extend(8080u16.to_be_bytes());
    h.extend(seq.to_be_bytes());
    h.extend(ack.to_be_bytes());
    h.extend([80, flags, 16, 0, 0, 0, 0, 0]);
    h.extend(data);
    let mut pseudo = HOST.to_vec();
    pseudo.extend(VM);
    pseudo.extend([0, 6]);
    pseudo.extend((h.len() as u16).to_be_bytes());
    pseudo.extend(&h);
    h[16..18].copy_from_slice(&sum(&pseudo).to_be_bytes());
    ip(6, &h)
}
struct Wire(std::net::TcpStream);
impl Wire {
    fn send(&mut self, mut b: Vec<u8>) {
        b.resize(b.len().max(60), 0);
        self.0.write_all(&(b.len() as u32).to_be_bytes()).unwrap();
        self.0.write_all(&b).unwrap();
    }
    fn receive(&mut self, proto: u8) -> Vec<u8> {
        loop {
            let mut size = [0; 4];
            self.0.read_exact(&mut size).unwrap();
            let n = u32::from_be_bytes(size) as usize;
            assert!(n <= 2048);
            let mut b = vec![0; n];
            self.0.read_exact(&mut b).unwrap();
            if n >= 42 && b[12..14] == [8, 6] && b[20..22] == [0, 1] && b[38..42] == HOST {
                let mut a = ether(0x806);
                a.extend([0, 1, 8, 0, 6, 4, 0, 2]);
                a.extend(MAC);
                a.extend(HOST);
                a.extend(GUEST);
                a.extend(VM);
                self.send(a);
            }
            if n >= 42 && b[12..14] == [8, 0] && b[23] == proto && b[30..34] == HOST {
                b.truncate(14 + u16::from_be_bytes([b[16], b[17]]) as usize);
                return b.split_off(34);
            }
        }
    }
    fn connect(&mut self, p: u16) -> u32 {
        self.send(tcp(p, 500, 0, 2, &[]));
        loop {
            let syn = self.receive(6);
            if syn[13] & 18 != 18 {
                continue;
            }
            let ack = u32::from_be_bytes(syn[4..8].try_into().unwrap()).wrapping_add(1);
            self.send(tcp(p, 501, ack, 16, &[]));
            return ack;
        }
    }
}
fn main() {
    let args: Vec<_> = std::env::args().collect();
    if args.len() == 3 {
        let mut s = UnixStream::connect(&args[1]).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut buf = [0; 512];
        s.read(&mut buf).unwrap();
        writeln!(s, "{}", args[2]).unwrap();
        std::thread::sleep(Duration::from_millis(150));
        return;
    }
    let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    println!("{}", l.local_addr().unwrap().port());
    let mut w = Wire(l.accept().unwrap().0);
    w.0.set_read_timeout(Some(Duration::from_secs(25))).unwrap();
    w.0.set_nodelay(true).unwrap();
    assert_eq!(&w.receive(17)[8..], b"ready");
    for data in [b"one", b"two"] {
        let mut h = vec![0x1b, 0x58, 0x13, 0x88, 0, 11, 0, 0];
        h.extend(data);
        w.send(ip(17, &h));
    }
    let mut echo = vec![8, 0, 0, 0, 0, 1, 0, 3];
    let c = sum(&echo);
    echo[2..4].copy_from_slice(&c.to_be_bytes());
    w.send(ip(1, &echo));
    assert_eq!(w.receive(1)[0], 0);
    let ack = w.connect(6000);
    // Duplicate the out-of-order suffix, then close after the missing prefix.
    for _ in 0..2 {
        w.send(tcp(6000, 504, ack, 24, b"def"));
    }
    w.send(tcp(6000, 501, ack, 24, b"abc"));
    w.send(tcp(6000, 507, ack, 17, b""));
    let mut seen = 0;
    while seen < 2 {
        let b = w.receive(6);
        if &b[(b[12] >> 4) as usize * 4..] == b"ack" {
            assert_eq!(u32::from_be_bytes(b[4..8].try_into().unwrap()), ack);
            seen += 1; // deliberately lose the first acknowledgement
        }
    }
    w.send(tcp(6000, 508, ack.wrapping_add(4), 16, b""));
    let ack = w.connect(6001);
    loop {
        let b = w.receive(6);
        if b[2..4] == 6001u16.to_be_bytes() && b.len() > (b[12] >> 4) as usize * 4 {
            break;
        }
    }
    std::thread::sleep(Duration::from_millis(250));
    w.send(tcp(6001, 501, ack, 20, b""));
    println!("PASS echo, duplicate, reordering, retransmit, short writes, backpressure and reset");
    // Keep carrier until the guest closes.
    let mut tmp = [0; 128];
    while let Ok(1..) = w.0.read(&mut tmp) {}
}
