//! The R10 records many exposures in coarser steps than 14 bits and then multiplies each
//! sensor column by its own gain. Values therefore sit near offset + gain * n, with gains
//! that differ by column and drift slowly down the frame. Knowing them lets the coder send
//! the step number n and a tiny remainder instead of a full 14-bit difference.
use crate::coder::{Coder, T, TB};

pub const RMAX: usize = 33;
const FR: usize = 16;
const NEAR: i32 = 26; // step numbers close to black get their own statistics
pub const WIDE: usize = 5;
/// table units: gain 1/GU, offset 1/OU
const GU: f32 = 8192.0;
const OU: f32 = 8.0;

#[derive(Clone, Copy)]
pub struct Col {
    pub o: f32,
    pub g: f32,
    a: f32,
    b: f32,
    c: f32,
}
impl Col {
    fn new(o: f32, g: f32) -> Self {
        Col { o, g, a: 0.05, b: 0.0, c: 4e-9 * g * g }
    }
    #[inline(always)]
    pub fn center(&self, n: i32) -> f32 {
        self.o + self.g * n as f32
    }
    #[inline(always)]
    pub fn index(&self, v: f32) -> i32 {
        let x = (v - self.o) / self.g + 0.5;
        let i = x as i32;
        i - (x < i as f32) as i32
    }
    /// Kalman step: `v` was seen for step `n`
    #[inline(always)]
    pub fn track(&mut self, n: i32, v: f32) {
        let n = n as f32;
        self.a += Q_O;
        self.c += Q_G * self.g * self.g;
        let e = (v - (self.o + self.g * n)).max(-2.0).min(2.0);
        let p0 = self.a + n * self.b;
        let p1 = self.b + n * self.c;
        let s = 1.0 / (NOISE + p0 + n * p1);
        let (k0, k1) = (p0 * s, p1 * s);
        self.o += k0 * e;
        self.g += k1 * e;
        self.a -= k0 * p0;
        self.b -= k0 * p1;
        self.c -= k1 * p1;
    }
}
pub const NOISE: f32 = 0.6;
pub const Q_O: f32 = 1e-4;
pub const Q_G: f32 = 1.5e-11;

pub struct Plane {
    pub base: i32,
    pub cols: Vec<Col>,
    pub half: i32,
    pub cnt: Vec<[u32; RMAX]>,
    pub near: Vec<[u32; RMAX]>,
}
impl Plane {
    /// `t` holds base, then per column gain (1/2^14) and offset (1/16)
    pub fn new(base: i32, t: &[(i32, i32)]) -> Self {
        let cols: Vec<Col> = t.iter().map(|&(g, o)| Col::new(o as f32 / OU, g as f32 / GU)).collect();
        let m = t.iter().map(|x| x.0).max().unwrap_or(0) as f32 / GU;
        let half = ((m * 0.5) as i32 + 3).min(RMAX as i32 / 2);
        Plane { base, cols, half, cnt: vec![[2; RMAX]; FR * WIDE], near: vec![[0; RMAX]; FR * (NEAR as usize + 1)] }
    }
    /// Statistics slots for step `n`: (general, near black)
    #[inline(always)]
    pub fn slots(n: i32, fb: usize) -> (usize, usize) {
        let w = (n > 12) as usize + (n > 30) as usize + (n > 80) as usize + (n > 200) as usize;
        let m = n + 8;
        let m = if m >= 0 && m < NEAR { m } else { NEAR };
        (w * FR + fb, m as usize * FR + fb)
    }
    #[inline(always)]
    pub fn split(c: f32) -> (i32, usize) {
        let i = c as i32 - (c < 0.0) as i32;
        let f = c - i as f32;
        let b = ((f * FR as f32) as i32).clamp(0, FR as i32 - 1) as usize;
        (i, b)
    }
}

/// How one plane of a strip is coded
#[allow(clippy::large_enum_variant)]
pub enum Plan {
    Plain,
    Steps(Plane),
}

