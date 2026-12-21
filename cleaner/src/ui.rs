//! The TV interface: tabs along the top, a scrolling list below, all driven by the
//! remote's D-pad.
//!
//! egui is immediate mode: the whole screen is rebuilt every frame from `CleanerApp`'s
//! state. Focus is handled here rather than by egui, because a remote has no pointer
//! and no Tab key. Each frame, every focusable button registers itself in a grid of
//! rows and columns (`Nav`); the arrow keys move a (row, column) cursor through the
//! grid that the previous frame built, and OK "clicks" whichever button the cursor is on.

use std::collections::BTreeSet;

use egui::{Align, Color32, CornerRadius, Key, Layout, RichText, Stroke, vec2};

use crate::catalog::Verdict;
use crate::dns;
use crate::scan::{self, App, AppState, Check, Snapshot, Status};
use crate::worker::{Cmd, Conn, Event, Worker};

// ---------------------------------------------------------------- look

/// The layout is designed for a 1280 x 720 screen and scaled to fit the TV.
const DESIGN_WIDTH: f32 = 1280.0;

const BG: Color32 = Color32::BLACK;
const CARD: Color32 = Color32::from_rgb(0x10, 0x10, 0x10);
const TEXT: Color32 = Color32::from_rgb(0xD9, 0xD9, 0xD9);
const DIM: Color32 = Color32::from_rgb(0x8C, 0x8C, 0x8C);
const BUTTON: Color32 = Color32::from_rgb(0x24, 0x24, 0x24);
const FOCUS: Color32 = Color32::WHITE;
const DANGER: Color32 = Color32::from_rgb(0xFF, 0x6E, 0x6E);
const GOOD: Color32 = Color32::from_rgb(0x69, 0xF0, 0xAE);
const WARN: Color32 = Color32::from_rgb(0xFF, 0xC1, 0x4D);

const BUTTON_W: f32 = 190.0;
const BUTTON_H: f32 = 44.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Normal,
    Danger,
}

// ---------------------------------------------------------------- navigation

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Focus {
    Tabs,
    Content(usize, usize),
}

struct Nav {
    focus: Focus,
    /// OK was pressed this frame and no button has taken it yet.
    activate: bool,
    /// Scroll the focused button into view this frame.
    scroll: bool,
    /// Scroll the page back to the top this frame (focus went up to the tabs, or the tab
    /// changed). Without it, a page whose top has nothing to focus can't be scrolled back.
    scroll_top: bool,
    busy: bool,
    /// Buttons per row, built while drawing this frame.
    rows: Vec<usize>,
    /// The grid from the previous frame, which the arrow keys move through.
    prev_rows: Vec<usize>,
    new_row: bool,
}

impl Nav {
    fn new() -> Self {
        Self {
            focus: Focus::Tabs,
            activate: false,
            scroll: false,
            scroll_top: false,
            busy: false,
            rows: vec![],
            prev_rows: vec![],
            new_row: true,
        }
    }

    /// The next button starts a new row.
    fn row(&mut self) {
        self.new_row = true;
    }

    /// True if the row about to be started holds the focus (to highlight its card).
    fn next_row_focused(&self) -> bool {
        let next = if self.new_row || self.rows.is_empty() { self.rows.len() } else { self.rows.len() - 1 };
        matches!(self.focus, Focus::Content(r, _) if r == next)
    }

    /// Draws a focusable button. Returns true when it's pressed (OK or a click).
    fn button(&mut self, ui: &mut egui::Ui, label: &str, tone: Tone) -> bool {
        self.button_sized(ui, label, tone, BUTTON_W)
    }

    fn button_sized(&mut self, ui: &mut egui::Ui, label: &str, tone: Tone, width: f32) -> bool {
        self.focusable(ui, |ui, focused| draw_button(ui, label, tone, focused, width)) && !self.busy
    }

    /// A button that only moves around the app, so it works while the TV is busy.
    fn nav_button(&mut self, ui: &mut egui::Ui, label: &str) -> bool {
        self.focusable(ui, |ui, focused| draw_button(ui, label, Tone::Normal, focused, BUTTON_W))
    }

    /// A checkbox button. Returns true when pressed; the caller flips the state.
    fn toggle(&mut self, ui: &mut egui::Ui, checked: bool) -> bool {
        self.focusable(ui, |ui, focused| draw_toggle(ui, checked, focused)) && !self.busy
    }

    /// Registers a focusable widget in the grid and reports whether it was pressed.
    fn focusable(&mut self, ui: &mut egui::Ui, draw: impl FnOnce(&mut egui::Ui, bool) -> egui::Response) -> bool {
        if self.new_row || self.rows.is_empty() {
            self.rows.push(0);
            self.new_row = false;
        }
        let r = self.rows.len() - 1;
        let c = self.rows[r];
        self.rows[r] += 1;
        let focused = self.focus == Focus::Content(r, c);
        let resp = draw(ui, focused);
        if focused && self.scroll {
            resp.scroll_to_me(Some(Align::Center));
        }
        let mut hit = focused && self.activate;
        if resp.clicked() {
            self.focus = Focus::Content(r, c);
            hit = true;
        }
        if hit {
            self.activate = false;
        }
        hit
    }
}

/// A button with a painted checkbox. Painted, because egui's built-in fonts have no
/// ballot-box glyphs.
fn draw_toggle(ui: &mut egui::Ui, checked: bool, focused: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(BUTTON_W, BUTTON_H), egui::Sense::click());
    let (fill, ink) = if focused { (FOCUS, Color32::BLACK) } else { (BUTTON, TEXT) };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(8), fill);
    let side = 20.0;
    let bx = egui::Rect::from_center_size(egui::pos2(rect.left() + 26.0, rect.center().y), vec2(side, side));
    p.rect_stroke(bx, CornerRadius::same(4), Stroke::new(2.0, ink), egui::StrokeKind::Inside);
    if checked {
        p.rect_filled(bx.shrink(5.0), CornerRadius::same(2), if focused { Color32::BLACK } else { GOOD });
    }
    p.text(
        egui::pos2(bx.right() + 12.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        if checked { "Selected" } else { "Select" },
        egui::FontId::proportional(19.0),
        ink,
    );
    resp
}

