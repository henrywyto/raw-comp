//! cr3pack-app: converts many photos at once.
//! It runs the same engine as the command line tool and never changes source files.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod look;
use look::{palette, panel, Glass, Look, Palette};

use cr3pack::{container::{regions, Kind}, job::{self, Item, Mode}};
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, CornerRadius, FontFamily, FontId, Layout, Pos2, Rect, RichText, Sense, Stroke, StrokeKind};
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{atomic::{AtomicBool, Ordering}, mpsc::{channel, Receiver, Sender}, Arc, Condvar, Mutex};
use std::time::Instant;

const MARGIN: f32 = 24.0;
const GAP: f32 = 16.0;
const INSET: f32 = 8.0;
const CARD: f32 = 18.0;
const BAR: f32 = 100.0;
const KEEP_THUMBS: usize = 500;

struct Choice {
    mode: Mode,
    key: &'static str,
    name: &'static str,
    /// follows the typical saving, if there is one
    about: &'static str,
    /// typical size of the result against the source, from the R10 test photos
    ratio: f64,
}
const COMPRESS: [Choice; 4] = [
    Choice { mode: Mode::COMPACT, key: "compact", name: "Compact", about: "A DNG that opens directly, with about 1% more noise.", ratio: 0.37 },
    Choice { mode: Mode::SMALLER, key: "smaller", name: "Smaller", about: "A DNG that opens directly, with about 4% more noise.", ratio: 0.27 },
    Choice { mode: Mode::EXACT, key: "exact", name: "Exact", about: "A DNG that opens directly, with every pixel value unchanged.", ratio: 0.80 },
    Choice { mode: Mode::Pack, key: "pack", name: "Archive", about: "Restore it to get the identical CR3 back.", ratio: 0.83 },
];
const RESTORE: [Choice; 2] = [
    Choice { mode: Mode::Unpack, key: "unpack", name: "Unpack", about: "Rebuilds the original CR3 files.", ratio: 1.2 },
    Choice { mode: Mode::Verify, key: "verify", name: "Check", about: "Tests that each archive restores exactly. Writes nothing.", ratio: 0.0 },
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
    look: Look,
    glass: Option<Glass>,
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
        fonts(&cc.egui_ctx);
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
        let look = get("look").and_then(|s| Look::named(&s)).unwrap_or(if cc.egui_ctx.system_theme() == Some(egui::Theme::Dark) { Look::Dark } else { Look::Light });
        let mut a = App {
            photos: vec![], roots: vec![], known: HashSet::new(),
            key: choice(&get("format").unwrap_or_default()).key.into(),
            out: get("folder").filter(|s| !s.is_empty()).map(PathBuf::from),
            beside: get("beside").as_deref() == Some("yes"),
            gentle: get("gentle").as_deref() == Some("yes"),
            scanning: 0, problems: vec![], show_problems: false, run: None, closing: false, look, glass: None,
            last_click: None, sheet: 0, frame: 0, tx, rx, wanted,
        };
        a.wear(look, &cc.egui_ctx);
        a.add(start, &cc.egui_ctx);
        a
    }

    fn wear(&mut self, look: Look, ctx: &egui::Context) {
        self.look = look;
        if look == Look::Glass { self.glass.get_or_insert_with(|| Glass::new(ctx)); } else { self.glass = None; }
        style(ctx, look);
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

    fn add_folders(&mut self, ctx: &egui::Context) {
        if let Some(v) = rfd::FileDialog::new().set_title("Folders with photos").pick_folders() { self.add(v, ctx); }
    }

    fn pick_all(&mut self, on: bool) { self.photos.iter_mut().for_each(|p| p.picked = on); }

    // ---------- header ----------

    fn header(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let ctx = ui.ctx().clone();
        let busy = self.busy();
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            for (label, key, on) in [("Compress", "compact", !self.restoring()), ("Restore", "unpack", self.restoring())] {
                let g = ui.painter().layout_no_wrap(label.into(), strong(26.0), Color32::PLACEHOLDER);
                let (r, resp) = ui.allocate_exact_size(g.size(), if busy { Sense::hover() } else { Sense::click() });
                resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, !busy, on, label));
                let c = if on || resp.hovered() && !busy { pal.ink } else { pal.soft.gamma_multiply(if busy { 0.4 } else { 0.7 }) };
                ui.painter().galley_with_override_text_color(r.min, g, c);
                if resp.has_focus() { ui.painter().rect_stroke(r.expand(5.0), 8.0, Stroke::new(2.0, pal.accent), StrokeKind::Outside); }
                if resp.clicked() && !on { self.choose(key, &ctx); }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add_enabled_ui(!busy, |ui| self.menu(ui, pal));
                if self.photos.is_empty() { return; }
                let n = self.photos.iter().filter(|p| p.picked).count();
                let all = self.photos.len();
                ui.add_enabled_ui(!busy, |ui| {
                    if ui.add(quiet("Add folder")).clicked() { self.add_folders(&ctx); }
                    if ui.add(quiet(if n == all { "Select none" } else { "Select all" })).clicked() { self.pick_all(n < all); }
                });
                ui.add_space(8.0);
                if self.scanning > 0 { ui.spinner(); }
                let what = if self.restoring() { "archive" } else { "photo" };
                let text = if n == all { count(all, what) } else { format!("{n} of {}", count(all, what)) };
                ui.label(RichText::new(text).color(pal.soft));
            });
        });
    }

    fn menu(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let ctx = ui.ctx().clone();
        let b = egui::Button::new("").min_size(vec2(40.0, 40.0)).corner_radius(20);
        let (r, _) = egui::containers::menu::MenuButton::from_button(b).ui(ui, |ui| {
            ui.set_min_width(210.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            if entry(ui, pal, "Add files", None).clicked() {
                let e = self.mode().input_ext();
                if let Some(v) = rfd::FileDialog::new().add_filter(e.to_uppercase(), &[e, &e.to_uppercase()]).pick_files() { self.add(v, &ctx); }
            }
            if !self.photos.is_empty() {
                if entry(ui, pal, "Clear", None).on_hover_text("Empties this window. Your files stay where they are.").clicked() { self.clear(); }
                if entry(ui, pal, "Copy as a command", None).on_hover_text(self.command()).clicked() { ctx.copy_text(self.command()); }
            }
            ui.add_space(8.0);
            for (l, _, name) in Look::ALL {
                if entry(ui, pal, name, Some(self.look == l)).clicked() { self.wear(l, &ctx); }
            }
            ui.add_space(8.0);
            if entry(ui, pal, "Use half the processor", Some(self.gentle)).on_hover_text("Slower, but leaves room for other work").clicked() { self.gentle = !self.gentle; }
        });
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "More"));
        for k in -1..=1 { ui.painter().circle_filled(r.rect.center() + vec2(k as f32 * 6.0, 0.0), 1.8, pal.ink); }
    }

    // ---------- floating bar ----------

    fn bar(&mut self, ui: &mut egui::Ui, pal: &Palette, win: Rect) {
        let w = (win.width() - 2.0 * MARGIN).min(960.0);
        let r = Rect::from_min_size(pos2(win.center().x - w / 2.0, win.bottom() - MARGIN - BAR + 6.0), vec2(w, BAR));
        ui.interact(r, ui.scope_id().with("bar"), Sense::click_and_drag()); // clicks do not reach the photos below
        panel(ui.painter(), self.glass.as_ref(), pal, win, r, 26.0, true);
        let top = Rect::from_min_size(r.min + vec2(10.0, 10.0), vec2(w - 20.0, 48.0));
        let low = Rect::from_min_max(pos2(r.left() + 24.0, top.bottom() + 6.0), pos2(r.right() - 24.0, r.bottom() - 10.0));
        if self.run.is_some() { self.progress(ui, pal, top, low) } else { self.setup(ui, pal, top, low) }
    }

    fn setup(&mut self, ui: &mut egui::Ui, pal: &Palette, top: Rect, low: Rect) {
        let ctx = ui.ctx().clone();
        let (n, size) = self.photos.iter().filter(|p| p.picked).fold((0, 0u64), |a, p| (a.0 + 1, a.1 + p.size));
        let row = |ui: &mut egui::Ui, r: Rect, l: Layout, f: &mut dyn FnMut(&mut egui::Ui)| { ui.scope_builder(egui::UiBuilder::new().max_rect(r).layout(l), |ui| f(ui)); };
        row(ui, top, Layout::left_to_right(Align::Center), &mut |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let list: &[Choice] = if self.restoring() { &RESTORE } else { &COMPRESS };
            for c in list { if chip(ui, pal, c, self.key == c.key) { self.choose(c.key, &ctx); } }
        });
        row(ui, top, Layout::right_to_left(Align::Center), &mut |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let what = if self.restoring() { "archive" } else { "photo" };
            let verb = match self.mode() { Mode::Verify => "Check", Mode::Unpack => "Unpack", Mode::Pack => "Pack", _ => "Convert" };
            let label = if n == 0 { format!("Select {what}s") } else { format!("{verb} {}", count(n, what)) };
            let ink = if n > 0 { pal.on } else { pal.soft };
            let b = egui::Button::new(RichText::new(label).font(strong(17.0)).color(ink)).fill(if n > 0 { pal.accent } else { pal.field }).corner_radius(18).min_size(vec2(180.0, 48.0));
            if ui.add_enabled(n > 0, b).clicked() {
                if !self.beside && self.out.is_none() && self.mode() != Mode::Verify { self.pick_out(); }
                if self.beside || self.out.is_some() || self.mode() == Mode::Verify { self.start(&ctx); }
            }
            if self.mode() != Mode::Verify {
                let place = match &self.out {
                    _ if self.beside => "Next to originals".into(),
                    Some(p) => p.file_name().map_or(p.display().to_string(), |n| format!("To {}", n.to_string_lossy())),
                    None => "Save to".into(),
                };
                let mut short: String = place.chars().take(20).collect();
                if short.len() < place.len() { short.push('…'); }
                let b = egui::Button::new(RichText::new(short).font(font(15.0))).corner_radius(16).min_size(vec2(96.0, 48.0));
                let (r, _) = egui::containers::menu::MenuButton::from_button(b).ui(ui, |ui| {
                    ui.set_min_width(210.0);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if let Some(p) = self.out.clone() {
                        let name = p.file_name().map_or(p.display().to_string(), |n| n.to_string_lossy().into_owned());
                        if entry(ui, pal, &name, Some(!self.beside)).on_hover_text(p.display().to_string()).clicked() { self.beside = false; }
                    }
                    if entry(ui, pal, "Next to originals", Some(self.beside)).clicked() { self.beside = true; }
                    if entry(ui, pal, "Choose a folder", None).clicked() { self.pick_out(); }
                });
                if let (Some(p), false) = (&self.out, self.beside) { r.on_hover_text(p.display().to_string()); }
            }
        });
        let c = choice(&self.key);
        let mut about = c.about.to_string();
        let p = ui.painter();
        if c.ratio > 0.0 && c.ratio < 1.0 {
            about = format!("{:.0}% smaller. {about}", 100.0 * (1.0 - c.ratio));
            if n > 0 { p.text(low.right_center(), Align2::RIGHT_CENTER, format!("{} to about {}", bytes(size as f64), bytes(size as f64 * c.ratio)), font(14.0), pal.soft); }
        }
        p.text(low.left_center(), Align2::LEFT_CENTER, about, font(14.0), pal.soft);
    }

    fn progress(&mut self, ui: &mut egui::Ui, pal: &Palette, top: Rect, low: Rect) {
        let Some(r) = &self.run else { return };
        let finished = r.done + r.present + r.failed;
        let part = if r.ended.is_some() && finished == r.total { 1.0 } else { r.bytes_done as f32 / r.bytes_total.max(1) as f32 };
        let text = match r.ended {
            None => format!("{finished} of {}", r.total),
            Some(_) => {
                let verb = match r.mode { Mode::Verify => "Checked", Mode::Unpack => "Unpacked", Mode::Pack => "Packed", _ => "Converted" };
                format!("{verb} {}", count(r.done, if r.mode.input_ext() == "cr3" { "photo" } else { "archive" }))
            }
        };
        let mut notes = vec![];
        if matches!(r.mode, Mode::Pack | Mode::Dng(_)) && r.before > 0.0 {
            notes.push(format!("{} became {}, {:.0}% saved", bytes(r.before), bytes(r.after), 100.0 * (1.0 - r.after / r.before)));
        }
        if r.ended.is_some() {
            if r.present > 0 { notes.push(format!("{} already there", r.present)); }
            if r.total > finished { notes.push(format!("{} not started", r.total - finished)); }
        }
        let (mut dismiss, mut why) = (false, false);
        ui.scope_builder(egui::UiBuilder::new().max_rect(top.with_min_x(low.left())).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            ui.label(RichText::new(text).font(strong(20.0)));
            ui.label(RichText::new(notes.join(", ")).color(pal.soft));
        });
        ui.scope_builder(egui::UiBuilder::new().max_rect(top).layout(Layout::right_to_left(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if r.ended.is_none() {
                let asked = r.stop.load(Ordering::Relaxed);
                if ui.add_enabled(!asked, tall(if asked { "Finishing this one" } else { "Stop after this one" })).clicked() { r.stop.store(true, Ordering::Relaxed); }
                if part > 0.0 { ui.label(RichText::new(time_left(r.began.elapsed().as_secs_f32() * (1.0 - part) / part)).color(pal.soft)); }
            } else {
                let b = egui::Button::new(RichText::new("Done").font(strong(17.0)).color(pal.on)).fill(pal.accent).corner_radius(18).min_size(vec2(110.0, 48.0));
                dismiss = ui.add(b).clicked();
                if let (Some(o), true) = (&r.out, r.done + r.present > 0 && r.mode != Mode::Verify) {
                    if ui.add(tall("Open folder")).clicked() { let _ = open::that_detached(o); }
                }
            }
            if r.failed > 0 {
                let b = egui::Button::new(RichText::new(format!("{} failed", r.failed)).font(font(15.0)).color(pal.bad)).corner_radius(16).min_size(vec2(0.0, 48.0));
                why = ui.add(b).on_hover_text("Show why").clicked();
            }
        });
        let track = Rect::from_center_size(low.center(), vec2(low.width(), 6.0));
        ui.painter().rect_filled(track, 3.0, pal.line);
        if part > 0.0 { ui.painter().rect_filled(track.with_max_x(track.left() + track.width() * part.max(6.0 / track.width())), 3.0, pal.accent); }
        if why { self.show_problems = true; }
        if dismiss { self.run = None; }
    }

    // ---------- photos ----------

    fn empty(&mut self, ui: &mut egui::Ui, pal: &Palette, area: Rect) {
        let ctx = ui.ctx().clone();
        let what = if self.restoring() { "archives" } else { "photos" };
        let looked = !self.roots.is_empty();
        let (a, b) = if self.scanning > 0 { ("Looking through folders".into(), "") }
            else if looked { (format!("No {what} in there"), "Try another folder. Subfolders are searched too.") }
            else { (format!("Drop {what} here"), "Files or whole folders. Your originals are never changed.") };
        let r = Rect::from_center_size(area.center() - vec2(0.0, 30.0), vec2(520.0, 170.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(r).layout(Layout::top_down(Align::Center)), |ui| {
            ui.label(RichText::new(a).font(strong(40.0)));
            ui.label(RichText::new(b).font(font(16.0)).color(pal.soft));
            ui.add_space(22.0);
            let b = egui::Button::new(RichText::new("Add folder").font(strong(17.0)).color(pal.on)).fill(pal.accent).corner_radius(18).min_size(vec2(160.0, 48.0));
            if self.scanning == 0 && ui.add(b).clicked() { self.add_folders(&ctx); }
        });
    }

    fn grid(&mut self, ui: &mut egui::Ui, pal: &Palette, win: Rect) {
        let busy = self.busy();
        let width = ui.available_width() - 2.0 * MARGIN;
        let cols = ((width + GAP) / (226.0 + GAP)).floor().max(1.0);
        let w = (width + GAP) / cols - GAP;
        let cell = vec2(w, INSET + (w - 2.0 * INSET) / 1.5 + 36.0);
        let cols = cols as usize;
        let rows = self.photos.len().div_ceil(cols);
        let step = cell.y + GAP;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show_viewport(ui, |ui, view| {
            ui.set_height(rows as f32 * step + BAR + MARGIN);
            let o = ui.max_rect().min + vec2(MARGIN, 4.0);
            let first = ((view.top() / step).floor().max(0.0) as usize).min(rows);
            let last = ((view.bottom() / step).ceil().max(0.0) as usize).min(rows);
            for i in first * cols..(last * cols).min(self.photos.len()) {
                let at = o + vec2((i % cols) as f32 * (w + GAP), (i / cols) as f32 * step);
                self.cell(ui, pal, win, i, Rect::from_min_size(at, cell), busy);
            }
        });
        // keep memory flat on very large folders
        let loaded = self.photos.iter().filter(|p| matches!(p.thumb, Thumb::Ready(_))).count();
        if loaded > KEEP_THUMBS {
            let old = self.frame.saturating_sub(30);
            for p in self.photos.iter_mut().filter(|p| p.seen < old && matches!(p.thumb, Thumb::Ready(_))) { p.thumb = Thumb::None; }
        }
    }

    fn cell(&mut self, ui: &mut egui::Ui, pal: &Palette, win: Rect, i: usize, r: Rect, busy: bool) {
        let resp = ui.interact(r, ui.scope_id().with(("photo", self.sheet, i)), if busy { Sense::hover() } else { Sense::click() });
        let p = &mut self.photos[i];
        p.seen = self.frame;
        if matches!(p.thumb, Thumb::None) {
            p.thumb = Thumb::Asked;
            self.wanted.list.lock().unwrap().push((self.sheet, i, p.item.path.clone()));
            self.wanted.bell.notify_one();
        }
        let file = p.item.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let picked = p.picked;
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, !busy, picked, &file));
        let paint = ui.painter();
        panel(paint, self.glass.as_ref(), pal, win, r, CARD, false);
        let live = resp.hovered() && !busy;
        if live || resp.has_focus() { paint.rect_stroke(r, CARD, Stroke::new(2.0, pal.accent), StrokeKind::Inside); }

        let frame = Rect::from_min_size(r.min + vec2(INSET, INSET), vec2(r.width() - 2.0 * INSET, (r.width() - 2.0 * INSET) / 1.5));
        let fade = if picked { 1.0 } else { 0.3 };
        match &p.thumb {
            Thumb::Ready(t) => {
                let s = t.resolution_vec2();
                let img = Rect::from_center_size(frame.center(), s * (frame.width() / s.x).min(frame.height() / s.y));
                let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
                paint.add(egui::epaint::RectShape::filled(img, 11.0, Color32::WHITE.gamma_multiply(fade)).with_texture(t.id(), whole));
            }
            Thumb::Missing => {
                paint.rect_filled(frame, 11.0, pal.field);
                paint.text(frame.center(), Align2::CENTER_CENTER, if self.key == "unpack" || self.key == "verify" { "CR3 archive" } else { "No preview" }, font(14.0), pal.soft);
            }
            _ => { paint.rect_filled(frame, 11.0, pal.field); }
        }
        if !picked || live {
            // the mark appears only where a choice is being made
            let o = frame.right_top() + vec2(-18.0, 18.0);
            paint.circle(o, 11.0, if picked { pal.accent } else { pal.surface }, Stroke::new(1.5, if picked { pal.accent } else { pal.soft }));
            if picked { tick(paint, o, pal.on); }
        }

        let size = p.size as f64;
        let compress = p.item.path.extension().is_some_and(|e| e.eq_ignore_ascii_case("cr3"));
        let (note, colour) = match &p.state {
            State::Ready => (bytes(size), pal.soft),
            State::Working => {
                let x = (ui.input(|x| x.time) as f32 * 0.7).fract() * 1.3 - 0.3;
                let y = frame.bottom() + 5.0;
                let at = |x: f32| pos2(frame.left() + frame.width() * x.clamp(0.0, 1.0), y);
                paint.line_segment([at(x), at(x + 0.3)], Stroke::new(3.0, pal.accent));
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
                (if self.key == "verify" { "Checking".into() } else { "Working".into() }, pal.ink)
            }
            State::Done(a) if compress => (format!("{} to {}", bytes(size), bytes(*a as f64)), pal.accent),
            State::Done(_) => (if self.key == "verify" { "Restores exactly".into() } else { "Unpacked".into() }, pal.accent),
            State::Present => ("Already there".into(), pal.soft),
            State::Failed(_) => ("Failed".into(), pal.bad),
        };
        let y = (frame.bottom() + r.bottom()) / 2.0 + 1.0;
        let note = paint.layout_no_wrap(note, font(13.5), colour);
        let room = frame.width() - note.size().x - 14.0;
        let stem = p.item.path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let ink = if picked { pal.ink } else { pal.soft };
        let mut j = egui::text::LayoutJob::simple_singleline(stem, strong(14.5), ink);
        j.wrap = egui::text::TextWrapping::truncate_at_width(room);
        let name = paint.layout_job(j);
        paint.galley(pos2(frame.left() + 3.0, y - name.size().y / 2.0), name, ink);
        paint.galley(pos2(frame.right() - 3.0 - note.size().x, y - note.size().y / 2.0), note, colour);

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

