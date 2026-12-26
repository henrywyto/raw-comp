//! Compact lossy DNG: rounds raw values by a fixed fraction of the sensor noise measured
//! in the photo itself, then stores them as ordinary linear raw data (lossless JPEG XL).
use crate::{archive::Res, container::{maker_notes, regions, Kind}};
use rawler::{
    decoders::{RawDecodeParams, WellKnownIFD},
    dng::{writer::DngWriter, CompressionParams, CropMode, DngCompression, DngPhotometricConversion, JxlParams, DNG_VERSION_V1_7_1},
    formats::tiff::{SRational, Value},
    rawimage::RawPhotometricInterpretation,
    rawsource::RawSource,
    tags::{DngTag, ExifTag, TiffCommonTag},
    RawImage, RawImageData,
};
use std::io::Cursor;

/// Default baseline exposure of RapidRAW, see `baseline()`
const RAPIDRAW_BASELINE: f32 = 0.7;

pub struct Report { pub levels: usize, pub noise: f64, pub iso_gain: f64, pub read: f64 }

struct Noise { gain: f64, read_var: f64, black: f64 }

/// Shot noise plus read noise: variance = gain * signal + read_var.
/// Every choice errs low, so detail is never mistaken for noise.
fn measure(px: &[u16], w: usize, h: usize, black: f64, white: f64, dark: &[(usize, usize, usize, usize)], act: (usize, usize, usize, usize)) -> Noise {
    let (mut n, mut s, mut q) = (0f64, 0f64, 0f64);
    for &(x0, y0, dw, dh) in dark {
        for y in y0..(y0 + dh).min(h) {
            for x in x0..(x0 + dw).min(w).saturating_sub(2) {
                // same-colour difference: ignores offsets between rows and channels
                let d = px[y * w + x] as f64 - px[y * w + x + 2] as f64;
                n += 1.0;
                s += d;
                q += d * d;
            }
        }
    }
    let read = (n > 5000.0).then(|| (q / n - (s / n) * (s / n)) / 2.0);
    // flat 8x8 same-colour patches, grouped by brightness
    let mut bins: Vec<Vec<(f64, f64)>> = vec![vec![]; 32];
    let (ax, ay, aw, ah) = act;
    for cy in 0..2 {
        for cx in 0..2 {
            let mut y = ay + cy;
            while y + 16 <= ay + ah {
                let mut x = ax + cx;
                while x + 20 <= ax + aw {
                    let (mut e, mut t, mut top) = (0.0, 0.0, 0u16);
                    for j in 0..8 {
                        let r = &px[(y + 2 * j) * w + x..][..20];
                        for i in 0..8 {
                            let (a, b, c) = (r[2 * i], r[2 * i + 2], r[2 * i + 4]);
                            let d = a as f64 - 2.0 * b as f64 + c as f64;
                            e += d * d;
                            t += b as f64;
                            top = top.max(b);
                        }
                    }
                    let t = t / 64.0 - black;
                    if t > 4.0 && (top as f64) < white * 0.95 {
                        bins[((t.log2() * 2.0) as usize).min(31)].push((e / 384.0, t));
                    }
                    x += 20;
                }
                y += 16;
            }
        }
    }
    let mut pts = vec![];
    for b in bins.iter_mut().filter(|b| b.len() >= 300) {
        b.sort_by(|a, b| a.0.total_cmp(&b.0));
        let k = b.len();
        // 5th percentile, corrected for what pure noise would give there
        let t = b[..k / 10].iter().map(|x| x.1).sum::<f64>() / (k / 10) as f64;
        pts.push((t, b[k / 20].0 / QUANTILE));
    }
    let read_var = read.unwrap_or_else(|| pts.iter().map(|p| p.1).fold(f64::MAX, f64::min) * 0.5);
    let read_var = if read_var.is_finite() && read_var < 1e8 { read_var.max(0.05) } else { 0.05 };
    let mut g: Vec<f64> = pts.iter().filter(|p| p.0 > 16.0).map(|p| (p.1 - read_var) / p.0).collect();
    g.sort_by(f64::total_cmp);
    let gain = if g.len() >= 3 { g[g.len() / 4].max(0.0) } else { 0.0 };
    // never claim more noise than was measured at any brightness
    let k = pts.iter().map(|p| p.1 / (gain * p.0 + read_var)).fold(1.0, f64::min).max(0.05);
    Noise { gain: gain * k, read_var: read_var * k, black }
}
/// 5th percentile of the patch estimate for pure white noise (simulated)
const QUANTILE: f64 = 0.647;

