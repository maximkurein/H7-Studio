//! Обзор: подключение (плата / виртуальная плата), лог, SWD и главное о плате.

use crate::app::{Act, Shared, View};
use crate::core::catalog::Role;
use crate::core::editor;
use crate::core::vboard::{self, Pg14};
use crate::widgets::*;
use crate::worker::Job;
use eframe::egui::{self, RichText};

pub fn show(ui: &mut egui::Ui, sh: &Shared) {
    let p = sh.pal;
    let fw_dir = editor::resolve_fw_dir(&sh.cfg);
    h1(ui, &p, "Обзор", "Плата по Ethernet (nanopb-TCP), лог по ST-Link VCP, отладка по SWD. Без железа — виртуальная плата на коде прошивки.");
    ui.columns(3, |c| {
        card(&mut c[0], &p, "Настоящая плата", |ui| {
            para(ui, &p, "Windows / Mac: Ethernet вручную 192.168.1.10 / 255.255.255.0. Адрес задаёт перемычка PG14.");
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if primary(ui, &p, "⌕ Найти плату")
                    .on_hover_text("Опросить адреса БУ, БЗ и UNDEFINED сразу и подключиться к той, что ответила")
                    .clicked()
                {
                    sh.discover();
                }
                let mut rc = sh.cfg.auto_reconnect;
                if ui
                    .checkbox(&mut rc, "переподключаться сама")
                    .on_hover_text("После сброса, перепрошивки или выдернутого кабеля студия ждёт плату и подключается снова")
                    .changed()
                {
                    let mut c = sh.cfg.clone();
                    c.auto_reconnect = rc;
                    sh.act(Act::SaveCfg(Box::new(c)));
                }
            });
            if let Some(h) = &sh.st.net_hint {
                ui.add(egui::Label::new(RichText::new(h).small().color(p.warn)).wrap());
            }
            if let Some(block) = &sh.st.board_busy_node {
                let role = match block.as_str() {
                    "BZ" => Role::Bz,
                    _ => Role::Bu,
                };
                if ui
                    .button(RichText::new(format!("⏏ Освободить плату: остановить {} в узле и подключиться", role.name())).color(p.warn))
                    .on_hover_text("Блок узла закроет соединение с платой; UGCTL на это время потеряет этот блок. Запустить обратно — в карточке узла.")
                    .clicked()
                {
                    sh.job(Job::ReleaseFromNode(block.clone(), role, sh.cfg.addr(role).to_string()));
                }
            }
            if vboard::AVAILABLE {
                let mut cmp = sh.cfg.compare_virtual;
                if ui
                    .checkbox(&mut cmp, "сверять ответы с виртуальной платой")
                    .on_hover_text("Каждый запрос к настоящей плате параллельно исполняет тот же код прошивки в студии; расхождения статуса и read_data помечаются в «Обмене» (≠ вирт.), как --compare у ugctl-node. Аптайм, время, датчики не сверяются.")
                    .changed()
                {
                    let mut c = sh.cfg.clone();
                    c.compare_virtual = cmp;
                    sh.act(Act::SaveCfg(Box::new(c)));
                }
                if sh.st.compare && !sh.st.link_virtual && sh.st.link.is_some() {
                    let (n, bad) = sh.st.compare_n;
                    if sh.st.vboard.is_some() {
                        hint(ui, &p, "Сверка на паузе: остановите сервер виртуальной платы — у них общее ядро прошивки.");
                    } else {
                        ui.label(
                            RichText::new(format!("сверено {n}, расхождений {bad}"))
                                .small()
                                .color(if bad > 0 { p.err } else { p.muted }),
                        );
                    }
                }
            }
            if sh.st.link.is_some() && !sh.st.link_virtual && ui.button("Отключиться").clicked() {
                sh.job(Job::Disconnect);
            }
            ui.add_space(4.0);
            for r in Role::ALL {
                ui.horizontal(|ui| {
                    if ui.button(format!("Подключить {}", r.name())).clicked() {
                        sh.connect_real(r);
                    }
                    ui.label(RichText::new(sh.cfg.addr(r)).monospace().color(p.fg2));
                });
            }
        });
        card(&mut c[1], &p, "Виртуальная плата", |ui| {
            if !vboard::AVAILABLE {
                ui.label(RichText::new("Студия собрана без исходников прошивки (H7_FW_DIR). См. BUILD.md.").color(p.warn));
                return;
            }
            para(ui, &p, "Тот же код app/ прошивки, что на плате, поверх модели HAL. Слушает 127.0.0.1 — к ней подключается и ugctl-node.");
            if let Some(dir) = fw_dir.as_deref() {
                hint(ui, &p, &format!("прошивка: {}", dir.display()));
            } else if let Some(dir) = vboard::fw_dir() {
                hint(ui, &p, &format!("прошивка: {dir}"));
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                for pg in [Pg14::Low, Pg14::High, Pg14::Bounce] {
                    let sel = sh.cfg.vboard_pg14 == pg;
                    if ui.selectable_label(sel, pg.label()).clicked() && !sel {
                        let mut c = sh.cfg.clone();
                        c.vboard_pg14 = pg;
                        sh.act(Act::SaveCfg(Box::new(c)));
                        if sh.st.vboard.is_some() {
                            sh.job(Job::VReset(pg));
                        }
                    }
                }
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
                    if ui.button("⟲ Перезапуск").on_hover_text("как кнопка RESET: роль читается заново").clicked() {
                        sh.job(Job::VReset(sh.cfg.vboard_pg14));
                    }
                    if ui.button("■ Остановить").clicked() {
                        sh.job(Job::VStop);
                    }
                }
                if let Some(root) = &fw_dir {
                    if ui
                        .add_enabled(sh.st.busy.is_none(), egui::Button::new("⟳ Пересобрать из кода"))
                        .on_hover_text("Перекомпилировать app/*.c и горячо обновить виртуальную плату без перезапуска студии")
                        .clicked()
                    {
                        sh.job(Job::VRebuild(root.clone(), sh.cfg.vboard_pg14));
                    }
                    if ui.button("Zed").on_hover_text("Открыть папку прошивки в Zed").clicked() {
                        sh.act(Act::OpenDirZed(root.clone()));
                    }
                }
            });
            if let Some(msg) = &sh.st.vboard_last_build {
                badge(ui, &p, msg, p.ok);
            }
            if let Some((port, _)) = sh.st.vboard {
                hint(ui, &p, &format!("ugctl-node backend BU stm32 127.0.0.1:{port} --compare"));
            }
        });
        card(&mut c[2], &p, "Лог и SWD", |ui| {
            ui.horizontal(|ui| {
                ui.label("USART3:");
                if let Some(lp) = &sh.st.log_port {
                    ui.label(RichText::new(lp).monospace());
                    if ui.button("✕").clicked() {
                        sh.job(Job::LogClose);
                    }
                } else {
                    egui::ComboBox::from_id_salt("logport").selected_text("выбрать порт").show_ui(ui, |ui| {
                        for port in &sh.ports {
                            if ui.selectable_label(false, format!("{}  {}", port.name, port.desc)).clicked() {
                                let mut c = sh.cfg.clone();
                                c.log_port = port.name.clone();
                                sh.act(Act::SaveCfg(Box::new(c)));
                                sh.job(Job::LogOpen(port.name.clone()));
                            }
                        }
                    });
                    if ui.button("⟳").on_hover_text("обновить список портов").clicked() {
                        sh.act(Act::RefreshPorts);
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("SWD:");
                if sh.st.swd.is_some() {
                    if ui.button("Открыть экран SWD").clicked() {
                        sh.act(Act::Go(View::Swd));
                    }
                } else if ui.button("Подключить (OpenOCD, stm32h7x)").clicked() {
                    sh.job(Job::SwdStart(sh.cfg.ocd.clone()));
                }
            });
        });
    });
    ui.add_space(10.0);
    ui.columns(2, |c| {
        card(&mut c[0], &p, "Плата сейчас", |ui| {
            if sh.connected() {
                ui.horizontal(|ui| {
                    if ui.button("⟳ GetBlockStatus").clicked() {
                        sh.job(Job::Status);
                    }
                    if ui.button("Отключиться").clicked() {
                        sh.job(Job::Disconnect);
                    }
                });
            }
            let Some(s) = &sh.st.status else {
                let msg = sh.st.status_err.clone().unwrap_or_else(|| "не подключено".into());
                ui.label(RichText::new(msg).color(p.muted));
                return;
            };
            egui::Grid::new("st").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
                kv(ui, &p, "Роль", sh.st.param("board_role").unwrap_or("—"));
                kv(
                    ui,
                    &p,
                    "Перемычка",
                    format!(
                        "{} · {}",
                        sh.st.param("board_jumper").unwrap_or("—"),
                        sh.st.param("board_jumper_state").unwrap_or("—")
                    ),
                );
                kv(ui, &p, "Роль прошлого запуска", sh.st.param("board_role_last").unwrap_or("—"));
                kv(ui, &p, "block_type", format!("{} ({})", s.block_type, crate::core::pb::block_name(s.block_type)));
                kv(ui, &p, "Статус", &s.status_message);
                if let Some(l) = &s.link_stats {
                    kv(
                        ui,
                        &p,
                        "LinkStats",
                        format!("ok {} · CRC {} · кадр {} · {}", l.frames_ok, l.crc_errors, l.frame_errors, l.source),
                    );
                }
                kv(ui, &p, "Устройств", sh.st.devices.len().to_string());
            });
            let mut keys: Vec<_> = s.parameters.iter().filter(|(k, _)| !k.starts_with("board_")).collect();
            keys.sort();
            if !keys.is_empty() {
                ui.add_space(4.0);
                egui::CollapsingHeader::new("Остальные параметры").show(ui, |ui| {
                    egui::Grid::new("par").num_columns(2).show(ui, |ui| {
                        for (k, v) in keys {
                            kv(ui, &p, k, v.as_str());
                        }
                    });
                });
            }
        });
        bridge_card(&mut c[1], sh);
        c[1].add_space(8.0);
        card(&mut c[1], &p, "С чего начать", |ui| {
            let steps = [
                ("1", "Без железа: «Виртуальная плата → Запустить», затем «Проверки → Запустить»."),
                ("2", "Голая NUCLEO: прошить, открыть лог USART3, проверить роль по PG14 (экран «Роль»)."),
                ("3", "Кабель Ethernet: «Подключить БУ», «Проверки». Затем перемычка → БЗ, RESET, «Подключить БЗ»."),
                ("4", "Плата A2 в блоке: «Устройства» — READ датчиков, затем WRITE по одной подсистеме с прибором."),
                ("5", "Если что-то не так: «Обмен» (байты), «Шины» (что выставлено), «SWD» (причина сброса, PG14)."),
            ];
            for (n, s) in steps {
                ui.horizontal_wrapped(|ui| {
                    badge(ui, &p, n, p.accent);
                    ui.label(RichText::new(s).color(p.fg2));
                });
            }
            hint(ui, &p, "Подробно — START.md в репозитории прошивки H743ZI2.");
        });
    });
}

