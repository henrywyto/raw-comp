mod archive;
mod coder;
mod container;
mod crx;
mod dng;
mod kernel;
mod lattice;
mod model;
mod small;
#[cfg(test)]
mod tests;

use archive::*;
use std::path::{Path, PathBuf};
use std::{fs, io::Write, process::exit, time::Instant};

const HELP: &str = "cr3pack - shrink Canon CR3 raw files, with byte-for-byte restore

  cr3pack pack    <files or folders> [-o OUTDIR]   IMG_1234.CR3 -> IMG_1234.CR3.cr3p
  cr3pack unpack  <files or folders> [-o OUTDIR]   rebuild the original CR3 files
  cr3pack verify  <files or folders>               full test restore, writes nothing
  cr3pack dng     <files or folders> [-o OUTDIR]   small LOSSY DNG that opens in RapidRAW 1.7.2+

  -o DIR   write results there, keeping subfolders (default: next to the source)
  -j N     threads to use (default: all cores)
  -v       show details
  --exact    (dng only) keep every raw value unchanged: larger, but still opens directly
  --smaller  (dng only) round by a full noise unit instead of half: smaller, 4% more noise

Folders are searched recursively. Existing results are skipped, so an interrupted
run can simply be repeated. cr3pack never deletes or changes your source files.";

struct Item { path: PathBuf, rel: PathBuf }

