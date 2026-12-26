//! Locates the raw tracks and JPEGs inside a CR3 (ISO-BMFF) file.

#[derive(Debug, Clone)]
pub enum Kind {
    Raw(Vec<u8>), // CMP1 payload
    Jpeg,
}
#[derive(Debug, Clone)]
pub struct Region {
    pub off: usize,
    pub len: usize,
    pub kind: Kind,
}

fn u32b(d: &[u8], o: usize) -> Option<usize> {
    Some(u32::from_be_bytes(d.get(o..o + 4)?.try_into().ok()?) as usize)
}

/// Direct child boxes of d[a..b] as (type, payload start, end)
fn boxes(d: &[u8], mut a: usize, b: usize) -> Vec<([u8; 4], usize, usize)> {
    let mut v = vec![];
    while a + 8 <= b {
        let (Some(mut n), Some(t)) = (u32b(d, a), d.get(a + 4..a + 8)) else { break };
        let mut h = 8;
        if n == 1 {
            let (Some(hi), Some(lo)) = (u32b(d, a + 8), u32b(d, a + 12)) else { break };
            n = hi << 32 | lo;
            h = 16;
        } else if n == 0 {
            n = b - a;
        }
        if n < h || n > b - a {
            break;
        }
        v.push((t.try_into().unwrap(), a + h, a + n));
        a += n;
    }
    v
}
fn child(d: &[u8], r: (usize, usize), t: &[u8; 4]) -> Option<(usize, usize)> {
    boxes(d, r.0, r.1).into_iter().find(|x| &x.0 == t).map(|x| (x.1, x.2))
}
fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

pub fn regions(d: &[u8]) -> Vec<Region> {
    let mut out: Vec<Region> = vec![];
    let top = boxes(d, 0, d.len());
    for (t, a, b) in &top {
        if t == b"moov" {
            for (t, a, b) in boxes(d, *a, *b) {
                if &t == b"trak" {
                    let _ = track(d, a, b, &mut out);
                }
            }
        } else if t == b"uuid" && b - a < 8 << 20 {
            if let Some(p) = find(&d[*a..*b], b"PRVW") {
                let p = a + p;
                if let Some(n) = u32b(d, p + 16) {
                    if d.get(p + 20..p + 22) == Some(&[0xff, 0xd8]) && p + 20 + n <= *b {
                        out.push(Region { off: p + 20, len: n, kind: Kind::Jpeg });
                    }
                }
            }
        }
    }
    out.sort_by_key(|r| r.off);
    let mut end = 0;
    out.retain(|r| {
        let ok = r.off >= end && r.off.checked_add(r.len).map_or(false, |e| e <= d.len());
        if ok {
            end = r.off + r.len;
        }
        ok
    });
    out
}

fn track(d: &[u8], a: usize, b: usize, out: &mut Vec<Region>) -> Option<()> {
    let m = child(d, (a, b), b"mdia")?;
    let m = child(d, m, b"minf")?;
    let s = child(d, m, b"stbl")?;
    let sd = child(d, s, b"stsd")?;
    let sz = child(d, s, b"stsz")?;
    let fixed = u32b(d, sz.0 + 4)?;
    let count = u32b(d, sz.0 + 8)?;
    let offs: Vec<usize> = if let Some(c) = child(d, s, b"co64") {
        (0..u32b(d, c.0 + 4)?.min(100_000))
            .map(|i| Some(u32b(d, c.0 + 8 + 8 * i)? << 32 | u32b(d, c.0 + 12 + 8 * i)?))
            .collect::<Option<_>>()?
    } else {
        let c = child(d, s, b"stco")?;
        (0..u32b(d, c.0 + 4)?.min(100_000)).map(|i| u32b(d, c.0 + 8 + 4 * i)).collect::<Option<_>>()?
    };
    let desc = &d[sd.0..sd.1];
    let cmp = find(desc, b"CMP1").and_then(|p| {
        let n = u32b(desc, p.checked_sub(4)?)?;
        Some(desc.get(p + 4..p - 4 + n)?.to_vec())
    });
    let jpeg = find(desc, b"JPEG").is_some();
    if offs.len() != count {
        return None; // several samples per chunk: left as plain data
    }
    for (i, &o) in offs.iter().enumerate() {
        let n = if fixed != 0 { fixed } else { u32b(d, sz.0 + 12 + 4 * i)? };
        if let Some(c) = &cmp {
            out.push(Region { off: o, len: n, kind: Kind::Raw(c.clone()) });
        } else if jpeg && d.get(o..o + 2) == Some(&[0xff, 0xd8]) {
            out.push(Region { off: o, len: n, kind: Kind::Jpeg });
        }
    }
    Some(())
}

/// Canon's maker notes: the CMT3 box, a small TIFF file of its own.
pub fn maker_notes(d: &[u8]) -> Option<&[u8]> {
    let moov = child(d, (0, d.len()), b"moov")?;
    boxes(d, moov.0, moov.1).into_iter().filter(|b| &b.0 == b"uuid").find_map(|(_, a, b)| {
        let (s, e) = child(d, (a + 16, b), b"CMT3")?;
        let n = d.get(s..e)?;
        n.starts_with(b"II*\0\x08\0\0\0").then_some(n)
    })
}