fn quiet(text: &str) -> egui::Button<'_> { egui::Button::new(RichText::new(text).font(font(15.0))).corner_radius(16).min_size(vec2(0.0, 40.0)) }
fn tall(text: &str) -> egui::Button<'_> { egui::Button::new(RichText::new(text).font(font(15.0))).corner_radius(16).min_size(vec2(0.0, 48.0)) }

fn tick(p: &egui::Painter, o: Pos2, c: Color32) { p.line(vec![o + vec2(-4.5, 0.5), o + vec2(-1.2, 3.8), o + vec2(5.0, -3.5)], Stroke::new(2.0, c)); }

/// One line of a menu, with a tick if it is a choice that is on
fn entry(ui: &mut egui::Ui, pal: &Palette, text: &str, on: Option<bool>) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(210.0, 36.0), Sense::click());
    resp.widget_info(|| match on {
        Some(v) => egui::WidgetInfo::selected(egui::Role::CheckBox, true, v, text),
        None => egui::WidgetInfo::labeled(egui::Role::Button, true, text),
    });
    if resp.hovered() || resp.has_focus() { ui.painter().rect_filled(r, 11.0, pal.field); }
    let mut j = egui::text::LayoutJob::simple_singleline(text.into(), font(15.0), pal.ink);
    j.wrap = egui::text::TextWrapping::truncate_at_width(164.0);
    let g = ui.painter().layout_job(j);
    ui.painter().galley(pos2(r.left() + 12.0, r.center().y - g.size().y / 2.0), g, pal.ink);
    if on == Some(true) { tick(ui.painter(), pos2(r.right() - 18.0, r.center().y), pal.accent); }
    resp
}