fn collect(p: &Path, base: &Path, ext: &str, v: &mut Vec<Item>) {
    if p.is_dir() {
        let mut e: Vec<_> = match fs::read_dir(p) {
            Ok(r) => r.flatten().map(|e| e.path()).collect(),
            Err(e) => { eprintln!("cannot read {}: {e}", p.display()); return; }
        };
        e.sort();
        for q in e {
            let link = q.symlink_metadata().map_or(true, |m| m.file_type().is_symlink());
            if q.is_dir() && !link || q.is_file() && has_ext(&q, ext) { collect(&q, base, ext, v); }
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

fn mb(n: usize) -> f64 { n as f64 / 1e6 }

fn main() {
    let mut a = std::env::args_os().skip(1);
    let cmd = a.next().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = match cmd.as_str() { "pack" | "dng" => "cr3", "unpack" | "verify" => "cr3p", _ => { println!("{HELP}"); exit((cmd != "-h" && cmd != "--help") as i32) } };
    let (mut out, mut verbose, mut inputs) = (None, false, vec![]);
    let mut step = 0.5;
    let mut threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    while let Some(x) = a.next() {
        match x.to_str() {
            Some("-o") => out = Some(PathBuf::from(a.next().unwrap_or_else(|| { eprintln!("-o needs a folder"); exit(2) }))),
            Some("-j") => threads = a.next().and_then(|s| s.to_str()?.parse().ok()).filter(|&n| n > 0).unwrap_or_else(|| { eprintln!("-j needs a number"); exit(2) }),
            Some("-v") => verbose = true,
            Some("--smaller") if cmd == "dng" => step = 1.0,
            Some("--exact") if cmd == "dng" => step = 0.0,
            Some(s) if s.starts_with('-') && !Path::new(s).exists() => { eprintln!("unknown option {s}\n\n{HELP}"); exit(2) }
            _ => inputs.push(PathBuf::from(x)),
        }
    }
    if inputs.is_empty() { eprintln!("nothing to do\n\n{HELP}"); exit(2); }
    let mut items = vec![];
    let mut failed = 0;
    for p in &inputs {
        if !p.exists() { eprintln!("FAILED {}: not found", p.display()); failed += 1; continue; }
        let base = if p.is_dir() { p.clone() } else { p.parent().unwrap_or(Path::new("")).into() };
        collect(p, &base, ext, &mut items);
    }
    std::panic::set_hook(Box::new(|_| {}));
    let _ = rayon::ThreadPoolBuilder::new().num_threads(threads).build_global();
    let ctx = Ctx { threads, gauss: model::Gauss::new() };
    let (mut tin, mut tout, mut done, mut skipped) = (0, 0, 0, 0);
    for (i, it) in items.iter().enumerate() {
        let name = it.path.display();
        let rel = if cmd == "pack" { let mut r = it.rel.clone().into_os_string(); r.push(".cr3p"); PathBuf::from(r) }
            else if cmd == "dng" { it.rel.with_extension("dng") }
            else { let s = it.rel.with_extension(""); if has_ext(&s, "cr3") { s } else { it.rel.with_extension("CR3") } };
        let dst = match &out { Some(o) => o.join(&rel), None => it.path.with_file_name(rel.file_name().unwrap()) };
        if cmd != "verify" && dst.exists() { skipped += 1; continue; }
        let t = Instant::now();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Res<(usize, usize)> {
            let d = fs::read(&it.path).map_err(|e| e.to_string())?;
            match cmd.as_str() {
                "pack" => {
                    if d.get(4..12) != Some(b"ftypcrx ") { return Err("not a Canon CR3 file".into()); }
                    let (p, rep) = pack(&ctx, &d)?;
                    // Prove the archive restores before anything is written.
                    if unpack(&ctx, &p)? != d { return Err("self-check failed, nothing written".into()); }
                    save(&dst, &p, &it.path)?;
                    if verbose {
                        for (n, (a, b)) in [("full raw", rep.raw), ("small raw", rep.small), ("previews", rep.jpeg), ("metadata", rep.other)] {
                            if a > 0 { println!("    {n:<10}{:>8.2} -> {:>6.2} MB", mb(a), mb(b)); }
                        }
                    }
                    Ok((d.len(), p.len()))
                }
                "dng" => {
                    if d.get(4..12) != Some(b"ftypcrx ") { return Err("not a Canon CR3 file".into()); }
                    let (o, r) = dng::convert(&d, step)?;
                    save(&dst, &o, &it.path)?;
                    let e = copy_edits(&it.path, &dst);
                    if verbose && e > 0 { println!("    {e} RapidRAW edit file(s) copied"); }
                    if verbose { println!("    {} levels kept, noise +{:.1}%  (measured gain {:.2}, read noise {:.1})", r.levels, 100.0 * r.noise, r.iso_gain, r.read); }
                    Ok((d.len(), o.len()))
                }
                "unpack" => { let o = unpack(&ctx, &d)?; save(&dst, &o, &it.path)?; Ok((d.len(), o.len())) }
                _ => { let o = unpack(&ctx, &d)?; let (_, h) = original_info(&d).unwrap(); if verbose { println!("    sha256 {h}"); } Ok((d.len(), o.len())) }
            }
        })).unwrap_or_else(|_| Err("internal error, file skipped".into()));
        match r {
            Ok((x, y)) => {
                done += 1; tin += x; tout += y;
                let s = t.elapsed().as_secs_f64();
                match cmd.as_str() {
                    "pack" | "dng" => println!("[{}/{}] {name}  {:.1} -> {:.1} MB  ({:.1}% smaller, {s:.0} s)", i + 1, items.len(), mb(x), mb(y), 100.0 * (1.0 - y as f64 / x as f64)),
                    "verify" => println!("[{}/{}] OK {name}  ({s:.0} s)", i + 1, items.len()),
                    _ => println!("[{}/{}] {name} -> {}  ({s:.0} s)", i + 1, items.len(), dst.display()),
                }
            }
            Err(e) => { failed += 1; eprintln!("FAILED {name}: {e}"); }
        }
    }
    print!("{done} done, {skipped} already existed, {failed} failed.");
    if (cmd == "pack" || cmd == "dng") && tin > 0 { print!("  {:.1} -> {:.1} MB, {:.1}% saved.", mb(tin), mb(tout), 100.0 * (1.0 - tout as f64 / tin as f64)); }
    println!();
    exit((failed > 0) as i32);
}
