//! «Связь»: схема UGCTL → H7 Studio → плата с живыми значениями; щелчок по узлу схемы
//! открывает его настройки. Пояснения — в ⓘ, справка «С чего начать» — только пока ничего не подключено.

use crate::app::{Act, Shared, View};
use crate::core::catalog::Role;
use crate::core::editor;
use crate::core::vboard::{self, Pg14};
use crate::kit::*;
use crate::theme::mix;
use crate::widgets::*;
use crate::worker::Job;
use eframe::egui::{self, Color32, CornerRadius, RichText, Sense, Stroke};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Sel {
    Ugctl,
    Studio,
    #[default]
    Board,
}

#[derive(Default)]
pub struct St {
    pub sel: Sel,
}

pub fn show(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    title(
        ui,
        &p,
        "Связь",
        "Команды к C-плате — по Ethernet (nanopb-TCP), лог — по ST-Link VCP (USART3), отладка — по SWD. Выбор профиля не меняет прошивку на плате. Для UGCTL можно включить мост.",
    );
    next_card(ui, sh);
    ui.add_space(8.0);
    card(ui, &p, "", |ui| {
        route(ui, sh);
        if sh.cfg.profile().project {
            pipeline(ui, sh, &mut st.sel);
        }
    });
    alerts(ui, sh);
    ui.add_space(8.0);
    if !sh.cfg.profile().project {
        // учебной плате нужны только лог и SWD
        ports_card(ui, sh);
        if sh.cfg.bridge_on {
            ui.add_space(8.0);
            bridge_panel(ui, sh);
        }
        return;
    }
    if let Some(i) = segments(ui, &p, &["UGCTL", "Студия", "Плата"], st.sel as usize) {
        st.sel = [Sel::Ugctl, Sel::Studio, Sel::Board][i];
    }
    ui.add_space(6.0);
    match st.sel {
        Sel::Board => board_panel(ui, sh),
        Sel::Ugctl => bridge_panel(ui, sh),
        Sel::Studio => studio_panel(ui, sh),
    }
    if !sh.connected() && sh.st.reconnect.is_none() {
        ui.add_space(10.0);
        first_steps(ui, sh);
    }
}

/// Что известно о проекте и плате — для выбора следующего шага.
#[derive(Clone, Copy, Default)]
struct Facts {
    firmware: bool,
    /// У прошивки есть обмен nanopb-TCP (C-проект БУ/БЗ).
    tcp: bool,
    link: bool,
    virt: bool,
    waiting: bool,
    /// Исходники новее работающей виртуальной платы.
    stale: bool,
    undefined: bool,
    writes: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Folder,
    Waiting,
    Connect,
    Flash,
    Rebuild,
    Jumper,
    Virtual,
    Locked,
    Ready,
}

fn next_step(f: Facts) -> Step {
    match f {
        Facts { link: true, virt: true, stale: true, .. } => Step::Rebuild,
        Facts { link: true, undefined: true, .. } => Step::Jumper,
        Facts { link: true, virt: true, .. } => Step::Virtual,
        Facts { link: true, writes: false, .. } => Step::Locked,
        Facts { link: true, .. } => Step::Ready,
        Facts { waiting: true, .. } => Step::Waiting,
        Facts { firmware: false, .. } => Step::Folder,
        Facts { tcp: false, .. } => Step::Flash,
        _ => Step::Connect,
    }
}