/// One format. Only the chosen one has a background.
fn chip(ui: &mut egui::Ui, pal: &Palette, c: &Choice, on: bool) -> bool {
    let g = ui.painter().layout_no_wrap(c.name.into(), if on { strong(15.5) } else { font(15.5) }, if on { pal.ink } else { pal.soft });
    let (r, resp) = ui.allocate_exact_size(vec2(84.0, 48.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, c.name));
    let p = ui.painter();
    if on { p.rect_filled(r, 16.0, pal.field); }
    if resp.hovered() && !on || resp.has_focus() { p.rect_stroke(r, 16.0, Stroke::new(1.5, pal.accent), StrokeKind::Inside); }
    p.galley(r.center() - g.size() / 2.0, g, pal.ink);
    resp.clicked()
}

fn fonts(ctx: &egui::Context) {
    let mut f = egui::FontDefinitions::default();
    let base = f.families[&FontFamily::Proportional].clone();
    for (name, data) in [("barlow", &include_bytes!("../../assets/Barlow-Medium.ttf")[..]), ("barlow-strong", &include_bytes!("../../assets/Barlow-SemiBold.ttf")[..])] {
        f.font_data.insert(name.into(), Arc::new(egui::FontData::from_static(data)));
        let mut list = base.clone();
        list.insert(0, name.into());
        f.families.insert(if name == "barlow" { FontFamily::Proportional } else { FontFamily::Name("strong".into()) }, list);
    }
    ctx.set_fonts(f);
}

