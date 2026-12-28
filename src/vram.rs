//! PlayStation video memory, TIM images, and packing of the texture areas a model uses into one image.
use crate::disc::*;
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;

const W: usize = 1024;
/// Two 512-line banks: some models keep the arcade board's addresses, whose second bank is selected by tpage bit 11.
const H: usize = 1024;

/// Pixels and palettes are kept apart because the game relocates them separately when it loads a fighter.
pub struct Vram {
    pixels: Vec<u16>,
    cluts: Vec<u16>,
    loaded: Vec<bool>,
    pub missing: std::cell::Cell<usize>,
}

impl Vram {
    pub fn new() -> Self {
        Vram { pixels: vec![0; W * H], cluts: vec![0; W * H], loaded: vec![false; W * H], missing: Default::default() }
    }

    pub fn load(&mut self, x: usize, y: usize, w: usize, h: usize, clut: bool, d: &[u8]) -> Result<()> {
        ensure!(x + w <= W && y + h <= H && d.len() >= w * h * 2, "texture block is outside video memory");
        for (i, c) in d.as_chunks::<2>().0.iter().take(w * h).enumerate() {
            let at = (y + i / w) * W + x + i % w;
            let v = u16::from_le_bytes([c[0], c[1]]);
            if clut {
                self.cluts[at] = v
            } else {
                self.pixels[at] = v;
                self.loaded[at] = true
            }
        }
        Ok(())
    }

    /// `count, {x, y, flag, w, h, data}`: the format of a fighter's texture section.
    pub fn load_chunks(&mut self, d: &[u8]) -> Result<()> {
        ensure!(d.len() >= 4, "empty texture section");
        let mut o = 4;
        for _ in 0..u32le(d, 0) {
            ensure!(o + 12 <= d.len(), "texture section is truncated");
            let (w, h) = (u16le(d, o + 8) as usize, u16le(d, o + 10) as usize);
            let data = d.get(o + 12..o + 12 + w * h * 2).context("texture section is truncated")?;
            self.load(u16le(d, o) as usize, u16le(d, o + 2) as usize, w, h, u32le(d, o + 4) & 0x100 != 0, data)?;
            o += 12 + w * h * 2;
        }
        Ok(())
    }

    /// Loads a TIM's pixels and palette at the addresses stored in it, visible to both lookups.
    pub fn load_tim(&mut self, t: &Tim) -> Result<()> {
        if let Some((x, y, w, h, d)) = &t.clut {
            self.load(*x, *y, *w, *h, true, d)?;
        }
        let (x, y, w, h, d) = &t.pixels;
        self.load(*x, *y, *w, *h, false, d)
    }

    pub fn texel(&self, tpage: u16, clut: u16, u: usize, v: usize) -> [u8; 4] {
        let (px, py) =
            ((tpage as usize & 15) * 64, (tpage as usize >> 4 & 1) * 256 + (tpage as usize >> 11 & 1) * 512 + v);
        let word = |x: usize| {
            let at = py * W + (px + x) % W;
            if !self.loaded[at] {
                self.missing.set(self.missing.get() + 1)
            }
            self.pixels[at]
        };
        let pal = |i: usize| self.cluts[(clut as usize >> 6) % H * W + ((clut as usize & 63) * 16 + i) % W];
        rgba(match tpage >> 7 & 3 {
            0 => pal(word(u / 4) as usize >> (u % 4 * 4) & 15),
            1 => pal(word(u / 2) as usize >> (u % 2 * 8) & 255),
            _ => word(u),
        })
    }
}

/// 15-bit colour to RGBA; an all-zero texel is the hardware's transparent colour.
pub fn rgba(c: u16) -> [u8; 4] {
    let e = |s: u16| {
        let v = (c >> s & 31) as u8;
        v << 3 | v >> 2
    };
    [e(0), e(5), e(10), if c == 0 { 0 } else { 255 }]
}

type Block = (usize, usize, usize, usize, Vec<u8>);
pub struct Tim {
    pub bpp: u32,
    pub clut: Option<Block>,
    pub pixels: Block,
    pub size: usize,
}

impl Tim {
    pub fn parse(d: &[u8]) -> Option<Tim> {
        if d.len() < 20 || u32le(d, 0) != 0x10 || u32le(d, 4) & !0xf != 0 {
            return None;
        }
        let (mode, has_clut) = (u32le(d, 4) & 7, d[4] & 8 != 0);
        if mode > 3 || (mode < 2) != has_clut {
            return None;
        }
        let block = |o: usize| -> Option<(Block, usize)> {
            if o + 12 > d.len() {
                return None;
            }
            let f = |i: usize| u16le(d, o + 4 + i * 2) as usize;
            let (len, x, y, w, h) = (u32le(d, o) as usize, f(0), f(1), f(2), f(3));
            // Some files round the block length up, so only require that the pixels fit.
            if w == 0 || h == 0 || w > W || x + w > W || y + h > H || len < 12 + w * h * 2 || len > 16 + w * h * 2 {
                return None;
            }
            Some(((x, y, w, h, d.get(o + 12..o + 12 + w * h * 2)?.to_vec()), o + len))
        };
        let (clut, o) = if has_clut {
            let (c, o) = block(8)?;
            (Some(c), o)
        } else {
            (None, 8)
        };
        let (pixels, end) = block(o)?;
        Some(Tim { bpp: [4u32, 8, 16, 24][mode as usize], clut, pixels, size: end })
    }

