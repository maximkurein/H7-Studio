//! Экран «Память и векторы» (в стиле Pill Studio):
//! 1) карта регионов Flash/RAM/D2 ETH DMA/MPU/.noinit + размеры модулей прошивки;
//! 2) таблица векторов Cortex-M7 / STM32H743 NVIC с переходом к обработчикам в редакторе.

use crate::app::{Act, Shared};
use crate::core::editor;
use crate::widgets::*;
use eframe::egui::{self, RichText};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Map,
    Vectors,
    Boot,
    Reference,
}

#[derive(Default)]
pub struct St {
    tab: Tab,
    only_used: bool,
    filter: String,
}

pub fn show(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    egui::ScrollArea::vertical().show(ui, |ui| {
        crate::kit::title(
            ui,
            &p,
            "Память и векторы",
            &if sh.cfg.profile().project {
                "Распределение Flash/SRAM/MPU для STM32H743ZIT6 (ETH DMA в D2 SRAM, .noinit fault_record, RTC BKP0R) и таблица векторов NVIC.".to_string()
            } else {
                format!("Карта памяти {} и таблица векторов NVIC; по открытому ELF — секции и адреса старта.", sh.cfg.profile().chip)
            },
        );
        super::image::bar(ui,sh);
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut st.tab, Tab::Map, "Карта памяти и секции");
            ui.selectable_value(&mut st.tab, Tab::Vectors, "Векторы прерываний (NVIC)");
            ui.selectable_value(&mut st.tab,Tab::Boot,"Старт и сброс");
            ui.selectable_value(&mut st.tab, Tab::Reference, format!("Справочник {}", sh.cfg.profile().short));
            if sh.cfg.profile().project && ui.button("Открыть fault_record.c в редакторе").clicked() {
                sh.act(Act::OpenEditor("app/diag/fault_record.c".into(), Some("ugctl_fault_record".into())));
            }
        });
        ui.add_space(6.0);
        match st.tab {
            Tab::Map => if let Some(img)=&sh.st.image {super::image::map(ui,sh,img,&mut st.filter)}else{ui.label("Для точных размеров откройте ELF. Ниже справочные оценки.");map_tab(ui,sh)},
            Tab::Vectors => super::image::vectors(ui,sh),
            Tab::Boot=>if let Some(img)=&sh.st.image{super::image::boot(ui,sh,img)}else{ui.label("Откройте ELF, чтобы увидеть адреса начального стека и старта.");},
            Tab::Reference=>{ui.label("Справочная конфигурация. Значения не считаны с контроллера.");map_tab(ui,sh);vectors_tab(ui,sh,st)},
        }
    });
}

fn map_tab(ui: &mut egui::Ui, sh: &Shared) {
    let p = sh.pal;
    let pr = sh.cfg.profile();
    if !pr.project {
        regions(ui, sh);
        return;
    }

    // Визуальные шкалы основных областей
    ui.columns(2, |cols| {
        card(&mut cols[0], &p, "Flash (2048 КБ · 0x0800_0000)", |ui| {
            gauge(ui, &p, 0.08, "app/ ~21 КБ + HAL/FreeRTOS/LwIP ~140 КБ (оценка ~8%)", p.accent, ui.available_width());
            ui.add_space(4.0);
            para(ui, &p, "Прикладной слой app/ (libugctl_app.a, 29 модулей) занимает ~21 КБ Flash (.text + .rodata). После генерации CubeMX добавятся HAL, FreeRTOS и LwIP.");
            if let Some(fw) = editor::resolve_fw_dir(&sh.cfg) {
                let lib = fw.join("build").join("arm").join("libugctl_app.a");
                if let Ok(meta) = std::fs::metadata(&lib) {
                    badge(ui, &p, &format!("libugctl_app.a: {} КБ на диске", meta.len() / 1024), p.ok);
                } else {
                    hint(ui, &p, "Соберите app/ через tools/build_arm.ps1 или make arm для проверки размера.");
                }
            }
        });
        card(&mut cols[1], &p, "RAM (1024 КБ суммарно: DTCM + AXI + D2 + D3)", |ui| {
            gauge(ui, &p, 0.28, "AXI SRAM: куча FreeRTOS 128 КБ + буферы app/ ~12 КБ", p.dig, ui.available_width());
            ui.add_space(4.0);
            gauge(ui, &p, 0.88, "D2 SRAM (0x3000_0000): MPU Region 0 = 256 КБ Non-Cacheable (ETH DMA)", p.warn, ui.available_width());
            ui.add_space(4.0);
            para(ui, &p, "Критично для STM32H7: дескрипторы и буферы ETH DMA должны лежать в 0x3000_0000 с отключённым кэшем (MPU Non-Cacheable), а DTCM (0x2000_0000) недоступна для DMA!");
        });
    });

    ui.add_space(8.0);
    card(ui, &p, "Ключевые буферы и секции прошивки app/", |ui| {
        egui::Grid::new("sec_tbl").num_columns(5).spacing([14.0, 5.0]).striped(true).show(ui, |ui| {
            for h in ["Секция / структура", "Область", "Размер", "Назначение", "Код"]
            {
                ui.label(RichText::new(h).strong().color(p.fg2));
            }
            ui.end_row();
            let items: &[(&str, &str, &str, &str, &str, &str)] = &[
                (
                    "g_mem (4 окна памяти)",
                    "AXI SRAM .bss",
                    "8 КБ (4×2 КБ)",
                    "RAM/ROM/EXT_RAM/EXT_ROM + таблица порогов THR1",
                    "app/common/memory_proto.c",
                    "UGCTL_MEM_REGION_SIZE",
                ),
                (
                    "g_ring (event_log)",
                    "AXI SRAM .bss",
                    "~1 КБ (64 зап.)",
                    "Кольцевой журнал событий (BOOT, ROLE_CHANGED, FAULT)",
                    "app/common/event_log.c",
                    "ugctl_event_log_push(",
                ),
                (
                    "g_fault (.noinit)",
                    "D3 SRAM4 .noinit",
                    "~96 Б",
                    "Запись сбоя HardFault / WDT, переживает сброс МК",
                    "app/diag/fault_record.c",
                    "ugctl_fault_record_t",
                ),
                (
                    "RTC->BKP0R",
                    "Backup Domain",
                    "4 Б",
                    "Хранит last_role между запусками платы",
                    "app/board/board_role.c",
                    "hw_hal_backup_read",
                ),
                (
                    "ugctl_dispatch_rpc стек",
                    "Стек UgctlNet (4 КБ)",
                    "~1.7 КБ пик",
                    "Буферы ugctl_cmd_req/resp и block_status на стеке задачи",
                    "app/dispatch/dispatch.c",
                    "ugctl_dispatch_rpc(",
                ),
                (
                    "ETH DMA + LwIP pool",
                    "D2 SRAM 0x3000_0000",
                    "256 КБ MPU NC",
                    "Дескрипторы ETH TX/RX и буферы сокетов LwIP",
                    "docs/CUBEMX_SETUP.md",
                    "0x30000000",
                ),
            ];
            for (name, area, sz, what, file, anchor) in items {
                ui.label(RichText::new(*name).monospace().color(p.fg));
                ui.label(RichText::new(*area).small().color(p.clk));
                ui.label(RichText::new(*sz).monospace().size(11.5));
                ui.label(RichText::new(*what).small().color(p.fg2));
                ui.horizontal(|ui| {
                    if ui.small_button("Код").clicked() {
                        sh.act(Act::OpenCode((*file).into(), Some((*anchor).into())));
                    }
                    if ui.small_button("Редактор").clicked() {
                        sh.act(Act::OpenEditor((*file).into(), Some((*anchor).into())));
                    }
                });
                ui.end_row();
            }
        });
    });

    ui.add_space(8.0);
    regions(ui, sh);
}

