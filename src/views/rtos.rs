//! Панель FreeRTOS (в стиле Pill Studio): задачи прошивки БУ/БЗ, стеки, куча heap_4,
//! живые метрики (LinkStats, IWDG, аптайм) и интерактивная схема потоков данных с переходом в редактор.

use crate::app::{Act, Shared};
use crate::canvas::Canvas;
use crate::core::diag::Mode;
use crate::core::h743;
use crate::fmt;
use crate::theme::mix;
use crate::widgets::*;
use crate::worker::Job;
use eframe::egui::{self, Align2, RichText, Stroke};

#[derive(Default)]
pub struct St {
    selected_node: Option<&'static str>,
}

pub fn show(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    egui::ScrollArea::vertical().show(ui, |ui| {
        crate::kit::title(
            ui,
            &p,
            "Исполнение программы",
            "Суперцикл, FreeRTOS и причины сброса. Источник данных указан рядом с измерениями.",
        );

        let kind = sh.cfg.kind();
        ui.horizontal_wrapped(|ui| {
            if kind.is_rust() {
                if ui.button(format!("Открыть {} в редакторе", kind.main_file())).clicked() {
                    sh.act(Act::OpenEditor(kind.main_file().into(), Some("fn main".into())));
                }
                if ui.button("Открыть rust/h7-diag в редакторе").clicked() {
                    sh.act(Act::OpenEditor("rust/h7-diag/src/lib.rs".into(), Some("pub struct H7Diag".into())));
                }
            } else if crate::core::editor::resolve_fw_dir(&sh.cfg).and_then(|d| crate::core::firmware::make_target(&d)).is_some() {
                // C + FreeRTOS в раскладке CubeMX (учебная F767ZI)
                if ui.button("Открыть Core/Src/freertos.c в редакторе").clicked() {
                    sh.act(Act::OpenEditor("Core/Src/freertos.c".into(), Some("MX_FREERTOS_Init".into())));
                }
                if ui.button("Открыть Core/Src/main.c в редакторе").clicked() {
                    sh.act(Act::OpenEditor("Core/Src/main.c".into(), Some("SystemClock_Config".into())));
                }
            } else {
            if ui.button("Открыть main_template_freertos.c в редакторе").clicked() {
                sh.act(Act::OpenEditor("tools/main_template_freertos.c".into(), Some("osThreadNew".into())));
            }
            if ui.button("Открыть watchdog.c в редакторе").clicked() {
                sh.act(Act::OpenEditor("app/diag/watchdog.c".into(), Some("ugctl_wdt_service".into())));
            }
            }
            if sh.st.vboard.is_some() && ui.button("Подать СТОП (INT0 PD12)").clicked() {
                sh.job(Job::VStopSignal);
            }
        });
        ui.add_space(6.0);

        execution(ui,sh);
        // Rust-плата без TCP: снимок есть, пока плата запущена.
        let snap = sh.st.vsnap.filter(|_| sh.st.virtual_connected() || (sh.st.vboard.is_some() && !kind.has_exchange()));
        // Живые метрики (от подключённой платы / виртуальной платы)
        ui.columns(4, |c| {
            let tick_str = snap.map(|s| fmt::uptime((s.tick_ms / 1000) as u64)).unwrap_or_else(|| "—".into());
            metric_card(&mut c[0], sh, "Тик / аптайм", &tick_str, "HAL tick (1 кГц)");

            let wdt = snap.map(|s| format!("{} обслуживаний", s.iwdg_kicks)).unwrap_or_else(|| "—".into());
            metric_card(&mut c[1], sh, "Сторож IWDG1", &wdt, "виртуальная плата");

            let (ok_c, err_c) = sh
                .st
                .status
                .as_ref()
                .and_then(|s| s.link_stats.as_ref())
                .map(|l| (l.frames_ok.to_string(), format!("CRC {} · кадр {}", l.crc_errors, l.frame_errors)))
                .unwrap_or_else(|| ("—".into(), "нет подключения".into()));
            metric_card(&mut c[2], sh, "Кадры TCP", &ok_c, &err_c);

            // Без TCP (Rust-прошивка) роль берётся из лога платы.
            let role_s = sh.st.param("board_role").or(sh.st.vfw_info.role.map(|r| r.key())).unwrap_or("—").to_string();
            let j_s = sh.st.param("board_jumper_state").unwrap_or("—").to_string();
            metric_card(&mut c[3], sh, "Роль / PG14", &role_s, &format!("перемычка: {j_s}"));
        });

        ui.add_space(8.0);
        if kind == crate::core::firmware::Kind::RustAsync {
            embassy_model(ui, sh);
            return;
        }
        if kind == crate::core::firmware::Kind::RustSuperloop {
            card(ui, &p, "Справочно · Rust-суперцикл (rust/superloop)", |ui| {
                para(ui, &p, "Один цикл без RTOS, как C по умолчанию: SysTick 1 кГц, флаг СТОП из EXTI15_10, шаг 10 мс (ugctl_core::Board), команды VCP без блокировки, IWDG кормится в конце прохода. g_h7_diag: mode = 2, период и работа шага по DWT, запас MSP, irq[0] — прерывания СТОП. Задач, кучи, очередей нет.");
                if ui.small_button("Код").clicked() {
                    sh.act(Act::OpenCode("rust/superloop/src/main.rs".into(), Some("loop {".into())));
                }
            });
            return;
        }
        if !sh.cfg.profile().project {
            hint(ui, &p, &format!("Справочная схема задач FreeRTOS — у проекта БУ/БЗ на NUCLEO-H743ZI2. На {} студия показывает то, что прочитает по SWD и из лога.", sh.cfg.profile().board));
            return;
        }
        ui.collapsing("Справочно · проектная конфигурация FreeRTOS и схема задач",|ui|{
        ui.columns(2, |cols| {
            card(&mut cols[0], &p, "Задачи FreeRTOS и стеки", |ui| {
                egui::Grid::new("rtos_tasks").num_columns(5).spacing([10.0, 6.0]).striped(true).show(ui, |ui| {
                    for h in ["Задача", "Приоритет", "Стек", "WDT-бит", "Код"] {
                        ui.label(RichText::new(h).strong().color(p.fg2));
                    }
                    ui.end_row();
                    for t in h743::RTOS_TASKS {
                        ui.label(RichText::new(t.name).monospace().strong().color(p.accent))
                            .on_hover_text(format!("Период: {}\n{}", t.period, t.role));
                        ui.label(RichText::new(t.prio).small().color(p.fg2));
                        ui.label(RichText::new(format!("{} Б", t.stack_bytes)).monospace().size(11.5));
                        ui.label(RichText::new(t.wdt_bit).monospace().size(11.5).color(p.clk));
                        ui.horizontal(|ui| {
                            if ui.small_button("Код").clicked() {
                                sh.act(Act::OpenCode(t.file.into(), Some(t.anchor.into())));
                            }
                            if ui.small_button("Редактор").clicked() {
                                sh.act(Act::OpenEditor(t.file.into(), Some(t.anchor.into())));
                            }
                        });
                        ui.end_row();
                    }
                });
                ui.add_space(4.0);
                hint(ui, &p, "Наведите на имя задачи — назначение. Нажмите «Код» или «Редактор» для перехода к реализации.");
            });

            card(&mut cols[1], &p, "Куча FreeRTOS (heap_4, 128 КБ в AXI SRAM)", |ui| {
                gauge(ui, &p, 0.24, "Оценка выделения: ~31 КБ из 128 КБ (стеки + LwIP)", p.dig, ui.available_width());
                ui.add_space(6.0);
                para(
                    ui,
                    &p,
                    "Из кучи выделяются стеки UgctlNet (4 КБ), UgctlStep (2 КБ), tcpip_thread (4 КБ), TCB и буферы сокетов LwIP. Прикладной слой app/ динамическую память (malloc) не использует.",
                );
                ui.add_space(4.0);
                badge(ui, &p, "Риски при переносе на железо (см. START.md)", p.warn);
                para(
                    ui,
                    &p,
                    "1) В main_template_freertos.c нужно вызывать ugctl_wdt_init(), иначе IWDG1 сбросит МК через 2 с.\n\
                     2) В ugctl_tcp_server_task нужен SO_RCVTIMEO, чтобы задача сети отмечалась в WDT при простое.\n\
                     3) Общие структуры (g_proc, g_thr, g_bu/g_bz, event_log) требуют мьютекса между UgctlNet, UgctlStep и ISR PD12.",
                );
            });
        });

        ui.add_space(8.0);
        card(ui, &p, "Поток данных и задач прошивки (нажмите на блок — открыть в редакторе)", |ui| {
            draw_flow(ui, sh, st);
        });
        });
    });
}

