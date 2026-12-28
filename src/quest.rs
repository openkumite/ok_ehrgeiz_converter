//! Quest-mode characters and monsters: named joints and quaternion motions (RPG00.EXE, FUN_8001a0dc).
use crate::{disc::*, glb::*, ken, mesh, vram::*};
use anyhow::{Context, Result, bail, ensure};

pub const FPS: f64 = 60.0;

pub struct Model {
    mesh: mesh::Mesh,
    vram: Vram,
    names: Vec<String>,
    offsets: Vec<[f64; 3]>,
    blends: Vec<[usize; 3]>,
}

impl Model {
    pub fn parse(file: &[u8]) -> Result<Self> {
        let s = sections(file)?;
        ensure!(s.len() == 4, "not a quest model");
        let body = ken::unpack(s[0])?;
        let mesh = mesh::parse(&body, mesh::body_header(&body)?.context("no body mesh")?)?;
        let mut vram = Vram::new();
        vram.load_chunks(&ken::unpack(s[1])?)?;
        let d = &mesh.links;
        ensure!(d.len() > 16 && u32le(d, 0) == 2, "unknown skeleton version");
        let mut o = u32le(d, 4) as usize + 4;
        ensure!(o >= 12 && o + 4 <= d.len(), "skeleton is truncated");
        let mut names: Vec<String> = d[12..o]
            .split(|&b| b == 0)
            .filter(|n| !n.is_empty())
            .map(|n| String::from_utf8_lossy(n).into_owned())
            .collect();
        let n = u32le(d, o) as usize;
        o += 4;
        ensure!(n > 1 && o + n * 8 + 4 <= d.len(), "skeleton is truncated");
        names.resize(n, "joint".into());
        let offsets = (0..n).map(|i| [0, 2, 4].map(|k| i16le(d, o + i * 8 + k) as f64)).collect();
        o += n * 8;
        let blends: Vec<[usize; 3]> = d[o + 4..]
            .as_chunks::<8>()
            .0
            .iter()
            .take(u32le(d, o) as usize)
            .map(|b| [0, 2, 4].map(|k| u16le(b, k) as usize))
            .collect();
        ensure!(blends.iter().flatten().all(|&i| i < n), "bad skeleton blend");
        Ok(Model { mesh, vram, names, offsets, blends })
    }
    /// The skeleton's name, and how many joints motions drive.
    pub fn skeleton(&self) -> (&str, usize) {
        (&self.names[0], self.blends.iter().map(|b| b[0]).min().unwrap_or(self.names.len()) - 1)
    }

    pub fn glb(&self, motions: &[Motion]) -> Result<Vec<u8>> {
        let n = self.names.len();
        let parents = motions.first().map(|m| m.parents.clone());
        let mut parent: Vec<Option<usize>> = (0..n)
            .map(|i| match i {
                0 => None,
                1 => Some(0),
                // Parent 0 means the moving root, which is joint 1.
                _ => Some(parents.as_ref().and_then(|p| p.get(i - 1)).map_or(1, |&p| (p as usize).max(1))),
            })
            .collect();
        for b in &self.blends {
            parent[b[0]] = parent[b[2]];
        }
        let joints: Vec<Joint> =
            self.names.iter().zip(&parent).map(|(name, &parent)| Joint { name: name.clone(), parent }).collect();
        let still = Trs { t: [0.0; 3], q: [0.0, 0.0, 0.0, 1.0], s: [1.0; 3] };
        let pose = |frame: Option<&Vec<Trs>>| {
            let mut out: Vec<Trs> = (0..n)
                .map(|i| {
                    let m = frame.and_then(|f| f.get(i.wrapping_sub(1))).copied().unwrap_or(still);
                    Trs { t: std::array::from_fn(|k| self.offsets[i][k] + m.t[k]), ..m }
                })
                .collect();
            out[0] = still;
            for &[to, a, b] in &self.blends {
                out[to] = blend(&out, &parent, a, b);
            }
            out
        };
        let mut clips: Vec<Clip> = motions
            .iter()
            .map(|m| Clip { name: m.name.clone(), fps: FPS, frames: m.frames.iter().map(|f| pose(Some(f))).collect() })
            .collect();
        if clips.is_empty() {
            clips.push(Clip { name: "rest".into(), fps: FPS, frames: vec![pose(None)] });
        }
        skinned(&self.mesh, &self.vram, &joints, |j| (j as usize).min(n - 1), |_| true, &clips)
    }
}