/// Одно главное действие сейчас — с кнопками.
fn next_card(ui: &mut egui::Ui, sh: &Shared) {
    let p = sh.pal;
    let pr = sh.cfg.profile();
    let fw = editor::resolve_fw_dir(&sh.cfg);
    let step = next_step(Facts {
        firmware: fw.is_some() || vboard::AVAILABLE && pr.project,
        tcp: pr.project && sh.cfg.kind().has_exchange(),
        link: sh.connected(),
        virt: sh.st.link_virtual,
        waiting: sh.st.reconnect.is_some(),
        stale: fw
            .as_deref()
            .and_then(|d| editor::src_mtime(d, &sh.cfg))
            .is_some_and(|m| sh.st.vboard_built_mtime > 0 && m > sh.st.vboard_built_mtime),
        undefined: sh.st.board_role() == Some(Role::Undefined),
        writes: sh.write_allowed(),
    });
    let (head, text, c) = match step {
        Step::Folder => ("Укажите папку прошивки", format!("Студия не нашла исходники {}. Папка задаётся в «Настройках».", pr.board), p.accent),
        Step::Waiting => ("Жду плату", "Связь оборвалась. Студия подключится сама, как только плата ответит.".into(), p.warn),
        Step::Connect => ("Подключите плату", "Студия опросит адреса БУ, БЗ и UNDEFINED. Без железа подойдёт виртуальная плата: тот же код прошивки внутри студии.".into(), p.accent),
        Step::Flash => ("Соберите и прошейте плату", format!("{} · {}: обмена по TCP у этой прошивки нет, работа идёт через SWD и лог USART3.", pr.board, sh.cfg.kind().label()), p.accent),
        Step::Rebuild => ("Исходники новее виртуальной платы", "Пересоберите её, чтобы экраны показывали текущий код.".into(), p.warn),
        Step::Jumper => ("Роль платы не определена", "Проверьте перемычку PG14 и перезапустите плату.".into(), p.err),
        Step::Virtual => ("Работает виртуальная плата", "Все экраны показывают тот же код прошивки, но без железа.".into(), p.ok),
        Step::Locked => ("Плата на связи, запись закрыта", "Чтение работает. Чтобы менять значения, откройте замок записи.".into(), p.ok),
        Step::Ready => ("Плата на связи, запись открыта", "Изменения с «Регулировки» сразу уходят в железо.".into(), p.warn),
    };
    egui::Frame::new()
        .fill(mix(c, 9.0, p.panel))
        .stroke(Stroke::new(1.0_f32, mix(c, 45.0, p.panel)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(16, 13))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new(head).strong().size(17.0).color(p.fg));
            para(ui, &p, &text);
            if let Some(rc) = &sh.st.reconnect {
                ui.label(RichText::new(format!("{} · попытка {}", rc.addr, rc.attempts + 1)).small().color(p.muted));
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let find = |ui: &mut egui::Ui, main: bool| {
                    let r = if main {
                        primary(ui, &p, "Найти плату")
                    } else {
                        ui.button("Найти плату")
                    };
                    if r.on_hover_text("Опросить адреса БУ, БЗ и UNDEFINED сразу и подключиться к ответившей").clicked()
                    {
                        sh.discover();
                    }
                };
                let virt = |ui: &mut egui::Ui| {
                    if pr.project
                        && (vboard::AVAILABLE || fw.is_some())
                        && !sh.st.link_virtual
                        && ui
                            .button("Виртуальная плата")
                            .on_hover_text("Тот же код прошивки внутри студии — без железа")
                            .clicked()
                    {
                        sh.connect_virtual();
                    }
                };
                let go = |ui: &mut egui::Ui, text: &str, v: View, main: bool| {
                    let r = if main { primary(ui, &p, text) } else { ui.button(text) };
                    if r.clicked() {
                        sh.act(Act::Go(v));
                    }
                };
                match step {
                    Step::Folder => go(ui, "Открыть настройки", View::Settings, true),
                    Step::Waiting => {
                        ui.spinner();
                        find(ui, false);
                        virt(ui);
                    }
                    Step::Connect => {
                        find(ui, true);
                        virt(ui);
                    }
                    Step::Flash => {
                        go(ui, "Правка кода и прошивка", View::Code, true);
                        go(ui, "SWD-отладка", View::Swd, false);
                        virt(ui);
                        if pr.project {
                            find(ui, false);
                        }
                    }
                    Step::Rebuild => {
                        if let Some(root) = &fw {
                            if ui
                                .add_enabled_ui(sh.st.busy.is_none(), |ui| primary(ui, &p, "Пересобрать и проверить"))
                                .inner
                                .clicked()
                            {
                                sh.job(Job::VTest(root.clone()));
                            }
                        }
                        go(ui, "Правка кода", View::Code, false);
                    }
                    Step::Jumper => {
                        go(ui, "Роль и перемычка", View::Role, true);
                        go(ui, "Лог платы", View::Log, false);
                    }
                    Step::Virtual => {
                        go(ui, "Проверки", View::Checks, true);
                        go(ui, "Регулировка", View::Tune, false);
                        go(ui, "Правка кода", View::Code, false);
                        find(ui, false);
                    }
                    Step::Locked | Step::Ready => {
                        go(ui, "Состояние", View::State, true);
                        go(ui, "Регулировка", View::Tune, false);
                        go(ui, "Проверки", View::Checks, false);
                        let (t, on) = if step == Step::Locked {
                            ("Разрешить запись", true)
                        } else {
                            ("Закрыть запись", false)
                        };
                        if sh.cfg.write_guard && ui.button(t).clicked() {
                            sh.act(Act::Arm(on));
                        }
                    }
                }
                if sh.connected() || sh.st.reconnect.is_some() {
                    ui.separator();
                    if sh.connected() && ui.button("Обновить статус").on_hover_text("GetBlockStatus").clicked()
                    {
                        sh.job(Job::Status);
                    }
                    if ui.button(if sh.connected() { "Отключиться" } else { "Не ждать" }).clicked() {
                        sh.job(Job::Disconnect);
                    }
                }
            });
        });
}

