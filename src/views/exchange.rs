//! Обмен: журнал кадров nanopb-TCP в hex, подробный пошаговый разбор прохождения
//! команды по коду прошивки с переходом в редактор и горячей пересборкой виртуальной платы.

use crate::app::{Act, Shared, View};
use crate::core::{editor, frame, trace};
use crate::kit::*;
use crate::theme::mix;
use crate::widgets::*;
use crate::worker::Job;
use eframe::egui::{self, RichText};

pub struct St {
    tag: u8,
    pb: String,
    sel: Option<usize>,
    /// 0 — все, 1 — UGCTL, 2 — студия, 3 — ошибки и расхождения.
    who: usize,
    hide_status: bool,
    /// Чекбокс: показывать подробный разбор цепочки обработки выбранного кадра + ссылки в редакторе.
    detailed_trace: bool,
}

impl Default for St {
    fn default() -> Self {
        St {
            tag: frame::TAG_GET_BLOCK_STATUS,
            pb: String::new(),
            sel: None,
            who: 0,
            hide_status: false,
            detailed_trace: true,
        }
    }
}

pub fn show(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    super::no_exchange(ui, &sh.pal, sh.cfg.kind());
    let p = sh.pal;
    let fw_dir = editor::resolve_fw_dir(&sh.cfg);
    let dirty = fw_dir
        .as_deref()
        .and_then(|r| editor::src_mtime(r, &sh.cfg))
        .is_some_and(|m| sh.st.vboard_built_mtime > 0 && m > sh.st.vboard_built_mtime);

    journal_tabs(ui, sh, 0);
    egui::CollapsingHeader::new(RichText::new("Отправить свой кадр").color(p.fg2)).id_salt("rawframe").show(ui, |ui| {
        card(ui, &p, "", |ui| {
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
                ui.add(
                    egui::TextEdit::singleline(&mut st.pb).desired_width(420.0).hint_text("08 02 — block_type = BU"),
                );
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
            hint(ui, &p, "Неверный тег: плата обязана закрыть соединение (tcp_server.c), студия переподключится сама.");
        })
    });

    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        if let Some(i) = segments(ui, &p, &["Все", "UGCTL", "Студия", "Ошибки"], st.who) {
            st.who = i;
            st.sel = None;
        }
        ui.separator();
        ui.checkbox(&mut st.detailed_trace, "разбор по шагам").on_hover_text(
            "При клике на любую строку журнала показывает все 5 этапов обработки в прошивке \
                 (TCP → Protobuf → Диспетчер → Обработчик и шина → Ответ + CRC-16) с кнопками перехода в редактор.",
        );
        ui.separator();
        ui.checkbox(&mut st.hide_status, "скрыть GetBlockStatus");
        if ui.button("Очистить").clicked() {
            sh.job(Job::ClearTxns);
            st.sel = None;
        }
        if ui
            .button("§ Справочник .proto")
            .on_hover_text("Открыть схему device_control.proto, wire-теги и лимиты nanopb")
            .clicked()
        {
            let msg = match st.tag {
                frame::TAG_SEND_COMMAND => Some("CommandRequest".into()),
                frame::TAG_GET_DEVICES => Some("GetDeviceRequest".into()),
                frame::TAG_GET_BLOCK_STATUS => Some("GetBlockStatusResponse".into()),
                _ => None,
            };
            sh.act(Act::OpenProto(msg));
        }
        ui.label(RichText::new(format!("{} обменов", sh.st.txns.len())).color(p.muted));

        if let Some(root) = &fw_dir {
            if sh.st.vboard.is_some() {
                ui.separator();
                let lbl = if dirty {
                    "⟳ Пересобрать виртуальную плату (код изменён!)"
                } else {
                    "⟳ Пересобрать виртуальную плату"
                };
                let btn = if dirty {
                    egui::Button::new(RichText::new(lbl).strong().color(p.accent_fg)).fill(p.warn)
                } else {
                    egui::Button::new(RichText::new(lbl).color(p.accent_fg)).fill(p.accent)
                };
                if ui
                    .add_enabled(sh.st.busy.is_none(), btn)
                    .on_hover_text(
                        "Пересобрать app/*.c в живую библиотеку и обновить виртуальную плату без перезапуска студии.\n\
                         После сборки сделайте новый запрос в UGCTL — сразу увидите новую реакцию!",
                    )
                    .clicked()
                {
                    sh.job(Job::VRebuild(root.clone(), sh.cfg.vboard_pg14));
                }
                if let Some(msg) = &sh.st.vboard_last_build {
                    badge(ui, &p, msg, p.ok);
                }
            }
        }
    });

    if let Some(err) = &sh.st.vboard_build_err {
        ui.add_space(4.0);
        card(ui, &p, "Ошибка пересборки виртуальной платы", |ui| {
            ui.add(egui::Label::new(RichText::new(err).monospace().small().color(p.err)).wrap());
        });
    }

    ui.add_space(4.0);
    card(ui, &p, "Журнал обменов (нажмите на строку для разбора)", |ui| {
        egui::Grid::new("tx").striped(true).num_columns(5).spacing([14.0, 4.0]).show(ui, |ui| {
            for h in ["время", "запрос", "мс", "итог", ""] {
                ui.label(RichText::new(h).strong().color(p.fg2));
            }
            ui.end_row();
            for (i, t) in sh.st.txns.iter().enumerate().rev().take(200) {
                let ugctl = t.external && t.what.starts_with("UGCTL");
                if (st.who == 3 && t.ok && t.diff.is_none())
                    || (st.who == 1 && !ugctl)
                    || (st.who == 2 && t.external)
                    || (st.hide_status && t.tag == frame::TAG_GET_BLOCK_STATUS)
                {
                    continue;
                }
                let is_sel = st.sel == Some(i);
                ui.label(RichText::new(crate::fmt::clock(t.t)).monospace().small());
                ui.horizontal(|ui| {
                    if t.external {
                        if t.what.starts_with("UGCTL") {
                            badge(ui, &p, "UGCTL", p.accent);
                        } else {
                            badge(ui, &p, "EXT", p.clk);
                        }
                    }
                    if let Some(d) = &t.diff {
                        ui.label(RichText::new("≠ вирт.").small().color(p.err)).on_hover_text(d);
                    }
                    let req_txt = RichText::new(format!("0x{:02x} {}", t.tag, t.what)).monospace().color(if is_sel {
                        p.accent
                    } else {
                        p.fg
                    });
                    if ui.selectable_label(is_sel, req_txt).clicked() {
                        st.sel = if is_sel { None } else { Some(i) };
                    }
                });
                ui.label(format!("{:.1}", t.ms));
                let res_txt = RichText::new(&t.result).color(if t.ok { p.fg2 } else { p.err });
                if ui.selectable_label(is_sel, res_txt).clicked() {
                    st.sel = if is_sel { None } else { Some(i) };
                }
                let btn_lbl = if st.detailed_trace { "разбор" } else { "байты" };
                if ui.small_button(btn_lbl).clicked() {
                    st.sel = if is_sel { None } else { Some(i) };
                }
                ui.end_row();
                if is_sel && !st.detailed_trace {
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

    if st.detailed_trace {
        if let Some(t) = st.sel.and_then(|idx| sh.st.txns.get(idx)) {
            ui.add_space(8.0);
            show_trace_panel(ui, sh, t, fw_dir.as_deref());
        } else if !sh.st.txns.is_empty() {
            ui.add_space(6.0);
            hint(
                ui,
                &p,
                "Нажмите на любую строку в журнале выше — ниже откроется пошаговая цепочка формирования ответа от сети до C-кода в редакторе.",
            );
        }
    }
}

fn show_trace_panel(ui: &mut egui::Ui, sh: &Shared, t: &crate::worker::Txn, fw_dir: Option<&std::path::Path>) {
    let p = sh.pal;
    let steps = trace::build_trace_for(t, sh.cfg.kind());
    card(ui, &p, &format!("Подробный разбор: 0x{:02x} {} ({:.1} мс)", t.tag, t.what, t.ms), |ui| {
        ui.horizontal_wrapped(|ui| {
            if t.external && t.what.starts_with("UGCTL") {
                badge(ui, &p, "Запрос UGCTL через мост H7 Studio", p.accent);
            } else if t.external {
                badge(ui, &p, "Внешний запрос (ugctl-node / UGCTL)", p.clk);
            } else {
                badge(ui, &p, "Запрос H7 Studio", p.muted);
            }
            badge(ui, &p, if t.ok { "OK" } else { "ОШИБКА" }, if t.ok { p.ok } else { p.err });
            ui.label(RichText::new(&t.result).color(p.fg2));
            if let Some(d) = &t.diff {
                badge(ui, &p, &format!("≠ виртуальная плата: {d}"), p.err);
            }
            if ui.small_button("§ .proto").on_hover_text("Открыть схему этого сообщения в справочнике .proto").clicked()
            {
                let msg = match t.tag {
                    frame::TAG_SEND_COMMAND => Some("CommandRequest".into()),
                    frame::TAG_GET_DEVICES => Some("GetDeviceResponse".into()),
                    frame::TAG_GET_BLOCK_STATUS => Some("GetBlockStatusResponse".into()),
                    _ => None,
                };
                sh.act(Act::OpenProto(msg));
            }
        });
        ui.add_space(6.0);

        for s in &steps {
            egui::Frame::new()
                .fill(p.panel2)
                .stroke(egui::Stroke::new(1.0, p.line))
                .corner_radius(8)
                .inner_margin(egui::Margin::same(10))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        badge(ui, &p, &format!("Шаг {}", s.num), p.accent);
                        ui.label(RichText::new(&s.title).strong().color(p.fg));
                    });
                    ui.add_space(2.0);
                    para(ui, &p, &s.summary);
                    if !s.details.is_empty() {
                        ui.add_space(4.0);
                        egui::Grid::new(("tr_det", s.num)).num_columns(2).spacing([14.0, 3.0]).show(ui, |ui| {
                            for (k, v) in &s.details {
                                kv(ui, &p, k, v.as_str());
                            }
                        });
                    }
                    if !s.refs.is_empty() {
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("Код:").small().color(p.muted));
                            for r in &s.refs {
                                let ln = r.resolve_line(fw_dir);
                                let loc = match ln {
                                    Some(n) => format!("{}:{n}", r.rel_path),
                                    None => r.rel_path.clone(),
                                };
                                egui::Frame::new()
                                    .fill(mix(p.accent, 10.0, p.panel2))
                                    .stroke(egui::Stroke::new(1.0, p.line2))
                                    .corner_radius(6)
                                    .inner_margin(egui::Margin::symmetric(6, 2))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new(&r.label).small().strong().color(p.fg));
                                            ui.label(RichText::new(&loc).monospace().small().color(p.muted));
                                            if ui
                                                .small_button("Код")
                                                .on_hover_text("Показать внутри H7 Studio")
                                                .clicked()
                                            {
                                                sh.act(Act::OpenCode(r.rel_path.clone(), Some(r.anchor.clone())));
                                            }
                                            if ui
                                                .small_button("Редактор")
                                                .on_hover_text(format!("Открыть {loc} в редакторе"))
                                                .clicked()
                                            {
                                                sh.act(Act::OpenEditor(r.rel_path.clone(), Some(r.anchor.clone())));
                                            }
                                        });
                                    });
                            }
                        });
                    }
                });
            ui.add_space(6.0);
        }

        if fw_dir.is_some() && sh.st.vboard.is_some() {
            hint(
                    ui,
                    &p,
                    "Цикл отладки: нажмите «Редактор» на нужном шаге → поправьте C-код и сохраните (Ctrl+S) → нажмите «⟳ Пересобрать виртуальную плату» выше → повторите запрос в UGCTL.",
                );
        }
    });
}

/// Шапка «Журнала»: команды (обмен) и лог платы — два вида одного журнала.
pub fn journal_tabs(ui: &mut egui::Ui, sh: &Shared, sel: usize) {
    let p = sh.pal;
    ui.horizontal(|ui| {
        ui.label(RichText::new("Журнал").size(22.0).strong().color(p.fg));
        info(
            ui,
            &p,
            "Команды — кадры nanopb-TCP студии и UGCTL ([длина LE 4][тег][protobuf]); щелчок по строке — байты и разбор по шагам прошивки. Лог платы — строки USART3 (ugctl_log).",
        );
        ui.add_space(12.0);
        if let Some(i) = segments(ui, &p, &["Команды", "Лог платы"], sel) {
            sh.act(Act::Go(if i == 0 { View::Exchange } else { View::Log }));
        }
    });
    ui.add_space(6.0);
}
