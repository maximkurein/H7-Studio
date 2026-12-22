//! Регулировка реальной платы: наблюдение за значениями с графиком, аттенюаторы и ключи
//! с чтением обратно после каждой записи, журнал «было → задано → стало» с откатом.

use crate::app::{Act, Shared};
use crate::core::blockinfo as bi;
use crate::core::catalog::{self, Kind};
use crate::core::frame;
use crate::core::pb;
use crate::core::session;
use crate::kit::*;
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
    tab: Tab,
    p_start: f32,
    p_max: f32,
    p_disc: f32,
    p_val: f32,
    p_speed: f32,
    /// Слово генератора СД, hex.
    sd_word: String,
    /// Аттенюатор, открытый для регулировки (плитка на схеме).
    sel_att: Option<String>,
    /// Последнее увиденное значение и когда его поменял UGCTL — для подсветки плитки.
    seen: HashMap<String, f64>,
    flash: HashMap<String, std::time::Instant>,
    /// Запись UGCTL, после которой на плате не то, что он просил (или ошибка): красная рамка.
    flash_bad: HashMap<String, std::time::Instant>,
    /// Время последней записи журнала, которую уже разобрали для подсветки.
    writes_seen: f64,
    /// Для какого соединения «Состояние» уже прочитало датчики при открытии.
    pub(crate) state_read: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Path,
    Process,
}

impl Default for St {
    fn default() -> Self {
        St {
            draft: HashMap::new(),
            synced: HashMap::new(),
            live: true,
            add: String::new(),
            // обход экранов для скриншотов может открыть нужную вкладку
            tab: match std::env::var("APP_SHOTS_TAB").as_deref() {
                Ok("process") => Tab::Process,
                _ => Tab::Path,
            },
            p_start: 50.0,
            p_max: 180.0,
            p_disc: 0.25,
            p_val: 50.0,
            p_speed: 0.0,
            sd_word: "00 40 00 00".into(),
            sel_att: None,
            seen: HashMap::new(),
            flash: HashMap::new(),
            flash_bad: HashMap::new(),
            writes_seen: 0.0,
            state_read: None,
        }
    }
}

/// Префикс роли устройств (`bu` / `bz`) по списку GetDevices или роли платы.
pub(crate) fn prefix(sh: &Shared) -> &'static str {
    if sh.st.devices.iter().any(|d| d.id.starts_with("bz_")) {
        "bz"
    } else if sh.st.devices.iter().any(|d| d.id.starts_with("bu_")) {
        "bu"
    } else {
        sh.st.board_role().map(|r| r.prefix()).unwrap_or("bu")
    }
}

fn has(sh: &Shared, id: &str) -> bool {
    sh.st.devices.iter().any(|d| d.id == id)
}

pub(crate) fn read(sh: &Shared, id: &str) {
    sh.job(Job::Command { device: id.to_string(), cmd: pb::CMD_READ, payload: None });
}

fn adjust(sh: &Shared, id: &str, v: f64) {
    if let Some(payload) = catalog::payload_for(id, v) {
        let requested = match catalog::kind_of(id) {
            Kind::Db => format!("{} дБ", fmt_value(v)),
            Kind::Code => format!("код {}", fmt_value(v)),
            Kind::Process => {
                format!("{} {}", fmt_value(v), if id.contains("speed") { "/с" } else { catalog::process_limits(id).2 })
            }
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
    super::no_exchange(ui, &sh.pal, sh.cfg.kind());
    let p = sh.pal;
    title(
        ui,
        &p,
        "Регулировка",
        "Тракт и процесс — всё, что есть в протоколе UGCTL, кроме памяти. Каждая запись: READ до, WRITE, READ после — в журнал справа (с откатом) и в файл сеанса. Значения, изменённые UGCTL через мост, обновляются сами.",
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
                if (crate::core::vboard::AVAILABLE || crate::core::editor::resolve_fw_dir(&sh.cfg).is_some())
                    && ui.button("Виртуальная плата").clicked()
                {
                    sh.connect_virtual();
                }
            });
        }
        ui.add_space(6.0);
    }
    let allowed = sh.write_allowed();
    ui.horizontal(|ui| {
        if let Some(i) = segments(ui, &p, &["Тракт", "Процесс"], st.tab as usize) {
            st.tab = [Tab::Path, Tab::Process][i];
        }
        ui.add_space(12.0);
        ui.checkbox(&mut st.live, "применять сразу")
            .on_hover_text("±шаг и ползунок пишут в плату без кнопки «Записать»");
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
        alert(
            ui,
            &p,
            p.warn,
            "Запись закрыта замком 🔒 — значения только показываются. Открыть: кнопка «Разрешить запись» выше.",
        );
    }
    ui.add_space(6.0);

    ui.add_space(6.0);
    match st.tab {
        Tab::Path => {
            path_map(ui, sh, st);
            ui.add_space(8.0);
            ui.columns(2, |c| {
                adjust_card(&mut c[0], sh, st, allowed);
                journal_card(&mut c[1], sh, allowed);
            })
        }
        Tab::Process => ui.columns(2, |c| {
            process_card(&mut c[0], sh, st, allowed);
            journal_card(&mut c[1], sh, allowed);
        }),
    }
}

