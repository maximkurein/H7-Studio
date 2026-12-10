//! Регулировка реальной платы: наблюдение за значениями с графиком, аттенюаторы и ключи
//! с чтением обратно после каждой записи, журнал «было → задано → стало» с откатом.

use crate::app::{Act, Shared};
use crate::core::catalog::{self, Kind};
use crate::core::session;
use crate::widgets::*;
use crate::worker::{fmt_value, Job, WatchItem};
use eframe::egui::{self, Color32, RichText, Sense, Stroke};
use std::collections::HashMap;

pub struct St {
    /// Набранное значение аттенюатора (ещё не записанное), по id.
    draft: HashMap<String, f32>,
    /// Значение с платы, по которому последний раз выставили `draft`.
    synced: HashMap<String, f64>,
    /// Писать сразу при нажатии ±шага и отпускании ползунка.
    live: bool,
    add: String,
}

impl Default for St {
    fn default() -> Self {
        St { draft: HashMap::new(), synced: HashMap::new(), live: true, add: String::new() }
    }
}

fn adjust(sh: &Shared, id: &str, v: f64) {
    if let Some(payload) = catalog::payload_for(id, v) {
        let requested = match catalog::kind_of(id) {
            Kind::Db => format!("{} дБ", fmt_value(v)),
            _ => {
                if v >= 0.5 {
                    "вкл".into()
                } else {
                    "выкл".into()
                }
            }
        };
        sh.job(Job::Adjust { device: id.to_string(), payload, requested, value: Some(v) });
    }
}

/// Текущее значение устройства: из наблюдения или из последней записи журнала.
fn known(sh: &Shared, id: &str) -> Option<f64> {
    sh.st.watch.iter().find(|w| w.id == id && w.ok).and_then(|w| w.value).or_else(|| sh.st.known.get(id).copied())
}

pub fn show(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    h1(
        ui,
        &p,
        "Регулировка",
        "Наблюдение за датчиками и состоянием, подстройка аттенюаторов и ключей. Каждая запись: READ до, WRITE, READ после — в журнал и в файл сеанса.",
    );
    if !sh.connected() {
        if let Some(rc) = &sh.st.reconnect {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new(format!(
                        "Связь с {} потеряна, переподключаюсь (попытка {})…",
                        rc.addr,
                        rc.attempts + 1
                    ))
                    .color(p.warn),
                );
            });
        } else {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Нет связи с платой.").color(p.warn));
                if primary(ui, &p, "Найти плату").clicked() {
                    sh.discover();
                }
                if crate::core::vboard::AVAILABLE && ui.button("Виртуальная плата").clicked() {
                    sh.connect_virtual();
                }
            });
        }
        ui.add_space(6.0);
    }
    let allowed = sh.write_allowed();
    ui.horizontal(|ui| {
        ui.checkbox(&mut st.live, "применять сразу")
            .on_hover_text("±шаг и ползунок пишут в плату без кнопки «Записать»");
        ui.separator();
        ui.label("опрос наблюдения");
        let mut ms = sh.cfg.watch_ms;
        egui::ComboBox::from_id_salt("watchms").selected_text(format!("{} мс", ms)).show_ui(ui, |ui| {
            for v in [200u64, 500, 1000, 2000, 5000] {
                ui.selectable_value(&mut ms, v, format!("{v} мс"));
            }
        });
        if ms != sh.cfg.watch_ms {
            sh.act(Act::WatchMs(ms));
        }
        ui.separator();
        if sh.connected() && !sh.st.link_virtual && sh.cfg.write_guard {
            if allowed {
                if ui.button(RichText::new("🔒 Закрыть запись").color(p.warn)).clicked() {
                    sh.act(Act::Arm(false));
                }
            } else if ui
                .button(RichText::new("🔓 Разрешить запись на плату").color(p.accent))
                .on_hover_text("Предохранитель снимается только для этой платы и этого адреса")
                .clicked()
            {
                sh.act(Act::Arm(true));
            }
        }
        if let Some(d) = &sh.st.session_dir {
            if ui.button("📁 Сеанс").on_hover_text(format!("Запись сеанса: {d}")).clicked() {
                sh.act(Act::Reveal(d.into()));
            }
        } else if ui.button("📁 Сеансы").on_hover_text("Запись сеанса выключена в Настройках").clicked()
        {
            sh.act(Act::Reveal(session::root()));
        }
    });
    if sh.connected() && !allowed {
        hint(ui, &p, "Запись на настоящую плату закрыта предохранителем: регуляторы только показывают значения.");
    }
    ui.add_space(6.0);

    ui.columns(2, |c| {
        watch_card(&mut c[0], sh, st);
        c[0].add_space(8.0);
        journal_card(&mut c[0], sh, allowed);
        adjust_card(&mut c[1], sh, st, allowed);
    });
}