/// value -> rounded value. Unbiased: every group is replaced by its own mean.
fn table(hist: &[u64], n: &Noise, step: f64, white: usize) -> Vec<u16> {
    let len = hist.len();
    // clipped channels pile up on one value; keep those exact so highlights stay clean
    let spike = |i: usize| {
        let near: u64 = (1..=8).flat_map(|d| [i.checked_sub(d), Some(i + d)]).flatten().filter_map(|j| hist.get(j)).sum();
        hist[i] > 500 && hist[i] > near * 2
    };
    let mut out: Vec<u16> = (0..len).map(|i| i as u16).collect();
    let mut start = 0;
    let mut acc = 0.0;
    let close = |a: usize, b: usize, out: &mut Vec<u16>| {
        let (mut c, mut s) = (0u64, 0u64);
        for i in a..b {
            c += hist[i];
            s += hist[i] * i as u64;
        }
        if c > 0 {
            let m = ((s + c / 2) / c) as u16;
            out[a..b].fill(m);
        }
    };
    for i in 0..len {
        let s = (i as f64 - n.black).max(0.0);
        let width = (step * (n.gain * s + n.read_var).sqrt()).max(1.0);
        let exact = spike(i);
        if exact || i == white || acc + 1.0 / width > 1.0 + 1e-9 {
            close(start, i, &mut out);
            start = i;
            acc = 0.0;
        }
        acc += 1.0 / width;
        if exact {
            start = i + 1;
            acc = 0.0;
        }
    }
    close(start, len, &mut out);
    out
}

fn err<E: std::fmt::Display>(what: &str) -> impl Fn(E) -> String + '_ {
    move |e| format!("{what}: {e}")
}
fn ints(r: &RawImage) -> Res<&Vec<u16>> {
    match &r.data { RawImageData::Integer(v) => Ok(v), _ => Err("unexpected floating point raw".into()) }
}

/// RapidRAW brightens a CR3 taken with Auto Lighting Optimizer or Highlight Tone Priority,
/// but cannot see those settings in a DNG. Hand it the same total instead.
fn baseline(mk: Option<&rawler::formats::tiff::IFD>) -> Option<f32> {
    let e = mk?.get_entry(0x4018u16)?;
    let v = |i| e.value.get_i32(i).ok().flatten();
    let alo = match v(2) { Some(0) => 0.5, Some(1) => 0.33, Some(2) => 0.66, _ => 0.0 };
    let htp = if v(3).unwrap_or(0) > 0 { 1.0 } else { 0.0 };
    (alo + htp > 0.0).then_some(RAPIDRAW_BASELINE + alo + htp)
}

fn jpeg_size(d: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2;
    loop {
        let m = *d.get(i + 1)?;
        let l = u16::from_be_bytes([*d.get(i + 2)?, *d.get(i + 3)?]) as usize;
        if (0xc0..=0xc2).contains(&m) {
            let g = |o: usize| Some(u16::from_be_bytes([*d.get(i + o)?, *d.get(i + o + 1)?]) as u32);
            return Some((g(7)?, g(5)?));
        }
        if d[i] != 0xff { return None; }
        i += 2 + l;
    }
}

