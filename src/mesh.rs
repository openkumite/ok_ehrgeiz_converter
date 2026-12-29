//! The game's mesh format: a small program that loads joint-local vertices into slots and then draws triangles and quads from them.
use crate::disc::*;
use anyhow::{Context, Result, bail, ensure};

#[derive(Clone, Copy, Default)]
pub struct Corner {
    pub pos: [i16; 3],
    pub joint: u8,
    pub rgb: [u8; 3],
    pub uv: [u8; 2],
}

#[derive(Clone)]
pub struct Face {
    pub corners: Vec<Corner>,
    pub tex: Option<(u16, u16)>,
}

/// `part` 0 is always drawn; the game switches the others on and off.
#[derive(Default)]
pub struct Mesh {
    pub parts: Vec<(i32, Vec<Face>)>,
    pub bones: Vec<[i16; 3]>,
    pub joints: Vec<u8>,
    pub links: Vec<u8>,
    /// Where a scene object's joints stand. Their corners are already moved there.
    pub places: Vec<(u8, [i32; 3])>,
}

pub fn parse(d: &[u8], header: usize) -> Result<Mesh> {
    let word = |o: usize| d.get(o..o + 4).map(|_| i32le(d, o)).context("mesh is truncated");
    // Compact meshes have no normals and pack the colour index into the vertex index word.
    let compact = word(header)? as u32 >> 28 == 9;
    let h = header + if compact { 4 } else { 0 };
    let at = |i: usize| Ok::<_, anyhow::Error>(header + word(h + i * 4)? as usize);
    let (mut idx, mut vtx, mut col) = (at(0)?, at(1)?, at(3)?);
    let mut o = h + 16;
    let mut mesh = Mesh { parts: vec![(0, vec![])], ..Default::default() };
    let mut slots = [Corner::default(); 256];
    let mut places: Vec<(u8, [i16; 9], [i32; 3])> = vec![];
    let (mut joint, mut part, mut part_end) = (0u8, 0usize, usize::MAX);
    let rgb = |at: usize| d.get(at..at + 3).map(|c| [c[0], c[1], c[2]]).context("mesh colour is out of range");
    loop {
        if o >= part_end {
            part = 0;
            part_end = usize::MAX;
        }
        let op = word(o)?;
        if op == 0 {
            break;
        }
        let n = word(o + 4)?;
        let count = n as usize;
        o += 8;
        match op {
            -4 => {
                let end = o - 8 + count;
                let mut p = o;
                while p < end {
                    let (kind, len) = (word(p)?, word(p + 4)? as usize);
                    if kind == -12 {
                        p += 8;
                        continue;
                    }
                    if kind == 0 {
                        break;
                    }
                    ensure!(len >= 8 && p + len <= d.len(), "bad mesh parameter chunk");
                    let body = &d[p + 8..p + len];
                    match kind {
                        1 => {
                            mesh.bones = body
                                .as_chunks::<8>()
                                .0
                                .iter()
                                .map(|b| {
                                    [0, 2, 4].map(|i| {
                                        let v = i16le(b, i);
                                        if v == -25600 { 0 } else { v }
                                    })
                                })
                                .collect()
                        }
                        8 => mesh.joints = body.to_vec(),
                        // Where a scene object's joints stand: a count, then number, rotation and place of each.
                        14 if body.len() >= 8 && body.len() == 8 + 36 * u32le(body, 4) as usize => {
                            let place = |e: &[u8; 36]| {
                                let turn = std::array::from_fn(|i| i16le(e, 4 + i * 2));
                                (e[0], turn, std::array::from_fn(|i| i32le(e, 24 + i * 4)))
                            };
                            places = body[8..].as_chunks::<36>().0.iter().map(place).collect();
                            mesh.places = places.iter().map(|p| (p.0, p.2)).collect();
                        }
                        15 => mesh.links = body.to_vec(),
                        _ => {}
                    }
                    p += len;
                }
                ensure!(count >= 8, "bad mesh chunk");
                o = end;
            }
            -3 => joint = n as u8,
            // -6 loads vertices packed into one word: 12, 10 and 10 bits in units of 8.
            1 | 2 | -6 => {
                let len = word(o)? as usize;
                o += 4;
                if op == 2 {
                    o += 4;
                }
                ensure!(count + len <= 256, "mesh uses too many vertex slots");
                for s in &mut slots[count..count + len] {
                    ensure!(vtx + 6 <= d.len(), "mesh vertex is out of range");
                    let pos = if op == -6 {
                        let w = i32le(d, vtx);
                        [w << 20 >> 20, w << 10 >> 22, w >> 22].map(|v| v as i16 * 8)
                    } else {
                        [0, 2, 4].map(|i| i16le(d, vtx + i))
                    };
                    let pos = places.iter().find(|p| p.0 == joint).map_or(pos, |(_, turn, at)| {
                        std::array::from_fn(|r| {
                            let sum: i32 = (0..3).map(|c| i32::from(turn[r * 3 + c]) * i32::from(pos[c])).sum();
                            ((sum >> 12) + at[r]) as i16
                        })
                    });
                    *s = Corner { pos, joint, rgb: [128; 3], uv: [0; 2] };
                    vtx += if op == -6 { 4 } else { 8 };
                    if op == 2 {
                        s.rgb = rgb(col)?;
                        col += 4;
                    }
                }
            }
            -7 => col += count,
            // Skips over an optional part's data when the part is switched off; when drawn, only the header is stepped over.
            -13 => {
                let skip = word(o)? as usize;
                o += 4;
                part = mesh.parts.iter().position(|p| p.0 == n).unwrap_or_else(|| {
                    mesh.parts.push((n, vec![]));
                    mesh.parts.len() - 1
                });
                // The last command of the skipped block is `-12 length`, whose target is the end of the part.
                let last = o - 12 + skip - 8;
                ensure!(word(last)? == -12, "unexpected optional part layout");
                part_end = last + word(last + 4)? as usize;
                o = o - 12 + skip;
            }
            -14 => idx += count,
            -15 => vtx += count,
            3 | 6 | -1 | -2 => {}
            4 | -16 => o += 4,
            5 => o -= 4,
            24..=35 => {
                let corners = if op % 2 == 0 { 3 } else { 4 };
                let textured = !matches!(op, 24..=27 | 32 | 33);
                let flat = matches!(op, 24 | 25 | 28 | 29);
                let head = if op >= 32 || compact && flat && corners == 3 { 4 } else { 8 };
                let size = head + if textured { 12 } else { 0 };
                for _ in 0..count {
                    let p = d.get(idx..idx + size).context("mesh face is out of range")?;
                    idx += size;
                    let mut f = Face { corners: (0..corners).map(|i| slots[p[i] as usize]).collect(), tex: None };
                    if flat {
                        let c = rgb(col + 4 * p[if head == 4 { 3 } else { 5 }] as usize)?;
                        for v in &mut f.corners {
                            v.rgb = c;
                        }
                    } else if op < 32 {
                        for (i, v) in f.corners.iter_mut().enumerate() {
                            v.rgb = rgb(col + 4 * p[4 + i] as usize)?;
                        }
                    }
                    if textured {
                        let t = &p[head..];
                        for (i, v) in f.corners.iter_mut().enumerate() {
                            let at = [0, 4, 8, 10][i];
                            v.uv = [t[at], t[at + 1]];
                        }
                        f.tex = Some((u16le(t, 6), u16le(t, 2)));
                    }
                    mesh.parts[part].1.push(f);
                }
            }
            _ => bail!("unknown mesh command {op} at {:#x}", o - 8),
        }
    }
    Ok(mesh)
}

/// Offset of the mesh header inside a fighter body or part file; the first alternative is used when there are several.
pub fn body_header(d: &[u8]) -> Result<Option<usize>> {
    if d.len() < 28 || u32le(d, 0) != 0x9000_0000 {
        return Ok(None);
    }
    Ok(Some(if u32le(d, 8) == 0x8000_0001 { 8 + u32le(d, 20) as usize * 4 } else { u32le(d, 4) as usize }))
}

/// Mesh headers inside a scene object. Objects are a body, a list of `offset, bounding sphere` entries, or the same behind a list of culling planes.
pub fn headers(d: &[u8]) -> Result<Vec<usize>> {
    if d.len() < 8 {
        return Ok(vec![]);
    }
    let mut o = match u32le(d, 0) {
        0x9000_0000 => return Ok(body_header(d)?.into_iter().collect()),
        0x8000_0003 => 4,
        0x8000_0002 => 8 + u32le(d, 4) as usize * 8,
        _ => return Ok(vec![]),
    };
    let mut out = vec![];
    while o + 4 <= d.len() && u32le(d, o) != 0 {
        ensure!((u32le(d, o) as usize) < d.len(), "bad object entry");
        out.push(u32le(d, o) as usize);
        o += 12;
    }
    Ok(out)
}
