//! Range coder working on 24-bit cumulative frequencies.
pub const TB: u32 = 24;
pub const T: u32 = 1 << TB;

pub trait Coder {
    /// `cdf(x)` = cumulative frequency strictly below x+1; monotone, cdf(hi) = T.
    fn code(&mut self, x: i32, guess: i32, step: i32, lo: i32, hi: i32, cdf: impl Fn(i32) -> u32) -> i32;
}

pub struct Enc {
    low: u64,
    range: u64,
    pub out: Vec<u8>,
}
impl Enc {
    pub fn new() -> Self {
        Enc { low: 0, range: 1 << 56, out: vec![] }
    }
    #[inline(always)]
    fn put(&mut self, a: u32, b: u32) {
        let r = self.range >> TB;
        self.low += r * a as u64;
        self.range = r * (b - a) as u64;
        if self.low >> 56 != 0 {
            self.low &= (1 << 56) - 1;
            for x in self.out.iter_mut().rev() {
                *x = x.wrapping_add(1);
                if *x != 0 {
                    break;
                }
            }
        }
        while self.range < 1 << 48 {
            self.out.push((self.low >> 48) as u8);
            self.low = (self.low << 8) & ((1 << 56) - 1);
            self.range <<= 8;
        }
    }
    pub fn finish(mut self) -> Vec<u8> {
        for _ in 0..7 {
            self.out.push((self.low >> 48) as u8);
            self.low = (self.low << 8) & ((1 << 56) - 1);
        }
        self.out
    }
}
impl Coder for Enc {
    #[inline(always)]
    fn code(&mut self, x: i32, _: i32, _: i32, lo: i32, _: i32, cdf: impl Fn(i32) -> u32) -> i32 {
        let a = if x == lo { 0 } else { cdf(x - 1) };
        self.put(a, cdf(x));
        x
    }
}

pub struct Dec<'a> {
    code: u64,
    range: u64,
    d: &'a [u8],
    pos: usize,
}
impl<'a> Dec<'a> {
    pub fn new(d: &'a [u8]) -> Self {
        let mut s = Dec { code: 0, range: 1 << 56, d, pos: 0 };
        for _ in 0..7 {
            s.code = s.code << 8 | s.byte();
        }
        s
    }
    #[inline(always)]
    fn byte(&mut self) -> u64 {
        self.pos += 1;
        self.d.get(self.pos - 1).copied().unwrap_or(0) as u64
    }
}
impl Coder for Dec<'_> {
    #[inline(always)]
    fn code(&mut self, _: i32, guess: i32, step: i32, lo: i32, hi: i32, cdf: impl Fn(i32) -> u32) -> i32 {
        let r = self.range >> TB;
        let t = (self.code / r).min(T as u64 - 1) as u32;
        // smallest x with cdf(x) > t
        let (mut a, mut b) = (lo, hi); // answer in [a, b]
        let g = guess.clamp(lo, hi);
        let mut s = step.max(1);
        if cdf(g) > t {
            b = g;
            while b - a > s {
                let m = b - s;
                if cdf(m) > t { b = m; s *= 2; } else { a = m + 1; break; }
            }
        } else {
            a = (g + 1).min(hi);
            while b - a > s {
                let m = a + s;
                if cdf(m) > t { b = m; break; } else { a = m + 1; s *= 2; }
            }
        }
        while a < b {
            let m = a + ((b - a) >> 1);
            if cdf(m) > t { b = m } else { a = m + 1 }
        }
        let c0 = if a == lo { 0 } else { cdf(a - 1) };
        let c1 = cdf(a);
        self.code = self.code.wrapping_sub(r * c0 as u64);
        self.range = r * (c1.wrapping_sub(c0)).max(1) as u64;
        while self.range < 1 << 48 {
            self.code = self.code << 8 | self.byte();
            self.range <<= 8;
        }
        a
    }
}
