"""Audit the *locked* crate, never a stale unpacked source or the network."""
import ast
import base64
import hashlib
import os
from pathlib import Path
import re
import tarfile
import tomllib

here = Path(__file__).resolve().parent
packages = tomllib.loads((here / "Cargo.lock").read_text())["package"]
pkg, = (p for p in packages if p["name"] == "webpki-roots")
name = f'webpki-roots-{pkg["version"]}'
cache = Path(os.getenv("CARGO_HOME", Path.home() / ".cargo")) / "registry/cache"
archive = next((f for f in cache.glob(f"*/{name}.crate")
                if hashlib.sha256(f.read_bytes()).hexdigest() == pkg["checksum"]), None)
if archive is None:
    raise SystemExit("No matching crate; run cargo fetch --locked in sdk/tls first")
with tarfile.open(archive) as tf:
    if tf.extractfile(name + "/LICENSE").read() != (here / "CCADB-LICENSE").read_bytes():
        raise SystemExit("Review new licensing conditions")
    src = tf.extractfile(name + "/src/lib.rs").read().decode()

labels = re.findall(r'\* Label: "(.*)"', src)
certs = re.findall(r'BEGIN CERTIFICATE-----(.*?)-----END CERTIFICATE', src, re.S)
anchors = src.split("  TrustAnchor {")[1:]
if not anchors or not len(labels) == len(certs) == len(anchors):
    raise SystemExit("Root source format changed")
total = 0
for entry in anchors:
    fields = re.findall(r'Der::from_slice\((b".*")\)', entry)
    if len(fields) not in (2, 3):
        raise SystemExit("Anchor format changed")
    total += sum(len(ast.literal_eval(value)) for value in fields)
print(name, pkg["checksum"])
print(len(certs), "anchors;", total, "bytes of subject, SPKI and name constraints")
for cert, label in zip(certs, labels):
    der = base64.b64decode("".join(cert.replace("*", "").split()), validate=True)
    print(hashlib.sha256(der).hexdigest(), label)
