//! The game's general block compression (first byte 0x0b, then a 24-bit unpacked size).
//! 256-byte blocks; each picks nibble, byte or halfword run-length coding, with an optional history of recent values.
use anyhow::{Result, ensure};

/// LSB-first bit reader. Reads past the end return zeros; callers check `overrun`.
pub struct Bits<'a> {
    d: &'a [u8],
    pos: usize,
}

impl<'a> Bits<'a> {
    pub fn new(d: &'a [u8]) -> Self {
        Bits { d, pos: 0 }
    }
    pub fn peek(&self, n: u32) -> u32 {
        let b = self.pos >> 3;
        let mut w = [0u8; 8];
        if b < self.d.len() {
            let k = (self.d.len() - b).min(8);
            w[..k].copy_from_slice(&self.d[b..b + k]);
        }
        ((u64::from_le_bytes(w) >> (self.pos & 7)) & ((1u64 << n) - 1)) as u32
    }
    pub fn skip(&mut self, n: u32) {
        self.pos += n as usize;
    }
    pub fn get(&mut self, n: u32) -> u32 {
        let v = self.peek(n);
        self.skip(n);
        v
    }
    pub fn pos(&self) -> usize {
        self.pos
    }
    pub fn overrun(&self) -> bool {
        self.pos > self.d.len() * 8
    }
}

pub fn unpack(d: &[u8]) -> Result<Vec<u8>> {
    let mut b = Bits::new(d);
    ensure!(b.get(8) == 0x0b, "not a packed block");
    let size = b.get(24) as usize;
    let mut out: Vec<u8> = Vec::with_capacity(size);
    let mut hist = [0u32; 16];
    while out.len() < size {
        let n = (size - out.len()).min(256);
        let end = out.len() + n;
        let mode = b.get(4);
        ensure!(mode <= 6, "bad packed block mode {mode}");
        if mode == 0 {
            for _ in 0..n.next_multiple_of(4) {
                out.push(b.get(8) as u8);
            }
            out.truncate(end);
            ensure!(!b.overrun(), "packed block is truncated");
            continue;
        }
        let bits = 4 << ((mode - 1) / 2);
        let (hist_len, index_bits) = [(2, 1), (4, 2), (16, 4)][((mode - 1) / 2) as usize];
        let mut units = n * 8 / bits as usize;
        let (mut slot, mut low) = (0usize, None);
        while units > 0 {
            let run = if b.get(1) == 0 {
                1
            } else if b.get(1) == 0 {
                2
            } else {
                match b.get(4) {
                    0 => b.get(8),
                    r => r,
                }
            } as usize;
            ensure!(run != 0 && run <= units, "bad run in packed block");
            units -= run;
            let v = if mode % 2 == 1 {
                b.get(bits)
            } else {
                let known = b.get(1) == 1;
                // The nibble history has two entries and always refers to the other one, so it needs no index.
                let v = if !known {
                    b.get(bits)
                } else if mode == 2 {
                    hist[slot ^ 1]
                } else {
                    hist[b.get(index_bits) as usize]
                };
                slot = (slot + 1) % hist_len;
                hist[slot] = v;
                v
            };
            for _ in 0..run {
                match bits {
                    4 => match low.take() {
                        None => low = Some(v),
                        Some(l) => out.push((l | v << 4) as u8),
                    },
                    8 => out.push(v as u8),
                    _ => out.extend_from_slice(&(v as u16).to_le_bytes()),
                }
            }
        }
        if let Some(l) = low {
            out.push(l as u8);
        }
        ensure!(out.len() == end, "packed block has the wrong length");
        ensure!(!b.overrun(), "packed block is truncated");
    }
    Ok(out)
}

/// Quest-mode compression: `0x90480, unpacked size`, then LZSS with a 512-byte ring addressed absolutely.
pub fn lz(d: &[u8]) -> Result<Vec<u8>> {
    ensure!(d.len() > 8 && d[..4] == [0x80, 4, 9, 0], "not an LZ block");
    let size = u32::from_le_bytes(d[4..8].try_into()?) as usize;
    ensure!(size < 1 << 22, "LZ block is too large");
    let mut b = Bits::new(&d[8..]);
    let (mut out, mut ring, mut at) = (Vec::with_capacity(size), [0u8; 512], 1);
    while out.len() < size {
        let literal = b.get(1) == 1;
        let (mut from, n) = if literal {
            (0, 1)
        } else {
            let f = b.get(9) as usize;
            (f, b.get(4) + 2)
        };
        for _ in 0..n {
            let v = if literal { b.get(8) as u8 } else { ring[from] };
            from = (from + 1) % 512;
            ring[at] = v;
            at = (at + 1) % 512;
            out.push(v);
        }
        ensure!(!b.overrun(), "LZ block is truncated");
    }
    out.truncate(size);
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{lz, unpack};
    #[test]
    fn lz_repeats() {
        // Literal 'a' then a copy of 5 bytes from ring position 1.
        let bits: u32 = 1 | (b'a' as u32) << 1 | 1 << 10 | 3 << 19;
        let mut d = vec![0x80, 4, 9, 0, 6, 0, 0, 0];
        d.extend(bits.to_le_bytes());
        assert_eq!(lz(&d).unwrap(), b"aaaaaa");
        assert!(lz(&d[..9]).is_err());
    }
    #[test]
    fn runs_and_history() {
        // Nibbles without history: one run of four 0xa.
        assert_eq!(unpack(&[0x0b, 2, 0, 0, 0x31, 0x29]).unwrap(), [0xaa; 2]);
        // Nibbles with history: a new 5, then the other known value, 0.
        assert_eq!(unpack(&[0x0b, 1, 0, 0, 0x42, 0x09]).unwrap(), [0x05]);
        assert!(unpack(&[0x0b, 0, 1, 0]).is_err());
    }
}
