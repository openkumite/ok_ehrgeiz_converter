//! Turns one frame of motion channels into the matrix of every joint, following the game's own solver:
//! forward kinematics for layout 1, and two-bone inverse kinematics towards hand and foot targets for the others.
use crate::{disc::*, motion::CHANNELS};
use std::f64::consts::TAU;

#[derive(Clone, Copy)]
pub struct Mat {
    pub r: [[f64; 3]; 3],
    pub t: [f64; 3],
}

pub const MATRICES: usize = 86;
pub const TAIL_BIT: usize = 20;

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(a: [f64; 3]) -> [f64; 3] {
    let l = a.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-9);
    a.map(|v| v / l)
}
/// Unit vector, or the X axis when the input has no direction.
fn unit2(x: f64, y: f64) -> (f64, f64) {
    let l = x.hypot(y);
    if l < 1e-9 { (1.0, 0.0) } else { (x / l, y / l) }
}

impl Mat {
    pub const ID: Mat = Mat { r: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], t: [0.0; 3] };
    pub fn mul(&self, o: &Mat) -> Mat {
        Mat {
            r: std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| self.r[i][k] * o.r[k][j]).sum())),
            t: self.point(o.t),
        }
    }
    pub fn point(&self, p: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|i| self.t[i] + (0..3).map(|k| self.r[i][k] * p[k]).sum::<f64>())
    }
    /// World point to local.
    fn local(&self, p: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|i| (0..3).map(|k| self.r[k][i] * (p[k] - self.t[k])).sum())
    }
    pub fn inverse(&self) -> Mat {
        let r = std::array::from_fn(|i| std::array::from_fn(|j| self.r[j][i]));
        Mat { t: Mat { r, t: [0.0; 3] }.point(self.t.map(|v| -v)), r }
    }
    fn at(self, t: [f64; 3]) -> Mat {
        Mat { t, ..self }
    }
    fn moved(self, o: [f64; 3]) -> Mat {
        self.at(self.point(o))
    }
    fn rx(self, (c, s): (f64, f64)) -> Mat {
        self.mul(&Mat { r: [[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]], t: [0.0; 3] })
    }
    fn ry(self, (c, s): (f64, f64)) -> Mat {
        self.mul(&Mat { r: [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]], t: [0.0; 3] })
    }
    fn rz(self, (c, s): (f64, f64)) -> Mat {
        self.mul(&Mat { r: [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]], t: [0.0; 3] })
    }
    fn turned(self, a: [i16; 3]) -> Mat {
        self.rz(ang(a[2])).ry(ang(a[1])).rx(ang(a[0]))
    }
    fn column(&self, j: usize) -> [f64; 3] {
        [self.r[0][j], self.r[1][j], self.r[2][j]]
    }
    /// Rebuilt from two rows, which is how the game re-orthogonalises blended matrices.
    fn blend(&self, a: f64, o: &Mat, b: f64) -> Mat {
        let row = |i: usize| std::array::from_fn(|j| self.r[i][j] * a + o.r[i][j] * b);
        let r2 = norm(cross(row(0), row(1)));
        let r1 = norm(row(1));
        Mat { r: [norm(cross(r1, r2)), r1, r2], t: o.t }
    }
}

fn ang(a: i16) -> (f64, f64) {
    let r = a as f64 / 4096.0 * TAU;
    (r.cos(), r.sin())
}
fn x(v: i16) -> [f64; 3] {
    [v as f64, 0.0, 0.0]
}
fn v3(v: [i16; 3]) -> [f64; 3] {
    v.map(f64::from)
}

pub struct Rig {
    bones: [[i16; 3]; 41],
    reference: [[i16; 3]; 41],
    tail_rest: [i16; 4],
    upper_chest: bool,
    joint_matrix: [i8; 82],
}

impl Rig {
    pub fn new(exe: &Exe, bones: &[[i16; 3]], joints: &[u8]) -> Rig {
        let vec = |addr: u32| {
            let p = exe.at(addr);
            std::array::from_fn(|i| std::array::from_fn(|k| i16le(p, i * 8 + k * 2)))
        };
        let mut b = [[0; 3]; 41];
        for (d, s) in b.iter_mut().zip(bones) {
            *d = *s;
        }
        Rig {
            bones: b,
            // Targets were authored for this standard body, so limb angles are solved with it and applied to the fighter's own lengths.
            reference: vec(0x800e_1d38),
            tail_rest: std::array::from_fn(|i| i16le(exe.at(0x800e_186c), i * 2)),
            upper_chest: joints.iter().any(|j| matches!(j, 65 | 66)),
            joint_matrix: std::array::from_fn(|i| exe.at(0x8001_3528)[i] as i8),
        }
    }
    pub fn matrix_of(&self, joint: u8) -> usize {
        self.joint_matrix.get(joint as usize).map_or(0, |&m| m.max(0) as usize)
    }

