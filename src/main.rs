//! NuvemTG - stores files in your Telegram account to free up space on your PC.
//!
//! Files are split into parts, sent to "Saved Messages" and joined again
//! when you download them. The login is saved only on this computer.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backend;
mod lang;
mod session;

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

use backend::{Cmd, Entry, Ev, Shared};
use lang::{pt, set_pt, t};
use eframe::egui::{
    self, vec2, Align, Align2, Button, Color32, ComboBox, CornerRadius, FontId, Frame, Key, Layout, Margin, RichText,
    ScrollArea, Sense, Stroke, TextEdit, Ui,
};
use serde_json::{json, Value};
use tokio::sync::mpsc::UnboundedSender;

// ----------------------------------------------------------------------------
// DISTRIBUTION SETTINGS
// Get both values at https://my.telegram.org > "API development tools"
// and fill them in here before building. If left empty, the app reads them
// from api.txt or asks for them the first time it opens.
// ----------------------------------------------------------------------------
const API_ID: i32 = 0;
const API_HASH: &str = "";

const APP_NAME: &str = "NuvemTG";
pub const MARK: &str = "#nuvemtg";
/// Telegram limit per file: 2000 MB.
pub const PART_SIZE: u64 = 1900 * 1024 * 1024;

const BG: Color32 = Color32::from_rgb(0x11, 0x0E, 0x15);
const CARD: Color32 = Color32::from_rgb(0x1B, 0x16, 0x22);
const CARD_2: Color32 = Color32::from_rgb(0x26, 0x1F, 0x2F);
const LINE: Color32 = Color32::from_rgb(0x37, 0x2D, 0x41);
const ACCENT: Color32 = Color32::from_rgb(0xE8, 0x7B, 0x3C);
const TEXT: Color32 = Color32::from_rgb(0xE8, 0xEC, 0xF4);
const MUTED: Color32 = Color32::from_rgb(0x9C, 0x92, 0xA8);
const DANGER: Color32 = Color32::from_rgb(0xE5, 0x56, 0x6B);
const BLUE: Color32 = Color32::from_rgb(0x4F, 0x8C, 0xFF);
const OK: Color32 = Color32::from_rgb(0x3D, 0xD6, 0x8C);
const PURPLE: Color32 = Color32::from_rgb(0xB5, 0x7B, 0xFF);
const ORANGE: Color32 = Color32::from_rgb(0xF5, 0xB8, 0x3D);
const CORAL: Color32 = Color32::from_rgb(0x2E, 0xC4, 0xB6);

const CATEGORIES: [(&str, Color32, &[&str]); 6] = [
    ("Videos", BLUE, &["mp4", "mkv", "avi", "mov", "webm", "wmv", "flv", "m4v"]),
    ("Images", OK, &["jpg", "jpeg", "png", "gif", "webp", "bmp", "heic", "psd"]),
    ("Audio", ORANGE, &["mp3", "wav", "flac", "ogg", "m4a", "aac"]),
    ("Documents", PURPLE, &["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "csv"]),
    ("Archives", CORAL, &["zip", "rar", "7z", "iso", "tar", "gz"]),
    ("Other", MUTED, &[]),
];
const SORTS: [&str; 3] = ["Newest first", "Largest first", "Name (A-Z)"];
const ALL_TYPES: &str = "All types";

pub fn data_dir() -> PathBuf {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).unwrap_or_else(|| ".".into());
    PathBuf::from(home).join(".nuvemtg")
}

/// Reads api.txt next to the program (line 1: API ID, line 2: API HASH).
fn api_file() -> Option<(i32, String)> {
    let path = std::env::current_exe().ok()?.parent()?.join("api.txt");
    let text = std::fs::read_to_string(path).ok()?;
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let id = lines.next()?.parse::<i32>().ok().filter(|id| *id > 0)?;
    let hash = lines.next()?.to_string();
    (hash.len() >= 20).then_some((id, hash))
}

fn load_config() -> Value {
    std::fs::read_to_string(data_dir().join("config.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .filter(|v: &Value| v.is_object())
        .unwrap_or_else(|| json!({}))
}

fn save_config(v: &Value) {
    let _ = std::fs::create_dir_all(data_dir());
    let _ = std::fs::write(data_dir().join("config.json"), v.to_string());
}

fn fmt_size(n: u64) -> String {
    let mut n = n as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if n < 1024.0 {
            return if unit == "B" { format!("{n:.0} B") } else { format!("{n:.1} {unit}") };
        }
        n /= 1024.0;
    }
    format!("{n:.1} TB")
}

fn fmt_date(secs: i64) -> String {
    jiff::Timestamp::from_second(secs)
        .map(|t| t.to_zoned(jiff::tz::TimeZone::system()).strftime(if pt() { "%d/%m/%Y %H:%M" } else { "%Y-%m-%d %H:%M" }).to_string())
        .unwrap_or_default()
}

fn category(name: &str) -> (&'static str, Color32, String) {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
    for (label, color, exts) in CATEGORIES {
        if exts.contains(&ext.as_str()) {
            return (label, color, ext);
        }
    }
    ("Other", MUTED, ext)
}

fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}...", s.chars().take(max - 3).collect::<String>())
    }
}

fn disk() -> Option<(u64, u64)> {
    let dir = data_dir();
    let dir = dir.parent()?;
    Some((fs2::available_space(dir).ok()?, fs2::total_space(dir).ok()?))
}