fn watch_card(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    card(ui, &p, "Наблюдение", |ui| {
        let ids: Vec<String> = sh.st.watch.iter().map(|w| w.id.clone()).collect();
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("watchadd")
                .width(260.0)
                .selected_text(if st.add.is_empty() { "добавить устройство…" } else { &st.add })
                .show_ui(ui, |ui| {
                    for d in &sh.st.devices {
                        if !ids.contains(&d.id) {
                            ui.selectable_value(&mut st.add, d.id.clone(), RichText::new(&d.id).monospace());
                        }
                    }
                });
            if !st.add.is_empty() && !ids.contains(&st.add) {
                let mut v = ids.clone();
                v.push(std::mem::take(&mut st.add));
                sh.act(Act::Watch(v));
            }
            if ui.button("+ датчики").on_hover_text("Все температуры, напряжения и аттенюаторы роли").clicked()
            {
                let mut v = ids.clone();
                for d in &sh.st.devices {
                    let k = catalog::kind_of(&d.id);
                    let sensor = d.id.contains("temperature") || d.id.contains("voltage");
                    if (sensor || k == Kind::Db) && !v.contains(&d.id) {
                        v.push(d.id.clone());
                    }
                }
                sh.act(Act::Watch(v));
            }
            if !ids.is_empty() && ui.button("очистить графики").clicked() {
                sh.job(Job::WatchClear);
            }
        });
        if sh.st.devices.is_empty() {
            hint(ui, &p, "Список устройств появится после подключения (GetDevices).");
        }
        ui.add_space(4.0);
        if sh.st.watch.is_empty() {
            ui.label(
                RichText::new("Пусто. Добавьте устройства — студия будет читать их по кругу и строить графики.")
                    .color(p.muted),
            );
            return;
        }
        let mut remove: Option<String> = None;
        egui::Grid::new("watch").striped(true).num_columns(5).spacing([10.0, 4.0]).show(ui, |ui| {
            for w in &sh.st.watch {
                ui.label(RichText::new(short(&w.id)).monospace()).on_hover_text(&w.id);
                let c = if !w.ok {
                    p.err
                } else if !w.crc_ok {
                    p.warn
                } else {
                    p.fg
                };
                let mut val = RichText::new(&w.text).monospace().strong().color(c);
                if w.text.len() > 18 {
                    val = val.small();
                }
                ui.label(val).on_hover_text(format!(
                    "{}{} · {:.1} мс",
                    if w.crc_ok { "CRC верна" } else { "CRC НЕ сходится" },
                    if w.ok { "" } else { " · ошибка" },
                    w.ms
                ));
                spark(ui, &p, w);
                ui.label(RichText::new(range_text(w)).small().color(p.muted));
                if ui.small_button("✕").on_hover_text("убрать из наблюдения").clicked() {
                    remove = Some(w.id.clone());
                }
                ui.end_row();
            }
        });
        if let Some(r) = remove {
            sh.act(Act::Watch(ids.into_iter().filter(|i| *i != r).collect()));
        }
    });
}

fn short(id: &str) -> &str {
    id.strip_prefix("bu_").or_else(|| id.strip_prefix("bz_")).unwrap_or(id)
}

fn range_text(w: &WatchItem) -> String {
    let (mut lo, mut hi) = (f64::MAX, f64::MIN);
    for (_, v) in &w.hist {
        lo = lo.min(*v);
        hi = hi.max(*v);
    }
    if w.hist.len() < 2 {
        String::new()
    } else {
        format!("{} … {}", fmt_value(lo), fmt_value(hi))
    }
}