#[cfg(test)]
#[test]
fn the_next_step_follows_the_link() {
    let f = Facts { firmware: true, tcp: true, ..Facts::default() };
    assert_eq!(next_step(Facts::default()), Step::Folder);
    assert_eq!(next_step(f), Step::Connect);
    assert_eq!(next_step(Facts { tcp: false, ..f }), Step::Flash);
    assert_eq!(next_step(Facts { waiting: true, ..f }), Step::Waiting);
    let v = Facts { link: true, virt: true, writes: true, ..f };
    assert_eq!(next_step(v), Step::Virtual);
    assert_eq!(next_step(Facts { stale: true, ..v }), Step::Rebuild);
    let real = Facts { link: true, ..f };
    assert_eq!(next_step(real), Step::Locked);
    assert_eq!(next_step(Facts { stale: true, writes: true, ..real }), Step::Ready);
    assert_eq!(next_step(Facts { undefined: true, ..real }), Step::Jumper);
}

/// Выбор проекта не подтверждает, что именно эта прошивка сейчас на плате.
fn route(ui: &mut egui::Ui, sh: &Shared) {
    let kind = sh.cfg.kind();
    ui.horizontal_wrapped(|ui| {
        ui.strong(format!("Профиль: {}", kind.label()));
        ui.label(if !sh.cfg.profile().project {
            "Учебная прошивка без TCP: лог — USART3 / VCP, отладка — SWD."
        } else if kind.is_rust() {
            "Прототип без TCP. Для лога используйте USART3 / VCP."
        } else {
            "К плате: nanopb-TCP по Ethernet. Плата не принимает gRPC."
        });
    });
    if sh.cfg.profile().project && ui.link("Как работает Nano?").clicked() {
        sh.act(Act::Go(View::Proto));
    }
}

