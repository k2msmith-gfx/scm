//! **The standalone program's window-free half** (docs/editor-crate-plan.md,
//! E4): its three panes and where they are, which one has the keyboard, and
//! drawing them into a framebuffer. `bin/edit.rs` is the window around it,
//! and `scm_binding::standalone` the Scheme session; this module names
//! neither winit nor the VM, so a test drives it with no window at all.
//!
//! The layout is fixed — the editor over the bottom PANEL over a minibuffer
//! — and the panel shows a terminal or the REPL (the transcript with a
//! prompt), never both, or is hidden: the two icons at the strip's right end
//! choose, as the modeler's dock toggles do. Two columns stand beside
//! them: the file tree on the left and the AGENT's conversation on the
//! right (docs/agent-panel-plan.md, A3), each with an icon of its own.
//! rather than the modeler's docking `panes.rs`, which is tangled with its
//! 3D panes. A shared layout is extracted only if the two start to
//! duplicate each other.

use std::cell::RefCell;

use crate::framebuffer::{Framebuffer, Rect};
use crate::theme::Theme;
use crate::{editorpane, textpane};

/// The panes, by id. The shell asks for them by key through `*pane-id*`.
pub const EDITOR: u32 = 1;
pub const TRANSCRIPT: u32 = 2;
pub const MINIBUFFER: u32 = 3;
/// The file tree, a column on the left (`17-files.scm`).
pub const FILES: u32 = 4;
/// The agent's conversation, a column on the right (`25-agent.scm`).
pub const AGENT: u32 = 5;

/// Every pane, in the order they are drawn.
const PANES: [u32; 5] = [EDITOR, TRANSCRIPT, MINIBUFFER, FILES, AGENT];

/// What the bottom panel shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Panel {
    Terminal,
    Repl,
}

/// A strip icon: the file tree's, one of the bottom panel's two, the
/// agent's, or the mark that says suggestions are on (28-suggest).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Files,
    Repl,
    Terminal,
    Agent,
    Suggest,
}

/// The strip's icons, left to right.
const ICONS: [Icon; 5] = [Icon::Files, Icon::Repl, Icon::Terminal, Icon::Agent, Icon::Suggest];

/// A draggable edge: the bar between the editor and the panel, the edge
/// between the file tree and the editor, or the one between the editor and
/// the agent.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Divider {
    Panel,
    Files,
    Agent,
}

/// The file tree's share of the window's width, while it shows.
const FILES_SHARE: f32 = 0.2;

/// The agent's share of the window's width, while it shows: room for a
/// reply's prose beside the source it is about.
const AGENT_SHARE: f32 = 0.3;

/// The minibuffer's text size, as a share of the panes'.
const MINI_SHARE: f32 = 0.88;

/// The panel's share of the height under the editor.
const TRANSCRIPT_SHARE: f32 = 0.25;

struct State {
    /// The window, in physical pixels, and the logical-to-physical scale.
    size: (u32, u32),
    scale: f32,
    rects: [Rect; 5],
    focused: u32,
    typing: Option<u32>,
    dirty: bool,
    quit: bool,
    pie_delay_ms: u64,
    /// What the bottom panel shows, or `None` when it is hidden and the
    /// editor has the height.
    panel: Option<Panel>,
    /// Where the strip's icons were last drawn, for the click.
    icons: [(Icon, Rect); 5],
    /// Suggestions as you type are on (the shell's word: `%suggest-mark`).
    suggest: bool,
    /// The icon the pointer is over, whose tip shows above it.
    hover: Option<Icon>,
    /// The panel's share of the height above the minibuffer, which dragging
    /// the divider sets.
    share: f32,
    /// Whether the file tree shows, and its share of the width.
    files: bool,
    files_share: f32,
    /// Whether the agent's column shows, and its share of the width.
    agent: bool,
    agent_share: f32,
    /// The colours, which `set-color` writes (host/themes.scm).
    theme: Theme,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State {
        size: (0, 0),
        scale: 1.0,
        rects: [Rect::default(); 5],
        focused: EDITOR,
        typing: None,
        dirty: true,
        quit: false,
        pie_delay_ms: 200,
        // Hidden at startup: the editor has the height until the panel is
        // asked for (an icon, C-c C-z, running a file).
        panel: None,
        icons: ICONS.map(|i| (i, Rect::default())),
        suggest: false,
        hover: None,
        share: TRANSCRIPT_SHARE,
        files: true,
        files_share: FILES_SHARE,
        // Hidden until asked for (its icon, M-a): no `claude` starts, and
        // the editor has the width.
        agent: false,
        agent_share: AGENT_SHARE,
        theme: Theme::default(),
    });
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

