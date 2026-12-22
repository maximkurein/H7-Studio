//! Роль и перемычка: цепь X11:25B → DD25 → DD6 → PG14, таблица ролей, живые значения.

use crate::app::Shared;
use crate::core::catalog::{self, reg, Role};
use crate::core::vboard::Pg14;
use crate::widgets::*;
use crate::worker::Job;
use eframe::egui::{self, RichText, Stroke};

pub struct St {
    temp: f32,
}

impl Default for St {
    fn default() -> Self {
        St { temp: 25.5 }
    }
}

pub fn show(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    crate::kit::title(
        ui,
        &p,
        "Роль и перемычка",
        "Одна прошивка на БУ и БЗ. Роль читается один раз при старте: 16 чтений PG14 по 1 мс, все должны совпасть.",
    );
    card(ui, &p, "Цепь перемычки (проверено по Э3 платы A2)", |ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 84.0), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        let n = catalog::CHAIN.len() as f32;
        let w = (rect.width() - 20.0) / n;
        for (i, (name, note)) in catalog::CHAIN.iter().enumerate() {
            let x = rect.left() + 10.0 + i as f32 * w;
            let b = egui::Rect::from_min_size(egui::pos2(x + 6.0, rect.top() + 8.0), egui::vec2(w - 22.0, 38.0));
            let c = if *name == "DD25 1564ТЛ2У" {
                p.warn
            } else if *name == "PG14" {
                p.accent
            } else {
                p.line2
            };
            painter.rect(b, 6.0, p.panel2, Stroke::new(1.5_f32, c), egui::StrokeKind::Inside);
            painter.text(b.center(), egui::Align2::CENTER_CENTER, name, egui::FontId::proportional(12.5), p.fg);
            painter.text(
                egui::pos2(b.center().x, b.bottom() + 14.0),
                egui::Align2::CENTER_CENTER,
                note,
                egui::FontId::proportional(10.5),
                p.muted,
            );
            if i + 1 < catalog::CHAIN.len() {
                let y = b.center().y;
                painter.arrow(egui::pos2(b.right() + 2.0, y), egui::vec2(14.0, 0.0), Stroke::new(1.5_f32, p.fg2));
            }
        }
        hint(ui, &p, "Одна инверсия в DD25: свободный контакт 25B (+5 В через R74) даёт на PG14 ноль. PE2 на этой плате — линия SPCK_0, не перемычка.");
    });
    ui.add_space(8.0);
    let cur = sh.st.board_role();
    card(ui, &p, "Таблица ролей", |ui| {
        egui::Grid::new("roles").striped(true).num_columns(6).spacing([18.0, 6.0]).show(ui, |ui| {
            for h in ["Роль", "Перемычка", "Уровень PG14", "IP:порт", "Светодиод", ""]
            {
                ui.label(RichText::new(h).strong().color(p.fg2));
            }
            ui.end_row();
            for r in Role::ALL {
                let here = cur == Some(r);
                let txt = |s: &str| RichText::new(s).color(if here { p.accent } else { p.fg });
                ui.label(txt(r.name()).strong());
                ui.label(txt(r.jumper()));
                ui.label(txt(r.pg14()).monospace());
                ui.label(txt(&format!("{}:{}", r.ip(), r.port())).monospace());
                ui.label(txt(if r == Role::Undefined {
                    "LD3: серии по 3 вспышки"
                } else {
                    "LD1: 500 мс"
                }));
                if here {
                    badge(ui, &p, "сейчас", p.accent);
                } else {
                    ui.label("");
                }
                ui.end_row();
            }
        });
    });
    ui.add_space(8.0);
    ui.columns(2, |c| {
        card(&mut c[0], &p, "Виртуальная плата", |ui| {
            let Some(s) = &sh.st.vsnap else {
                ui.label(RichText::new("не запущена — Связь → Виртуальная плата").color(p.muted));
                return;
            };
            ui.horizontal(|ui| {
                ui.label("Перемычка:");
                for pg in [Pg14::Low, Pg14::High, Pg14::Bounce] {
                    if ui.selectable_label(s.pg14_mode == pg.code(), pg.label()).on_hover_text("перезапуск с этим уровнем").clicked() {
                        sh.job(Job::VReset(pg));
                    }
                }
            });
            egui::Grid::new("vb").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
                kv(ui, &p, "Роль (g_board)", Role::from_fw(s.role).name());
                kv(ui, &p, "raw / чтений HIGH", format!("{} / {}/16", s.raw_level, s.high_reads));
                kv(ui, &p, "Прошлый запуск (backup RTC)", Role::from_fw(s.last_role).name());
                kv(ui, &p, "IP:порт", format!("{}.{}.{}.{}:{}", s.ip[0], s.ip[1], s.ip[2], s.ip[3], s.tcp_port));
                kv(ui, &p, "Причина", s.reason());
            });
            ui.horizontal(|ui| {
                for (i, (name, col)) in [("LD1", p.ok), ("LD2", p.clk), ("LD3", p.err)].iter().enumerate() {
                    let on = s.leds[i] != 0;
                    let (r, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
                    ui.painter().circle_filled(r.center(), 6.0, if on { *col } else { p.panel3 });
                    ui.label(RichText::new(*name).small());
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("DS18B20, °C:");
                ui.add(egui::DragValue::new(&mut st.temp).range(-55.0..=125.0).speed(0.25));
                if ui.button("задать").clicked() {
                    sh.job(Job::VTemp(st.temp));
                }
                if ui.button("СТОП (INT0)").on_hover_text("внешнее прерывание PD12: останавливает процесс").clicked() {
                    sh.job(Job::VStopSignal);
                }
            });
        });
        card(&mut c[1], &p, "Настоящая плата", |ui| {
            match (sh.st.board_role(), sh.st.link_virtual) {
                (Some(r), false) => {
                    ui.label(format!("Плата сообщает роль {} · перемычка {} · {}", r.name(), sh.st.param("board_jumper").unwrap_or("—"), sh.st.param("board_jumper_state").unwrap_or("—")));
                    if sh.st.param("board_jumper_state") == Some("changed") {
                        ui.label(RichText::new("Перемычку сдвинули на ходу: роль не меняется до перезапуска.").color(p.warn));
                    }
                }
                _ => {
                    ui.label(RichText::new("нет связи с настоящей платой").color(p.muted));
                }
            }
            ui.add_space(4.0);
            match &sh.st.swd {
                Some(s) => {
                    let idr = s.regs.iter().find(|r| r.1 == reg::GPIOG_IDR).and_then(|r| r.2);
                    match idr {
                        Some(v) => {
                            let lvl = (v >> 14) & 1;
                            let r = if lvl == 0 { Role::Bu } else { Role::Bz };
                            ui.label(RichText::new(format!("PG14 по SWD сейчас: {lvl} → {}", r.name())).strong());
                        }
                        None => {
                            ui.label("PG14 по SWD: нет чтения");
                        }
                    }
                }
                None => hint(ui, &p, "Подключите SWD, чтобы видеть PG14 прямо сейчас (GPIOG_IDR, бит 14)."),
            }
            ui.add_space(4.0);
            para(ui, &p, "На голой NUCLEO вход висит (без подтяжки): провод PG14 на GND даёт БУ, на 3V3 — БЗ. После смены — RESET.");
        });
    });
}