pub(crate) fn watch_card(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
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

pub(crate) fn short(id: &str) -> &str {
    id.strip_prefix("bu_").or_else(|| id.strip_prefix("bz_")).unwrap_or(id)
}

/// Короткое человеческое имя устройства для плиток и переключателей (полный id — в подсказке).
pub(crate) fn nice(id: &str) -> String {
    let s = short(id);
    let num = |pre: &str| s.strip_prefix(pre).map(|n| n.to_string());
    if let Some(n) = num("temperature_sensor_") {
        return format!("Температура {n}");
    }
    if let Some(n) = num("voltage_indicator_") {
        return format!("Напряжение {n}");
    }
    if let Some(n) = num("rfswitch_s") {
        return format!("S{n}");
    }
    if let Some(a) = s.strip_prefix("attenuator_") {
        return match a {
            "output" => "Выходной".into(),
            "input" => "Входной".into(),
            "msv" => "МСВ".into(),
            "pom" => "ПОМ".into(),
            "sd" => "СД".into(),
            "correcting" => "Корректирующий".into(),
            o => o.to_uppercase(),
        };
    }
    match s {
        "rf_amp_input_lna" => "МШУ входа".into(),
        "rf_amp_diag" => "Усилитель диагн.".into(),
        "fan_control" => "Вентилятор".into(),
        "led_control" => "Светодиод".into(),
        o => o.replace('_', " "),
    }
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
pub(crate) fn spark(ui: &mut egui::Ui, p: &crate::theme::Pal, w: &WatchItem) {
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
    card(ui, &p, "", |ui| {
        let atts: Vec<&str> =
            sh.st.devices.iter().map(|d| d.id.as_str()).filter(|id| catalog::kind_of(id) == Kind::Db).collect();
        let keys: Vec<&str> =
            sh.st.devices.iter().map(|d| d.id.as_str()).filter(|id| catalog::kind_of(id) == Kind::OnOff).collect();
        if atts.is_empty() && keys.is_empty() {
            ui.label(RichText::new("У этой роли нет регулируемых устройств (или нет связи).").color(p.muted));
            return;
        }
        let busy = sh.st.busy.is_some();
        if st.sel_att.as_ref().is_none_or(|s| !atts.contains(&s.as_str())) {
            st.sel_att = atts.first().map(|s| s.to_string());
        }
        for id in atts.into_iter().filter(|id| st.sel_att.as_deref() == Some(*id)) {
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
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(format!("{} · {}", nice(id), short(id))).strong())
                            .on_hover_text(format!("{id}\n{what}"));
                        ui.label(
                            RichText::new(format!(
                                "0–{} дБ, шаг {}",
                                fmt_value(max as f64),
                                fmt_value(step as f64)
                            ))
                            .small()
                            .color(p.muted),
                        )
                        .on_hover_text("Значение округляется до шага и не выходит за диапазон ещё в студии; прошивка 1.1+ отвечает ошибкой на значения вне диапазона.");
                        // без прижатия вправо: на узком окне строка переносится, а не наезжает
                        {
                            let txt =
                                cur.map(|c| format!("на плате {} дБ", fmt_value(c))).unwrap_or("на плате ?".into());
                            ui.add(egui::Label::new(RichText::new(txt).monospace().color(p.fg2)).extend());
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
                        }
                    });
                    ui.add_enabled_ui(allowed && !busy, |ui| {
                        ui.horizontal_wrapped(|ui| {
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
        let codes: Vec<&str> =
            sh.st.devices.iter().map(|d| d.id.as_str()).filter(|id| catalog::kind_of(id) == Kind::Code).collect();
        if !codes.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new("Коды").strong().color(p.fg2));
            egui::Grid::new("codes").num_columns(3).spacing([12.0, 4.0]).show(ui, |ui| {
                for id in codes {
                    let (max, _, what) = catalog::code_spec(id).unwrap_or((255, 1, ""));
                    let cur = known(sh, id);
                    ui.label(RichText::new(short(id)).monospace()).on_hover_text(format!("{id}\n{what}"));
                    ui.label(
                        RichText::new(cur.map(|c| format!("{} (0x{:x})", c as u32, c as u32)).unwrap_or("?".into()))
                            .monospace()
                            .color(p.fg2),
                    );
                    if let Some(c) = cur {
                        if st.synced.get(id) != Some(&c) {
                            st.synced.insert(id.to_string(), c);
                            st.draft.insert(id.to_string(), c as f32);
                        }
                    }
                    let v = st.draft.entry(id.to_string()).or_insert(cur.unwrap_or(0.0) as f32);
                    let mut apply = None;
                    ui.add_enabled_ui(allowed && !busy, |ui| {
                        ui.horizontal(|ui| {
                            if ui.small_button("−").clicked() {
                                *v = (*v - 1.0).max(0.0);
                                if st.live {
                                    apply = Some(*v);
                                }
                            }
                            let r =
                                ui.add(egui::DragValue::new(v).range(0.0..=max as f32).speed(1.0).fixed_decimals(0));
                            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                apply = Some(*v);
                            }
                            if ui.small_button("+").clicked() {
                                *v = (*v + 1.0).min(max as f32);
                                if st.live {
                                    apply = Some(*v);
                                }
                            }
                            if ui.small_button("Записать").clicked() {
                                apply = Some(*v);
                            }
                            if id.ends_with("_lzp") {
                                ui.label(RichText::new(format!("≈ {:.3} м", *v as f64 / 511.5)).small().color(p.muted))
                                    .on_hover_text("точная задержка ЛЗП: код / 511,5 (как bz_process_apply_delay)");
                            } else if id.contains("_mvok_") {
                                ui.label(RichText::new("шаг 2 м").small().color(p.muted));
                            }
                        });
                    });
                    ui.end_row();
                    if let Some(a) = apply {
                        adjust(sh, id, a.round() as f64);
                    }
                }
            });
        }
        let gen = format!("{}_sd_generator", prefix(sh));
        let det = format!("{}_sd_detector", prefix(sh));
        if has(sh, &gen) || has(sh, &det) {
            ui.add_space(6.0);
            ui.label(RichText::new("Самодиагностика (СД)").strong().color(p.fg2));
            if has(sh, &gen) {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("генератор G1").monospace()).on_hover_text(format!(
                        "{gen}: 4 байта слова синтезатора по SPI_G1 + LE (по умолчанию 00 40 00 00)"
                    ));
                    ui.add(line_edit(&mut st.sd_word).desired_width(110.0).font(egui::TextStyle::Monospace));
                    let bytes = frame::parse_hex(&st.sd_word).ok().filter(|b| b.len() == 4);
                    if ui
                        .add_enabled(
                            allowed && bytes.is_some(),
                            egui::Button::new(RichText::new("Записать").color(p.warn)),
                        )
                        .clicked()
                    {
                        if let Some(b) = bytes {
                            sh.job(Job::Adjust {
                                device: gen.clone(),
                                payload: pb::Payload::Generic(b),
                                requested: st.sd_word.clone(),
                                value: None,
                            });
                        }
                    }
                });
            }
            if has(sh, &det) {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("детектор ADC15").monospace());
                    let v =
                        sh.st.reads.get(&det).and_then(|r| r.decoded.as_ref()).and_then(|d| frame::value_for(&det, d));
                    ui.label(
                        RichText::new(v.map(|v| format!("0x{:03x} ({})", v as u32, v as u32)).unwrap_or("?".into()))
                            .monospace(),
                    );
                    if ui.small_button("READ").clicked() {
                        read(sh, &det);
                    }
                    if ui.small_button("в наблюдение").clicked() {
                        add_watch(sh, &det);
                    }
                });
            }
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
        egui::ScrollArea::both().id_salt("writes").max_height(260.0).show(ui, |ui| {
            egui::Grid::new("wj").striped(true).num_columns(8).spacing([12.0, 4.0]).show(ui, |ui| {
                for h in ["время", "кто", "устройство", "было", "задано", "стало", "итог", ""]
                {
                    ui.label(RichText::new(h).strong().color(p.fg2));
                }
                ui.end_row();
                for w in sh.st.writes.iter().rev() {
                    ui.label(RichText::new(crate::fmt::clock(w.t)).monospace().size(11.5).color(p.muted));
                    match &w.by {
                        Some(peer) => {
                            ui.label(RichText::new("UGCTL").small().color(p.warn))
                                .on_hover_text(format!("UGCTL с {peer}"));
                        }
                        None => {
                            ui.label(RichText::new("студия").small().color(p.muted));
                        }
                    }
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
                    ui.scope(|ui| {
                        // в ячейке сетки ширина прошлого кадра: без запаса плашка перенесёт слово
                        ui.set_min_width(76.0);
                        badge(ui, &p, &t, c)
                    })
                    .response
                    .on_hover_text(&w.message);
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

fn add_watch(sh: &Shared, id: &str) {
    if !sh.st.watch.iter().any(|w| w.id == id) {
        let mut w: Vec<String> = sh.st.watch.iter().map(|w| w.id.clone()).collect();
        w.push(id.into());
        sh.act(Act::Watch(w));
    }
}

fn process_card(ui: &mut egui::Ui, sh: &Shared, st: &mut St, allowed: bool) {
    let p = sh.pal;
    let pre = prefix(sh);
    let val_id = if pre == "bz" { "bz_block_delay".to_string() } else { "bu_block_attenuation".to_string() };
    let spd_id = format!("{pre}_block_speed_direction");
    let (lo, hi, unit) = catalog::process_limits(&val_id);
    let what = if pre == "bz" {
        "задержка (МВОК + ЛЗП)"
    } else {
        "ослабление (аттенюатор RUDAT)"
    };
    card(ui, &p, &format!("Процесс: {what}"), |ui| {
        para(
            ui,
            &p,
            &format!(
                "Плата сама шагает значением от старта к максимуму с заданной скоростью. Пределы прошивки {}…{} {unit}. Знак скорости — направление, 0 — стоит.",
                fmt_value(lo as f64),
                fmt_value(hi as f64)
            ),
        );
        ui.add_space(4.0);
        let cur = known(sh, &val_id);
        let spd = known(sh, &spd_id);
        let busy_flag = block_status(sh).map(|b| b.status & (1 << 4) != 0);
        egui::Grid::new("proc_now").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
            kv(ui, &p, "значение", cur.map(|v| format!("{} {unit}", fmt_value(v))).unwrap_or("?".into()));
            kv(ui, &p, "скорость", spd.map(|v| format!("{} {unit}/с", fmt_value(v))).unwrap_or("?".into()));
            kv(
                ui,
                &p,
                "идёт",
                match busy_flag {
                    Some(true) => "да (BLOCK_STATE: BUSY)",
                    Some(false) => "нет",
                    None => "? — прочитайте BLOCK_STATE",
                },
            );
        });
        ui.horizontal(|ui| {
            if ui.button("READ всё").clicked() {
                read(sh, &val_id);
                read(sh, &spd_id);
                read(sh, &format!("{pre}_block_state"));
            }
            if ui.button("значение в наблюдение").on_hover_text("график значения процесса во время хода").clicked()
            {
                add_watch(sh, &val_id);
            }
        });
        ui.separator();
        ui.add_enabled_ui(allowed && sh.st.busy.is_none(), |ui| {
            ui.label(RichText::new("Диапазон (INIT)").strong().color(p.fg2));
            ui.horizontal(|ui| {
                ui.label("старт");
                ui.add(egui::DragValue::new(&mut st.p_start).range(lo..=hi).speed(0.25).suffix(format!(" {unit}")));
                ui.label("максимум");
                ui.add(egui::DragValue::new(&mut st.p_max).range(lo..=hi).speed(0.25).suffix(format!(" {unit}")));
                ui.label("дискрет");
                ui.add(
                    egui::DragValue::new(&mut st.p_disc).range(0.0001..=1000.0).speed(0.05).suffix(format!(" {unit}")),
                );
            });
            let ok = st.p_max > st.p_start && st.p_disc > 0.0;
            if ui
                .add_enabled(ok, egui::Button::new(RichText::new("Задать диапазон (INIT)").color(p.warn)))
                .on_hover_text("[START_F32_LE][MAX_F32_LE][DISCRETE_F32_LE]; значение встаёт на старт")
                .clicked()
            {
                let mut b = st.p_start.to_le_bytes().to_vec();
                b.extend(st.p_max.to_le_bytes());
                b.extend(st.p_disc.to_le_bytes());
                sh.job(Job::Command {
                    device: val_id.clone(),
                    cmd: pb::CMD_INIT,
                    payload: Some(pb::Payload::Generic(b)),
                });
                read(sh, &val_id);
            }
            if !ok {
                hint(ui, &p, "Максимум должен быть больше старта, дискрет больше нуля.");
            }
            ui.add_space(4.0);
            ui.label(RichText::new("Значение и скорость").strong().color(p.fg2));
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut st.p_val).range(lo..=hi).speed(0.25).suffix(format!(" {unit}")));
                if ui.button(RichText::new("Записать значение").color(p.warn)).clicked() {
                    adjust(sh, &val_id, st.p_val as f64);
                }
            });
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut st.p_speed).speed(0.1).suffix(format!(" {unit}/с")));
                if ui.button(RichText::new("Задать скорость").color(p.warn)).clicked() {
                    adjust(sh, &spd_id, st.p_speed as f64);
                }
                for v in [-5.0f32, -1.0, 0.0, 1.0, 5.0] {
                    if ui.small_button(fmt_value(v as f64)).clicked() {
                        st.p_speed = v;
                        adjust(sh, &spd_id, v as f64);
                    }
                }
            });
            ui.add_space(4.0);
            ui.label(RichText::new("SYSTEM (system_controller)").strong().color(p.fg2));
            ui.horizontal(|ui| {
                for (lbl, act, c, tip) in [
                    ("▶ ПУСК", 1u8, p.ok, "0x01 — процесс пошёл"),
                    ("■ СТОП", 0u8, p.warn, "0x00 — ручной стоп"),
                    ("⚡ Внешнее прерывание", 2u8, p.err, "0x02 — как сигнал прерывания извне"),
                ] {
                    if ui.button(RichText::new(lbl).color(c)).on_hover_text(tip).clicked() {
                        sh.job(Job::Command {
                            device: "system_controller".into(),
                            cmd: pb::CMD_WRITE,
                            payload: Some(pb::Payload::Generic(vec![act])),
                        });
                        read(sh, &format!("{pre}_block_state"));
                    }
                }
            });
        });
        let mine = [val_id.as_str(), spd_id.as_str(), "system_controller"];
        if let Some(r) = sh.st.last_cmd.as_ref().filter(|r| mine.contains(&r.device.as_str())) {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                badge(ui, &p, pb::status_name(r.status), if r.status == 1 { p.ok } else { p.err });
                ui.label(
                    RichText::new(format!("{} {} · {}", pb::cmd_name(r.cmd), r.device, r.message)).small().color(p.fg2),
                );
            });
        }
    });
}

