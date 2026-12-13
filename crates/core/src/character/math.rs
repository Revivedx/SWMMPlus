//! The little linear algebra the editor needs.

pub type V3 = [f32; 3];

pub fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn mul(a: V3, k: f32) -> V3 {
    a.map(|x| x * k)
}
pub fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub fn len(a: V3) -> f32 {
    dot(a, a).sqrt()
}
pub fn norm(a: V3) -> V3 {
    let l = len(a);
    if l > 1e-12 { mul(a, 1. / l) } else { [0., 1., 0.] }
}
pub fn lerp(a: V3, b: V3, t: f32) -> V3 {
    add(mul(a, 1. - t), mul(b, t))
}

/// Three rows of four: rotation and scale, then the translation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct M34(pub [[f32; 4]; 3]);

impl M34 {
    pub const ID: M34 = M34([[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]]);

    pub fn scale(s: V3) -> Self {
        M34([[s[0], 0., 0., 0.], [0., s[1], 0., 0.], [0., 0., s[2], 0.]])
    }
    pub fn translate(t: V3) -> Self {
        M34([[1., 0., 0., t[0]], [0., 1., 0., t[1]], [0., 0., 1., t[2]]])
    }
    /// X first, then Y, then Z, in radians.
    pub fn euler(r: V3) -> Self {
        let [(sx, cx), (sy, cy), (sz, cz)] = r.map(f32::sin_cos);
        M34([
            [cy * cz, sx * sy * cz - cx * sz, cx * sy * cz + sx * sz, 0.],
            [cy * sz, sx * sy * sz + cx * cz, cx * sy * sz - sx * cz, 0.],
            [-sy, sx * cy, cx * cy, 0.],
        ])
    }
    pub fn quaternion([x, y, z, w]: [f32; 4]) -> Self {
        M34([
            [1. - 2. * (y * y + z * z), 2. * (x * y - z * w), 2. * (x * z + y * w), 0.],
            [2. * (x * y + z * w), 1. - 2. * (x * x + z * z), 2. * (y * z - x * w), 0.],
            [2. * (x * z - y * w), 2. * (y * z + x * w), 1. - 2. * (x * x + y * y), 0.],
        ])
    }
    /// `self` after `o`.
    pub fn after(&self, o: &M34) -> M34 {
        let mut r = [[0.; 4]; 3];
        for (i, row) in r.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                *v = (0..3).map(|k| self.0[i][k] * o.0[k][j]).sum::<f32>() + if j == 3 { self.0[i][3] } else { 0. };
            }
        }
        M34(r)
    }
    pub fn dir(&self, v: V3) -> V3 {
        std::array::from_fn(|i| dot([self.0[i][0], self.0[i][1], self.0[i][2]], v))
    }
    pub fn point(&self, v: V3) -> V3 {
        let d = self.dir(v);
        std::array::from_fn(|i| d[i] + self.0[i][3])
    }
    pub fn pos(&self) -> V3 {
        std::array::from_fn(|i| self.0[i][3])
    }
    pub fn inverse(&self) -> M34 {
        let m = &self.0;
        let r: [V3; 3] = std::array::from_fn(|i| [m[i][0], m[i][1], m[i][2]]);
        let c = [cross(r[1], r[2]), cross(r[2], r[0]), cross(r[0], r[1])];
        let det = dot(r[0], c[0]);
        let k = if det.abs() > 1e-20 { 1. / det } else { 0. };
        let mut out = M34([[0.; 4]; 3]);
        for i in 0..3 {
            for j in 0..3 {
                out.0[i][j] = c[j][i] * k;
            }
        }
        let t = out.dir(self.pos());
        for i in 0..3 {
            out.0[i][3] = -t[i];
        }
        out
    }
}
