//! Pixel model for mosaic raw planes.
//!
//! Each sample is predicted by online least squares over same-colour and cross-colour
//! neighbours, then coded with a mixture of Gaussians whose widths follow local activity
//! and brightness (sensor noise). Only + - * / sqrt on IEEE floats are used and Rust never
//! fuses or reorders them, so encoder and decoder agree across machines.
use crate::{coder::*, lattice};

const ZR: i64 = 9; // table covers +-ZR sigma
const ZB: u32 = 8; // 256 table steps per sigma
const FB: u32 = 8; // interpolation bits

pub struct Gauss(Vec<u32>);
impl Gauss {
    pub fn new() -> Self {
        let n = (2 * ZR) << ZB;
        let exp_neg = |x: f64| {
            // exp(-x) by scaling and Taylor, basic operations only
            let y = x / 1024.0;
            let (mut t, mut s) = (1.0f64, 1.0f64);
            for k in 1..14 {
                t = t * y / k as f64;
                s += t;
            }
            for _ in 0..10 {
                s = s * s;
            }
            1.0 / s
        };
        Gauss((0..=n + 1).map(|i| {
            let z = (i - (ZR << ZB)) as f64 / (1 << ZB) as f64;
            let a = if z < 0.0 { -z } else { z };
            let (mut t, mut s) = (a, a);
            let mut k = 1.0;
            while t > 1e-18 * s && k < 400.0 {
                k += 2.0;
                t = t * a * a / k;
                s += t;
            }
            let p = 0.3989422804014327 * exp_neg(a * a * 0.5) * s;
            let c = if z < 0.0 { 0.5 - p } else { 0.5 + p };
            (c.max(0.0).min(1.0) * (1u64 << 30) as f64) as u32
        }).scan(0, |m, v| { *m = v.max(*m); Some(*m) }).collect())
    }
    /// CDF scaled to 2^30, exactly monotone in z
    #[inline(always)]
    fn at(&self, z: f32) -> u32 {
        let l = ((ZR << ZB) << FB) as f32;
        let q = z * (1 << (ZB + FB)) as f32;
        let q = if q > -l { q } else { -l };
        let q = if q < l { q } else { l };
        let i = (q + l) as u32;
        let j = (i >> FB) as usize;
        let f = i & ((1 << FB) - 1);
        let (a, b) = (self.0[j], self.0[j + 1]);
        a + (((b - a) as u64 * f as u64) >> FB) as u32
    }
}

pub const N: usize = 40;
type V = [f32; N];

/// Recursive least squares via normal equations, re-solved every few samples.
struct Ols {
    a: Box<[V; N]>,
    b: V,
    w: V,
    n: usize,
    lam: f32,
    reg: f32,
    every: u32,
    cnt: u32,
}
impl Ols {
    fn new(n: usize, lam: f32, every: u32) -> Self {
        let mut w = [0.0; N];
        w[0] = 0.5;
        w[1] = 0.5;
        Ols { a: Box::new([[0.0; N]; N]), b: [0.0; N], w, n, lam, reg: 1.0, every, cnt: 0 }
    }
    #[inline(always)]
    fn predict(&self, x: &V) -> f32 {
        let mut s = [0.0f32; 8];
        for (w, x) in self.w.chunks_exact(8).zip(x.chunks_exact(8)) {
            for i in 0..8 {
                s[i] += w[i] * x[i];
            }
        }
        ((s[0] + s[4]) + (s[1] + s[5])) + ((s[2] + s[6]) + (s[3] + s[7]))
    }
    #[inline(always)]
    fn update(&mut self, x: &V, y: f32, wt: f32) {
        let l = self.lam;
        for i in 0..self.n {
            let t = x[i] * wt;
            let row = &mut self.a[i];
            let m = (i / 8 + 1) * 8;
            for (r, x) in row[..m].chunks_exact_mut(8).zip(x[..m].chunks_exact(8)) {
                for j in 0..8 {
                    r[j] = r[j] * l + t * x[j];
                }
            }
        }
        let t = y * wt;
        for i in 0..N {
            self.b[i] = self.b[i] * l + t * x[i];
        }
        self.cnt += 1;
        if self.cnt >= self.every {
            self.cnt = 0;
            self.solve();
        }
    }
    #[inline(always)]
    fn solve(&mut self) {
        let n = self.n;
        let mut l = [[0.0f32; N]; N]; // row-major lower factor
        let mut inv = [0.0f32; N];
        let mut z = [0.0f32; N];
        for i in 0..n {
            for j in 0..=i {
                let mut acc = [0.0f32; 8];
                for (p, q) in l[i][..(j + 7) / 8 * 8].chunks_exact(8).zip(l[j][..(j + 7) / 8 * 8].chunks_exact(8)) {
                    for k in 0..8 {
                        acc[k] += p[k] * q[k];
                    }
                }
                let s = ((acc[0] + acc[4]) + (acc[1] + acc[5])) + ((acc[2] + acc[6]) + (acc[3] + acc[7]));
                let v = self.a[i][j] - s;
                if i == j {
                    let v = v + self.reg + self.a[i][i] * 1e-5;
                    if !(v > 1e-6) {
                        return;
                    }
                    let r = v.sqrt();
                    inv[i] = 1.0 / r;
                    // diagonal kept out of `l` so padded dot products stay correct
                } else {
                    l[i][j] = v * inv[j];
                }
            }
            let mut s = self.b[i];
            for k in 0..i {
                s -= l[i][k] * z[k];
            }
            z[i] = s * inv[i];
        }
        for i in (0..n).rev() {
            let w = z[i] * inv[i];
            z[i] = w;
            for k in 0..i {
                z[k] -= l[i][k] * w;
            }
        }
        if z.iter().all(|v| *v > -1e3 && *v < 1e3) {
            self.w = z;
        }
    }
}

