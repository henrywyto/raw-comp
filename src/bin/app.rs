//! cr3pack-app: a contact sheet for converting many photos at once.
//! It runs the same engine as the command line tool and never changes source files.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use cr3pack::{container::{regions, Kind}, job::{self, Item, Mode}};
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, CornerRadius, FontFamily, FontId, Layout, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2};
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{atomic::{AtomicBool, Ordering}, mpsc::{channel, Receiver, Sender}, Arc, Condvar, Mutex};
use std::time::Instant;

// A neutral grey sheet keeps the photos' colours true; the marks are grease pencil yellow.
const SHEET: Color32 = Color32::from_rgb(0x3e, 0x3e, 0x3e);
const SIDE: Color32 = Color32::from_rgb(0x2f, 0x2f, 0x2f);
const MAT: Color32 = Color32::from_rgb(0x28, 0x28, 0x28);
const LINE: Color32 = Color32::from_rgb(0x5c, 0x5c, 0x5c);
const INK: Color32 = Color32::from_rgb(0xf2, 0xf2, 0xf2);
const SOFT: Color32 = Color32::from_rgb(0xbd, 0xbd, 0xbd);
const PENCIL: Color32 = Color32::from_rgb(0xff, 0xd2, 0x3f);
const FAULT: Color32 = Color32::from_rgb(0xff, 0x9c, 0x87);

const CELL: Vec2 = vec2(196.0, 194.0);
const GAP: f32 = 14.0;
const KEEP_THUMBS: usize = 500;

struct Choice {
    mode: Mode,
    key: &'static str,
    name: &'static str,
    about: &'static str,
    /// typical size of the result against the source, from the R10 test photos
    ratio: f64,
}
const COMPRESS: [Choice; 4] = [
    Choice { mode: Mode::COMPACT, key: "compact", name: "Compact DNG", about: "Opens directly. Adds about 1% noise.", ratio: 0.37 },
    Choice { mode: Mode::SMALLER, key: "smaller", name: "Smaller DNG", about: "Opens directly. Adds about 4% noise.", ratio: 0.27 },
    Choice { mode: Mode::EXACT, key: "exact", name: "Exact DNG", about: "Opens directly. Pixel values unchanged.", ratio: 0.80 },
    Choice { mode: Mode::Pack, key: "pack", name: "CR3 archive", about: "Unpack it to get the identical CR3 back.", ratio: 0.83 },
];
const RESTORE: [Choice; 2] = [
    Choice { mode: Mode::Unpack, key: "unpack", name: "Unpack to CR3", about: "Rebuilds the original CR3 files.", ratio: 1.2 },
    Choice { mode: Mode::Verify, key: "verify", name: "Check archives", about: "Test restore of each file. Writes nothing.", ratio: 0.0 },
];
fn choice(key: &str) -> &'static Choice {
    COMPRESS.iter().chain(&RESTORE).find(|c| c.key == key).unwrap_or(&COMPRESS[0])
}

#[derive(Clone, PartialEq)]
enum State { Ready, Working, Done(usize), Present, Failed(String) }

struct Photo {
    item: Item,
    size: u64,
    picked: bool,
    state: State,
    thumb: Thumb,
    seen: u64,
}
enum Thumb { None, Asked, Ready(egui::TextureHandle), Missing }

enum Msg {
    Found(u64, Vec<(Item, u64)>, Vec<String>),
    Thumb(u64, usize, Option<egui::ColorImage>),
    Start(usize),
    End(usize, State),
    Finished,
}

/// Newest request first, so the photos on screen appear before those scrolled past.
#[derive(Default)]
struct Wanted { list: Mutex<Vec<(u64, usize, PathBuf)>>, bell: Condvar }

struct Run {
    stop: Arc<AtomicBool>,
    began: Instant,
    total: usize,
    bytes_total: u64,
    bytes_done: u64,
    out: Option<PathBuf>,
    mode: Mode,
    ended: Option<f32>,
    done: usize,
    present: usize,
    failed: usize,
    before: f64,
    after: f64,
}

struct App {
    photos: Vec<Photo>,
    roots: Vec<PathBuf>,
    known: HashSet<PathBuf>,
    key: String,
    out: Option<PathBuf>,
    beside: bool,
    gentle: bool,
    scanning: usize,
    problems: Vec<String>,
    show_problems: bool,
    run: Option<Run>,
    closing: bool,
    last_click: Option<usize>,
    sheet: u64,
    frame: u64,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    wanted: Arc<Wanted>,
}