/// Мост для UGCTL: студия вместо UGCTL Server Node в режиме регулировки.
fn bridge_card(ui: &mut egui::Ui, sh: &Shared) {
    let p = sh.pal;
    card(ui, &p, "UGCTL через H7 Studio (без узла)", |ui| {
        para(
            ui,
            &p,
            "В регулировке студия сама отвечает UGCTL по gRPC на портах узла и передаёт команды в своё соединение с платой. В UGCTL ничего менять не нужно. Рабочий режим — как раньше: UGCTL → узел → плата.",
        );
        let mut c = sh.cfg.clone();
        let mut changed = false;
        ui.horizontal(|ui| {
            changed |= ui.checkbox(&mut c.bridge_on, RichText::new("мост для UGCTL").strong()).changed();
            match &sh.st.bridge {
                Some(d) => {
                    badge(ui, &p, "работает", p.ok);
                    ui.label(RichText::new(d).monospace().small().color(p.fg2));
                }
                None if sh.st.bridge_err.is_some() => badge(ui, &p, "не запущен", p.err),
                None => badge(ui, &p, "выключен", p.muted),
            }
        });
        if let Some(e) = &sh.st.bridge_err {
            ui.add(egui::Label::new(RichText::new(e).small().color(p.warn)).wrap());
            if sh.st.bridge_node_busy
                && ui
                    .button(RichText::new("■ Остановить блоки UGCTL Server Node и включить мост").color(p.warn))
                    .on_hover_text("Узел освободит порты 50051/50052 и плату. Запустить узел обратно — в его окне или `ugctl-node`.")
                    .clicked()
            {
                let (ip, ports) = sh.cfg.bridge_spec();
                sh.job(Job::BridgeTakeOver(ip, ports));
            }
        }
        ui.horizontal(|ui| {
            changed |= ui
                .checkbox(&mut c.bridge_lan, "UGCTL на другом ПК (слушать все сети)")
                .on_hover_text("0.0.0.0 вместо 127.0.0.1. Без TLS и пароля, как у узла: держите сеть закрытой.")
                .changed();
            changed |= ui
                .checkbox(&mut c.bridge_read_only, "UGCTL только читает")
                .on_hover_text("WRITE / INIT / PARAM от UGCTL отклоняются, READ проходит")
                .changed();
        });
        if changed {
            sh.act(Act::SaveCfg(Box::new(c)));
        }
        if sh.st.bridge.is_some() {
            let target = match (&sh.st.link, sh.st.link_virtual) {
                (Some(a), true) => format!("виртуальная плата {a}"),
                (Some(a), false) => format!("плата {a}"),
                (None, _) => "нет — подключитесь к плате выше, иначе UGCTL получит «нет связи»".into(),
            };
            egui::Grid::new("bridge").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
                kv(ui, &p, "Куда идут команды", target);
                kv(
                    ui,
                    &p,
                    "Запись от UGCTL",
                    if sh.st.bridge_writes {
                        "разрешена"
                    } else if sh.cfg.bridge_read_only {
                        "закрыта: «только читает»"
                    } else {
                        "закрыта замком 🔒 — откройте в шапке"
                    },
                );
                kv(
                    ui,
                    &p,
                    "Запросов UGCTL",
                    format!(
                        "{}{}",
                        sh.st.bridge_n,
                        sh.st.bridge_peer.as_ref().map(|p| format!(" · последний от {p}")).unwrap_or_default()
                    ),
                );
            });
            hint(
                ui,
                &p,
                "Каждая команда UGCTL видна в «Обмене» с меткой UGCTL; значения на «Регулировке» обновляются сами.",
            );
        }
    });
}