    pub fn pose(&self, c: &[i16; CHANNELS], layout: u8, tail: bool) -> [Mat; MATRICES] {
        let mut m = [Mat::ID; MATRICES];
        let (positions, angles, hinges, tail_at) =
            [(6, 14, 60, 63), (1, 19, 60, 66), (6, 15, 66, 69), (6, 17, 69, 72)][layout as usize];
        let pos = |i: usize| [0, 1, 2].map(|k| c[i * 3 + k] as f64);
        let t = |i: usize| -> [i16; 3] {
            if i < angles {
                [0, 1, 2].map(|k| c[(positions + i) * 3 + k])
            } else if i == 15 {
                [0, 0, -0x800]
            } else {
                [0; 3]
            }
        };
        let o = &self.bones;
        let hinge = |i: usize| ang(c[hinges + i]);
        m[0] = Mat::ID.turned(t(0)).at(pos(0));
        let root = m[0];
        let foot = |m: &[Mat; MATRICES], i: usize| m[i].point(v3(o[i + 1]));
        if layout == 1 {
            m[10] = root.turned(t(6));
            m[11] = m[10].moved(x(o[11][0])).turned(t(7));
            m[1] = root.turned(t(1));
            for (a, b, k, h, hand) in [(12, 8, 12, 3, 26), (15, 11, 16, 4, 27)] {
                m[a] = m[10].moved(v3(o[k])).turned(t(b)).moved(x(o[k + 1][0])).turned(t(b + 1));
                m[a + 1] = m[a].moved(x(o[k + 2][0])).rz(hinge(h));
                m[a + 2] = m[a + 1].moved(x(o[k + 3][0])).turned(t(b + 2));
                m[hand] = Mat::ID.at(m[a + 2].point(x(o[hand][0]))).turned(t(if a == 12 { 17 } else { 18 }));
            }
            for (a, b, h, toe) in [(2, 2, 1, 15), (6, 4, 2, 16)] {
                m[a] = m[1].moved(v3(o[a])).turned(t(b));
                m[a + 1] = m[a].moved(x(o[a + 1][0])).rz(hinge(h));
                m[a + 2] = m[a + 1].moved(x(o[a + 2][0])).turned(t(b + 1));
                m[a + 3] = Mat::ID.at(foot(&m, a + 2)).turned(t(toe));
            }
        } else {
            let aim = root.turned(t(6));
            let l = aim.local(pos(3));
            let flat = l[0].hypot(l[1]);
            let z = unit2(flat, l[2]);
            m[10] = aim.rz(unit2(l[0], l[1])).ry((z.0, -z.1));
            m[11] = m[10].moved(x(o[11][0])).turned(t(7));
            m[1] = root.turned(t(1));
            let re = &self.reference;
            for (a, b, k, target, hand) in [(12, 8, 12, 4, 26), (15, 11, 16, 5, 27)] {
                let shoulder = m[10].moved(v3(re[k])).turned(t(b));
                let pre = shoulder.at(m[10].point(v3(o[k])));
                m[if a == 12 { 30 } else { 31 }] = pre;
                let s = shoulder.moved(x(re[k + 1][0])).turned(t(b + 1));
                let (upper, lower) = reach(s, pos(target), re[k + 2][0] as f64, re[k + 3][0] as f64, 1.0);
                m[a] = upper.at(pre.point(x(o[k + 1][0])));
                m[a + 1] = lower.at(m[a].point(x(o[k + 2][0])));
                m[a + 2] = lower.at(m[a + 1].point(x(o[k + 3][0]))).turned(t(b + 2));
                m[hand] = Mat::ID.at(m[a + 2].point(x(o[hand][0])));
            }
            for (a, b, target) in [(2, 2, 1), (6, 4, 2)] {
                let s = m[1].moved(v3(re[a])).turned(t(b));
                let (upper, lower) = reach(s, pos(target), re[a + 1][0] as f64, re[a + 2][0] as f64, -1.0);
                m[a] = upper.at(m[1].point(v3(o[a])));
                m[a + 1] = lower.at(m[a].point(x(o[a + 1][0])));
                m[a + 2] = Mat::ID.at(m[a + 1].point(x(o[a + 2][0]))).turned(t(b + 1));
                m[a + 3] = m[a + 2].rz(hinge(b / 2 - 1)).at(foot(&m, a + 2));
            }
        }
        m[28] = m[11].moved(v3(o[28])).turned(t(14));
        m[29] = m[28].moved(v3(o[29])).rx(ang(0x400));
        if layout == 1 {
            m[29] = m[29].rz(hinge(0));
        }
        m[36] = m[28].moved(v3(o[36]));
        m[37] = m[28].moved(v3(o[37]));
        m[38] = m[10].turned(t(15)).at(m[11].t);
        m[39] = m[10].turned(t(16));
        let tail: [i16; 4] =
            if tail && tail_at + 4 <= CHANNELS { std::array::from_fn(|i| c[tail_at + i]) } else { self.tail_rest };
        m[TAIL_BIT] = m[1].moved(v3(o[20])).rz(ang(tail[0])).ry(ang(tail[1]));
        let (mut a, mut b) = (tail[2], tail[3]);
        for i in 21..25 {
            if i == 23 {
                a += a >> 1;
                b += b >> 1;
            }
            m[i] = m[i - 1].moved(x(o[i][0])).rz(ang(a)).ry(ang(b));
        }
        m[25] = m[24];
        self.derive(&mut m);
        m
    }

