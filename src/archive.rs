//! Archive layout (all integers little-endian):
//!   "CR3P" u8 version | u64 original size | 32 bytes SHA-256 of the original
//!   u32 segment count | per segment: u8 kind, u64 offset, u64 length, u64 packed length
//!   u64 packed size of "everything else" (Brotli) | that data | segment payloads
//!   32 bytes SHA-256 of all of the above
use crate::{coder::*, container::*, crx, lattice::{self, Plan}, model, small};
use sha2::{Digest, Sha256};
use std::sync::{atomic::{AtomicUsize, Ordering}, Mutex};

const MAGIC: &[u8; 5] = b"CR3P\x02"; // version 1 archives can still be read
const STRIP: usize = 512;
const ORDER: [usize; 4] = [1, 2, 0, 3]; // greens first, then red and blue
pub type Res<T> = Result<T, String>;

pub struct Ctx {
    pub threads: usize,
    pub gauss: model::Gauss,
}

fn parallel<T: Send, R: Send>(n: usize, jobs: Vec<T>, f: impl Fn(T) -> R + Sync) -> Vec<R> {
    let len = jobs.len();
    let q: Vec<Mutex<Option<T>>> = jobs.into_iter().map(|j| Mutex::new(Some(j))).collect();
    let out: Vec<Mutex<Option<R>>> = (0..len).map(|_| Mutex::new(None)).collect();
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..n.max(1).min(len) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= len {
                    break;
                }
                let j = q[i].lock().unwrap().take().unwrap();
                let r = f(j);
                *out[i].lock().unwrap() = Some(r);
            });
        }
    });
    out.into_iter().map(|m| m.into_inner().unwrap().unwrap()).collect()
}

fn brotli_c(d: &[u8]) -> Res<Vec<u8>> {
    let mut o = vec![];
    let p = brotli::enc::BrotliEncoderParams { quality: 11, lgwin: 24, size_hint: d.len(), ..Default::default() };
    brotli::BrotliCompress(&mut &d[..], &mut o, &p).map_err(|e| e.to_string())?;
    Ok(o)
}
fn brotli_d(d: &[u8], want: usize) -> Res<Vec<u8>> {
    use std::io::Read;
    let mut o = vec![];
    brotli::Decompressor::new(d, 65536).take(want as u64 + 1).read_to_end(&mut o).map_err(|e| e.to_string())?;
    if o.len() != want {
        return Err("metadata size mismatch".into());
    }
    Ok(o)
}

struct Rd<'a>(&'a [u8]);
impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> Res<&'a [u8]> {
        if n > self.0.len() {
            return Err("archive is truncated or damaged".into());
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn u8(&mut self) -> Res<u8> { Ok(self.take(1)?[0]) }
    fn u32(&mut self) -> Res<usize> { Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()) as usize) }
    fn i32(&mut self) -> Res<i32> { Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap())) }
    fn u64(&mut self) -> Res<usize> { Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()) as usize) }
}
fn p32(o: &mut Vec<u8>, v: usize) { o.extend((v as u32).to_le_bytes()) }
fn p64(o: &mut Vec<u8>, v: usize) { o.extend((v as u64).to_le_bytes()) }

type Planes = Vec<Vec<i32>>; // one per band entry in Image::bands

/// Byte ranges of a raw sample that hold no band data (headers, quantiser tables, padding)
fn gaps(im: &crx::Image, len: usize) -> Vec<(usize, usize)> {
    let mut b: Vec<_> = im.bands.iter().map(|b| (b.off, b.off + b.len)).collect();
    b.sort();
    let mut v = vec![];
    let mut p = 0;
    for (s, e) in b {
        if s > p { v.push((p, s)); }
        p = p.max(e);
    }
    if p < len { v.push((p, len)); }
    v
}

