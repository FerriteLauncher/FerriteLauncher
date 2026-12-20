//! A small software renderer that draws a player model with a skin and a
//! cape, seen from any side, for previews.
//!
//! The model is the game's: boxes for the head, body, arms and legs with
//! the second (outer) layer slightly larger around each, and the cape
//! hanging from the shoulders. Each box face is mapped to its part of the
//! skin the way the game maps it. The projection is orthographic, so each
//! face is filled with an exact affine mapping, pixel by pixel, with a
//! depth buffer. Drawing at twice the size and averaging smooths the
//! edges.

use crate::texture::{CapeTexture, Image, SkinModel, SkinTexture};

/// What to draw and from where.
#[derive(Debug, Clone, Copy)]
pub struct Scene<'a> {
    pub skin: &'a SkinTexture,
    pub model: SkinModel,
    pub cape: Option<&'a CapeTexture>,
    /// Turn around the vertical axis in degrees: 0 shows the front, 180
    /// the back, positive turns the player to their right (so their left
    /// side comes into view).
    pub yaw: f32,
    /// Tilt in degrees: positive looks down from above.
    pub pitch: f32,
    /// Draw the outer layer (hat, jacket, sleeves, trousers).
    pub outer_layer: bool,
}

/// A view that shows the front, a little from the side and above.
pub const FRONT_YAW: f32 = 25.0;
pub const DEFAULT_PITCH: f32 = 10.0;

/// Draw `scene` into a transparent `width` x `height` picture.
pub fn render(scene: &Scene<'_>, width: u32, height: u32) -> Image {
    const SS: u32 = 2;
    let mut canvas = Canvas::new(width * SS, height * SS);
    let view = View::new(scene.yaw, scene.pitch, width * SS, height * SS);
    let parts = parts(scene.model);
    let skin = scene.skin.image();
    for part in &parts {
        canvas.draw_box(&view, &part.base, skin, 1);
    }
    if scene.outer_layer {
        for part in &parts {
            canvas.draw_box(&view, &part.outer, skin, 1);
        }
    }
    if let Some(cape) = scene.cape {
        canvas.draw_box(&view, &cape_box(), cape.image(), cape.scale());
    }
    canvas.downsample(SS)
}