pub(crate) fn block_status(sh: &Shared) -> Option<bi::BlockState> {
    let id = format!("{}_block_state", prefix(sh));
    sh.st
        .reads
        .get(&id)
        .filter(|r| r.status == 1)
        .and_then(|r| r.decoded.as_ref())
        .and_then(|d| bi::block_state(&d.body))
}

pub(crate) fn block_card(ui: &mut egui::Ui, sh: &Shared, allowed: bool) {
    let p = sh.pal;
    let pre = prefix(sh);
    card(ui, &p, "Состояние блока (BLOCK_STATE)", |ui| {
        let id = format!("{pre}_block_state");
        ui.horizontal(|ui| {
            if primary(ui, &p, "READ").clicked() {
                read(sh, &id);
            }
            hint(ui, &p, "статус, код ошибки и маски аварий/предупреждений по порогам датчиков");
        });
        match block_status(sh) {
            None => hint(ui, &p, "Ещё не читали."),
            Some(b) => {
                ui.horizontal_wrapped(|ui| {
                    for (bit, name) in bi::STATUS_BITS {
                        let on = b.status & (1 << bit) != 0;
                        let c = match (bit, on) {
                            (_, false) => p.muted,
                            (5, true) => p.err,
                            (4, true) => p.warn,
                            _ => p.ok,
                        };
                        let short_name = name.split(' ').next().unwrap_or(name);
                        badge(ui, &p, if on { name } else { short_name }, c);
                    }
                });
                let role =
                    sh.st.board_role().unwrap_or(if pre == "bz" { catalog::Role::Bz } else { catalog::Role::Bu });
                let list = |m: &[u8; 6]| {
                    let v: Vec<String> = bi::channels(role, m).into_iter().map(bi::channel_name).collect();
                    if v.is_empty() {
                        "нет".to_string()
                    } else {
                        v.join(", ")
                    }
                };
                egui::Grid::new("bs").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
                    kv(ui, &p, "слово статуса", format!("0x{:02x}", b.status));
                    kv(ui, &p, "ошибка", format!("0x{:02x} — {}", b.err, bi::err_name(b.err)));
                    kv(ui, &p, "уровень", bi::severity_name(b.severity));
                    kv(ui, &p, "аварии", list(&b.fault));
                    kv(ui, &p, "предупреждения", list(&b.warn));
                    kv(ui, &p, "meta", format!("0x{:02x}", b.meta));
                });
            }
        }
    });
    ui.add_space(8.0);
    card(ui, &p, "Время, версия, аптайм", |ui| {
        let ts = format!("{pre}_time_sync");
        let up = format!("{pre}_server_uptime");
        let fw = format!("{pre}_controller_firmware");
        let ser = format!("{pre}_controller_serial");
        ui.horizontal(|ui| {
            if ui.button("READ всё").clicked() {
                for id in [&ts, &up, &fw, &ser] {
                    read(sh, id);
                }
            }
            if ui
                .add_enabled(allowed, egui::Button::new(RichText::new("⏱ Синхронизировать с ПК").color(p.warn)))
                .on_hover_text("TIME_SYNC PARAM: [VER=1][FLAGS=0x01 система][UNIX_MS_BE] = часы этого компьютера")
                .clicked()
            {
                let now = chrono::Utc::now().timestamp_millis().max(0) as u64;
                sh.job(Job::Command {
                    device: ts.clone(),
                    cmd: pb::CMD_PARAM,
                    payload: Some(pb::Payload::Generic(bi::time_sync_payload(now))),
                });
                read(sh, &ts);
            }
        });
        let get = |id: &str| sh.st.reads.get(id).filter(|r| r.status == 1).and_then(|r| r.decoded.as_ref());
        egui::Grid::new("tsg").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
            let t = get(&ts).and_then(|d| bi::time_sync(&d.body));
            kv(
                ui,
                &p,
                "время платы",
                t.map(|(_, f, ms)| format!("{} (источник {})", bi::wall(ms), f & 0x03)).unwrap_or("—".into()),
            );
            kv(ui, &p, "аптайм", get(&up).map(|d| d.meaning.clone()).filter(|m| !m.is_empty()).unwrap_or("—".into()));
            kv(ui, &p, "прошивка", get(&fw).map(|d| d.meaning.clone()).filter(|m| !m.is_empty()).unwrap_or("—".into()));
            kv(
                ui,
                &p,
                "серийный номер",
                get(&ser)
                    .map(|d| {
                        let printable = d.body.iter().all(|b| (0x20..0x7f).contains(b));
                        if printable && !d.body.is_empty() {
                            format!("{} ({})", String::from_utf8_lossy(&d.body), frame::hex(&d.body))
                        } else {
                            frame::hex(&d.body)
                        }
                    })
                    .unwrap_or("—".into()),
            );
        });
    });
}

