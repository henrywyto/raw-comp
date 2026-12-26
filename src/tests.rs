//! Tests that need no photos. The fixed checksums make every platform prove that it
//! produces the same bytes, which archives rely on when moved between machines.
use crate::{coder::*, crx, kernel, lattice::{self, Plan}, model, small};
use sha2::{Digest, Sha256};

/// Small deterministic generator, integers only.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) as u32
    }
    /// Roughly bell shaped, about +-3 * s
    fn noise(&mut self, s: i32) -> i32 {
        (0..6).map(|_| (self.next() % (2 * s as u32 + 1)) as i32 - s).sum::<i32>() / 2
    }
}
/// Gradients, a hard edge, noise and clipped highlights.
fn scene(w: usize, h: usize, gain: i32, r: &mut Rng) -> Vec<i32> {
    let mut v = vec![];
    for y in 0..h {
        for x in 0..w {
            let base = -6000 + (x as i32 * 9 + y as i32 * 5) * gain / 4;
            let edge = if x > w / 2 && y > h / 3 { 1500 } else { 0 };
            v.push((base + edge + r.noise(20)).clamp(-8192, 8191));
        }
    }
    v
}
fn hex(d: &[u8]) -> String {
    Sha256::digest(d).iter().take(8).map(|b| format!("{b:02x}")).collect()
}

#[test]
fn canon_stream_round_trip() {
    let mut r = Rng(1);
    for median in [true, false] {
        for (w, h) in [(1, 1), (2, 3), (37, 20), (400, 90)] {
            let mut planes = vec![scene(w, h, 3, &mut r), vec![0; w * h], (0..w * h).map(|_| r.noise(4)).collect()];
            planes.push((0..w * h).map(|i| if i % 97 == 0 { r.noise(3000) } else { 0 }).collect());
            for p in &mut planes {
                let want = p.clone();
                let e = crx::encode(p, w, h, median, 0);
                assert_eq!(crx::decode(&e, w, h, median).unwrap(), want, "{w}x{h} median {median}");
            }
        }
    }
}

#[test]
fn pixel_model_round_trip_and_fixed_output() {
    let g = model::Gauss::new();
    let (w, h) = (300, 120);
    let mut r = Rng(7);
    let src: Vec<Vec<i32>> = (0..4).map(|i| scene(w, h, 2 + i, &mut r)).collect();
    let mut a = src.clone();
    let mut e = Enc::new();
    model::run(&mut e, &g, &mut a.iter_mut().map(|v| &mut v[..]).collect::<Vec<_>>(), None, &mut [], w, h, -8192, 8191);
    let out = e.finish();
    let mut b = vec![vec![0; w * h]; 4];
    model::run(&mut Dec::new(&out), &g, &mut b.iter_mut().map(|v| &mut v[..]).collect::<Vec<_>>(), None, &mut [], w, h, -8192, 8191);
    assert!(b == src);
    assert_eq!(hex(&out), "6b458d473da5d527");
}

#[test]
fn small_raw_round_trip_and_fixed_output() {
    let mut r = Rng(3);
    let (fw, fh) = small::FULL;
    let full: Vec<Vec<i32>> = (0..4).map(|_| scene(fw, fh, 1, &mut r)).collect();
    let f: Vec<&[i32]> = full.iter().map(|v| &v[..]).collect();
    let (w, h) = small::SMALL;
    let src: Vec<Vec<i32>> = (0..4).map(|_| scene(w, h, 4, &mut r)).collect();
    let mut a = src.clone();
    let mut e = Enc::new();
    small::run(&mut e, &f, &mut a.iter_mut().map(|v| &mut v[..]).collect::<Vec<_>>());
    let out = e.finish();
    let mut b = vec![vec![0; w * h]; 4];
    small::run(&mut Dec::new(&out), &f, &mut b.iter_mut().map(|v| &mut v[..]).collect::<Vec<_>>());
    assert!(b == src);
    assert_eq!(hex(&out), "321601c4369b3baa");
}

#[test]
fn filter_weights_sum_to_one() {
    for k in kernel::KERNEL.iter().flatten().flatten() {
        assert_eq!(k.iter().sum::<i32>(), 864);
    }
}

/// Coarse steps with a gain per column, plus a clipped area, as the R10 records them.
fn stepped(w: usize, h: usize, r: &mut Rng) -> (Vec<i32>, lattice::Table) {
    // table units: gain 1/8192, offset 1/8
    let t: lattice::Table = (0..w).map(|_| (63200 + (r.next() % 260) as i32, 24 + (r.next() % 8) as i32)).collect();
    let mut v = vec![0; w * h];
    for y in 0..h {
        for x in 0..w {
            let n = 20 + (x as i32 + y as i32) / 3 + r.noise(4);
            let c = -6144 + (t[x].1 * 1024 + t[x].0 * n + 4096) / 8192 + (r.next() % 5 == 0) as i32;
            v[y * w + x] = if y > h * 3 / 4 { 8191 } else { c };
        }
    }
    (v, t)
}

#[test]
fn column_steps_round_trip_and_fixed_output() {
    let g = model::Gauss::new();
    let (w, h) = (240, 160);
    let mut r = Rng(11);
    let made: Vec<_> = (0..4).map(|_| stepped(w, h, &mut r)).collect();
    let src: Vec<Vec<i32>> = made.iter().map(|m| m.0.clone()).collect();
    let mut tabs: Vec<_> = made.iter().map(|m| vec![Some((-6144, m.1.clone())), None, Some((-6144, m.1.clone()))]).collect();
    let want = tabs.clone();
    let mut e = Enc::new();
    tabs.iter_mut().for_each(|t| lattice::tables(&mut e, w, t));
    let head = e.finish();
    let mut back = vec![vec![None; 3]; 4];
    let mut d = Dec::new(&head);
    back.iter_mut().for_each(|t| lattice::tables(&mut d, w, t));
    assert!(back == want && tabs == want);
    let run = |plain: bool| {
        let mut plans: Vec<Plan> = made.iter().map(|m| if plain { Plan::Plain } else { Plan::Steps(lattice::Plane::new(-6144, &m.1)) }).collect();
        let mut a = src.clone();
        let mut e = Enc::new();
        model::run(&mut e, &g, &mut a.iter_mut().map(|v| &mut v[..]).collect::<Vec<_>>(), None, &mut plans, w, h, -8192, 8191);
        let out = e.finish();
        let mut plans: Vec<Plan> = made.iter().map(|m| if plain { Plan::Plain } else { Plan::Steps(lattice::Plane::new(-6144, &m.1)) }).collect();
        let mut b = vec![vec![0; w * h]; 4];
        model::run(&mut Dec::new(&out), &g, &mut b.iter_mut().map(|v| &mut v[..]).collect::<Vec<_>>(), None, &mut plans, w, h, -8192, 8191);
        assert!(b == src);
        out
    };
    let (with, without) = (run(false), run(true));
    assert!(with.len() * 10 < without.len() * 8, "{} against {}", with.len(), without.len());
    assert_eq!(hex(&with) + &hex(&without) + &hex(&head), "213b9b81fff0fef43fc0a3e5d5f5b8ef742cd3e34f48a4f8");
}
