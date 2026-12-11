//! Лог USART3: строки прошивки с раскраской, фильтр, автопрокрутка.

use crate::app::Shared;
use crate::widgets::*;
use crate::worker::{Job, LogSrc};
use eframe::egui::{self, RichText};

pub struct St {
    filter: String,
    follow: bool,
    hide_status: bool,
}

impl Default for St {
    fn default() -> Self {
        St { filter: String::new(), follow: true, hide_status: false }
    }
}

pub fn show(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    h1(
        ui,
        &p,
        "Лог USART3 (ST-Link VCP, 115200 8N1)",
        "Строки ugctl_log(): старт, роль и PG14, сеть, WARN, сбои. Виртуальная плата также показывает подключения и RPC внешних клиентов (ugctl-node / UGCTL).",
    );
    ui.horizontal(|ui| {
        ui.label("Фильтр:");
        ui.text_edit_singleline(&mut st.filter);
        ui.checkbox(&mut st.follow, "следить");
        ui.checkbox(&mut st.hide_status, "скрыть GetBlockStatus");
        if ui.button("Очистить").clicked() {
            sh.job(Job::ClearLog);
        }
        if let Some(d) = &sh.st.session_dir {
            if ui.button("📁 Файл сеанса").on_hover_text(format!("{d}/log.txt")).clicked() {
                sh.act(crate::app::Act::Reveal(d.into()));
            }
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
                for l in sh.st.log.iter().filter(|l| {
                    (!st.hide_status || !l.text.contains("GetBlockStatus"))
                        && (st.filter.is_empty() || l.text.contains(&st.filter))
                }) {
                    let c = if l.text.starts_with("=== студия") {
                        p.warn
                    } else if l.text.starts_with("UGCTL") {
                        if l.text.contains("ОШИБКА") {
                            p.err
                        } else {
                            p.clk
                        }
                    } else if l.text.contains("FAULT")
                        || l.text.contains("failed")
                        || l.text.contains("UNDEFINED")
                        || l.text.contains("ERROR")
                        || l.text.contains("ошибка")
                    {
                        p.err
                    } else if l.text.contains("WARN") {
                        p.warn
                    } else if l.text.contains("ROLE:") || l.text.contains("NET:") || l.text.contains("===") {
                        p.accent
                    } else if l.src == LogSrc::External {
                        p.dig
                    } else {
                        p.fg2
                    };
                    let (src_tag, src_col) = match l.src {
                        LogSrc::Virtual => ("V", p.muted),
                        LogSrc::Port => ("U", p.muted),
                        LogSrc::External => ("EXT", p.clk),
                    };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(crate::fmt::clock(l.t)).monospace().small().color(p.muted));
                        ui.label(RichText::new(src_tag).small().color(src_col));
                        ui.label(RichText::new(&l.text).monospace().color(c));
                    });
                }
            });
    });
}