fn draw_button(ui: &mut egui::Ui, label: &str, tone: Tone, focused: bool, width: f32) -> egui::Response {
    let (fill, text) = match (focused, tone) {
        (true, Tone::Normal) => (FOCUS, Color32::BLACK),
        (true, Tone::Danger) => (DANGER, Color32::BLACK),
        (false, Tone::Normal) => (BUTTON, TEXT),
        (false, Tone::Danger) => (BUTTON, DANGER),
    };
    let button = egui::Button::new(RichText::new(label).color(text).size(19.0))
        .fill(fill)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(8))
        .min_size(vec2(width, BUTTON_H));
    if ui.layout().is_horizontal() {
        ui.add(button)
    } else {
        // Alone in a vertical list, egui would left-align the label; a horizontal
        // wrapper keeps it centred.
        ui.horizontal(|ui| ui.add(button)).inner
    }
}

// ---------------------------------------------------------------- app state

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Overview,
    Bloatware,
    Privacy,
    AdBlocking,
    Launcher,
    Restore,
}

const TABS: [(Tab, &str); 6] = [
    (Tab::Overview, "Overview"),
    (Tab::Bloatware, "Bloatware"),
    (Tab::Privacy, "Privacy"),
    (Tab::AdBlocking, "Ad blocking"),
    (Tab::Launcher, "Launcher"),
    (Tab::Restore, "Restore"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    Recommended,
    Optional,
    Suspected,
    All,
}

struct Dialog {
    title: String,
    body: String,
    confirm: String,
    tone: Tone,
    cmds: Vec<Cmd>,
    /// 0 = confirm, 1 = cancel. Starts on Cancel so a stray OK changes nothing.
    focus: usize,
    /// Packages to untick once confirmed. Removed apps untick themselves when the next
    /// scan shows them gone, so one that failed to go stays ticked for another try.
    untick: Vec<String>,
}

impl Dialog {
    fn new(title: impl Into<String>, body: impl Into<String>, confirm: &str, tone: Tone, cmds: Vec<Cmd>) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
            confirm: confirm.into(),
            tone,
            cmds,
            focus: 1,
            untick: Vec::new(),
        }
    }
}

/// What a frame's drawing code asks for; applied once drawing is done.
enum Action {
    Send(Cmd),
    Ask(Dialog),
    /// Go to another tab, focused on its first button.
    Tab(Tab),
}

pub struct CleanerApp {
    worker: Worker,
    conn: Conn,
    busy: Option<String>,
    snap: Option<Snapshot>,
    /// Outcome of the last action: (succeeded, message).
    result: Option<(bool, String)>,
    tab: Tab,
    filter: Filter,
    nav: Nav,
    dialog: Option<Dialog>,
    ppp_set: bool,
    /// Packages ticked in the Bloatware tab, across all its filters.
    selected: BTreeSet<String>,
}

impl CleanerApp {
    pub fn new(cc: &eframe::CreationContext<'_>, worker: Worker) -> Self {
        setup_style(&cc.egui_ctx);
        let _ = worker.tx.send(Cmd::Connect);
        Self {
            worker,
            conn: Conn::Disconnected,
            busy: None,
            snap: None,
            result: None,
            tab: Tab::Overview,
            filter: Filter::Recommended,
            nav: Nav::new(),
            dialog: None,
            ppp_set: false,
            selected: BTreeSet::new(),
        }
    }

    fn poll_worker(&mut self) {
        while let Ok(ev) = self.worker.rx.try_recv() {
            match ev {
                Event::Conn(c) => {
                    if let Conn::Failed(msg) = &c {
                        self.result = Some((false, msg.clone()));
                    }
                    // A failed connect ends the command without a Busy(None).
                    if matches!(c, Conn::Failed(_) | Conn::Disconnected) {
                        self.busy = None;
                    }
                    self.conn = c;
                }
                Event::Busy(b) => self.busy = b,
                Event::Snapshot(s) => {
                    // Forget ticks on apps that are gone or can no longer be removed.
                    self.selected.retain(|p| s.apps.iter().any(|a| &a.package == p && can_tick(a)));
                    self.snap = Some(*s);
                }
                Event::Done { ok, message } => {
                    log::info!("{}: {message}", if ok { "done" } else { "failed" });
                    self.result = Some((ok, message));
                }
            }
        }
    }

    fn send(&mut self, cmd: Cmd) {
        self.result = None;
        // Busy straight away, not only once the worker says so, so a second quick press
        // can't queue the same action twice.
        self.busy.get_or_insert_with(|| "Working...".into());
        let _ = self.worker.tx.send(cmd);
    }

    /// Scales the UI so the 1280-wide design fills the screen, whatever its resolution.
    fn fit_to_screen(&mut self, ctx: &egui::Context) {
        let ppp = ctx.pixels_per_point();
        let px_width = ctx.content_rect().width() * ppp;
        if px_width < 100.0 {
            return;
        }
        let target = (px_width / DESIGN_WIDTH).clamp(0.5, 4.0);
        if !self.ppp_set || (target - ppp).abs() > 0.02 {
            ctx.set_pixels_per_point(target);
            self.ppp_set = true;
        }
    }

    // ------------------------------------------------------------ keys

