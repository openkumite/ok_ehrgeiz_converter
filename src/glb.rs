//! Minimal binary glTF 2.0 writer: textured, vertex-coloured, unlit meshes with an optional skeleton and animations.
use crate::{mesh::Face, pose::Mat, vram::Atlas};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::HashMap;

/// Game units to metres. Fighters are stored Y-up, like glTF.
pub const SCALE: f64 = 0.001;

pub fn position(p: [f64; 3]) -> [f32; 3] {
    p.map(|v| (v * SCALE) as f32)
}

pub fn quaternion(m: &Mat) -> [f64; 4] {
    let r = |i: usize, j: usize| m.r[i][j];
    let trace = r(0, 0) + r(1, 1) + r(2, 2);
    let q = if trace > 0.0 {
        let k = (trace + 1.0).sqrt() * 2.0;
        [(r(2, 1) - r(1, 2)) / k, (r(0, 2) - r(2, 0)) / k, (r(1, 0) - r(0, 1)) / k, k / 4.0]
    } else {
        let i = if r(0, 0) > r(1, 1) && r(0, 0) > r(2, 2) {
            0
        } else if r(1, 1) > r(2, 2) {
            1
        } else {
            2
        };
        let (j, l) = ((i + 1) % 3, (i + 2) % 3);
        let k = (1.0 + r(i, i) - r(j, j) - r(l, l)).max(1e-12).sqrt() * 2.0;
        let mut q = [0.0; 4];
        q[i] = k / 4.0;
        q[j] = (r(j, i) + r(i, j)) / k;
        q[l] = (r(l, i) + r(i, l)) / k;
        q[3] = (r(l, j) - r(j, l)) / k;
        q
    };
    let n = q.iter().map(|v| v * v).sum::<f64>().sqrt();
    q.map(|v| v / n)
}

/// A joint's transform relative to its parent.
#[derive(Clone, Copy)]
pub struct Trs {
    pub t: [f64; 3],
    pub q: [f64; 4],
    pub s: [f64; 3],
}

impl From<Mat> for Trs {
    fn from(m: Mat) -> Self {
        Trs { t: m.t, q: quaternion(&m), s: [1.0; 3] }
    }
}

pub fn rotation([x, y, z, w]: [f64; 4]) -> [[f64; 3]; 3] {
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w)],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w)],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y)],
    ]
}

#[derive(Default)]
pub struct Glb {
    bin: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
    pub nodes: Vec<Value>,
    meshes: Vec<Value>,
    images: Vec<Value>,
    textures: Vec<Value>,
    pub materials: Vec<Value>,
    pub skins: Vec<Value>,
    animations: Vec<Value>,
    times: HashMap<Vec<u16>, usize>,
}

