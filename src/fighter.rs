//! Fighters: body, skeleton, textures and motions into one GLB.
use crate::{disc::*, glb::*, ken, mesh, motion::Motion, pose::*, vram::*};
use anyhow::{Context, Result};

pub const FPS: f64 = 60.0;

/// Parts the game switches on when a fight starts (FUN_80034e98); the rest are swapped in during moves.
fn shown(character: usize, part: i32) -> bool {
    match part {
        0 | 1 => true,
        2 => character == 2,
        3 => matches!(character, 3 | 6 | 8 | 9 | 10 | 13 | 15 | 16 | 17),
        _ => false,
    }
}

pub fn glb(exe: &Exe, character: usize, file: &[u8], motions: &[(String, Motion)]) -> Result<Vec<u8>> {
    let s = sections(file)?;
    let body = ken::unpack(s[0])?;
    let m = mesh::parse(&body, mesh::body_header(&body)?.context("no body mesh")?)?;
    let mut vram = Vram::new();
    vram.load_chunks(&ken::unpack(s[2])?)?;
    let rig = Rig::new(exe, &m.bones, &m.joints);

    // Only matrices that carry vertices, and their parents, become joints.
    let mut used = [false; MATRICES];
    used[0] = true;
    for c in m.parts.iter().flat_map(|p| &p.1).flat_map(|f| &f.corners) {
        let mut i = Some(rig.matrix_of(c.joint));
        while let Some(k) = i {
            used[k] = true;
            i = parent(k);
        }
    }
    let mut bones = vec![];
    // Parents first.
    while let Some(i) =
        (0..MATRICES).find(|i| used[*i] && !bones.contains(i) && parent(*i).is_none_or(|p| bones.contains(&p)))
    {
        bones.push(i);
    }
    let mut slot = [0; MATRICES];
    for (n, &i) in bones.iter().enumerate() {
        slot[i] = n;
    }
    let joints: Vec<Joint> =
        bones.iter().map(|&i| Joint { name: name(i).to_string(), parent: parent(i).map(|p| slot[p]) }).collect();
    let clips: Vec<Clip> = motions
        .iter()
        .map(|(name, m)| Clip {
            name: name.clone(),
            fps: FPS,
            frames: m
                .frames
                .iter()
                .map(|f| {
                    let p = rig.pose(f, m.layout, m.tail);
                    bones.iter().map(|&i| parent(i).map_or(p[i], |q| p[q].inverse().mul(&p[i])).into()).collect()
                })
                .collect(),
        })
        .collect();
    let glb = skinned(&m, &vram, &joints, |j| slot[rig.matrix_of(j)], |part| shown(character, part), &clips)?;
    // Texture rectangles include gaps of up to 17,000 texels; more means that the textures were left out.
    anyhow::ensure!(vram.missing.get() < 20_000, "textures are not on the disc");
    Ok(glb)
}