/// Groups of up to four same-shaped bands coded together, in dependency order.
fn stages(im: &crx::Image) -> Vec<Vec<Vec<usize>>> {
    let nb = 3 * im.levels + 1;
    let tiles = im.bands.len() / (nb * im.planes);
    let mut st: Vec<Vec<Vec<usize>>> = vec![vec![]; im.levels.max(1) + 1];
    for t in 0..tiles {
        for b in 0..nb {
            let g = if im.planes == 4 { ORDER.iter().map(|p| (t * 4 + p) * nb + b).collect() } else { vec![t * nb + b] };
            st[(b + 2) / 3].push(g);
        }
    }
    st.retain(|s| !s.is_empty());
    st
}

fn decode_bands(c: &Ctx, im: &crx::Image, d: &[u8]) -> Option<Planes> {
    parallel(c.threads, im.bands.iter().collect(), |b: &crx::Band| {
        let e = &d[b.off..b.off + b.len];
        let mut v = crx::decode(e, b.w, b.h, b.median)?;
        (crx::encode(&mut v, b.w, b.h, b.median, b.len) == e).then_some(v)
    }).into_iter().collect()
}

struct Job<'a> {
    planes: Vec<&'a mut [i32]>,
    side: Option<Vec<&'a [u8]>>,
    w: usize,
    h: usize,
    lo: i32,
    hi: i32,
    data: &'a [u8],
    plans: Vec<Plan>,
}

/// Encoder: looks for the sensor's step structure in one plane, strip by strip.
fn columns(p: &[i32], w: usize, h: usize, hi: i32) -> Vec<Option<(i32, lattice::Table)>> {
    let none = vec![None; h.div_ceil(STRIP)];
    if w < 200 || h < 400 { return none; }
    // black level: the masked left border, else the darkest values
    let mut m: Vec<i32> = (100..h - 100).step_by(3).flat_map(|y| (10..50).map(move |x| p[y * w + x])).collect();
    m.sort_unstable();
    let base = m[m.len() / 2];
    let Some(g0) = lattice::detect(p, w, h, base) else { return none };
    let mut near: Option<Vec<f32>> = None;
    (0..none.len()).map(|s| {
        let sh = STRIP.min(h - s * STRIP);
        let (t, sharp) = lattice::fit(&p[s * STRIP * w..][..sh * w], w, sh, base, hi, g0, near.as_deref());
        if sharp < lattice::MIN_COH || !lattice::sane(&t) { return None; }
        near = Some(lattice::gains(&t));
        Some((base, t))
    }).collect()
}