/// Мини-график истории значения.
fn spark(ui: &mut egui::Ui, p: &crate::theme::Pal, w: &WatchItem) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(170.0, 26.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, p.panel3);
    if w.hist.len() < 2 {
        return;
    }
    let (t0, t1) = (w.hist.front().unwrap().0, w.hist.back().unwrap().0);
    let (mut lo, mut hi) = (f64::MAX, f64::MIN);
    for (_, v) in &w.hist {
        lo = lo.min(*v);
        hi = hi.max(*v);
    }
    if (hi - lo).abs() < 1e-9 {
        lo -= 1.0;
        hi += 1.0;
    }
    let span = (t1 - t0).max(1e-6);
    let r = rect.shrink(3.0);
    let pts: Vec<egui::Pos2> = w
        .hist
        .iter()
        .map(|(t, v)| {
            egui::pos2(
                r.left() + ((t - t0) / span) as f32 * r.width(),
                r.bottom() - ((v - lo) / (hi - lo)) as f32 * r.height(),
            )
        })
        .collect();
    painter.add(egui::Shape::line(pts, Stroke::new(1.5_f32, p.accent)));
    if let Some(pos) = resp.hover_pos() {
        let t = t0 + ((pos.x - r.left()) / r.width()) as f64 * span;
        if let Some((_, v)) = w.hist.iter().min_by(|a, b| (a.0 - t).abs().total_cmp(&(b.0 - t).abs())) {
            resp.on_hover_text(format!(
                "{} в {} · {} точек за {:.0} с",
                fmt_value(*v),
                crate::fmt::clock(t),
                w.hist.len(),
                span
            ));
        }
    }
}

fn adjust_card(ui: &mut egui::Ui, sh: &Shared, st: &mut St, allowed: bool) {
    let p = sh.pal;
    card(ui, &p, "Аттенюаторы и ключи", |ui| {
        let atts: Vec<&str> =
            sh.st.devices.iter().map(|d| d.id.as_str()).filter(|id| catalog::kind_of(id) == Kind::Db).collect();
        let keys: Vec<&str> =
            sh.st.devices.iter().map(|d| d.id.as_str()).filter(|id| catalog::kind_of(id) == Kind::OnOff).collect();
        if atts.is_empty() && keys.is_empty() {
            ui.label(RichText::new("У этой роли нет регулируемых устройств (или нет связи).").color(p.muted));
            return;
        }
        let busy = sh.st.busy.is_some();
        for id in atts {
            let (step, max, what) = catalog::att_spec(id);
            let cur = known(sh, id);
            if let Some(c) = cur {
                // плата сообщила новое значение — регулятор встаёт на него
                if st.synced.get(id) != Some(&c) {
                    st.synced.insert(id.to_string(), c);
                    st.draft.insert(id.to_string(), c as f32);
                }
            }
            let v = st.draft.entry(id.to_string()).or_insert_with(|| cur.unwrap_or(0.0) as f32);
            let mut apply: Option<f32> = None;
            egui::Frame::new().fill(p.panel2).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 6)).show(
                ui,
                |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(short(id)).monospace().strong()).on_hover_text(format!("{id}\n{what}"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let txt =
                                cur.map(|c| format!("на плате {} дБ", fmt_value(c))).unwrap_or("на плате ?".into());
                            ui.label(RichText::new(txt).monospace().color(p.fg2));
                            if ui.small_button("READ").clicked() {
                                sh.job(Job::Command {
                                    device: id.into(),
                                    cmd: crate::core::pb::CMD_READ,
                                    payload: None,
                                });
                                if !sh.st.watch.iter().any(|w| w.id == id) {
                                    let mut w: Vec<String> = sh.st.watch.iter().map(|w| w.id.clone()).collect();
                                    w.push(id.into());
                                    sh.act(Act::Watch(w));
                                }
                            }
                        });
                    });
                    ui.add_enabled_ui(allowed && !busy, |ui| {
                        ui.horizontal(|ui| {
                            for (lbl, d) in [("−5", -5.0), ("−1", -1.0), ("−шаг", -step)] {
                                if ui.button(lbl).on_hover_text(format!("{} дБ", fmt_value(d as f64))).clicked() {
                                    *v = catalog::att_snap(id, *v + d);
                                    if st.live {
                                        apply = Some(*v);
                                    }
                                }
                            }
                            let r = ui.add(
                                egui::DragValue::new(v).range(0.0..=max).speed(step).fixed_decimals(2).suffix(" дБ"),
                            );
                            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                *v = catalog::att_snap(id, *v);
                                apply = Some(*v);
                            }
                            for (lbl, d) in [("+шаг", step), ("+1", 1.0), ("+5", 5.0)] {
                                if ui.button(lbl).on_hover_text(format!("+{} дБ", fmt_value(d as f64))).clicked() {
                                    *v = catalog::att_snap(id, *v + d);
                                    if st.live {
                                        apply = Some(*v);
                                    }
                                }
                            }
                            let dirty = cur.is_none_or(|c| (c as f32 - *v).abs() > step / 2.0);
                            if ui
                                .add_enabled(dirty, egui::Button::new(RichText::new("Записать").color(p.warn)))
                                .clicked()
                            {
                                *v = catalog::att_snap(id, *v);
                                apply = Some(*v);
                            }
                        });
                        ui.spacing_mut().slider_width = (ui.available_width() - 16.0).max(120.0);
                        let r = ui.add(egui::Slider::new(v, 0.0..=max).step_by(step as f64).show_value(false));
                        if r.drag_stopped() && st.live {
                            apply = Some(catalog::att_snap(id, *v));
                        }
                    });
                },
            );
            if let Some(a) = apply {
                adjust(sh, id, a as f64);
            }
            ui.add_space(4.0);
        }
        if !keys.is_empty() {
            ui.add_space(4.0);
            ui.label(RichText::new("Ключи и питание").strong().color(p.fg2));
            egui::Grid::new("keys").num_columns(3).spacing([12.0, 4.0]).show(ui, |ui| {
                for id in keys {
                    let cur = known(sh, id).map(|v| v >= 0.5);
                    ui.label(RichText::new(short(id)).monospace()).on_hover_text(id);
                    let (t, c) = match cur {
                        Some(true) => ("вкл", p.ok),
                        Some(false) => ("выкл", p.muted),
                        None => ("?", p.muted),
                    };
                    badge(ui, &p, t, c);
                    ui.horizontal(|ui| {
                        ui.add_enabled_ui(allowed && !busy, |ui| {
                            if ui.selectable_label(cur == Some(true), "ВКЛ").clicked() {
                                adjust(sh, id, 1.0);
                            }
                            if ui.selectable_label(cur == Some(false), "ВЫКЛ").clicked() {
                                adjust(sh, id, 0.0);
                            }
                        });
                    });
                    ui.end_row();
                }
            });
        }
        hint(
            ui,
            &p,
            "Результат подтверждайте прибором на выходе тракта: студия видит только то, что ответила прошивка.",
        );
    });
}

