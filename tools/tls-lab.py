"""Loopback-only TLS 1.3 peers. Requires Python 3 and cryptography."""
import ipaddress
import os
import socket
import ssl
import sys
import tempfile
import threading
import time
from datetime import datetime, timedelta, timezone
from pathlib import Path

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.x509.oid import ExtendedKeyUsageOID, NameOID

HOST = "10.0.2.2"  # QEMU user network alias for host loopback
NOW = datetime.now(timezone.utc)
DAY = timedelta(days=1)


def issue(name, issuer=None, ip=HOST, start=-1, end=2, intermediate=False, dns=None):
    key = ec.generate_private_key(ec.SECP256R1())
    subject = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, name)])
    ca = issuer is None or intermediate
    signer, parent = (key, subject) if issuer is None else (issuer[0], issuer[1].subject)
    cert = (x509.CertificateBuilder().subject_name(subject).issuer_name(parent)
            .serial_number(x509.random_serial_number()).public_key(key.public_key())
            .not_valid_before(NOW + start * DAY).not_valid_after(NOW + end * DAY)
            .add_extension(x509.BasicConstraints(ca=ca, path_length=int(issuer is None) if ca else None), True)
            .add_extension(x509.KeyUsage(not ca, False, False, False, False, ca, ca, False, False), True)
            .add_extension(x509.SubjectKeyIdentifier.from_public_key(key.public_key()), False)
            .add_extension(x509.AuthorityKeyIdentifier.from_issuer_public_key(signer.public_key()), False))
    if not ca:
        cert = (cert.add_extension(x509.ExtendedKeyUsage([ExtendedKeyUsageOID.SERVER_AUTH]), False)
                .add_extension(x509.SubjectAlternativeName([x509.DNSName(dns) if dns else x509.IPAddress(ipaddress.ip_address(ip))]), False))
    return key, cert.sign(signer, hashes.SHA256())


def context(directory, pair):
    key, cert = pair
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.minimum_version = ctx.maximum_version = ssl.TLSVersion.TLSv1_3
    ctx.num_tickets = 0
    with tempfile.NamedTemporaryFile(dir=directory) as pem:
        pem.write(cert.public_bytes(serialization.Encoding.PEM))
        pem.write(key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8,
                                    serialization.NoEncryption()))
        pem.flush()
        ctx.load_cert_chain(pem.name)
    return ctx


def stream(tls, path, source):
    size = source.stat().st_size
    tls.sendall(f"HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n".encode())
    with source.open("rb") as f:
        while chunk := f.read(16384):
            # All failed replacements carry different bytes from the original.
            tls.sendall(chunk if path == b"/large" else bytes(len(chunk)))
            if path == b"/short" and f.tell() >= 131072:
                break
            if path == b"/slow":
                time.sleep(.1)
    tls.unwrap().close()


def dns_server(udp):
    # Only answer a single, exact A question for the second TLS virtual host.
    while True:
        q, addr = udp.recvfrom(512)
        if q[12:] == b"\x05other\x04test\0\0\x01\0\x01":
            udp.sendto(q[:2] + bytes.fromhex("8180 0001 0001 0000 0000") + q[12:]
                       + bytes.fromhex("c00c 0001 0001 0000001e 0004 0a000202"), addr)


