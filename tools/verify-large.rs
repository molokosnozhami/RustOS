use std::io::{self, Read};
fn main() {
    let len = 513usize << 20;
    let mut file = io::stdin().lock();
    let mut chunk = [0; 8192];
    let mut expected = [0; 8192];
    for pos in (0..len).step_by(chunk.len()) {
        file.read_exact(&mut chunk).unwrap();
        for (i, b) in expected.iter_mut().enumerate() {
            let at = pos + i;
            *b = if at < 7 {
                b"before\n"[at]
            } else if at == 403 || at == len - 1 || (at > 403 && (at - 403) % 500 == 0) {
                b'\n'
            } else if at < 404 {
                b'x'
            } else {
                b'a'
            };
        }
        for start in [0, 8191, len / 2, len - 2] {
            for (j, &b) in "Я".as_bytes().iter().enumerate() {
                if (pos..pos + 8192).contains(&(start + j)) {
                    expected[start + j - pos] = b;
                }
            }
        }
        if pos + 8192 == len {
            assert_eq!(chunk[..8188], expected[..8188]);
            assert_eq!(chunk[8188..], [b'z'; 4]);
            file.read_exact(&mut chunk).unwrap();
            assert_eq!(chunk, [b'z'; 8192]);
            file.read_exact(&mut chunk).unwrap();
            assert_eq!(chunk[..8188], [b'z'; 8188]);
            assert_eq!(chunk[8188..], expected[8188..]);
        } else if chunk != expected {
            panic!(
                "mismatch at byte {}",
                pos + chunk
                    .iter()
                    .zip(expected)
                    .position(|(a, b)| *a != b)
                    .unwrap()
            )
        }
    }
    assert_eq!(file.read(&mut chunk).unwrap(), 0);
    println!("PASS {} bytes verified", len + 16384);
}