    fn handle_keys(&mut self, ctx: &egui::Context) {
        // Keep egui's own keyboard focus off our buttons, so OK isn't handled twice.
        ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
        let keys: Vec<Key> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    // Holding a button repeats it. Only the arrows may repeat: a held OK
                    // or Back would confirm, cancel or quit by itself.
                    egui::Event::Key { key, pressed: true, repeat, .. }
                        if !*repeat
                            || matches!(key, Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight) =>
                    {
                        Some(*key)
                    }
                    _ => None,
                })
                .collect()
        });
        self.nav.activate = false;
        self.nav.scroll = false;
        for key in keys {
            if self.dialog.is_some() {
                self.dialog_key(key);
            } else {
                self.nav_key(ctx, key);
            }
        }
    }

    fn dialog_key(&mut self, key: Key) {
        let Some(d) = &mut self.dialog else { return };
        match key {
            Key::ArrowLeft => d.focus = 0,
            Key::ArrowRight => d.focus = 1,
            Key::Enter | Key::Space => {
                let Some(d) = self.dialog.take() else { return };
                if d.focus == 0 {
                    self.selected.retain(|p| !d.untick.contains(p));
                    for c in d.cmds {
                        self.send(c);
                    }
                }
            }
            Key::BrowserBack | Key::Escape | Key::Backspace => self.dialog = None,
            _ => {}
        }
    }

    fn nav_key(&mut self, ctx: &egui::Context, key: Key) {
        let rows = &self.nav.prev_rows;
        let tab_index = TABS.iter().position(|(t, _)| *t == self.tab).unwrap_or(0);
        match (self.nav.focus, key) {
            (Focus::Tabs, Key::ArrowLeft) if tab_index > 0 => {
                self.tab = TABS[tab_index - 1].0;
                self.nav.scroll_top = true;
            }
            (Focus::Tabs, Key::ArrowRight) if tab_index + 1 < TABS.len() => {
                self.tab = TABS[tab_index + 1].0;
                self.nav.scroll_top = true;
            }
            (Focus::Tabs, Key::ArrowDown | Key::Enter) if !rows.is_empty() => {
                self.nav.focus = Focus::Content(0, 0);
                self.nav.scroll = true;
            }
            (Focus::Tabs, Key::BrowserBack | Key::Escape) => quit(ctx),

            (Focus::Content(r, c), Key::ArrowUp) => {
                if r == 0 {
                    self.nav.focus = Focus::Tabs;
                    self.nav.scroll_top = true;
                } else {
                    let cols = rows.get(r - 1).copied().unwrap_or(1);
                    self.nav.focus = Focus::Content(r - 1, c.min(cols.saturating_sub(1)));
                }
                self.nav.scroll = true;
            }
            (Focus::Content(r, c), Key::ArrowDown) if r + 1 < rows.len() => {
                let cols = rows[r + 1];
                self.nav.focus = Focus::Content(r + 1, c.min(cols.saturating_sub(1)));
                self.nav.scroll = true;
            }
            (Focus::Content(r, c), Key::ArrowLeft) if c > 0 => self.nav.focus = Focus::Content(r, c - 1),
            (Focus::Content(r, c), Key::ArrowRight) if c + 1 < rows.get(r).copied().unwrap_or(0) => {
                self.nav.focus = Focus::Content(r, c + 1)
            }
            (Focus::Content(..), Key::Enter | Key::Space) => self.nav.activate = true,
            (Focus::Content(..), Key::BrowserBack | Key::Escape | Key::Backspace) => {
                self.nav.focus = Focus::Tabs;
                self.nav.scroll_top = true;
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------ drawing

    fn draw(&mut self, ui: &mut egui::Ui) {
        self.nav.busy = self.busy.is_some();
        self.nav.rows.clear();
        self.nav.new_row = true;
        let mut actions = Vec::new();

        egui::Panel::top("header")
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin { left: 40, right: 40, top: 22, bottom: 10 }))
            .show_separator_line(false)
            .resizable(false)
            .show(ui, |ui| self.header(ui));

        egui::Panel::bottom("footer")
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin { left: 40, right: 40, top: 8, bottom: 16 }))
            .show_separator_line(false)
            .resizable(false)
            .show(ui, |ui| self.footer(ui));

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin { left: 40, right: 40, top: 6, bottom: 0 }))
            .show(ui, |ui| {
                let mut area = egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
                if std::mem::take(&mut self.nav.scroll_top) {
                    area = area.vertical_scroll_offset(0.0);
                }
                area.show(ui, |ui| {
                        ui.spacing_mut().item_spacing = vec2(12.0, 12.0);
                        let nav = &mut self.nav;
                        let snap = self.snap.as_ref();
                        let connected = self.conn == Conn::Connected;
                        match (self.tab, snap) {
                            (Tab::Overview, _) => overview(ui, nav, &self.conn, snap, &mut actions),
                            (_, Some(s)) if connected => match self.tab {
                                Tab::Bloatware => bloatware(ui, nav, s, &mut self.filter, &mut self.selected, &mut actions),
                                Tab::Privacy => privacy(ui, nav, s, &mut actions),
                                Tab::AdBlocking => ad_blocking(ui, nav, s, &mut actions),
                                Tab::Launcher => launcher_tab(ui, nav, s, &mut actions),
                                Tab::Restore => restore(ui, nav, s, &mut actions),
                                Tab::Overview => unreachable!(),
                            },
                            _ => not_connected(ui, nav, &mut actions),
                        }
                        ui.add_space(30.0);
                    });
            });

        if self.dialog.is_some() {
            self.draw_dialog(ui.ctx());
        }

        // The grid just built is what the next key press moves through.
        self.nav.prev_rows = std::mem::take(&mut self.nav.rows);
        if let Focus::Content(r, c) = self.nav.focus {
            let rows = &self.nav.prev_rows;
            self.nav.focus = if rows.is_empty() {
                Focus::Tabs
            } else {
                let r = r.min(rows.len() - 1);
                Focus::Content(r, c.min(rows[r].saturating_sub(1)))
            };
        }

        for a in actions {
            match a {
                Action::Send(c) => self.send(c),
                Action::Ask(d) => self.dialog = Some(d),
                Action::Tab(t) => {
                    self.tab = t;
                    self.nav.focus = Focus::Content(0, 0);
                    self.nav.scroll_top = true;
                }
            }
        }
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("BlackOut Cleaner").size(30.0).color(Color32::WHITE));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (text, color) = match &self.conn {
                    Conn::Connected => {
                        let model = self.snap.as_ref().map(|s| format!("{} {}", s.device.maker, s.device.model));
                        (format!("Connected{}", model.map(|m| format!(" to {m}")).unwrap_or_default()), GOOD)
                    }
                    Conn::Connecting => ("Connecting...".into(), WARN),
                    Conn::WaitingForApproval => ("Allow the connection on the TV".into(), WARN),
                    Conn::Disconnected => ("Not connected".into(), DIM),
                    Conn::Failed(_) => ("Not connected".into(), DANGER),
                };
                ui.label(RichText::new(text).size(17.0).color(color));
            });
        });
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            for (tab, name) in TABS {
                let selected = self.tab == tab;
                let focused = selected && self.nav.focus == Focus::Tabs;
                let (fill, text) = if focused {
                    (FOCUS, Color32::BLACK)
                } else if selected {
                    (BUTTON, Color32::WHITE)
                } else {
                    (BG, DIM)
                };
                let resp = ui.add(
                    egui::Button::new(RichText::new(name).size(20.0).color(text))
                        .fill(fill)
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(22))
                        .min_size(vec2(150.0, BUTTON_H)),
                );
                if resp.clicked() {
                    self.tab = tab;
                    self.nav.focus = Focus::Tabs;
                    self.nav.scroll_top = true;
                }
            }
        });
    }

    fn footer(&mut self, ui: &mut egui::Ui) {
        if let Some(b) = &self.busy {
            // Dots that step every 0.4 s, instead of a spinner: a spinner redraws the whole
            // screen every frame, which slows a weak TV down while it scans.
            let dots = (ui.input(|i| i.time) / 0.4) as usize % 4;
            let text = format!("{}{}", b.trim_end_matches('.'), ".".repeat(dots));
            ui.label(RichText::new(text).size(18.0).color(WARN));
        } else if let Some((ok, msg)) = &self.result {
            // A long failure list (one line per app) would push the page off the screen;
            // the full text is in the log.
            ui.label(RichText::new(clip_lines(msg, 4)).size(17.0).color(if *ok { GOOD } else { DANGER }));
        }
        ui.add_space(4.0);
        ui.label(
            RichText::new("Arrows move     OK selects     Back goes back").size(15.0).color(DIM),
        );
    }

    fn draw_dialog(&mut self, ctx: &egui::Context) {
        let Some(d) = &mut self.dialog else { return };
        let screen = ctx.content_rect();
        ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::unique("dim")))
            .rect_filled(screen, 0.0, Color32::from_black_alpha(220));
        let mut pressed = None;
        egui::Area::new(egui::Id::unique("dialog"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(Color32::from_rgb(0x18, 0x18, 0x18))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(28)
                    .show(ui, |ui| {
                        ui.set_max_width(720.0);
                        ui.label(RichText::new(&d.title).size(26.0).color(Color32::WHITE));
                        ui.add_space(10.0);
                        // Kept short enough that the buttons below always fit on screen.
                        ui.label(RichText::new(clip_lines(&d.body, 18)).size(18.0).color(TEXT));
                        ui.add_space(18.0);
                        ui.horizontal(|ui| {
                            if draw_button(ui, &d.confirm, d.tone, d.focus == 0, 220.0).clicked() {
                                pressed = Some(0);
                            }
                            if draw_button(ui, "Cancel", Tone::Normal, d.focus == 1, 220.0).clicked() {
                                pressed = Some(1);
                            }
                        });
                    });
            });
        if let Some(p) = pressed {
            d.focus = p;
            self.dialog_key(Key::Enter);
        }
    }
}

