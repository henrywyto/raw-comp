use cr3pack::job::{self, Mode};
use std::path::{Path, PathBuf};
use std::{process::exit, time::Instant};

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

Folders are searched recursively. With several folders, -o keeps their names. Existing results are skipped, so an interrupted
run can simply be repeated. cr3pack never deletes or changes your source files.
Prefer windows and buttons? Start cr3pack-app instead.";

fn mb(n: usize) -> f64 { n as f64 / 1e6 }

fn main() {
    let mut a = std::env::args_os().skip(1);
    let cmd = a.next().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    if !["pack", "dng", "unpack", "verify"].contains(&cmd.as_str()) { println!("{HELP}"); exit((cmd != "-h" && cmd != "--help") as i32) }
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
    let mode = match cmd.as_str() { "pack" => Mode::Pack, "dng" => Mode::Dng(step), "unpack" => Mode::Unpack, _ => Mode::Verify };
    let (items, bad) = job::find(&inputs, mode.input_ext());
    for b in &bad { eprintln!("FAILED {b}"); }
    std::panic::set_hook(Box::new(|_| {}));
    let _ = rayon::ThreadPoolBuilder::new().num_threads(threads).build_global();
    let ctx = job::context(threads);
    let (mut tin, mut tout, mut done, mut skipped, mut failed) = (0, 0, 0, 0, bad.len());
    let targets: Vec<PathBuf> = items.iter().map(|it| job::target(it, mode, out.as_deref())).collect();
    let clash = job::clashes(&targets);
    for (i, (it, dst)) in items.iter().zip(&targets).enumerate() {
        let name = it.path.display();
        if mode != Mode::Verify && clash[i] { failed += 1; eprintln!("FAILED {name}: {}", job::CLASH); continue; }
        if mode != Mode::Verify && dst.exists() { skipped += 1; continue; }
        let t = Instant::now();
        match job::convert(&ctx, &it.path, dst, mode) {
            Ok(r) => {
                done += 1;
                tin += r.before;
                tout += r.after;
                if verbose { for n in &r.notes { println!("    {n}"); } }
                let s = t.elapsed().as_secs_f64();
                let at = format!("[{}/{}]", i + 1, items.len());
                match mode {
                    Mode::Verify => println!("{at} OK {name}  ({s:.0} s)"),
                    Mode::Unpack => println!("{at} {name} -> {}  ({s:.0} s)", dst.display()),
                    _ => println!("{at} {name}  {:.1} -> {:.1} MB  ({:.1}% smaller, {s:.0} s)", mb(r.before), mb(r.after), 100.0 * (1.0 - r.after as f64 / r.before as f64)),
                }
            }
            Err(e) => { failed += 1; eprintln!("FAILED {name}: {e}"); }
        }
    }
    print!("{done} done, {skipped} already existed, {failed} failed.");
    if mode.input_ext() == "cr3" && tin > 0 { print!("  {:.1} -> {:.1} MB, {:.1}% saved.", mb(tin), mb(tout), 100.0 * (1.0 - tout as f64 / tin as f64)); }
    println!();
    exit((failed > 0) as i32);
}
