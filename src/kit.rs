//! Виджеты нового интерфейса: ⓘ вместо абзацев, сегменты, лампочки, плашки.
//! (`widgets.rs` общий с Pill Studio и защищён от записи — новое живёт здесь.)

use crate::theme::{mix, Pal};
use eframe::egui::{self, Color32, CornerRadius, RichText, Sense, Stroke, Ui};

/// Значок ⓘ: пояснение только по наведению, чтобы не загромождать экран текстом.
pub fn info(ui: &mut Ui, p: &Pal, text: &str) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), Sense::hover());
    let c = if r.hovered() { p.accent } else { p.muted };
    let painter = ui.painter();
    painter.circle_stroke(rect.center(), 6.5, Stroke::new(1.2_f32, c));
    painter.text(rect.center(), egui::Align2::CENTER_CENTER, "i", egui::FontId::proportional(10.5), c);
    r.on_hover_text(text)
}

/// Заголовок экрана без абзаца пояснений: пояснение — в ⓘ.
pub fn title(ui: &mut Ui, p: &Pal, text: &str, about: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(text).size(22.0).strong().color(p.fg));
        if !about.is_empty() {
            info(ui, p, about);
        }
    });
    ui.add_space(6.0);
}

/// Сегменты-переключатель: `Some(i)`, если выбрали другой.
pub fn segments(ui: &mut Ui, p: &Pal, items: &[&str], sel: usize) -> Option<usize> {
    let mut out = None;
    egui::Frame::new().fill(p.panel2).corner_radius(CornerRadius::same(8)).inner_margin(egui::Margin::same(3)).show(
        ui,
        |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (i, t) in items.iter().enumerate() {
                    let on = i == sel;
                    let b = egui::Button::new(RichText::new(*t).color(if on { p.accent_fg } else { p.fg2 }))
                        .fill(if on { p.accent } else { Color32::TRANSPARENT })
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(6));
                    if ui.add(b).clicked() && !on {
                        out = Some(i);
                    }
                }
            });
        },
    );
    out
}

/// Плашка-предупреждение во всю ширину.
pub fn alert(ui: &mut Ui, p: &Pal, c: Color32, text: &str) {
    egui::Frame::new()
        .fill(mix(c, 12.0, p.panel))
        .stroke(Stroke::new(1.0_f32, mix(c, 50.0, p.panel)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(text).color(c)).wrap());
        });
}

/// Лампочка: цветной кружок с подписью, пояснение по наведению.
pub fn lamp(ui: &mut Ui, p: &Pal, on: bool, c: Color32, text: &str, tip: &str) {
    ui.horizontal(|ui| {
        let (rect, r) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), Sense::hover());
        let painter = ui.painter();
        if on {
            painter.circle_filled(rect.center(), 8.5, mix(c, 25.0, p.panel));
            painter.circle_filled(rect.center(), 5.5, c);
        } else {
            painter.circle_stroke(rect.center(), 5.5, Stroke::new(1.2_f32, p.line2));
        }
        r.on_hover_text(tip);
        ui.label(RichText::new(text).color(if on { p.fg } else { p.muted }));
    });
}

/// Крупная плитка-значение: подпись, число, полоса доли от максимума. Возвращает клик.
#[allow(clippy::too_many_arguments)]
pub fn tile(
    ui: &mut Ui,
    p: &Pal,
    w: f32,
    label: &str,
    value: &str,
    note: &str,
    frac: Option<f32>,
    c: Color32,
    sel: bool,
) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(egui::vec2(w, 74.0), Sense::click());
    let painter = ui.painter_at(rect);
    let hov = r.hovered();
    painter.rect(
        rect.shrink(1.0),
        CornerRadius::same(10),
        if sel { mix(c, 16.0, p.panel) } else { p.panel2 },
        Stroke::new(
            if sel || hov { 1.5_f32 } else { 1.0 },
            if sel {
                c
            } else if hov {
                mix(c, 60.0, p.line)
            } else {
                p.line
            },
        ),
        egui::StrokeKind::Inside,
    );
    painter.text(
        rect.left_top() + egui::vec2(12.0, 10.0),
        egui::Align2::LEFT_TOP,
        label,
        egui::FontId::proportional(12.5),
        p.fg2,
    );
    if !note.is_empty() {
        painter.text(
            rect.right_top() + egui::vec2(-10.0, 11.0),
            egui::Align2::RIGHT_TOP,
            note,
            egui::FontId::proportional(10.5),
            p.muted,
        );
    }
    painter.text(
        rect.left_top() + egui::vec2(12.0, 28.0),
        egui::Align2::LEFT_TOP,
        value,
        egui::FontId::monospace(19.0),
        p.fg,
    );
    if let Some(f) = frac {
        let bar = egui::Rect::from_min_size(
            rect.left_bottom() + egui::vec2(12.0, -14.0),
            egui::vec2(rect.width() - 24.0, 5.0),
        );
        painter.rect_filled(bar, 3.0, p.panel3);
        let mut fill = bar;
        fill.set_width(bar.width() * f.clamp(0.0, 1.0));
        painter.rect_filled(fill, 3.0, c);
    }
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}
