//! One conversion engine for the command line and the desktop app.
use crate::archive::{original_info, pack, unpack, Ctx, Res};
use crate::dng;
use std::path::{Path, PathBuf};
use std::{fs, io::Write};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Pack,
    /// Rounding step in units of the sensor noise; 0 keeps every value.
    Dng(f64),
    Unpack,
    Verify,
}
impl Mode {
    pub const COMPACT: Mode = Mode::Dng(0.5);
    pub const SMALLER: Mode = Mode::Dng(1.0);
    pub const EXACT: Mode = Mode::Dng(0.0);

    pub fn input_ext(self) -> &'static str {
        match self { Mode::Pack | Mode::Dng(_) => "cr3", Mode::Unpack | Mode::Verify => "cr3p" }
    }
    /// The same choice as command line words
    pub fn words(self) -> &'static str {
        match self {
            Mode::Pack => "pack",
            Mode::Unpack => "unpack",
            Mode::Verify => "verify",
            Mode::Dng(s) if s == 0.0 => "dng --exact",
            Mode::Dng(s) if s >= 1.0 => "dng --smaller",
            Mode::Dng(_) => "dng",
        }
    }
}

pub struct Done {
    pub before: usize,
    pub after: usize,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub path: PathBuf,
    /// position below the folder it was found in
    pub rel: PathBuf,
}

fn walk(p: &Path, base: &Path, ext: &str, v: &mut Vec<Item>, bad: &mut Vec<String>) {
    if p.is_dir() {
        let mut e: Vec<_> = match fs::read_dir(p) {
            Ok(r) => r.flatten().map(|e| e.path()).collect(),
            Err(e) => { bad.push(format!("{}: cannot read ({e})", p.display())); return; }
        };
        e.sort();
        for q in e {
            let link = q.symlink_metadata().map_or(true, |m| m.file_type().is_symlink());
            if q.is_dir() && !link || q.is_file() && has_ext(&q, ext) { walk(&q, base, ext, v, bad); }
        }
    } else {
        v.push(Item { path: p.into(), rel: p.strip_prefix(base).unwrap_or(p).into() });
    }
}
fn has_ext(p: &Path, e: &str) -> bool {
    p.extension().map_or(false, |x| x.eq_ignore_ascii_case(e)) && !p.file_name().map_or(false, |n| n.to_string_lossy().starts_with("._"))
}

/// Write to a temporary name, flush to disk, then rename, so a crash never leaves a half file.
fn save(dst: &Path, d: &[u8], like: &Path) -> Res<()> {
    let e = |e: std::io::Error| format!("cannot write {}: {e}", dst.display());
    if let Some(p) = dst.parent() { fs::create_dir_all(p).map_err(e)?; }
    let mut t = dst.as_os_str().to_owned();
    t.push(".part");
    let t = PathBuf::from(t);
    let r = (|| {
        let mut f = fs::File::create(&t)?;
        f.write_all(d)?;
        if let Ok(m) = fs::metadata(like).and_then(|m| m.modified()) { let _ = f.set_modified(m); }
        f.sync_all()?;
        drop(f);
        fs::rename(&t, dst)
    })();
    if r.is_err() { let _ = fs::remove_file(&t); }
    r.map_err(e)
}

/// RapidRAW keeps edits in NAME.rrdata (and NAME.xxxxxx.rrdata for virtual copies).
fn copy_edits(src: &Path, dst: &Path) -> usize {
    let (Some(dir), Some(a), Some(b)) = (src.parent(), src.file_name(), dst.file_name()) else { return 0 };
    let (a, b) = (a.to_string_lossy(), b.to_string_lossy());
    let dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
    let mut n = 0;
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let f = e.file_name().to_string_lossy().into_owned();
        let Some(rest) = f.strip_prefix(&*a) else { continue };
        if rest.starts_with('.') && rest.ends_with(".rrdata") {
            let t = dst.with_file_name(format!("{b}{rest}"));
            if !t.exists() && fs::copy(e.path(), t).is_ok() { n += 1; }
        }
    }
    n
}

