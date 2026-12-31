//! HPACK header compression for HTTP/2 (RFC 7541).

use super::Header;
use super::hpack_tables::{HUFFMAN, STATIC_TABLE};
use std::collections::VecDeque;

/// The table size we allow the peer's encoder to use (the protocol default).
const MAX_TABLE_SIZE: usize = 4096;
/// Bookkeeping cost per entry, from section 4.1.
const ENTRY_OVERHEAD: usize = 32;

/// Encodes headers without the dynamic table: static names, literal values.
pub fn encode(headers: &[(&str, &str)]) -> Vec<u8> {
    // Setting the dynamic table size to 0 up front keeps us valid whatever
    // SETTINGS_HEADER_TABLE_SIZE the peer sends.
    let mut out = vec![0x20];
    for &(name, value) in headers {
        if let Some(i) = STATIC_TABLE.iter().position(|e| *e == (name, value)) {
            encode_int(&mut out, 0x80, 7, i + 1);
            continue;
        }
        let index = STATIC_TABLE.iter().position(|e| e.0 == name).map_or(0, |i| i + 1);
        encode_int(&mut out, 0x00, 4, index);
        if index == 0 {
            encode_string(&mut out, name);
        }
        encode_string(&mut out, value);
    }
    out
}

fn encode_string(out: &mut Vec<u8>, s: &str) {
    encode_int(out, 0x00, 7, s.len());
    out.extend_from_slice(s.as_bytes());
}