fn confirm(text: &str) -> bool {
    rfd::MessageDialog::new()
        .set_title(APP_NAME)
        .set_description(t(text))
        .set_buttons(rfd::MessageButtons::YesNo)
        .set_level(rfd::MessageLevel::Warning)
        .show()
        == rfd::MessageDialogResult::Yes
}

fn alert(text: &str, level: rfd::MessageLevel) {
    rfd::MessageDialog::new().set_title(APP_NAME).set_description(t(text)).set_level(level).show();
}

// ---- visual pieces ----
fn card() -> Frame {
    Frame::new().fill(CARD).stroke(Stroke::new(1.0, LINE)).corner_radius(14).inner_margin(Margin::same(16))
}

fn primary(ui: &mut Ui, text: &str, size: egui::Vec2, enabled: bool) -> bool {
    let b = Button::new(RichText::new(t(text)).color(Color32::WHITE).size(14.0).strong())
        .fill(ACCENT)
        .corner_radius(10)
        .min_size(size);
    ui.add_enabled(enabled, b).clicked()
}

fn ghost(ui: &mut Ui, text: &str, size: egui::Vec2) -> bool {
    let b = Button::new(RichText::new(t(text)).color(TEXT).size(13.0)).fill(CARD_2).corner_radius(10).min_size(size);
    ui.add(b).clicked()
}

fn field(ui: &mut Ui, value: &mut String, hint: &str, width: f32, password: bool) -> egui::Response {
    ui.add(
        TextEdit::singleline(value)
            .hint_text(RichText::new(t(hint)).color(MUTED))
            .password(password)
            .desired_width(width)
            .margin(Margin::symmetric(12, 11))
            .font(FontId::proportional(14.0)),
    )
}

fn bar(ui: &mut Ui, frac: f32, color: Color32, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let r = CornerRadius::same((height / 2.0) as u8);
    ui.painter().rect_filled(rect, r, CARD_2);
    let mut fill = rect;
    fill.set_width((rect.width() * frac.clamp(0.0, 1.0)).max(height));
    ui.painter().rect_filled(fill, r, color);
}

/// Small text button that switches between English and Portuguese.
fn lang_button(ui: &mut Ui) -> bool {
    let text = if pt() { "English" } else { "Português" };
    ui.add(Button::new(RichText::new(text).size(12.0).color(MUTED)).frame(false)).clicked()
}

/// Pixel art cloud, same as the app icon.
fn logo(ui: &mut Ui, size: f32) {
    const MAIN: Color32 = Color32::from_rgb(232, 143, 95);
    const LIGHT: Color32 = Color32::from_rgb(243, 162, 110);
    const SHADE: Color32 = Color32::from_rgb(203, 115, 66);
    const SPARK: Color32 = Color32::from_rgb(245, 188, 150);
    // (row, first column, last column, color) on a 16x16 grid
    const CELLS: [(u8, u8, u8, Color32); 19] = [
        (4, 6, 8, LIGHT),
        (5, 5, 9, MAIN),
        (5, 11, 12, LIGHT),
        (6, 4, 13, MAIN),
        (7, 2, 3, LIGHT),
        (7, 4, 13, MAIN),
        (8, 2, 13, MAIN),
        (9, 2, 13, MAIN),
        (10, 2, 13, SHADE),
        (11, 3, 12, SHADE),
        (7, 6, 6, Color32::WHITE),
        (8, 6, 6, Color32::WHITE),
        (9, 6, 6, Color32::WHITE),
        (7, 9, 9, Color32::WHITE),
        (8, 9, 9, Color32::WHITE),
        (9, 9, 9, Color32::WHITE),
        (1, 13, 13, SPARK),
        (2, 12, 14, SPARK),
        (3, 13, 13, SPARK),
    ];
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let radius = CornerRadius::same((size * 0.22) as u8);
    let p = ui.painter();
    p.rect_filled(rect, radius, Color32::from_rgb(26, 21, 39));
    p.rect_stroke(rect, radius, Stroke::new(1.0, Color32::from_rgb(122, 86, 70)), egui::StrokeKind::Inside);
    let c = size / 16.0;
    for (row, a, b, color) in CELLS {
        let min = rect.min + vec2((a as f32 * c).round(), (row as f32 * c).round());
        let max = rect.min + vec2(((b + 1) as f32 * c).round(), ((row + 1) as f32 * c).round());
        p.rect_filled(egui::Rect::from_min_max(min, max), 0, color);
    }
}

fn label(ui: &mut Ui, text: impl Into<String>, size: f32, color: Color32, strong: bool) {
    let text: String = text.into();
    let mut rich = RichText::new(t(&text)).size(size).color(color);
    if strong {
        rich = rich.strong();
    }
    ui.label(rich);
}

