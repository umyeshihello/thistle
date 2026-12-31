//! gzip (RFC 1952) and DEFLATE (RFC 1951) decompression.

const MAX_BITS: usize = 15;
/// Codes up to this long are decoded with one table lookup.
const FAST_BITS: usize = 10;

struct Bits<'a> {
    input: &'a [u8],
    buffer: u64,
    count: u32,
}

impl Bits<'_> {
    fn refill(&mut self) {
        while self.count <= 56 {
            let Some((&b, rest)) = self.input.split_first() else { return };
            self.input = rest;
            self.buffer |= u64::from(b) << self.count;
            self.count += 8;
        }
    }

    fn consume(&mut self, n: u32) -> Option<()> {
        self.count = self.count.checked_sub(n)?;
        self.buffer >>= n;
        Some(())
    }

    /// Reads up to 16 bits.
    fn take(&mut self, n: u32) -> Option<usize> {
        if self.count < n {
            self.refill();
        }
        let value = self.buffer & ((1 << n) - 1);
        self.consume(n)?;
        Some(value as usize)
    }
}

struct Huffman {
    /// `symbol << 4 | length` for short codes, 0 for the rest.
    fast: Vec<u16>,
    /// How many codes there are of each length.
    counts: [u16; MAX_BITS + 1],
    /// Symbols ordered by code.
    symbols: Vec<u16>,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Option<Huffman> {
        let mut counts = [0u16; MAX_BITS + 1];
        for &len in lengths {
            counts[usize::from(len)] += 1;
        }
        counts[0] = 0;
        let (mut offsets, mut codes) = ([0u16; MAX_BITS + 2], [0u32; MAX_BITS + 2]);
        for len in 1..=MAX_BITS {
            offsets[len + 1] = offsets[len] + counts[len];
            codes[len + 1] = (codes[len] + u32::from(counts[len])) << 1;
            if codes[len] + u32::from(counts[len]) > 1 << len {
                return None; // More codes than the length has room for.
            }
        }
        let mut symbols = vec![0; lengths.len()];
        let mut fast = vec![0; 1 << FAST_BITS];
        for (symbol, &len) in lengths.iter().enumerate().filter(|(_, len)| **len > 0) {
            let len = usize::from(len);
            symbols[usize::from(offsets[len])] = symbol as u16;
            offsets[len] += 1;
            let code = codes[len];
            codes[len] += 1;
            if len <= FAST_BITS {
                // Codes are packed starting from their most significant bit.
                let start = (code.reverse_bits() >> (32 - len)) as usize;
                for slot in fast[start..].iter_mut().step_by(1 << len) {
                    *slot = (symbol << 4 | len) as u16;
                }
            }
        }
        Some(Huffman { fast, counts, symbols })
    }