/// The widget's host: answers from [`STATE`].
#[cfg_attr(test, allow(dead_code))]
struct AppHost;

impl crate::host::Host for AppHost {
    fn mark_dirty(&self) {
        mark_dirty();
    }
    fn mark_dirty_ui(&self) {
        mark_dirty();
    }
    fn rect(&self, pane: u32) -> Option<Rect> {
        rect(pane)
    }
    fn ui_scale(&self) -> f32 {
        with(|s| s.scale)
    }
    fn typing(&self) -> Option<u32> {
        typing()
    }
    fn window(&self) -> (u32, u32) {
        with(|s| s.size)
    }
    /// The minibuffer reads a little smaller than the panes, as the
    /// modeler's strip does: MINI_SHARE of the text (a touch above the
    /// modeline's 0.8 — Kevin, 2026-11-13). (The widget draws a strip
    /// pane's mono at 0.94 of this, to sit level with a status label beside
    /// it; the division undoes that.)
    fn strip_font_px(&self, pane: u32) -> Option<f32> {
        (pane == MINIBUFFER).then(|| textpane::font_px() * MINI_SHARE / 0.94)
    }
    fn theme(&self) -> Theme {
        with(|s| s.theme)
    }
}

/// Set a colour slot by its Scheme name; false for a name that is not one.
pub fn set_color(name: &str, value: u32) -> bool {
    let set = with(|s| s.theme.slot_mut(name).map(|slot| *slot = value & 0x00ff_ffff).is_some());
    if set {
        mark_dirty();
    }
    set
}

/// A colour slot's value by its Scheme name.
pub fn color(name: &str) -> Option<u32> {
    with(|s| s.theme.slot_mut(name).copied())
}

/// Make this program the widget's host. Once, before anything draws.
///
/// Not under `cargo test`: the host is PROCESS-wide, and the widget's own
/// tests, on other threads of the same process, answer through the test
/// host (`host::testing`) — installing this one mid-run took it from under
/// them. The standalone's tests read `app`'s state directly instead.
pub fn install_host() {
    #[cfg(not(test))]
    crate::host::install(&AppHost);
}