pub(crate) fn events_card(ui: &mut egui::Ui, sh: &Shared, allowed: bool) {
    let p = sh.pal;
    let id = format!("{}_event_log", prefix(sh));
    card(ui, &p, "Журнал событий (EVENT_LOG)", |ui| {
        ui.horizontal(|ui| {
            if primary(ui, &p, "READ").clicked() {
                read(sh, &id);
            }
            if ui
                .add_enabled(allowed, egui::Button::new(RichText::new("Очистить на плате").color(p.err)))
                .on_hover_text("WRITE в EVENT_LOG стирает журнал в ОЗУ платы")
                .clicked()
            {
                sh.job(Job::Command { device: id.clone(), cmd: pb::CMD_WRITE, payload: None });
                read(sh, &id);
            }
        });
        let parsed = sh
            .st
            .reads
            .get(&id)
            .filter(|r| r.status == 1)
            .and_then(|r| r.decoded.as_ref())
            .and_then(|d| bi::event_log(&d.body));
        let Some((total, ev)) = parsed else {
            hint(ui, &p, "Ещё не читали. Плата отдаёт до 16 последних записей.");
            return;
        };
        hint(ui, &p, &format!("всего на плате {total}, показано последних {}", ev.len()));
        egui::Grid::new("ev").striped(true).num_columns(5).spacing([12.0, 4.0]).show(ui, |ui| {
            for h in ["№", "время", "событие", "уровень", "detail"] {
                ui.label(RichText::new(h).strong().color(p.fg2));
            }
            ui.end_row();
            for e in ev.iter().rev() {
                ui.label(RichText::new(e.seq.to_string()).monospace().color(p.muted));
                ui.label(RichText::new(bi::wall(e.t_ms)).monospace().size(11.5));
                ui.label(format!("0x{:02x} {}", e.code, bi::event_name(e.code)));
                let c = match e.severity {
                    0 => p.ok,
                    1 => p.warn,
                    _ => p.err,
                };
                badge(ui, &p, bi::severity_name(e.severity), c);
                ui.label(RichText::new(format!("0x{:08x}", e.detail)).monospace().size(11.5));
                ui.end_row();
            }
        });
    });
}

