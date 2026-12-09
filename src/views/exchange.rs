//! Обмен: журнал кадров nanopb-TCP в hex и отправка своего кадра.

use crate::app::Shared;
use crate::core::frame;
use crate::widgets::*;
use crate::worker::Job;
use eframe::egui::{self, RichText};

pub struct St {
    tag: u8,
    pb: String,
    sel: Option<usize>,
    only_err: bool,
    only_ext: bool,
    hide_status: bool,
}

impl Default for St {
    fn default() -> Self {
        St {
            tag: frame::TAG_GET_BLOCK_STATUS,
            pb: String::new(),
            sel: None,
            only_err: false,
            only_ext: false,
            hide_status: false,
        }
    }
}

pub fn show(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    h1(
        ui,
        &p,
        "Обмен",
        "Кадр: [длина protobuf, 4 байта LE][тег][protobuf]. Показывает обмены студии и внешние запросы к виртуальной плате (ugctl-node / UGCTL).",
    );
    card(ui, &p, "Свой кадр", |ui| {
        ui.horizontal(|ui| {
            for t in [frame::TAG_SEND_COMMAND, frame::TAG_GET_DEVICES, frame::TAG_GET_BLOCK_STATUS, 0x7F] {
                let name = if t == 0x7F {
                    "0x7F неверный".to_string()
                } else {
                    format!("0x{t:02x} {}", frame::tag_name(t))
                };
                ui.selectable_value(&mut st.tag, t, name);
            }
        });
        ui.horizontal(|ui| {
            ui.label("protobuf, hex:");
            ui.add(egui::TextEdit::singleline(&mut st.pb).desired_width(420.0).hint_text("08 02 — block_type = BU"));
            let pb = frame::parse_hex(&st.pb);
            if ui.add_enabled(pb.is_ok() && sh.connected(), egui::Button::new("Отправить")).clicked() {
                sh.job(Job::Raw { tag: st.tag, pb: pb.unwrap_or_default() });
            }
            if let Ok(b) = frame::parse_hex(&st.pb) {
                ui.label(
                    RichText::new(format!("кадр: {}", frame::hex(&frame::build(st.tag, &b))))
                        .monospace()
                        .small()
                        .color(p.muted),
                );
            }
        });
        hint(
            ui,
            &p,
            "Неверный тег: плата обязана закрыть соединение (tcp_server.c), студия переподключится на Обзоре.",
        );
    });
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.checkbox(&mut st.only_err, "только ошибки");
        ui.checkbox(&mut st.only_ext, "только внешние (EXT)");
        ui.checkbox(&mut st.hide_status, "скрыть GetBlockStatus");
        if ui.button("Очистить").clicked() {
            sh.job(Job::ClearTxns);
            st.sel = None;
        }
        ui.label(RichText::new(format!("{} обменов", sh.st.txns.len())).color(p.muted));
    });
    card(ui, &p, "", |ui| {
        egui::Grid::new("tx").striped(true).num_columns(5).spacing([14.0, 4.0]).show(ui, |ui| {
            for h in ["время", "запрос", "мс", "итог", ""] {
                ui.label(RichText::new(h).strong().color(p.fg2));
            }
            ui.end_row();
            for (i, t) in sh.st.txns.iter().enumerate().rev().take(200) {
                if (st.only_err && t.ok)
                    || (st.only_ext && !t.external)
                    || (st.hide_status && t.tag == frame::TAG_GET_BLOCK_STATUS)
                {
                    continue;
                }
                ui.label(RichText::new(crate::fmt::clock(t.t)).monospace().small());
                ui.horizontal(|ui| {
                    if t.external {
                        badge(ui, &p, "EXT", p.clk);
                    }
                    ui.label(RichText::new(format!("0x{:02x} {}", t.tag, t.what)).monospace());
                });
                ui.label(format!("{:.1}", t.ms));
                ui.label(RichText::new(&t.result).color(if t.ok { p.fg2 } else { p.err }));
                if ui.small_button("байты").clicked() {
                    st.sel = if st.sel == Some(i) { None } else { Some(i) };
                }
                ui.end_row();
                if st.sel == Some(i) {
                    ui.label("");
                    ui.vertical(|ui| {
                        ui.label(RichText::new(format!("→ {}", frame::hex(&t.tx))).monospace().small().color(p.clk));
                        ui.label(RichText::new(format!("← {}", frame::hex(&t.rx))).monospace().small().color(p.dig));
                    });
                    ui.end_row();
                }
            }
        });
    });
}
