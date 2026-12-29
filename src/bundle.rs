//! Finds pictures and small models in the game's nested, mostly undocumented bundles.
use crate::{disc::*, scene::plain, vram::*};
use anyhow::{Context, Result};

#[derive(Default)]
pub struct Found {
    pub images: Vec<(String, Image)>,
    pub meshes: Vec<(String, Vec<u8>)>,
}

/// `count, offsets, data`, with or without a final end offset.
fn container(d: &[u8]) -> Option<Vec<&[u8]>> {
    let n = u32le(d.get(..8)?, 0) as usize;
    if n == 0 || n > 1024 || d.len() < 4 + n * 4 {
        return None;
    }
    let mut at: Vec<usize> = (0..n).map(|i| u32le(d, 4 + i * 4) as usize).collect();
    if at[0] != 4 + n * 4 && at[0] != 8 + n * 4 {
        return None;
    }
    at.push(if at[0] == 8 + n * 4 { u32le(d.get(..8 + n * 4)?, 4 + n * 4) as usize } else { d.len() });
    at.windows(2).map(|w| d.get(w[0]..w[1])).collect()
}

/// Reads `count, {x, y, flag, w, h, data}` as pictures, giving each the palette that precedes it.
fn chunks(d: &[u8]) -> Option<Vec<Tim>> {
    let n = u32le(d.get(..4)?, 0) as usize;
    if n == 0 || n > 512 {
        return None;
    }
    let (mut o, mut clut, mut out) = (4, None, vec![]);
    for _ in 0..n {
        let h = d.get(o..o + 12)?;
        let [x, y, w, tall] = [0, 2, 8, 10].map(|i| u16le(h, i) as usize);
        let flag = u32le(h, 4);
        if w == 0 || tall == 0 || x + w > 1024 || y + tall > 1024 || flag & !0x101 != 0 {
            return None;
        }
        let block = (x, y, w, tall, d.get(o + 12..o + 12 + w * tall * 2)?.to_vec());
        o += 12 + w * tall * 2;
        if flag & 0x100 != 0 {
            clut = Some(block)
        } else {
            let bpp =
                clut.as_ref().map_or(16, |c: &(usize, usize, usize, usize, Vec<u8>)| if c.2 >= 256 { 8 } else { 4 });
            out.push(Tim { bpp, clut: clut.clone(), pixels: block, size: 0 });
        }
    }
    Some(out)
}

/// Cuts the pictures named by a sprite table (`x, tpage, u, v, palette, w, h`) out of video memory.
fn sprites(d: &[u8], vram: &Vram) -> Option<Vec<Image>> {
    if d.len() < 12 || d.len() % 12 > 8 {
        return None;
    }
    let mut out = vec![];
    for r in d.as_chunks::<12>().0 {
        let (tpage, u, v, clut, w, h) =
            (u16le(r, 2), r[4] as usize, r[5] as usize, u16le(r, 6), u16le(r, 8) as usize, u16le(r, 10) as usize);
        if w == 0 || h == 0 {
            continue;
        }
        if tpage > 0x1ff || clut > 0x7fff || u + w > 256 || v + h > 256 {
            return None;
        }
        vram.missing.set(0);
        let px = (0..h).flat_map(|y| (0..w).flat_map(move |x| vram.texel(tpage, clut, u + x, v + y))).collect();
        // Some tables also name pictures from bundles loaded earlier.
        if vram.missing.get() == 0 {
            out.push(Image { w, h, px });
        }
    }
    Some(out).filter(|o| !o.is_empty())
}

/// The big picture of a fighter in the selection: pairs of runs, `a, lengths, b` with the nibbles of b and of the second
/// length shared between the last two bytes, that unpack to a TIM.
pub fn portrait(exe: &Exe, d: &[u8], character: usize) -> Result<Tim> {
    const PLACES: u32 = 0x8001_3c14;
    const SIZE: usize = 0x220 + 128 * 220;
    let start = u32le(exe.at(PLACES), character * 4) as usize;
    let mut out = Vec::with_capacity(SIZE + 16);
    for &[a, n, m] in d.get(start..).context("portrait is out of range")?.as_chunks::<3>().0 {
        if out.len() >= SIZE {
            break;
        }
        out.extend(std::iter::repeat_n(a, usize::from(n & 15)));
        out.extend(std::iter::repeat_n(n & 0xf0 | m >> 4, usize::from(m & 15)));
    }
    Tim::parse(&out).context("bad portrait")
}

/// Collects everything recognisable in `d`, loading textures into `vram` for the meshes found with them.
pub fn walk(d: &[u8], label: &str, vram: &mut Vram, found: &mut Found) {
    let d = plain(d).unwrap_or(d.into());
    if let Some(parts) = container(&d) {
        for (i, p) in parts.iter().enumerate() {
            let before = found.images.len();
            walk(p, &format!("{label}_{i:02}"), vram, found);
            // A sprite table comes right before its texture sheet, and knows the palette of every picture on it.
            if i > 0
                && found.images.len() > before
                && let Some(cut) = plain(parts[i - 1]).ok().and_then(|t| sprites(&t, vram))
            {
                found.images.truncate(before);
                found.images.extend(cut.into_iter().enumerate().map(|(k, m)| (format!("{label}_{i:02}-{k:02}"), m)));
            }
        }
        return;
    }
    if d.len() > 32 && matches!(u32le(&d, 0), 0x9000_0000 | 0x8000_0002 | 0x8000_0003) {
        found.meshes.push((label.into(), d.into()));
        return;
    }
    let tims = match chunks(&d) {
        // Uploaded again block by block, because a list can hold palettes without pictures.
        Some(t) => {
            let _ = vram.load_chunks(&d);
            t
        }
        None => {
            let (mut o, mut out) = (0, vec![]);
            while o + 20 <= d.len() {
                match Tim::parse(&d[o..]) {
                    Some(t) => {
                        o += t.size.next_multiple_of(4);
                        let _ = vram.load_tim(&t);
                        out.push(t)
                    }
                    None => o += 4,
                }
            }
            out
        }
    };
    // shortcut: only the first palette of each picture, add the others when recoloured variants are wanted.
    for (i, t) in tims.iter().enumerate() {
        found.images.push((format!("{label}-{i:02}"), t.image(0)));
    }
}
