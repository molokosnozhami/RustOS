//! Generate typed ELF mutations, not arbitrary disk-sector corruption.
use std::fs;
fn main() {
    let original = fs::read("target/apps/hello").unwrap();
    let dir = std::env::args_os().nth(1).unwrap();
    let dir = std::path::Path::new(&dir);
    let save = |name: &str, bytes: &[u8]| fs::write(dir.join(name), bytes).unwrap();
    let bad = |name: &str, pos: usize, bytes: &[u8]| {
        let mut b = original.clone();
        b[pos..pos + bytes.len()].copy_from_slice(bytes);
        save(name, &b);
    };
    save("bad", &original[..43]);
    bad("magic", 0, &[0]);
    bad("wrong", 18, &[183]);
    bad("offset", 72, &u64::MAX.to_le_bytes());
    bad("phdr", 32, &(u64::MAX - 7).to_le_bytes());
    bad("permissions", 68, &[7]);
    bad("dynamic", 64, &[2]);
    bad("interp", 64, &[3]);
    bad("tls", 64, &[7]);
    bad("abi", 7, &[0]);
    bad("align", 112, &3u64.to_le_bytes());
    bad("filelen", 104, &1u64.to_le_bytes());
    bad("overlap", 136, &(1u64 << 39).to_le_bytes());
    bad("overflow", 104, &u64::MAX.to_le_bytes());
    bad("kernel", 80, &0x100000u64.to_le_bytes());
    bad("entry", 24, &((1u64 << 39) + 4096).to_le_bytes());
    let sh = u64::from_le_bytes(original[40..48].try_into().unwrap()) as usize;
    bad("reloc", sh + 64 + 4, &4u32.to_le_bytes());
    let mut b = original[..sh].to_vec();
    b[40..48].fill(0);
    b[58..64].fill(0);
    save("nosections", &b);
    let mut data = vec![0u8; 22001];
    data[8] = 0xff;
    data[8191] = 10;
    data[8192] = 10;
    data[20000] = 10;
    data[22000] = 42;
    save("bytes", &data);
    save("empty", &[]);
    let v2 = fs::read_to_string("sdk/hello.rs")
        .unwrap()
        .replace("v1 PID=", "v2 PID=");
    save("hello.rs", v2.as_bytes());
}