/// Схема связи: три узла и два канала. Узлы кликабельны.
fn pipeline(ui: &mut egui::Ui, sh: &Shared, sel: &mut Sel) {
    let p = sh.pal;
    let w = ui.available_width();
    let bridge = sh.st.bridge.is_some();
    let prototype = sh.cfg.kind().is_rust() && !sh.connected() && sh.st.reconnect.is_none();
    let upstream = if bridge {
        "gRPC"
    } else if sh.st.bridge_err.is_some() {
        "ошибка"
    } else {
        "мост выкл."
    };
    let downstream = if prototype { "без TCP" } else { "nanopb-TCP" };
    let compact = w < 740.0;

    // состояние узлов
    let (ug_c, ug_1, ug_2) = match (&sh.st.bridge, &sh.st.bridge_err) {
        (Some(_), _) => (
            p.ok,
            format!(
                ":{} · :{}{}",
                sh.cfg.bridge_port_bu,
                sh.cfg.bridge_port_bz,
                if sh.st.bridge_token { " · 🔑" } else { "" }
            ),
            match (&sh.st.bridge_peer, &sh.st.bridge_last) {
                (Some(peer), Some((_, _, ms))) => format!(
                    "{} · {} · {:.0} мс",
                    sh.st.bridge_n,
                    peer.rsplit_once(':').map_or(peer.as_str(), |(h, _)| h),
                    ms
                ),
                _ => format!("{} запросов", sh.st.bridge_n),
            },
        ),
        (None, Some(_)) => (p.err, "порт занят".into(), "мост не запущен".into()),
        _ => (p.muted, "мост выключен".into(), "щёлкните, чтобы включить".into()),
    };
    let allowed = sh.write_allowed();
    let st_1 = if prototype {
        "профиль без TCP".to_string()
    } else if !sh.connected() {
        "нет платы".to_string()
    } else if allowed {
        "запись открыта".into()
    } else {
        "запись закрыта 🔒".into()
    };
    let st_2 = if sh.st.compare && sh.connected() && !sh.st.link_virtual {
        format!("сверка: {} / ≠ {}", sh.st.compare_n.0, sh.st.compare_n.1)
    } else if let Some(d) = &sh.st.session_dir {
        format!("сеанс {}", d.rsplit(['/', '\\']).next().unwrap_or(""))
    } else {
        "запись сеанса выкл".into()
    };
    let role = sh.st.board_role().map(|r| r.name()).unwrap_or("?");
    let (bd_c, bd_t, bd_1, bd_2) = match (&sh.st.link, sh.st.link_virtual) {
        (Some(a), virt) => (
            if sh.st.status.as_ref().is_some_and(|s| s.connected) { p.ok } else { p.warn },
            format!("{} · {role}", if virt { "Виртуальная" } else { "Плата" }),
            a.clone(),
            sh.st.status.as_ref().map(|s| s.status_message.clone()).unwrap_or_default(),
        ),
        (None, _) if sh.st.reconnect.is_some() => (p.warn, "Плата".into(), "переподключаюсь…".into(), String::new()),
        (None, _) if prototype => (p.muted, "Плата".into(), "TCP не предусмотрен".into(), "Лог: USART3 / VCP".into()),
        (None, _) => (
            if sh.st.net_hint.is_some() || sh.st.status_err.is_some() { p.err } else { p.muted },
            "Плата".into(),
            "не подключена".into(),
            "«Найти плату» или виртуальная".into(),
        ),
    };

    if compact {
        for (s, name, l1, l2) in [
            (Sel::Ugctl, "UGCTL", &ug_1, &ug_2),
            (Sel::Studio, "H7 Studio", &st_1, &st_2),
            (Sel::Board, bd_t.as_str(), &bd_1, &bd_2),
        ] {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(sel, s, name);
                ui.label(l1.as_str());
                ui.label(l2.as_str());
            });
            match s {
                Sel::Ugctl => {
                    ui.small(if bridge { "↓ gRPC" } else { upstream });
                }
                Sel::Studio => {
                    ui.small(if sh.connected() {
                        format!("↓ {downstream} · {:.1} мс", sh.st.link_q.last_ms)
                    } else {
                        downstream.to_owned()
                    });
                }
                Sel::Board => {}
            }
        }
        return;
    }
    let nw = (w * 0.24).clamp(150.0, 260.0);
    let gap = (w - 3.0 * nw) / 2.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 118.0), Sense::hover());
    let node =
        |i: usize| egui::Rect::from_min_size(rect.min + egui::vec2(i as f32 * (nw + gap), 10.0), egui::vec2(nw, 96.0));
    let painter = ui.painter_at(rect);
    let t = ui.input(|i| i.time) as f32;
    let link = |a: egui::Rect, b: egui::Rect, c: Color32, live: bool, label: &str| {
        let y = a.center().y;
        let (x0, x1) = (a.right() + 4.0, b.left() - 6.0);
        if live {
            painter.line_segment([egui::pos2(x0, y), egui::pos2(x1, y)], Stroke::new(2.0_f32, mix(c, 70.0, p.panel)));
            let f = (t * 0.6).fract();
            painter.circle_filled(egui::pos2(x0 + (x1 - x0) * f, y), 3.5, c);
        } else {
            let mut x = x0;
            while x < x1 {
                painter
                    .line_segment([egui::pos2(x, y), egui::pos2((x + 6.0).min(x1), y)], Stroke::new(1.5_f32, p.line2));
                x += 11.0;
            }
        }
        if live {
            painter.add(egui::Shape::convex_polygon(
                vec![egui::pos2(x1 + 6.0, y), egui::pos2(x1 - 3.0, y - 5.0), egui::pos2(x1 - 3.0, y + 5.0)],
                c,
                Stroke::NONE,
            ));
        }
        painter.text(
            egui::pos2((x0 + x1) / 2.0, y - 12.0),
            egui::Align2::CENTER_BOTTOM,
            label,
            egui::FontId::proportional(11.5),
            p.muted,
        );
    };
    let ms = sh.st.link_q.last_ms;
    link(node(0), node(1), ug_c, bridge, upstream);
    link(node(1), node(2), bd_c, sh.st.link.is_some(), downstream);
    if sh.connected() {
        painter.text(
            egui::pos2((node(1).right() + node(2).left()) / 2.0, node(1).center().y + 10.0),
            egui::Align2::CENTER_TOP,
            format!("{ms:.1} мс"),
            egui::FontId::proportional(11.5),
            p.muted,
        );
    }
    if sh.connected() || bridge {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
    }

    // узлы
    let nodes = [
        (
            Sel::Ugctl,
            "UGCTL",
            ug_c,
            ug_1,
            ug_2,
            "Мост для UGCTL: студия отвечает UGCTL по gRPC вместо UGCTL Server Node",
        ),
        (
            Sel::Studio,
            "H7 Studio",
            p.accent,
            st_1,
            st_2,
            "Замок записи, сверка с виртуальной платой, запись сеанса, лог и SWD",
        ),
        (Sel::Board, bd_t.as_str(), bd_c, bd_1, bd_2, "Плата: роль, перемычка, статус, адреса"),
    ];
    for (i, (s, name, c, l1, l2, tip)) in nodes.into_iter().enumerate() {
        let r = node(i);
        let painter = ui.painter_at(r);
        let resp = ui
            .interact(r, ui.id().with(("pipe", i)), Sense::click())
            .on_hover_text(tip)
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let on = *sel == s;
        painter.rect(
            r,
            CornerRadius::same(12),
            mix(c, if on { 20.0 } else { 10.0 }, p.panel),
            Stroke::new(
                if on || resp.hovered() { 2.0_f32 } else { 1.0 },
                mix(c, if on { 100.0 } else { 55.0 }, p.panel),
            ),
            egui::StrokeKind::Inside,
        );
        painter.circle_filled(r.left_top() + egui::vec2(16.0, 20.0), 4.5, c);
        painter.text(
            r.left_top() + egui::vec2(28.0, 20.0),
            egui::Align2::LEFT_CENTER,
            name,
            egui::FontId::proportional(15.0),
            p.fg,
        );
        let clip = |s: &str| {
            if s.chars().count() > 34 {
                format!("{}…", s.chars().take(33).collect::<String>())
            } else {
                s.to_string()
            }
        };
        painter.text(
            r.left_top() + egui::vec2(16.0, 46.0),
            egui::Align2::LEFT_CENTER,
            clip(&l1),
            egui::FontId::monospace(12.0),
            p.fg2,
        );
        painter.text(
            r.left_top() + egui::vec2(16.0, 68.0),
            egui::Align2::LEFT_CENTER,
            clip(&l2),
            egui::FontId::proportional(12.0),
            p.muted,
        );
        if resp.clicked() {
            *sel = s;
        }
    }
}