fn style(ctx: &egui::Context, look: Look) {
    let pal = palette(look);
    let theme = if look == Look::Light { egui::Theme::Light } else { egui::Theme::Dark };
    ctx.set_theme(theme);
    ctx.style_mut_of(theme, |s| {
        for (t, z) in [(egui::TextStyle::Body, 15.0), (egui::TextStyle::Button, 15.0), (egui::TextStyle::Small, 13.0)] { s.text_styles.insert(t, font(z)); }
        s.spacing.item_spacing = vec2(8.0, 6.0);
        s.spacing.button_padding = vec2(14.0, 7.0);
        s.spacing.menu_margin = egui::Margin::same(10);
        let v = &mut s.visuals;
        v.panel_fill = pal.bg;
        v.window_fill = pal.surface;
        v.window_stroke = Stroke::new(1.0, pal.line);
        v.window_corner_radius = CornerRadius::same(26);
        v.menu_corner_radius = CornerRadius::same(18);
        v.window_shadow = egui::epaint::Shadow { offset: [0, 12], blur: 40, spread: 0, color: Color32::from_black_alpha(70) };
        v.popup_shadow = egui::epaint::Shadow { offset: [0, 6], blur: 24, spread: 0, color: Color32::from_black_alpha(45) };
        v.override_text_color = Some(pal.ink);
        v.selection.bg_fill = pal.accent;
        v.selection.stroke = Stroke::new(1.5, pal.accent);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, pal.line);
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
            w.weak_bg_fill = pal.field;
            w.bg_fill = pal.field;
            w.corner_radius = CornerRadius::same(12);
            w.bg_stroke = Stroke::NONE;
            w.fg_stroke = Stroke::new(2.0, pal.accent);
            w.expansion = 0.0;
        }
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, Color32::TRANSPARENT);
        v.widgets.hovered.bg_stroke = Stroke::new(1.5, pal.accent);
        v.widgets.active.bg_stroke = Stroke::new(1.5, pal.accent);
        if look == Look::Light { v.widgets.inactive.bg_fill = Color32::from_rgb(0xd5, 0xd9, 0xd7); }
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

        let pal = palette(self.look);
        egui::CentralPanel::default().frame(egui::Frame::new().fill(pal.bg)).show(ui, |ui| {
            let win = ui.max_rect();
            if let Some(g) = &self.glass { g.paint_wall(ui.painter(), win); }
            let head = Rect::from_min_size(win.min, vec2(win.width(), 76.0));
            let body = win.with_min_y(head.bottom());
            ui.scope_builder(egui::UiBuilder::new().max_rect(head.shrink2(vec2(MARGIN, 14.0))), |ui| self.header(ui, &pal));
            if self.photos.is_empty() {
                self.empty(ui, &pal, body);
            } else {
                ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| self.grid(ui, &pal, win));
                self.bar(ui, &pal, win);
            }
            if ctx.input(|i| !i.raw.hovered_files.is_empty()) && !busy {
                ui.painter().rect_stroke(win.shrink(8.0), 26.0, Stroke::new(3.0, pal.accent), StrokeKind::Inside);
            }
        });

        if self.show_problems {
            let frame = egui::Frame::new().fill(pal.surface).stroke(Stroke::new(1.0, pal.line)).corner_radius(26).inner_margin(24.0);
            let m = egui::Modal::new(egui::Id::unique("problems")).frame(frame).show(&ctx, |ui| {
                ui.set_width(480.0);
                ui.label(RichText::new("What went wrong").font(strong(22.0)));
                ui.label(RichText::new("Nothing was written for these files. Your originals are untouched.").color(pal.soft));
                ui.add_space(12.0);
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| for p in &self.problems {
                    ui.label(p);
                    ui.add_space(4.0);
                });
                ui.add_space(12.0);
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    let b = egui::Button::new(RichText::new("Close").font(strong(15.0)).color(pal.on)).fill(pal.accent).corner_radius(16).min_size(vec2(90.0, 40.0));
                    let close = ui.add(b).clicked();
                    if ui.add(quiet("Copy list")).clicked() { ui.ctx().copy_text(self.problems.join("\n")); }
                    close
                }).inner
            });
            if m.inner || m.should_close() { self.show_problems = false; }
        }
    }

    fn save(&mut self, s: &mut dyn eframe::Storage) {
        s.set_string("format", self.key.clone());
        s.set_string("folder", self.out.as_ref().map_or(String::new(), |p| p.display().to_string()));
        s.set_string("beside", if self.beside { "yes" } else { "no" }.into());
        s.set_string("look", self.look.key().into());
        s.set_string("gentle", if self.gentle { "yes" } else { "no" }.into());
    }
}

