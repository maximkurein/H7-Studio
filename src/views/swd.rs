//! SWD через OpenOCD (stm32h7x): состояние ядра, причина сброса, PG14, светодиоды.

use crate::app::Shared;
use crate::core::catalog::{self, reg};
use crate::fmt::bin_groups;
use crate::widgets::*;
use crate::worker::Job;
use eframe::egui::{self, RichText};

pub fn show(ui: &mut egui::Ui, sh: &Shared) {
    let p = sh.pal;
    h1(ui, &p, "SWD", "OpenOCD + ST-Link на NUCLEO (CN1). Регистры читаются без остановки ядра. Тот же OpenOCD отдаёт GDB :3333 для VS Code / CubeIDE.");
    let Some(s) = &sh.st.swd else {
        ui.horizontal(|ui| {
            if primary(ui, &p, "Подключить SWD").clicked() {
                sh.job(Job::SwdStart(sh.cfg.ocd.clone()));
            }
            ui.label(
                RichText::new(format!("{} {}", sh.cfg.ocd.exe, sh.cfg.ocd.args.join(" ")))
                    .monospace()
                    .small()
                    .color(p.muted),
            );
        });
        hint(ui, &p, "Нужен OpenOCD (brew install open-ocd) или из STM32CubeIDE; путь и аргументы — в Настройках.");
        return;
    };
    ui.horizontal(|ui| {
        badge(ui, &p, &s.state, if s.state == "running" { p.ok } else { p.warn });
        if let Some(id) = s.idcode {
            let dev = id & 0xFFF;
            let ok = dev == reg::DEV_ID_H743;
            badge(
                ui,
                &p,
                &format!(
                    "DEV_ID 0x{dev:03x} rev 0x{:04x}{}",
                    id >> 16,
                    if ok { " · STM32H743" } else { " · не H743!" }
                ),
                if ok { p.ok } else { p.err },
            );
        }
        for (label, cmd) in [("Стоп", "halt"), ("Пуск", "resume"), ("Сброс", "reset run")] {
            if ui.button(label).clicked() {
                sh.job(Job::SwdCmd(cmd));
            }
        }
        if ui.button("⟳ Прочитать").clicked() {
            sh.job(Job::SwdRead);
        }
        if ui.button("Отключить").clicked() {
            sh.job(Job::SwdStop);
        }
    });
    hint(ui, &p, "«Стоп» дольше 2 с — проверка сторожа (START.md, шаг 10): после «Пуск» плата перезапустится, RCC_RSR покажет IWDG1.");
    ui.add_space(6.0);
    ui.columns(2, |c| {
        card(&mut c[0], &p, "Регистры", |ui| {
            egui::Grid::new("regs").striped(true).num_columns(3).spacing([12.0, 4.0]).show(ui, |ui| {
                for (name, addr, val) in &s.regs {
                    ui.label(RichText::new(name).color(p.fg2));
                    ui.label(RichText::new(format!("0x{addr:08x}")).monospace().small().color(p.muted));
                    ui.label(RichText::new(val.map(|v| format!("0x{v:08x}")).unwrap_or("—".into())).monospace());
                    ui.end_row();
                }
            });
        });
        card(&mut c[1], &p, "Разбор", |ui| {
            let get = |a: u32| s.regs.iter().find(|r| r.1 == a).and_then(|r| r.2);
            if let Some(rsr) = get(reg::RCC_RSR) {
                ui.label(RichText::new("Причина последнего сброса (RCC_RSR):").strong());
                let r = catalog::rsr_reasons(rsr);
                if r.is_empty() {
                    ui.label("флагов нет");
                }
                for x in r {
                    ui.label(format!("• {x}"));
                }
                hint(ui, &p, "Прошивка сама очищает флаги при старте (RMVF) и пишет причину в лог.");
            }
            if let Some(g) = get(reg::GPIOG_IDR) {
                ui.add_space(4.0);
                ui.label(format!("PG14 = {} → {}", (g >> 14) & 1, if (g >> 14) & 1 == 0 { "БУ" } else { "БЗ" }));
            }
            if let Some(f) = get(reg::GPIOF_ODR) {
                ui.label(RichText::new(format!("шина PF: {}", bin_groups(f & 0xFFFF, 16))).monospace());
            }
            let ld1 = get(reg::GPIOB_ODR).map(|v| v & 1);
            let ld3 = get(reg::GPIOE_ODR).map(|v| (v >> 1) & 1);
            ui.label(format!(
                "LD1 {} · LD3 {}",
                ld1.map(|v| v.to_string()).unwrap_or("—".into()),
                ld3.map(|v| v.to_string()).unwrap_or("—".into())
            ));
        });
    });
    ui.add_space(6.0);
    egui::CollapsingHeader::new("Вывод OpenOCD").show(ui, |ui| {
        for l in &s.log {
            ui.label(RichText::new(l).monospace().small().color(p.muted));
        }
    });
}