fn metric_card(ui: &mut egui::Ui, sh: &Shared, title: &str, val: &str, sub: &str) {
    let p = sh.pal;
    card(ui, &p, "", |ui| {
        ui.label(RichText::new(title).small().color(p.muted));
        ui.label(RichText::new(val).size(20.0).strong().color(p.fg));
        ui.label(RichText::new(sub).small().color(p.fg2));
    });
}

fn draw_flow(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    let (cv, _) = Canvas::new(ui, [0.0, 0.0, 1000.0, 260.0], 290.0);

    #[allow(clippy::type_complexity)]
    let nodes: &[(&str, &str, &str, f32, f32, f32, f32, &str, &str, &str)] = &[
        (
            "eth",
            "ETH / LwIP",
            "TCP :50051 / :50052",
            20.0,
            30.0,
            155.0,
            62.0,
            "clk",
            "app/net/tcp_server.c",
            "ugctl_tcp_server_task",
        ),
        (
            "net",
            "Задача UgctlNet",
            "tcp_server + pb_wire",
            220.0,
            30.0,
            180.0,
            62.0,
            "accent",
            "app/net/tcp_server.c",
            "ugctl_tcp_process_frame(",
        ),
        (
            "disp",
            "Диспетчер",
            "dispatch.c (роль PG14)",
            445.0,
            30.0,
            175.0,
            62.0,
            "accent",
            "app/dispatch/dispatch.c",
            "ugctl_dispatch_command(",
        ),
        (
            "dev",
            "Устройства БУ / БЗ",
            "bu_devices / bz_devices",
            665.0,
            30.0,
            185.0,
            62.0,
            "dig",
            "app/role_bu/bu_devices.c",
            "bu_devices_handle(",
        ),
        (
            "hw",
            "Драйверы шин",
            "SPI · 1-Wire · 1564 · UART",
            865.0,
            30.0,
            120.0,
            62.0,
            "sig",
            "app/drivers/stm32h7_hal_port.c",
            "hw_hal_",
        ),
        (
            "step",
            "Задача UgctlStep",
            "10 мс: процесс, PG14, LED",
            220.0,
            155.0,
            210.0,
            62.0,
            "ok",
            "app/app_main.c",
            "app_step_10ms(",
        ),
        (
            "wdt",
            "Сторож IWDG1",
            "watchdog.c (биты задач)",
            480.0,
            155.0,
            185.0,
            62.0,
            "warn",
            "app/diag/watchdog.c",
            "ugctl_wdt_service(",
        ),
        (
            "isr",
            "ISR PD12 (СТОП)",
            "EXTI15_10 → process_stop",
            720.0,
            155.0,
            200.0,
            62.0,
            "err",
            "app/common/process.c",
            "ugctl_process_stop(",
        ),
    ];

    // Стрелки
    cv.line(&[(175.0, 61.0), (220.0, 61.0)], p.clk, 2.2);
    cv.line(&[(400.0, 61.0), (445.0, 61.0)], p.accent, 2.2);
    cv.line(&[(620.0, 61.0), (665.0, 61.0)], p.dig, 2.2);
    cv.line(&[(850.0, 61.0), (865.0, 61.0)], p.sig, 2.2);
    cv.line(&[(325.0, 155.0), (325.0, 120.0), (532.0, 120.0), (532.0, 92.0)], p.ok, 1.8);
    cv.line(&[(430.0, 186.0), (480.0, 186.0)], p.warn, 1.8);
    cv.line(&[(720.0, 186.0), (690.0, 186.0), (690.0, 120.0), (532.0, 120.0)], p.err, 1.8);

    for &(id, title, sub, x, y, w, h, tone, file, anchor) in nodes {
        let c = p.tone(tone);
        let sel = st.selected_node == Some(id);
        let fill = if sel { mix(c, 28.0, p.panel) } else { mix(c, 12.0, p.panel) };
        cv.rect(x, y, w, h, 7.0, fill, Stroke::new(if sel { 2.4 } else { 1.3 }, c));
        cv.text(x + w / 2.0, y + 22.0, Align2::CENTER_CENTER, title, 12.0, p.fg);
        cv.text(x + w / 2.0, y + 43.0, Align2::CENTER_CENTER, sub, 9.8, c);
        if cv
            .hit(ui, id, x, y, w, h)
            .on_hover_text(format!("{file} ({anchor}) — нажмите, чтобы открыть в редакторе"))
            .clicked()
        {
            st.selected_node = Some(id);
            sh.act(Act::OpenEditor(file.into(), Some(anchor.into())));
        }
    }
}