def serve(listener, label, ctx, ports, source):
    while True:
        sock, _ = listener.accept()
        with sock:
            try:
                sock.settimeout(8)
                first = sock.recv(1, socket.MSG_PEEK)
                if not first:
                    continue
                if label == "upgrade" and first == b"G":
                    request = b""
                    while b"\r\n\r\n" not in request and len(request) < 8192:
                        chunk = sock.recv(2048)
                        if not chunk:
                            break
                        request += chunk
                    if request.startswith(b"GET /upgrade "):
                        print("HTTP upgrade", flush=True)
                        sock.sendall(f"HTTP/1.1 302 Found\r\nLocation: https://{HOST}:{ports['valid']}/\r\n"
                                     "Content-Length: 0\r\nConnection: close\r\n\r\n".encode())
                        continue
                if first != b"\x16" or ctx is None:
                    print("UNSAFE", label, flush=True)
                    continue
                print("hello", label, flush=True)
                with ctx.wrap_socket(sock, server_side=True) as tls:
                    request = b""
                    while b"\r\n\r\n" not in request:
                        block = tls.recv(2048)
                        if not block or len(request) >= 8192:
                            break
                        request += block
                    if not request.startswith(b"GET "):
                        continue
                    print("GET", label, tls.version(), flush=True)
                    path = request.split(b" ", 2)[1]
                    if label == "valid" and source.is_file() and path in (b"/large", b"/short", b"/fill", b"/slow"):
                        print("stream", path.decode(), flush=True)
                        stream(tls, path, source)
                        continue
                    redirects = {
                        b"/cross": f"https://other.test:{ports['other']}/",
                        b"/bad-cross": f"https://other.test:{ports['wrong']}/",
                        b"/relative": "next",
                        b"/loop": "/loop",
                        b"/scheme": "ftp://other.test/file",
                    }
                    if label == "redirect":
                        redirects[b"/"] = f"http://{HOST}:{ports['trap']}/forbidden"
                    if path in redirects:
                        head, body = f"302 Found\r\nLocation: {redirects[path]}", b""
                    elif path == b"/chunked":
                        tls.sendall(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
                        for part in (b"3\r\na", b"\x00b\r\n", b"2\r\ncd\r\n0\r\n\r\n"):
                            tls.sendall(part)
                        tls.unwrap().close()
                        continue
                    elif path == b"/eof":
                        tls.sendall(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nabc\x00de")
                        tls.unwrap().close()
                        continue
                    elif path == b"/hold":
                        # Enough time to sample RAM before any response, then
                        # distinguish cancellation from successful publication.
                        print("hold", label, flush=True)
                        time.sleep(4)
                        head, body = "200 OK", b"done\n"
                    elif path == b"/bad":
                        tls.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: unavailable\r\n\r\n")
                        tls.unwrap().close()
                        continue
                    else:
                        head = "200 OK"
                        body = ("Другой узел" if label == "other" else "Привет из RustOS!").encode() + b"\n"
                    tls.sendall(f"HTTP/1.1 {head}\r\nContent-Type: text/plain\r\nContent-Length: {len(body)}\r\n"
                                "Connection: close\r\n\r\n".encode() + body)
                    tls.unwrap().close()
            except OSError:
                # A rejecting verifier normally sends a TLS alert or closes.
                continue


def main(work):
    os.umask(0o077)
    root = issue("RustOS temporary test root", start=-10, end=10)
    der = root[1].public_bytes(serialization.Encoding.DER)
    (work / "ca.der").write_bytes(der)
    missing = issue("Withheld intermediate", root, intermediate=True)
    peers = {
        "valid": issue(HOST, root),
        "wrong": issue(HOST, root, ip="10.0.2.99"),
        "expired": issue(HOST, root, start=-5, end=-2),
        "foreign": issue(HOST, issue("Other test root")),
        "redirect": issue(HOST, root),
        "trap": None,
        "future": issue(HOST, root, start=2, end=5),
        "incomplete": issue(HOST, missing),
        "other": issue("other.test", root, dns="other.test"),
        "upgrade": None,
    }
    sockets = {k: socket.create_server(("127.0.0.1", 0)) for k in peers}
    ports = {k: sock.getsockname()[1] for k, sock in sockets.items()}
    udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    udp.bind(("127.0.0.1", 0))
    ports["dns"] = udp.getsockname()[1]
    threading.Thread(target=dns_server, args=(udp,), daemon=True).start()
    for label, pair in peers.items():
        ctx = context(work, pair) if pair else None
        threading.Thread(target=serve, args=(sockets[label], label, ctx, ports, work / "payload"),
                         daemon=True).start()
    if sys.argv[2:] == ["--self-test"]:
        client = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        client.load_verify_locations(cadata=der)
        for label, code in (("valid", 0), ("redirect", 0), ("wrong", 64),
                            ("expired", 10), ("foreign", 20), ("future", 9), ("incomplete", 20)):
            with socket.create_connection(("127.0.0.1", ports[label]), timeout=5) as conn:
                try:
                    with client.wrap_socket(conn, server_hostname=HOST) as tls:
                        assert code == 0
                        tls.sendall(b"GET / HTTP/1.1\r\nHost: 10.0.2.2\r\n\r\n")
                        expected = "Привет из RustOS!".encode() if label == "valid" else b"Location: http://"
                        assert expected in tls.recv(4096)
                except ssl.SSLCertVerificationError as err:
                    assert err.verify_code == code, err
        print("PASS TLS laboratory controls")
        return
    (work / "ready").write_text(" ".join(str(p) for p in ports.values()) + "\n")
    (work / "ready").rename(work / "ports")
    threading.Event().wait()


if __name__ == "__main__":
    main(Path(sys.argv[1]))