/// Тракт плитками: аттенюаторы со шкалой (значение / максимум), ключи — переключателями.
/// Щелчок по плитке открывает её регулятор ниже; плитка, которую только что поменял UGCTL, подсвечена.
fn path_map(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    let ids = |k: Kind| -> Vec<String> {
        sh.st.devices.iter().map(|d| d.id.clone()).filter(|id| catalog::kind_of(id) == k).collect()
    };
    let (atts, keys) = (ids(Kind::Db), ids(Kind::OnOff));
    if atts.is_empty() && keys.is_empty() {
        alert(ui, &p, p.muted, "Нет регулируемых устройств: подключитесь к плате на экране «Связь».");
        return;
    }
    // кто поменял значение: если последняя запись по устройству пришла от UGCTL — подсветить
    for id in atts.iter().chain(keys.iter()) {
        if let Some(v) = known(sh, id) {
            if st.seen.insert(id.clone(), v).is_some_and(|old| old != v) {
                let by_ugctl = sh
                    .st
                    .txns
                    .iter()
                    .rev()
                    .find(|t| t.what.ends_with(&format!(" {id}")) && t.what.contains("WRITE"))
                    .is_some_and(|t| t.external);
                if by_ugctl {
                    st.flash.insert(id.clone(), std::time::Instant::now());
                }
            }
        }
    }
    // записи UGCTL из журнала: оранжевая рамка — изменил, красная — на плате не то, что он просил
    for w in sh.st.writes.iter().filter(|w| w.t > st.writes_seen) {
        if w.by.is_some() {
            st.flash.insert(w.device.clone(), std::time::Instant::now());
            if w.verified() == Some(false) {
                st.flash_bad.insert(w.device.clone(), std::time::Instant::now());
            } else {
                st.flash_bad.remove(&w.device);
            }
        }
    }
    st.writes_seen = sh.st.writes.back().map_or(st.writes_seen, |w| w.t.max(st.writes_seen));
    let flashing = |st: &St, id: &str| st.flash.get(id).is_some_and(|t| t.elapsed().as_secs_f32() < 3.0);
    let bad = |st: &St, id: &str| st.flash_bad.get(id).is_some_and(|t| t.elapsed().as_secs_f32() < 15.0);
    if st.flash.values().any(|t| t.elapsed().as_secs_f32() < 3.0)
        || st.flash_bad.values().any(|t| t.elapsed().as_secs_f32() < 15.0)
    {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
    }
    let last_ugctl = |id: &str| -> Option<String> {
        sh.st.writes.iter().rev().find(|w| w.device == id && w.by.is_some()).map(|w| {
            let res = if w.status != 1 {
                format!("{}: {}", crate::core::pb::status_name(w.status), w.message)
            } else {
                format!("стало {}", w.readback_text)
            };
            format!("\nUGCTL {}: задано {}, {res}", w.by.as_deref().unwrap_or(""), w.requested)
        })
    };
    card(ui, &p, "", |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Аттенюаторы").strong().color(p.fg2));
            info(ui, &p, "Шкала — доля от максимума аттенюатора, справа вверху — диапазон и шаг. Щелчок — регулятор ниже. Оранжевая рамка — значение только что изменил UGCTL, красная — UGCTL просил другое или плата отказала (подробности в подсказке плитки и в журнале записей).");
        });
        ui.add_space(4.0);
        let w = 168.0;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(10.0, 10.0);
            for id in &atts {
                let (step, max, what) = catalog::att_spec(id);
                let cur = known(sh, id);
                let val = cur.map(|v| format!("{} дБ", fmt_value(v))).unwrap_or("—".into());
                let sel = st.sel_att.as_deref() == Some(id.as_str());
                let c = if bad(st, id) {
                    p.err
                } else if flashing(st, id) {
                    p.warn
                } else {
                    p.accent
                };
                let note = format!("0–{} · {}", fmt_value(max as f64), fmt_value(step as f64));
                let r = tile(
                    ui,
                    &p,
                    w,
                    &nice(id),
                    &val,
                    &note,
                    cur.map(|v| (v / max as f64) as f32),
                    c,
                    sel || flashing(st, id) || bad(st, id),
                )
                .on_hover_text(format!(
                    "{id}\n{what}\nдиапазон 0–{} дБ, шаг {} дБ{}",
                    fmt_value(max as f64),
                    fmt_value(step as f64),
                    last_ugctl(id).unwrap_or_default()
                ));
                if r.clicked() {
                    st.sel_att = Some(id.clone());
                }
            }
        });
        if !keys.is_empty() {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Ключи и питание").strong().color(p.fg2));
                info(ui, &p, "Щелчок переключает (READ до, WRITE, READ после). Серый — неизвестно, прочитайте.");
            });
            ui.add_space(2.0);
            let allowed = sh.write_allowed() && sh.st.busy.is_none();
            ui.horizontal_wrapped(|ui| {
                for id in &keys {
                    let cur = known(sh, id).map(|v| v >= 0.5);
                    let c = match cur {
                        Some(true) => p.ok,
                        Some(false) => p.muted,
                        None => p.line2,
                    };
                    let c = if bad(st, id) {
                        p.err
                    } else if flashing(st, id) {
                        p.warn
                    } else {
                        c
                    };
                    let txt = format!("{}  {}", if cur == Some(true) { "●" } else { "○" }, nice(id));
                    let b = egui::Button::new(RichText::new(txt).color(if cur == Some(true) { p.fg } else { p.fg2 }))
                        .fill(crate::theme::mix(c, 16.0, p.panel))
                        .stroke(Stroke::new(1.0_f32, c))
                        .corner_radius(12);
                    let r = ui.add_enabled(allowed, b).on_hover_text(format!(
                        "{id}: {}{}",
                        match cur {
                            Some(true) => "вкл",
                            Some(false) => "выкл",
                            None => "неизвестно",
                        },
                        last_ugctl(id).unwrap_or_default()
                    ));
                    if r.clicked() {
                        adjust(sh, id, if cur == Some(true) { 0.0 } else { 1.0 });
                    }
                    if r.secondary_clicked() {
                        read(sh, id);
                    }
                }
            });
        }
    });
}