/// All matching files in the given files and folders, plus messages for what could not be read.
/// With several folders, results keep each folder's name so equal photo names cannot collide.
pub fn find(inputs: &[PathBuf], ext: &str) -> (Vec<Item>, Vec<String>) {
    let (mut v, mut bad) = (vec![], vec![]);
    let several = inputs.iter().filter(|p| p.is_dir()).count() > 1;
    for p in inputs {
        if !p.exists() {
            bad.push(format!("{}: not found", p.display()));
            continue;
        }
        let base = if p.is_dir() { p.clone() } else { p.parent().unwrap_or(Path::new("")).into() };
        let from = v.len();
        walk(p, &base, ext, &mut v, &mut bad);
        if let (true, true, Some(n)) = (several, p.is_dir(), p.file_name()) {
            for i in &mut v[from..] { i.rel = Path::new(n).join(&i.rel); }
        }
    }
    (v, bad)
}

/// Where the result goes: below `out`, or next to the source.
pub fn target(it: &Item, mode: Mode, out: Option<&Path>) -> PathBuf {
    let rel = match mode {
        Mode::Pack => { let mut r = it.rel.clone().into_os_string(); r.push(".cr3p"); PathBuf::from(r) }
        Mode::Dng(_) => it.rel.with_extension("dng"),
        _ => { let s = it.rel.with_extension(""); if has_ext(&s, "cr3") { s } else { it.rel.with_extension("CR3") } }
    };
    match out {
        Some(o) => o.join(&rel),
        None => it.path.with_file_name(rel.file_name().unwrap_or_default()),
    }
}

/// Marks items whose result would land on the same file as an earlier item of this run.
pub fn clashes(targets: &[PathBuf]) -> Vec<bool> {
    let mut seen = std::collections::HashSet::new();
    // compare without case: Windows and Mac treat A.dng and a.dng as one file
    targets.iter().map(|t| !seen.insert(t.to_string_lossy().to_lowercase())).collect()
}
pub const CLASH: &str = "another photo in this run has the same output name; convert it to a different folder";

/// Converts one file. Results are checked before anything is written; sources are never changed.
pub fn convert(ctx: &Ctx, src: &Path, dst: &Path, mode: Mode) -> Res<Done> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let d = fs::read(src).map_err(|e| format!("cannot read: {e}"))?;
        let raw = d.get(4..12) == Some(b"ftypcrx ");
        if mode.input_ext() == "cr3" && !raw { return Err("not a Canon CR3 file".into()); }
        let mut notes = vec![];
        let after = match mode {
            Mode::Pack => {
                let (p, rep) = pack(ctx, &d)?;
                if unpack(ctx, &p)? != d { return Err("self-check failed, nothing written".into()); }
                save(dst, &p, src)?;
                for (n, (a, b)) in [("full raw", rep.raw), ("small raw", rep.small), ("previews", rep.jpeg), ("metadata", rep.other)] {
                    if a > 0 { notes.push(format!("{n:<10}{:>8.2} -> {:>6.2} MB", a as f64 / 1e6, b as f64 / 1e6)); }
                }
                p.len()
            }
            Mode::Dng(step) => {
                let (o, r) = dng::convert(&d, step)?;
                save(dst, &o, src)?;
                let e = copy_edits(src, dst);
                if e > 0 { notes.push(format!("{e} RapidRAW edit file(s) copied")); }
                notes.push(format!("{} levels kept, noise +{:.1}%  (measured gain {:.2}, read noise {:.1})", r.levels, 100.0 * r.noise, r.iso_gain, r.read));
                o.len()
            }
            Mode::Unpack => { let o = unpack(ctx, &d)?; save(dst, &o, src)?; o.len() }
            Mode::Verify => {
                let o = unpack(ctx, &d)?;
                if let Some((_, h)) = original_info(&d) { notes.push(format!("sha256 {h}")); }
                o.len()
            }
        };
        Ok(Done { before: d.len(), after, notes })
    })).unwrap_or_else(|_| Err("internal error, file skipped".into()))
}

pub fn context(threads: usize) -> Ctx {
    Ctx { threads, gauss: crate::model::Gauss::new() }
}