/// Lay the panes out in a `w`×`h` window at `scale`: the minibuffer one
/// text row high across the bottom; above it the file tree (when shown) a
/// column on the left and the agent (when shown) a column on the right, and
/// between them the panel (when shown) under the editor.
pub fn resize(w: u32, h: u32, scale: f32) {
    // The minibuffer's strip at its own text size (`strip_font_px`).
    let row = (crate::text::mono_metrics(textpane::font_px() * MINI_SHARE * scale).1 + 10.0 * scale).ceil() as u32;
    let mini = row.min(h);
    let above = h - mini;
    let (shown, share, files, files_share) = with(|s| (s.panel.is_some(), s.share, s.files, s.files_share));
    let (agent, agent_share) = with(|s| (s.agent, s.agent_share));
    let transcript = if shown { (above as f32 * share).round() as u32 } else { 0 };
    let editor = above - transcript;
    let left = if files { (w as f32 * files_share).round() as u32 } else { 0 };
    let agent_w = if agent { ((w as f32 * agent_share).round() as u32).min(w - left) } else { 0 };
    let right = w - left - agent_w;
    with(|s| {
        s.size = (w, h);
        s.scale = scale;
        s.rects = [
            Rect { x: left, y: 0, w: right, h: editor },
            Rect { x: left, y: editor, w: right, h: transcript },
            // Short of the strip's icons, which are drawn over its right end.
            Rect { x: 0, y: above, w: w.saturating_sub(icons_width(scale)).max(w.min(40)), h: mini },
            Rect { x: 0, y: 0, w: left, h: above },
            Rect { x: left + right, y: 0, w: agent_w, h: above },
        ];
        s.dirty = true;
    });
    // Under cargo test the program's host is not installed (install_host),
    // so the widget asks the TEST host: give it this layout, or a popup
    // lands at a zero-size window's corner and a pane cannot find its rows.
    #[cfg(test)]
    {
        crate::host::testing::set_window(w, h);
        for id in PANES {
            match rect(id) {
                Some(r) => crate::host::testing::set_rect(id, r),
                None => crate::host::testing::clear_rect(id),
            }
        }
    }
}

/// The window's size in pixels, as last laid out.
pub fn window_size() -> (u32, u32) {
    with(|s| s.size)
}

/// The window as it would be drawn now, saved as a PNG at half its size
/// (a theme's picture on the themes page, `view-themes`).
pub fn snapshot(path: &std::path::Path) -> Result<(), String> {
    let (w, h) = window_size();
    if w < 2 || h < 2 {
        return Err("no window to draw".into());
    }
    let mut fb = Framebuffer::new(w, h);
    draw(&mut fb);
    let mut img = image::RgbImage::new(w, h);
    for (i, px) in fb.pixels.iter().enumerate() {
        img.put_pixel(i as u32 % w, i as u32 / w, image::Rgb([(px >> 16) as u8, (px >> 8) as u8, *px as u8]));
    }
    let small = image::imageops::resize(&img, w / 2, h / 2, image::imageops::FilterType::Triangle);
    small.save(path).map_err(|e| e.to_string())
}

pub fn rect(id: u32) -> Option<Rect> {
    let i = (id as usize).checked_sub(1)?;
    with(|s| s.rects.get(i).copied()).filter(|r| r.h > 0 && r.w > 0)
}

/// What a pane is, as `%pane-at` names it: "editor", "term" for the panel
/// while it shows a terminal, or "text" for the REPL's transcript, the
/// minibuffer, the file tree or the agent.
pub fn kind_name(id: u32) -> Option<&'static str> {
    match id {
        EDITOR => Some("editor"),
        TRANSCRIPT if terminal_showing() => Some("term"),
        TRANSCRIPT | MINIBUFFER | FILES | AGENT => Some("text"),
        _ => None,
    }
}

/// The pane under a window point.
pub fn pane_at(x: f64, y: f64) -> Option<u32> {
    PANES.into_iter().find(|&id| {
        rect(id).is_some_and(|r| {
            x >= r.x as f64 && y >= r.y as f64 && x < (r.x + r.w) as f64 && y < (r.y + r.h) as f64
        })
    })
}

pub fn focused() -> u32 {
    with(|s| s.focused)
}

pub fn focus(id: u32) {
    if kind_name(id).is_some() {
        with(|s| {
            s.focused = id;
            s.dirty = true;
        });
    }
}

pub fn typing() -> Option<u32> {
    with(|s| s.typing)
}

/// Give `id` the keyboard, and the focus with it — as the modeler's
/// `panes::hold_typing` does: the keymap reads the FOCUSED pane's local map,
/// so a prompt that held the keyboard without the focus never got its own
/// backspace or C-g, nor drew its cursor. A text pane shows its cursor while
/// it holds the keyboard.
pub fn hold_typing(id: u32) {
    focus(id);
    if let Some(old) = typing() {
        textpane::set_active(old, false);
    }
    if kind_name(id) == Some("text") {
        textpane::set_active(id, true);
    }
    with(|s| {
        s.typing = Some(id);
        s.dirty = true;
    });
}