fn times(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] + a[1] * b[3] + a[2] * b[0] - a[0] * b[2],
        a[3] * b[2] + a[2] * b[3] + a[0] * b[1] - a[1] * b[0],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

/// A joint at `b` turned halfway between `a` and `b`, relative to the parent of `b`; the game uses these to round knees and elbows.
fn blend(p: &[Trs], parent: &[Option<usize>], a: usize, b: usize) -> Trs {
    let world = |mut i: usize| {
        let mut q = p[i].q;
        while let Some(k) = parent[i] {
            q = times(p[k].q, q);
            i = k;
        }
        q
    };
    let up = parent[b].map_or([0.0, 0.0, 0.0, 1.0], world);
    let qa = times([-up[0], -up[1], -up[2], up[3]], world(a));
    let qb = p[b].q;
    let sign = if (0..4).map(|k| qa[k] * qb[k]).sum::<f64>() < 0.0 { -1.0 } else { 1.0 };
    let q: [f64; 4] = std::array::from_fn(|k| qa[k] * sign + qb[k]);
    Trs { q: unit(q), ..p[b] }
}

fn unit(q: [f64; 4]) -> [f64; 4] {
    let l = q.iter().map(|v| v * v).sum::<f64>().sqrt();
    if l < 1e-9 { [0.0, 0.0, 0.0, 1.0] } else { q.map(|v| v / l) }
}

pub struct Motion {
    pub name: String,
    parents: Vec<u8>,
    frames: Vec<Vec<Trs>>,
}

impl Motion {
    pub fn joints(&self) -> usize {
        self.parents.len()
    }
}

type Quad = [i16; 4];
fn quad(d: &[u8], o: usize) -> Result<Quad> {
    ensure!(o + 8 <= d.len(), "motion is truncated");
    Ok([0, 2, 4, 6].map(|k| i16le(d, o + k)))
}