/// Проблемы связи — сверху, с кнопкой, которая их решает.
fn alerts(ui: &mut egui::Ui, sh: &Shared) {
    let p = sh.pal;
    if let Some(h) = &sh.st.net_hint {
        ui.add_space(6.0);
        alert(ui, &p, p.warn, h);
    }
    if let Some(block) = &sh.st.board_busy_node {
        let role = if block == "BZ" { Role::Bz } else { Role::Bu };
        if ui
            .button(
                RichText::new(format!("⏏ Освободить плату: остановить {} в UGCTL Server Node", role.name()))
                    .color(p.warn),
            )
            .on_hover_text(
                "Блок узла закроет соединение с платой, студия подключится. UGCTL можно пустить через мост студии.",
            )
            .clicked()
        {
            sh.job(Job::ReleaseFromNode(block.clone(), role, sh.cfg.addr(role).to_string()));
        }
    }
    if let Some(e) = &sh.st.bridge_err {
        ui.add_space(6.0);
        alert(ui, &p, p.err, &format!("Мост для UGCTL: {e}"));
        if sh.st.bridge_node_busy
            && ui.button(RichText::new("■ Остановить блоки узла и включить мост").color(p.warn)).clicked()
        {
            let (ip, ports) = sh.cfg.bridge_spec();
            sh.job(Job::BridgeTakeOver(ip, ports));
        }
    }
}

fn save(sh: &Shared, f: impl FnOnce(&mut crate::core::config::Config)) {
    let mut c = sh.cfg.clone();
    f(&mut c);
    sh.act(Act::SaveCfg(Box::new(c)));
}

fn board_panel(ui: &mut egui::Ui, sh: &Shared) {
    let p = sh.pal;
    ui.columns(2, |c| {
        card(&mut c[0], &p, "Плата сейчас", |ui| {
            let Some(s) = &sh.st.status else {
                let msg = if sh.cfg.kind().is_rust() && !sh.connected() && sh.st.reconnect.is_none() {
                    "Профиль без TCP".into()
                } else {
                    sh.st.status_err.clone().unwrap_or_else(|| "не подключена".into())
                };
                ui.label(RichText::new(msg).color(p.muted));
                return;
            };
            ui.horizontal_wrapped(|ui| {
                let role = sh.st.param("board_role").unwrap_or("—");
                badge(ui, &p, &format!("роль {role}"), p.accent);
                let jumper_ok = sh.st.param("board_jumper_state") == Some("ok");
                badge(ui, &p, &format!("перемычка {}", sh.st.param("board_jumper").unwrap_or("—")), if jumper_ok { p.ok } else { p.warn });
                badge(ui, &p, &format!("{} устройств", sh.st.devices.len()), p.muted);
                if let Some(l) = &s.link_stats {
                    let bad = l.crc_errors + l.frame_errors;
                    badge(ui, &p, &format!("кадров {} · ошибок {bad}", l.frames_ok), if bad > 0 { p.warn } else { p.ok });
                }
            });
            ui.add_space(4.0);
            ui.label(RichText::new(&s.status_message).monospace().color(p.fg));
            egui::CollapsingHeader::new(RichText::new("Подробнее").color(p.fg2)).id_salt("bp_more").show(ui, |ui| {
                egui::Grid::new("st").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
                    kv(ui, &p, "Роль прошлого запуска", sh.st.param("board_role_last").unwrap_or("—"));
                    kv(ui, &p, "Перемычка", sh.st.param("board_jumper_state").unwrap_or("—"));
                    kv(ui, &p, "block_type", format!("{} ({})", s.block_type, crate::core::pb::block_name(s.block_type)));
                    if let Some(l) = &s.link_stats {
                        kv(ui, &p, "LinkStats", format!("ok {} · CRC {} · кадр {} · {}", l.frames_ok, l.crc_errors, l.frame_errors, l.source));
                    }
                    let q = &sh.st.link_q;
                    kv(ui, &p, "Время ответа", format!("{:.1} мс, ср. {:.1}, макс {:.1}", q.last_ms, q.avg_ms, q.max_ms));
                    let mut keys: Vec<_> = s.parameters.iter().filter(|(k, _)| !k.starts_with("board_")).collect();
                    keys.sort();
                    for (k, v) in keys {
                        kv(ui, &p, k, v.as_str());
                    }
                });
            });
        });
        card(&mut c[1], &p, "Подключиться по адресу", |ui| {
            for r in Role::ALL {
                ui.horizontal(|ui| {
                    if ui.add_sized([150.0, 24.0], egui::Button::new(format!("Подключить {}", r.name()))).clicked() {
                        sh.connect_real(r);
                    }
                    ui.label(RichText::new(sh.cfg.addr(r)).monospace().color(p.fg2));
                });
            }
            ui.horizontal(|ui| {
                let mut rc = sh.cfg.auto_reconnect;
                if ui.checkbox(&mut rc, "переподключаться сама").changed() {
                    save(sh, |c| c.auto_reconnect = rc);
                }
                info(ui, &p, "После сброса, перепрошивки или выдернутого кабеля студия ждёт плату и подключается снова.\n\nСетевая карта ПК: вручную 192.168.1.10 / 255.255.255.0. Адрес платы задаёт перемычка PG14: БУ .50, БЗ .51, UNDEFINED .59. Адреса меняются в Настройках.");
            });
        });
    });
}