/// Shared by both directions so the traversal cannot differ.
fn walk(c: &Ctx, ver: u8, im: &crx::Image, planes: &mut Planes, mut src: Option<Rd>) -> Res<Vec<u8>> {
    let mut out = vec![];
    let nb = 3 * im.levels + 1;
    for stage in stages(im) {
        let mut maps: Vec<Option<Vec<Vec<u8>>>> = vec![];
        for g in &stage {
            maps.push((g[0] % nb >= 4).then(|| g.iter().map(|&i| {
                let (p, b) = (&im.bands[i - 3], &im.bands[i]);
                model::parent_map(&planes[i - 3], p.w, p.h, b.w, b.h)
            }).collect()));
        }
        let mut taken: Vec<Vec<Vec<i32>>> = stage.iter().map(|g| g.iter().map(|&i| std::mem::take(&mut planes[i])).collect()).collect();
        let mut jobs = vec![];
        for (gi, (g, t)) in stage.iter().zip(taken.iter_mut()).enumerate() {
            let (w, h) = (im.bands[g[0]].w, im.bands[g[0]].h);
            if g.iter().any(|&i| (im.bands[i].w, im.bands[i].h) != (w, h)) {
                return Err("unexpected band layout".into());
            }
            let (lo, hi) = if let Some(r) = &mut src {
                (r.i32()?, r.i32()?)
            } else {
                let it = || t.iter().flatten().copied();
                let (lo, hi) = (it().min().unwrap_or(0), it().max().unwrap_or(0));
                out.extend(lo.to_le_bytes());
                out.extend(hi.to_le_bytes());
                (lo, hi)
            };
            if hi < lo || hi as i64 - lo as i64 > 1 << 22 {
                return Err("value range out of bounds".into());
            }
            let n = h.div_ceil(STRIP);
            // version 2: every plane of a lossless raw may carry a sensor column table
            let steps = ver >= 2 && im.levels == 0;
            let mut tabs: Vec<Vec<Option<(i32, lattice::Table)>>> = vec![vec![None; n]; g.len()];
            if steps {
                if let Some(r) = &mut src {
                    let l = r.u32()?;
                    let mut d = Dec::new(r.take(l)?);
                    for t in &mut tabs { lattice::tables(&mut d, w, t); }
                    if tabs.iter().flatten().flatten().any(|t| !lattice::sane(&t.1)) { return Err("bad column table".into()); }
                } else {
                    tabs = parallel(c.threads, t.iter().collect(), |p: &Vec<i32>| columns(p, w, h, hi));
                    let mut e = Enc::new();
                    for t in &mut tabs { lattice::tables(&mut e, w, t); }
                    let e = e.finish();
                    p32(&mut out, e.len());
                    out.extend(e);
                }
            }
            let mut its: Vec<_> = t.iter_mut().map(|v| v.chunks_mut(STRIP * w)).collect();
            for s in 0..n {
                let sh = STRIP.min(h - s * STRIP);
                jobs.push(Job {
                    planes: its.iter_mut().map(|i| i.next().unwrap()).collect(),
                    side: maps[gi].as_ref().map(|m| m.iter().map(|m| &m[s * STRIP * w..][..sh * w]).collect()),
                    w, h: sh, lo, hi, data: &[],
                    plans: if !steps { vec![] } else { tabs.iter_mut().map(|t| match t[s].take() { Some((b, t)) => Plan::Steps(lattice::Plane::new(b, &t)), None => Plan::Plain }).collect() },
                });
            }
        }
        if let Some(r) = &mut src {
            let lens = jobs.iter().map(|_| r.u32()).collect::<Res<Vec<_>>>()?;
            for (j, l) in jobs.iter_mut().zip(lens) {
                j.data = r.take(l)?;
            }
        }
        let dec = src.is_some();
        let res = parallel(c.threads, jobs, |mut j: Job| {
            let side = j.side.as_deref();
            if j.lo == j.hi {
                for p in &mut j.planes { p.fill(j.lo); }
                vec![]
            } else if dec {
                let mut d = Dec::new(j.data);
                model::run(&mut d, &c.gauss, &mut j.planes, side, &mut j.plans, j.w, j.h, j.lo, j.hi);
                vec![]
            } else {
                let mut e = Enc::new();
                model::run(&mut e, &c.gauss, &mut j.planes, side, &mut j.plans, j.w, j.h, j.lo, j.hi);
                e.finish()
            }
        });
        if !dec {
            for r in &res { p32(&mut out, r.len()); }
            for r in &res { out.extend(r); }
        }
        for (g, t) in stage.iter().zip(taken) {
            for (&i, v) in g.iter().zip(t) { planes[i] = v; }
        }
    }
    Ok(out)
}

fn is_size(im: &crx::Image, s: (usize, usize)) -> bool {
    im.levels == 0 && im.bands.len() == 4 && im.planes == 4 && (im.w, im.h) == s
}
fn views(p: &Planes) -> Vec<&[i32]> { p.iter().map(|v| &v[..]).collect() }

fn small_enc(full: &Planes, s: &mut Planes) -> Vec<u8> {
    let mut e = Enc::new();
    small::run(&mut e, &views(full), &mut s.iter_mut().map(|v| &mut v[..]).collect::<Vec<_>>());
    e.finish()
}

fn feat() -> lepton_jpeg::EnabledFeatures { lepton_jpeg::EnabledFeatures::compat_lepton_vector_write() }

pub struct Report { pub raw: (usize, usize), pub small: (usize, usize), pub jpeg: (usize, usize), pub other: (usize, usize) }