pub fn motion(d: &[u8]) -> Result<Motion> {
    ensure!(d.len() > 16, "motion is truncated");
    let (version, last, n) = (u16le(d, 0), u16le(d, 2) as usize, u16le(d, 4) as usize);
    let (packed, name_at) = match version {
        3 => (false, 6),
        4 => (u16le(d, 6) != 0, 10),
        v => bail!("motion version {v} is not supported"),
    };
    let name_len = u16le(d, name_at) as usize;
    let masks = name_at + 2 + name_len;
    ensure!(n > 0 && last > 0 && masks + n * 4 < d.len(), "bad motion header");
    let name =
        String::from_utf8_lossy(d[name_at + 2..masks].split(|&b| b == 0).next().unwrap_or_default()).into_owned();
    let parents = d[masks + n * 3..masks + n * 4].to_vec();
    ensure!(parents.iter().enumerate().all(|(i, &p)| i == 0 || (p as usize) <= i), "bad motion hierarchy");
    let mut o = (masks + n * 4).next_multiple_of(4);
    // Channels in file order: rotations, translations, scales; scales are stored as the difference from one.
    let mut frames: Vec<[Vec<Quad>; 3]> = vec![];
    let rest = [vec![[0, 0, 0, 4096]; n], vec![[0; 4]; n], vec![[0; 4]; n]];
    if !packed {
        frames = vec![rest; last + 1];
        for kind in 0..3 {
            for j in 0..n {
                if d[masks + kind * n + j] == 0 {
                    continue;
                }
                for f in &mut frames {
                    f[kind][j] = quad(d, o)?;
                    o += 8;
                }
            }
        }
    } else {
        let mut lists = [vec![], vec![]];
        o += 1;
        for l in &mut lists {
            let c = *d.get(o).context("motion is truncated")? as usize;
            *l = d.get(o + 1..o + 1 + c).context("motion is truncated")?.to_vec();
            ensure!(l.iter().all(|&j| (j as usize) < n), "bad motion channel");
            o += 1 + c;
        }
        // The previous root transform comes first; it is only needed for playback.
        o = o.next_multiple_of(4) + 24;
        let mut now = rest;
        for q in &mut now[0] {
            *q = quad(d, o)?;
            o += 8;
        }
        let mut state = vec![[0, 0, 0, 4096]; n];
        for _ in 0..lists[0].len() + lists[1].len() {
            state.push(quad(d, o)?);
            o += 8;
        }
        let widths = d.get(o..o + state.len() * 4).context("motion is truncated")?;
        ensure!(widths.iter().all(|&w| w <= 16), "bad motion bit width");
        o += state.len() * 4 + 4;
        let mut bit = o * 8;
        for f in 0..last {
            if f > 0 {
                for (i, s) in state.iter_mut().enumerate() {
                    for k in 0..4 {
                        let w = widths[i * 4 + k] as usize;
                        let mut v = 0i32;
                        for _ in 0..w {
                            // Most significant bit first within little-endian words.
                            let at = bit / 32 * 4;
                            ensure!(at + 4 <= d.len(), "motion is truncated");
                            v = v << 1 | (u32le(d, at) >> (31 - bit % 32) & 1) as i32;
                            bit += 1;
                        }
                        if w > 0 {
                            v = v << (32 - w) >> (32 - w);
                        }
                        s[k] = s[k].wrapping_add(v as i16);
                    }
                }
                for (q, s) in now[0].iter_mut().zip(&state) {
                    *q = turn(*s, *q);
                }
            }
            for (kind, l) in lists.iter().enumerate() {
                let base = n + if kind == 1 { lists[0].len() } else { 0 };
                for (i, &j) in l.iter().enumerate() {
                    now[1 + kind][j as usize] = state[base + i];
                }
            }
            frames.push(now.clone());
        }
    }
    let frames = frames
        .iter()
        .map(|[r, t, s]| {
            (0..n)
                .map(|j| Trs {
                    t: [0, 1, 2].map(|k| t[j][k] as f64),
                    q: unit(r[j].map(|v| v as f64 / 4096.0)),
                    s: [0, 1, 2].map(|k| 1.0 + s[j][k] as f64 / 4096.0),
                })
                .collect()
        })
        .collect();
    Ok(Motion { name, parents, frames })
}

/// Fixed-point quaternion product, rounded the way the console does it so that errors accumulate identically.
fn turn(a: Quad, b: Quad) -> Quad {
    let ([ax, ay, az, aw], [bx, by, bz, bw]) = (a.map(i32::from), b.map(i32::from));
    [
        (ay * bz - az * by + aw * bx + bw * ax) >> 12,
        (az * bx - ax * bz + aw * by + bw * ay) >> 12,
        (ax * by - ay * bx + aw * bz + bw * az) >> 12,
        (aw * bw - ax * bx - ay * by - az * bz) >> 12,
    ]
    .map(|v| v as i16)
}

/// Motions of one bank: three empty words, then an offset to `count, offsets, motions`.
pub fn bank(file: &[u8]) -> Result<Vec<Motion>> {
    ensure!(file.len() >= 20, "empty motion bank");
    let d = file.get(u32le(file, 12) as usize..).context("bad motion bank")?;
    let n = u32le(d, 0) as usize;
    ensure!(n < 1024 && d.len() >= 4 + n * 4, "bad motion bank");
    (0..n)
        .map(|i| {
            let end = if i + 1 < n { u32le(d, 8 + i * 4) as usize } else { d.len() };
            motion(d.get(u32le(d, 4 + i * 4) as usize..end).context("bad motion offset")?)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn quaternion_products_match() {
        let (a, b) = ([0, 2896, 0, 2896], [2896, 0, 0, 2896]);
        let float = super::times(a.map(|v| v as f64 / 4096.0), b.map(|v| v as f64 / 4096.0));
        let fixed = super::turn(a, b).map(|v| v as f64 / 4096.0);
        assert!(float.iter().zip(fixed).all(|(x, y)| (x - y).abs() < 0.001));
    }
}