pub fn release_typing() {
    if let Some(old) = typing() {
        textpane::set_active(old, false);
    }
    with(|s| {
        s.typing = None;
        s.dirty = true;
    });
}

pub fn mark_dirty() {
    with(|s| s.dirty = true);
}

/// Whether anything changed since the last call — the window redraws then.
pub fn take_dirty() -> bool {
    with(|s| std::mem::replace(&mut s.dirty, false))
}

/// `C-x C-c` asks; the window loop reads it.
pub fn request_quit() {
    with(|s| s.quit = true);
}

pub fn quit_requested() -> bool {
    with(|s| s.quit)
}

/// The marking menu's rehearsal delay, which the shell sets.
pub fn set_pie_delay(ms: u64) {
    with(|s| s.pie_delay_ms = ms);
}

pub fn pie_delay_ms() -> u64 {
    with(|s| s.pie_delay_ms)
}

/// Show the panel with `panel` in it, or hide it (`None`); the layout
/// follows. A terminal's program runs on while the panel is hidden or shows
/// the REPL.
pub fn show_panel(panel: Option<Panel>) {
    let (w, h, scale) = with(|s| {
        s.panel = panel;
        (s.size.0, s.size.1, s.scale)
    });
    resize(w, h, scale);
}

pub fn panel() -> Option<Panel> {
    with(|s| s.panel)
}

/// Is the panel showing a running terminal?
pub fn terminal_showing() -> bool {
    panel() == Some(Panel::Terminal) && crate::termpane::is_open(TRANSCRIPT)
}

/// The panel's divider IS the editor's modeline — the bar along the
/// editor's bottom, just above the panel — so it is grabbed anywhere on the
/// bar and a drag moves the bar's centre line to the pointer (Kevin: grab it
/// by its centre, not by its bottom edge). Its centre line, in window pixels.
fn bar_centre() -> Option<(f64, f64)> {
    let top = rect(TRANSCRIPT)?.y as f64;
    let half = editorpane::modeline_height(with(|s| s.scale)) as f64 / 2.0;
    Some((top - half, half))
}

/// Half the width of the file tree's edge, as grabbed, in logical pixels.
const EDGE_GRAB: f64 = 4.0;

/// The divider a window point is on, if any: the panel's bar (across the
/// editor's width), the file tree's right edge, or the agent's left one.
pub fn divider_at(x: f64, y: f64) -> Option<Divider> {
    if let Some(a) = rect(AGENT) {
        let grab = EDGE_GRAB * with(|s| s.scale) as f64;
        if (x - a.x as f64).abs() <= grab && y < (a.y + a.h) as f64 {
            return Some(Divider::Agent);
        }
    }
    if let Some(f) = rect(FILES) {
        let grab = EDGE_GRAB * with(|s| s.scale) as f64;
        if (x - (f.x + f.w) as f64).abs() <= grab && y < (f.y + f.h) as f64 {
            return Some(Divider::Files);
        }
    }
    let on_bar = bar_centre().is_some_and(|(centre, half)| (y - centre).abs() <= half);
    let over_editor = rect(EDITOR).is_some_and(|e| x >= e.x as f64 && x < (e.x + e.w) as f64);
    (on_bar && over_editor).then_some(Divider::Panel)
}

