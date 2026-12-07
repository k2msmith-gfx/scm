//! The value field: a little box over a value on a page, for changing it
//! where it is read (`29-settings.scm`).
//!
//! Scheme holds the editing — what is typed, what a key or a wheel notch
//! does to it. This is only what is drawn and where: a box in the accent's
//! outline over the value it replaces, the text with its caret (on a
//! backing when the whole of it is selected, as a selection reads), and a
//! ridged thumbwheel at its end when the value is one a wheel steps. It is
//! drawn with the popup overlay, so every host that draws a menu draws it,
//! and under the menu.

use std::cell::RefCell;

use crate::framebuffer::{Framebuffer, Rect};

#[derive(Clone, Debug)]
pub struct ValueField {
    pub text: String,
    /// x, y, w, h of the VALUE's row in window pixels; the box is a little
    /// proud of it.
    pub rect: [f32; 4],
    /// Characters before the caret.
    pub caret: usize,
    /// The whole text is selected: the next key replaces it.
    pub selected: bool,
    pub wheel: bool,
}

thread_local! {
    static FIELD: RefCell<Option<ValueField>> = const { RefCell::new(None) };
}

/// The px of the field's text for a row `h` tall.
fn text_px(h: f32) -> f32 {
    (h * 0.74).round()
}

/// Put the field up, or move it. `rect`'s width is the least it is wide:
/// it grows with what is typed. The rectangle it will be drawn over comes
/// back, which is what a click is tested against.
pub fn set(mut f: ValueField) -> [f32; 4] {
    let [x, y, w, h] = f.rect;
    let ui = crate::host::ui_scale();
    let wheel = if f.wheel { h + 4.0 * ui } else { 0.0 };
    // the page's own face: one advance a character
    let need = crate::text::mono_metrics(text_px(h)).0 * f.text.chars().count() as f32 + 12.0 * ui + wheel;
    f.rect = [x, y, w.max(need).max(56.0 * ui), h];
    let rect = f.rect;
    FIELD.with(|v| *v.borrow_mut() = Some(f));
    crate::host::mark_dirty_ui();
    rect
}

pub fn clear() {
    if FIELD.with(|v| v.borrow_mut().take()).is_some() {
        crate::host::mark_dirty_ui();
    }
}

pub fn get() -> Option<ValueField> {
    FIELD.with(|v| v.borrow().clone())
}

/// Is a field up? A host's Escape asks first: with one open, Escape puts
/// the old value back and does nothing else.
pub fn active() -> bool {
    FIELD.with(|v| v.borrow().is_some())
}

/// Is the window point on the field? A host that hit-tests chrome of its
/// own under the field (a strip of chips) asks first: a press on the field
/// is the field's.
pub fn contains(px: f64, py: f64) -> bool {
    let ui = f64::from(crate::host::ui_scale());
    FIELD.with(|v| {
        v.borrow().as_ref().is_some_and(|f| {
            let [x, y, w, h] = f.rect.map(f64::from);
            px >= x - 6.0 * ui && px < x - 6.0 * ui + w && py >= y - 3.0 * ui && py < y + h + 3.0 * ui
        })
    })
}

fn rect_f(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x: x.max(0.0).round() as u32, y: y.max(0.0).round() as u32, w: w.max(0.0).round() as u32, h: h.max(0.0).round() as u32 }
}

pub fn draw(fb: &mut Framebuffer) {
    let Some(f) = get() else { return };
    let theme = crate::theme::get();
    let ui = crate::host::ui_scale();
    let [x, y, w, h] = f.rect;
    let (fw, fh) = (fb.width, fb.height);
    let px = text_px(h);
    let pad = 6.0 * ui;
    let (bx, by, bw, bh) = (x - pad, y - 2.0 * ui, w, h + 4.0 * ui);
    fb.fill_rect(rect_f(bx - 1.0, by - 1.0, bw + 2.0, bh + 2.0).clamped(fw, fh), theme.text_accent);
    fb.fill_rect(rect_f(bx, by, bw, bh).clamped(fw, fh), theme.popup_bg);
    // a fixed advance: a typed space is as wide as a digit, and the caret
    // is a count of characters
    let advance = crate::text::mono_metrics(px).0;
    let tw = advance * f.text.chars().count() as f32;
    let ty = crate::text::mono_center_top(px, by, bh);
    if f.selected && !f.text.is_empty() {
        fb.fill_rect(rect_f(x - 2.0 * ui, by + 2.0 * ui, tw + 4.0 * ui, bh - 4.0 * ui).clamped(fw, fh), theme.border_focused);
    }
    crate::text::draw_mono_line(fb, x.round(), ty, px, theme.text_ink, &f.text);
    if !f.selected {
        let cx = x.round() + advance * f.caret as f32;
        fb.fill_rect(rect_f(cx, by + 3.0 * ui, (1.5 * ui).max(1.0), bh - 6.0 * ui).clamped(fw, fh), theme.text_accent);
    }
    if f.wheel {
        // the wheel: a darker barrel with ridges across it
        let ww = h;
        let wx = bx + bw - ww - 2.0 * ui;
        fb.fill_rect(rect_f(wx, by + 2.0 * ui, ww, bh - 4.0 * ui).clamped(fw, fh), theme.panel_bg);
        let ridges = 5;
        for i in 0..ridges {
            let rx = wx + ww * (i as f32 + 0.5) / ridges as f32;
            fb.fill_rect(rect_f(rx, by + 4.0 * ui, ui.max(1.0), bh - 8.0 * ui).clamped(fw, fh), theme.text_dim);
        }
    }
}