type V3 = [f32; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Row-major 3 x 3 matrix.
#[derive(Debug, Clone, Copy)]
struct M3([[f32; 3]; 3]);

impl M3 {
    fn identity() -> Self {
        M3([[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]])
    }

    fn rot_x(deg: f32) -> Self {
        let (s, c) = deg.to_radians().sin_cos();
        M3([[1., 0., 0.], [0., c, -s], [0., s, c]])
    }

    fn rot_y(deg: f32) -> Self {
        let (s, c) = deg.to_radians().sin_cos();
        M3([[c, 0., s], [0., 1., 0.], [-s, 0., c]])
    }

    fn mul(&self, o: &M3) -> M3 {
        let mut r = [[0.; 3]; 3];
        for (i, row) in r.iter_mut().enumerate() {
            for (j, cell) in row.iter_mut().enumerate() {
                *cell = (0..3).map(|k| self.0[i][k] * o.0[k][j]).sum();
            }
        }
        M3(r)
    }

    fn apply(&self, v: V3) -> V3 {
        [dot(self.0[0], v), dot(self.0[1], v), dot(self.0[2], v)]
    }
}

/// An axis-aligned box of the model with its place on the texture.
#[derive(Debug, Clone, Copy)]
struct Cuboid {
    /// Corner with the smallest coordinates, before inflating.
    min: V3,
    /// Width (x), height (y), depth (z) in model pixels.
    size: V3,
    /// Texture position of the box's layout.
    uv: (u32, u32),
    /// Grown on every side by this much (the outer layer).
    inflate: f32,
    /// Rotation applied around `pivot` after building the box.
    rotation: M3,
    pivot: V3,
}

impl Cuboid {
    fn new(min: V3, size: V3, uv: (u32, u32), inflate: f32) -> Self {
        Self {
            min,
            size,
            uv,
            inflate,
            rotation: M3::identity(),
            pivot: [0.; 3],
        }
    }
}

struct Part {
    base: Cuboid,
    outer: Cuboid,
}

/// The player model in model pixels: feet at y = 0, head top at y = 32,
/// facing +z; the player's right side is at -x.
fn parts(model: SkinModel) -> Vec<Part> {
    let arm = match model {
        SkinModel::Classic => 4.,
        SkinModel::Slim => 3.,
    };
    let part = |min: V3, size: V3, base: (u32, u32), outer: (u32, u32), inflate: f32| Part {
        base: Cuboid::new(min, size, base, 0.),
        outer: Cuboid::new(min, size, outer, inflate),
    };
    vec![
        part([-4., 24., -4.], [8., 8., 8.], (0, 0), (32, 0), 0.5),
        part([-4., 12., -2.], [8., 12., 4.], (16, 16), (16, 32), 0.25),
        part(
            [-4. - arm, 12., -2.],
            [arm, 12., 4.],
            (40, 16),
            (40, 32),
            0.25,
        ),
        part([4., 12., -2.], [arm, 12., 4.], (32, 48), (48, 48), 0.25),
        part([-4., 0., -2.], [4., 12., 4.], (0, 16), (0, 32), 0.25),
        part([0., 0., -2.], [4., 12., 4.], (16, 48), (0, 48), 0.25),
    ]
}

/// The cape: 10 x 16 x 1 hanging from the shoulders behind the body,
/// turned so its outer side faces back, and swung out a little at the
/// bottom.
fn cape_box() -> Cuboid {
    let mut c = Cuboid::new([-5., -16., -0.5], [10., 16., 1.], (0, 0), 0.);
    c.rotation = M3::rot_x(8.).mul(&M3::rot_y(180.));
    c.pivot = [0., 24., -2.5];
    c
}

/// One face: corner `origin`, `u` along the texture's x, `v` along its y
/// (downwards in the picture), the texture rectangle, and the outward
/// normal, all before the box's rotation.
struct Face {
    origin: V3,
    u: V3,
    v: V3,
    rect: (u32, u32, u32, u32),
    normal: V3,
}

fn faces(c: &Cuboid) -> [Face; 6] {
    let i = c.inflate;
    let [x0, y0, z0] = [c.min[0] - i, c.min[1] - i, c.min[2] - i];
    let [x1, y1, z1] = [
        c.min[0] + c.size[0] + i,
        c.min[1] + c.size[1] + i,
        c.min[2] + c.size[2] + i,
    ];
    let (w, h, d) = (c.size[0] as u32, c.size[1] as u32, c.size[2] as u32);
    let (u, v) = c.uv;
    let (fw, fh, fd) = (x1 - x0, y1 - y0, z1 - z0);
    [
        // Front: the player's face side.
        Face {
            origin: [x0, y1, z1],
            u: [fw, 0., 0.],
            v: [0., -fh, 0.],
            rect: (u + d, v + d, w, h),
            normal: [0., 0., 1.],
        },
        // Back.
        Face {
            origin: [x1, y1, z0],
            u: [-fw, 0., 0.],
            v: [0., -fh, 0.],
            rect: (u + 2 * d + w, v + d, w, h),
            normal: [0., 0., -1.],
        },
        // The player's right side (-x).
        Face {
            origin: [x0, y1, z0],
            u: [0., 0., fd],
            v: [0., -fh, 0.],
            rect: (u, v + d, d, h),
            normal: [-1., 0., 0.],
        },
        // The player's left side (+x).
        Face {
            origin: [x1, y1, z1],
            u: [0., 0., -fd],
            v: [0., -fh, 0.],
            rect: (u + d + w, v + d, d, h),
            normal: [1., 0., 0.],
        },
        // Top.
        Face {
            origin: [x0, y1, z0],
            u: [fw, 0., 0.],
            v: [0., 0., fd],
            rect: (u + d, v, w, d),
            normal: [0., 1., 0.],
        },
        // Bottom.
        Face {
            origin: [x0, y0, z0],
            u: [fw, 0., 0.],
            v: [0., 0., fd],
            rect: (u + d + w, v, w, d),
            normal: [0., -1., 0.],
        },
    ]
}

/// Model space to the canvas: turned, then scaled so the player fills
/// the height.
struct View {
    rotation: M3,
    scale: f32,
    center: (f32, f32),
}

impl View {
    fn new(yaw: f32, pitch: f32, width: u32, height: u32) -> Self {
        // The player is 32 model pixels tall; leave room for the hat,
        // the tilt and a margin.
        let scale = (height as f32 / 40.).min(width as f32 / 26.);
        Self {
            rotation: M3::rot_x(pitch).mul(&M3::rot_y(-yaw)),
            scale,
            center: (width as f32 / 2., height as f32 / 2.),
        }
    }

    /// Canvas x, y and depth (larger is nearer) of a model point.
    fn project(&self, p: V3) -> V3 {
        let r = self.rotation.apply(sub(p, [0., 16., 0.]));
        [
            self.center.0 + r[0] * self.scale,
            self.center.1 - r[1] * self.scale,
            r[2],
        ]
    }
}

struct Canvas {
    width: u32,
    height: u32,
    /// Straight RGBA in 0..1.
    color: Vec<[f32; 4]>,
    depth: Vec<f32>,
}

impl Canvas {
    fn new(width: u32, height: u32) -> Self {
        let n = width as usize * height as usize;
        Self {
            width,
            height,
            color: vec![[0.; 4]; n],
            depth: vec![f32::NEG_INFINITY; n],
        }
    }

    fn draw_box(&mut self, view: &View, cuboid: &Cuboid, texture: &Image, tex_scale: u32) {
        let place = |p: V3| add(cuboid.rotation.apply(sub(p, [0.; 3])), cuboid.pivot);
        // Light from the front, above and to the viewer's left.
        let light = {
            let l: V3 = [-0.35, 0.55, 0.75];
            let n = dot(l, l).sqrt();
            [l[0] / n, l[1] / n, l[2] / n]
        };
        for face in faces(cuboid) {
            let normal = view.rotation.apply(cuboid.rotation.apply(face.normal));
            if normal[2] <= 1e-4 {
                continue;
            }
            let shade = 0.6 + 0.4 * dot(normal, light).max(0.);
            let o = view.project(place(face.origin));
            let pu = view.project(place(add(face.origin, face.u)));
            let pv = view.project(place(add(face.origin, face.v)));
            let a = sub(pu, o);
            let b = sub(pv, o);
            self.fill(o, a, b, |s, t| {
                let (rx, ry, rw, rh) = face.rect;
                let tx = (rx as f32 + s * rw as f32) * tex_scale as f32;
                let ty = (ry as f32 + t * rh as f32) * tex_scale as f32;
                let (tx, ty) = (tx as u32, ty as u32);
                if tx >= texture.width || ty >= texture.height {
                    return None;
                }
                let p = texture.get(tx, ty);
                Some([
                    p[0] as f32 / 255. * shade,
                    p[1] as f32 / 255. * shade,
                    p[2] as f32 / 255. * shade,
                    p[3] as f32 / 255.,
                ])
            });
        }
    }

    /// Fill the parallelogram `o + s a + t b` (s, t in 0..1) with the
    /// colours `sample` gives.
    fn fill(&mut self, o: V3, a: V3, b: V3, sample: impl Fn(f32, f32) -> Option<[f32; 4]>) {
        let det = a[0] * b[1] - a[1] * b[0];
        if det.abs() < 1e-6 {
            return;
        }
        let xs = [o[0], o[0] + a[0], o[0] + b[0], o[0] + a[0] + b[0]];
        let ys = [o[1], o[1] + a[1], o[1] + b[1], o[1] + a[1] + b[1]];
        let clamp = |v: f32, max: u32| v.clamp(0., max as f32) as u32;
        let min_x = clamp(
            xs.iter().copied().fold(f32::INFINITY, f32::min).floor(),
            self.width,
        );
        let max_x = clamp(
            xs.iter().copied().fold(f32::NEG_INFINITY, f32::max).ceil(),
            self.width,
        );
        let min_y = clamp(
            ys.iter().copied().fold(f32::INFINITY, f32::min).floor(),
            self.height,
        );
        let max_y = clamp(
            ys.iter().copied().fold(f32::NEG_INFINITY, f32::max).ceil(),
            self.height,
        );
        for py in min_y..max_y {
            for px in min_x..max_x {
                let dx = px as f32 + 0.5 - o[0];
                let dy = py as f32 + 0.5 - o[1];
                let s = (dx * b[1] - dy * b[0]) / det;
                let t = (a[0] * dy - a[1] * dx) / det;
                if !(0. ..1.).contains(&s) || !(0. ..1.).contains(&t) {
                    continue;
                }
                let z = o[2] + s * a[2] + t * b[2];
                let i = py as usize * self.width as usize + px as usize;
                if z < self.depth[i] - 1e-4 {
                    continue;
                }
                let Some(c) = sample(s, t) else { continue };
                let alpha = c[3];
                if alpha <= 0.0 {
                    continue;
                }
                let dst = &mut self.color[i];
                if alpha >= 0.999 {
                    *dst = c;
                } else {
                    // Over whatever is behind, which may be transparent.
                    let out_a = alpha + dst[3] * (1. - alpha);
                    for k in 0..3 {
                        dst[k] = (c[k] * alpha + dst[k] * dst[3] * (1. - alpha)) / out_a;
                    }
                    dst[3] = out_a;
                }
                if alpha >= 0.5 {
                    self.depth[i] = z;
                }
            }
        }
    }

    /// Average `factor` x `factor` blocks into one pixel.
    fn downsample(&self, factor: u32) -> Image {
        let (w, h) = (self.width / factor, self.height / factor);
        let mut out = Image::new(w, h);
        let n = (factor * factor) as f32;
        for y in 0..h {
            for x in 0..w {
                // Average premultiplied, so transparent pixels add no
                // colour to the edges.
                let mut acc = [0f32; 4];
                for sy in 0..factor {
                    for sx in 0..factor {
                        let c =
                            self.color[((y * factor + sy) * self.width + x * factor + sx) as usize];
                        for k in 0..3 {
                            acc[k] += c[k] * c[3];
                        }
                        acc[3] += c[3];
                    }
                }
                let a = acc[3] / n;
                let px = if a <= 0. {
                    [0, 0, 0, 0]
                } else {
                    let to = |v: f32| (v * 255.).round().clamp(0., 255.) as u8;
                    [
                        to(acc[0] / acc[3]),
                        to(acc[1] / acc[3]),
                        to(acc[2] / acc[3]),
                        to(a),
                    ]
                };
                out.set(x, y, px);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::texture::tests::solid;

    /// A skin whose every face of every box has its own colour, so a
    /// pixel of the picture tells which face it shows.
    fn marked_skin() -> SkinTexture {
        let mut i = solid(64, 64, [0, 0, 0, 0]);
        let mut paint = |x0: u32, y0: u32, w: u32, h: u32, c: [u8; 4]| {
            for y in y0..y0 + h {
                for x in x0..x0 + w {
                    i.set(x, y, c);
                }
            }
        };
        // Head: front red, back green, top blue, right side yellow.
        paint(8, 8, 8, 8, [255, 0, 0, 255]);
        paint(24, 8, 8, 8, [0, 255, 0, 255]);
        paint(8, 0, 8, 8, [0, 0, 255, 255]);
        paint(0, 8, 8, 8, [255, 255, 0, 255]);
        // Body front white.
        paint(20, 20, 8, 12, [255, 255, 255, 255]);
        // Right arm front (classic) magenta.
        paint(44, 20, 4, 12, [255, 0, 255, 255]);
        SkinTexture::from_image(i).unwrap()
    }

    fn scene(skin: &SkinTexture, yaw: f32, pitch: f32) -> Scene<'_> {
        Scene {
            skin,
            model: SkinModel::Classic,
            cape: None,
            yaw,
            pitch,
            outer_layer: true,
        }
    }

    /// The dominant channel at (x, y), ignoring the shading.
    fn hue(img: &Image, x: u32, y: u32) -> [bool; 3] {
        let p = img.get(x, y);
        assert!(p[3] > 200, "transparent at {x},{y}: {p:?}");
        let m = p[0].max(p[1]).max(p[2]) as u32;
        [0, 1, 2].map(|k| p[k] as u32 * 10 > m * 7)
    }

    #[test]
    fn front_and_back() {
        let skin = marked_skin();
        let (w, h) = (130, 200);
        // Head centre: model y 28 -> canvas y = h/2 - 12 * scale.
        let scale = (h as f32 / 40.).min(w as f32 / 26.);
        let head_y = (h as f32 / 2. - 12. * scale) as u32;
        let front = render(&scene(&skin, 0., 0.), w, h);
        assert_eq!(hue(&front, w / 2, head_y), [true, false, false]);
        let body_y = (h as f32 / 2. - 2. * scale) as u32;
        assert_eq!(hue(&front, w / 2, body_y), [true, true, true]);
        // The player's right arm is on the viewer's left.
        let arm_x = (w as f32 / 2. - 6. * scale) as u32;
        assert_eq!(hue(&front, arm_x, body_y), [true, false, true]);
        let back = render(&scene(&skin, 180., 0.), w, h);
        assert_eq!(hue(&back, w / 2, head_y), [false, true, false]);
        // Corners stay transparent.
        assert_eq!(front.get(0, 0)[3], 0);
    }

    #[test]
    fn sides_and_top() {
        let skin = marked_skin();
        let (w, h) = (130, 200);
        let scale = (h as f32 / 40.).min(w as f32 / 26.);
        let head_y = (h as f32 / 2. - 12. * scale) as u32;
        // Turned so the player's right side faces the viewer.
        let right = render(&scene(&skin, -90., 0.), w, h);
        assert_eq!(hue(&right, w / 2, head_y), [true, true, false]);
        // From straight above, the head's top is all that shows at the centre.
        let top = render(&scene(&skin, 0., 90.), w, h);
        assert_eq!(hue(&top, w / 2, h / 2), [false, false, true]);
    }

    #[test]
    fn cape_shows_from_behind_only() {
        let skin = marked_skin();
        let mut cape = solid(64, 32, [0, 0, 0, 0]);
        for y in 1..17 {
            for x in 1..11 {
                cape.set(x, y, [0, 200, 255, 255]);
            }
        }
        let cape = CapeTexture::from_image(cape).unwrap();
        let (w, h) = (130, 200);
        let scale = (h as f32 / 40.).min(w as f32 / 26.);
        let mut s = scene(&skin, 180., 0.);
        s.cape = Some(&cape);
        let back = render(&s, w, h);
        let y = (h as f32 / 2. - 4. * scale) as u32;
        assert_eq!(hue(&back, w / 2, y), [false, true, true]);
        s.yaw = 0.;
        let front = render(&s, w, h);
        assert_eq!(hue(&front, w / 2, y), [true, true, true]);
    }
}