/// Turns what the user picked or dropped into (file, name in the cloud) pairs.
/// Folders are opened and every file inside is added as "Folder/sub/file.ext".
/// The second list has the folders, deepest first, to remove if they end up empty.
fn expand(picked: &[PathBuf]) -> (Vec<(PathBuf, String)>, Vec<PathBuf>) {
    fn walk(dir: &std::path::Path, prefix: &str, items: &mut Vec<(PathBuf, String)>, dirs: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut list: Vec<_> = rd.flatten().collect();
        list.sort_by_key(|e| e.file_name());
        for e in list {
            let Ok(kind) = e.file_type() else { continue };
            let name = format!("{prefix}/{}", e.file_name().to_string_lossy());
            if kind.is_dir() {
                walk(&e.path(), &name, items, dirs);
            } else if kind.is_file() {
                items.push((e.path(), name));
            }
        }
        dirs.push(dir.to_path_buf());
    }
    let (mut items, mut dirs) = (Vec::new(), Vec::new());
    for p in picked {
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
        if p.is_dir() {
            walk(p, &name, &mut items, &mut dirs);
        } else if p.is_file() {
            items.push((p.clone(), name));
        }
    }
    (items, dirs)
}

// ---- state ----
#[derive(PartialEq, Clone, Copy)]
enum Step {
    Phone,
    Code,
    Password,
}

#[derive(PartialEq, Clone, Copy)]
enum Page {
    Dashboard,
    Files,
}

enum Screen {
    Loading,
    Setup,
    Login,
    Main,
}

enum Action {
    Go(Page),
    Pick,
    PickFolder,
    Lang,
    Refresh,
    Cancel,
    Logout,
    Download(Entry),
    Delete(Entry),
}