fn font(size: f32) -> FontId { FontId::new(size, FontFamily::Proportional) }
fn strong(size: f32) -> FontId { FontId::new(size, FontFamily::Name("strong".into())) }
fn bytes(b: f64) -> String {
    if b >= 1e12 { format!("{:.2} TB", b / 1e12) } else if b >= 1e9 { format!("{:.1} GB", b / 1e9) } else { format!("{:.1} MB", b / 1e6) }
}
fn count(n: usize, one: &str) -> String { if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") } }
fn time_left(s: f32) -> String {
    let m = (s / 60.0).round() as u64;
    if s < 50.0 { "under a minute left".into() } else if m < 60 { format!("about {} left", count(m.max(1) as usize, "minute")) } else { format!("about {} h {:02} min left", m / 60, m % 60) }
}

/// The camera's 1620 px preview sits near the start, so only that part is read.
fn load_thumb(p: &Path) -> Option<egui::ColorImage> {
    let mut d = vec![];
    std::fs::File::open(p).ok()?.take(1_500_000).read_to_end(&mut d).ok()?;
    let r = regions(&d).into_iter().find(|r| matches!(r.kind, Kind::Jpeg))?;
    let mut i = image::load_from_memory_with_format(&d[r.off..r.off + r.len], image::ImageFormat::Jpeg).ok()?.thumbnail(392, 392);
    let head = &d[..d.len().min(65536)];
    if let Some(a) = head.windows(12).position(|w| &w[..4] == b"CMT1" && &w[4..8] == b"II*\0") {
        let t = &head[a + 4..];
        let n = u16::from_le_bytes([*t.get(8)?, *t.get(9)?]) as usize;
        let o = (0..n.min(64)).filter_map(|k| t.get(10 + 12 * k..22 + 12 * k)).find(|e| e[..2] == [0x12, 0x01]).map_or(1, |e| e[8]);
        i = match o { 3 => i.rotate180(), 6 => i.rotate90(), 8 => i.rotate270(), _ => i };
    }
    let i = i.to_rgb8();
    Some(egui::ColorImage::from_rgb([i.width() as usize, i.height() as usize], i.as_raw()))
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, start: Vec<PathBuf>) -> Self {
        style(&cc.egui_ctx);
        let (tx, rx) = channel();
        let wanted = Arc::new(Wanted::default());
        for _ in 0..2 {
            let (w, tx, ctx) = (wanted.clone(), tx.clone(), cc.egui_ctx.clone());
            std::thread::spawn(move || loop {
                let (sheet, i, p) = {
                    let mut l = w.list.lock().unwrap();
                    loop {
                        if let Some(x) = l.pop() { break x; }
                        l = w.bell.wait(l).unwrap();
                    }
                };
                let t = std::panic::catch_unwind(|| load_thumb(&p)).ok().flatten();
                if tx.send(Msg::Thumb(sheet, i, t)).is_err() { return; }
                ctx.request_repaint();
            });
        }
        let get = |k: &str| cc.storage.and_then(|s| s.get_string(k));
        let mut a = App {
            photos: vec![], roots: vec![], known: HashSet::new(),
            key: choice(&get("format").unwrap_or_default()).key.into(),
            out: get("folder").filter(|s| !s.is_empty()).map(PathBuf::from),
            beside: get("beside").as_deref() == Some("yes"),
            gentle: get("gentle").as_deref() == Some("yes"),
            scanning: 0, problems: vec![], show_problems: false, run: None, closing: false,
            last_click: None, sheet: 0, frame: 0, tx, rx, wanted,
        };
        a.add(start, &cc.egui_ctx);
        a
    }

    fn mode(&self) -> Mode { choice(&self.key).mode }
    fn restoring(&self) -> bool { self.mode().input_ext() == "cr3p" }
    fn busy(&self) -> bool { self.run.as_ref().is_some_and(|r| r.ended.is_none()) }

    fn add(&mut self, inputs: Vec<PathBuf>, ctx: &egui::Context) {
        for p in inputs {
            if !self.roots.contains(&p) { self.roots.push(p.clone()); }
            self.scanning += 1;
            let (tx, ctx, sheet, ext) = (self.tx.clone(), ctx.clone(), self.sheet, self.mode().input_ext());
            std::thread::spawn(move || {
                let folder = p.is_dir();
                let (v, bad) = job::find(std::slice::from_ref(&p), ext);
                let v = v.into_iter()
                    .filter(|i| folder || i.path.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)))
                    .map(|i| { let s = i.path.metadata().map_or(0, |m| m.len()); (i, s) }).collect();
                let _ = tx.send(Msg::Found(sheet, v, bad));
                ctx.request_repaint();
            });
        }
    }

    fn clear(&mut self) {
        self.sheet += 1;
        self.photos.clear();
        self.known.clear();
        self.roots.clear();
        self.problems.clear();
        self.scanning = 0;
        self.last_click = None;
        self.run = None;
        self.wanted.list.lock().unwrap().clear();
    }

    /// Switching between compressing and restoring looks for other files in the same folders.
    fn choose(&mut self, key: &str, ctx: &egui::Context) {
        let was = self.mode().input_ext();
        if self.key != key {
            self.key = key.into();
            for p in &mut self.photos { p.state = State::Ready; }
            if !self.busy() { self.run = None; }
        }
        if was != self.mode().input_ext() {
            let again: Vec<_> = self.roots.iter().filter(|p| p.is_dir()).cloned().collect();
            self.clear();
            self.add(again, ctx);
        }
    }

    fn receive(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Found(sheet, v, bad) if sheet == self.sheet => {
                    self.scanning = self.scanning.saturating_sub(1);
                    self.problems.extend(bad);
                    for (item, size) in v {
                        if self.known.insert(item.path.clone()) {
                            self.photos.push(Photo { item, size, picked: true, state: State::Ready, thumb: Thumb::None, seen: 0 });
                        }
                    }
                }
                Msg::Thumb(sheet, i, t) if sheet == self.sheet => if let Some(p) = self.photos.get_mut(i) {
                    p.thumb = match t {
                        Some(c) => Thumb::Ready(ctx.load_texture(format!("t{sheet}-{i}"), c, egui::TextureOptions::LINEAR)),
                        None => Thumb::Missing,
                    };
                },
                Msg::Start(i) => self.photos[i].state = State::Working,
                Msg::End(i, s) => {
                    if let State::Failed(e) = &s { self.problems.push(format!("{}: {e}", self.photos[i].item.path.display())); }
                    if let Some(r) = &mut self.run {
                        r.bytes_done += self.photos[i].size;
                        match &s {
                            State::Done(a) => { r.done += 1; r.before += self.photos[i].size as f64; r.after += *a as f64; }
                            State::Present => r.present += 1,
                            _ => r.failed += 1,
                        }
                    }
                    self.photos[i].state = s;
                }
                Msg::Finished => {
                    if let Some(r) = &mut self.run { r.ended = Some(r.began.elapsed().as_secs_f32()); }
                    if self.closing { ctx.send_viewport_cmd(egui::ViewportCommand::Close); }
                }
                _ => {}
            }
        }
    }

    /// With several folders, results keep the folder's name so photos cannot collide.
    fn placed(&self, it: &Item) -> Item {
        let mut it = it.clone();
        let folders: Vec<_> = self.roots.iter().filter(|r| r.is_dir()).collect();
        if folders.len() > 1 {
            if let Some(n) = folders.iter().filter(|r| it.path.starts_with(r)).max_by_key(|r| r.as_os_str().len()).and_then(|r| r.file_name()) {
                it.rel = Path::new(n).join(&it.rel);
            }
        }
        it
    }

    fn start(&mut self, ctx: &egui::Context) {
        let mode = self.mode();
        let out = if self.beside { None } else { self.out.clone() };
        let idx: Vec<usize> = (0..self.photos.len()).filter(|&i| self.photos[i].picked).collect();
        let targets: Vec<PathBuf> = idx.iter().map(|&i| job::target(&self.placed(&self.photos[i].item), mode, out.as_deref())).collect();
        let clash = job::clashes(&targets);
        self.problems.clear();
        for &i in &idx { self.photos[i].state = State::Ready; }
        let work: Vec<_> = idx.iter().zip(targets).zip(clash).map(|((&i, t), c)| (i, self.photos[i].item.path.clone(), t, c)).collect();
        let stop = Arc::new(AtomicBool::new(false));
        self.run = Some(Run {
            stop: stop.clone(), began: Instant::now(), total: idx.len(), out, mode, ended: None, bytes_done: 0, done: 0, present: 0, failed: 0, before: 0.0, after: 0.0,
            bytes_total: idx.iter().map(|&i| self.photos[i].size).sum(),
        });
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        let threads = if self.gentle { (cores / 2).max(1) } else { cores };
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let engine = job::context(threads);
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build();
            for (i, src, dst, clash) in work {
                if stop.load(Ordering::Relaxed) { break; }
                let s = if mode != Mode::Verify && clash {
                    State::Failed(job::CLASH.into())
                } else if mode != Mode::Verify && dst.exists() {
                    State::Present
                } else {
                    let _ = tx.send(Msg::Start(i));
                    ctx.request_repaint();
                    let go = || job::convert(&engine, &src, &dst, mode);
                    match match &pool { Ok(p) => p.install(go), Err(_) => go() } {
                        Ok(d) => State::Done(d.after),
                        Err(e) => State::Failed(e),
                    }
                };
                let _ = tx.send(Msg::End(i, s));
                ctx.request_repaint();
            }
            let _ = tx.send(Msg::Finished);
            ctx.request_repaint();
        });
    }

    fn pick_out(&mut self) {
        if let Some(p) = rfd::FileDialog::new().set_title("Save results to").pick_folder() {
            self.out = Some(p);
            self.beside = false;
        }
    }

    fn command(&self) -> String {
        let q = |p: &Path| format!("\"{}\"", p.display());
        let mut s = format!("cr3pack {}", self.mode().words());
        for r in &self.roots { s += " "; s += &q(r); }
        if let (Some(o), false, true) = (&self.out, self.beside, self.mode() != Mode::Verify) { s += " -o "; s += &q(o); }
        s
    }

    // ---------- side panel ----------

    fn side(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let busy = self.busy();
        ui.add_space(4.0);
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for (label, key, on) in [("Compress", "compact", !self.restoring()), ("Restore", "unpack", self.restoring())] {
                    let b = egui::Button::selectable(on, RichText::new(label).font(strong(15.0))).min_size(vec2(136.0, 32.0));
                    if ui.add(b).clicked() && !on { self.choose(key, &ctx); }
                }
            });
            ui.add_space(14.0);
            let list: &[Choice] = if self.restoring() { &RESTORE } else { &COMPRESS };
            for c in list {
                if option(ui, c, self.key == c.key) { self.choose(c.key, &ctx); }
            }
            if self.mode() != Mode::Verify {
                ui.add_space(12.0);
                ui.label(RichText::new("Save to").font(strong(15.0)));
                ui.add_space(2.0);
                let name = self.out.as_ref().map_or("Choose a folder".into(), |p| p.file_name().map_or(p.display().to_string(), |n| n.to_string_lossy().into_owned()));
                ui.horizontal(|ui| {
                    if dot(ui, !self.beside, "", 20.0, "Save to the chosen folder") { self.beside = false; }
                    let r = ui.add_sized([244.0, 30.0], egui::Button::new(RichText::new(name)).truncate());
                    let r = match &self.out { Some(p) => r.on_hover_text(p.display().to_string()), None => r };
                    if r.clicked() { self.pick_out(); }
                });
                if dot(ui, self.beside, "Next to the originals", 272.0, "Save next to the originals") { self.beside = true; }
            }
            ui.add_space(12.0);
            ui.checkbox(&mut self.gentle, "Use half the processor").on_hover_text("Slower, but leaves room for other work");
        });

        ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
            ui.add_space(6.0);
            let (n, size) = self.photos.iter().filter(|p| p.picked).fold((0, 0u64), |a, p| (a.0 + 1, a.1 + p.size));
            let what = if self.restoring() { "archive" } else { "photo" };
            if busy {
                let asked = self.run.as_ref().is_some_and(|r| r.stop.load(Ordering::Relaxed));
                let b = egui::Button::new(RichText::new(if asked { "Finishing this one" } else { "Stop after this one" }).font(strong(17.0))).min_size(vec2(272.0, 44.0));
                if ui.add_enabled(!asked, b).clicked() { if let Some(r) = &self.run { r.stop.store(true, Ordering::Relaxed); } }
            } else {
                let place = self.beside || self.out.is_some() || self.mode() == Mode::Verify;
                let verb = match self.mode() { Mode::Verify => "Check", Mode::Unpack => "Unpack", Mode::Pack => "Pack", _ => "Convert" };
                let label = if n == 0 { format!("Select {what}s to start") } else if !place { "Choose where to save".into() } else { format!("{verb} {}", count(n, what)) };
                let ink = if n > 0 { Color32::from_rgb(0x1c, 0x1c, 0x1c) } else { SOFT };
                let b = egui::Button::new(RichText::new(label).font(strong(17.0)).color(ink)).fill(if n > 0 { PENCIL } else { LINE }).min_size(vec2(272.0, 44.0));
                if ui.add_enabled(n > 0, b).clicked() { if place { self.start(&ctx) } else { self.pick_out() } }
                if n > 0 && !self.restoring() {
                    let r = choice(&self.key).ratio;
                    ui.add_space(4.0);
                    ui.label(RichText::new(format!("{} now, about {} after", bytes(size as f64), bytes(size as f64 * r))).color(SOFT));
                }
                if n > 0 && n == self.photos.len() && place {
                    let r = ui.add(egui::Button::new(RichText::new("Copy as a command").color(SOFT).underline()).frame(false));
                    if r.on_hover_text(self.command()).clicked() { ctx.copy_text(self.command()); }
                }
            }
        });
    }

    // ---------- bars ----------

    fn top(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let busy = self.busy();
        ui.horizontal_centered(|ui| {
            ui.add_enabled_ui(!busy, |ui| {
                if ui.button("Add folder").clicked() {
                    if let Some(v) = rfd::FileDialog::new().set_title("Folders with photos").pick_folders() { self.add(v, &ctx); }
                }
                if ui.button("Add files").clicked() {
                    let e = self.mode().input_ext();
                    if let Some(v) = rfd::FileDialog::new().add_filter(e.to_uppercase(), &[e, &e.to_uppercase()]).pick_files() { self.add(v, &ctx); }
                }
                if !self.photos.is_empty() {
                    ui.add_space(10.0);
                    let n = self.photos.iter().filter(|p| p.picked).count();
                    if ui.add_enabled(n < self.photos.len(), egui::Button::new("Select all")).clicked() { self.photos.iter_mut().for_each(|p| p.picked = true); }
                    if ui.add_enabled(n > 0, egui::Button::new("Select none")).clicked() { self.photos.iter_mut().for_each(|p| p.picked = false); }
                    if ui.button("Clear sheet").on_hover_text("Empties this window. Your files stay where they are.").clicked() { self.clear(); }
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.scanning > 0 {
                    ui.spinner();
                    ui.label("Looking through folders");
                } else if !self.photos.is_empty() {
                    let n = self.photos.iter().filter(|p| p.picked).count();
                    ui.label(RichText::new(format!("{n} of {} selected", self.photos.len())).color(SOFT));
                }
            });
        });
    }

    fn bottom(&mut self, ui: &mut egui::Ui) {
        let Some(r) = &self.run else { return };
        let (before, after, done, present, failed) = (r.before, r.after, r.done, r.present, r.failed);
        let finished = done + present + failed;
        let saving = matches!(r.mode, Mode::Pack | Mode::Dng(_)) && before > 0.0;
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.set_min_height(32.0);
            let text = match r.ended {
                None => format!("{finished} of {} finished", r.total),
                Some(_) => {
                    let verb = match r.mode { Mode::Verify => "Checked", Mode::Unpack => "Unpacked", Mode::Pack => "Packed", _ => "Converted" };
                    let left = r.total - finished;
                    let mut s = format!("{verb} {}", count(done, if r.mode.input_ext() == "cr3" { "photo" } else { "archive" }));
                    if present > 0 { s += &format!(", {present} already there"); }
                    if left > 0 { s += &format!(", {left} not started"); }
                    s
                }
            };
            ui.label(RichText::new(text).font(strong(17.0)));
            if saving { ui.label(RichText::new(format!("{} became {}, {:.0}% saved", bytes(before), bytes(after), 100.0 * (1.0 - after / before))).color(SOFT)); }
            if failed > 0 && ui.add(egui::Button::new(RichText::new(format!("{failed} failed, show why")).color(FAULT))).clicked() { self.show_problems = true; }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if r.ended.is_none() {
                    let f = r.bytes_done as f32 / r.bytes_total.max(1) as f32;
                    if f > 0.0 { ui.label(RichText::new(time_left(r.began.elapsed().as_secs_f32() * (1.0 - f) / f)).color(SOFT)); }
                } else if let (Some(o), true) = (&r.out, done + present > 0 && r.mode != Mode::Verify) {
                    if ui.button("Open folder").clicked() { let _ = open::that_detached(o); }
                }
            });
        });
        ui.add_space(4.0);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
        ui.painter().rect_filled(rect, 0.0, LINE);
        let f = if r.ended.is_some() && finished == r.total { 1.0 } else { r.bytes_done as f32 / r.bytes_total.max(1) as f32 };
        ui.painter().rect_filled(Rect::from_min_size(rect.min, vec2(rect.width() * f, 6.0)), 0.0, PENCIL);
        ui.add_space(6.0);
    }

    // ---------- contact sheet ----------

    fn empty(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let r = ui.available_rect_before_wrap();
        let what = if self.restoring() { "packed .cr3p files" } else { "CR3 photos" };
        // blank frames of the sheet
        let p = ui.painter();
        let cols = ((r.width() - GAP) / (CELL.x + GAP)).floor().max(1.0);
        let left = r.left() + (r.width() - cols * (CELL.x + GAP) + GAP) / 2.0;
        let mut y = r.top() + GAP;
        while y < r.bottom() {
            for c in 0..cols as i32 {
                p.rect_stroke(Rect::from_min_size(pos2(left + c as f32 * (CELL.x + GAP), y), vec2(CELL.x, CELL.x / 1.5)), 0.0, Stroke::new(1.0, Color32::from_rgb(0x4a, 0x4a, 0x4a)), StrokeKind::Inside);
            }
            y += CELL.y + GAP;
        }
        let looked = !self.roots.is_empty() && self.scanning == 0;
        let b = Rect::from_center_size(r.center(), vec2(420.0, 170.0));
        p.rect_filled(b, 0.0, SHEET);
        ui.scope_builder(egui::UiBuilder::new().max_rect(b.shrink(18.0)).layout(Layout::top_down(Align::Center)), |ui| {
            let (a, c) = if self.scanning > 0 { ("Looking through folders".into(), String::new()) }
                else if looked { (format!("No {what} in there"), "Try another folder. Subfolders are searched too.".into()) }
                else { (format!("Drop a folder of {what} here"), "Subfolders are searched too. Your originals are never changed.".into()) };
            ui.label(RichText::new(a).font(strong(24.0)));
            ui.add_space(4.0);
            ui.label(RichText::new(c).color(SOFT));
            ui.add_space(14.0);
            if self.scanning == 0 && ui.add(egui::Button::new(RichText::new("Add folder").font(strong(16.0))).min_size(vec2(140.0, 38.0))).clicked() {
                if let Some(v) = rfd::FileDialog::new().set_title("Folders with photos").pick_folders() { self.add(v, &ctx); }
            }
        });
    }

    fn grid(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width() - 14.0;
        let cols = ((width - GAP) / (CELL.x + GAP)).floor().max(1.0) as usize;
        let left = ((width - cols as f32 * (CELL.x + GAP) + GAP) / 2.0).max(0.0);
        let rows = self.photos.len().div_ceil(cols);
        let busy = self.busy();
        ui.spacing_mut().item_spacing = vec2(0.0, GAP);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, CELL.y, rows, |ui, range| {
            for row in range {
                let (line, _) = ui.allocate_exact_size(vec2(width, CELL.y), Sense::hover());
                for c in 0..cols {
                    let i = row * cols + c;
                    if i >= self.photos.len() { break; }
                    let r = Rect::from_min_size(pos2(line.left() + left + c as f32 * (CELL.x + GAP), line.top() + 5.0), CELL - vec2(0.0, 5.0));
                    self.cell(ui, i, r, busy);
                }
            }
        });
        // keep memory flat on very large folders
        let loaded = self.photos.iter().filter(|p| matches!(p.thumb, Thumb::Ready(_))).count();
        if loaded > KEEP_THUMBS {
            let old = self.frame.saturating_sub(30);
            for p in self.photos.iter_mut().filter(|p| p.seen < old && matches!(p.thumb, Thumb::Ready(_))) { p.thumb = Thumb::None; }
        }
    }

    fn cell(&mut self, ui: &mut egui::Ui, i: usize, r: Rect, busy: bool) {
        let resp = ui.interact(r, ui.scope_id().with(("photo", self.sheet, i)), if busy { Sense::hover() } else { Sense::click() });
        let p = &mut self.photos[i];
        p.seen = self.frame;
        if matches!(p.thumb, Thumb::None) {
            p.thumb = Thumb::Asked;
            self.wanted.list.lock().unwrap().push((self.sheet, i, p.item.path.clone()));
            self.wanted.bell.notify_one();
        }
        let name = p.item.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let picked = p.picked;
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, !busy, picked, &name));
        let paint = ui.painter().with_clip_rect(ui.clip_rect());
        let frame = Rect::from_min_size(r.min, vec2(CELL.x, CELL.x / 1.5));
        paint.rect_filled(frame, 0.0, MAT);
        match &p.thumb {
            Thumb::Ready(t) => {
                let s = t.resolution_vec2();
                let k = (frame.width() / s.x).min(frame.height() / s.y);
                let img = Rect::from_center_size(frame.center(), s * k);
                let tint = if picked { Color32::WHITE } else { Color32::from_gray(110) };
                paint.image(t.id(), img, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), tint);
            }
            Thumb::Missing => { paint.text(frame.center(), Align2::CENTER_CENTER, if self.key == "unpack" || self.key == "verify" { "Packed CR3" } else { "No preview" }, font(14.0), SOFT); }
            _ => {}
        }
        if picked { pencil(&paint, frame, i as u32); }
        if resp.hovered() && !busy { paint.rect_stroke(frame, 0.0, Stroke::new(1.0, INK), StrokeKind::Inside); }
        if resp.has_focus() { paint.rect_stroke(r.expand(3.0), 2.0, Stroke::new(2.0, INK), StrokeKind::Outside); }

        // the bar is the photo's original size; the bright part is what is left of it
        let bar = Rect::from_min_size(pos2(r.left(), frame.bottom() + 6.0), vec2(CELL.x, 5.0));
        paint.rect_filled(bar, 0.0, LINE);
        let fill = |f: f32, c| { paint.rect_filled(Rect::from_min_size(bar.min, vec2(CELL.x * f.clamp(0.0, 1.0), 5.0)), 0.0, c); };
        let size = p.size as f64;
        let compress = p.item.path.extension().is_some_and(|e| e.eq_ignore_ascii_case("cr3"));
        let (note, colour) = match &p.state {
            State::Ready => { fill(1.0, SOFT); (bytes(size), SOFT) }
            State::Working => {
                let t = ui.input(|x| x.time) as f32;
                let x = (t * 0.7).fract() * 1.3 - 0.3;
                let a = Rect::from_min_max(pos2(bar.left() + CELL.x * x.max(0.0), bar.top()), pos2(bar.left() + CELL.x * (x + 0.3).min(1.0), bar.bottom()));
                paint.rect_filled(a, 0.0, PENCIL);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
                (if self.key == "verify" { "Checking".into() } else { "Working".into() }, INK)
            }
            State::Done(a) if compress => { fill(*a as f32 / size as f32, PENCIL); (format!("{} to {}", bytes(size), bytes(*a as f64)), INK) }
            State::Done(_) => { fill(1.0, PENCIL); (if self.key == "verify" { "Restores exactly".into() } else { "Unpacked".into() }, INK) }
            State::Present => { fill(1.0, SOFT); ("Already there, skipped".into(), SOFT) }
            State::Failed(_) => { fill(1.0, FAULT); ("Failed".into(), FAULT) }
        };
        let y = bar.bottom() + 7.0;
        let cut = |s: String, f, c| {
            let mut j = egui::text::LayoutJob::simple_singleline(s, f, c);
            j.wrap = egui::text::TextWrapping::truncate_at_width(CELL.x);
            paint.layout_job(j)
        };
        paint.galley(pos2(r.left(), y), cut(name, strong(14.5), if picked { INK } else { SOFT }), INK);
        paint.galley(pos2(r.left(), y + 18.0), cut(note, font(13.5), colour), colour);

        let hover = match &p.state { State::Failed(e) => format!("{}\n{e}", p.item.path.display()), _ => p.item.path.display().to_string() };
        if resp.clicked() {
            let on = !p.picked;
            let from = if ui.input(|x| x.modifiers.shift) { self.last_click.unwrap_or(i) } else { i };
            for q in &mut self.photos[from.min(i)..=from.max(i)] { q.picked = on; }
            self.last_click = Some(i);
        }
        resp.on_hover_text(hover);
    }
}

