//! «Состояние»: лампочки BLOCK_STATE, датчики плитками с графиками, события и служебное — свёрнуто.

use crate::app::{Act, Shared};
use crate::core::blockinfo as bi;
use crate::kit::*;
use crate::views::tune::{self, St};
use crate::widgets::*;
use crate::worker::Job;
use eframe::egui::{self, RichText};

pub fn show(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    title(
        ui,
        &p,
        "Состояние",
        "Слово состояния блока (BLOCK_STATE), датчики с графиками и журнал событий платы. Датчики, добавленные в наблюдение, студия читает по кругу.",
    );
    if !sh.connected() {
        alert(ui, &p, p.muted, "Нет связи с платой — подключитесь на экране «Связь».");
        return;
    }
    let pre = tune::prefix(sh);
    let sensors: Vec<String> = sh
        .st
        .devices
        .iter()
        .map(|d| d.id.clone())
        .filter(|id| id.contains("temperature") || id.contains("voltage"))
        .collect();
    let link = sh.st.link.clone().unwrap_or_default();
    if st.state_read.as_deref() != Some(link.as_str()) && !sh.st.devices.is_empty() {
        st.state_read = Some(link);
        tune::read(sh, &format!("{pre}_block_state"));
        for id in &sensors {
            tune::read(sh, id);
        }
    }
    ui.horizontal(|ui| {
        if primary(ui, &p, "⟳ Обновить").on_hover_text("READ состояния блока и всех датчиков").clicked()
        {
            tune::read(sh, &format!("{pre}_block_state"));
            for id in &sensors {
                tune::read(sh, id);
            }
        }
        let watched: Vec<String> = sh.st.watch.iter().map(|w| w.id.clone()).collect();
        let all_watched = sensors.iter().all(|s| watched.contains(s));
        if !all_watched
            && ui.button("📈 Следить за датчиками").on_hover_text("Читать по кругу и строить графики").clicked()
        {
            let mut v = watched.clone();
            v.extend(sensors.iter().filter(|s| !watched.contains(s)).cloned());
            sh.act(Act::Watch(v));
        }
        ui.label(RichText::new("опрос").color(p.muted));
        let mut ms = sh.cfg.watch_ms;
        egui::ComboBox::from_id_salt("watchms").width(80.0).selected_text(format!("{ms} мс")).show_ui(ui, |ui| {
            for v in [200u64, 500, 1000, 2000, 5000] {
                ui.selectable_value(&mut ms, v, format!("{v} мс"));
            }
        });
        if ms != sh.cfg.watch_ms {
            sh.act(Act::WatchMs(ms));
        }
    });
    ui.add_space(8.0);

    // лампочки
    card(ui, &p, "", |ui| match tune::block_status(sh) {
        None => {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Состояние блока ещё не читали").color(p.muted));
                if ui.button("READ").clicked() {
                    tune::read(sh, &format!("{pre}_block_state"));
                }
            });
        }
        Some(b) => {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                for (bit, name) in bi::STATUS_BITS {
                    let on = b.status & (1 << bit) != 0;
                    let c = match bit {
                        5 => p.err,
                        4 => p.warn,
                        _ => p.ok,
                    };
                    let short = name.split(' ').next().unwrap_or(name);
                    lamp(ui, &p, on, c, short, name);
                }
            });
            if b.err != 0 {
                ui.add_space(4.0);
                alert(ui, &p, p.err, &format!("Ошибка 0x{:02x}: {}", b.err, bi::err_name(b.err)));
            }
            let role = sh.st.board_role().unwrap_or(crate::core::catalog::Role::Bu);
            let faults: Vec<String> = bi::channels(role, &b.fault).into_iter().map(bi::channel_name).collect();
            let warns: Vec<String> = bi::channels(role, &b.warn).into_iter().map(bi::channel_name).collect();
            if !faults.is_empty() {
                alert(ui, &p, p.err, &format!("Аварии: {}", faults.join(", ")));
            }
            if !warns.is_empty() {
                alert(ui, &p, p.warn, &format!("Предупреждения: {}", warns.join(", ")));
            }
        }
    });
    ui.add_space(8.0);

    // датчики плитками
    if !sensors.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(10.0, 10.0);
            for id in &sensors {
                sensor_tile(ui, sh, id);
            }
        });
        ui.add_space(8.0);
    }

    egui::CollapsingHeader::new(RichText::new("Наблюдение за любыми устройствами").color(p.fg2))
        .id_salt("st_watch")
        .show(ui, |ui| {
            tune::watch_card(ui, sh, st);
        });
    egui::CollapsingHeader::new(RichText::new("Журнал событий платы").color(p.fg2)).id_salt("st_ev").show(ui, |ui| {
        tune::events_card(ui, sh, sh.write_allowed());
    });
    egui::CollapsingHeader::new(RichText::new("Время, версия, аптайм, полное слово состояния").color(p.fg2))
        .id_salt("st_blk")
        .show(ui, |ui| {
            tune::block_card(ui, sh, sh.write_allowed());
        });
}

/// Плитка датчика: значение крупно и график, если датчик в наблюдении.
fn sensor_tile(ui: &mut egui::Ui, sh: &Shared, id: &str) {
    let p = sh.pal;
    let w = sh.st.watch.iter().find(|w| w.id == id);
    let text = match w {
        Some(w) => w.text.clone(),
        None => sh
            .st
            .reads
            .get(id)
            .and_then(|r| r.decoded.as_ref())
            .and_then(|d| crate::core::frame::value_for(id, d))
            .map(crate::worker::fmt_value)
            .unwrap_or_else(|| "—".into()),
    };
    let unit = if id.contains("temperature") { " °C" } else { " В" };
    let text = if text.parse::<f64>().is_ok() { format!("{text}{unit}") } else { text };
    let ok = w.is_none_or(|w| w.ok && w.crc_ok);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(196.0, 92.0), egui::Sense::click());
    let painter = ui.painter_at(rect);
    painter.rect(
        rect.shrink(1.0),
        10,
        p.panel2,
        egui::Stroke::new(1.0_f32, if ok { p.line } else { p.err }),
        egui::StrokeKind::Inside,
    );
    painter.text(
        rect.left_top() + egui::vec2(12.0, 10.0),
        egui::Align2::LEFT_TOP,
        tune::nice(id),
        egui::FontId::proportional(12.5),
        p.fg2,
    );
    painter.text(
        rect.left_top() + egui::vec2(12.0, 28.0),
        egui::Align2::LEFT_TOP,
        &text,
        egui::FontId::monospace(19.0),
        if ok { p.fg } else { p.err },
    );
    let mut inner = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_size(rect.left_top() + egui::vec2(12.0, 58.0), egui::vec2(172.0, 28.0))),
    );
    match w {
        Some(w) => tune::spark(&mut inner, &p, w),
        None => {
            inner.label(RichText::new("щёлкните — прочитать").small().color(p.muted));
        }
    }
    if resp.on_hover_text(id).clicked() {
        sh.job(Job::Command { device: id.into(), cmd: crate::core::pb::CMD_READ, payload: None });
    }
}
