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
    crate::kit::title(ui, &p, "Лог платы", "Строки USART3 (ugctl_log) с ST-Link VCP или виртуальной платы.");
    ui.horizontal(|ui| {
        ui.add(line_edit(&mut st.filter).hint_text("фильтр"));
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
            _ => "нет источника — выберите порт: Связь → Студия".into(),
        };
        ui.label(RichText::new(src).color(p.muted));
    });
    // Версия, роль и сброс по логу (одинаково для C и Rust), команды VCP для Rust.
    let info = if sh.st.log_port.is_some() { &sh.st.fw_info } else { &sh.st.vfw_info };
    let kind = sh.cfg.kind();
    ui.horizontal_wrapped(|ui| {
        if info != &Default::default() {
            let reset = info
                .reset_flags
                .map(|f| format!("сброс 0x{f:08X} ({})", sh.cfg.profile().reset_reasons(f).join(", ")))
                .unwrap_or_else(|| "сброс —".into());
            ui.label(
                RichText::new(format!(
                    "По логу: версия {} · роль {} {} · {reset}",
                    info.version.as_deref().unwrap_or("—"),
                    info.role.map_or("—", |r| r.key()),
                    info.endpoint.as_deref().unwrap_or("")
                ))
                .small()
                .color(p.fg2),
            );
        }
        let can_send = sh.st.log_port.is_some() || (sh.st.vboard.is_some() && kind.is_rust());
        if kind.is_rust() || info.is_rust() {
            ui.separator();
            ui.label(RichText::new("Команды VCP:").small().color(p.muted));
            let mut cmds = vec![("v", "версия"), ("r", "роль и адрес"), ("s", "статистика")];
            if kind == crate::core::firmware::Kind::RustSuperloop {
                cmds.push(("d", "снимок g_h7_diag"));
            }
            for (c, what) in cmds {
                if ui
                    .add_enabled(can_send, egui::Button::new(RichText::new(c).monospace()))
                    .on_hover_text(what)
                    .on_disabled_hover_text("Откройте порт лога USART3 или запустите виртуальную плату")
                    .clicked()
                {
                    sh.job(Job::LogSend(c.into()));
                }
            }
        }
    });
    ui.add_space(6.0);
    card(ui, &p, "", |ui| {
        egui::ScrollArea::vertical()
            .id_salt("log")
            .max_height(620.0)
            .stick_to_bottom(st.follow)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().interact_size.y = 0.0;
                ui.spacing_mut().item_spacing.y = 4.0;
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
                        ui.label(RichText::new(crate::fmt::clock(l.t)).monospace().size(11.5).color(p.muted));
                        ui.label(RichText::new(src_tag).small().color(src_col));
                        ui.label(RichText::new(&l.text).monospace().color(c));
                    });
                }
            });
    });
}
