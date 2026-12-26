//! Canon CRX entropy layer: decode to sample/coefficient planes and re-encode bit-exactly.
//! The same line routines drive both directions, so they cannot drift apart.

const JS: [u32; 32] = [
    1, 1, 1, 1, 2, 2, 2, 2, 4, 4, 4, 4, 8, 8, 8, 8, 0x10, 0x10, 0x20, 0x20, 0x40, 0x40, 0x80, 0x80,
    0x100, 0x200, 0x400, 0x800, 0x1000, 0x2000, 0x4000, 0x8000,
];
const J: [u32; 32] = [
    0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 9, 10, 11, 12, 13,
    14, 15,
];

pub trait Bits {
    const ENC: bool;
    fn sym(&mut self, k: u32, v: u32) -> u32;
    fn bits(&mut self, n: u32, v: u32) -> u32;
}

pub struct Reader<'a> {
    d: &'a [u8],
    pos: usize,
    acc: u64,
    n: u32,
    pub bad: bool,
}
impl<'a> Reader<'a> {
    pub fn new(d: &'a [u8]) -> Self {
        Reader { d, pos: 0, acc: 0, n: 0, bad: false }
    }
    #[inline(always)]
    fn fill(&mut self) {
        while self.n <= 56 {
            let b = if self.pos < self.d.len() {
                self.d[self.pos]
            } else {
                if self.pos > self.d.len() + 16 {
                    self.bad = true;
                }
                0
            };
            self.pos += 1;
            self.acc |= (b as u64) << (56 - self.n);
            self.n += 8;
        }
    }
}
impl Bits for Reader<'_> {
    const ENC: bool = false;
    #[inline(always)]
    fn sym(&mut self, k: u32, _: u32) -> u32 {
        self.fill();
        let mut z = 0;
        while self.acc == 0 {
            z += self.n;
            self.n = 0;
            if self.bad || z > 1 << 20 {
                self.bad = true;
                return 0;
            }
            self.fill();
        }
        let lz = self.acc.leading_zeros();
        z += lz;
        self.acc = (self.acc << lz) << 1;
        self.n -= lz + 1;
        if z >= 41 {
            if z > 41 {
                self.bad = true;
            }
            self.bits(21, 0)
        } else if k > 0 {
            (z << k) | self.bits(k, 0)
        } else {
            z
        }
    }
    #[inline(always)]
    fn bits(&mut self, n: u32, _: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        self.fill();
        let r = (self.acc >> (64 - n)) as u32;
        self.acc <<= n;
        self.n -= n;
        r
    }
}

pub struct Writer {
    pub out: Vec<u8>,
    acc: u64,
    n: u32,
}
impl Writer {
    pub fn new(cap: usize) -> Self {
        Writer { out: Vec::with_capacity(cap), acc: 0, n: 0 }
    }
    pub fn finish(mut self) -> Vec<u8> {
        while self.n > 0 {
            self.out.push((self.acc >> 56) as u8);
            self.acc <<= 8;
            self.n = self.n.saturating_sub(8);
        }
        self.out
    }
}
impl Bits for Writer {
    const ENC: bool = true;
    #[inline(always)]
    fn sym(&mut self, k: u32, v: u32) -> u32 {
        let z = v >> k;
        if z >= 41 {
            self.bits(21, 0);
            self.bits(21, 1);
            self.bits(21, v);
        } else {
            self.bits(z + 1, 1);
            self.bits(k, v & ((1 << k) - 1));
        }
        v
    }
    #[inline(always)]
    fn bits(&mut self, n: u32, v: u32) -> u32 {
        // n <= 42 here except the zero prefix, which is also <= 41
        if n == 0 {
            return 0;
        }
        self.acc |= (v as u64) << (64 - n) >> self.n;
        // self.n is always < 8 on entry, so n + self.n <= 49
        self.n += n;
        while self.n >= 8 {
            self.out.push((self.acc >> 56) as u8);
            self.acc <<= 8;
            self.n -= 8;
        }
        v
    }
}