fn journal_card(ui: &mut egui::Ui, sh: &Shared, allowed: bool) {
    let p = sh.pal;
    card(ui, &p, "Журнал записей", |ui| {
        ui.horizontal(|ui| {
            let n = sh.st.writes.len();
            let bad = sh.st.writes.iter().filter(|w| w.verified() == Some(false)).count();
            ui.label(RichText::new(format!("{n} записей")).color(p.muted));
            if bad > 0 {
                badge(ui, &p, &format!("расхождений {bad}"), p.err);
            }
            if n > 0 && ui.small_button("очистить").clicked() {
                sh.job(Job::ClearWrites);
            }
        });
        if sh.st.writes.is_empty() {
            hint(ui, &p, "Здесь появится каждая запись: значение до, заданное, прочитанное обратно и кнопка отката.");
            return;
        }
        egui::ScrollArea::vertical().id_salt("writes").max_height(260.0).show(ui, |ui| {
            egui::Grid::new("wj").striped(true).num_columns(7).spacing([12.0, 4.0]).show(ui, |ui| {
                for h in ["время", "устройство", "было", "задано", "стало", "итог", ""]
                {
                    ui.label(RichText::new(h).strong().color(p.fg2));
                }
                ui.end_row();
                for w in sh.st.writes.iter().rev() {
                    ui.label(RichText::new(crate::fmt::clock(w.t)).monospace().small().color(p.muted));
                    ui.label(RichText::new(short(&w.device)).monospace()).on_hover_text(&w.device);
                    ui.label(RichText::new(&w.before_text).monospace());
                    ui.label(RichText::new(&w.requested).monospace());
                    ui.label(RichText::new(&w.readback_text).monospace());
                    let (t, c): (String, Color32) = match w.verified() {
                        Some(true) => ("сошлось".into(), p.ok),
                        Some(false) if w.status != 1 => (crate::core::pb::status_name(w.status).into(), p.err),
                        Some(false) => ("расходится".into(), p.err),
                        None => (format!("{} мс", w.ms as u32), p.muted),
                    };
                    badge(ui, &p, &t, c);
                    let back = w.before.filter(|_| catalog::payload_for(&w.device, 0.0).is_some());
                    if let Some(b) = back {
                        if ui
                            .add_enabled(allowed, egui::Button::new("↶ вернуть").small())
                            .on_hover_text(format!("Записать прежнее значение {}", w.before_text))
                            .clicked()
                        {
                            adjust(sh, &w.device, b);
                        }
                    } else {
                        ui.label("");
                    }
                    ui.end_row();
                }
            });
        });
    });
}