/// A pale tile with a tall bar and a short one: before and after
fn icon() -> egui::IconData {
    let n = 128i32;
    let mut rgba = vec![0u8; (n * n * 4) as usize];
    let inside = |x: i32, y: i32, l: i32, t: i32, r: i32, b: i32, q: i32| {
        let (dx, dy) = ((l + q - x).max(x - (r - q)).max(0), (t + q - y).max(y - (b - q)).max(0));
        dx * dx + dy * dy <= q * q
    };
    for y in 0..n {
        for x in 0..n {
            let c = if !inside(x, y, 4, 4, 123, 123, 28) { continue }
                else if inside(x, y, 34, 28, 56, 99, 11) { Color32::from_rgb(0xc3, 0xcb, 0xc7) }
                else if inside(x, y, 71, 73, 93, 99, 11) { Color32::from_rgb(0x0b, 0x6b, 0x50) }
                else { Color32::WHITE };
            rgba[((y * n + x) * 4) as usize..][..4].copy_from_slice(&c.to_array());
        }
    }
    egui::IconData { rgba, width: n as u32, height: n as u32 }
}

fn main() -> eframe::Result {
    let start: Vec<PathBuf> = std::env::args_os().skip(1).filter(|a| !a.to_string_lossy().starts_with('-')).map(PathBuf::from).collect();
    std::panic::set_hook(Box::new(|_| {})); // damaged files are reported in the window
    let view = egui::ViewportBuilder::default().with_title("cr3pack").with_app_id("cr3pack").with_inner_size([1220.0, 780.0]).with_min_inner_size([860.0, 560.0]).with_icon(Arc::new(icon())).with_drag_and_drop(true);
    eframe::run_native("cr3pack", eframe::NativeOptions { viewport: view, ..Default::default() }, Box::new(|cc| Ok(Box::new(App::new(cc, start)))))
}