fn bridge_panel(ui: &mut egui::Ui, sh: &Shared) {
    let p = sh.pal;
    card(ui, &p, "", |ui| {
        ui.horizontal(|ui| {
            let mut on = sh.cfg.bridge_on;
            if ui.checkbox(&mut on, RichText::new("Мост для UGCTL").strong().size(15.0)).changed() {
                save(sh, |c| c.bridge_on = on);
            }
            info(
                ui,
                &p,
                "В регулировке студия сама отвечает UGCTL по gRPC на портах узла (50051 БУ, 50052 БЗ) и передаёт команды в своё соединение с платой. В UGCTL ничего менять не нужно. Рабочий режим — как раньше: UGCTL → узел → плата.",
            );
            match &sh.st.bridge {
                Some(d) => {
                    badge(ui, &p, "работает", p.ok);
                    ui.label(RichText::new(d).monospace().size(11.5).color(p.fg2));
                }
                None if sh.st.bridge_err.is_some() => badge(ui, &p, "не запущен", p.err),
                None => badge(ui, &p, "выключен", p.muted),
            }
        });
        ui.horizontal(|ui| {
            let mut lan = sh.cfg.bridge_lan;
            if ui
                .checkbox(&mut lan, "UGCTL на другом ПК")
                .on_hover_text("Слушать 0.0.0.0 вместо 127.0.0.1. Без TLS и пароля, как у узла.")
                .changed()
            {
                save(sh, |c| c.bridge_lan = lan);
            }
            if sh.cfg.bridge_lan {
                let mut pr = sh.cfg.bridge_private_only;
                if ui
                    .checkbox(&mut pr, "только локальная сеть и Tailscale")
                    .on_hover_text("Пускать этот ПК, 10.x, 172.16–31.x, 192.168.x, 169.254.x и Tailscale 100.64–127.x. Остальным — отказ PERMISSION_DENIED.")
                    .changed()
                {
                    save(sh, |c| c.bridge_private_only = pr);
                }
            }
            let mut ro = sh.cfg.bridge_read_only;
            if ui
                .checkbox(&mut ro, "UGCTL только читает")
                .on_hover_text("WRITE / INIT / PARAM от UGCTL отклоняются, READ проходит")
                .changed()
            {
                save(sh, |c| c.bridge_read_only = ro);
            }
        });
        token_row(ui, sh);
        if sh.st.bridge.is_some() {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let (t, c) = match (&sh.st.link, sh.st.link_virtual) {
                    (Some(a), true) => (format!("→ виртуальная плата {a}"), p.ok),
                    (Some(a), false) => (format!("→ плата {a}"), p.ok),
                    (None, _) => ("→ платы нет: UGCTL получит «нет связи»".into(), p.warn),
                };
                badge(ui, &p, &t, c);
                let (wt, wc) = if sh.st.bridge_writes {
                    ("запись разрешена", p.ok)
                } else if sh.cfg.bridge_read_only {
                    ("только чтение", p.warn)
                } else {
                    ("запись закрыта замком 🔒", p.warn)
                };
                badge(ui, &p, wt, wc);
                badge(ui, &p, &format!("{} запросов", sh.st.bridge_n), p.muted);
                if let Some(peer) = &sh.st.bridge_peer {
                    badge(ui, &p, &format!("от {peer}"), p.muted);
                }
                if let Some((t, what, ms)) = &sh.st.bridge_last {
                    ui.label(
                        RichText::new(format!("последний {} · {what} · {ms:.1} мс", crate::fmt::clock(*t)))
                            .small()
                            .monospace()
                            .color(p.fg2),
                    )
                    .on_hover_text(
                        "Время по часам сеанса; мс — от приёма запроса мостом до ответа UGCTL, включая обмен с платой.",
                    );
                }
                if sh.st.bridge_denied > 0 {
                    ui.scope(|ui| badge(ui, &p, &format!("не пущено {}", sh.st.bridge_denied), p.err))
                        .response
                        .on_hover_text(sh.st.bridge_denied_last.clone().unwrap_or_default());
                }
                if ui.small_button("в журнал →").clicked() {
                    sh.act(Act::Go(View::Exchange));
                }
            });
        }
    });
}