const PAD: usize = 6;
/// Rolling rows with replicated borders
struct Rows {
    s: usize,
    v: Vec<f32>,
}
impl Rows {
    fn new(w: usize) -> Self {
        let s = w + 2 * PAD;
        Rows { s, v: vec![0.0; s * 4] }
    }
    #[inline(always)]
    fn at(&self, y: usize) -> &[f32] {
        let o = (y % 4) * self.s;
        &self.v[o..o + self.s]
    }
    fn close(&mut self, y: usize, w: usize) {
        let o = (y % 4) * self.s;
        let r = &mut self.v[o..o + self.s];
        for i in 0..PAD {
            r[i] = r[PAD];
            r[PAD + w + i] = r[PAD + w - 1];
        }
    }
}

const BW: usize = 64;
const L2: f32 = 0.998;
const OWN: usize = 10;
const CROSS: usize = 8;
const K: usize = 6; // mixture components
const ACT: usize = 40;
const LUM: usize = 32;

/// quarter-octave log2 by exponent/mantissa inspection (exact, no libm)
#[inline(always)]
fn qlog(v: f32) -> usize {
    let b = (v + 0.5).to_bits();
    let i = (b >> 21) as i32 - (126 << 2);
    i.clamp(0, ACT as i32 - 1) as usize
}