pub type Table = Vec<(i32, i32)>;

/// Codes the column tables of one plane, strip after strip; each strip starts from the last.
pub fn tables<C: Coder>(c: &mut C, w: usize, strips: &mut [Option<(i32, Table)>]) {
    const M: i32 = 64;
    let mut cnt = vec![[1u32; 2 * M as usize + 2]; 4];
    let mut num = |c: &mut C, slot: usize, v: i32| -> i32 {
        let n = &mut cnt[slot];
        let mut cum = [0u32; 2 * M as usize + 2];
        let mut a = 0;
        for (x, y) in cum.iter_mut().zip(n.iter()) {
            a += y;
            *x = a;
        }
        let last = 2 * M + 1;
        let s = c.code(if v.abs() <= M { v + M } else { last }, M, 4, 0, last, |i| {
            if i >= last { T } else { (cum[i as usize] as u64 * (T - 256) as u64 / a as u64) as u32 + i as u32 + 1 }
        });
        n[s as usize] += 16;
        if s < last {
            return s - M;
        }
        let bits = |c: &mut C, v: i32| c.code(v, 0, 256, 0, 65535, |i| ((i + 1) as u32) << (TB - 16));
        let u = v as u32;
        let hi = bits(c, (u >> 16) as i32) as u32;
        (hi << 16 | bits(c, (u & 65535) as i32) as u32) as i32
    };
    let mut prev: Option<Table> = None;
    for st in strips.iter_mut() {
        let on = num(c, 0, st.is_some() as i32) == 1;
        if !on {
            *st = None;
            continue;
        }
        let (b, src) = st.take().unwrap_or((0, vec![]));
        let b = num(c, 0, b);
        let mut t: Table = Vec::with_capacity(w);
        for x in 0..w {
            let (g, o) = src.get(x).copied().unwrap_or((0, 0));
            let (pg, po, k) = match &prev {
                Some(p) => (p[x].0, p[x].1, 2),
                None if x > 0 => (t[x - 1].0, t[x - 1].1, 0),
                None => (0, 0, 0),
            };
            let g = pg.wrapping_add(num(c, k, g.wrapping_sub(pg)));
            let o = po.wrapping_add(num(c, k + 1, o.wrapping_sub(po)));
            t.push((g, o));
        }
        prev = Some(t.clone());
        *st = Some((b, t));
    }
}

/// Damaged archives must fail, not crash or loop.
pub fn sane(t: &Table) -> bool {
    t.iter().all(|&(g, o)| g as f32 > 1.5 * GU && (g as f32) < 32.0 * GU && (o as f32).abs() < 64.0 * OU)
}
pub fn gains(t: &Table) -> Vec<f32> {
    t.iter().map(|x| x.0 as f32 / GU).collect()
}

// ---------- encoder side only: any estimate is valid, better ones just save more ----------

struct Phasor(Vec<(f32, f32)>);
impl Phasor {
    fn new() -> Self {
        Phasor((0..4096).map(|i| { let a = i as f32 * std::f32::consts::TAU / 4096.0; (a.cos(), a.sin()) }).collect())
    }
    fn sum(&self, v: &[f32], g: f32) -> (f32, f32) {
        let k = 4096.0 / g;
        let (mut s, mut c) = (0.0, 0.0);
        for x in v {
            let (a, b) = self.0[(x * k) as i64 as usize & 4095];
            c += a;
            s += b;
        }
        (c / v.len() as f32, s / v.len() as f32)
    }
}