/// Токен моста: включить, задать, сгенерировать, скопировать. Сохраняется по Enter / уходу из поля.
fn token_row(ui: &mut egui::Ui, sh: &Shared) {
    let p = sh.pal;
    ui.horizontal(|ui| {
        let mut on = sh.cfg.bridge_token_on;
        if ui
            .checkbox(&mut on, "требовать токен")
            .on_hover_text("UGCTL присылает токен в метаданных x-ugctl-token (или authorization: Bearer). В UGCTL 9.6+: переменная UGCTL_GRPC_TOKEN или поле «Токен» на стартовом экране. Без токена или с чужим — отказ UNAUTHENTICATED.")
            .changed()
        {
            if on && sh.cfg.bridge_token.trim().is_empty() {
                let t = new_token();
                save(sh, |c| {
                    c.bridge_token_on = true;
                    c.bridge_token = t;
                });
            } else {
                save(sh, |c| c.bridge_token_on = on);
            }
        }
        if !sh.cfg.bridge_token_on {
            return;
        }
        let id = egui::Id::new("bridge_token_draft");
        let mut draft: String = ui.data(|d| d.get_temp(id)).unwrap_or_else(|| sh.cfg.bridge_token.clone());
        let r = ui.add(line_edit(&mut draft).desired_width(260.0).font(egui::TextStyle::Monospace));
        if r.lost_focus() {
            let t = draft.trim().to_string();
            if t != sh.cfg.bridge_token && !t.is_empty() {
                save(sh, |c| c.bridge_token = t);
            }
            ui.data_mut(|d| d.remove::<String>(id));
        } else if r.has_focus() {
            ui.data_mut(|d| d.insert_temp(id, draft));
        }
        if ui.small_button("новый").on_hover_text("Сгенерировать случайный токен").clicked() {
            let t = new_token();
            save(sh, |c| c.bridge_token = t);
        }
        if ui.small_button("копировать").clicked() {
            ui.ctx().copy_text(sh.cfg.bridge_token.clone());
        }
        if sh.cfg.bridge_token.trim().is_empty() {
            ui.label(RichText::new("пустой токен — мост пускает без него").small().color(p.warn));
        }
    });
}

/// Случайный токен: 32 шестнадцатеричных символа (RandomState берёт ключи из ОС).
fn new_token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let part = || {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
        h.finish()
    };
    format!("{:016x}{:016x}", part(), part())
}

