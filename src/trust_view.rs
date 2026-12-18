//! Инфографика подлинности прошивки: крупный итог, цепочка проверки и легенда трёх исходов.
//! Рисует только то, что вернул [`crate::fwtrust`], и ничего не решает сама.
//!
//! **Файл одинаковый в Pill Studio и H7 Studio: правку переносить в обе.**
#![allow(dead_code)]

use crate::fwtrust::{marks, Class, Failure, Mark, OnBoard, Step, VerifiedPackage};
use crate::theme::{mix, Pal};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, RichText, Sense, Stroke, StrokeKind};

pub fn color(p: &Pal, c: Class) -> Color32 {
    match c {
        Class::Genuine => p.ok,
        Class::Faulty => p.warn,
        Class::Forged => p.err,
        Class::Unknown => p.muted,
    }
}

/// Крупная плашка итога: значок, заголовок заглавными, что это значит.
pub fn banner(ui: &mut egui::Ui, p: &Pal, class: Class, icon: &str, headline: &str, meaning: &str) {
    let c = color(p, class);
    egui::Frame::new()
        .fill(mix(c, 16.0, p.panel))
        .stroke(Stroke::new(2.0, c))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(icon).size(34.0).color(c).strong());
                ui.vertical(|ui| {
                    ui.label(RichText::new(headline).size(18.0).color(c).strong());
                    ui.label(RichText::new(meaning).color(p.fg));
                });
            });
        });
}

/// Итог проверки пакета (или подсказка, если проверки ещё не было).
pub fn package_banner(ui: &mut egui::Ui, p: &Pal, result: Option<&Result<VerifiedPackage, Failure>>) {
    match result {
        None => banner(
            ui,
            p,
            Class::Unknown,
            "○",
            "ПАКЕТ НЕ ПРОВЕРЕН",
            "Укажите каталог пакета и отдельный доверенный ключ и нажмите «Проверить пакет». До проверки статус ПО неизвестен.",
        ),
        Some(Ok(v)) => {
            let g = crate::fwtrust::Verdict::Genuine;
            let text = format!(
                "{} Версия {} · {} · {} · ключ {}…",
                g.meaning(),
                v.version(),
                v.target(),
                v.variant(),
                v.key_short()
            );
            banner(ui, p, g.class(), g.icon(), g.headline(), &text);
        }
        Some(Err(f)) => {
            let text = format!("{}\n\nПричина: {}", f.verdict.meaning(), f.ru);
            banner(ui, p, f.verdict.class(), f.verdict.icon(), f.verdict.headline(), &text);
        }
    }
}

/// Плашка «что сейчас во Flash платы» относительно проверенного пакета.
pub fn board_banner(ui: &mut egui::Ui, p: &Pal, on_board: &OnBoard) {
    let icon = match on_board.class() {
        Class::Genuine => "✔",
        Class::Unknown => "?",
        _ => "✖",
    };
    banner(ui, p, on_board.class(), icon, &on_board.headline(), &on_board.meaning());
}