#[inline(always)]
fn zig(v: i32) -> u32 {
    ((v << 1) ^ (v >> 31)) as u32
}
#[inline(always)]
fn zag(c: u32) -> i32 {
    -((c & 1) as i32) ^ (c >> 1) as i32
}
/// zig-zag for values known to be non-zero
#[inline(always)]
fn zag1(c: u32) -> i32 {
    -(((c + 1) & 1) as i32) ^ ((c + 1) >> 1) as i32
}
#[inline(always)]
fn next_k(k: u32, c: u32) -> u32 {
    let q = c >> k;
    let r = k as i32 - ((c < ((1u32 << k) >> 1)) as i32) + ((q > 2) as i32) + ((q > 5) as i32);
    r as u32
}
#[inline(always)]
fn med(a: i32, b: i32, c: i32) -> i32 {
    let dh = b - c;
    let dv = c < a;
    let i = ((dv ^ (dh < 0)) as usize) << 1 | ((a < b) ^ (dh < 0)) as usize;
    [a + dh, a + dh, a, b][i]
}

/// Codes a run. `len` = samples left in the line, `run` = true run length (encoder only).
#[inline(always)]
fn run<B: Bits>(b: &mut B, s: &mut usize, len: usize, run: usize) -> Option<usize> {
    if b.bits(1, (run > 0) as u32) == 0 {
        return Some(0);
    }
    let mut n = 1usize;
    loop {
        let js = JS[*s] as usize;
        let more = B::ENC && (run - n >= js || run == len) && n < len;
        if b.bits(1, more as u32) == 0 {
            break;
        }
        n += js;
        if n > len {
            n = len;
            break;
        }
        if *s < 31 {
            *s += 1;
        }
        if n == len {
            break;
        }
    }
    if n < len {
        let rem = if B::ENC { (run - n) as u32 } else { 0 };
        n += b.bits(J[*s], rem) as usize;
        if *s > 0 {
            *s -= 1;
        }
        if n > len {
            return None;
        }
    }
    Some(n)
}

pub struct State {
    k: u32,
    s: usize,
    ks: Vec<u32>,
}

/// Median-predicted lines (lossless planes and the C-RAW LL band).
/// `p` and `c` have width + 2 entries; samples live at 1..=w.
fn line_med<B: Bits>(b: &mut B, st: &mut State, top: bool, p: &[i32], c: &mut [i32], w: usize) -> Option<()> {
    let mut i = 0;
    let p = &p[..w + 2];
    let c = &mut c[..w + 2];
    if top {
        c[0] = 0;
        while i < w {
            let left = w - i;
            if left > 1 && c[i] == 0 {
                let r = if B::ENC { c[i + 1..=w].iter().take_while(|&&x| x == 0).count() } else { 0 };
                let n = run(b, &mut st.s, left, r)?;
                c[i + 1..=i + n].fill(0);
                i += n;
                if i >= w {
                    break;
                }
            }
            let pred = c[i];
            let e = b.sym(st.k, if B::ENC { zig(c[i + 1] - pred) } else { 0 });
            c[i + 1] = pred.wrapping_add(zag(e));
            st.k = next_k(st.k, e).min(15);
            i += 1;
        }
    } else {
        c[0] = p[1];
        while i < w {
            let left = w - i;
            let mut pred = 0;
            let mut have = false;
            if left > 1 && c[i] == p[i + 1] && c[i] == p[i + 2] {
                let v = c[i];
                let r = if B::ENC { c[i + 1..=w].iter().take_while(|&&x| x == v).count() } else { 0 };
                let n = run(b, &mut st.s, left, r)?;
                c[i + 1..=i + n].fill(v);
                i += n;
                if i >= w {
                    break;
                }
                pred = p[i + 1];
                have = true;
            }
            if !have {
                pred = med(c[i], p[i + 1], p[i]);
            }
            let mut e = b.sym(st.k, if B::ENC { zig(c[i + 1] - pred) } else { 0 });
            c[i + 1] = pred.wrapping_add(zag(e));
            if w - i > 1 {
                e = (e + 2 * p[i + 2].wrapping_sub(p[i + 1]).unsigned_abs()) >> 1;
            }
            st.k = next_k(st.k, e).min(15);
            i += 1;
        }
    }
    c[w + 1] = c[w].wrapping_add(1);
    Some(())
}