    /// The in-between matrices that keep shoulders, elbows, knees and the waist smooth.
    fn derive(&self, m: &mut [Mat; MATRICES]) {
        let columns = |s: &Mat, c: [(usize, f64); 3]| Mat {
            r: std::array::from_fn(|i| std::array::from_fn(|j| s.r[i][c[j].0] * c[j].1)),
            t: s.t,
        };
        let bent = [(2, -1.0), (0, 1.0), (1, -1.0)];
        m[41] = columns(if self.upper_chest { &m[39] } else { &m[10] }, [(0, -1.0), (1, -1.0), (2, 1.0)]);
        m[42] = columns(&m[11], bent);
        m[43] = columns(&m[28], bent);
        m[44] = columns(&m[29], bent);
        for (out, arm, bone, side) in [(45, 12, 30, -1.0), (46, 15, 31, 1.0)] {
            let b = self.bones[bone];
            let s = m[41].moved([-b[0] as f64, -b[1] as f64, 0.0]);
            let l = s.local(m[arm].t);
            let (y, p) = (unit2(l[2] * side, l[0] * side), unit2(l[2] * side, -l[1] * side));
            m[out] = s.ry(y).rx(p).moved([0.0, 0.0, b[2] as f64]);
        }
        m[72] = m[1].blend(0.5, &m[41], 1.0);
        m[73] = m[1].blend(1.0, &m[41], 0.5);
        m[66] = m[1].blend(1.0, &m[41], 1.0);
        // (upper, lower, joint, joint pushed outwards when bent, bend limit, push)
        for (a, b, mid, out, limit, push) in [
            (1, 2, 76, 47, 4000.0, 64.0),
            (1, 6, 77, 48, 4000.0, 64.0),
            (2, 3, 78, 56, 5000.0, 64.0),
            (6, 7, 79, 57, 5000.0, 64.0),
            (12, 13, 80, 62, 4000.0, 16.0),
            (15, 16, 81, 63, 4000.0, 16.0),
        ] {
            m[mid] = m[a].blend(1.0, &m[b], 1.0);
            let (p, q) = (m[a].column(0), m[b].column(0));
            let d: [f64; 3] = std::array::from_fn(|i| (q[i] - p[i]) * 4096.0);
            let over = d.iter().map(|v| v * v).sum::<f64>().sqrt() - limit;
            m[out] = m[mid];
            if over > 0.0 {
                for i in 0..3 {
                    m[out].t[i] += d[i] * over / 256.0 * push / 65536.0;
                }
            }
        }
        for (a, b, out) in [
            (4, 5, 60),
            (8, 9, 61),
            (38, 45, 68),
            (38, 46, 69),
            (45, 12, 49),
            (46, 15, 50),
            (45, 49, 82),
            (46, 50, 83),
            (49, 12, 84),
            (50, 15, 85),
            (38, 42, 67),
            (42, 43, 74),
            (43, 44, 75),
            (2, 6, 51),
            (3, 4, 58),
            (7, 8, 59),
        ] {
            m[out] = m[a].blend(1.0, &m[b], 1.0);
        }
        m[51].t = std::array::from_fn(|i| (m[2].t[i] + m[6].t[i]) / 2.0);
        for (from, out) in [(14, 64), (17, 65), (26, 70), (27, 71)] {
            m[out] = m[from];
        }
    }
}

