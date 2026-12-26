//! The three looks: light, dark and Liquid Glass.
//! The glass follows the lens maths of Kyant's AndroidLiquidGlass (Apache 2.0). The backdrop is
//! our own picture, so a panel is a mesh whose edge looks up the picture a little further in.
use eframe::egui::{self, epaint, pos2, vec2, Color32, Mesh, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2};

#[derive(Clone, Copy, PartialEq)]
pub enum Look { Light, Dark, Glass }
impl Look {
    pub const ALL: [(Look, &'static str, &'static str); 3] = [(Look::Light, "light", "Light"), (Look::Dark, "dark", "Dark"), (Look::Glass, "glass", "Liquid Glass")];
    pub fn key(self) -> &'static str { Self::ALL.iter().find(|a| a.0 == self).unwrap().1 }
    pub fn named(s: &str) -> Option<Look> { Self::ALL.iter().find(|a| a.1 == s).map(|a| a.0) }
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub surface: Color32,
    /// quiet buttons
    pub field: Color32,
    pub ink: Color32,
    pub soft: Color32,
    pub line: Color32,
    pub accent: Color32,
    /// text on the accent
    pub on: Color32,
    pub bad: Color32,
}
const fn c(v: u32) -> Color32 { Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8) }

/// Greys are neutral so they do not colour the photos; green is kept for actions and results.
pub fn palette(l: Look) -> Palette {
    match l {
        Look::Light => Palette { bg: c(0xf0f1f0), surface: c(0xffffff), field: c(0xeff1f0), ink: c(0x141716), soft: c(0x5a605d), line: c(0xdde0de), accent: c(0x0b6b50), on: c(0xffffff), bad: c(0xb9202c) },
        Look::Dark => Palette { bg: c(0x101111), surface: c(0x1b1d1c), field: c(0x272a28), ink: c(0xeceeed), soft: c(0xa3a9a6), line: c(0x303432), accent: c(0x5fd3a6), on: c(0x06231a), bad: c(0xff8f89) },
        Look::Glass => Palette { bg: c(0x14262c), surface: c(0x122229), field: Color32::from_white_alpha(33), ink: c(0xffffff), soft: c(0xdbe3e2), line: Color32::from_white_alpha(66), accent: c(0xc9f7e1), on: c(0x06312a), bad: c(0xffc2bd) },
    }
}

const W: usize = 1600;
const H: usize = 1000;

/// The blades of a lens iris: large flat shapes with sharp edges, partly off the picture
fn wall_at(x: f32, y: f32) -> [f32; 3] {
    let mix = |a: [f32; 3], b: [f32; 3], t: f32| [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t);
    let rgb = |v: u32| [(v >> 16 & 255) as f32, (v >> 8 & 255) as f32, (v & 255) as f32];
    let mut col = mix(rgb(0x16333a), rgb(0x231f3c), ((x / W as f32 + y / H as f32) / 2.0).clamp(0.0, 1.0));
    let blades: [[u32; 7]; 2] = [
        [0x1d5a56, 0x23466f, 0x2b6d62, 0x1c3a60, 0x246058, 0x2d5380, 0x1a4a50],
        [0x4e2c4c, 0x3c2850, 0x5b3150, 0x352650, 0x532d4c, 0x432a50, 0x613552],
    ];
    for (k, (cx, cy, r, hole, turn)) in [(1240.0f32, 250.0f32, 640.0f32, 190.0f32, 0.25f32), (230.0, 900.0, 430.0, 120.0, 0.6)].into_iter().enumerate() {
        let (dx, dy) = (x - cx, y - cy);
        let d = dx.hypot(dy);
        if d > r + 1.0 { continue; }
        // blade i covers the outside of an edge that touches the hole; the last edge crossed is on top
        let step = std::f32::consts::TAU / 7.0;
        let mut c = col;
        let mut angle = dy.atan2(dx) - turn;
        angle = angle.rem_euclid(std::f32::consts::TAU);
        let first = (angle / step) as i32;
        for j in (0..3).rev() {
            let i = (first - j).rem_euclid(7);
            let a = turn + step * (i as f32 + 0.5);
            let out = dx * a.cos() + dy * a.sin() - hole;
            // the edge runs on past its corner, which makes the spiral of an iris
            let along = -dx * a.sin() + dy * a.cos();
            if along > -hole * 0.4816 { c = mix(c, rgb(blades[k][i as usize]), (out + 0.5).clamp(0.0, 1.0)); }
        }
        col = mix(col, c, (r - d + 0.5).clamp(0.0, 1.0));
    }
    col
}

pub struct Glass { wall: egui::TextureHandle, inside: egui::TextureHandle }

impl Glass {
    pub fn new(ctx: &egui::Context) -> Glass {
        use rayon::prelude::*;
        let px: Vec<[f32; 3]> = (0..W * H).into_par_iter().map(|i| wall_at((i % W) as f32 + 0.5, (i / W) as f32 + 0.5)).collect();
        let image = |w: usize, h: usize, v: Vec<[f32; 3]>| egui::ColorImage::new([w, h], v.into_iter().map(|c| Color32::from_rgb(c[0] as u8, c[1] as u8, c[2] as u8)).collect());
        // seen through a panel: slightly soft, richer, then tinted
        let (w, h) = (W / 2, H / 2);
        let inside = (0..w * h).into_par_iter().map(|i| {
            let (x, y) = ((i % w * 2) as i32, (i / w * 2) as i32);
            let mut s = [0.0; 3];
            for dy in -2..=3 { for dx in -2..=3 {
                let p = px[(y + dy).clamp(0, H as i32 - 1) as usize * W + (x + dx).clamp(0, W as i32 - 1) as usize];
                for k in 0..3 { s[k] += p[k] / 36.0; }
            } }
            let l = s[0] * 0.213 + s[1] * 0.715 + s[2] * 0.072;
            let tint = [8.0, 24.0, 32.0];
            [0, 1, 2].map(|k| (l + (s[k] - l) * 1.5).clamp(0.0, 255.0) * 0.64 + tint[k] * 0.36)
        }).collect();
        let o = egui::TextureOptions::LINEAR;
        Glass { wall: ctx.load_texture("wall", image(W, H, px), o), inside: ctx.load_texture("inside", image(w, h, inside), o) }
    }

