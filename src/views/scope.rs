use crate::{
    app::{Act, Shared, View},
    core::{
        scope::{self, Point, RTT},
        session,
    },
    widgets::h1,
    worker::Job,
};
use eframe::egui::{self, Color32, RichText, Stroke};
use std::{collections::BTreeSet, path::PathBuf, time::Instant};

#[derive(Default)]
pub struct St {
    files: Vec<PathBuf>,
    traces: [Vec<Point>; 2],
    names: [String; 2],
    enabled: BTreeSet<String>,
    replay: bool,
    paused: bool,
    frozen: Vec<std::sync::Arc<Point>>,
    end: f64,
    span: f64,
    tick: Option<Instant>,
    cursors: [Option<f64>; 2],
    which: usize,
    trigger: usize,
    threshold: f64,
    channel: String,
    armed: Option<f64>,
    message: String,
}
fn list(st: &mut St) {
    st.files = scope::sessions();
}
fn load(st: &mut St, slot: usize, p: &std::path::Path) {
    match scope::load(p) {
        Ok(v) => {
            st.names[slot] = p.parent().and_then(|d| d.file_name()).unwrap_or_default().to_string_lossy().into_owned();
            st.traces[slot] = v;
            st.replay = true;
            st.paused = true;
            st.armed = None;
            st.cursors = [None, None];
            st.message.clear();
            st.end = duration(&st.traces[0]).max(duration(&st.traces[1]));
            st.span = st.end.max(1.);
            st.enabled.clear();
        }
        Err(e) => st.message = e,
    }
}
fn duration(v: &[Point]) -> f64 {
    v.first().zip(v.last()).map_or(0., |(a, b)| b.t - a.t)
}

