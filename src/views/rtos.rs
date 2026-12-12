//! Панель FreeRTOS (в стиле Pill Studio): задачи прошивки БУ/БЗ, стеки, куча heap_4,
//! живые метрики (LinkStats, IWDG, аптайм) и интерактивная схема потоков данных с переходом в редактор.

use crate::app::{Act, Shared};
use crate::canvas::Canvas;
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
        h1(
            ui,
            &p,
            "FreeRTOS (CMSIS-RTOS v2)",
            "heap_4 · 128 КБ · тик 1 кГц · HAL Timebase = TIM6 · кооперативный сторож IWDG1 (~2000 мс)",
        );

        ui.horizontal_wrapped(|ui| {
            if ui.button("Открыть main_template_freertos.c в редакторе").clicked() {
                sh.act(Act::OpenEditor("tools/main_template_freertos.c".into(), Some("osThreadNew".into())));
            }
            if ui.button("Открыть watchdog.c в редакторе").clicked() {
                sh.act(Act::OpenEditor("app/diag/watchdog.c".into(), Some("ugctl_wdt_service".into())));
            }
            if sh.st.vboard.is_some() && ui.button("Подать СТОП (INT0 PD12)").clicked() {
                sh.job(Job::VStopSignal);
            }
        });
        ui.add_space(6.0);

        // Живые метрики (от подключённой платы / виртуальной платы)
        ui.columns(4, |c| {
            let tick_str = sh.st.vsnap.map(|s| fmt::uptime((s.tick_ms / 1000) as u64)).unwrap_or_else(|| "—".into());
            metric_card(&mut c[0], sh, "Тик / аптайм", &tick_str, "HAL tick (1 кГц)");

            let wdt = sh.st.vsnap.map(|s| format!("{} сбросов", s.iwdg_kicks)).unwrap_or_else(|| "—".into());
            metric_card(&mut c[1], sh, "Сторож IWDG1", &wdt, "таймаут ~2000 мс (LSI 32 кГц)");

            let (ok_c, err_c) = sh
                .st
                .status
                .as_ref()
                .and_then(|s| s.link_stats.as_ref())
                .map(|l| (l.frames_ok.to_string(), format!("CRC {} · кадр {}", l.crc_errors, l.frame_errors)))
                .unwrap_or_else(|| ("—".into(), "нет подключения".into()));
            metric_card(&mut c[2], sh, "Кадры UgctlNet", &ok_c, &err_c);

            let role_s = sh.st.param("board_role").unwrap_or("—").to_string();
            let j_s = sh.st.param("board_jumper_state").unwrap_or("—").to_string();
            metric_card(&mut c[3], sh, "Роль / PG14", &role_s, &format!("перемычка: {j_s}"));
        });

        ui.add_space(8.0);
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
                        ui.label(RichText::new(format!("{} Б", t.stack_bytes)).monospace().small());
                        ui.label(RichText::new(t.wdt_bit).monospace().small().color(p.clk));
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
