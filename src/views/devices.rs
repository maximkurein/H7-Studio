//! Устройства роли: список из GetDevices, READ / WRITE, разбор read_data.

use crate::app::Shared;
use crate::core::catalog::{self, Kind};
use crate::core::frame;
use crate::core::pb;
use crate::widgets::*;
use crate::worker::Job;
use eframe::egui::{self, RichText};
use std::collections::BTreeMap;

pub struct St {
    sel: String,
    filter: String,
    on: bool,
    db: f32,
    hex: String,
    code: u32,
    pv: f32,
}

impl Default for St {
    fn default() -> Self {
        St { sel: String::new(), filter: String::new(), on: true, db: 10.0, hex: String::new(), code: 0, pv: 50.0 }
    }
}

pub fn show(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    super::no_exchange(ui, &sh.pal, sh.cfg.kind());
    let p = sh.pal;
    crate::kit::title(
        ui,
        &p,
        "Устройства",
        "Список отдаёт сама плата (GetDevices). Сначала READ; WRITE — по одной подсистеме, с прибором на выходе.",
    );
    if !sh.connected() {
        ui.label(RichText::new("Нет связи с платой — подключитесь на экране «Связь».").color(p.warn));
        return;
    }
    ui.horizontal(|ui| {
        ui.add(line_edit(&mut st.filter).hint_text("поиск: attenuator, bu_…"));
        if ui.button("⟳ GetDevices").clicked() {
            sh.job(Job::Devices);
        }
        ui.label(RichText::new(format!("{} устройств", sh.st.devices.len())).color(p.muted));
    });
    ui.add_space(6.0);
    let mut groups: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for d in &sh.st.devices {
        if st.filter.is_empty() || d.id.contains(&st.filter) {
            groups.entry(catalog::group_of(&d.id)).or_default().push(&d.id);
        }
    }
    ui.columns(2, |c| {
        card(&mut c[0], &p, "", |ui| {
            egui::ScrollArea::vertical().id_salt("devlist").max_height(620.0).show(ui, |ui| {
                ui.spacing_mut().interact_size.y = 0.0;
                ui.spacing_mut().item_spacing.y = 2.0;
                for (g, ids) in &groups {
                    ui.label(RichText::new(*g).strong().color(p.fg2));
                    for id in ids {
                        let k = catalog::kind_of(id);
                        let tag = match k {
                            Kind::Read => "R",
                            Kind::OnOff => "R/W вкл",
                            Kind::Db => "R/W дБ",
                            Kind::Hex => "R/W hex",
                            Kind::Code => "R/W код",
                            Kind::Process => "процесс",
                        };
                        ui.horizontal(|ui| {
                            if ui.selectable_label(st.sel == *id, RichText::new(*id).monospace()).clicked() {
                                st.sel = id.to_string();
                            }
                            ui.label(RichText::new(tag).small().color(p.muted));
                        });
                    }
                    ui.add_space(4.0);
                }
            });
        });
        card(&mut c[1], &p, if st.sel.is_empty() { "Выберите устройство" } else { &st.sel }, |ui| {
            if st.sel.is_empty() {
                return;
            }
            let id = st.sel.clone();
            let kind = catalog::kind_of(&id);
            ui.horizontal(|ui| {
                if primary(ui, &p, "READ").clicked() {
                    sh.job(Job::Command { device: id.clone(), cmd: pb::CMD_READ, payload: None });
                }
                if ui.button("INIT").clicked() {
                    sh.job(Job::Command { device: id.clone(), cmd: pb::CMD_INIT, payload: None });
                }
            });
            if kind != Kind::Read {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let payload = match kind {
                        Kind::OnOff => {
                            let label = if st.on { "вкл" } else { "выкл" };
                            ui.checkbox(&mut st.on, label);
                            if id.contains("led") {
                                Some(pb::Payload::SetLedState(pb::SetLedStatePayload { state: st.on }))
                            } else {
                                Some(pb::Payload::Generic(vec![st.on as u8]))
                            }
                        }
                        Kind::Db => {
                            ui.add(egui::DragValue::new(&mut st.db).range(0.0..=180.0).speed(0.25).suffix(" дБ"));
                            Some(pb::Payload::SetAttenuator(pb::SetAttenuatorPayload { attenuation_value_db: st.db }))
                        }
                        Kind::Code => {
                            let (max, _, _) = catalog::code_spec(&id).unwrap_or((255, 1, ""));
                            ui.add(egui::DragValue::new(&mut st.code).range(0..=max).prefix("код "));
                            catalog::payload_for(&id, st.code as f64)
                        }
                        Kind::Process => {
                            ui.add(egui::DragValue::new(&mut st.pv).speed(0.25).prefix("f32 LE "));
                            catalog::payload_for(&id, st.pv as f64)
                        }
                        _ => {
                            ui.label("generic_payload, hex:");
                            ui.add(line_edit(&mut st.hex).desired_width(180.0).hint_text("01 или 00 0a"));
                            frame::parse_hex(&st.hex).ok().map(pb::Payload::Generic)
                        }
                    };
                    let ok = payload.is_some() && sh.write_allowed();
                    if ui.add_enabled(ok, egui::Button::new(RichText::new("WRITE").color(p.warn))).clicked() {
                        sh.job(Job::Command { device: id.clone(), cmd: pb::CMD_WRITE, payload });
                    }
                });
                hint(ui, &p, match kind {
                    Kind::Db => "SetAttenuatorPayload (поле 6). Подтвердить генератором и измерителем мощности.",
                    Kind::OnOff => "generic_payload = [0|1]; светодиод — SetLedStatePayload. Подтвердить на выходе ключа.",
                    Kind::Code => catalog::code_spec(&id).map(|c| c.2).unwrap_or(""),
                    Kind::Process => "float32 LE. Удобнее — панель «Процесс» на экране «Регулировка».",
                    _ => "Байты как ждёт обработчик в прошивке (ЛЗП — 2 байта кода, МВОК — 1 байт, генератор СД — 4).",
                });
            }
            if kind != Kind::Read && !sh.write_allowed() {
                hint(ui, &p, "WRITE закрыт предохранителем: «🔓 запись закрыта» в верхней строке.");
            }
            ui.add_space(8.0);
            if let Some(r) = sh.st.last_cmd.as_ref().filter(|r| r.device == id) {
                let c = if r.status == 1 { p.ok } else { p.err };
                ui.horizontal(|ui| {
                    badge(ui, &p, pb::status_name(r.status), c);
                    ui.label(format!("{} · {:.1} мс", pb::cmd_name(r.cmd), r.ms));
                });
                ui.label(RichText::new(&r.message).color(p.fg2));
                egui::Grid::new("rd").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
                    kv(ui, &p, "read_data", frame::hex(&r.read_data));
                    if let Some(d) = &r.decoded {
                        kv(ui, &p, "блок", format!("0x{:02x}", d.block_id));
                        kv(ui, &p, "данные", frame::hex(&d.body));
                        kv(ui, &p, "CRC16", if d.crc_ok { "верна" } else { "НЕ сходится" });
                        if !d.meaning.is_empty() {
                            kv(ui, &p, "значение", &d.meaning);
                        }
                    }
                });
            }
        });
    });
}