struct App {
    tx: UnboundedSender<Cmd>,
    rx: Receiver<Ev>,
    shared: Arc<Shared>,
    screen: Screen,
    // setup and login
    in_api_id: String,
    in_api_hash: String,
    step: Step,
    input: String,
    waiting: bool,
    status: String,
    // dashboard
    page: Page,
    files: Vec<Entry>,
    loaded: bool,
    list_error: String,
    search: String,
    kind: String,
    sort: usize,
    delete_after: bool,
    busy: bool,
    freed: u64,
    sample: Option<(Instant, u64, String)>,
    speed: f64,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut v = egui::Visuals::dark();
        v.panel_fill = BG;
        v.window_fill = CARD;
        v.extreme_bg_color = BG;
        v.override_text_color = Some(TEXT);
        v.selection.bg_fill = ACCENT.gamma_multiply(0.45);
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, LINE);
        v.widgets.inactive.corner_radius = CornerRadius::same(10);
        v.widgets.hovered.corner_radius = CornerRadius::same(10);
        v.widgets.active.corner_radius = CornerRadius::same(10);
        v.widgets.open.corner_radius = CornerRadius::same(10);
        v.widgets.inactive.weak_bg_fill = CARD_2;
        v.widgets.inactive.bg_fill = CARD_2;
        cc.egui_ctx.set_visuals(v);

        let (tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let (ev_tx, rx) = std::sync::mpsc::channel();
        let shared = Arc::new(Shared::default());
        backend::spawn(cmd_rx, ev_tx, shared.clone(), cc.egui_ctx.clone());

        let cfg = load_config();
        set_pt(cfg["lang"].as_str() == Some("pt"));
        let mut app = Self {
            tx,
            rx,
            shared,
            screen: Screen::Loading,
            in_api_id: String::new(),
            in_api_hash: String::new(),
            step: Step::Phone,
            input: String::new(),
            waiting: false,
            status: String::new(),
            page: Page::Dashboard,
            files: Vec::new(),
            loaded: false,
            list_error: String::new(),
            search: String::new(),
            kind: ALL_TYPES.to_string(),
            sort: 0,
            delete_after: false,
            busy: false,
            freed: cfg["freed"].as_u64().unwrap_or(0),
            sample: None,
            speed: 0.0,
        };
        if let Ok(demo) = std::env::var("NUVEMTG_DEMO") {
            if std::env::var("NUVEMTG_DEMO_LANG").as_deref() == Ok("pt") {
                set_pt(true);
            }
            app.demo(&demo);
            return app;
        }
        let (id, hash) = if API_ID != 0 && !API_HASH.is_empty() {
            (API_ID, API_HASH.to_string())
        } else if let Some(pair) = api_file() {
            pair
        } else {
            (cfg["api_id"].as_i64().unwrap_or(0) as i32, cfg["api_hash"].as_str().unwrap_or("").to_string())
        };
        if id != 0 && !hash.is_empty() {
            app.send(Cmd::Connect { api_id: id, api_hash: hash });
        } else {
            app.screen = Screen::Setup;
        }
        app
    }

    /// Screens with sample data, only to check the look.
    fn demo(&mut self, which: &str) {
        let now = jiff::Timestamp::now().as_second();
        let mk = |i: i64, name: &str, size: u64, total: u32, complete: bool| Entry {
            id: i.to_string(),
            name: name.to_string(),
            size,
            total,
            parts: Default::default(),
            hashes: Default::default(),
            date: now - i * 7 * 3600,
            complete,
        };
        self.files = vec![
            mk(1, "Gameplay recording 2026-12-10.mp4", 7_400_000_000, 4, true),
            mk(2, "Projects backup.zip", 1_250_000_000, 1, true),
            mk(3, "Trip photos.rar", 3_900_000_000, 3, false),
            mk(4, "game_installer.iso", 5_100_000_000, 3, true),
            mk(5, "Soundtrack.flac", 420_000_000, 1, true),
            mk(6, "Family album.psd", 900_000_000, 1, true),
            mk(7, "School paper.pdf", 38_000_000, 1, true),
        ];
        self.loaded = true;
        self.freed = 14_800_000_000;
        self.screen = Screen::Main;
        match which {
            "login" => self.screen = Screen::Login,
            "files" => self.page = Page::Files,
            _ => {
                self.busy = true;
                *self.shared.progress.lock().unwrap() = Some(backend::Progress {
                    label: "Uploading Family movie.mkv".into(),
                    done: 2_300_000_000,
                    total: 6_000_000_000,
                });
            }
        }
    }

    fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }

    fn add_freed(&mut self, n: u64) {
        if n > 0 {
            self.freed += n;
            let mut cfg = load_config();
            cfg["freed"] = json!(self.freed);
            save_config(&cfg);
        }
    }

    fn end_transfer(&mut self) {
        self.busy = false;
        self.sample = None;
        self.speed = 0.0;
        *self.shared.progress.lock().unwrap() = None;
    }

    fn enter_main(&mut self) {
        self.screen = Screen::Main;
        self.page = Page::Dashboard;
        self.files.clear();
        self.loaded = false;
        self.send(Cmd::List);
    }

    fn enter_login(&mut self, status: &str) {
        self.screen = Screen::Login;
        self.step = Step::Phone;
        self.input.clear();
        self.waiting = false;
        self.status = status.to_string();
    }

    fn events(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                Ev::NeedLogin => self.enter_login(""),
                Ev::LoggedIn => {
                    self.waiting = false;
                    self.enter_main();
                }
                Ev::ConnectFailed(e) => self.enter_login(&e),
                Ev::CodeSent => {
                    self.waiting = false;
                    self.step = Step::Code;
                    self.input.clear();
                    self.status.clear();
                }
                Ev::NeedPassword => {
                    self.waiting = false;
                    self.step = Step::Password;
                    self.input.clear();
                    self.status.clear();
                }
                Ev::AuthError(e) => {
                    self.waiting = false;
                    self.status = e;
                }
                Ev::BadApi => {
                    self.waiting = false;
                    if API_ID == 0 {
                        self.screen = Screen::Setup;
                    }
                    self.status = "Invalid API ID or API HASH.".into();
                }
                Ev::Files(f) => {
                    self.files = f;
                    self.loaded = true;
                    self.list_error.clear();
                }
                Ev::ListFailed(e) => {
                    self.loaded = true;
                    self.list_error = format!("{} {e}", if pt() { "Não foi possível carregar:" } else { "Could not load your files:" });
                }
                Ev::UploadDone { skipped, freed } => {
                    self.end_transfer();
                    self.add_freed(freed);
                    self.send(Cmd::List);
                    if !skipped.is_empty() {
                        alert(
                            &format!(
                                "{}\n{}",
                                if pt() { "Arquivos vazios foram ignorados:" } else { "Empty files were skipped:" },
                                skipped.join("\n")
                            ),
                            rfd::MessageLevel::Info,
                        );
                    }
                }
                Ev::DownloadDone(dest) => {
                    self.end_transfer();
                    alert(
                        &format!("{}\n{}", if pt() { "Arquivo salvo em:" } else { "File saved to:" }, dest.display()),
                        rfd::MessageLevel::Info,
                    );
                }
                Ev::TransferFailed { error, freed } => {
                    self.end_transfer();
                    self.add_freed(freed);
                    self.send(Cmd::List);
                    if let Some(e) = error {
                        alert(&e, rfd::MessageLevel::Error);
                    }
                }
                Ev::Error(e) => alert(&e, rfd::MessageLevel::Error),
            }
        }
    }

    // ---- sign-in screens ----
    fn auth_card(&mut self, ui: &mut Ui, subtitle: &str, body: impl FnOnce(&mut Self, &mut Ui)) {
        ui.add_space(((ui.available_height() - 440.0) / 2.0).max(20.0));
        ui.vertical_centered(|ui| {
            card().corner_radius(18).inner_margin(Margin::same(36)).show(ui, |ui| {
                ui.set_width(320.0);
                ui.vertical_centered(|ui| {
                    logo(ui, 60.0);
                    ui.add_space(12.0);
                    label(ui, APP_NAME, 26.0, TEXT, true);
                    ui.add_space(2.0);
                    label(ui, subtitle, 13.0, MUTED, false);
                    ui.add_space(20.0);
                    body(self, ui);
                    if !self.status.is_empty() {
                        ui.add_space(12.0);
                        label(ui, self.status.clone(), 12.0, DANGER, false);
                    }
                });
            });
        });
    }

    fn setup_screen(&mut self, ui: &mut Ui) {
        self.auth_card(
            ui,
            "First-time setup. Get your API ID and API HASH at my.telegram.org, under API development tools.",
            |app, ui| {
                field(ui, &mut app.in_api_id, "API ID", 320.0, false);
                ui.add_space(10.0);
                let r = field(ui, &mut app.in_api_hash, "API HASH", 320.0, false);
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                ui.add_space(16.0);
                if primary(ui, "Continue", vec2(320.0, 42.0), true) || enter {
                    let id = app.in_api_id.trim().parse::<i32>().unwrap_or(0);
                    let hash = app.in_api_hash.trim().to_string();
                    if id <= 0 || hash.len() < 20 {
                        app.status = "Check both fields. The API ID has digits only.".into();
                    } else {
                        let mut cfg = load_config();
                        cfg["api_id"] = json!(id);
                        cfg["api_hash"] = json!(hash);
                        save_config(&cfg);
                        app.status.clear();
                        app.screen = Screen::Loading;
                        app.send(Cmd::Connect { api_id: id, api_hash: hash });
                    }
                }
            },
        );
    }

    fn login_screen(&mut self, ui: &mut Ui) {
        let (subtitle, hint, button) = match self.step {
            Step::Phone => (
                "Sign in with your Telegram account to keep your files in the cloud.",
                "Phone with country code, e.g. +1 555 123 4567",
                "Send code",
            ),
            Step::Code => ("We sent a code to your Telegram. Type it here.", "5-digit code", "Sign in"),
            Step::Password => (
                "Your account has two-step verification. Type your Telegram password.",
                "Password",
                "Sign in",
            ),
        };
        self.auth_card(ui, subtitle, |app, ui| {
            let r = field(ui, &mut app.input, hint, 320.0, app.step == Step::Password);
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            ui.add_space(16.0);
            let text = if app.waiting { "Please wait..." } else { button };
            let clicked = primary(ui, text, vec2(320.0, 42.0), !app.waiting);
            if (clicked || enter) && !app.waiting && !app.input.trim().is_empty() {
                let value = app.input.trim().to_string();
                let digits: String = value.chars().filter(|c| c.is_ascii_digit()).collect();
                app.status.clear();
                app.waiting = true;
                match app.step {
                    Step::Phone => app.send(Cmd::SendCode(format!("+{digits}"))),
                    Step::Code => app.send(Cmd::SignIn(digits)),
                    Step::Password => app.send(Cmd::Password(value)),
                }
            }
            if app.step != Step::Phone {
                ui.add_space(8.0);
                if ui.add(Button::new(RichText::new(t("Use another number")).size(12.0).color(MUTED)).frame(false)).clicked() {
                    app.enter_login("");
                }
            }
            ui.add_space(14.0);
            label(ui, "Your login is saved only on this computer.", 11.0, MUTED, false);
            ui.add_space(6.0);
            if lang_button(ui) {
                app.toggle_lang();
            }
        });
    }

    // ---- dashboard ----
    fn sidebar(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            logo(ui, 40.0);
            ui.add_space(6.0);
            label(ui, APP_NAME, 20.0, TEXT, true);
        });
        ui.add_space(24.0);
        for (page, text) in [(Page::Dashboard, "Dashboard"), (Page::Files, "My files")] {
            let active = self.page == page;
            let b = Button::new(RichText::new(format!("  {}", t(text))).size(14.0).strong().color(if active {
                Color32::WHITE
            } else {
                MUTED
            }))
            .fill(if active { ACCENT } else { Color32::TRANSPARENT })
            .corner_radius(10)
            .right_text("")
            .min_size(vec2(ui.available_width(), 42.0));
            if ui.add(b).clicked() {
                actions.push(Action::Go(page));
            }
            ui.add_space(4.0);
        }
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            if lang_button(ui) {
                actions.push(Action::Lang);
            }
            ui.add_space(6.0);
            if ghost(ui, "Sign out", vec2(ui.available_width(), 36.0)) {
                actions.push(Action::Logout);
            }
            ui.add_space(10.0);
            label(ui, "User", 13.0, TEXT, true);
            label(ui, "Signed in as", 11.0, MUTED, false);
        });
    }

    fn header(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let (title, subtitle) = match self.page {
            Page::Dashboard => ("Dashboard", "See how much space you have freed up."),
            Page::Files => ("My files", "Everything stored in your Telegram account."),
        };
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                label(ui, title, 24.0, TEXT, true);
                label(ui, subtitle, 13.0, MUTED, false);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary(ui, "+  Upload files", vec2(150.0, 42.0), !self.busy) {
                    actions.push(Action::Pick);
                }
                ui.add_space(4.0);
                if ghost(ui, "+  Folder", vec2(92.0, 42.0)) {
                    actions.push(Action::PickFolder);
                }
                ui.add_space(4.0);
                if ghost(ui, "Refresh", vec2(92.0, 42.0)) {
                    actions.push(Action::Refresh);
                }
                ui.add_space(8.0);
                ui.checkbox(
                    &mut self.delete_after,
                    RichText::new(t("Delete from PC after upload")).size(13.0).color(MUTED),
                );
            });
        });
    }

    fn progress_card(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let p = self.shared.progress.lock().unwrap().clone();
        let (text, done, total) = match &p {
            Some(p) => (p.label.clone(), p.done, p.total),
            None => ("Preparing...".to_string(), 0, 0),
        };
        let now = Instant::now();
        match &self.sample {
            Some((t, d, l)) if *l == text => {
                let dt = now.duration_since(*t).as_secs_f64();
                if dt >= 1.0 {
                    let inst = done.saturating_sub(*d) as f64 / dt;
                    self.speed = if self.speed == 0.0 { inst } else { self.speed * 0.6 + inst * 0.4 };
                    self.sample = Some((now, done, text.clone()));
                }
            }
            _ => {
                self.sample = Some((now, done, text.clone()));
                self.speed = 0.0;
            }
        }
        let frac = if total > 0 { done as f32 / total as f32 } else { 0.0 };
        let mut info = if total > 0 {
            format!("{} {} {}  ·  {:.0}%", fmt_size(done), if pt() { "de" } else { "of" }, fmt_size(total), frac * 100.0)
        } else {
            String::new()
        };
        if self.speed > 0.0 {
            info += &format!("  ·  {}/s", fmt_size(self.speed as u64));
            if total > done {
                let left = ((total - done) as f64 / self.speed) as u64;
                info += &match (left >= 60, pt()) {
                    (true, false) => format!("  ·  {} min left", left / 60),
                    (true, true) => format!("  ·  faltam {} min", left / 60),
                    (false, false) => format!("  ·  {left} s left"),
                    (false, true) => format!("  ·  faltam {left} s"),
                };
            }
        }
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ghost(ui, "Cancel", vec2(86.0, 32.0)) {
                        actions.push(Action::Cancel);
                    }
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            label(ui, shorten(&text, 56), 13.0, TEXT, false);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                label(ui, info, 12.0, MUTED, false);
                            });
                        });
                        ui.add_space(6.0);
                        bar(ui, frac, ACCENT, 8.0);
                    });
                });
            });
        });
        ui.add_space(14.0);
    }

    fn stat(ui: &mut Ui, title: &str, value: String, color: Color32) {
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 4.0, color);
                label(ui, title, 12.0, MUTED, false);
            });
            ui.add_space(2.0);
            label(ui, value, 22.0, TEXT, true);
        });
    }

    fn file_row(ui: &mut Ui, f: &Entry, row: usize, actions: &mut Vec<Action>) {
        let (_, color, ext) = category(&f.name);
        Frame::new()
            .fill(if row % 2 == 0 { CARD_2 } else { Color32::TRANSPARENT })
            .corner_radius(10)
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
                    ui.painter().rect_filled(rect, CornerRadius::same(10), color);
                    let tag = if ext.is_empty() { "?".to_string() } else { ext.chars().take(4).collect::<String>().to_uppercase() };
                    ui.painter().text(rect.center(), Align2::CENTER_CENTER, tag, FontId::proportional(10.0), BG);
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.add_space(2.0);
                        label(ui, shorten(&f.name, 46), 14.0, TEXT, true);
                        let word = match (f.total == 1, pt()) {
                            (true, false) => "part",
                            (true, true) => "parte",
                            (false, false) => "parts",
                            (false, true) => "partes",
                        };
                        let parts = format!("{} {word}", f.total);
                        let mut info = format!("{}   ·   {}   ·   {}", fmt_size(f.size), parts, fmt_date(f.date));
                        if !f.complete {
                            info += if pt() { "   ·   incompleto" } else { "   ·   incomplete" };
                        }
                        label(ui, info, 12.0, if f.complete { MUTED } else { DANGER }, false);
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let del = Button::new(RichText::new(t("Delete")).size(13.0).color(DANGER))
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::new(1.0, LINE))
                            .corner_radius(10)
                            .min_size(vec2(76.0, 32.0));
                        if ui.add(del).clicked() {
                            actions.push(Action::Delete(f.clone()));
                        }
                        let down = Button::new(RichText::new(t("Download")).size(13.0).color(Color32::WHITE))
                            .fill(ACCENT)
                            .corner_radius(10)
                            .min_size(vec2(76.0, 32.0));
                        if ui.add(down).clicked() {
                            actions.push(Action::Download(f.clone()));
                        }
                    });
                });
            });
    }

    fn empty_text(&self) -> String {
        if !self.loaded {
            t("Loading your files...").into()
        } else if !self.list_error.is_empty() {
            self.list_error.clone()
        } else {
            t("No files yet. Click Upload files or drop files here to get started.").into()
        }
    }

    fn dashboard(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let cloud: u64 = self.files.iter().map(|f| f.size).sum();
        let d = disk();
        ui.columns(4, |c| {
            Self::stat(&mut c[0], "Files in the cloud", self.files.len().to_string(), ACCENT);
            Self::stat(&mut c[1], "Stored on Telegram", fmt_size(cloud), PURPLE);
            Self::stat(&mut c[2], "Freed on this PC", fmt_size(self.freed), OK);
            Self::stat(&mut c[3], "Free on this PC", d.map(|d| fmt_size(d.0)).unwrap_or_else(|| "?".into()), BLUE);
        });
        ui.add_space(14.0);

        let mut totals: Vec<(&str, Color32, u64)> = Vec::new();
        for f in &self.files {
            let (name, color, _) = category(&f.name);
            match totals.iter_mut().find(|t| t.0 == name) {
                Some(t) => t.2 += f.size,
                None => totals.push((name, color, f.size)),
            }
        }
        totals.sort_by(|a, b| b.2.cmp(&a.2));
        let biggest = totals.first().map(|t| t.2).unwrap_or(1).max(1);
        ui.columns(2, |c| {
            card().show(&mut c[0], |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(150.0);
                label(ui, "This computer's disk", 15.0, TEXT, true);
                ui.add_space(10.0);
                match d {
                    Some((free, total)) if total > 0 => {
                        let frac = (total - free) as f32 / total as f32;
                        label(ui, format!("{} {} {}", fmt_size(free), if pt() { "livres de" } else { "free of" }, fmt_size(total)), 20.0, TEXT, true);
                        ui.add_space(10.0);
                        bar(ui, frac, if frac > 0.9 { DANGER } else { ACCENT }, 10.0);
                        ui.add_space(8.0);
                        let full = if pt() { "  ·  disco quase cheio" } else { "  ·  disk almost full" };
                        let extra = if frac > 0.9 { full } else { "" };
                        let used = if pt() { "em uso" } else { "used" };
                        label(ui, format!("{:.0}% {used}{extra}", frac * 100.0), 12.0, MUTED, false);
                    }
                    _ => label(ui, "Could not read the disk.", 13.0, MUTED, false),
                }
            });
            card().show(&mut c[1], |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(150.0);
                label(ui, "File types", 15.0, TEXT, true);
                ui.add_space(8.0);
                if totals.is_empty() {
                    label(ui, "No files yet.", 13.0, MUTED, false);
                }
                for (name, color, size) in &totals {
                    ui.horizontal(|ui| {
                        ui.allocate_ui_with_layout(vec2(92.0, 18.0), Layout::left_to_right(Align::Center), |ui| {
                            label(ui, *name, 12.0, TEXT, false);
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.allocate_ui_with_layout(vec2(68.0, 18.0), Layout::right_to_left(Align::Center), |ui| {
                                label(ui, fmt_size(*size), 12.0, MUTED, false);
                            });
                            bar(ui, (*size as f32 / biggest as f32).max(0.03), *color, 8.0);
                        });
                    });
                }
            });
        });
        ui.add_space(14.0);

        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                label(ui, "Recently uploaded", 15.0, TEXT, true);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(Button::new(RichText::new(t("View all")).size(13.0).strong().color(ACCENT)).frame(false)).clicked() {
                        actions.push(Action::Go(Page::Files));
                    }
                });
            });
            ui.add_space(8.0);
            if self.files.is_empty() {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| label(ui, self.empty_text(), 14.0, MUTED, false));
                ui.add_space(24.0);
            }
            ScrollArea::vertical().id_salt("recentes").show(ui, |ui| {
                for (row, f) in self.files.iter().take(4).enumerate() {
                    Self::file_row(ui, f, row, actions);
                    ui.add_space(2.0);
                }
            });
        });
    }

    fn files_page(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().interact_size.y = 40.0;
                ui.spacing_mut().button_padding = vec2(12.0, 6.0);
                ComboBox::from_id_salt("ordem").width(150.0).selected_text(t(SORTS[self.sort])).show_ui(ui, |ui| {
                    for (i, s) in SORTS.iter().enumerate() {
                        ui.selectable_value(&mut self.sort, i, t(s));
                    }
                });
                ComboBox::from_id_salt("tipo").width(140.0).selected_text(t(&self.kind)).show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.kind, ALL_TYPES.to_string(), t(ALL_TYPES));
                    for (name, _, _) in CATEGORIES {
                        ui.selectable_value(&mut self.kind, name.to_string(), t(name));
                    }
                });
                let w = ui.available_width();
                field(ui, &mut self.search, "Search files by name", w, false);
            });
        });
        let term = self.search.trim().to_lowercase();
        let mut shown: Vec<&Entry> = self
            .files
            .iter()
            .filter(|f| f.name.to_lowercase().contains(&term) && (self.kind == ALL_TYPES || category(&f.name).0 == self.kind))
            .collect();
        match self.sort {
            1 => shown.sort_by(|a, b| b.size.cmp(&a.size)),
            2 => shown.sort_by_key(|f| f.name.to_lowercase()),
            _ => {}
        }
        let total = self.files.len();
        ui.add_space(8.0);
        let count = match (shown.len() != total, total == 1, pt()) {
            (true, _, false) => format!("{} of {total} files", shown.len()),
            (true, _, true) => format!("{} de {total} arquivos", shown.len()),
            (false, true, false) => "1 file".to_string(),
            (false, true, true) => "1 arquivo".to_string(),
            (false, false, false) => format!("{total} files"),
            (false, false, true) => format!("{total} arquivos"),
        };
        label(ui, count, 12.0, MUTED, false);
        ui.add_space(4.0);
        card().inner_margin(Margin::same(8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(ui.available_height());
            if shown.is_empty() {
                ui.add_space(60.0);
                let text = if self.files.is_empty() { self.empty_text() } else { t("Nothing found.").to_string() };
                ui.vertical_centered(|ui| label(ui, text, 14.0, MUTED, false));
                return;
            }
            ScrollArea::vertical().id_salt("lista").auto_shrink([false, false]).show(ui, |ui| {
                for (row, f) in shown.iter().enumerate() {
                    Self::file_row(ui, f, row, actions);
                    ui.add_space(2.0);
                }
            });
        });
    }

    fn main_screen(&mut self, ui: &mut Ui) {
        let mut actions = Vec::new();
        egui::Panel::left("menu")
            .resizable(false)
            .exact_size(216.0)
            .frame(Frame::new().fill(CARD).inner_margin(Margin::same(16)))
            .show(ui, |ui| self.sidebar(ui, &mut actions));
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(Margin::symmetric(28, 22)))
            .show(ui, |ui| {
                self.header(ui, &mut actions);
                ui.add_space(18.0);
                if self.busy {
                    self.progress_card(ui, &mut actions);
                    ui.ctx().request_repaint_after(Duration::from_millis(200));
                }
                match self.page {
                    Page::Dashboard => self.dashboard(ui, &mut actions),
                    Page::Files => self.files_page(ui, &mut actions),
                }
            });
        // files or folders dragged from Explorer onto the window
        let (hovering, dropped) = ui.ctx().input(|i| {
            (!i.raw.hovered_files.is_empty(), i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect::<Vec<_>>())
        });
        if hovering {
            let rect = ui.ctx().content_rect();
            let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop")));
            p.rect_filled(rect, 0, Color32::from_black_alpha(190));
            p.rect_stroke(rect.shrink(18.0), 16, Stroke::new(2.0, ACCENT), egui::StrokeKind::Inside);
            p.text(rect.center(), Align2::CENTER_CENTER, t("Drop to upload"), FontId::proportional(28.0), Color32::WHITE);
        }
        if !dropped.is_empty() {
            if self.busy {
                alert("Wait for the current transfer to finish first.", rfd::MessageLevel::Info);
            } else {
                self.start_upload(dropped);
            }
        }
        for a in actions {
            self.apply(a);
        }
    }

    fn toggle_lang(&mut self) {
        set_pt(!pt());
        let mut cfg = load_config();
        cfg["lang"] = json!(if pt() { "pt" } else { "en" });
        save_config(&cfg);
        self.status.clear();
    }

    fn start_upload(&mut self, picked: Vec<PathBuf>) {
        let (items, dirs) = expand(&picked);
        if items.is_empty() {
            alert("No files found there.", rfd::MessageLevel::Info);
            return;
        }
        if self.delete_after
            && !confirm(
                "The files will be DELETED from this computer after the upload.\n\nThey will exist only on Telegram. If your account is lost or banned, they cannot be recovered.\n\nContinue?",
            )
        {
            return;
        }
        self.busy = true;
        self.send(Cmd::Upload { items, dirs, delete_after: self.delete_after });
    }

    fn apply(&mut self, a: Action) {
        match a {
            Action::Go(p) => self.page = p,
            Action::Refresh => self.send(Cmd::List),
            Action::Cancel => self.shared.cancel.store(true, Ordering::Relaxed),
            Action::Pick => {
                if self.busy {
                    return;
                }
                if let Some(paths) = rfd::FileDialog::new().set_title(t("Choose the files to upload")).pick_files() {
                    self.start_upload(paths);
                }
            }
            Action::PickFolder => {
                if self.busy {
                    return;
                }
                if let Some(dir) = rfd::FileDialog::new().set_title(t("Choose the folder to upload")).pick_folder() {
                    self.start_upload(vec![dir]);
                }
            }
            Action::Lang => self.toggle_lang(),
            Action::Download(f) => {
                if self.busy {
                    return;
                }
                let Some(dest) = rfd::FileDialog::new().set_title(t("Save as")).set_file_name(f.name.rsplit('/').next().unwrap_or(&f.name)).save_file() else {
                    return;
                };
                self.busy = true;
                self.send(Cmd::Download { entry: f, dest });
            }
            Action::Delete(f) => {
                if !self.busy && confirm(&if pt() {
                    format!("Excluir \"{}\" da nuvem?\nIsso não pode ser desfeito.", f.name)
                } else {
                    format!("Delete \"{}\" from the cloud?\nThis cannot be undone.", f.name)
                }) {
                    self.send(Cmd::Delete(f));
                }
            }
            Action::Logout => {
                if self.busy {
                    alert("Wait for the transfer to finish, or cancel it, before signing out.", rfd::MessageLevel::Info);
                } else if confirm("Sign out on this computer?\nYour files stay in the cloud.") {
                    self.screen = Screen::Loading;
                    self.send(Cmd::Logout);
                }
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.events();
        match self.screen {
            Screen::Main => self.main_screen(ui),
            _ => {
                egui::CentralPanel::default().frame(Frame::new().fill(BG)).show(ui, |ui| match self.screen {
                    Screen::Setup => self.setup_screen(ui),
                    Screen::Login => self.login_screen(ui),
                    _ => self.auth_card(ui, "Connecting to Telegram...", |_, _| {}),
                });
            }
        }
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_icon(egui::IconData { rgba: include_bytes!("../icon64.rgba").to_vec(), width: 64, height: 64 })
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([1140.0, 700.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(APP_NAME, options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_expanded_with_their_path() {
        let root = std::env::temp_dir().join(format!("nuvemtg_folder_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Trip/day1")).unwrap();
        std::fs::write(root.join("Trip/a.txt"), b"a").unwrap();
        std::fs::write(root.join("Trip/day1/b.jpg"), b"b").unwrap();
        std::fs::write(root.join("loose.zip"), b"c").unwrap();
        let (items, dirs) = expand(&[root.join("Trip"), root.join("loose.zip")]);
        let names: Vec<&str> = items.iter().map(|i| i.1.as_str()).collect();
        assert_eq!(names, ["Trip/a.txt", "Trip/day1/b.jpg", "loose.zip"]);
        // deepest folder first, so each one is empty by the time it is removed
        assert_eq!(dirs, [root.join("Trip/day1"), root.join("Trip")]);
        assert_eq!(category("Trip/day1/b.jpg").0, "Images");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn every_fixed_text_has_portuguese() {
        for (name, _, _) in CATEGORIES {
            assert!(lang::lookup(name).is_some(), "{name}");
        }
        for s in SORTS.iter().chain([&ALL_TYPES, &"Dashboard", &"My files", &"+  Folder", &"Drop to upload"]) {
            assert!(lang::lookup(s).is_some(), "{s}");
        }
    }
}