impl eframe::App for CleanerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.fit_to_screen(&ctx);
        self.poll_worker();
        self.handle_keys(&ctx);
        self.draw(ui);
        // The worker wakes the UI after every event, so only the busy dots need a timer.
        if self.busy.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(400));
        }
    }
}

fn quit(ctx: &egui::Context) {
    // On Android, ending the process is the reliable way to close a NativeActivity: the
    // next launch starts fresh (winit can't create a second event loop in one process).
    // `std::process::exit` isn't safe here: it runs C `atexit` handlers that destroy
    // mutexes the render thread may still lock, and Android aborts the app. `_exit` ends
    // the process at once; there's nothing unsaved, and the kernel closes the socket.
    #[cfg(target_os = "android")]
    {
        let _ = ctx;
        // SAFETY: `_exit` takes no pointers and never returns; skipping destructors is the point.
        unsafe { libc::_exit(0) };
    }
    #[cfg(not(target_os = "android"))]
    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
}

fn setup_style(ctx: &egui::Context) {
    ctx.all_styles_mut(|style| {
        use egui::{FontId, TextStyle};
        style.text_styles = [
            (TextStyle::Heading, FontId::proportional(28.0)),
            (TextStyle::Body, FontId::proportional(19.0)),
            (TextStyle::Button, FontId::proportional(19.0)),
            (TextStyle::Small, FontId::proportional(15.0)),
            (TextStyle::Monospace, FontId::monospace(16.0)),
        ]
        .into();
        let v = &mut style.visuals;
        v.dark_mode = true;
        v.panel_fill = BG;
        v.window_fill = BG;
        v.extreme_bg_color = BG;
        v.override_text_color = Some(TEXT);
        v.widgets.hovered.weak_bg_fill = v.widgets.inactive.weak_bg_fill;
        v.widgets.hovered.bg_stroke = Stroke::NONE;
        v.widgets.active.bg_stroke = Stroke::NONE;
        style.interaction.selectable_labels = false;
        style.animation_time = 0.0; // no animations, like the launcher
        style.scroll_animation = egui::style::ScrollAnimation::none(); // nor for scrolling
    });
}

// ---------------------------------------------------------------- shared pieces

/// `text` cut to its first `max` lines, saying how many more there were.
fn clip_lines(text: &str, max: usize) -> std::borrow::Cow<'_, str> {
    let total = text.lines().count();
    if total <= max {
        return text.into();
    }
    let kept: Vec<&str> = text.lines().take(max - 1).collect();
    format!("{}\n(and {} more lines)", kept.join("\n"), total - (max - 1)).into()
}

fn heading(ui: &mut egui::Ui, text: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(text).size(24.0).color(Color32::WHITE));
}

fn para(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(17.0).color(DIM));
}

/// A card: text on the left, `buttons` buttons on the right. The closure draws the text
/// and gets the right-hand `ui` for the buttons through `buttons_fn`.
fn card(
    ui: &mut egui::Ui,
    nav: &mut Nav,
    buttons: usize,
    text: impl FnOnce(&mut egui::Ui),
    buttons_fn: impl FnOnce(&mut egui::Ui, &mut Nav),
) {
    nav.row();
    let focused = buttons > 0 && nav.next_row_focused();
    // A button grows to fit its label, so the space the buttons need is only known once
    // they're drawn. Each card remembers last frame's width (egui's temporary memory,
    // keyed by the card's place on the page) and reserves that; until then it guesses
    // one standard button each.
    let width_id = ui.next_auto_id().with("card-buttons");
    let spacing = ui.spacing().item_spacing.x;
    let guess = buttons as f32 * (BUTTON_W + spacing);
    let reserved = ui.ctx().data(|d| d.get_temp::<f32>(width_id)).unwrap_or(guess);
    egui::Frame::new()
        .fill(CARD)
        .stroke(if focused { Stroke::new(2.0, Color32::from_gray(0x70)) } else { Stroke::new(2.0, CARD) })
        .corner_radius(CornerRadius::same(12))
        .inner_margin(16)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let text_w = (ui.available_width() - reserved - spacing).max(200.0);
                ui.allocate_ui_with_layout(vec2(text_w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(text_w);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    text(ui);
                });
                if buttons > 0 {
                    let used = ui
                        .with_layout(Layout::left_to_right(Align::Center), |ui| buttons_fn(ui, nav))
                        .response
                        .rect
                        .width()
                        + spacing;
                    if (used - reserved).abs() > 0.5 {
                        // Draw once more straight away with the right space. (Not
                        // request_discard: that reruns the whole frame, and a remote key
                        // press could then be handled twice.)
                        ui.ctx().data_mut(|d| d.insert_temp(width_id, used));
                        ui.ctx().request_repaint();
                    }
                }
            });
        });
}