fn studio_panel(ui: &mut egui::Ui, sh: &Shared) {
    let p = sh.pal;
    let fw_dir = editor::resolve_fw_dir(&sh.cfg);
    ui.columns(2, |c| {
        card(&mut c[0], &p, "Виртуальная плата", |ui| {
            if !vboard::AVAILABLE && fw_dir.is_none() && sh.st.vboard.is_none() {
                ui.label(RichText::new("Укажите папку прошивки в настройках.").color(p.warn));
                return;
            }
            ui.horizontal(|ui| {
                for pg in [Pg14::Low, Pg14::High, Pg14::Bounce] {
                    let sel = sh.cfg.vboard_pg14 == pg;
                    if ui.selectable_label(sel, pg.label()).clicked() && !sel {
                        save(sh, |c| c.vboard_pg14 = pg);
                        if sh.st.vboard.is_some() {
                            sh.job(Job::VReset(pg));
                        }
                    }
                }
                info(ui, &p, "Тот же код app/ прошивки, что на плате, поверх модели HAL. Слушает 127.0.0.1 — к ней может подключиться и ugctl-node.");
            });
            ui.horizontal_wrapped(|ui| {
                if sh.st.vboard.is_none() {
                    if primary(ui, &p, &format!("▶ Запустить на :{}", sh.cfg.vboard_port)).clicked() {
                        sh.connect_virtual();
                    }
                } else {
                    if !sh.st.link_virtual && ui.button("Подключиться к ней").clicked() {
                        sh.connect_virtual();
                    }
                    if ui.button("⟲ Перезапуск").on_hover_text("как RESET: роль читается заново").clicked() {
                        sh.job(Job::VReset(sh.cfg.vboard_pg14));
                    }
                    if ui.button("■ Стоп").clicked() {
                        sh.job(Job::VStop);
                    }
                }
                if let Some(root) = &fw_dir {
                    if ui
                        .add_enabled(sh.st.busy.is_none(), egui::Button::new("⟳ Пересобрать"))
                        .on_hover_text(format!("Перекомпилировать app/*.c из {} и горячо обновить виртуальную плату", root.display()))
                        .clicked()
                    {
                        sh.job(Job::VRebuild(root.clone(), sh.cfg.vboard_pg14));
                    }
                    if ui.button("Редактор").clicked() {
                        sh.act(Act::OpenDirEditor(root.clone()));
                    }
                }
            });
            if let Some(msg) = &sh.st.vboard_last_build {
                badge(ui, &p, msg, p.ok);
            }
        });
        ports_card(&mut c[1], sh);
    });
}

/// Лог, SWD и сверка с виртуальной платой.
fn ports_card(ui: &mut egui::Ui, sh: &Shared) {
    let p = sh.pal;
    card(ui, &p, if sh.cfg.profile().project { "Студия" } else { "Лог и SWD" }, |ui| {
        if vboard::AVAILABLE && sh.has_tcp() {
            ui.horizontal(|ui| {
                    let mut cmp = sh.cfg.compare_virtual;
                    if ui.checkbox(&mut cmp, "сверять ответы с виртуальной платой").changed() {
                        save(sh, |c| c.compare_virtual = cmp);
                    }
                    info(ui, &p, "Каждый запрос к настоящей плате параллельно исполняет код прошивки в студии; расхождения помечаются в журнале «≠ вирт.». Аптайм, время, датчики не сверяются.");
                    if sh.st.compare && sh.st.vboard.is_some() && !sh.st.link_virtual {
                        badge(ui, &p, "пауза: запущена виртуальная", p.warn);
                    }
                });
        }
        ui.horizontal(|ui| {
            ui.label("USART3");
            if let Some(lp) = &sh.st.log_port {
                badge(ui, &p, lp, p.ok);
                if ui.small_button("✕").clicked() {
                    sh.job(Job::LogClose);
                }
            } else {
                egui::ComboBox::from_id_salt("logport").selected_text("выбрать порт").show_ui(ui, |ui| {
                    for port in &sh.ports {
                        if ui.selectable_label(false, format!("{}  {}", port.name, port.desc)).clicked() {
                            let name = port.name.clone();
                            save(sh, |c| c.log_port = name.clone());
                            sh.job(Job::LogOpen(name));
                        }
                    }
                });
                if ui.small_button("⟳").on_hover_text("обновить список портов").clicked() {
                    sh.act(Act::RefreshPorts);
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("SWD");
            if sh.st.swd.is_some() {
                if ui.button("открыть").clicked() {
                    sh.act(Act::Go(View::Swd));
                }
            } else if ui.button("Подключить").on_hover_text(format!("OpenOCD {}", sh.cfg.ocd.args.join(" "))).clicked()
            {
                sh.job(Job::SwdStart(sh.cfg.ocd.clone()));
            }
        });
    });
}

/// Справка для первого запуска — короткими шагами, только пока ничего не подключено.
fn first_steps(ui: &mut egui::Ui, sh: &Shared) {
    let p = sh.pal;
    ui.label(RichText::new("С чего начать").strong().color(p.fg2));
    ui.horizontal_wrapped(|ui| {
        for (n, t, tip) in [
            ("1", "Без железа", "«Виртуальная плата», затем «Проверки»."),
            ("2", "Голая NUCLEO", "Прошить, выбрать порт USART3 (Студия), проверить роль по PG14."),
            ("3", "Ethernet", "«Найти плату». Перемычка → БЗ, RESET, снова «Найти плату»."),
            ("4", "Плата в блоке", "«Регулировка»: READ датчиков, затем запись по одной подсистеме с прибором."),
        ] {
            egui::Frame::new().fill(p.panel2).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 6)).show(
                ui,
                |ui| {
                    ui.horizontal(|ui| {
                        badge(ui, &p, n, p.accent);
                        ui.label(RichText::new(t).color(p.fg));
                        info(ui, &p, tip);
                    });
                },
            );
        }
    });
}