pub fn pack(c: &Ctx, d: &[u8]) -> Res<(Vec<u8>, Report)> {
    let mut rep = Report { raw: (0, 0), small: (0, 0), jpeg: (0, 0), other: (0, 0) };
    let mut segs: Vec<(u8, usize, usize, Vec<u8>)> = vec![];
    let mut raws = vec![];
    for r in regions(d) {
        let s = &d[r.off..r.off + r.len];
        match r.kind {
            Kind::Jpeg => {
                let x = std::panic::catch_unwind(|| lepton_jpeg::encode_lepton_verify(s, &feat(), &lepton_jpeg::DEFAULT_THREAD_POOL));
                if let Ok(Ok((v, _))) = x {
                    if v.len() < s.len() {
                        rep.jpeg.0 += s.len();
                        rep.jpeg.1 += v.len();
                        segs.push((1, r.off, r.len, v));
                    }
                }
            }
            Kind::Raw(cmp) => {
                if let Some(im) = crx::parse(&cmp, s) {
                    if let Some(p) = decode_bands(c, &im, s) {
                        raws.push((r.off, r.len, cmp, im, p));
                    }
                }
            }
        }
    }
    raws.sort_by_key(|r| std::cmp::Reverse(r.1)); // full-size first
    let mut full: Option<usize> = None;
    for i in 0..raws.len() {
        let (before, rest) = raws.split_at_mut(i);
        let (off, len, cmp, im, p) = &mut rest[0];
        let mut o = vec![];
        p32(&mut o, cmp.len());
        o.extend(&cmp[..]);
        let g: Vec<u8> = gaps(im, *len).iter().flat_map(|&(a, b)| d[*off + a..*off + b].iter().copied()).collect();
        let gc = brotli_c(&g)?;
        p32(&mut o, g.len());
        p32(&mut o, gc.len());
        o.extend(gc);
        let mut kind = 2;
        let mut body = None;
        if let (Some(f), true) = (full, is_size(im, small::SMALL)) {
            let b = small_enc(&before[f].4, p);
            if b.len() < *len / 3 {
                body = Some(b);
                kind = 3;
            }
        }
        let body = match body { Some(b) => b, None => walk(c, MAGIC[4], im, p, None)? };
        o.extend(body);
        if is_size(im, small::FULL) && full.is_none() { full = Some(i); }
        let r = if im.w * im.h > 1_500_000 { &mut rep.raw } else { &mut rep.small };
        r.0 += *len;
        r.1 += o.len();
        segs.push((kind, *off, *len, o));
    }
    // everything not covered
    let mut cov: Vec<_> = segs.iter().map(|s| (s.1, s.1 + s.2)).collect();
    cov.sort();
    let mut other = vec![];
    let mut p = 0;
    for (a, b) in cov {
        other.extend(&d[p..a]);
        p = b;
    }
    other.extend(&d[p..]);
    let oc = brotli_c(&other)?;
    rep.other = (other.len(), oc.len());
    let mut o = MAGIC.to_vec();
    p64(&mut o, d.len());
    o.extend(Sha256::digest(d));
    p32(&mut o, segs.len());
    for s in &segs {
        o.push(s.0);
        p64(&mut o, s.1);
        p64(&mut o, s.2);
        p64(&mut o, s.3.len());
    }
    p64(&mut o, oc.len());
    o.extend(oc);
    for s in &segs { o.extend(&s.3); }
    let h = Sha256::digest(&o);
    o.extend(h);
    Ok((o, rep))
}