pub fn convert(d: &[u8], step: f64) -> Res<(Vec<u8>, Report)> {
    let src = RawSource::new_from_slice(d);
    let dec = rawler::get_decoder(&src).map_err(err("cannot read raw"))?;
    let par = RawDecodeParams::default();
    if dec.raw_image_count().map_err(err("cannot read raw"))? != 1 {
        return Err("holds several pictures (burst or dual pixel); not converted".into());
    }
    let mut raw = dec.raw_image(&src, &par, false).map_err(err("cannot decode raw"))?;
    let meta = dec.raw_metadata(&src, &par).map_err(err("cannot read metadata"))?;
    match &raw.photometric {
        RawPhotometricInterpretation::Cfa(c) if (c.cfa.width, c.cfa.height) == (2, 2) => {}
        _ => return Err("not a standard colour mosaic".into()),
    }
    let (w, h) = (raw.width, raw.height);
    let bl: Vec<f64> = raw.blacklevel.levels.iter().map(|r| r.n as f64 / r.d as f64).collect();
    let black = bl.iter().sum::<f64>() / bl.len().max(1) as f64;
    let white = raw.whitelevel.0.iter().copied().min().unwrap_or(65535) as usize;
    let act = raw.active_area.map_or((0, 0, w, h), |r| (r.p.x, r.p.y, r.d.w, r.d.h));
    let dark: Vec<_> = raw.blackareas.iter().map(|r| (r.p.x, r.p.y, r.d.w, r.d.h)).collect();
    let px = ints(&raw)?;
    if px.len() != w * h { return Err("unexpected raw size".into()); }
    let n = measure(px, w, h, black, white as f64, &dark, act);
    let mut hist = vec![0u64; *px.iter().max().unwrap_or(&0) as usize + 1];
    for &v in px { hist[v as usize] += 1; }
    let t = if step > 0.0 { table(&hist, &n, step, white) } else { (0..hist.len()).map(|v| v as u16).collect() };
    // error actually added, relative to the noise already in the picture
    let (mut e2, mut c) = (0.0, 0.0);
    for (i, &k) in hist.iter().enumerate() {
        let var = n.gain * (i as f64 - black).max(0.0) + n.read_var;
        e2 += k as f64 * (t[i] as f64 - i as f64).powi(2) / var;
        c += k as f64;
    }
    let mut used = vec![false; hist.len()];
    let q: Vec<u16> = px.iter().map(|&v| { used[t[v as usize] as usize] = true; t[v as usize] }).collect();
    let rep = Report { levels: used.iter().filter(|u| **u).count(), noise: (1.0 + e2 / c).sqrt() - 1.0, iso_gain: n.gain, read: n.read_var.sqrt() };
    raw.data = RawImageData::Integer(q);
    let q = trim(&mut raw)?;
    let mk = dec.ifd(&src, &par, WellKnownIFD::Makernote).ok().flatten();
    if let Some(b) = baseline(mk.as_deref()) {
        raw.baseline_exposure = Some(SRational::new((b * 100.0).round() as i32, 100));
    }

    let mut buf = Cursor::new(Vec::with_capacity(d.len() / 2));
    let we = err::<rawler::dng::writer::DngError>("cannot write DNG");
    let params = CompressionParams { jxl: JxlParams { distance: 0.0, effort: 7, decode_speed: 4 }, ljpeg92_predictor: 1, lossy_jpeg_quality: 90, deflate_float_bits: 32 };
    let mut dng = DngWriter::new(&mut buf, DNG_VERSION_V1_7_1).map_err(&we)?;
    let mut f = dng.subframe(0);
    f.raw_image(&raw, CropMode::Best, DngCompression::JpegXl, DngPhotometricConversion::Original, &params).map_err(&we)?;
    f.finalize().map_err(&we)?;
    // the camera's own 1620 px preview
    let prev = regions(d).into_iter().filter(|r| matches!(r.kind, Kind::Jpeg)).min_by_key(|r| r.len).map(|r| &d[r.off..r.off + r.len]);
    if let Some((p, (pw, ph))) = prev.and_then(|p| Some((p, jpeg_size(p)?))) {
        let img = image::load_from_memory_with_format(p, image::ImageFormat::Jpeg).ok();
        let small = if step > 0.0 { img.as_ref().and_then(lighter).filter(|s| s.len() < p.len()) } else { None };
        let mut f = dng.subframe(1);
        f.preview_jpeg(small.as_deref().unwrap_or(p), pw, ph).map_err(&we)?;
        f.finalize().map_err(&we)?;
        if let Some(i) = img { dng.thumbnail(&i, None).map_err(&we)?; }
    }
    dng.load_base_tags(&raw).map_err(&we)?;
    dng.load_metadata(&meta).map_err(&we)?;
    if let Some(o) = raw.orientation { dng.root_ifd_mut().add_tag(ExifTag::Orientation, o.to_u16()); }
    if let Some(i) = dec.ifd(&src, &par, WellKnownIFD::VirtualDngRootTags).ok().flatten() { dng.root_ifd_mut().copy(i.value_iter()); }
    // small standard tags that the metadata model does not carry
    if let Some(i) = dec.ifd(&src, &par, WellKnownIFD::Exif).ok().flatten() {
        const KEEP: [u16; 5] = [0xa20e, 0xa20f, 0xa210, 0xa401, 0x9286]; // focal plane, rendering, comment
        dng.exif_ifd_mut().copy(i.value_iter().filter(|(t, _)| KEEP.contains(t)));
    }
    if let Some(n) = maker_notes(d) { dng.root_ifd_mut().add_value(DngTag::DNGPrivateData, Value::Byte(private_data(n))); }
    if let Some(x) = dec.xpacket(&src, &par).ok().flatten() { dng.xpacket(&x).map_err(&we)?; }
    dng.root_ifd_mut().add_tag(TiffCommonTag::Software, "cr3pack");
    dng.close().map_err(&we)?;
    let out = buf.into_inner();
    check(&out, &raw, &q, maker_notes(d))?;
    Ok((out, rep))
}