    /// Where a point of the window lands on the picture, which covers the window
    fn uv(win: Rect, p: Pos2) -> Pos2 {
        let k = (win.width() / W as f32).max(win.height() / H as f32);
        let d = (p - win.center()) / k;
        pos2(0.5 + d.x / W as f32, 0.5 + d.y / H as f32)
    }

    pub fn paint_wall(&self, p: &Painter, win: Rect) {
        p.image(self.wall.id(), win, Rect::from_min_max(Self::uv(win, win.min), Self::uv(win, win.max)), Color32::WHITE);
    }

    fn panel(&self, p: &Painter, win: Rect, r: Rect, radius: f32) {
        // the outline as (corner centre or point, outward direction)
        let mut ring: Vec<(Pos2, Vec2)> = vec![];
        let c = r.shrink(radius);
        let quarter = std::f32::consts::FRAC_PI_2;
        let corners = [c.right_bottom(), c.left_bottom(), c.left_top(), c.right_top()];
        for k in 0..4 {
            for n in 0..=10 {
                let a = quarter * (k as f32 + n as f32 / 10.0);
                ring.push((corners[k], vec2(a.cos(), a.sin())));
            }
            let a = quarter * (k + 1) as f32;
            for n in 1..8 { ring.push((corners[k].lerp(corners[(k + 1) % 4], n as f32 / 8.0), vec2(a.cos(), a.sin()))); }
        }
        let n = ring.len() as u32;
        const EDGE: f32 = 16.0;
        const BEND: f32 = 30.0;
        let depths = [-0.5f32, 0.5, 1.5, 3.0, 5.0, 7.5, 10.0, 13.0, EDGE];
        let mut m = Mesh::with_texture(self.inside.id());
        for d in depths {
            let u = 1.0 - d.max(0.0) / EDGE;
            let bend = BEND * (1.0 - (1.0 - u * u).max(0.0).sqrt());
            for (o, dir) in &ring {
                let at = *o + *dir * (radius - d);
                let color = if d < 0.0 { Color32::TRANSPARENT } else { Color32::WHITE };
                m.vertices.push(epaint::Vertex { pos: at, uv: Self::uv(win, at - *dir * bend), color });
            }
        }
        let join = |m: &mut Mesh, a: u32, b: u32| for i in 0..n {
            let j = (i + 1) % n;
            m.add_triangle(a + i, a + j, b + i);
            m.add_triangle(a + j, b + j, b + i);
        };
        for k in 0..depths.len() as u32 - 1 { join(&mut m, k * n, (k + 1) * n); }
        let last = (depths.len() as u32 - 1) * n;
        let mid = m.vertices.len() as u32;
        m.vertices.push(epaint::Vertex { pos: r.center(), uv: Self::uv(win, r.center()), color: Color32::WHITE });
        for i in 0..n { m.add_triangle(last + i, last + (i + 1) % n, mid); }
        p.add(Shape::mesh(m));

        // one bright hairline, strongest at the top left and bottom right
        let mut m = Mesh::default();
        for (d, on) in [(-0.4, 0.0), (0.2, 1.0), (0.8, 1.0), (1.5, 0.0f32)] {
            for (o, dir) in &ring {
                let at = *o + *dir * (radius - d);
                let t = ((at.x - r.left()) / r.width() + (at.y - r.top()) / r.height()) / 2.0;
                let a = if t < 0.35 { 0.75 - 0.47 * t / 0.35 } else if t < 0.6 { 0.28 - 0.08 * (t - 0.35) / 0.25 } else { 0.2 + 0.42 * (t - 0.6) / 0.4 };
                m.colored_vertex(at, Color32::from_white_alpha((255.0 * a.clamp(0.0, 1.0) * on) as u8));
            }
        }
        for k in 0..3 { join(&mut m, k * n, (k + 1) * n); }
        p.add(Shape::mesh(m));
    }
}

/// A card, or a floating bar when `solid`. Bars let little through because photos pass under them.
pub fn panel(p: &Painter, glass: Option<&Glass>, pal: &Palette, win: Rect, r: Rect, radius: f32, solid: bool) {
    let shade = |y, blur, a| p.add(epaint::Shadow { offset: [0, y], blur, spread: 0, color: Color32::from_black_alpha(a) }.as_shape(r, radius as u8));
    match glass {
        Some(g) => {
            if solid { shade(8, 24, 76) } else { shade(5, 18, 61) };
            g.panel(p, win, r, radius);
            if solid { p.rect_filled(r.shrink(1.0), radius - 1.0, Color32::from_rgba_unmultiplied(10, 26, 33, 140)); }
        }
        None => {
            if solid { shade(8, 28, 26); }
            p.rect(r, radius, pal.surface, Stroke::new(1.0, pal.line), StrokeKind::Inside);
        }
    }
}
