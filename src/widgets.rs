#![allow(dead_code)] // общий файл с Pill Studio
//! Small widgets shared by all views.

use crate::theme::{mix, Pal};
use eframe::egui::{self, Color32, CornerRadius, RichText, Sense, Stroke, Ui};

/// Status chip in the top bar: a dot, the link name and what it is connected to.
pub fn chip(ui: &mut Ui, p: &Pal, label: &str, value: Option<&str>) -> egui::Response {
    let on = value.is_some();
    let c = if on { p.ok } else { p.muted };
    let text = match value {
        Some(v) => format!("     {label} · {v}"),
        None => format!("     {label}"),
    };
    let r = ui.add(
        egui::Button::new(RichText::new(text).color(if on { p.fg } else { p.muted }).size(12.5))
            .fill(mix(c, if on { 14.0 } else { 4.0 }, p.bg2))
            .stroke(Stroke::new(1.0, mix(c, if on { 45.0 } else { 25.0 }, p.bg2)))
            .corner_radius(CornerRadius::same(13)),
    );
    dot(ui, r.rect.left_center() + egui::vec2(14.0, 0.0), c, on);
    r
}

/// Link state: filled = connected, ring = not.
fn dot(ui: &Ui, at: egui::Pos2, c: Color32, on: bool) {
    if on {
        ui.painter().circle_filled(at, 4.0, c);
    } else {
        ui.painter().circle_stroke(at, 3.5, Stroke::new(1.3, c));
    }
}

/// The same dot inside a row of text.
pub fn state_dot(ui: &mut Ui, p: &Pal, on: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, 18.0), Sense::hover());
    dot(ui, rect.center(), if on { p.ok } else { p.muted }, on);
}

/// Panel with a title row.
pub fn card<R>(ui: &mut Ui, p: &Pal, title: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(p.panel)
        .stroke(Stroke::new(1.0, p.line))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(16, 13))
        .show(ui, |ui| {
            // cards of one column share its width instead of ending where their text does
            if ui.layout().main_dir().is_vertical() {
                ui.set_min_width(ui.available_width());
            }
            if !title.is_empty() {
                ui.label(RichText::new(title).strong().size(15.0).color(p.fg));
                ui.add_space(4.0);
            }
            add(ui)
        })
        .inner
}

pub fn h1(ui: &mut Ui, p: &Pal, title: &str, sub: &str) {
    ui.label(RichText::new(title).size(23.0).strong().color(p.fg));
    if !sub.is_empty() {
        ui.label(RichText::new(sub).color(p.fg2));
    }
    ui.add_space(8.0);
}

pub fn hint(ui: &mut Ui, p: &Pal, text: &str) {
    ui.label(RichText::new(text).small().color(p.muted));
}

pub fn kv(ui: &mut Ui, p: &Pal, k: &str, v: impl Into<String>) {
    ui.label(RichText::new(k).color(p.muted));
    ui.add(egui::Label::new(RichText::new(v.into()).color(p.fg).monospace()).wrap());
    ui.end_row();
}

pub fn badge(ui: &mut Ui, p: &Pal, text: &str, c: Color32) {
    // One allocation, so a wrapped row moves the whole badge to the next line.
    let pad = egui::vec2(6.0, 3.0);
    let wrap = (ui.max_rect().width() - 2.0 * pad.x).max(40.0);
    let galley = ui.painter().layout(text.to_owned(), egui::FontId::proportional(11.5), c, wrap);
    let (rect, _) = ui.allocate_exact_size(galley.size() + 2.0 * pad, Sense::hover());
    ui.painter().rect(rect, 5.0, mix(c, 18.0, p.panel), Stroke::new(1.0, mix(c, 60.0, p.panel)), egui::StrokeKind::Inside);
    ui.painter().galley(rect.min + pad, galley, c);
}

/// Horizontal bar: `frac` of 1.0 filled.
pub fn gauge(ui: &mut Ui, p: &Pal, frac: f32, text: &str, c: Color32, width: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 18.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, p.panel3);
    let mut fill = rect;
    fill.set_width(rect.width() * frac.clamp(0.0, 1.0));
    painter.rect_filled(fill, 4.0, mix(c, 70.0, p.panel3));
    painter.text(rect.left_center() + egui::vec2(6.0, 0.0), egui::Align2::LEFT_CENTER, text, egui::FontId::proportional(11.5), p.fg);
}

/// Colour for "fraction used": green → yellow → red.
pub fn level(p: &Pal, used: f32) -> Color32 {
    if used > 0.85 {
        p.err
    } else if used > 0.65 {
        p.warn
    } else {
        p.ok
    }
}

/// A primary (accent) button.
pub fn primary(ui: &mut Ui, p: &Pal, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).color(p.accent_fg)).fill(p.accent))
}

/// Paragraph text that wraps.
pub fn para(ui: &mut Ui, p: &Pal, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).color(p.fg2)).wrap());
}

/// «ⓘ» with an explanation on hover: for details needed once, not every day.
pub fn info(ui: &mut Ui, p: &Pal, text: &str) {
    ui.label(RichText::new("ⓘ").color(p.muted)).on_hover_text(text);
}

/// One-line text field as tall as the buttons next to it.
pub fn line_edit(text: &mut dyn egui::TextBuffer) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(text).margin(egui::Margin::symmetric(8, 5))
}