    fn decode(&self, bits: &mut Bits) -> Option<usize> {
        if bits.count < MAX_BITS as u32 {
            bits.refill();
        }
        let entry = self.fast[bits.buffer as usize & ((1 << FAST_BITS) - 1)];
        if entry != 0 {
            bits.consume(u32::from(entry & 15))?;
            return Some(usize::from(entry >> 4));
        }
        let (mut code, mut first, mut index) = (0, 0, 0);
        for len in 1..=MAX_BITS {
            code |= (bits.buffer >> (len - 1) & 1) as usize;
            let count = usize::from(self.counts[len]);
            if code < first + count {
                bits.consume(len as u32)?;
                return Some(usize::from(self.symbols[index + code - first]));
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

/// Decompresses a gzip file, giving up when the output exceeds `limit` bytes.
pub fn gunzip(mut input: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    // A gzip file is a series of members. Trailing garbage is ignored.
    loop {
        let start = out.len();
        let mut rest = skip_header(input)?;
        inflate(&mut rest, &mut out, limit)?;
        let (trailer, rest) = rest.split_at_checked(8)?;
        let word = |i: usize| u32::from_le_bytes([trailer[i], trailer[i + 1], trailer[i + 2], trailer[i + 3]]);
        if word(0) != crc32(&out[start..]) || word(4) != (out.len() - start) as u32 {
            return None;
        }
        input = rest;
        if !input.starts_with(&[0x1f, 0x8b]) {
            return Some(out);
        }
    }
}

fn skip_header(input: &[u8]) -> Option<&[u8]> {
    let (header, mut rest) = input.split_at_checked(10)?;
    let flags = header[3];
    if !header.starts_with(&[0x1f, 0x8b, 8]) || flags & 0xe0 != 0 {
        return None;
    }
    if flags & 4 != 0 {
        let len = usize::from(u16::from_le_bytes([*rest.first()?, *rest.get(1)?]));
        rest = rest.get(2 + len..)?;
    }
    // Original file name, then comment, both zero-terminated.
    for flag in [8, 16] {
        if flags & flag != 0 {
            rest = &rest[rest.iter().position(|b| *b == 0)? + 1..];
        }
    }
    if flags & 2 != 0 {
        rest = rest.get(2..)?;
    }
    Some(rest)
}

/// Appends to `out` and leaves `input` just after the compressed data.
fn inflate(input: &mut &[u8], out: &mut Vec<u8>, limit: usize) -> Option<()> {
    let mut bits = Bits { input, buffer: 0, count: 0 };
    let start = out.len();
    loop {
        let last = bits.take(1)? == 1;
        match bits.take(2)? {
            0 => {
                bits.consume(bits.count % 8)?;
                let (len, check) = (bits.take(16)?, bits.take(16)?);
                if len != !check & 0xffff || out.len() + len > limit {
                    return None;
                }
                for _ in 0..len {
                    out.push(bits.take(8)? as u8);
                }
            }
            1 => {
                let mut lengths = [8; 288];
                lengths[144..256].fill(9);
                lengths[256..280].fill(7);
                let (literals, distances) = (Huffman::new(&lengths)?, Huffman::new(&[5; 30])?);
                block(&mut bits, &literals, &distances, start, out, limit)?;
            }
            2 => {
                let (literals, distances) = dynamic_codes(&mut bits)?;
                block(&mut bits, &literals, &distances, start, out, limit)?;
            }
            _ => return None,
        }
        if last {
            break;
        }
    }
    // Give back the whole bytes still in the bit buffer.
    let unread = bits.input.len() + bits.count as usize / 8;
    *input = &input[input.len() - unread..];
    Some(())
}

/// Section 3.2.7.
fn dynamic_codes(bits: &mut Bits) -> Option<(Huffman, Huffman)> {
    const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
    let literals = bits.take(5)? + 257;
    let distances = bits.take(5)? + 1;
    let mut code_lengths = [0; 19];
    for &i in &ORDER[..bits.take(4)? + 4] {
        code_lengths[i] = bits.take(3)? as u8;
    }
    let code_lengths = Huffman::new(&code_lengths)?;
    let mut lengths = Vec::with_capacity(320);
    while lengths.len() < literals + distances {
        let (value, repeat) = match code_lengths.decode(bits)? {
            16 => (*lengths.last()?, 3 + bits.take(2)?),
            17 => (0, 3 + bits.take(3)?),
            18 => (0, 11 + bits.take(7)?),
            len => (len as u8, 1),
        };
        lengths.resize(lengths.len() + repeat, value);
    }
    if lengths.len() > literals + distances {
        return None;
    }
    Some((Huffman::new(&lengths[..literals])?, Huffman::new(&lengths[literals..])?))
}

/// Decodes one compressed block. `start` is where this member's output began.
fn block(
    bits: &mut Bits,
    literals: &Huffman,
    distances: &Huffman,
    start: usize,
    out: &mut Vec<u8>,
    limit: usize,
) -> Option<()> {
    loop {
        let symbol = literals.decode(bits)?;
        if symbol < 256 {
            out.push(symbol as u8);
            continue;
        }
        // The tables of section 3.2.5, as formulas.
        let len = match symbol {
            256 => return (out.len() <= limit).then_some(()),
            257..=264 => symbol - 254,
            265..=284 => {
                let extra = (symbol - 261) / 4;
                ((4 + (symbol - 265) % 4) << extra) + 3 + bits.take(extra as u32)?
            }
            285 => 258,
            _ => return None,
        };
        let distance = match distances.decode(bits)? {
            code @ 0..=3 => code + 1,
            code @ 4..=29 => {
                let extra = code / 2 - 1;
                ((2 + code % 2) << extra) + 1 + bits.take(extra as u32)?
            }
            _ => return None,
        };
        let mut from = out.len().checked_sub(distance).filter(|from| *from >= start)?;
        if out.len() + len > limit {
            return None;
        }
        // The source may overlap what is being written, so copy in steps.
        let end = out.len() + len;
        while out.len() < end {
            let n = (end - out.len()).min(out.len() - from);
            out.extend_from_within(from..from + n);
            from += n;
        }
    }
}

fn crc32(data: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut i = 0;
        while i < 256 {
            let mut c = i as u32;
            let mut bit = 0;
            while bit < 8 {
                c = if c & 1 == 1 { c >> 1 ^ 0xedb8_8320 } else { c >> 1 };
                bit += 1;
            }
            table[i] = c;
            i += 1;
        }
        table
    };
    !data.iter().fold(!0, |c, &b| c >> 8 ^ TABLE[(c as u8 ^ b) as usize])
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