impl Glb {
    fn view(&mut self, data: &[u8], target: Option<u32>) -> usize {
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }
        let mut v = json!({"buffer": 0, "byteOffset": self.bin.len(), "byteLength": data.len()});
        if let Some(t) = target {
            v["target"] = json!(t);
        }
        self.bin.extend_from_slice(data);
        self.views.push(v);
        self.views.len() - 1
    }
    fn accessor(&mut self, view: usize, component: u32, kind: &str, count: usize, extra: Value) -> usize {
        let mut a = json!({"bufferView": view, "componentType": component, "type": kind, "count": count});
        for (k, v) in extra.as_object().into_iter().flatten() {
            a[k] = v.clone();
        }
        self.accessors.push(a);
        self.accessors.len() - 1
    }

    pub fn material(&mut self, atlas: &Atlas, blend: bool) -> Result<usize> {
        let png = atlas.image.png()?;
        let view = self.view(&png, None);
        self.images.push(json!({"bufferView": view, "mimeType": "image/png"}));
        self.textures.push(json!({"source": self.images.len() - 1, "sampler": 0}));
        let mut m = json!({"pbrMetallicRoughness": {"baseColorTexture": {"index": self.textures.len() - 1}, "metallicFactor": 0, "roughnessFactor": 1},
            "extensions": {"KHR_materials_unlit": {}}, "alphaMode": if blend { "BLEND" } else { "MASK" }});
        if !blend {
            m["alphaCutoff"] = json!(0.5);
        }
        self.materials.push(m);
        Ok(self.materials.len() - 1)
    }

    /// Adds a mesh. `place` turns a corner into a model-space position and the skin joint it follows.
    pub fn mesh(
        &mut self,
        name: &str,
        faces: &[Face],
        atlas: &Atlas,
        material: usize,
        skinned: bool,
        place: impl Fn(&crate::mesh::Corner) -> ([f32; 3], u8),
    ) -> Option<usize> {
        let (mut pos, mut uv, mut col, mut joints, mut idx) = (vec![], vec![], vec![], vec![], vec![]);
        let mut seen = HashMap::new();
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for f in faces {
            let ids: Vec<u32> = f
                .corners
                .iter()
                .map(|c| {
                    let (p, j) = place(c);
                    let t = atlas.uv(f.tex, c.uv);
                    let next = seen.len() as u32;
                    *seen.entry((p.map(f32::to_bits), t.map(f32::to_bits), c.rgb, j)).or_insert_with(|| {
                        for k in 0..3 {
                            lo[k] = lo[k].min(p[k]);
                            hi[k] = hi[k].max(p[k]);
                        }
                        pos.extend(p.iter().flat_map(|v| v.to_le_bytes()));
                        uv.extend(t.iter().flat_map(|v| v.to_le_bytes()));
                        // The console multiplies stored colours by c/128 without gamma; glTF multiplies linear light. Untextured faces show c/255 directly.
                        let full = if f.tex.is_some() { 128.0 } else { 255.0 };
                        // The arenas' lights reach beyond the texture's own brightness.
                        let [r, g, b] = c.rgb.map(|v| (v as f32 / full).powf(2.2));
                        col.extend([r, g, b, 1.0].iter().flat_map(|v| v.to_le_bytes()));
                        joints.extend([j, 0, 0, 0]);
                        next
                    })
                })
                .collect();
            // Console faces are wound the other way round.
            idx.extend([ids[0], ids[2], ids[1]]);
            if ids.len() == 4 {
                idx.extend([ids[0], ids[3], ids[2]]);
            }
        }
        if idx.is_empty() {
            return None;
        }
        let n = seen.len();
        let v = self.view(&pos, Some(34962));
        let mut attributes = json!({"POSITION": self.accessor(v, 5126, "VEC3", n, json!({"min": lo, "max": hi}))});
        let v = self.view(&uv, Some(34962));
        attributes["TEXCOORD_0"] = json!(self.accessor(v, 5126, "VEC2", n, json!({})));
        let v = self.view(&col, Some(34962));
        attributes["COLOR_0"] = json!(self.accessor(v, 5126, "VEC4", n, json!({})));
        if skinned {
            let v = self.view(&joints, Some(34962));
            attributes["JOINTS_0"] = json!(self.accessor(v, 5121, "VEC4", n, json!({})));
            let v = self.view(&[255u8, 0, 0, 0].repeat(n), Some(34962));
            attributes["WEIGHTS_0"] = json!(self.accessor(v, 5121, "VEC4", n, json!({"normalized": true})));
        }
        let count = idx.len();
        let indices = if n < 65536 {
            let v = self.view(&idx.iter().flat_map(|&i| (i as u16).to_le_bytes()).collect::<Vec<_>>(), Some(34963));
            self.accessor(v, 5123, "SCALAR", count, json!({}))
        } else {
            let v = self.view(&idx.iter().flat_map(|i| i.to_le_bytes()).collect::<Vec<_>>(), Some(34963));
            self.accessor(v, 5125, "SCALAR", count, json!({}))
        };
        self.meshes.push(
            json!({"name": name, "primitives": [{"attributes": attributes, "indices": indices, "material": material}]}),
        );
        Some(self.meshes.len() - 1)
    }

    pub fn inverse_binds(&mut self, m: &[Mat]) -> usize {
        let mut d = vec![];
        for m in m {
            let i = m.inverse();
            let t = position(i.t);
            for c in 0..3 {
                for r in 0..3 {
                    d.extend((i.r[r][c] as f32).to_le_bytes());
                }
                d.extend(0f32.to_le_bytes());
            }
            for v in [t[0], t[1], t[2], 1.0] {
                d.extend(v.to_le_bytes());
            }
        }
        let v = self.view(&d, None);
        self.accessor(v, 5126, "MAT4", m.len(), json!({}))
    }

    /// `tracks[node]` holds one transform per frame. Keys that linear interpolation reproduces are left out.
    pub fn animation(&mut self, name: &str, fps: f64, tracks: &[Vec<Trs>]) {
        let (mut samplers, mut channels) = (vec![], vec![]);
        for (node, frames) in tracks.iter().enumerate() {
            let mut q: Vec<[f64; 4]> = frames.iter().map(|m| m.q).collect();
            for i in 1..q.len() {
                if (0..4).map(|k| q[i][k] * q[i - 1][k]).sum::<f64>() < 0.0 {
                    q[i] = q[i].map(|v| -v);
                }
            }
            let p: Vec<[f64; 4]> = frames
                .iter()
                .map(|m| {
                    let p = position(m.t).map(f64::from);
                    [p[0], p[1], p[2], 0.0]
                })
                .collect();
            let s: Vec<[f64; 4]> = frames.iter().map(|m| [m.s[0], m.s[1], m.s[2], 1.0]).collect();
            for (path, values, tolerance) in
                [("rotation", &q, 0.0015), ("translation", &p, 0.0008), ("scale", &s, 0.002)]
            {
                let keys = reduce(values, tolerance);
                if path == "translation"
                    && keys.len() == 1
                    && self.nodes[node]["translation"].as_array().is_some_and(|r| {
                        (0..3).all(|k| (r[k].as_f64().unwrap_or(f64::NAN) - values[0][k]).abs() < tolerance)
                    })
                {
                    continue;
                }
                if path == "scale" && keys.len() == 1 && values[0].iter().all(|v| (v - 1.0).abs() < tolerance) {
                    continue;
                }
                let input = match self.times.get(&keys) {
                    Some(&a) => a,
                    None => {
                        let d: Vec<u8> = keys.iter().flat_map(|&k| ((k as f64 / fps) as f32).to_le_bytes()).collect();
                        let v = self.view(&d, None);
                        let at = |k: u16| (k as f64 / fps) as f32;
                        let a = self.accessor(
                            v,
                            5126,
                            "SCALAR",
                            keys.len(),
                            json!({"min": [at(keys[0])], "max": [at(keys[keys.len() - 1])]}),
                        );
                        self.times.insert(keys.clone(), a);
                        a
                    }
                };
                let output = if path == "rotation" {
                    let d: Vec<u8> = keys
                        .iter()
                        .flat_map(|&k| values[k as usize])
                        .flat_map(|v| ((v * 32767.0).round() as i16).to_le_bytes())
                        .collect();
                    let v = self.view(&d, None);
                    self.accessor(v, 5122, "VEC4", keys.len(), json!({"normalized": true}))
                } else {
                    let d: Vec<u8> = keys
                        .iter()
                        .flat_map(|&k| values[k as usize][..3].to_vec())
                        .flat_map(|v| (v as f32).to_le_bytes())
                        .collect();
                    let v = self.view(&d, None);
                    self.accessor(v, 5126, "VEC3", keys.len(), json!({}))
                };
                samplers.push(json!({"input": input, "output": output}));
                channels.push(json!({"sampler": samplers.len() - 1, "target": {"node": node, "path": path}}));
            }
        }
        if !channels.is_empty() {
            self.animations.push(json!({"name": name, "samplers": samplers, "channels": channels}));
        }
    }

    /// `alternates` go into a second scene, so that ordinary tools show only the default parts.
    pub fn finish(mut self, roots: Vec<usize>, alternates: Vec<usize>) -> Vec<u8> {
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }
        let mut j = json!({"asset": {"version": "2.0", "generator": "ehrgeiz-converter"}, "scene": 0, "scenes": [{"nodes": roots}], "extensionsUsed": ["KHR_materials_unlit"],
            "samplers": [{"magFilter": 9728, "minFilter": 9728, "wrapS": 33071, "wrapT": 33071}], "buffers": [{"byteLength": self.bin.len()}]});
        if !alternates.is_empty() {
            j["scenes"] = json!([j["scenes"][0], {"name": "alternate parts", "nodes": alternates}]);
        }
        for (k, v) in [
            ("nodes", self.nodes),
            ("meshes", self.meshes),
            ("materials", self.materials),
            ("textures", self.textures),
            ("images", self.images),
            ("skins", self.skins),
            ("animations", self.animations),
            ("accessors", self.accessors),
            ("bufferViews", self.views),
        ] {
            if !v.is_empty() {
                j[k] = Value::Array(v);
            } // glTF forbids empty arrays
        }
        let mut text = j.to_string().into_bytes();
        while !text.len().is_multiple_of(4) {
            text.push(b' ');
        }
        let mut out = b"glTF\x02\0\0\0".to_vec();
        out.extend((28 + text.len() as u32 + self.bin.len() as u32).to_le_bytes());
        for (kind, d) in [(b"JSON", &text), (b"BIN\0", &self.bin)] {
            out.extend((d.len() as u32).to_le_bytes());
            out.extend_from_slice(kind);
            out.extend_from_slice(d);
        }
        out
    }
}