/// A grease pencil frame: two loose passes, drawn the same way each time for a given photo.
fn pencil(p: &egui::Painter, r: Rect, seed: u32) {
    let mut s = seed.wrapping_mul(2654435761).wrapping_add(12345);
    let mut j = move |a: f32| { s = s.wrapping_mul(1664525).wrapping_add(1013904223); ((s >> 16) as f32 / 65535.0 - 0.5) * 2.0 * a };
    for (grow, w, alpha) in [(1.0, 3.2, 235), (-0.5, 1.8, 150)] {
        let q = r.expand(grow);
        let c = [q.left_top(), q.right_top(), q.right_bottom(), q.left_bottom(), q.left_top()];
        let mut line = vec![];
        for k in 0..4 {
            for n in 0..6 {
                let t = n as f32 / 6.0;
                let b = c[k] + (c[k + 1] - c[k]) * t;
                line.push(b + vec2(j(0.9), j(0.9)));
            }
        }
        line.push(c[4] + vec2(3.0 + j(2.0), -1.5 + j(1.0)));
        p.add(egui::Shape::line(line, Stroke::new(w, PENCIL.gamma_multiply_u8(alpha))));
    }
}

/// A radio button in the same style as the format list
fn dot(ui: &mut egui::Ui, on: bool, text: &str, width: f32, name: &str) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(width, 28.0), Sense::click());
    let enabled = ui.is_enabled();
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, enabled, on, name));
    let p = ui.painter();
    let o = pos2(r.left() + 9.0, r.center().y);
    p.circle_stroke(o, 6.5, Stroke::new(1.5, if on { PENCIL } else if resp.hovered() { INK } else { SOFT }));
    if on { p.circle_filled(o, 3.5, PENCIL); }
    if resp.has_focus() { p.circle_stroke(o, 9.5, Stroke::new(2.0, INK)); }
    p.text(pos2(r.left() + 28.0, r.center().y), Align2::LEFT_CENTER, text, font(15.0), INK);
    resp.clicked()
}