/// Unpredicted lines (C-RAW detail bands).
fn line_band<B: Bits>(b: &mut B, st: &mut State, top: bool, p: &[i32], c: &mut [i32], w: usize) -> Option<()> {
    let mut i = 0;
    c[0] = 0;
    while i < w {
        let last = i == w - 1;
        let zero = if top { c[i] == 0 } else { (p[i + 2] | p[i + 1] | c[i]) == 0 };
        let mut nz = false;
        if !last && zero {
            let r = if B::ENC { c[i + 1..=w].iter().take_while(|&&x| x == 0).count() } else { 0 };
            let n = run(b, &mut st.s, w - i, r)?;
            c[i + 1..=i + n].fill(0);
            st.ks[i..i + n].fill(0);
            i += n;
            if i >= w {
                break;
            }
            nz = true;
        }
        let v = if B::ENC {
            if nz { zig(c[i + 1]).wrapping_sub(1) } else { zig(c[i + 1]) }
        } else {
            0
        };
        let e = b.sym(st.k, v);
        c[i + 1] = if nz { zag1(e) } else { zag(e) };
        st.k = next_k(st.k, e);
        if top || i == w - 1 {
            st.k = st.k.min(15);
        } else if st.ks[i + 1] as i32 - st.k as i32 <= 1 {
            st.k = st.k.min(15);
        } else {
            st.k += 1;
        }
        st.ks[i] = st.k;
        i += 1;
    }
    c[w + 1] = 0;
    Some(())
}

fn go<B: Bits>(b: &mut B, buf: &mut [i32], w: usize, h: usize, median: bool, mut bad: impl FnMut(&B) -> bool) -> Option<()> {
    let mut st = State { k: 0, s: 0, ks: vec![0; w + 2] };
    let mut p = vec![0i32; w + 2];
    let mut c = vec![0i32; w + 2];
    for y in 0..h {
        let row = &mut buf[y * w..(y + 1) * w];
        if B::ENC {
            c[1..=w].copy_from_slice(row);
        }
        if median {
            line_med(b, &mut st, y == 0, &p, &mut c, w)?;
        } else {
            line_band(b, &mut st, y == 0, &p, &mut c, w)?;
        }
        if !B::ENC {
            row.copy_from_slice(&c[1..=w]);
        }
        if bad(b) {
            return None;
        }
        std::mem::swap(&mut p, &mut c);
    }
    Some(())
}

pub fn decode(d: &[u8], w: usize, h: usize, median: bool) -> Option<Vec<i32>> {
    let mut v = vec![0i32; w * h];
    let mut r = Reader::new(d);
    go(&mut r, &mut v, w, h, median, |r| r.bad)?;
    Some(v)
}
pub fn encode(v: &mut [i32], w: usize, h: usize, median: bool, cap: usize) -> Vec<u8> {
    let mut b = Writer::new(cap);
    go(&mut b, v, w, h, median, |_| false);
    b.finish()
}

#[derive(Clone, Debug)]
pub struct Band {
    pub off: usize, // relative to sample start
    pub len: usize,
    pub w: usize,
    pub h: usize,
    pub median: bool,
}
#[derive(Clone, Debug)]
pub struct Image {
    pub planes: usize,
    pub levels: usize,
    pub w: usize,
    pub h: usize,
    pub bands: Vec<Band>,
}

const EXC: [i32; 144] = [
    1, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0,
    1, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 1, 1, 1, 0, 0, 1, 0, 1, 0, 0, 0, 1, 2, 2, 1, 0, 0, 1, 1, 1, 1, 0, 0,
    1, 1, 1, 1, 0, 0, 1, 0, 1, 0, 0, 0, 1, 2, 2, 1, 0, 0, 1, 1, 1, 1, 0, 0, 1, 1, 1, 1, 1, 1, 1, 0, 1, 0, 1, 0,
    1, 2, 2, 2, 2, 1, 1, 1, 1, 2, 2, 1, 1, 1, 1, 2, 2, 1, 1, 0, 1, 1, 1, 1, 1, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1,
];

fn be(d: &[u8], o: usize, n: usize) -> Option<usize> {
    Some(d.get(o..o + n)?.iter().fold(0, |a, &b| a << 8 | b as usize))
}