/// Section 5.1. `flags` are the bits above the prefix.
fn encode_int(out: &mut Vec<u8>, flags: u8, prefix_bits: u32, mut value: usize) {
    let max = (1 << prefix_bits) - 1;
    if value < max {
        out.push(flags | value as u8);
        return;
    }
    out.push(flags | max as u8);
    value -= max;
    while value >= 128 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

pub struct Decoder {
    /// Newest entry first.
    dynamic: VecDeque<Header>,
    size: usize,
    max_size: usize,
    huffman: HuffmanTree,
}

impl Default for Decoder {
    fn default() -> Self {
        let huffman = HuffmanTree::new();
        Decoder { dynamic: VecDeque::new(), size: 0, max_size: MAX_TABLE_SIZE, huffman }
    }
}

impl Decoder {
    /// Decodes one complete header block. `None` means a COMPRESSION_ERROR.
    pub fn decode(&mut self, mut block: &[u8]) -> Option<Vec<Header>> {
        let input = &mut block;
        let mut headers = Vec::new();
        while let Some(&first) = input.first() {
            if first & 0x80 != 0 {
                let index = decode_int(input, 7)?;
                headers.push(self.get(index)?);
            } else if first & 0xe0 == 0x20 {
                // Size updates are only allowed before the first header.
                let size = decode_int(input, 5)?;
                if !headers.is_empty() || size > MAX_TABLE_SIZE {
                    return None;
                }
                self.max_size = size;
                self.evict(0);
            } else {
                let indexed = first & 0x40 != 0;
                let index = decode_int(input, if indexed { 6 } else { 4 })?;
                let name = match index {
                    0 => self.decode_string(input)?,
                    _ => self.get(index)?.0,
                };
                let value = self.decode_string(input)?;
                if indexed {
                    self.insert((name.clone(), value.clone()));
                }
                headers.push((name, value));
            }
        }
        Some(headers)
    }

    fn get(&self, index: usize) -> Option<Header> {
        let index = index.checked_sub(1)?;
        match STATIC_TABLE.get(index) {
            Some((name, value)) => Some((name.to_string(), value.to_string())),
            None => self.dynamic.get(index - STATIC_TABLE.len()).cloned(),
        }
    }

    fn insert(&mut self, header: Header) {
        let size = header.0.len() + header.1.len() + ENTRY_OVERHEAD;
        self.evict(size);
        if size <= self.max_size {
            self.size += size;
            self.dynamic.push_front(header);
        }
    }

    fn evict(&mut self, incoming: usize) {
        while self.size + incoming > self.max_size {
            let Some((name, value)) = self.dynamic.pop_back() else { break };
            self.size -= name.len() + value.len() + ENTRY_OVERHEAD;
        }
    }

    fn decode_string(&self, input: &mut &[u8]) -> Option<String> {
        let huffman = input.first()? & 0x80 != 0;
        let len = decode_int(input, 7)?;
        let (raw, rest) = input.split_at_checked(len)?;
        *input = rest;
        let bytes = if huffman { self.huffman.decode(raw)? } else { raw.to_vec() };
        // Header values are bytes; anything that is not UTF-8 is read as Latin-1.
        Some(String::from_utf8(bytes).unwrap_or_else(|e| e.as_bytes().iter().map(|&b| b as char).collect()))
    }
}

fn decode_int(input: &mut &[u8], prefix_bits: u32) -> Option<usize> {
    let mut next = || {
        let (&b, rest) = input.split_first()?;
        *input = rest;
        Some(usize::from(b))
    };
    let max = (1 << prefix_bits) - 1;
    let mut value = next()? & max;
    if value < max {
        return Some(value);
    }
    for shift in [0, 7, 14, 21] {
        let b = next()?;
        value += (b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

/// A binary tree in an array. Positive links are nodes, negative are `!symbol`.
struct HuffmanTree(Vec<[i16; 2]>);

impl HuffmanTree {
    fn new() -> Self {
        let mut nodes = vec![[0i16; 2]];
        for (symbol, &(code, len)) in HUFFMAN.iter().enumerate() {
            let mut node = 0;
            for i in (1..len).rev() {
                let bit = (code >> i & 1) as usize;
                if nodes[node][bit] == 0 {
                    nodes[node][bit] = nodes.len() as i16;
                    nodes.push([0; 2]);
                }
                node = nodes[node][bit] as usize;
            }
            nodes[node][(code & 1) as usize] = !(symbol as i16);
        }
        HuffmanTree(nodes)
    }

    fn decode(&self, input: &[u8]) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(input.len() * 8 / 5);
        let (mut node, mut pending_bits, mut all_ones) = (0, 0, true);
        for i in (0..input.len() * 8).map(|i| input[i / 8] >> (7 - i % 8) & 1) {
            let next = self.0[node][usize::from(i)];
            pending_bits += 1;
            all_ones &= i == 1;
            if next >= 0 {
                node = next as usize;
                continue;
            }
            // Decoding EOS is an error, which the failed conversion covers.
            out.push(u8::try_from(!next).ok()?);
            (node, pending_bits, all_ones) = (0, 0, true);
        }
        // Padding must be shorter than a byte and all ones.
        (pending_bits < 8 && all_ones).then_some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        let digits: Vec<u8> = s.chars().filter_map(|c| c.to_digit(16)).map(|d| d as u8).collect();
        digits.chunks(2).map(|c| c[0] << 4 | c[1]).collect()
    }

    fn check(decoder: &mut Decoder, block: &str, expected: &[(&str, &str)]) {
        let got = decoder.decode(&hex(block)).unwrap();
        let got: Vec<_> = got.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
        assert_eq!(got, expected);
    }

    /// RFC 7541, appendices C.3 and C.4.
    #[test]
    fn decodes_rfc_requests() {
        let plain = [
            "8286 8441 0f77 7777 2e65 7861 6d70 6c65 2e63 6f6d",
            "8286 84be 5808 6e6f 2d63 6163 6865",
            "8287 85bf 400a 6375 7374 6f6d 2d6b 6579 0c63 7573 746f 6d2d 7661 6c75 65",
        ];
        let huffman = [
            "8286 8441 8cf1 e3c2 e5f2 3a6b a0ab 90f4 ff",
            "8286 84be 5886 a8eb 1064 9cbf",
            "8287 85bf 4088 25a8 49e9 5ba9 7d7f 8925 a849 e95b b8e8 b4bf",
        ];
        let authority = (":authority", "www.example.com");
        for blocks in [plain, huffman] {
            let mut d = Decoder::default();
            let get = (":method", "GET");
            check(&mut d, blocks[0], &[get, (":scheme", "http"), (":path", "/"), authority]);
            let no_cache = ("cache-control", "no-cache");
            check(&mut d, blocks[1], &[get, (":scheme", "http"), (":path", "/"), authority, no_cache]);
            let custom = ("custom-key", "custom-value");
            check(&mut d, blocks[2], &[get, (":scheme", "https"), (":path", "/index.html"), authority, custom]);
            assert_eq!(d.size, 164);
        }
    }

    #[test]
    fn evicts_and_resizes() {
        let mut d = Decoder { max_size: 70, ..Decoder::default() };
        for name in ["a", "b", "c"] {
            d.insert((name.into(), "1".into()));
        }
        assert_eq!(d.dynamic.iter().map(|h| h.0.as_str()).collect::<Vec<_>>(), ["c", "b"]);
        assert!(d.decode(&[0x20]).unwrap().is_empty());
        assert!(d.dynamic.is_empty());
    }

    #[test]
    fn rejects_bad_input() {
        // Index 0, unknown index, truncated string, huge integer, table too big.
        for bad in ["80", "ff00", "4003 61", "ffff ffff ffff ff", "3fff ffff 7f"] {
            assert!(Decoder::default().decode(&hex(bad)).is_none(), "{bad}");
        }
        assert!(HuffmanTree::new().decode(&[0xff; 4]).is_none());
        assert!(HuffmanTree::new().decode(&[0x00]).is_none());
    }

    #[test]
    fn round_trips() {
        let long = "x".repeat(300);
        let headers = [(":method", "GET"), (":path", "/w"), ("user-agent", &long), ("x-new", "v")];
        let decoded = Decoder::default().decode(&encode(&headers)).unwrap();
        assert!(decoded.iter().map(|(n, v)| (n.as_str(), v.as_str())).eq(headers));
    }
}