/// Restores the original bytes; succeeds only if their SHA-256 matches the stored one.
pub fn unpack(c: &Ctx, a: &[u8]) -> Res<Vec<u8>> {
    if a.len() < 90 || &a[..4] != b"CR3P" { return Err("not a cr3pack archive".into()); }
    let ver = a[4];
    if ver == 0 || ver > MAGIC[4] { return Err("made by a newer version of cr3pack".into()); }
    let (body, sum) = a.split_at(a.len() - 32);
    if Sha256::digest(body)[..] != *sum { return Err("archive checksum mismatch: the file is damaged".into()); }
    let mut r = Rd(&body[5..]);
    let total = r.u64()?;
    let sha = r.take(32)?;
    if total > 1 << 32 { return Err("implausible size".into()); }
    let n = r.u32()?;
    let mut segs = vec![];
    for _ in 0..n {
        segs.push((r.u8()?, r.u64()?, r.u64()?, r.u64()?));
    }
    let ol = r.u64()?;
    let oc = r.take(ol)?;
    let mut out = vec![0u8; total];
    let mut cov: Vec<_> = segs.iter().map(|s| (s.1, s.1 + s.2)).collect();
    cov.sort();
    let covered: usize = segs.iter().map(|s| s.2).sum();
    let other = brotli_d(oc, total.checked_sub(covered).ok_or("bad layout")?)?;
    let (mut p, mut q) = (0, 0);
    cov.push((total, total));
    for (a, b) in cov {
        if a < p || b > total { return Err("bad layout".into()); }
        out[p..a].copy_from_slice(&other[q..q + a - p]);
        q += a - p;
        p = b;
    }
    let mut full: Option<Planes> = None;
    for (kind, off, len, pl) in segs {
        let d = r.take(pl)?;
        let dst = &mut out[off..off + len];
        if kind == 1 {
            let mut v = Vec::with_capacity(len);
            lepton_jpeg::decode_lepton(&mut std::io::Cursor::new(d), &mut v, &feat(), &lepton_jpeg::DEFAULT_THREAD_POOL).map_err(|e| e.to_string())?;
            if v.len() != len { return Err("preview size mismatch".into()); }
            dst.copy_from_slice(&v);
            continue;
        }
        let mut b = Rd(d);
        let l = b.u32()?;
        let cmp = b.take(l)?;
        let (gl, gcl) = (b.u32()?, b.u32()?);
        let g = brotli_d(b.take(gcl)?, gl)?;
        // headers come first in the gap data, so the layout can be parsed before filling the rest
        let hdr = u32::from_be_bytes(cmp.get(28..32).ok_or("bad header")?.try_into().unwrap()) as usize;
        if hdr > g.len() || hdr > len { return Err("bad header".into()); }
        dst[..hdr].copy_from_slice(&g[..hdr]);
        let im = crx::parse(cmp, dst).ok_or("bad raw header")?;
        let mut q = 0;
        for (a, b) in gaps(&im, len) {
            dst[a..b].copy_from_slice(g.get(q..q + b - a).ok_or("bad gaps")?);
            q += b - a;
        }
        let mut planes: Planes = im.bands.iter().map(|b| vec![0; b.w * b.h]).collect();
        if kind == 3 {
            let f = full.as_ref().ok_or("missing full-size raw")?;
            if !is_size(&im, small::SMALL) { return Err("bad small raw".into()); }
            small::run(&mut Dec::new(b.0), &views(f), &mut planes.iter_mut().map(|v| &mut v[..]).collect::<Vec<_>>());
        } else {
            walk(c, ver, &im, &mut planes, Some(b))?;
        }
        let jobs: Vec<_> = im.bands.iter().zip(planes.iter_mut()).collect();
        let enc = parallel(c.threads, jobs, |(b, v)| crx::encode(v, b.w, b.h, b.median, b.len));
        for (b, e) in im.bands.iter().zip(enc) {
            if e.len() != b.len { return Err("rebuilt stream has the wrong length".into()); }
            dst[b.off..b.off + b.len].copy_from_slice(&e);
        }
        if is_size(&im, small::FULL) && full.is_none() { full = Some(planes); }
    }
    if Sha256::digest(&out)[..] != *sha { return Err("restored file does not match the original checksum".into()); }
    Ok(out)
}

pub fn original_info(a: &[u8]) -> Option<(usize, String)> {
    if a.len() < 90 || &a[..4] != b"CR3P" { return None; }
    Some((u64::from_le_bytes(a[5..13].try_into().ok()?) as usize, a[13..45].iter().map(|b| format!("{b:02x}")).collect()))
}