/// Adobe's wrapper for maker notes in a DNG. It records where the notes used to start, so
/// readers such as ExifTool can still follow the offsets inside them.
fn private_data(cmt3: &[u8]) -> Vec<u8> {
    let used = cmt3.len() - 8; // without the box's own TIFF header
    let mut o = b"Adobe\0MakN".to_vec();
    o.extend((used as u32 + 6).to_be_bytes());
    o.extend(b"II");
    o.extend(8u32.to_be_bytes());
    o.extend(&cmt3[8..]);
    if o.len() % 2 == 1 { o.push(0); }
    o
}

/// Drops the masked border around the picture; its black level is stored as a number.
fn trim(raw: &mut RawImage) -> Res<Vec<u16>> {
    let px = ints(raw)?;
    let Some(a) = raw.active_area else { return Ok(px.clone()) };
    // stay on the same colour of the mosaic
    let whole = a.p.x + a.d.w <= raw.width && a.p.y + a.d.h <= raw.height;
    if !whole || a.p.x % 2 + a.p.y % 2 + a.d.w % 2 + a.d.h % 2 != 0 { return Ok(px.clone()); }
    let Some(mut c) = raw.crop_area else { return Ok(px.clone()) };
    if c.p.x < a.p.x || c.p.y < a.p.y || c.p.x + c.d.w > a.p.x + a.d.w || c.p.y + c.d.h > a.p.y + a.d.h { return Ok(px.clone()); }
    let q: Vec<u16> = (a.p.y..a.p.y + a.d.h).flat_map(|y| px[y * raw.width + a.p.x..][..a.d.w].iter().copied()).collect();
    c.p.x -= a.p.x;
    c.p.y -= a.p.y;
    let mut full = a;
    full.p.x = 0;
    full.p.y = 0;
    raw.crop_area = Some(c);
    raw.active_area = Some(full);
    raw.blackareas.clear();
    raw.width = a.d.w;
    raw.height = a.d.h;
    raw.data = RawImageData::Integer(q.clone());
    Ok(q)
}

/// Same size preview at a lower JPEG quality
fn lighter(i: &image::DynamicImage) -> Option<Vec<u8>> {
    let mut o = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut o, 80).encode_image(&i.to_rgb8()).ok()?;
    Some(o)
}

/// Read the finished DNG back and compare everything an editor relies on.
fn check(out: &[u8], raw: &RawImage, q: &[u16], notes: Option<&[u8]>) -> Res<()> {
    let src = RawSource::new_from_slice(out);
    let dec = rawler::get_decoder(&src).map_err(err("self-check"))?;
    let r = dec.raw_image(&src, &RawDecodeParams::default(), false).map_err(err("self-check"))?;
    let wb = |r: &RawImage| [r.wb_coeffs[0] / r.wb_coeffs[1], r.wb_coeffs[2] / r.wb_coeffs[1]];
    let close = wb(&r).iter().zip(wb(raw)).all(|(a, b)| (a - b).abs() < 1e-3 * b.abs());
    let same = ints(&r)? == q && (r.width, r.height) == (raw.width, raw.height) && r.crop_area == raw.crop_area && r.active_area.is_none_or(|a| (a.p.x, a.p.y, a.d.w, a.d.h) == (0, 0, r.width, r.height) || r.active_area == raw.active_area)
        && r.camera.cfa == raw.camera.cfa
        && r.whitelevel.0 == raw.whitelevel.0 && r.orientation.unwrap_or(rawler::Orientation::Normal) == raw.orientation.unwrap_or(rawler::Orientation::Normal);
    if let Some(n) = notes {
        let root = dec.ifd(&src, &RawDecodeParams::default(), WellKnownIFD::Root).map_err(err("self-check"))?;
        let kept = root.as_ref().and_then(|i| i.get_entry(DngTag::DNGPrivateData)).map(|e| match &e.value {
            Value::Byte(b) | Value::Undefined(b) => b.get(20..20 + n.len() - 8) == Some(&n[8..]),
            _ => false,
        });
        if kept != Some(true) { return Err("self-check of the maker notes failed, nothing written".into()); }
    }
    if !same || !close { return Err("self-check failed, nothing written".into()); }
    Ok(())
}