fn timing(ui: &mut egui::Ui, points: &[(u32, u32)]) {
    if points.is_empty() {
        return;
    }
    let max = points.iter().map(|p| p.0.max(p.1)).max().unwrap_or(1).max(1);
    let elapsed = points.iter().map(|p| p.1 as u64).sum::<u64>() / points.len() as u64;
    let last = points[points.len() - 1];
    ui.label(format!(
        "Период {} мкс · работа {} мкс · среднее {} мкс · {} замеров",
        last.0,
        last.1,
        elapsed,
        points.len()
    ));
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 68.), egui::Sense::hover());
    let dx = r.width() / points.len() as f32;
    for (n, (period, work)) in points.iter().enumerate() {
        let x = r.left() + n as f32 * dx;
        for (v, c) in [(*period, ui.visuals().weak_text_color()), (*work, ui.visuals().hyperlink_color)] {
            let h = (v as f32 / max as f32 * r.height()).max(1.);
            ui.painter().vline(x, r.bottom() - h..=r.bottom(), Stroke::new(dx.clamp(1., 6.), c));
        }
    }
    ui.small("Слева направо по замерам. Серый — период, цветной — работа. SWD показывает выборки.");
}

fn value(v: u32) -> String {
    if v == u32::MAX {
        "—".into()
    } else {
        v.to_string()
    }
}
fn execution(ui: &mut egui::Ui, sh: &Shared) {
    let s = &sh.st;
    if s.virtual_connected() {
        card(ui, &sh.pal, "Виртуальная плата · app_step_10ms на компьютере", |ui| {
            timing(ui, &crate::core::vboard::timings());
        });
    }
    if let Some(swd) = s.swd.as_ref().filter(|x| !x.sim) {
        let pr = swd.chip.unwrap_or(sh.cfg.board).profile();
        if let Some((_, _, Some(flags))) = swd.regs.iter().find(|r| r.1 == pr.reset_reg.1) {
            ui.label(format!("SWD · {} 0x{flags:08X} · {}", pr.reset_reg.0, pr.reset_reasons(*flags).join(", ")));
        }
        if let Some((c, h, _, _)) = swd.faults {
            ui.label(format!("CFSR 0x{c:08X} · HFSR 0x{h:08X} · {}", crate::core::openocd::cfsr_ru(c).join(", ")));
        }
        if let Some(report) = &swd.report {
            let d = &report.0;
            let mode = report.mode();
            card(ui, &sh.pal, mode.title(), |ui| {
                timing(ui, &swd.timing.iter().copied().collect::<Vec<_>>());
                match mode {
                    Mode::Embassy => ui.label(format!(
                        "Опоздание шага 10 мс (макс.) {} мкс · минимум MSP {} Б (общий стек задач) · кучи нет · PVD {}",
                        value(d[5]),
                        value(d[6]),
                        value(d[11])
                    )),
                    Mode::RustSuperloop => {
                        ui.label(format!("Минимум MSP {} Б · кучи нет · PVD {}", value(d[6]), value(d[11])))
                    }
                    _ => ui.label(format!(
                        "Сеть {} мкс · минимум MSP {} Б · свободная куча {} Б · минимум {} Б · PVD {}",
                        value(d[5]),
                        value(d[6]),
                        value(d[7]),
                        value(d[8]),
                        value(d[11])
                    )),
                };
                ui.label(format!(
                    "Счётчики IRQ 0…7   {}",
                    d[12..20].iter().map(|x| value(*x)).collect::<Vec<_>>().join("   ")
                ));
                if mode == Mode::CRtos {
                    ui.label(format!("В очереди {} · ждут мьютекс {}", value(d[9]), value(d[10])));
                }
                if mode.has_tasks() {
                    for (name, state, cpu, stack) in report.tasks() {
                        let cpu = if cpu <= 1000 { format!("{:.1} %", cpu as f32 / 10.) } else { "—".into() };
                        let stack =
                            if mode == Mode::Embassy { "общий".into() } else { format!("{} Б", value(stack)) };
                        ui.monospace(format!(
                            "{name} · {} · CPU {cpu} · минимум стека {stack}",
                            mode.state_name(state)
                        ));
                    }
                }
            });
        } else {
            hint(
                ui,
                &sh.pal,
                "Режим ядра не подтверждён. Нужны сверенный ELF и снимок g_h7_diag из tools/diagnostics.",
            );
        }
    }
    if s.link.is_some() {
        ui.label(format!(
            "TCP · среднее {:.2} мс · пик {:.2} мс · ошибок {}",
            s.link_q.avg_ms, s.link_q.max_ms, s.link_q.err
        ));
    }
    for l in s
        .log
        .iter()
        .rev()
        .filter(|l| {
            l.text.contains("FAULT_PREV:")
                || l.text.contains("BOOT: reset_flags=")
                || l.text.contains("RTOS: tasks created")
                || l.text.contains("=== UGCTL STM32H743")
        })
        .take(4)
    {
        ui.monospace(format!("{:.2} с · {:?} · {}", l.t, l.src, l.text));
    }
}