/// A named motion with its frame rate and one pose (a transform per joint) per frame.
pub struct Clip {
    pub name: String,
    pub fps: f64,
    pub frames: Vec<Vec<Trs>>,
}

pub struct Joint {
    pub name: String,
    pub parent: Option<usize>,
}

/// Builds a skinned model. `joint_of` maps a mesh joint number to a joint; `visible` tells which optional parts are shown.
pub fn skinned(
    mesh: &crate::mesh::Mesh,
    vram: &crate::vram::Vram,
    joints: &[Joint],
    joint_of: impl Fn(u8) -> usize,
    visible: impl Fn(i32) -> bool,
    clips: &[Clip],
) -> Result<Vec<u8>> {
    let faces = || mesh.parts.iter().flat_map(|p| &p.1);
    let atlas =
        Atlas::new(vram, faces().flat_map(|f| f.corners.iter().filter_map(|c| f.tex.map(|t| (t.0, t.1, c.uv)))));
    let rest = &clips.first().context("model has no pose")?.frames[0];
    let mut g = Glb::default();
    let mut bind: Vec<Mat> = vec![];
    for (i, j) in joints.iter().enumerate() {
        let r = &rest[i];
        let local = Mat { r: rotation(r.q), t: r.t };
        bind.push(match j.parent {
            Some(p) => {
                ensure!(p < i, "joints are out of order");
                bind[p].mul(&local)
            }
            None => local,
        });
        let children: Vec<usize> = (0..joints.len()).filter(|&c| joints[c].parent == Some(i)).collect();
        let mut n = json!({"name": j.name, "translation": position(r.t), "rotation": r.q});
        if !children.is_empty() {
            n["children"] = json!(children);
        }
        g.nodes.push(n);
    }
    let binds = g.inverse_binds(&bind);
    g.skins.push(json!({"joints": (0..joints.len()).collect::<Vec<_>>(), "skeleton": 0, "inverseBindMatrices": binds}));
    let material = g.material(&atlas, false)?;
    let (mut roots, mut hidden) = (vec![0], vec![]);
    for (id, f) in &mesh.parts {
        let name = if *id == 0 { "body".to_string() } else { format!("part{id}") };
        let place = |c: &crate::mesh::Corner| {
            let j = joint_of(c.joint);
            (position(bind[j].point(c.pos.map(f64::from))), j as u8)
        };
        if let Some(k) = g.mesh(&name, f, &atlas, material, true, place) {
            if visible(*id) { &mut roots } else { &mut hidden }.push(g.nodes.len());
            g.nodes.push(json!({"name": name, "mesh": k, "skin": 0}));
        }
    }
    if !hidden.is_empty() {
        hidden.insert(0, 0);
    }
    for c in clips {
        let tracks: Vec<Vec<Trs>> = (0..joints.len()).map(|j| c.frames.iter().map(|f| f[j]).collect()).collect();
        g.animation(&c.name, c.fps, &tracks);
    }
    Ok(g.finish(roots, hidden))
}