/// Drag a divider to the pointer: the panel's bar's centre line to `y`
/// (8–85% of the height), the file tree's edge to `x` (8–50% of the
/// width), or the agent's (12–60% of the width, from the right).
pub fn drag_divider(d: Divider, x: f64, y: f64) {
    let (w, h, scale) = with(|s| (s.size.0, s.size.1, s.scale));
    match d {
        Divider::Panel => {
            let Some(mini) = rect(MINIBUFFER) else { return };
            let above = mini.y as f64;
            if above <= 0.0 {
                return;
            }
            let half = editorpane::modeline_height(scale) as f64 / 2.0;
            let share = ((above - (y + half)) / above).clamp(0.08, 0.85) as f32;
            with(|s| s.share = share);
        }
        Divider::Files => {
            if w == 0 {
                return;
            }
            let share = (x / w as f64).clamp(0.08, 0.5) as f32;
            with(|s| s.files_share = share);
        }
        Divider::Agent => {
            if w == 0 {
                return;
            }
            let share = (1.0 - x / w as f64).clamp(0.12, 0.6) as f32;
            with(|s| s.agent_share = share);
        }
    }
    resize(w, h, scale);
}

/// Start a mouse selection at a window point, in the agent's conversation,
/// or in the REPL's transcript or the terminal, whichever the panel shows: the pane it started in, or
/// `None` (the point is elsewhere — the press is an ordinary click).
pub fn begin_select(x: f64, y: f64) -> Option<u32> {
    // A press on an open menu picks its row; selecting the text beneath
    // would clear the selection that the menu's Copy is about to copy.
    if textpane::overlay_hit(x, y).is_some() {
        return None;
    }
    let id = pane_at(x, y)?;
    match kind_name(id) {
        Some("term") => crate::termpane::begin_select(id, x, y).then_some(id),
        Some("text") if id == TRANSCRIPT || id == AGENT => textpane::begin_select(id, x, y).then_some(id),
        _ => None,
    }
}

/// Carry a selection begun in pane `id` to a window point.
pub fn extend_select(id: u32, x: f64, y: f64) {
    if kind_name(id) == Some("term") {
        crate::termpane::extend_select(id, x, y);
    } else {
        textpane::extend_select(id, x, y);
    }
}

/// Show or hide the file tree; the layout follows.
pub fn show_files(on: bool) {
    let (w, h, scale) = with(|s| {
        s.files = on;
        (s.size.0, s.size.1, s.scale)
    });
    resize(w, h, scale);
}

pub fn files_shown() -> bool {
    with(|s| s.files)
}

/// Show or hide the agent's column; the layout follows. Its conversation —
/// and a turn being answered — goes on while it is hidden.
pub fn show_agent(on: bool) {
    let (w, h, scale) = with(|s| {
        s.agent = on;
        (s.size.0, s.size.1, s.scale)
    });
    resize(w, h, scale);
}

pub fn agent_shown() -> bool {
    with(|s| s.agent)
}

/// Light or dim the strip's suggestions mark. The mode is the shell's
/// (28-suggest); this is only what the strip shows of it.
pub fn set_suggest(on: bool) {
    with(|s| s.suggest = on);
    crate::host::mark_dirty_ui();
}

pub fn suggest_on() -> bool {
    with(|s| s.suggest)
}

/// The size a window opens at, edit's and the modeler's: Blender's 1920×1080
/// in logical pixels, kept a little inside the screen (Kevin, 2026-11-14).
/// `screen` is the monitor's LOGICAL size, when the host could ask.
pub fn start_window_size(screen: Option<(f64, f64)>) -> (f64, f64) {
    match screen {
        Some((sw, sh)) if sw > 1.0 && sh > 1.0 => (1920.0f64.min(sw * 0.94).round(), 1080.0f64.min(sh * 0.90).round()),
        _ => (1600.0, 900.0),
    }
}

/// Does a window open maximized? On Linux — the ThinkPad's 1920×1080 is
/// filled, its panel left clear — and not on a Mac, where a 2560×1440
/// screen filled is too big (Kevin, 2026-11-14).
pub const START_MAXIMIZED: bool = cfg!(target_os = "linux");

/// Where the strip's icons are, as last drawn — a film's pointer aims at
/// them (`crate::film`).
pub fn icon_rects() -> Vec<(Icon, Rect)> {
    with(|s| s.icons.to_vec())
}