/// Codes one strip: `planes` in coding order, each w*h, values within [lo, hi].
#[inline(always)]
fn strip<C: Coder>(c: &mut C, g: &Gauss, planes: &mut [&mut [i32]], side: Option<&[&[u8]]>, lat: &mut [lattice::Plan], w: usize, h: usize, lo: i32, hi: i32) {
    let np = planes.len();
    let mut px: Vec<Rows> = (0..np).map(|_| Rows::new(w)).collect();
    let mut er: Vec<Rows> = (0..np).map(|_| Rows::new(w)).collect();
    let nf: Vec<usize> = (0..np).map(|p| OWN + CROSS * p.min(3)).collect();
    let mut o1: Vec<Ols> = nf.iter().map(|&n| Ols::new(n, 0.9995, 32)).collect();
    let nb = w / BW + 1;
    let mut o2: Vec<Vec<Ols>> = nf.iter().map(|&n| (0..nb).map(|_| Ols::new(n, L2, 12)).collect()).collect();
    let mut var = vec![[[0.0f32; 2]; ACT * LUM]; np];
    let mut wts = vec![[[1.0 / K as f32; K]; ACT]; np];
    let mut flat = vec![[32768u32; 2]; np];
    let lum_scale = LUM as f32 / ((hi - lo + 1) as f32).sqrt();
    let span = (hi - lo + 1) as u32;
    let mass = (T - span) as u64;
    for y in 0..h {
        for p in 0..np {
            let row = &mut planes[p][y * w..(y + 1) * w];
            let (done, rest) = px.split_at_mut(p);
            let cur = &mut rest[0];
            let s = cur.s;
            let (yc, yn, ynn, y3) = (y % 4, (y + 3) % 4, (y + 2) % 4, (y + 1) % 4);
            if y == 1 {
                let r = cur.at(0).to_vec();
                cur.v[2 * s..3 * s].copy_from_slice(&r);
                cur.v[3 * s..4 * s].copy_from_slice(&r);
            }
            for i in 0..PAD {
                cur.v[yc * s + i] = cur.v[yn * s + PAD];
            }
            for x in 0..w {
                let i = x + PAD;
                let (cr, nr, nnr, n3r) = (yc * s + i, yn * s + i, ynn * s + i, y3 * s + i);
                let v = &cur.v;
                let (vw, vww, vn, vnw, vne, vnn) = (v[cr - 1], v[cr - 2], v[nr], v[nr - 1], v[nr + 1], v[nnr]);
                let base = (vw + vn) * 0.5 + (vne - vnw) * 0.25;
                // version 2 streams: flat (usually clipped) areas cost one cheap yes/no
                if !lat.is_empty() && y > 0 && x > 1 && vw == vn && vw == vnw && vw == vne && vw == vww {
                    let same = done.iter().all(|r| r.v[cr] == r.v[cr - 1]) as usize;
                    let f = &mut flat[p][same];
                    let pr = *f << (TB - 16);
                    let no = c.code((row[x] != vw as i32) as i32, 0, 1, 0, 1, |i| if i > 0 { T } else { pr });
                    if no == 0 {
                        *f += (65536 - *f) >> 7;
                        *f = (*f).min(65500);
                        row[x] = vw as i32;
                        cur.v[cr] = vw;
                        er[p].v[cr] = 0.0;
                        continue;
                    }
                    *f -= *f >> 7;
                    *f = (*f).max(32);
                }
                let mut f = [0.0f32; N];
                f[0] = vw - base;
                f[1] = vn - base;
                f[2] = vnw - base;
                f[3] = vne - base;
                f[4] = vww - base;
                f[5] = vnn - base;
                f[6] = (v[nnr - 1] + v[nnr + 1]) * 0.5 - base;
                f[7] = (v[nr - 2] + v[nr + 2] + v[nr - 3] + v[nr + 3]) * 0.25 - base;
                f[8] = ((v[n3r - 1] + v[n3r + 1]) + (v[n3r] + v[nnr - 2]) + (v[nnr + 2] + v[nnr + 3])) * (1.0 / 6.0) - base;
                f[9] = (v[cr - 3] + v[cr - 4]) * 0.5 - base;
                for (q, r) in done.iter().rev().take(3).enumerate() {
                    let v = &r.v;
                    let b = (v[cr - 1] + v[nr]) * 0.5 + (v[nr + 1] - v[nr - 1]) * 0.25;
                    let o = OWN + CROSS * q;
                    f[o] = v[cr] - b;
                    f[o + 1] = v[cr - 1] - b;
                    f[o + 2] = v[cr + 1] - b;
                    f[o + 3] = v[nr] - b;
                    f[o + 4] = v[nr - 1] - b;
                    f[o + 5] = v[nr + 1] - b;
                    f[o + 6] = (v[cr - 2] + v[cr + 2]) * 0.5 - b;
                    f[o + 7] = ((v[nr - 2] + v[nr + 2]) + (v[nnr - 1] + v[nnr + 1]) + (v[nnr] + v[cr + 3])) * (1.0 / 6.0) - b;
                }
                let m1 = base + o1[p].predict(&f);
                let m2 = base + o2[p][x / BW].predict(&f);
                let (l, u) = (lo as f32, hi as f32);
                let m1 = m1.max(l).min(u);
                let m2 = m2.max(l).min(u);
                let m3 = (m1 + m2) * 0.5;
                // activity
                let e = &er[p].v;
                let mut act = (e[cr - 1] + e[nr]) * 2.0 + e[nr - 1] + e[nr + 1] + e[cr - 2] + e[nnr];
                let mut aw = 8.0;
                for r in er[..p].iter() {
                    act += r.v[cr] * 2.0 + r.v[cr - 1] + r.v[cr + 1];
                    aw += 4.0;
                }
                let act = act / aw;
                let ab = qlog(act);
                let lb = if let Some(s) = side { s[p][y * w + x] as usize } else { (((m3 - l).max(0.0)).sqrt() * lum_scale) as usize };
                let lb = lb.min(LUM - 1);
                let vc = &mut var[p][ab * LUM + lb];
                let prior = act * act * 1.6 + 0.3;
                let vv = (vc[0] + prior * 4.0) / (vc[1] + 4.0);
                let sd = vv.sqrt().max(0.12);
                let is = 1.0 / sd;
                let mu = [m3, m3, m3, m1, m2, m3];
                let iz = [is, is * 1.4, is * 0.7, is, is, is * 0.3];
                let ww = &mut wts[p][ab];
                let mut wi = [0u64; K];
                let mut sum = 0;
                for k in 1..K {
                    wi[k] = (ww[k] * 65536.0) as u64;
                    sum += wi[k];
                }
                wi[0] = 65536u64.saturating_sub(sum);
                let tot = sum + wi[0];
                let mix = |t: f32| -> u64 {
                    let mut s = 0u64;
                    for k in 0..K {
                        s += wi[k] * g.at((t - mu[k]) * iz[k]) as u64;
                    }
                    // s <= tot << 30
                    if tot == 65536 { s >> 16 } else { s / tot }
                };
                let val = if let Some(lattice::Plan::Steps(lt)) = lat.get_mut(p) {
                    let col = lt.cols[x];
                    let bs = lt.base as f32;
                    let top = hi as f32 - 0.5;
                    // step numbers; the last one means "exactly hi" (clipped)
                    let n0 = col.index((lo - lt.base) as f32) - 1;
                    let n1 = col.index(top - bs) + 1;
                    let mass = (T - (n1 - n0 + 1) as u32) as u64;
                    let cdf = |n: i32| -> u32 {
                        if n >= n1 {
                            return T;
                        }
                        let t = (col.center(n) + col.g * 0.5 + bs).min(top);
                        ((mix(t) * mass) >> 30) as u32 + (n - n0 + 1) as u32
                    };
                    let v = row[x];
                    let n = if v == hi { n1 } else { col.index((v - lt.base) as f32) };
                    let n = c.code(n, col.index(m3 - bs), (sd / col.g) as i32 + 1, n0, n1, cdf);
                    if n == n1 {
                        hi
                    } else {
                        let (ci, fb) = lattice::Plane::split(col.center(n));
                        let half = lt.half;
                        let near = n > -9 && n < 18;
                        let (sa, sb) = lattice::Plane::slots(n, fb);
                        let (cn, nn) = (&mut lt.cnt[sa], &mut lt.near[sb]);
                        let len = (2 * half + 1) as usize;
                        let mut cum = [0u32; lattice::RMAX];
                        let mut acc = 0;
                        for i in 0..len {
                            acc += cn[i] + nn[i] * 4;
                            cum[i] = acc;
                        }
                        let r = c.code(v - lt.base - ci + half, half, 1, 0, len as i32 - 1, |i| {
                            if i as usize >= len - 1 { T } else { (cum[i as usize] as u64 * (T - 64) as u64 / acc as u64) as u32 + i as u32 + 1 }
                        });
                        cn[r as usize] += 32;
                        if cn[r as usize] > 1 << 16 {
                            for e in cn.iter_mut() {
                                *e = (*e >> 1) + 1;
                            }
                        }
                        if near {
                            nn[r as usize] += 32;
                            if nn[r as usize] > 1 << 16 {
                                for e in nn.iter_mut() {
                                    *e >>= 1;
                                }
                            }
                        }
                        let v = ci + r - half;
                        lt.cols[x].track(n, v as f32);
                        v + lt.base
                    }
                } else {
                    let cdf = |x: i32| -> u32 {
                        if x >= hi {
                            return T;
                        }
                        ((mix(x as f32 + 0.5) * mass) >> 30) as u32 + (x - lo + 1) as u32
                    };
                    c.code(row[x], m3 as i32, (sd * 0.7) as i32 + 1, lo, hi, cdf)
                };
                row[x] = val;
                let t = val as f32;
                // mixture weights
                let mut pr = [0.0f32; K];
                let mut ps = 1e-12;
                for k in 0..K {
                    let a = g.at((t + 0.5 - mu[k]) * iz[k]);
                    let b = g.at((t - 0.5 - mu[k]) * iz[k]);
                    pr[k] = ww[k] * ((a - b) as f32 + 8.0);
                    ps += pr[k];
                }
                let ip = 1.0 / ps;
                for k in 0..K {
                    ww[k] += (pr[k] * ip - ww[k]) * 0.004;
                    ww[k] = ww[k].max(0.002);
                }
                let r3 = t - m3;
                let lim = 255.0;
                if y > 0 || x > 0 {
                    vc[1] += 1.0;
                    vc[0] += r3 * r3;
                }
                if vc[1] > lim {
                    vc[1] *= 0.5;
                    vc[0] *= 0.5;
                }
                let ar = if r3 < 0.0 { -r3 } else { r3 };
                er[p].v[cr] = if y == 0 && x == 0 { 0.0 } else { ar };
                cur.v[cr] = t;
                if y == 0 {
                    // no row above yet: pretend it repeats the last sample
                    for r in 0..4 {
                        if r != yc {
                            let o = r * s;
                            let from = if x == 0 { 0 } else { i + 1 };
                            cur.v[o + from..o + i + 4].fill(t);
                        }
                    }
                    if x < 8 {
                        continue;
                    }
                }
                let wt = 1.0 / (vv + 1.0);
                if (x + y) & 3 == 0 {
                    o1[p].update(&f, t - base, wt);
                }
                if (x ^ y) & 1 == 0 {
                    o2[p][x / BW].update(&f, t - base, wt);
                }
            }
            cur.close(y, w);
            er[p].close(y, w);
        }
    }
}