/// Модель Embassy для `rust/async`: исполнитель, задачи, тик embassy-time, что измеряется.
fn embassy_model(ui: &mut egui::Ui, sh: &Shared) {
    let p = sh.pal;
    let report =
        sh.st.swd.as_ref().filter(|s| !s.sim).and_then(|s| s.report.as_ref()).filter(|r| r.mode() == Mode::Embassy);
    card(ui, &p, "Embassy · исполнитель rust/async", |ui| {
        para(
            ui,
            &p,
            &format!(
                "Один executor-thread на стеке MSP, без кучи и без RTOS. Задача выполняется до ближайшего .await; \
                 время — embassy-time, тик {} Гц (~{:.1} мкс). Опоздание шага 10 мс — главная метрика кооперативного \
                 исполнителя: длинный участок без .await задерживает все задачи.",
                h743::EMBASSY_TICK_HZ,
                1e6 / h743::EMBASSY_TICK_HZ as f64
            ),
        );
        if let Some(r) = report {
            let late = r.0[5];
            ui.label(
                RichText::new(format!("Опоздание шага (макс., SWD): {} мкс", value(late)))
                    .strong()
                    .color(if late != u32::MAX && late > 1000 { p.warn } else { p.ok }),
            );
        } else {
            hint(
                ui,
                &p,
                "Измерений нет: загрузите ELF ugctl-async, сверьте Flash и включите SWD — придёт g_h7_diag с mode = 3.",
            );
        }
        let live: Vec<(String, u32, u32, u32)> = report.map(|r| r.tasks()).unwrap_or_default();
        egui::Grid::new("embassy_tasks").num_columns(5).spacing([10.0, 6.0]).striped(true).show(ui, |ui| {
            for h in ["Задача", "Будит", "Состояние", "CPU", "Код"] {
                ui.label(RichText::new(h).strong().color(p.fg2));
            }
            ui.end_row();
            for t in h743::EMBASSY_TASKS {
                ui.label(RichText::new(t.name).monospace().strong().color(p.accent)).on_hover_text(t.role);
                ui.label(RichText::new(t.wake).small().color(p.fg2));
                let m = live.iter().find(|l| l.0 == t.name);
                ui.label(m.map_or("—", |l| Mode::Embassy.state_name(l.1)));
                ui.label(m.filter(|l| l.2 <= 1000).map_or("—".into(), |l| format!("{:.1} %", l.2 as f32 / 10.)));
                if ui.small_button("Код").clicked() {
                    sh.act(Act::OpenCode(h743::EMBASSY_FILE.into(), Some(t.anchor.into())));
                }
                ui.end_row();
            }
        });
    });
    card(ui, &p, "Что на Embassy измеряется честно", |ui| {
        egui::Grid::new("embassy_notes").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
            for (k, v) in h743::EMBASSY_NOTES {
                ui.label(RichText::new(*k).strong());
                ui.label(RichText::new(*v).small());
                ui.end_row();
            }
        });
    });
}
