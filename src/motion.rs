//! Fighter motions: bit-packed key frames ("ikiunp" in the game's own debug strings), decoded to one value per channel per frame.
use crate::{disc::*, ken::Bits};
use anyhow::{Context, Result, ensure};

pub const CHANNELS: usize = 72;
const KIND_DEFAULTS: u32 = 0x800e_a6b4;
const CODE_TABLES: u32 = 0x800e_a674;

struct Code {
    code: u32,
    len: u32,
    extra: u32,
    base: u16,
}

pub struct Tables {
    kinds: Vec<u8>,
    codes: Vec<Vec<Code>>,
}

impl Tables {
    pub fn new(exe: &Exe) -> Self {
        let codes = (0..7)
            .map(|t| {
                let p = exe.at(u32le(exe.at(CODE_TABLES), t * 4));
                // A prefix code is complete once its lengths fill the code space; the tables have no other terminator.
                let (mut fill, mut i, mut out) = (0, 0, vec![]);
                while fill < 64 {
                    let e = &p[i * 10..];
                    out.push(Code { code: e[0] as u32, len: e[1] as u32, extra: e[2] as u32, base: u16le(e, 6) });
                    fill += 64 >> e[1];
                    i += 1;
                }
                out
            })
            .collect();
        Tables { kinds: exe.at(KIND_DEFAULTS)[..512].to_vec(), codes }
    }
    fn value(&self, table: usize, b: &mut Bits) -> u16 {
        let w = b.peek(6);
        // `new` reads codes until they cover every value of the 6 bits.
        let Some(c) = self.codes[table].iter().find(|c| w & ((1 << c.len) - 1) == c.code) else {
            unreachable!("the prefix codes are complete")
        };
        b.skip(c.len);
        c.base.wrapping_add(b.get(c.extra) as u16)
    }
}

pub struct Motion {
    pub layout: u8,
    pub tail: bool,
    pub frames: Vec<[i16; CHANNELS]>,
}

struct Track {
    channel: usize,
    kind: u8,
    keys: usize,
    times: Vec<usize>,
    values: Vec<i16>,
    tangents: Vec<i16>,
}