pub fn show(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    if st.span == 0. {
        st.span = 30.;
        list(st);
    }
    let dt = st.tick.replace(Instant::now()).map_or(0., |t| t.elapsed().as_secs_f64().min(0.25));
    h1(ui,&p,"Осциллограф","Числовые каналы из наблюдения и задержка TCP. Щелчком поставьте курсоры 1 и 2. Сеансы совмещены по первому замеру.");
    ui.horizontal_wrapped(|ui| {
        if ui.button("К датчикам").clicked() {
            sh.act(Act::Go(View::State))
        }
        if ui.selectable_label(!st.replay, "Онлайн").clicked() {
            st.replay = false;
            st.paused = false;
            st.cursors = [None, None];
            st.enabled.clear();
        }
        let recording = sh.st.session_dir.is_some();
        if ui.button(if recording { "■ Завершить запись" } else { "● Записать сеанс" }).clicked()
        {
            sh.job(Job::Record(!recording));
        }
        if ui.button("Обновить список").clicked() {
            list(st);
        }
        for slot in 0..2 {
            let tag = if slot == 0 { "A" } else { "B" };
            let mut selected = None;
            egui::ComboBox::from_id_salt(("run", slot))
                .selected_text(format!("{tag} · {}", if st.names[slot].is_empty() { "сеанс" } else { &st.names[slot] }))
                .show_ui(ui, |ui| {
                    if st.files.is_empty() {
                        ui.label("Нет сеансов с измерениями");
                    }
                    for path in &st.files {
                        let Some(parent) = path.parent() else { continue };
                        if ui.button(parent.file_name().unwrap_or_default().to_string_lossy()).clicked() {
                            selected = Some(path.clone());
                        }
                    }
                });
            if let Some(file) = selected {
                load(st, slot, &file)
            }
            if !st.traces[slot].is_empty() && ui.push_id(slot, |ui| ui.small_button("×")).inner.clicked() {
                st.traces[slot].clear();
                st.names[slot].clear();
                st.replay = st.traces.iter().any(|v| !v.is_empty());
                st.paused = st.replay;
            }
        }
    });
    if !st.replay && st.paused {
        if st.frozen.is_empty() {
            st.frozen = sh.st.points.iter().cloned().collect();
        }
    } else {
        st.frozen.clear();
    }
    let mut rows: Vec<(&str, &Point, f64)> = vec![];
    if st.replay {
        for (i, v) in st.traces.iter().enumerate() {
            if let Some(first) = v.first() {
                rows.extend(v.iter().map(|x| (if i == 0 { "A" } else { "B" }, x, x.t - first.t)))
            }
        }
    } else {
        let online = sh.st.points.iter().take(if st.frozen.is_empty() { usize::MAX } else { 0 });
        rows.extend(online.chain(&st.frozen).map(|x| ("A", x.as_ref(), x.t)));
    }
    if rows.is_empty() {
        ui.label("Нет замеров. Подключите плату и включите наблюдение либо откройте записанный сеанс.");
        ui.label(&st.message);
        return;
    }
    let max_t = rows.iter().map(|r| r.2).fold(0., f64::max);
    let channels: BTreeSet<_> = rows.iter().map(|r| r.1.id.as_str()).collect();
    st.enabled.retain(|c| channels.contains(c.as_str()));
    if st.enabled.is_empty() {
        st.enabled.extend(channels.iter().take(4).map(|s| s.to_string()));
    }
    if !channels.contains(st.channel.as_str()) {
        st.channel = channels.first().unwrap().to_string();
    }
    if !st.paused {
        if st.replay {
            st.end = (st.end + dt).min(max_t);
            st.paused = st.end >= max_t;
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
        } else {
            st.end = max_t;
        }
    }
    if let Some(since) = st.armed {
        if let Some((_, pt, t)) =
            rows.iter().find(|(_, v, t)| *t > since && scope::trigger(v, st.trigger, &st.channel, st.threshold))
        {
            st.armed = None;
            st.end = *t;
            st.paused = true;
            st.cursors[0] = Some(*t);
            st.message = format!("Триггер {:.3} с · {} {}", t, pt.id, pt.event);
        }
    }
    ui.horizontal_wrapped(|ui| {
        if ui
            .button(if !st.paused {
                "Пауза"
            } else if st.replay {
                "▶ Воспроизвести"
            } else {
                "Следить"
            })
            .clicked()
        {
            if st.paused && st.replay && st.end >= max_t {
                st.end = 0.;
            }
            st.paused = !st.paused;
            st.armed = None;
        }
        ui.add(egui::Slider::new(&mut st.span, 0.2..=max_t.max(120.)).logarithmic(true).text("окно, с"));
        if ui.add(egui::Slider::new(&mut st.end, 0.0..=max_t.max(0.001)).text("до, с")).changed() {
            st.paused = true;
            st.armed = None;
        }
        if ui.button("Сброс курсоров").clicked() {
            st.cursors = [None, None];
            st.which = 0;
        }
    });
    ui.horizontal_wrapped(|ui| {
        for &c in &channels {
            let mut active = st.enabled.contains(c);
            if ui.checkbox(&mut active, c).changed() {
                if active {
                    st.enabled.insert(c.into());
                } else {
                    st.enabled.remove(c);
                }
            }
        }
    });
    if !st.replay {
        ui.horizontal_wrapped(|ui| {
            ui.label("Триггер");
            for (i, n) in ["Ошибка", "UGCTL", "≥", "≤"].iter().enumerate() {
                ui.selectable_value(&mut st.trigger, i, *n);
            }
            if st.trigger >= 2 {
                egui::ComboBox::from_id_salt("trigger_id").selected_text(&st.channel).show_ui(ui, |ui| {
                    for &c in &channels {
                        ui.selectable_value(&mut st.channel, c.to_owned(), c);
                    }
                });
                ui.add(egui::DragValue::new(&mut st.threshold).speed(0.1));
            }
            if ui
                .button(if st.armed.is_some() {
                    "Отменить ожидание"
                } else {
                    "Ждать событие"
                })
                .clicked()
            {
                st.armed = if st.armed.is_some() { None } else { Some(max_t) };
                st.paused = false;
            }
        });
    }
    let from = (st.end - st.span).max(0.);
    rows.retain(|r| r.2 >= from && r.2 <= st.end);
    rows.sort_by(|a, b| a.2.total_cmp(&b.2));
    let width = (st.end - from).max(0.001);
    let compare = st.replay && !st.traces[1].is_empty();
    ui.horizontal_wrapped(|ui| {
        ui.colored_label(p.accent, format!("A   {from:.3} … {:.3} с", st.end));
        if compare {
            ui.colored_label(p.warn, "B");
        }
        if let [Some(a), Some(b)] = st.cursors {
            ui.label(format!("Δt {:.3} с", (a - b).abs()));
        }
        if ui.button("CSV · видимый интервал").clicked() {
            let file = session::root().join(format!("scope-{}.csv", chrono::Local::now().format("%Y%m%d-%H%M%S%.3f")));
            let shown: Vec<_> = rows.iter().copied().filter(|r| st.enabled.contains(&r.1.id)).collect();
            st.message = match std::fs::create_dir_all(session::root()).and_then(|_| scope::export(&file, &shown)) {
                Ok(()) => format!("{} строк · {}", shown.len(), file.display()),
                Err(e) => e.to_string(),
            };
        }
    });
    if !st.message.is_empty() {
        ui.label(&st.message);
    }
    for c in &st.enabled {
        let points: Vec<_> = rows.iter().filter(|r| &r.1.id == c).collect();
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for v in points.iter().filter_map(|r| r.1.value) {
            lo = lo.min(v);
            hi = hi.max(v);
        }
        if !lo.is_finite() {
            ui.label(format!("{c} · нет значений в окне"));
            continue;
        }
        ui.horizontal_wrapped(|ui| {
            ui.strong(c);
            ui.monospace(format!("{lo:.3} … {hi:.3}"));
            for (k, color) in [("A", p.accent), ("B", p.warn)] {
                if k == "B" && !compare {
                    continue;
                }
                let mut values = [None, None];
                for (n, t) in st.cursors.iter().enumerate() {
                    if let Some(t) = t.filter(|t| *t >= from && *t <= st.end) {
                        values[n] = points
                            .iter()
                            .filter(|r| r.0 == k && r.1.value.is_some())
                            .min_by(|a, b| (a.2 - t).abs().total_cmp(&(b.2 - t).abs()))
                            .and_then(|r| r.1.value);
                        if let Some(v) = values[n] {
                            ui.colored_label(color, format!("{k}{} ≈ {v:.3}", n + 1));
                        }
                    }
                }
                if let [Some(a), Some(b)] = values {
                    ui.colored_label(color, format!("Δ {:+.3}", b - a));
                }
            }
        });
        let (r, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 118.), egui::Sense::click());
        let painter = ui.painter_at(r);
        painter.rect_filled(r, 5., p.panel);
        let x = |t: f64| r.left() + r.width() * ((t - from) / width) as f32;
        for i in 0..=10 {
            painter.vline(
                r.left() + r.width() * i as f32 / 10.,
                r.y_range(),
                Stroke::new(1., p.muted.gamma_multiply(0.2)),
            );
        }
        for (_, pt, t) in &rows {
            if pt.error || !pt.event.is_empty() {
                painter.vline(
                    x(*t),
                    r.y_range(),
                    Stroke::new(1., if pt.error { p.err } else { p.muted.gamma_multiply(0.5) }),
                );
            }
        }
        for (name, color) in [("A", p.accent), ("B", p.warn)] {
            let mut prev = None;
            for (_, pt, t) in points.iter().filter(|r| r.0 == name) {
                if let Some(v) = pt.value {
                    let frac = if hi > lo { ((v - lo) / (hi - lo)) as f32 } else { 0.5 };
                    let at = egui::pos2(x(*t), r.bottom() - 6. - frac * (r.height() - 12.));
                    if let Some(start) = prev {
                        painter.line_segment([start, at], Stroke::new(1.6, color));
                    }
                    painter.circle_filled(at, 1.8, color);
                    prev = Some(at);
                } else {
                    prev = None;
                }
            }
        }
        if response.clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                st.cursors[st.which] = Some(from + width * ((pos.x - r.left()) / r.width()) as f64);
                st.which = 1 - st.which;
                st.paused = true;
                st.armed = None;
            }
        }
        for (n, t) in st.cursors.iter().enumerate() {
            if let Some(t) = t {
                painter.vline(x(*t), r.y_range(), Stroke::new(1.4, Color32::LIGHT_GREEN));
                painter.text(
                    egui::pos2(x(*t), r.top()),
                    egui::Align2::LEFT_TOP,
                    format!("{} · {t:.3}", n + 1),
                    egui::FontId::monospace(11.),
                    p.fg,
                );
            }
        }
    }
    ui.small(format!("Канал {RTT} показывает длительность обмена. Красные линии — ошибки, серые — команды."));
    for (run, pt, t) in rows.iter().rev().filter(|r| !r.1.event.is_empty() || r.1.error).take(12) {
        ui.label(RichText::new(format!("{run} {t:.3} с · {} · {}", pt.id, pt.event)).small().color(if pt.error {
            p.err
        } else {
            p.fg2
        }));
    }
}
