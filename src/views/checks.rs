//! Проверки: шаги 5–9 START.md автоматически по текущему соединению.

use crate::app::Shared;
use crate::widgets::*;
use crate::worker::Job;
use eframe::egui::{self, RichText};

pub fn show(ui: &mut egui::Ui, sh: &Shared) {
    super::no_exchange(ui, &sh.pal, sh.cfg.kind());
    let p = sh.pal;
    crate::kit::title(ui, &p, "Проверки", "Только чтение, кроме одной попытки WRITE в UNDEFINED (она обязана быть отклонена). Номер слева — шаг START.md.");
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                sh.connected(),
                egui::Button::new(RichText::new("▶ Запустить проверки").color(p.accent_fg)).fill(p.accent),
            )
            .clicked()
        {
            sh.job(Job::Checks);
        }
        if ui
            .add_enabled(sh.st.vboard.is_some(), egui::Button::new("Все три положения перемычки (виртуальная)"))
            .clicked()
        {
            sh.job(Job::VRoleTour);
        }
        let ok = sh.st.checks.iter().filter(|c| c.ok == Some(true)).count();
        let bad = sh.st.checks.iter().filter(|c| c.ok == Some(false)).count();
        if !sh.st.checks.is_empty() {
            badge(ui, &p, &format!("прошло {ok}"), p.ok);
            if bad > 0 {
                badge(ui, &p, &format!("не прошло {bad}"), p.err);
            }
        }
    });
    if !sh.connected() {
        hint(ui, &p, "Нет связи: подключитесь к плате или виртуальной плате на экране «Связь».");
    }
    ui.add_space(6.0);
    card(ui, &p, "", |ui| {
        if sh.st.checks.is_empty() {
            ui.label(RichText::new("Ещё не запускались.").color(p.muted));
            return;
        }
        egui::Grid::new("checks").striped(true).num_columns(4).spacing([14.0, 5.0]).show(ui, |ui| {
            for h in ["шаг", "проверка", "получено", "итог"] {
                ui.label(RichText::new(h).strong().color(p.fg2));
            }
            ui.end_row();
            for c in &sh.st.checks {
                ui.label(RichText::new(&c.step).monospace().color(p.muted));
                ui.label(&c.what);
                ui.label(RichText::new(&c.got).monospace().size(11.5));
                match c.ok {
                    Some(true) => badge(ui, &p, "OK", p.ok),
                    Some(false) => badge(ui, &p, "НЕТ", p.err),
                    None => badge(ui, &p, "—", p.muted),
                }
                ui.end_row();
            }
        });
    });
    ui.add_space(6.0);
    hint(ui, &p, "Тракт (шаг 9.4–9.8) автоматически не пишется: WRITE подавайте на экране «Состояние» → «Все устройства» и подтверждайте прибором.");
}
