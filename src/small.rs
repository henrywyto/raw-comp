//! Codes the small raw track of an R10 file as a correction to the camera's own
//! downscale of the full-size track.
use crate::{coder::*, kernel::KERNEL};

const SRC: [&[usize]; 4] = [&[0], &[1, 2], &[1, 2], &[3]];
pub const SMALL: (usize, usize) = (812, 540);
pub const FULL: (usize, usize) = (3096, 2030);

pub fn run<C: Coder>(c: &mut C, full: &[&[i32]], out: &mut [&mut [i32]]) {
    let (w, h) = SMALL;
    let (fw, fh) = FULL;
    for p in 0..4 {
        let src = SRC[p];
        let (px, py) = (p & 1, p >> 1);
        let mut bias = [[0.0f32; 2]; 64];
        let mut cnt = [[1u32; 18]; 32];
        let mut col = vec![0i32; fw * 2];
        for y in 0..h {
            let yy = y + 1;
            let y0 = yy * 100 / 27 + 18;
            for (j, &q) in src.iter().enumerate() {
                let k = &KERNEL[py][q >> 1][yy % 27];
                let o = &mut col[j * fw..(j + 1) * fw];
                o.fill(0);
                for (t, &kv) in k.iter().enumerate() {
                    if kv != 0 {
                        let r = &full[q][(y0 + t).min(fh - 1) * fw..][..fw];
                        for (a, b) in o.iter_mut().zip(r) {
                            *a = a.wrapping_add(kv.wrapping_mul(*b));
                        }
                    }
                }
            }
            for x in 0..w {
                let x0 = x * 100 / 27 + 76;
                let mut s = 0i64;
                for (j, &q) in src.iter().enumerate() {
                    let k = &KERNEL[px][q & 1][x % 27];
                    for t in 0..10 {
                        s += k[t] as i64 * col[j * fw + (x0 + t).min(fw - 1)] as i64;
                    }
                }
                let den = 864 * 864 * src.len() as i64;
                let ip = s.div_euclid(den);
                let fr = s.rem_euclid(den) as f32 / den as f32;
                let b = &mut bias[((ip + 8192) >> 8).clamp(0, 63) as usize];
                let m = fr + b[0];
                let fl = m as i32 - (m < 0.0) as i32;
                let bin = (((m - fl as f32) * 32.0) as i32).clamp(0, 31) as usize;
                let base = ip as i32 + fl;
                let n = &mut cnt[bin];
                let mut cum = [0u32; 18];
                let mut a = 0;
                for i in 0..17 {
                    a += n[i];
                    cum[i] = a;
                }
                let v = &mut out[p][y * w + x];
                let d = v.wrapping_sub(base).wrapping_add(8);
                let sym = if (0..16).contains(&d) { d } else { 16 };
                let sym = c.code(sym, 8, 1, 0, 16, |i| {
                    if i >= 16 { T } else { ((cum[i as usize] as u64 * (T - 64) as u64) / a as u64) as u32 + i as u32 + 1 }
                });
                n[sym as usize] += 24;
                if a > 60000 {
                    for e in n.iter_mut() {
                        *e = (*e >> 1) + 1;
                    }
                }
                if sym == 16 {
                    *v = c.code(*v, 0, 256, -32768, 32767, |i| ((i + 32769) as u32) << (TB - 16));
                } else {
                    *v = base + sym - 8;
                }
                let e = (*v - ip as i32) as f32 - fr - b[0];
                if e > -8.0 && e < 8.0 {
                    if b[1] < 400.0 {
                        b[1] += 1.0;
                    }
                    b[0] += e / b[1];
                }
            }
        }
    }
}