/// Which of the strip's icons a window point is on.
pub fn icon_at(x: f64, y: f64) -> Option<Icon> {
    with(|s| s.icons.iter().find(|(_, r)| r.w > 0 && r.contains(x, y)).map(|(i, _)| *i))
}

impl Icon {
    /// Its hover help: the modeler's words for the same toggles.
    pub fn tip(self) -> &'static str {
        match self {
            Icon::Files => "file tree",
            Icon::Repl => "REPL",
            Icon::Terminal => "terminal",
            Icon::Agent => "agent  M-a",
            Icon::Suggest => "suggestions as you type  M-i",
        }
    }
}

/// Pointer motion: note which icon is under it. True when that changed, and
/// a repaint has been asked for — the tip floats over the panes.
pub fn hover_icon(x: f64, y: f64) -> bool {
    let over = icon_at(x, y);
    let changed = with(|s| std::mem::replace(&mut s.hover, over)) != over;
    if changed {
        mark_dirty();
    }
    changed
}

/// The icon the pointer is over, if any.
pub fn hovered_icon() -> Option<Icon> {
    with(|s| s.hover)
}

/// The strip's icons, right-aligned, Zed-style as the modeler draws its
/// dock toggles: lit in accent over a faint backing while what it shows is
/// shown, dim otherwise. The file tree is a folder; the REPL a λ; the
/// terminal a window with a `>` and a cursor; the agent a robot's head, as
/// the modeler's dock button for it is.
///
/// The suggestions switch is not an icon among them but a BUTTON after
/// them, with its name and its state in words (Kevin, 2026-12-03: "make the
/// suggest toggle button more obvious" — as a fifth 15-pixel mark, dim when
/// off, it had gone unseen for a day): filled in the accent while on,
/// outlined while off.
/// The strip's icons and button, measured: (icon size, gap, the margin
/// clear of the window's corner, the button's width, the space between the
/// icons and the button, the label's pixel size, the button's inset).
struct IconMetrics {
    size: f32,
    gap: f32,
    margin: f32,
    button: f32,
    apart: f32,
    label_px: f32,
    inset: f32,
}

fn suggest_words(on: bool) -> &'static str {
    if on { "suggest on" } else { "suggest off" }
}

fn icon_metrics(scale: f32) -> IconMetrics {
    let size = (15.0 * scale).round();
    let gap = (5.0 * scale).round();
    // Clear of the window's corner, where the OS keeps its resize handle.
    let margin = (28.0 * scale).round();
    // The button: as wide as its longer wording, so the icons beside it
    // stay where they are when it is pressed.
    let label_px = (11.0 * scale).round();
    let inset = (6.0 * scale).round();
    let button = (2.0 * inset
        + size * 0.6
        + crate::text::measure_label(label_px, suggest_words(false)).max(crate::text::measure_label(label_px, suggest_words(true))))
    .ceil();
    IconMetrics { size, gap, margin, button, apart: 2.0 * gap, label_px, inset }
}

/// How much of the strip's right end the icons take, margin included, and
/// a gap before them: the minibuffer's echo stops short of it, so a long
/// message never runs under them (Kevin, 2026-12-12: "long messages
/// shouldn't overwrite the tool icons in the lower right").
fn icons_width(scale: f32) -> u32 {
    let m = icon_metrics(scale);
    let n = ICONS.len() as f32;
    (m.margin + (n - 1.0) * m.size + (n - 2.0) * m.gap + m.apart + m.button + 3.0 * m.gap).ceil() as u32
}

