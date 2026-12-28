//! Static models: arenas, weapons and props into one GLB.
use crate::{disc::u32le, glb::*, ken, mesh, vram::*};
use anyhow::Result;
use serde_json::json;
use std::borrow::Cow;

/// Data is stored plain or in one of two packed forms: `0x0b | size << 8`, or the quest mode's LZ.
pub fn plain(d: &[u8]) -> Result<Cow<'_, [u8]>> {
    let packed = d.len() >= 8 && d[0] == 0x0b && (4..1 << 22).contains(&(u32le(d, 0) >> 8));
    Ok(if packed {
        ken::unpack(d)?.into()
    } else if d.starts_with(&[0x80, 4, 9, 0]) {
        ken::lz(d)?.into()
    } else {
        d.into()
    })
}

/// One node per object. `spread` lays the objects out on a grid, for sets of pieces that share an origin.
/// Returns nothing when no object has any faces.
pub fn glb(objects: &[(String, &[u8])], vram: &Vram, spread: bool) -> Result<Option<Vec<u8>>> {
    let mut parts = vec![];
    for (name, d) in objects {
        let d = plain(d)?;
        let mut faces = vec![];
        for h in mesh::headers(&d)? {
            faces.extend(mesh::parse(&d, h)?.parts.into_iter().flat_map(|p| p.1));
        }
        if !faces.is_empty() {
            parts.push((name, faces));
        }
    }
    if parts.is_empty() {
        return Ok(None);
    }
    let atlas = Atlas::new(
        vram,
        parts.iter().flat_map(|p| &p.1).flat_map(|f| f.corners.iter().filter_map(|c| f.tex.map(|t| (t.0, t.1, c.uv)))),
    );
    let mut g = Glb::default();
    let material = g.material(&atlas, false)?;
    let bounds = |faces: &[mesh::Face], axis: usize| {
        faces
            .iter()
            .flat_map(|f| &f.corners)
            .fold((i16::MAX, i16::MIN), |b, c| (b.0.min(c.pos[axis]), b.1.max(c.pos[axis])))
    };
    let cell = [0, 2].map(|axis| {
        parts
            .iter()
            .map(|p| {
                let (lo, hi) = bounds(&p.1, axis);
                (hi as f64 - lo as f64) * 1.1
            })
            .fold(0.0, f64::max)
    });
    let columns = (parts.len() as f64).sqrt().ceil() as usize;
    for (i, (name, faces)) in parts.iter().enumerate() {
        let shift = if spread {
            [0, 2].map(|axis| {
                let (lo, hi) = bounds(faces, axis);
                -(lo as f64 + hi as f64) / 2.0
            })
        } else {
            [0.0; 2]
        };
        let at = if spread {
            [shift[0] + cell[0] * (i % columns) as f64, 0.0, shift[1] + cell[1] * (i / columns) as f64]
        } else {
            [0.0; 3]
        };
        if let Some(k) = g.mesh(name, faces, &atlas, material, false, |c| (position(c.pos.map(f64::from)), 0)) {
            g.nodes.push(json!({"name": name, "mesh": k, "translation": position(at)}));
        }
    }
    let roots = (0..g.nodes.len()).collect();
    Ok(Some(g.finish(roots, vec![])))
}