/// One format as a full-width, two-line radio choice
fn option(ui: &mut egui::Ui, c: &Choice, on: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(272.0, 50.0), Sense::click());
    let enabled = ui.is_enabled();
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, enabled, on, c.name));
    let p = ui.painter();
    if on || resp.hovered() { p.rect_filled(r, 3.0, if on { SHEET } else { Color32::from_rgb(0x37, 0x37, 0x37) }); }
    if resp.has_focus() { p.rect_stroke(r, 3.0, Stroke::new(2.0, INK), StrokeKind::Inside); }
    let o = pos2(r.left() + 17.0, r.top() + 17.0);
    p.circle_stroke(o, 6.5, Stroke::new(1.5, if on { PENCIL } else { SOFT }));
    if on { p.circle_filled(o, 3.5, PENCIL); }
    p.text(pos2(r.left() + 34.0, r.top() + 7.0), Align2::LEFT_TOP, c.name, strong(15.5), INK);
    if c.ratio > 0.0 && c.ratio < 1.0 {
        p.text(pos2(r.right() - 9.0, r.top() + 8.0), Align2::RIGHT_TOP, format!("{:.0}% smaller", 100.0 * (1.0 - c.ratio)), font(14.0), if on { PENCIL } else { SOFT });
    }
    p.text(pos2(r.left() + 34.0, r.top() + 27.0), Align2::LEFT_TOP, c.about, font(13.0), SOFT);
    resp.clicked()
}

