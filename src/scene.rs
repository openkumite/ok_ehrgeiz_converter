//! Static models: arenas, weapons and props into one GLB.
use crate::{
    disc::u32le,
    glb::*,
    ken,
    mesh::{self, Corner},
    vram::*,
};
use anyhow::Result;
use serde_json::json;
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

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

/// Faces that the game draws and moves together: what changes on their texture, the texture, and the joint and its place.
type Group = (Option<(Live, u16, u16)>, u8, [i32; 3]);

/// One node per object, and more for what the game moves or changes: a joint's own node is `NAME.JOINT` and stands where
/// the joint does, and the material of a changing texture is named after its [`Live`]. `spread` lays the objects out on a grid, for sets of pieces that share an origin.
/// Returns nothing when no object has any faces.
pub fn glb(objects: &[(String, &[u8])], vram: &Vram, spread: bool) -> Result<Option<Vec<u8>>> {
    let mut parts = vec![];
    for (name, d) in objects {
        let d = plain(d)?;
        let mut faces = vec![];
        let mut groups: Vec<Group> = vec![];
        for h in mesh::headers(&d)? {
            let mesh = mesh::parse(&d, h)?;
            for mut f in mesh.parts.into_iter().flat_map(|p| p.1) {
                let Corner { uv, joint, .. } = f.corners[0];
                f.tex = f.tex.map(|(page, clut)| (page, vram.palette(page, clut, uv)));
                let live = f.tex.and_then(|(page, clut)| vram.live(page, clut, uv).map(|l| (l, page, clut)));
                let place = mesh.places.iter().find(|p| p.0 == joint && !spread);
                groups.push((live, place.map_or(0, |p| p.0), place.map_or([0; 3], |p| p.1)));
                faces.push(f);
            }
        }
        if !faces.is_empty() {
            parts.push((name, faces, groups));
        }
    }
    if parts.is_empty() {
        return Ok(None);
    }
    let mut g = Glb::default();
    let mut looks = BTreeMap::new();
    for look in parts.iter().flat_map(|p| &p.2).map(|g| g.0).chain([None]).collect::<BTreeSet<_>>() {
        let faces = parts.iter().flat_map(|p| p.1.iter().zip(&p.2)).filter(|(_, g)| g.0 == look).map(|(f, _)| f);
        let uses = || faces.flat_map(|f| f.corners.iter().filter_map(|c| f.tex.map(|t| (t.0, t.1, c.uv))));
        let atlas = match look {
            Some((live, page, clut)) if live.kind == Kind::Scroll => Atlas::scroll(vram, &live, page, clut),
            _ => Atlas::new(vram, uses()),
        };
        let material = g.material(&atlas, false)?;
        if let Some((live, ..)) = look {
            g.materials[material]["name"] = json!(live.to_string());
        }
        looks.insert(look, (atlas, material));
    }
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
    for (i, (name, faces, groups)) in parts.iter().enumerate() {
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
        for group in groups.iter().collect::<BTreeSet<_>>() {
            let own: Vec<_> = faces.iter().zip(groups).filter(|(_, g)| *g == group).map(|(f, _)| f.clone()).collect();
            let (look, joint, place) = group;
            let (atlas, material) = &looks[look];
            let name = if *joint > 0 { format!("{name}.{joint}") } else { name.to_string() };
            let local = |c: &Corner| (position(std::array::from_fn(|i| f64::from(i32::from(c.pos[i]) - place[i]))), 0);
            if let Some(k) = g.mesh(&name, &own, atlas, *material, false, local) {
                let at = std::array::from_fn(|i| at[i] + f64::from(place[i]));
                g.nodes.push(json!({"name": name, "mesh": k, "translation": position(at)}));
            }
        }
    }
    let roots = (0..g.nodes.len()).collect();
    Ok(Some(g.finish(roots, vec![])))
}