/// Parse a CMP1 box payload plus the sample's own header. None = layout we do not handle.
pub fn parse(cmp1: &[u8], d: &[u8]) -> Option<Image> {
    let c = cmp1;
    let ver = be(c, 4, 2)?;
    if ver != 0x100 && ver != 0x200 {
        return None;
    }
    let (mut w, mut h, mut tw, mut th) = (be(c, 8, 4)?, be(c, 12, 4)?, be(c, 16, 4)?, be(c, 20, 4)?);
    let planes = (*c.get(25)? >> 4) as usize;
    let levels = (*c.get(26)? & 15) as usize;
    let hdr = be(c, 28, 4)?;
    if levels > 3 || !(planes == 1 || planes == 4) || hdr > d.len() {
        return None;
    }
    if planes == 4 {
        w /= 2;
        h /= 2;
        tw /= 2;
        th /= 2;
    }
    if tw < 22 || th < 22 || w > 0x7fff || h > 0x7fff || w == 0 || h == 0 {
        return None;
    }
    let (cols, rows) = ((w + tw - 1) / tw, (h + th - 1) / th);
    let nb = 3 * levels + 1;
    let mut bands = vec![];
    let mut o = 0;
    let mut toff = hdr;
    for t in 0..cols * rows {
        if be(d, o, 2)? & 0xffef != 0xff01 {
            return None;
        }
        let hs = be(d, o + 2, 2)?;
        let tsize = be(d, o + 4, 4)?;
        let (mut qp, mut extra) = (0, 0);
        if hs == 16 {
            qp = be(d, o + 12, 4)?;
            extra = be(d, o + 16, 2)?;
        }
        o += hs + 4;
        let (cx, cy) = (t % cols, t / cols);
        let right = cx + 1 < cols;
        let bottom = cy + 1 < rows;
        let tilew = if right { tw } else { w - tw * (cols - 1) };
        let tileh = if bottom { th } else { h - th * (rows - 1) };
        let mut coff = toff + qp + extra;
        for _ in 0..planes {
            if be(d, o, 2)? & 0xffef != 0xff02 || be(d, o + 2, 2)? != 8 {
                return None;
            }
            let csize = be(d, o + 4, 4)?;
            let rounded = d.get(o + 8)? >> 1 & 3;
            let partial0 = d[o + 8] & 8 != 0;
            if rounded != 0 {
                return None;
            }
            o += 12;
            // band geometry, following the reference layout
            let mut dims = vec![(0usize, 0usize); nb];
            if levels == 0 {
                dims[0] = (tilew, tileh);
            } else {
                let rw = tilew & 7;
                let rh = tileh & 7;
                let (mut ew, mut eh) = (0usize, 0usize);
                if rw > 0 && right { ew = rw; }
                if rh > 0 && bottom { eh = rh; }
                let exw = 6 * (levels - 1) * 8 + 6 * ew;
                let exh = 6 * (levels - 1) * 8 + 6 * eh;
                let (mut bw, mut bh) = (tilew, tileh);
                for l in 0..levels {
                    let wo = bw & 1;
                    let ho = bh & 1;
                    bw = (wo + bw) >> 1;
                    bh = (ho + bh) >> 1;
                    let (mut w0, mut w1, mut h0, mut h1) = (0, 0, 0, 0);
                    if right {
                        w0 = EXC[exw + 2 * l];
                        w1 = EXC[exw + 2 * l + 1];
                    }
                    if cx > 0 { w0 += 1; }
                    if bottom {
                        h0 = EXC[exh + 2 * l];
                        h1 = EXC[exh + 2 * l + 1];
                    }
                    if cy > 0 { h0 += 1; }
                    let b = nb - 1 - 3 * l; // bands run coarse -> fine
                    dims[b] = (bw + w0 as usize - wo, bh + h0 as usize - ho);
                    dims[b - 1] = (bw + w1 as usize, bh + h0 as usize - ho);
                    dims[b - 2] = (bw + w0 as usize - wo, bh + h1 as usize);
                }
                let (mut w1, mut h1) = (0, 0);
                if right { w1 = EXC[exw + 2 * (levels - 1) + 1]; }
                if bottom { h1 = EXC[exh + 2 * (levels - 1) + 1]; }
                dims[0] = (bw + w1 as usize, bh + h1 as usize);
            }
            let mut boff = coff;
            for bi in 0..nb {
                let sig = be(d, o, 2)?;
                let hs = be(d, o + 2, 2)?;
                let size = be(d, o + 4, 4)?;
                let len = if sig == 0xff03 {
                    let x = be(d, o + 8, 4)?;
                    size.checked_sub(x & 0x7ffff)?
                } else if sig == 0xff13 {
                    size.checked_sub(be(d, o + 16, 2)?)?
                } else {
                    return None;
                };
                o += hs + 4;
                if boff + size > d.len() {
                    return None;
                }
                bands.push(Band { off: boff, len, w: dims[bi].0, h: dims[bi].1, median: partial0 && bi == 0 });
                boff += size;
            }
            coff += csize;
        }
        toff += tsize;
    }
    Some(Image { planes, levels, w, h, bands })
}