fn style(ctx: &egui::Context) {
    let mut f = egui::FontDefinitions::default();
    let base = f.families[&FontFamily::Proportional].clone();
    for (name, data) in [("barlow", &include_bytes!("../../assets/Barlow-Medium.ttf")[..]), ("barlow-strong", &include_bytes!("../../assets/Barlow-SemiBold.ttf")[..])] {
        f.font_data.insert(name.into(), Arc::new(egui::FontData::from_static(data)));
        let mut list = base.clone();
        list.insert(0, name.into());
        f.families.insert(if name == "barlow" { FontFamily::Proportional } else { FontFamily::Name("strong".into()) }, list);
    }
    ctx.set_fonts(f);
    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |s| {
        for (t, z) in [(egui::TextStyle::Body, 15.0), (egui::TextStyle::Button, 15.0), (egui::TextStyle::Small, 13.0)] { s.text_styles.insert(t, font(z)); }
        s.spacing.item_spacing = vec2(8.0, 6.0);
        s.spacing.button_padding = vec2(12.0, 6.0);
        let v = &mut s.visuals;
        v.panel_fill = SHEET;
        v.window_fill = SIDE;
        v.override_text_color = Some(INK);
        v.selection.bg_fill = LINE;
        v.selection.stroke = Stroke::new(1.0, INK);
        for (w, c) in [(&mut v.widgets.inactive, Color32::from_rgb(0x4a, 0x4a, 0x4a)), (&mut v.widgets.hovered, LINE), (&mut v.widgets.active, Color32::from_rgb(0x6c, 0x6c, 0x6c))] {
            w.weak_bg_fill = c;
            w.bg_fill = c;
            w.corner_radius = CornerRadius::same(3);
            w.bg_stroke = Stroke::NONE;
            w.expansion = 0.0;
        }
        v.widgets.inactive.bg_fill = Color32::from_rgb(0x78, 0x78, 0x78);
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, SOFT);
    });
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.frame += 1;
        self.receive(&ctx);
        let busy = self.busy();
        if ctx.input(|i| i.viewport().close_requested()) && busy {
            // let the current photo finish so no half-written file is left
            if let Some(r) = &self.run { r.stop.store(true, Ordering::Relaxed); }
            self.closing = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| p.exists()).collect());
        if !dropped.is_empty() && !busy { self.add(dropped, &ctx); }
        if !busy && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::A)) { self.photos.iter_mut().for_each(|p| p.picked = true); }

        let pad = |fill, m| egui::Frame::new().fill(fill).inner_margin(m);
        egui::Panel::left("side").exact_size(300.0).resizable(false).show_separator_line(false).frame(pad(SIDE, egui::Margin::same(14))).show(ui, |ui| self.side(ui));
        egui::Panel::top("top").exact_size(52.0).show_separator_line(false).frame(pad(SHEET, egui::Margin::symmetric(14, 8))).show(ui, |ui| self.top(ui));
        if self.run.is_some() {
            egui::Panel::bottom("bottom").show_separator_line(false).frame(pad(SIDE, egui::Margin::symmetric(14, 4))).show(ui, |ui| self.bottom(ui));
        }
        egui::CentralPanel::default().frame(pad(SHEET, egui::Margin { left: 14, right: 0, top: 2, bottom: 0 })).show(ui, |ui| {
            if self.photos.is_empty() { self.empty(ui) } else { self.grid(ui) }
        });

        if ctx.input(|i| !i.raw.hovered_files.is_empty()) && !busy {
            let r = ctx.content_rect().shrink(5.0);
            pencil(&ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop"))), r, 7);
        }
        if self.show_problems {
            let mut open = true;
            egui::Window::new("What went wrong").open(&mut open).default_size([560.0, 260.0]).anchor(Align2::CENTER_CENTER, Vec2::ZERO).collapsible(false).show(&ctx, |ui| {
                ui.label(RichText::new("These files were skipped and nothing was written for them. The originals are untouched.").color(SOFT));
                ui.add_space(6.0);
                egui::ScrollArea::vertical().show(ui, |ui| for p in &self.problems { ui.label(p); });
                ui.add_space(6.0);
                if ui.button("Copy list").clicked() { ui.ctx().copy_text(self.problems.join("\n")); }
            });
            self.show_problems = open;
        }
    }

    fn save(&mut self, s: &mut dyn eframe::Storage) {
        s.set_string("format", self.key.clone());
        s.set_string("folder", self.out.as_ref().map_or(String::new(), |p| p.display().to_string()));
        s.set_string("beside", if self.beside { "yes" } else { "no" }.into());
        s.set_string("gentle", if self.gentle { "yes" } else { "no" }.into());
    }
}