/// Decodes one motion. `overflow` is the separate stream that long shared motions continue in.
/// Returns the motion and the number of bytes used from `d`.
pub fn decode(d: &[u8], overflow: Option<&[u8]>, t: &Tables) -> Result<(Motion, usize)> {
    ensure!(d.len() > 16 && d[0] == 0 && d[1] == 4, "not a packed motion");
    let count = d[2] as usize;
    let (flags, mask_bytes, extras) = (d[6], d[7] as usize, d[9] as usize);
    let time_bits = match count {
        0..=15 => 4,
        16..=31 => 5,
        32..=63 => 6,
        64..=127 => 7,
        _ => 8,
    };
    let positions = match flags & 7 {
        1 => 21,
        _ => 18,
    };
    ensure!(count > 0 && flags & 7 < 4, "bad motion header");
    let mut b = Bits::new(&d[16..]);
    b.skip(8);
    let mut kinds = [0u8; 128];
    let mut p = 0;
    let mut next = || {
        p += 1;
        t.kinds[p - 1]
    };
    let known = mask_bytes * 8 / 3;
    ensure!(known <= CHANNELS + 1, "too many channels");
    for k in kinds.iter_mut().take(known) {
        *k = match next() {
            0 => next(),
            1 => {
                let v = next();
                if b.get(1) == 0 { v } else { b.get(3) as u8 }
            }
            2 => {
                let v = [next(), next(), next(), next()];
                v[b.get(2) as usize]
            }
            _ => b.get(3) as u8,
        };
    }
    loop {
        let n = b.get(3);
        if n == 0 {
            break;
        }
        for _ in 0..n {
            let i = b.get(7) as usize;
            kinds[i] = b.get(3) as u8;
        }
        ensure!(!b.overrun(), "motion header is truncated");
    }
    let mut key_counts = (0..d[8]).map(|_| b.get(time_bits) as usize).collect::<Vec<_>>().into_iter();
    let mut constant = [0i16; CHANNELS];
    let mut tracks: Vec<Track> = vec![];
    for c in 0..CHANNELS {
        let first = |b: &mut Bits| t.value(if c < positions { c % 3 } else { 3 }, b) as i16;
        match kinds[c] {
            0 => {}
            1 => constant[c] = 0x400,
            2 => constant[c] = -0x400,
            3 => constant[c] = 0x800,
            4 => constant[c] = first(&mut b),
            kind => {
                let inner = key_counts.next().context("missing key count")?;
                let value = first(&mut b);
                let tangents = if kind == 7 {
                    vec![if c < positions { t.value(5, &mut b) } else { b.get(16) as u16 } as i16]
                } else {
                    vec![]
                };
                tracks.push(Track { channel: c, kind, keys: inner + 2, times: vec![0], values: vec![value], tangents });
            }
        }
    }
    b.skip(16 * extras as u32);
    b.skip((8 - b.pos() as u32 % 8) % 8);
    let mut used = 0;
    if b.get(8) == 1 {
        used = 16 + b.pos() / 8;
        b = Bits::new(overflow.context("motion continues in a stream that is not available")?);
    }
    // Keys are stored in playback order. Tracks due at the same time are read last-in, first-out, as the game's linked lists do.
    let mut due: Vec<Vec<usize>> = vec![vec![]; 256];
    due[0] = (0..tracks.len()).collect();
    for time in 0..count.saturating_sub(1) {
        while let Some(i) = due[time].pop() {
            let k = &mut tracks[i];
            let position = k.channel < positions;
            let delta = t.value(if position { 4 } else { 6 }, &mut b);
            k.values.push(k.values[k.values.len() - 1].wrapping_add(delta as i16));
            if k.kind == 7 {
                k.tangents.push(if position { t.value(5, &mut b) } else { b.get(16) as u16 } as i16);
            }
            if k.values.len() < k.keys {
                let at = b.get(time_bits) as usize;
                ensure!(at > time && at < count, "key frames are out of order");
                k.times.push(at);
                due[at].push(i);
            }
        }
    }
    ensure!(!b.overrun(), "motion is truncated");
    if used == 0 {
        used = 16 + b.pos().div_ceil(8);
    }
    let mut frames = vec![constant; count];
    for k in &mut tracks {
        ensure!(count == 1 || k.values.len() == k.keys, "motion is missing keys");
        k.times.push(count - 1);
        for (f, frame) in frames.iter_mut().enumerate() {
            frame[k.channel] = k.sample(f);
        }
    }
    Ok((Motion { layout: flags & 7, tail: flags & 0x10 != 0, frames }, used))
}

impl Track {
    fn sample(&self, f: usize) -> i16 {
        let n = self.times.partition_point(|&t| t <= f);
        if n >= self.values.len() || self.values.len() < 2 {
            return self.values[n.min(self.values.len()) - 1];
        }
        let (a, c) = (self.values[n - 1] as f64, self.values[n] as f64);
        let (t, l) = ((f - self.times[n - 1]) as f64, (self.times[n] - self.times[n - 1]) as f64);
        let smooth = t * t * (2.0 * t - 3.0 * l) * (a - c) / (l * l * l);
        let v = match self.kind {
            5 => a + (c - a) * t / l,
            6 => a + smooth,
            _ => {
                let (ta, tc) = (self.tangents[n - 1] as f64, self.tangents[n] as f64);
                a + smooth + (t * (ta + tc) - l * ta) * t * (t - l) / (l * l)
            }
        };
        v as i64 as i16
    }
}

/// Splits a motion bank (`count, offsets[count]` inside its third section) into packed motions.
pub fn bank(file: &[u8]) -> Result<Vec<&[u8]>> {
    let s = sections(file)?[2];
    let n = u32le(s, 0) as usize;
    ensure!(s.len() >= 4 + n * 4, "bad motion bank");
    (1..=n)
        .map(|i| {
            let end = if i == n { s.len() } else { u32le(s, 4 + i * 4) as usize };
            s.get(u32le(s, i * 4) as usize..end).context("bad motion offset")
        })
        .collect()
}
