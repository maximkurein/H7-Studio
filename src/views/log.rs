//! Лог USART3: строки прошивки с раскраской, фильтр, автопрокрутка.

use crate::app::Shared;
use crate::widgets::*;
use crate::worker::{Job, LogSrc};
use eframe::egui::{self, RichText};

pub struct St {
    filter: String,
    follow: bool,
}

impl Default for St {
    fn default() -> Self {
        St { filter: String::new(), follow: true }
    }
}

pub fn show(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    h1(
        ui,
        &p,
        "Лог USART3 (ST-Link VCP, 115200 8N1)",
        "Строки ugctl_log(): старт, роль и PG14, сеть, WARN, сбои. Виртуальная плата пишет такой же лог.",
    );
    ui.horizontal(|ui| {
        ui.label("Фильтр:");
        ui.text_edit_singleline(&mut st.filter);
        ui.checkbox(&mut st.follow, "следить");
        if ui.button("Очистить").clicked() {
            sh.job(Job::ClearLog);
        }
        let src = match (&sh.st.log_port, sh.st.vboard.is_some()) {
            (Some(lp), _) => format!("порт {lp}"),
            (None, true) => "виртуальная плата".into(),
            _ => "нет источника — выберите порт на Обзоре".into(),
        };
        ui.label(RichText::new(src).color(p.muted));
    });
    ui.add_space(6.0);
    card(ui, &p, "", |ui| {
        egui::ScrollArea::vertical()
            .id_salt("log")
            .max_height(620.0)
            .stick_to_bottom(st.follow)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for l in sh.st.log.iter().filter(|l| st.filter.is_empty() || l.text.contains(&st.filter)) {
                    let c = if l.text.contains("FAULT") || l.text.contains("failed") || l.text.contains("UNDEFINED") {
                        p.err
                    } else if l.text.contains("WARN") {
                        p.warn
                    } else if l.text.contains("ROLE:") || l.text.contains("NET:") || l.text.contains("===") {
                        p.accent
                    } else {
                        p.fg2
                    };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(crate::fmt::clock(l.t)).monospace().small().color(p.muted));
                        ui.label(
                            RichText::new(if l.src == LogSrc::Virtual { "V" } else { "U" }).small().color(p.muted),
                        );
                        ui.label(RichText::new(&l.text).monospace().color(c));
                    });
                }
            });
    });
}