/// Finds the step size of a whole plane, or None when there is no usable structure.
pub fn detect(px: &[i32], w: usize, h: usize, base: i32) -> Option<f32> {
    let ph = Phasor::new();
    let mut cols = vec![];
    for i in 0..96 {
        let x = w / 10 + i * (w * 8 / 10) / 96;
        let mut v: Vec<f32> = (0..h).step_by(2).map(|y| (px[y * w + x] - base) as f32).filter(|v| *v > -400.0 && *v < 7000.0).collect();
        if v.len() < 400 { continue; }
        v.sort_by(f32::total_cmp);
        // narrow band of values: insensitive to small gain differences
        let a = v.len() / 20;
        let mut e = a;
        while e < v.len() && v[e] - v[a] < 260.0 { e += 1; }
        if e - a >= 150 { cols.push(v[a..e].to_vec()); }
    }
    if cols.len() < 20 { return None; }
    let mut best = (0.0f32, 0.0f32);
    let mut g = 3.2f32;
    while g < 24.0 {
        let s: f32 = cols.iter().filter(|v| v[v.len() * 9 / 10] - v[v.len() / 10] > 2.0 * g).map(|v| { let (c, s) = ph.sum(v, g); (c * c + s * s - 1.0 / v.len() as f32).max(0.0) }).sum::<f32>() / cols.len() as f32;
        if s > best.0 { best = (s, g); }
        g *= 1.002;
    }
    (best.0.sqrt() > MIN_COH).then_some(best.1)
}
pub const MIN_COH: f32 = 0.2;

/// Column table for one strip. `near` = gains of an earlier strip, if any.
/// Also returns the mean sharpness (1 = perfect steps).
pub fn fit(px: &[i32], w: usize, h: usize, base: i32, hi: i32, g0: f32, near: Option<&[f32]>) -> (Vec<(i32, i32)>, f32) {
    let ph = Phasor::new();
    let mut out = vec![];
    let mut coh = 0.0;
    for x in 0..w {
        let mut v: Vec<f32> = (0..h).filter(|y| px[y * w + x] < hi).map(|y| (px[y * w + x] - base) as f32).collect();
        let raw = v.clone();
        if v.len() < 32 {
            out.push(((near.map_or(g0, |n| n[x]) * GU) as i32, (g0 * 0.5 * OU) as i32));
            continue;
        }
        v.sort_by(f32::total_cmp);
        let n = v.len();
        let mut c = near.map_or(g0, |n| n[x]);
        let mut range = if near.is_some() { 0.003 } else { 0.012 };
        let mut best = (-1.0, c, 0.0);
        // widen the band of values used as the gain gets known better
        for q in [n / 2, n * 3 / 4, n] {
            let mut e = q;
            let lim = if q == n { 1e9 } else { 1200.0 };
            while e > 40 && v[e - 1] - v[0] > lim { e -= 1; }
            let s = &v[..e];
            let spread = (s[e - 1].abs()).max(200.0);
            let step = 0.12 * c / spread; // relative gain step: an eighth of a cycle at the top
            let k = (range / step).ceil().min(400.0) as i32;
            best = (-1.0, c, 0.0);
            for i in -k..=k {
                let g = c * (1.0 + i as f32 * step);
                let (a, b) = ph.sum(s, g);
                let m = a * a + b * b;
                if m > best.0 { best = (m, g, b.atan2(a) / std::f32::consts::TAU * g); }
            }
            c = best.1;
            range = (step * 2.0).min(range);
        }
        // settle on the state that holds at the top of the strip
        let mut s = Col::new(best.2, best.1);
        for pass in 0..2 {
            s = Col::new(s.o, s.g);
            s.a = 0.5;
            s.c = 1e-7 * s.g * s.g;
            let mut f = |t: &f32| { let n = s.index(*t); s.track(n, *t) };
            if pass == 0 { raw.iter().for_each(&mut f) } else { raw.iter().rev().for_each(&mut f) }
        }
        let ok = s.g > c * 0.98 && s.g < c * 1.02;
        let (g, o) = if ok { (s.g, s.o) } else { (best.1, best.2) };
        let o = o - (o / g).floor() * g;
        out.push(((g * GU).round() as i32, (o * OU).round() as i32));
        coh += best.0.max(0.0).sqrt();
    }
    (out, coh / w as f32)
}