fn status_color(status: Status) -> Color32 {
    match status {
        Status::Good => GOOD,
        Status::Concern => WARN,
        Status::Info => DIM,
    }
}

/// A small filled circle. Drawn rather than typed: egui's built-in fonts have no "●".
fn dot(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 6.0, color);
}

fn mb(kb: u64) -> String {
    format!("{:.0} MB", kb as f64 / 1024.0)
}

fn not_connected(ui: &mut egui::Ui, nav: &mut Nav, actions: &mut Vec<Action>) {
    heading(ui, "Not connected yet");
    para(ui, "Connect to the TV first (see Overview).");
    nav.row();
    if nav.button(ui, "Connect", Tone::Normal) {
        actions.push(Action::Send(Cmd::Connect));
    }
}

// ---------------------------------------------------------------- Overview

fn overview(ui: &mut egui::Ui, nav: &mut Nav, conn: &Conn, snap: Option<&Snapshot>, actions: &mut Vec<Action>) {
    match (conn, snap) {
        (Conn::Connected, Some(s)) => overview_connected(ui, nav, s, actions),
        (Conn::WaitingForApproval, _) => {
            heading(ui, "Look at your TV");
            para(ui, "It's asking \"Allow USB debugging?\" for BlackOut Cleaner.");
            para(ui, "1.  Tick \"Always allow from this computer\", so it doesn't ask every time.");
            para(ui, "2.  Choose Allow.");
        }
        (Conn::Connecting, _) | (Conn::Connected, None) => {
            heading(ui, "Connecting to the TV...");
        }
        _ => {
            heading(ui, "Set up (once)");
            para(ui, "BlackOut Cleaner changes the TV through its own debugging connection, the same way a PC \
                      with ADB would. Android doesn't let ordinary apps remove apps or change these settings.");
            ui.add_space(4.0);
            for step in [
                "1.  Settings > System > About: select \"Android TV OS build\" 7 times, until it says you're a developer.",
                "2.  Settings > System > Developer options: turn on USB debugging and Network debugging \
                 (on some TVs called \"ADB debugging\" or \"ADB over network\").",
                "3.  Come back here and choose Connect.",
                "4.  The TV asks \"Allow USB debugging?\": tick \"Always allow\", then Allow.",
            ] {
                ui.label(RichText::new(step).size(18.0).color(TEXT));
            }
            para(ui, "If your TV only has \"Wireless debugging\" (with a pairing code), run `adb tcpip 5555` \
                      once from a PC; it lasts until the TV restarts.");
            nav.row();
            if nav.button(ui, "Connect", Tone::Normal) {
                actions.push(Action::Send(Cmd::Connect));
            }
        }
    }
}

fn overview_connected(ui: &mut egui::Ui, nav: &mut Nav, s: &Snapshot, actions: &mut Vec<Action>) {
    let rec: Vec<&App> = s.bloat_installed(Verdict::Recommended).collect();
    let opt = s.bloat_installed(Verdict::Optional).count();
    let sus = s.bloat_installed(Verdict::Suspected).count();
    let bloat_ram: u64 = s
        .apps
        .iter()
        .filter(|a| matches!(a.verdict, Verdict::Recommended | Verdict::Optional | Verdict::Suspected))
        .map(|a| a.rss_kb)
        .sum();
    let removed = s.apps.iter().filter(|a| restorable(a)).count();

    heading(ui, &format!("{} {} · Android {}", s.device.maker, s.device.model, s.device.android));
    para(ui, &format!("Scanned {} packages, including system ones.", s.apps.len()));

    let lines = [
        (
            Tab::Bloatware,
            "Bloatware",
            format!(
                "{} recommended, {} optional and {} suspected to remove. Using {} of memory right now.",
                rec.len(), opt, sus, mb(bloat_ram)
            ),
            !rec.is_empty(),
        ),
        (Tab::Privacy, "Privacy", format!("{} thing(s) to look at.", s.concerns()), s.concerns() > 0),
        (
            Tab::AdBlocking,
            "Ad blocking",
            match s.dns.provider() {
                Some(p) => format!("On, with {}.", p.name),
                None => match s.dns.active_host() {
                    Some(h) => format!("Private DNS set to {h}."),
                    None => "Off.".into(),
                },
            },
            s.dns.active_host().is_none(),
        ),
        (
            Tab::Launcher,
            "Launcher",
            if s.launcher.active() {
                "BlackOut Launcher is your home screen.".into()
            } else {
                "Google TV's home screen, with its ads and recommendations.".into()
            },
            false,
        ),
        (Tab::Restore, "Restore", format!("{removed} app(s) removed or disabled; each can come back."), false),
    ];
    // Each card can be focused and opens its tab, so the remote can move (and scroll)
    // through the whole page, not just the buttons at the bottom.
    for (tab, title, text, warn) in lines {
        card(
            ui,
            nav,
            1,
            |ui| {
                ui.horizontal(|ui| {
                    dot(ui, if warn { WARN } else { GOOD });
                    ui.label(RichText::new(title).size(20.0).color(Color32::WHITE));
                });
                ui.label(RichText::new(text).size(17.0).color(DIM));
            },
            |ui, nav| {
                if nav.nav_button(ui, "Open") {
                    actions.push(Action::Tab(tab));
                }
            },
        );
    }

    nav.row();
    ui.horizontal(|ui| {
        if !rec.is_empty()
            && nav.button_sized(ui, &format!("Remove {} recommended", rec.len()), Tone::Danger, 300.0)
        {
            actions.push(Action::Ask(remove_many_dialog(&rec)));
        }
        if nav.button(ui, "Scan again", Tone::Normal) {
            actions.push(Action::Send(Cmd::Scan));
        }
    });
}

// ---------------------------------------------------------------- Bloatware