fn draw_icons(fb: &mut Framebuffer, strip: Rect, scale: f32, theme: &crate::theme::Theme) {
    let IconMetrics { size, gap, margin, button, apart, label_px, inset } = icon_metrics(scale);
    let px = |v: f32| v.max(0.0).round() as u32;
    let y = strip.y as f32 + (strip.h as f32 - size) * 0.5;
    let n = ICONS.len() as f32;
    let words = suggest_words;
    let mut x = (strip.x + strip.w) as f32 - margin - (n - 1.0) * size - (n - 2.0) * gap - apart - button;
    let shown = panel();
    let mut placed = ICONS.map(|i| (i, Rect::default()));
    for (i, which) in ICONS.into_iter().enumerate() {
        let wide = if which == Icon::Suggest { button } else { size };
        if which == Icon::Suggest {
            x += apart - gap;
        }
        let r = Rect { x: px(x), y: px(y), w: wide as u32, h: size as u32 };
        let on = match which {
            Icon::Files => files_shown(),
            Icon::Repl => shown == Some(Panel::Repl),
            Icon::Terminal => shown == Some(Panel::Terminal),
            Icon::Agent => agent_shown(),
            Icon::Suggest => suggest_on(),
        };
        let ink = if on { theme.text_accent } else { theme.text_dim };
        if on && which != Icon::Suggest {
            fb.round_rect(r, 3.0 * scale, theme.panel_bg, theme.panel_bg);
        }
        let pad = (3.0 * scale).max(2.0);
        let (ix, iy, iw, ih) = (r.x as f32 + pad, r.y as f32 + pad, r.w as f32 - 2.0 * pad, r.h as f32 - 2.0 * pad);
        match which {
            Icon::Files => {
                // A folder: a body, and a tab on its top left.
                let tab_h = (ih * 0.22).max(1.0);
                fb.fill_rect(Rect { x: px(ix), y: px(iy), w: px(iw * 0.45), h: px(tab_h) }, ink);
                fb.stroke_rect(Rect { x: px(ix), y: px(iy + tab_h), w: px(iw), h: px(ih - tab_h) }, ink);
            }
            Icon::Repl => {
                let lpx = ih * 1.25;
                let adv = crate::text::mono_metrics(lpx).0;
                crate::text::draw_mono_line(fb, ix + (iw - adv) * 0.5, iy - ih * 0.2, lpx, ink, "λ");
            }
            Icon::Terminal => {
                fb.stroke_rect(Rect { x: px(ix), y: px(iy), w: px(iw), h: px(ih) }, ink);
                let (cx, cy, ch, cw) = (ix + 2.5 * scale, iy + ih * 0.5, ih * 0.2, 2.0 * scale);
                crate::framebuffer::draw_line_2d(cx, cy - ch, cx + cw, cy, ink, fb, r);
                crate::framebuffer::draw_line_2d(cx + cw, cy, cx, cy + ch, ink, fb, r);
                fb.fill_rect(
                    Rect { x: px(cx + cw + 1.5 * scale), y: px(cy - 0.75 * scale), w: px(3.0 * scale), h: px(1.5 * scale) },
                    ink,
                );
            }
            Icon::Agent => {
                // A robot's head: an antenna, a box, two eyes.
                let top = (ih * 0.28).max(2.0);
                let mid = ix + iw * 0.5;
                let line = scale.round().max(1.0);
                fb.fill_rect(Rect { x: px(mid - line * 0.5), y: px(iy), w: px(line), h: px(top) }, ink);
                fb.stroke_rect(Rect { x: px(ix), y: px(iy + top), w: px(iw), h: px(ih - top) }, ink);
                let eye = (iw * 0.18).max(1.0);
                let ey = iy + top + (ih - top) * 0.5 - eye * 0.5;
                for ex in [ix + iw * 0.28 - eye * 0.5, ix + iw * 0.72 - eye * 0.5] {
                    fb.fill_rect(Rect { x: px(ex), y: px(ey), w: px(eye), h: px(eye) }, ink);
                }
            }
            Icon::Suggest => {
                // Taller than the icons by a pixel or two each way, so it
                // reads as something to press.
                let grow = scale.round().max(1.0) as u32;
                let b = Rect { x: r.x, y: r.y.saturating_sub(grow), w: r.w, h: r.h + 2 * grow };
                let ink = if on {
                    fb.round_rect(b, 4.0 * scale, theme.text_accent, theme.text_accent);
                    theme.panel_bg
                } else {
                    fb.round_rect(b, 4.0 * scale, theme.panel_bg, theme.text_dim);
                    theme.text_dim
                };
                // A cursor, and text not yet there: a bar and two dots.
                let (gx, gw) = (r.x as f32 + inset, size * 0.6 - 3.0 * scale);
                let line = scale.round().max(1.0);
                fb.fill_rect(Rect { x: px(gx), y: px(iy), w: px(line), h: px(ih) }, ink);
                let dot = (1.5 * scale).max(1.0);
                for k in 0..2 {
                    let dx = gx + line + scale + (gw - line) * 0.5 * k as f32;
                    fb.fill_rect(Rect { x: px(dx), y: px(iy + ih - dot * 1.5), w: px(dot), h: px(dot) }, ink);
                }
                let ty = r.y as f32 + (r.h as f32 - label_px) * 0.5 - 1.5 * scale;
                crate::text::draw_label(fb, px(r.x as f32 + inset + size * 0.6) as i32, ty.round() as i32, label_px, ink, 1.0, words(on));
            }
        }
        placed[i] = (which, r);
        x += wide + gap;
    }
    with(|s| s.icons = placed);
}

