//! Test fixture only. Both listeners are loopback-only. No forwarding.
use std::{
    io::{self, Read, Write},
    net::{TcpListener, TcpStream, UdpSocket},
    thread,
    time::Duration,
};
const HELLO: &str = "Привет из RustOS!\n";
const BINARY: usize = 131_103;
fn data() -> Vec<u8> {
    (0..BINARY).map(|i| (i % 251) as u8).collect()
}
fn reply(mut s: TcpStream) -> io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut req = vec![];
    while !req.ends_with(b"\r\n\r\n") && req.len() < 8192 {
        let mut b = [0];
        s.read_exact(&mut b)?;
        req.push(b[0]);
    }
    let req = String::from_utf8_lossy(&req);
    let path = req.split_whitespace().nth(1).unwrap_or("/");
    let length = |s: &mut TcpStream, n: usize| {
        write!(
            s,
            "HTTP/1.1 200 OK\r\nContent-Length: {n}\r\nConnection: close\r\n\r\n"
        )
    };
    match path {
        "/" | "/hello" | "/delayed" => {
            if path == "/delayed" {
                thread::sleep(Duration::from_secs(5));
            }
            length(&mut s, HELLO.len())?;
            s.write_all(HELLO.as_bytes())
        }
        "/eof" => write!(s, "HTTP/1.0 200 OK\r\n\r\n{HELLO}"),
        "/chunk" => {
            let b = HELLO.as_bytes();
            s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")?;
            for q in b.chunks(3) {
                write!(s, "{:x};ok\r\n", q.len())?;
                s.write_all(q)?;
                s.write_all(b"\r\n")?;
            }
            s.write_all(b"0\r\nExtra: ok\r\n\r\n")
        }
        "/fragment" | "/go" | "/loop" | "/secure" => {
            let loc = match path {
                "/fragment" => "/go#chapter",
                "/loop" => "/loop",
                "/secure" => "https://local.test/",
                _ => "/chunk",
            };
            write!(
                s,
                "HTTP/1.1 302 Found\r\nLocation: {loc}\r\nContent-Length: 0\r\n\r\n"
            )
        }
        "/short" => {
            length(&mut s, 1000)?;
            s.write_all(b"short")
        }
        "/bad204" => s.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 1000\r\n\r\n"),
        "/bad" => s.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
        ),
        "/bin" | "/slow" => {
            length(&mut s, BINARY)?;
            for q in data().chunks(4096) {
                s.write_all(q)?;
                if path == "/slow" {
                    thread::sleep(Duration::from_millis(180));
                }
            }
            Ok(())
        }
        "/large" | "/huge" | "/fill" => {
            let n = (match path {
                "/huge" => 513,
                "/fill" => 9,
                _ => 17,
            }) * 1024
                * 1024;
            length(&mut s, n)?;
            for _ in 0..n / 32768 {
                s.write_all(&[0x5a; 32768])?;
            }
            Ok(())
        }
        _ => s.write_all(b"HTTP/1.1 404 Missing\r\nContent-Length: 0\r\n\r\n"),
    }
}
fn dns(udp: UdpSocket) -> io::Result<()> {
    let mut q = [0; 512];
    loop {
        let (n, addr) = udp.recv_from(&mut q)?;
        if n < 18 || q[12] as usize > n - 17 {
            continue;
        }
        let name = &q[13..13 + q[12] as usize];
        if name == b"silent" {
            continue;
        }
        let mut b = q[..n].to_vec();
        b[2] = 0x81;
        b[3] = 0x80;
        match name {
            b"missing" => b[3] |= 3,
            b"cut" => b[2] |= 2,
            b"cycle" => {
                b[7] = 1;
                b.extend([192, 12, 0, 5, 0, 1, 0, 0, 0, 5, 0, 2, 192, 12]);
            }
            b"invalid" => {
                b[7] = 1;
                b.extend([255, 255]);
            }
            _ => {
                b[7] = 3;
                b.extend([192, 12, 0, 5, 0, 1, 0, 0, 0, 15, 0, 7]);
                let offset = b.len() as u8;
                b.extend([4, b'h', b'o', b's', b't', 192, 13 + q[12]]);
                for last in [2, 3] {
                    b.extend([192, offset, 0, 1, 0, 1, 0, 0, 0, 30, 0, 4, 10, 0, 2, last]);
                }
                let mut wrong = b.clone();
                wrong[0] ^= 1;
                udp.send_to(&wrong, addr)?;
            }
        }
        udp.send_to(&b, addr)?;
    }
}
fn main() -> io::Result<()> {
    let dir = std::path::PathBuf::from(std::env::args_os().nth(1).unwrap());
    let tcp = TcpListener::bind(("127.0.0.1", 0))?;
    let addr = tcp.local_addr()?;
    let udp = UdpSocket::bind(addr)?;
    thread::spawn(move || dns(udp));
    std::fs::write(dir.join("binary"), data())?;
    let port = addr.port();
    std::fs::write(dir.join("demo-net"), format!(
        "net dhcp && ping -c 1 10.0.2.2 && net static 10.0.2.15/24 10.0.2.2 10.0.2.2:{port} && resolve demo.test && fetch -o /hello.txt http://demo.test:{port}/go && net stats\n"
    ))?;
    println!("{}", addr.port());
    for s in tcp.incoming() {
        let s = s?;
        thread::spawn(|| reply(s));
    }
    Ok(())
}