fn bloatware(
    ui: &mut egui::Ui,
    nav: &mut Nav,
    s: &Snapshot,
    filter: &mut Filter,
    selected: &mut BTreeSet<String>,
    actions: &mut Vec<Action>,
) {
    let count = |v: Verdict| s.apps.iter().filter(|a| a.verdict == v && a.state != AppState::Removed).count();
    nav.row();
    ui.horizontal(|ui| {
        for (f, label) in [
            (Filter::Recommended, format!("Recommended ({})", count(Verdict::Recommended))),
            (Filter::Optional, format!("Optional ({})", count(Verdict::Optional))),
            (Filter::Suspected, format!("Suspected ({})", count(Verdict::Suspected))),
            (Filter::All, format!("All apps ({})", s.apps.len())),
        ] {
            let label = if *filter == f { format!("[ {label} ]") } else { label };
            if nav.button_sized(ui, &label, Tone::Normal, 270.0) {
                *filter = f;
            }
        }
    });
    para(ui, match filter {
        Filter::Recommended => "Known bloat and tracking. Nothing you'd miss.",
        Filter::Optional => "Each one removes a feature. Read the note before removing.",
        Filter::Suspected => "Not in the known list, but the name suggests ads, tracking or demo content. Check before removing.",
        Filter::All => "Every package on the TV. Protected ones (needed for the TV to work) can't be removed here.",
    });

    let apps: Vec<&App> = s
        .apps
        .iter()
        .filter(|a| match filter {
            Filter::Recommended => a.verdict == Verdict::Recommended && a.state != AppState::Removed,
            Filter::Optional => a.verdict == Verdict::Optional && a.state != AppState::Removed,
            Filter::Suspected => a.verdict == Verdict::Suspected && a.state != AppState::Removed,
            Filter::All => true,
        })
        .collect();

    // Tick apps, then remove or disable them all in one go: one action and one rescan,
    // instead of a full rescan after every single app.
    let selectable: Vec<&App> = apps.iter().copied().filter(|a| can_tick(a)).collect();
    let picked: Vec<&App> = s.apps.iter().filter(|a| selected.contains(&a.package) && can_tick(a)).collect();
    let to_disable: Vec<&App> = picked.iter().copied().filter(|a| a.state == AppState::Installed).collect();
    if !selectable.is_empty() || !picked.is_empty() {
        nav.row();
        ui.horizontal(|ui| {
            let all_ticked = !selectable.is_empty() && selectable.iter().all(|a| selected.contains(&a.package));
            if !selectable.is_empty() && nav.button(ui, if all_ticked { "Untick all" } else { "Tick all" }, Tone::Normal) {
                for a in &selectable {
                    if all_ticked {
                        selected.remove(&a.package);
                    } else {
                        selected.insert(a.package.clone());
                    }
                }
            }
            if !picked.is_empty() {
                if nav.button_sized(ui, &format!("Remove selected ({})", picked.len()), Tone::Danger, 260.0) {
                    actions.push(Action::Ask(remove_many_dialog(&picked)));
                }
                if !to_disable.is_empty()
                    && nav.button_sized(ui, &format!("Disable selected ({})", to_disable.len()), Tone::Normal, 260.0)
                {
                    actions.push(Action::Ask(disable_many_dialog(&to_disable)));
                }
                if nav.button(ui, "Clear ticks", Tone::Normal) {
                    selected.clear();
                }
            }
        });
        if !picked.is_empty() {
            para(ui, &format!("{} app(s) ticked, across all lists.", picked.len()));
        }
    }

    if apps.is_empty() {
        para(ui, "Nothing here.");
    }
    for app in apps {
        app_card(ui, nav, app, selected, actions);
    }
}

/// Apps that can be ticked for a batch remove or disable.
fn can_tick(app: &App) -> bool {
    app.removable() && app.state != AppState::Removed
}

fn app_card(ui: &mut egui::Ui, nav: &mut Nav, app: &App, selected: &mut BTreeSet<String>, actions: &mut Vec<Action>) {
    let tick = can_tick(app);
    let buttons = match app.state {
        // Protected apps get one button that does nothing: the remote moves (and so
        // scrolls) only between buttons, and they're sorted last, so without one the
        // list would stop above them.
        _ if !app.removable() => 1,
        AppState::Removed => 1,
        _ => 3,
    };
    card(
        ui,
        nav,
        buttons,
        |ui| {
            ui.label(RichText::new(app.name()).size(20.0).color(Color32::WHITE));
            let mut tags = vec![app.verdict.label().to_string()];
            if let Some(k) = app.kind() {
                tags.push(k.label().into());
            }
            tags.push(match app.state {
                AppState::Installed => "installed".into(),
                AppState::Disabled => "disabled".into(),
                AppState::Removed => "removed".into(),
            });
            tags.push(if app.system { "came with the TV".into() } else { "you installed".into() });
            if app.rss_kb > 0 {
                tags.push(format!("using {}", mb(app.rss_kb)));
            }
            ui.label(RichText::new(format!("{}  ·  {}", app.package, tags.join(" · "))).size(15.0).color(DIM));
            ui.label(RichText::new(app.about).size(16.0).color(TEXT));
        },
        |ui, nav| {
            if tick {
                let on = selected.contains(&app.package);
                if nav.toggle(ui, on) {
                    if on {
                        selected.remove(&app.package);
                    } else {
                        selected.insert(app.package.clone());
                    }
                }
            }
            if !app.removable() {
                nav.button(ui, "Kept", Tone::Normal);
                return;
            }
            match app.state {
                AppState::Removed => {
                    if nav.button(ui, "Restore", Tone::Normal) {
                        actions.push(restore_action(app));
                    }
                }
                AppState::Disabled => {
                    if nav.button(ui, "Enable", Tone::Normal) {
                        actions.push(restore_action(app));
                    }
                    if nav.button(ui, "Remove", Tone::Danger) {
                        actions.push(Action::Ask(remove_dialog(app)));
                    }
                }
                AppState::Installed => {
                    if nav.button(ui, "Remove", Tone::Danger) {
                        actions.push(Action::Ask(remove_dialog(app)));
                    }
                    if nav.button(ui, "Disable", Tone::Normal) {
                        actions.push(Action::Ask(disable_dialog(app)));
                    }
                }
            }
        },
    );
}

fn removal_note(app: &App) -> &'static str {
    if app.system {
        "It's uninstalled for this TV's user. The factory copy stays in the TV's read-only system \
         storage (Android can't delete it without rooting), so the Restore tab or a factory reset brings it back."
    } else {
        "You installed this app, so it's uninstalled completely. To get it back, install it again from the Play Store."
    }
}