/// Two-bone reach: returns the upper and lower limb orientations. `bend` picks the side the middle joint moves to.
fn reach(s: Mat, target: [f64; 3], upper: f64, lower: f64, bend: f64) -> (Mat, Mat) {
    let l = s.local(target);
    let flat = l[0].hypot(l[1]);
    let z = unit2(flat, l[2]);
    let aim = s.rz(unit2(l[0], l[1])).ry((z.0, -z.1));
    let d = flat.hypot(l[2]).max((lower - upper).abs());
    if d >= upper + lower || d * upper * lower == 0.0 {
        return (aim, aim);
    }
    let near = ((d * d + lower * lower - upper * upper) / (2.0 * d * lower)).clamp(-1.0, 1.0);
    let elbow = ((d * d - lower * lower - upper * upper) / (2.0 * upper * lower)).clamp(-1.0, 1.0);
    let low = aim.rz((near, bend * (1.0 - near * near).sqrt()));
    (low.rz((elbow, -bend * (1.0 - elbow * elbow).sqrt())), low)
}

/// Parent used for each matrix in the exported skeleton.
pub fn parent(i: usize) -> Option<usize> {
    Some(match i {
        0 => return None,
        1 | 10 => 0,
        2 | 6 | 20 | 51 | 66 | 72 | 73 | 76 | 77 | 47 | 48 => 1,
        3 | 56 | 78 => 2,
        4 | 58 => 3,
        5 | 60 => 4,
        7 | 57 | 79 => 6,
        8 | 59 => 7,
        9 | 61 => 8,
        11 | 30 | 31 | 38 | 39 | 41 | 45 | 46 | 68 | 69 | 12 | 15 => 10,
        28 | 42 | 67 | 74 => 11,
        29 | 36 | 37 | 43 | 75 => 28,
        44 => 29,
        13 | 49 | 62 | 80 | 82 | 84 => 12,
        14 => 13,
        26 | 64 | 70 => 14,
        16 | 50 | 63 | 81 | 83 | 85 => 15,
        17 => 16,
        27 | 65 | 71 => 17,
        21..=25 => i - 1,
        _ => 0,
    })
}

pub fn name(i: usize) -> String {
    let n = match i {
        0 => "root",
        1 => "pelvis",
        2 => "thigh.L",
        3 => "shin.L",
        4 => "foot.L",
        5 => "toe.L",
        6 => "thigh.R",
        7 => "shin.R",
        8 => "foot.R",
        9 => "toe.R",
        10 => "chest",
        11 => "neck",
        12 => "arm.L",
        13 => "forearm.L",
        14 => "hand.L",
        15 => "arm.R",
        16 => "forearm.R",
        17 => "hand.R",
        28 => "head",
        29 => "jaw",
        20..=25 => return format!("tail{}", i - 19),
        _ => return format!("blend{i}"),
    };
    n.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reach_puts_the_limb_end_on_the_target() {
        let s = Mat::ID.turned([100, 700, -300]).at([5.0, 6.0, 7.0]);
        let target = [100.0, 300.0, -50.0];
        for bend in [1.0, -1.0] {
            let (u, l) = reach(s, target, 250.0, 200.0, bend);
            let end = l.at(u.at(s.t).point([250.0, 0.0, 0.0])).point([200.0, 0.0, 0.0]);
            for i in 0..3 {
                assert!((end[i] - target[i]).abs() < 1e-6, "{end:?}");
            }
        }
    }
    #[test]
    fn inverse_undoes_the_matrix() {
        let m = Mat::ID.turned([100, 700, -300]).at([5.0, 6.0, 7.0]);
        let p = m.mul(&m.inverse()).point([1.0, 2.0, 3.0]);
        for i in 0..3 {
            assert!((p[i] - (i + 1) as f64).abs() < 1e-9);
        }
    }
}