fn regions(ui: &mut egui::Ui, sh: &Shared) {
    let p = sh.pal;
    let pr = sh.cfg.profile();
    let rm = if pr.project { "RM0433" } else { "RM0410" };
    card(ui, &p, &format!("Карта адресного пространства {} ({rm})", pr.chip), |ui| {
        egui::Grid::new("mem_regions").num_columns(6).spacing([14.0, 5.0]).striped(true).show(ui, |ui| {
            for h in ["Область", "Начало", "Размер", "Домен", "MPU", "Назначение"] {
                ui.label(RichText::new(h).strong().color(p.fg2));
            }
            ui.end_row();
            for r in pr.mem {
                ui.label(RichText::new(r.name).strong().color(p.tone(r.tone)));
                ui.label(RichText::new(format!("0x{:08X}", r.start)).monospace());
                ui.label(RichText::new(format!("{} КБ", r.size_kb)).monospace());
                ui.label(RichText::new(r.domain).small().color(p.fg2));
                ui.label(RichText::new(r.mpu).small().color(p.fg2));
                ui.add(egui::Label::new(RichText::new(r.usage).small().color(p.fg2)).wrap());
                ui.end_row();
            }
        });
    });
}

fn vectors_tab(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    ui.horizontal(|ui| {
        ui.checkbox(&mut st.only_used, "только задействованные в прошивке");
        hint(
            ui,
            &p,
            "FreeRTOS configLIBRARY_MAX_SYSCALL_INTERRUPT_PRIORITY = 5 (приоритеты 5..15 могут вызывать FromISR).",
        );
    });
    ui.add_space(4.0);
    let pr = sh.cfg.profile();
    card(ui, &p, &format!("Таблица векторов Cortex-M7 / {} (VTOR = 0x0800_0000)", pr.chip), |ui| {
        egui::Grid::new("vec_tbl").num_columns(6).spacing([12.0, 5.0]).striped(true).show(ui, |ui| {
            for h in ["IRQ", "Смещ.", "Вектор", "Приор.", "Назначение в прошивке", "Код"]
            {
                ui.label(RichText::new(h).strong().color(p.fg2));
            }
            ui.end_row();
            for v in pr.vectors {
                if st.only_used && !v.used {
                    continue;
                }
                ui.label(RichText::new(format!("{}", v.num)).monospace().color(p.muted));
                ui.label(RichText::new(format!("0x{:03X}", v.offset)).monospace().size(11.5));
                ui.label(RichText::new(v.name).monospace().color(if v.used { p.accent } else { p.fg2 }));
                ui.label(RichText::new(v.prio).monospace().size(11.5));
                ui.add(egui::Label::new(RichText::new(v.note).small().color(p.fg2)).wrap());
                if let Some(f) = v.file {
                    ui.horizontal(|ui| {
                        if ui.small_button("Код").clicked() {
                            sh.act(Act::OpenCode(f.into(), Some(v.anchor.into())));
                        }
                        if ui.small_button("Редактор").clicked() {
                            sh.act(Act::OpenEditor(f.into(), Some(v.anchor.into())));
                        }
                    });
                } else {
                    ui.label(RichText::new("—").color(p.muted));
                }
                ui.end_row();
            }
        });
    });
}