fn caution(app: &App) -> &'static str {
    match app.verdict {
        Verdict::Unknown | Verdict::Suspected => {
            "\n\nCareful: this app isn't in BlackOut Cleaner's list of known bloat. Only remove it if you know what it is."
        }
        _ => "",
    }
}

fn remove_dialog(app: &App) -> Dialog {
    let note = format!("{}\n\n", app.about);
    Dialog::new(
        format!("Remove {}?", app.name()),
        format!("{}\n\n{note}{}{}", app.package, removal_note(app), caution(app)),
        "Remove",
        Tone::Danger,
        vec![Cmd::Run { label: format!("Removing {}", app.name()), commands: scan::remove_commands(app) }],
    )
}

fn disable_dialog(app: &App) -> Dialog {
    Dialog::new(
        format!("Disable {}?", app.name()),
        format!(
            "{}\n\nDisabling stops it and hides it, but leaves it installed. It's the gentlest option, \
             and the Restore tab turns it back on.{}",
            app.package,
            caution(app)
        ),
        "Disable",
        Tone::Normal,
        vec![Cmd::Run { label: format!("Disabling {}", app.name()), commands: scan::disable_commands(app) }],
    )
}

/// "-  Name  (package)" lines, at most a screenful.
fn app_list(apps: &[&App]) -> String {
    const MAX: usize = 10;
    let mut lines: Vec<String> = apps.iter().take(MAX).map(|a| format!("-  {}  ({})", a.name(), a.package)).collect();
    if apps.len() > MAX {
        lines.push(format!("   and {} more", apps.len() - MAX));
    }
    lines.join("\n")
}

fn remove_many_dialog(apps: &[&App]) -> Dialog {
    let commands: Vec<String> = apps.iter().flat_map(|a| scan::remove_commands(a)).collect();
    let caution = if apps.iter().any(|a| matches!(a.verdict, Verdict::Unknown | Verdict::Suspected)) {
        "\n\nCareful: some of these aren't in BlackOut Cleaner's list of known bloat."
    } else {
        ""
    };
    Dialog::new(
        format!("Remove {} apps?", apps.len()),
        format!(
            "{}\n\nApps that came with the TV are uninstalled for its user and can be brought back from the Restore tab.{caution}",
            app_list(apps)
        ),
        "Remove all",
        Tone::Danger,
        vec![Cmd::Run { label: format!("Removing {} apps", apps.len()), commands }],
    )
}

fn disable_many_dialog(apps: &[&App]) -> Dialog {
    let commands: Vec<String> = apps.iter().flat_map(|a| scan::disable_commands(a)).collect();
    let mut d = Dialog::new(
        format!("Disable {} apps?", apps.len()),
        format!(
            "{}\n\nDisabled apps stay installed but can't run. The Restore tab turns them back on.",
            app_list(apps)
        ),
        "Disable all",
        Tone::Normal,
        vec![Cmd::Run { label: format!("Disabling {} apps", apps.len()), commands }],
    );
    // Disabled apps can still be ticked (to remove them next), so untick them here.
    d.untick = apps.iter().map(|a| a.package.clone()).collect();
    d
}

fn restore_action(app: &App) -> Action {
    Action::Send(Cmd::Run { label: format!("Restoring {}", app.name()), commands: scan::restore_commands(app) })
}

// ---------------------------------------------------------------- Privacy

fn privacy(ui: &mut egui::Ui, nav: &mut Nav, s: &Snapshot, actions: &mut Vec<Action>) {
    para(ui, "What on this TV can watch, listen or report back, and how to turn it off.");
    let mut sections: Vec<&str> = Vec::new();
    for c in &s.checks {
        if !sections.contains(&c.section) {
            sections.push(c.section);
        }
    }
    for section in sections {
        heading(ui, section);
        for check in s.checks.iter().filter(|c| c.section == section) {
            check_card(ui, nav, check, actions);
        }
    }
}

fn check_card(ui: &mut egui::Ui, nav: &mut Nav, check: &Check, actions: &mut Vec<Action>) {
    card(
        ui,
        nav,
        check.fixes.len(),
        |ui| {
            ui.horizontal(|ui| {
                dot(ui, status_color(check.status));
                ui.label(RichText::new(&check.title).size(19.0).color(Color32::WHITE));
            });
            ui.label(RichText::new(&check.detail).size(16.0).color(DIM));
        },
        |ui, nav| {
            for fix in &check.fixes {
                let tone = if fix.confirm.is_some() { Tone::Danger } else { Tone::Normal };
                if nav.button(ui, &fix.label, tone) {
                    // "Wi-Fi scanning while Wi-Fi is off: on" -> "Wi-Fi scanning while Wi-Fi is off"
                    let topic = check.title.trim_end_matches(": on").trim_end_matches(": off");
                    let label = format!("{topic} - {}", fix.label.to_lowercase());
                    let cmd = if fix.opens_screen {
                        Cmd::Open { label: fix.label.clone(), command: fix.commands.join("; ") }
                    } else {
                        Cmd::Run { label, commands: fix.commands.clone() }
                    };
                    actions.push(match &fix.confirm {
                        Some(text) => Action::Ask(Dialog::new(fix.label.clone(), text.clone(), &fix.label, tone, vec![cmd])),
                        None => Action::Send(cmd),
                    });
                }
            }
        },
    );
}

// ---------------------------------------------------------------- Ad blocking

fn ad_blocking(ui: &mut egui::Ui, nav: &mut Nav, s: &Snapshot, actions: &mut Vec<Action>) {
    let active = s.dns.active_host();
    heading(ui, match s.dns.provider() {
        Some(p) => format!("Ad blocking is on: {}", p.name),
        None => match active {
            Some(h) => format!("Private DNS is set to {h}"),
            None => "Ad blocking is off".into(),
        },
    }
    .as_str());
    para(ui, "Blocks ad and tracking servers for every app on the TV through encrypted Private DNS. \
              Nothing runs in the background. It can't block ads that come from the same server as the \
              video (YouTube's), or apps that bring their own DNS.");

    nav.row();
    ui.horizontal(|ui| {
        if nav.button(ui, "Test blocking", Tone::Normal) {
            actions.push(Action::Send(Cmd::TestDns));
        }
        if active.is_some() && nav.button(ui, "Turn off", Tone::Danger) {
            actions.push(Action::Send(Cmd::DnsOff));
        }
    });

    heading(ui, "Choose a blocker");
    for p in dns::PROVIDERS {
        let in_use = active == Some(p.host);
        card(
            ui,
            nav,
            usize::from(!in_use),
            |ui| {
                ui.horizontal(|ui| {
                    if in_use {
                        dot(ui, GOOD);
                    }
                    ui.label(RichText::new(p.name).size(20.0).color(Color32::WHITE));
                    ui.label(RichText::new(p.host).size(15.0).color(DIM));
                });
                ui.label(RichText::new(p.blocks).size(16.0).color(DIM));
            },
            |ui, nav| {
                if nav.button(ui, "Use this", Tone::Normal) {
                    actions.push(Action::Send(Cmd::SetDns(p.host)));
                }
            },
        );
    }
    para(ui, "After switching, BlackOut Cleaner checks that websites still load. If the network blocks \
              encrypted DNS, it puts the old setting back by itself.");
}