/// Схема цепочки: шесть шагов слева направо, каждый кружок — ✔, ✖ или ○ (не проверялся).
/// Наведите на шаг — подсказка, что он проверяет.
pub fn chain(
    ui: &mut egui::Ui,
    p: &Pal,
    result: Option<&Result<VerifiedPackage, Failure>>,
    on_board: Option<&OnBoard>,
    board_hint: &str,
) {
    let mut m: Vec<Mark> = marks(result).to_vec();
    m.push(match on_board {
        Some(OnBoard::Genuine { .. }) => Mark::Ok,
        Some(OnBoard::Other { .. }) => Mark::Fail,
        _ => Mark::Skip,
    });
    let fail_class = match result {
        Some(Err(f)) => f.verdict.class(),
        _ => Class::Forged,
    };
    let n = Step::CHAIN.len();
    let width = ui.available_width().max(360.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 92.0), Sense::hover());
    let painter = ui.painter_at(rect);
    let step_w = width / n as f32;
    let r = 17.0;
    let cy = rect.top() + 28.0;
    let center = |i: usize| pos2(rect.left() + step_w * (i as f32 + 0.5), cy);
    let node_color = |i: usize| match m[i] {
        Mark::Ok => p.ok,
        Mark::Fail if i == n - 1 => p.err,
        Mark::Fail => color(p, fail_class),
        Mark::Skip => p.muted,
    };
    for i in 0..n - 1 {
        let (a, b) = (center(i), center(i + 1));
        let c = if m[i] == Mark::Ok && m[i + 1] != Mark::Skip { node_color(i + 1) } else { mix(p.muted, 50.0, p.bg) };
        let w = if m[i] == Mark::Ok { 3.0 } else { 1.5 };
        painter.line_segment([pos2(a.x + r + 2.0, a.y), pos2(b.x - r - 6.0, b.y)], Stroke::new(w, c));
        // стрелка
        let tip = pos2(b.x - r - 2.0, b.y);
        painter.add(egui::Shape::convex_polygon(
            vec![tip, pos2(tip.x - 8.0, tip.y - 5.0), pos2(tip.x - 8.0, tip.y + 5.0)],
            c,
            Stroke::NONE,
        ));
    }
    for (i, step) in Step::CHAIN.iter().enumerate() {
        let c = node_color(i);
        let at = center(i);
        let (fill, glyph) = match m[i] {
            Mark::Ok => (c, "✔"),
            Mark::Fail => (c, "✖"),
            Mark::Skip => (p.panel, "○"),
        };
        painter.circle(at, r, fill, Stroke::new(2.0, c));
        let glyph_color = if m[i] == Mark::Skip { p.muted } else { p.bg };
        painter.text(at, Align2::CENTER_CENTER, glyph, FontId::proportional(17.0), glyph_color);
        painter.text(
            pos2(at.x, cy + r + 8.0),
            Align2::CENTER_TOP,
            step.title(),
            FontId::proportional(13.0),
            if m[i] == Mark::Skip { p.muted } else { p.fg },
        );
        let state = match m[i] {
            Mark::Ok => "пройден",
            Mark::Fail => "ОШИБКА",
            Mark::Skip if i == n - 1 && on_board.is_none() => board_hint,
            Mark::Skip => "не проверялся",
        };
        painter.text(
            pos2(at.x, cy + r + 26.0),
            Align2::CENTER_TOP,
            state,
            FontId::proportional(11.0),
            if m[i] == Mark::Fail { c } else { p.muted },
        );
        let hit = egui::Rect::from_center_size(pos2(at.x, cy + 18.0), vec2(step_w, 72.0));
        let mut tip = step.what().to_string();
        if let (Mark::Fail, Some(Err(f))) = (m[i], result) {
            if f.step == *step {
                tip = format!("{tip}\n\nОшибка: {}", f.ru);
            }
        }
        if let (Step::Flash, Some(b)) = (step, on_board) {
            tip = format!("{tip}\n\n{}", b.meaning());
        }
        ui.interact(hit, ui.id().with(("trust_step", i)), Sense::hover()).on_hover_text(tip);
    }
    painter.rect_stroke(rect.shrink(1.0), 6.0, Stroke::new(1.0, p.line), StrokeKind::Inside);
}

/// Легенда трёх исходов; текущий выделен рамкой.
pub fn legend(ui: &mut egui::Ui, p: &Pal, current: Option<Class>) {
    let items = [
        (Class::Genuine, "✔ Подлинное", "подпись доверенного ключа верна, байты те, что подписаны, плата та"),
        (Class::Faulty, "⚠ Ошибочное", "подпись верна, но образ битый, не та сборка или не та плата"),
        (Class::Forged, "✖ Не подтверждено", "подписи нет, она не сходится или ключ чужой — возможная подделка"),
    ];
    ui.columns(3, |cols| {
        for (col, (class, title, text)) in cols.iter_mut().zip(items) {
            let c = color(p, class);
            let on = current == Some(class);
            egui::Frame::new()
                .fill(if on { mix(c, 18.0, p.panel) } else { p.panel })
                .stroke(Stroke::new(if on { 2.0 } else { 1.0 }, if on { c } else { p.line }))
                .corner_radius(6)
                .inner_margin(8)
                .show(col, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(title).color(c).strong());
                    ui.label(RichText::new(text).small().color(if on { p.fg } else { p.muted }));
                });
        }
    });
}

/// Метка у обычных кнопок «Прошить ELF» / «Сверить»: подпись в этом пути не проверяется.
pub fn dev_note(ui: &mut egui::Ui, p: &Pal) {
    ui.label(
        RichText::new("Сборка разработчика: подпись не проверяется. «Совпадает с ELF» значит «на плате эта локальная сборка», а не «подлинное ПО».")
            .small()
            .color(p.muted),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fwtrust::{Verdict, Step};

    #[test]
    fn draws_every_state_offscreen() {
        let ctx = egui::Context::default();
        let p = crate::theme::Pal::get(true);
        let fails = [Verdict::WrongTarget, Verdict::Faulty, Verdict::Forged, Verdict::Input].map(|v| {
            Err(Failure { step: Step::Signature, verdict: v, detail: "x".into(), ru: "пример".into() })
        });
        for r in fails.iter().map(Some).chain([None]) {
            for b in [None, Some(OnBoard::Genuine { bytes: 8 }), Some(OnBoard::Other { at: 0x0800_0004 })] {
                let out = ctx.run(Default::default(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        package_banner(ui, &p, r);
                        chain(ui, &p, r, b.as_ref(), "нет SWD");
                        legend(ui, &p, r.and_then(|r| r.as_ref().err()).map(|f| f.verdict.class()));
                        if let Some(b) = &b {
                            board_banner(ui, &p, b);
                        }
                    });
                });
                assert!(!out.shapes.is_empty());
            }
        }
    }
}
