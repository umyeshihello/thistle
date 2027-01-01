//! gzip (RFC 1952). Undoing the compression itself is left to a library.

use flate2::bufread::GzDecoder;
use std::io::Read;

/// Decompresses a gzip file, giving up when the output exceeds `limit` bytes.
pub fn gunzip(mut input: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    // A gzip file is a series of members. Trailing garbage is ignored.
    loop {
        let left = (limit - out.len()) as u64;
        GzDecoder::new(&mut input).take(left + 1).read_to_end(&mut out).ok()?;
        if out.len() > limit {
            return None;
        }
        if !input.starts_with(&[0x1f, 0x8b]) {
            return Some(out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: usize = 1 << 20;

    #[test]
    fn stored_and_fixed_blocks() {
        // gzip -0 and gzip -9 of "hello hello hello hello\n".
        let stored = include_bytes!("../../tests/data/stored.gz");
        let fixed = include_bytes!("../../tests/data/fixed.gz");
        for data in [&stored[..], &fixed[..]] {
            assert_eq!(gunzip(data, LIMIT).unwrap(), b"hello hello hello hello\n");
            assert_eq!(gunzip(&[data, data].concat(), LIMIT).unwrap().len(), 48);
        }
    }

    #[test]
    fn dynamic_blocks() {
        let data = include_bytes!("../../tests/data/dynamic.gz");
        let expected: String = (0..20000).map(|i| format!("{} ", i * i)).collect();
        assert!(gunzip(data, LIMIT).unwrap() == expected.as_bytes());
        assert!(gunzip(data, 1000).is_none(), "output limit");
    }

    #[test]
    fn damaged_input_never_panics() {
        let data = include_bytes!("../../tests/data/dynamic.gz");
        for i in (0..data.len()).step_by(997) {
            assert!(gunzip(&data[..i], LIMIT).is_none());
            let mut damaged = data.to_vec();
            damaged[i] ^= 0x55;
            let _ = gunzip(&damaged, LIMIT);
        }
    }
}