// ---------------------------------------------------------------- Launcher

fn launcher_tab(ui: &mut egui::Ui, nav: &mut Nav, s: &Snapshot, actions: &mut Vec<Action>) {
    let l = &s.launcher;
    heading(ui, "BlackOut Launcher");
    para(ui, "A tiny pure-black home screen for OLED TVs: date and time at the top and your apps in one row. \
              No ads, recommendations or animations. About 55 MB of memory, against 130-150 MB for heavier launchers.");
    para(ui, "It shows the Play Store, SmartTube, Stremio and BlackOut Cleaner when they're installed.");

    let status = if l.active() {
        format!("Installed{} and set as your home screen.", l.version.as_ref().map(|v| format!(" (version {v})")).unwrap_or_default())
    } else if l.installed {
        "Installed, but its Home-button service is off, so Home still goes to Google TV.".into()
    } else {
        "Not installed.".into()
    };
    card(ui, nav, 0, |ui| {
        ui.horizontal(|ui| {
            dot(ui, if l.active() { GOOD } else { DIM });
            ui.label(RichText::new(status).size(19.0).color(Color32::WHITE));
        });
    }, |_, _| {});

    nav.row();
    ui.horizontal(|ui| {
        {
            let label = if !l.installed {
                "Install BlackOut Launcher"
            } else if !l.active() {
                "Make it my home screen"
            } else {
                "Reinstall / update"
            };
            if nav.button_sized(ui, label, Tone::Normal, 330.0) {
                let mut body = String::from(
                    "This installs BlackOut Launcher, makes it the Home app and turns on its Home-button service.\n\n\
                     Google TV sends the Home button to its own launcher, so BlackOut watches for Google TV's home \
                     screen and replaces it straight away (it may flash for a moment). Google TV's launcher stays \
                     installed, so the remote's Settings button keeps working.\n\n\
                     BlackOut Launcher opens as soon as it's set up. BlackOut Cleaner is in its row of apps.",
                );
                if !l.competing_services.is_empty() {
                    body.push_str(&format!(
                        "\n\nOnly one app can catch the Home button. These will be turned off:\n{}",
                        l.competing_services.join("\n")
                    ));
                }
                actions.push(Action::Ask(Dialog::new(
                    "Replace your home screen?",
                    body,
                    "Install",
                    Tone::Normal,
                    vec![Cmd::InstallLauncher],
                )));
            }
        }
        if l.installed && nav.button(ui, "Open it", Tone::Normal) {
            actions.push(Action::Send(Cmd::OpenLauncher));
        }
    });

    if l.installed {
        heading(ui, "Screensaver");
        card(
            ui,
            nav,
            1,
            |ui| {
                ui.label(RichText::new(if l.screensaver_on { "BlackOut screensaver: on" } else { "BlackOut screensaver: off" }).size(19.0).color(Color32::WHITE));
                ui.label(
                    RichText::new("A plain black screen: OLED pixels switch off. (A launcher you built with your own picture shows that picture instead.)")
                        .size(16.0)
                        .color(DIM),
                );
            },
            |ui, nav| {
                if nav.button(ui, if l.screensaver_on { "Turn off" } else { "Turn on" }, Tone::Normal) {
                    actions.push(Action::Send(Cmd::LauncherScreensaver(!l.screensaver_on)));
                }
            },
        );
        heading(ui, "Go back to Google TV");
        nav.row();
        if nav.button_sized(ui, "Remove BlackOut Launcher", Tone::Danger, 330.0) {
            actions.push(Action::Ask(Dialog::new(
                "Remove BlackOut Launcher?",
                "Its Home-button service is turned off and it's uninstalled. Google TV's own home screen comes back straight away.",
                "Remove",
                Tone::Danger,
                vec![Cmd::RemoveLauncher],
            )));
        }
    }
}

// ---------------------------------------------------------------- Restore

/// Removed or disabled apps that came with the TV: what the Restore tab lists.
fn restorable(app: &App) -> bool {
    app.system && app.state != AppState::Installed
}

fn restore(ui: &mut egui::Ui, nav: &mut Nav, s: &Snapshot, actions: &mut Vec<Action>) {
    let apps: Vec<&App> = s.apps.iter().filter(|a| restorable(a)).collect();
    para(ui, "Apps that came with the TV and were removed or disabled, by this app or any other way. \
              Restoring puts back the factory version; updates come back from the Play Store.");
    if apps.is_empty() {
        para(ui, "Nothing to restore.");
        return;
    }
    nav.row();
    if nav.button_sized(ui, &format!("Restore all ({})", apps.len()), Tone::Normal, 300.0) {
        let commands: Vec<String> = apps.iter().flat_map(|a| scan::restore_commands(a)).collect();
        actions.push(Action::Ask(Dialog::new(
            format!("Restore {} apps?", apps.len()),
            app_list(&apps),
            "Restore all",
            Tone::Normal,
            vec![Cmd::Run { label: format!("Restoring {} apps", apps.len()), commands }],
        )));
    }
    for app in apps {
        card(
            ui,
            nav,
            1,
            |ui| {
                ui.label(RichText::new(app.name()).size(20.0).color(Color32::WHITE));
                ui.label(
                    RichText::new(format!(
                        "{}  ·  {}",
                        app.package,
                        if app.state == AppState::Removed { "removed" } else { "disabled" }
                    ))
                    .size(15.0)
                    .color(DIM),
                );
            },
            |ui, nav| {
                if nav.button(ui, "Restore", Tone::Normal) {
                    actions.push(restore_action(app));
                }
            },
        );
    }
}