pub fn run<C: Coder>(c: &mut C, g: &Gauss, planes: &mut [&mut [i32]], side: Option<&[&[u8]]>, lat: &mut [lattice::Plan], w: usize, h: usize, lo: i32, hi: i32) {
    #[cfg(target_arch = "x86_64")]
    {
        // Same source, wider registers: results are identical because lanes are explicit.
        #[target_feature(enable = "avx2")]
        unsafe fn avx<C: Coder>(c: &mut C, g: &Gauss, p: &mut [&mut [i32]], s: Option<&[&[u8]]>, l: &mut [lattice::Plan], w: usize, h: usize, lo: i32, hi: i32) {
            strip(c, g, p, s, l, w, h, lo, hi)
        }
        if std::is_x86_feature_detected!("avx2") && std::env::var_os("CR3PACK_NO_AVX2").is_none() {
            return unsafe { avx(c, g, planes, side, lat, w, h, lo, hi) };
        }
    }
    strip(c, g, planes, side, lat, w, h, lo, hi)
}

/// Context map for a detail band taken from the next coarser band of the same orientation.
pub fn parent_map(par: &[i32], pw: usize, ph: usize, w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0u8; w * h];
    if pw == 0 || ph == 0 {
        return out;
    }
    for y in 0..h {
        let py = (y / 2).min(ph - 1);
        let up = &par[py.saturating_sub(1) * pw..][..pw];
        let mid = &par[py * pw..][..pw];
        let dn = &par[(py + 1).min(ph - 1) * pw..][..pw];
        for x in 0..w {
            let c = (x / 2).min(pw - 1);
            let (a, b) = (c.saturating_sub(1), (c + 1).min(pw - 1));
            let s = mid[c].unsigned_abs() as f32 * 2.0
                + (mid[a].unsigned_abs() + mid[b].unsigned_abs()) as f32
                + (up[c].unsigned_abs() + dn[c].unsigned_abs()) as f32;
            out[y * w + x] = qlog(s * (1.0 / 6.0)).min(LUM - 1) as u8;
        }
    }
    out
}