/// Frames to keep so that linear interpolation stays within `tolerance` of every frame.
fn reduce(v: &[[f64; 4]], tolerance: f64) -> Vec<u16> {
    let off = |a: &[f64; 4], b: &[f64; 4]| (0..4).any(|k| (a[k] - b[k]).abs() > tolerance);
    if v.iter().all(|x| !off(x, &v[0])) {
        return vec![0];
    }
    let mut keep = vec![false; v.len()];
    (keep[0], keep[v.len() - 1]) = (true, true);
    let mut spans = vec![(0, v.len() - 1)];
    while let Some((a, b)) = spans.pop() {
        let worst = (a + 1..b)
            .map(|i| {
                let t = (i - a) as f64 / (b - a) as f64;
                ((0..4).map(|k| (v[a][k] + (v[b][k] - v[a][k]) * t - v[i][k]).abs()).fold(0.0, f64::max), i)
            })
            .max_by(|x, y| x.0.total_cmp(&y.0));
        if let Some((e, i)) = worst
            && e > tolerance
        {
            keep[i] = true;
            spans.push((a, i));
            spans.push((i, b));
        }
    }
    (0..v.len()).filter(|&i| keep[i]).map(|i| i as u16).collect()
}

#[cfg(test)]
mod tests {
    use super::reduce;
    #[test]
    fn reduce_keeps_only_needed_keys() {
        let line: Vec<_> = (0..9).map(|i| [i as f64, 0.0, 0.0, 0.0]).collect();
        assert_eq!(reduce(&line, 0.01), [0, 8]);
        assert_eq!(reduce(&[[1.0; 4]; 5], 0.01), [0]);
        let bump: Vec<_> = (0..5).map(|i| [if i == 2 { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0]).collect();
        assert_eq!(reduce(&bump, 0.01), [0, 1, 2, 3, 4]);
    }
}