/// A frame with a pencil mark, drawn in code
fn icon() -> egui::IconData {
    let n = 128i32;
    let mut rgba = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            let edge = (x - 8).min(n - 9 - x).min(y - 26).min(n - 27 - y);
            let c = if edge < 0 { continue } else if edge < 9 { PENCIL } else if y > 60 + ((x - 50).abs() * 3 / 4).min(28) - 6 { Color32::from_gray(0x9a) } else { MAT };
            rgba[((y * n + x) * 4) as usize..][..4].copy_from_slice(&c.to_array());
        }
    }
    egui::IconData { rgba, width: n as u32, height: n as u32 }
}

fn main() -> eframe::Result {
    let start: Vec<PathBuf> = std::env::args_os().skip(1).filter(|a| !a.to_string_lossy().starts_with('-')).map(PathBuf::from).collect();
    std::panic::set_hook(Box::new(|_| {})); // damaged files are reported in the window
    let view = egui::ViewportBuilder::default().with_title("cr3pack").with_app_id("cr3pack").with_inner_size([1220.0, 780.0]).with_min_inner_size([760.0, 560.0]).with_icon(Arc::new(icon())).with_drag_and_drop(true);
    eframe::run_native("cr3pack", eframe::NativeOptions { viewport: view, ..Default::default() }, Box::new(|cc| Ok(Box::new(App::new(cc, start)))))
}