    /// Decodes with palette row `row`.
    pub fn image(&self, row: usize) -> Image {
        let (_, _, w, h, d) = &self.pixels;
        let width = w * 16 / self.bpp as usize;
        let pal = |i: usize| {
            self.clut.as_ref().map_or(0, |(_, _, cw, ch, c)| {
                let at = ((row % ch) * cw + i) * 2;
                if at + 1 < c.len() { u16le(c, at) } else { 0 }
            })
        };
        let mut px = Vec::with_capacity(width * h * 4);
        for y in 0..*h {
            let line = &d[y * w * 2..(y + 1) * w * 2];
            for x in 0..width {
                px.extend(match self.bpp {
                    4 => rgba(pal((line[x / 2] >> (x % 2 * 4) & 15) as usize)),
                    8 => rgba(pal(line[x] as usize)),
                    16 => rgba(u16le(line, x * 2)),
                    _ => [line[x * 3], line[x * 3 + 1], line[x * 3 + 2], 255],
                });
            }
        }
        Image { w: width, h: *h, px }
    }
}

pub struct Image {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

impl Image {
    pub fn png(&self) -> Result<Vec<u8>> {
        let mut out = vec![];
        let mut e = png::Encoder::new(&mut out, self.w as u32, self.h as u32);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header()?.write_image_data(&self.px)?;
        Ok(out)
    }
}

/// One image holding every texture rectangle a model uses. The first texel is white, for untextured faces.
pub struct Atlas {
    pub image: Image,
    places: BTreeMap<(u16, u16), [usize; 4]>,
}

/// The tpage bits that select texels; the others only select blending.
fn page(tpage: u16) -> u16 {
    tpage & 0x99f
}

impl Atlas {
    pub fn new(vram: &Vram, uses: impl Iterator<Item = (u16, u16, [u8; 2])>) -> Self {
        let mut boxes: BTreeMap<(u16, u16), [usize; 4]> = BTreeMap::new();
        for (tpage, clut, [u, v]) in uses {
            let b = boxes.entry((page(tpage), clut)).or_insert([256, 256, 0, 0]);
            let (u, v) = (u as usize, v as usize);
            *b = [b[0].min(u), b[1].min(v), b[2].max(u), b[3].max(v)];
        }
        let mut order: Vec<_> = boxes.into_iter().collect();
        order.sort_by_key(|(_, b)| std::cmp::Reverse(b[3] - b[1]));
        let area: usize = order.iter().map(|(_, b)| (b[2] - b[0] + 1) * (b[3] - b[1] + 1)).sum();
        let width =
            [64, 128, 256, 512, 1024, 2048].into_iter().find(|w| w * w >= area && *w >= 64).unwrap_or(4096).max(256);
        let (mut x, mut y, mut shelf) = (1, 0, 1);
        let mut places = BTreeMap::new();
        for (key, b) in &order {
            let (w, h) = (b[2] - b[0] + 1, b[3] - b[1] + 1);
            if x + w > width {
                x = 0;
                y += shelf;
                shelf = 0;
            }
            places.insert(*key, [x, y, b[0], b[1]]);
            shelf = shelf.max(h);
            x += w;
        }
        let height = y + shelf;
        let mut px = vec![0; width * height * 4];
        px[..4].fill(255);
        for ((tpage, clut), b) in &order {
            let [ax, ay, u0, v0] = places[&(*tpage, *clut)];
            for v in v0..=b[3] {
                for u in u0..=b[2] {
                    let at = ((ay + v - v0) * width + ax + u - u0) * 4;
                    px[at..at + 4].copy_from_slice(&vram.texel(*tpage, *clut, u, v));
                }
            }
        }
        Atlas { image: Image { w: width, h: height, px }, places }
    }
    /// Texture coordinates of the centre of a texel.
    pub fn uv(&self, tex: Option<(u16, u16)>, [u, v]: [u8; 2]) -> [f32; 2] {
        let (x, y) = tex.map_or((0, 0), |(tpage, clut)| {
            let [ax, ay, u0, v0] = self.places[&(page(tpage), clut)];
            (ax + u as usize - u0, ay + v as usize - v0)
        });
        [(x as f32 + 0.5) / self.image.w as f32, (y as f32 + 0.5) / self.image.h as f32]
    }
}
