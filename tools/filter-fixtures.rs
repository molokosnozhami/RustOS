// Binary fixtures and independent, byte-exact expected results.
use std::{env, fs, path::PathBuf};
fn main() -> std::io::Result<()> {
    let dir = PathBuf::from(env::args_os().nth(1).unwrap());
    let mut input = vec![b'x'; 98_000];
    input.extend_from_slice(b"aaaa\nb\n\n");
    let late = input.len();
    input.resize(25 * 8192 + 2, b'a');
    input[100_000] = 0;
    input.extend_from_slice(b"b:late\nmiddle\n");
    let early = input.len();
    input.extend_from_slice(b"aaaab:early ");
    input.resize(40 * 8192 - 1, b'.');
    input.extend_from_slice("ПК\n".as_bytes());
    let last = input.len();
    input.resize(last + 150_000, b'-');
    input.extend_from_slice(b"aaaab");
    fs::write(dir.join("input"), &input)?;
    fs::write(
        dir.join("grep"),
        [&input[late..early - 7], &input[early..]].concat(),
    )?;
    fs::write(dir.join("tail"), &input[early..])?;
    fs::write(dir.join("utf"), &input[early..last])?;
    let lines = (0..4096).map(|i| format!("{i:099}\n")).collect::<String>();
    fs::write(dir.join("lines"), &lines)?;
    fs::write(dir.join("suffix"), &lines[lines.len() - 130_000..])?;
    let mut huge = vec![b'a'; 17 << 20];
    huge.extend_from_slice(b"end");
    fs::write(dir.join("huge"), huge)
}
