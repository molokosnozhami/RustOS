"""Loopback-only RustOS reader fixtures. No request path is used to open a host file."""
from pathlib import Path
import runpy
import socketserver
import ssl
import struct
import threading
import time
import zlib

ROOT = Path(__file__).resolve().parents[1]
GUIDE = ROOT / "sdk/desktop/help12"
TLS = runpy.run_path(str(ROOT / "tools/tls-lab.py"))
HOST = TLS["HOST"]
BODY = bytes(range(256)) * 512
SENTINEL = "Искомая строка находится за пределами первого экрана."


def page(body):
    return ('<!doctype html><html lang="ru"><head><meta charset="utf-8">'
            '<title>Читальный зал</title></head><body>' + body + '</body></html>').encode()


def chunk(name, data):
    return struct.pack(">I", len(data)) + name + data + struct.pack(">I", zlib.crc32(name + data))


def png(w, h):
    # Plain, well-formed 8-bit RGB. The large case exceeds dimension policy,
    # not file-size policy. No need to create a huge uncompressed file.
    row = b"\0" + b"\x25\x68\x80" * w
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(row * h)) + chunk(b"IEND", b""))


def fixtures():
    pages = {"/guide/" + p.name: (p.read_bytes(), "text/html; charset=utf-8")
             for p in GUIDE.glob("*.html")}
    if "/guide/index.html" not in pages:
        raise RuntimeError("no packaged help pages")
    sample = GUIDE / "sample.png"
    pages["/guide/sample.png"] = (sample.read_bytes(), "image/png")
    long_body = ("<h1>Длинная русская страница</h1><p>Первый фрагмент уже можно читать.</p>"
                 + "".join(f"<p>§ {i:03d}. Строка справочника: &lt;команда&gt;, папка и файл.</p>" for i in range(160))
                 + '<h2 id="deep">' + SENTINEL + '</h2><pre>echo  ' + "word  " * 80 + "</pre>"
                 + "<table><tr><th>Название</th><th>Размер</th><th>Описание</th></tr>"
                 + "<tr><td>Документ</td><td>1024</td><td>" + "содержимое " * 20 + "</td></tr></table>")
    for name in ("slow", "cancel", "overlap", "long", "cut"):
        pages["/" + name] = (page(long_body), "text/html; charset=utf-8")
    for route, src in (("normal", "sample.png"), ("wide", "wide.png"), ("bad", "bad.png"),
                       ("held", "held.png"), ("mixed", "http://10.0.2.2:1/forbidden.png")):
        pages["/picture/" + route] = (page('<h1>Иллюстрация</h1><img alt="Пробная иллюстрация" src="'
                                             + src + '"><p>Текст после картинки.</p>'), "text/html; charset=utf-8")
    for name in ("sample", "held"):
        pages["/picture/" + name + ".png"] = pages["/guide/sample.png"]
    pages["/picture/wide.png"] = (png(513, 2), "image/png")
    pages["/picture/bad.png"] = (b"not a PNG", "image/png")
    pages["/download"] = (BODY, "application/octet-stream")
    pages["/plain"] = ("Проверка соединения\n".encode(), "text/plain; charset=utf-8")
    pages["/charset"] = (b"legacy encoding", "text/html; charset=windows-1251")
    return pages


class Origin(socketserver.ThreadingTCPServer):
    daemon_threads = True

    def __init__(self, work, issuer, wrong=False, manual=False):
        super().__init__(("127.0.0.1", 0), Handler)
        self.ctx = TLS["context"](work, TLS["issue"](HOST, issuer, ip="10.0.2.99" if wrong else HOST))
        self.pages = fixtures()
        self.manual = manual
        self.reset()

    def reset(self):
        self.paths = []
        self.hellos = 0
        self.gates = {k: (threading.Event(), threading.Event()) for k in
                      ("/slow", "/cancel", "/overlap", "/download", "/picture/held.png")}

    @property
    def url(self):
        return f"https://{HOST}:{self.server_address[1]}"


class Handler(socketserver.BaseRequestHandler):
    def handle(self):
        self.request.settimeout(20)
        srv = self.server
        srv.hellos += 1
        try:
            with srv.ctx.wrap_socket(self.request, server_side=True) as tls:
                request = b""
                while b"\r\n\r\n" not in request and len(request) <= 8192:
                    data = tls.recv(1024)
                    if not data:
                        return
                    request += data
                parts = request.split(b"\r\n", 1)[0].split(b" ")
                if len(parts) != 3 or parts[0] != b"GET":
                    return
                path = parts[1].decode("ascii", "replace")
                srv.paths.append(path)
                print("origin", srv.server_address[1], tls.version(), "GET", ascii(path), flush=True)
                if path in ("/entry", "/chapter"):
                    destination = "/guide/index.html" if path == "/entry" else "/guide/files.html#copy"
                    tls.sendall(f"HTTP/1.1 302 Found\r\nLocation: {destination}\r\nContent-Length: 0\r\n\r\n".encode())
                else:
                    body, mime = srv.pages.get(path, (b"Not found", "text/plain"))
                    code = "200 OK" if path in srv.pages else "404 Not Found"
                    tls.sendall(f"HTTP/1.1 {code}\r\nContent-Length: {len(body)}\r\nContent-Type: {mime}\r\nConnection: close\r\n\r\n".encode())
                    if path == "/cut":
                        tls.sendall(body[:8300])  # clean TLS closure; *incomplete HTTP body*
                    elif path in srv.gates and (path != "/download" or srv.paths.count(path) == 2):
                        # Split in a Cyrillic character on purpose. On held.png,
                        # send only the first few bytes before waiting.
                        first = 8 if path.endswith(".png") else min(len(body) - 1, 12000)
                        if mime.startswith("text/html"):
                            while 0 < first < len(body) and body[first] & 0xC0 != 0x80:
                                first += 1
                        tls.sendall(body[:first])
                        started, release = srv.gates[path]
                        started.set()
                        if srv.manual:
                            time.sleep(4)
                        elif not release.wait(50):
                            return
                        tls.sendall(body[first:])
                    else:
                        tls.sendall(body)
                tls.unwrap().close()
        except (ssl.SSLError, OSError):
            pass  # verifier rejection, EOF or deliberate guest cancellation