// The file tree's icon marks live with the text pane that draws them
// (textpane::draw, for a proportional list pane); re-exported here, where
// the standalone's tests name them.
pub use crate::textpane::{is_icon_mark, CODE_MARK, FILE_MARK, FOLDER_MARK, IMAGE_MARK};

/// Paint every pane, then whatever floats over them (a popup, a menu).
pub fn draw(fb: &mut Framebuffer) {
    // The theme in force, not the shipped one: the strip and the ground
    // between panes are a theme's too.
    let theme = with(|s| s.theme);
    fb.fill_rect(Rect { x: 0, y: 0, w: fb.width, h: fb.height }, theme.panel_bg);
    let focused = focused();
    for id in PANES {
        let Some(r) = rect(id) else { continue };
        let lit = focused == id;
        if id == EDITOR {
            editorpane::draw(id, fb, r, lit);
        } else if id == TRANSCRIPT && terminal_showing() {
            crate::termpane::draw(id, fb, r, lit);
        } else {
            textpane::draw(id, fb, r, lit);
        }
    }
    // A rule down the file tree's edge, so the tree reads as its own column.
    if let Some(f) = rect(FILES) {
        let w = with(|s| s.scale).round().max(1.0) as u32;
        fb.fill_rect(Rect { x: f.x + f.w - w, y: f.y, w, h: f.h }, theme.status_bg);
    }
    // And one down the agent's, on its left.
    if let Some(a) = rect(AGENT) {
        let w = with(|s| s.scale).round().max(1.0) as u32;
        fb.fill_rect(Rect { x: a.x, y: a.y, w, h: a.h }, theme.status_bg);
    }
    // A rule over the minibuffer, so the echo line reads as its own strip
    // and not the transcript's last row.
    if let Some(r) = rect(MINIBUFFER) {
        let h = with(|s| s.scale).round().max(1.0) as u32;
        // The whole strip: the minibuffer's pane stops short of the icons.
        let strip = Rect { x: 0, y: r.y, w: with(|s| s.size.0), h: r.h };
        fb.fill_rect(Rect { x: strip.x, y: strip.y, w: strip.w, h }, theme.status_bg);
        draw_icons(fb, strip, with(|s| s.scale), &theme);
    }
    textpane::draw_overlay(fb);
    // Last, so a tip is over everything — it is transient.
    if let Some(icon) = hovered_icon()
        && let Some((_, r)) = with(|s| s.icons).into_iter().find(|(i, r)| *i == icon && r.w > 0)
    {
        crate::text::draw_tip(fb, r, icon.tip(), with(|s| s.scale));
    }
}
