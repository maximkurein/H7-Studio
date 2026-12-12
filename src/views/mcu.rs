//! Экран «Контроллер STM32H743ZIT6» (в стиле Pill Studio):
//! 4 вкладки — «Структура и шины», «Карта памяти», «Тактирование», «Все выводы».

use crate::app::{Act, Shared};
use crate::canvas::Canvas;
use crate::core::h743::{self, McuBlock};
use crate::theme::{mix, Pal};
use crate::widgets::*;
use eframe::egui::{self, Align2, RichText, Stroke};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Blocks,
    Memory,
    Clocks,
    Pins,
}

pub struct St {
    tab: Tab,
    block: &'static str,
    pin_filter: String,
    baud: String,
}

impl Default for St {
    fn default() -> Self {
        St { tab: Tab::Blocks, block: "CORE", pin_filter: String::new(), baud: "115200".into() }
    }
}

pub fn show(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    h1(
        ui,
        &p,
        "Контроллер STM32H743ZIT6",
        "Cortex-M7 480 МГц · FPv5-D16 · MPU · L1 кэш 16+16 КБ · Flash 2 МБ · RAM 1 МБ · LQFP144 · 1.62–3.6 В",
    );
    ui.horizontal(|ui| {
        ui.selectable_value(&mut st.tab, Tab::Blocks, "Структура и шины");
        ui.selectable_value(&mut st.tab, Tab::Memory, "Карта памяти");
        ui.selectable_value(&mut st.tab, Tab::Clocks, "Тактирование");
        ui.selectable_value(&mut st.tab, Tab::Pins, "Все выводы");
    });
    ui.add_space(6.0);
    egui::ScrollArea::vertical().show(ui, |ui| match st.tab {
        Tab::Blocks => blocks_tab(ui, sh, st),
        Tab::Memory => memory_tab(ui, sh),
        Tab::Clocks => clocks_tab(ui, sh, st),
        Tab::Pins => pins_tab(ui, sh, st),
    });
}

fn find_block(id: &str) -> &'static McuBlock {
    h743::MCU_BLOCKS.iter().find(|b| b.id == id).unwrap_or(&h743::MCU_BLOCKS[0])
}

#[allow(clippy::too_many_arguments)]
fn draw_box(cv: &Canvas, ui: &mut egui::Ui, p: &Pal, st: &mut St, id: &'static str, x: f32, y: f32, w: f32, h: f32) {
    let b = find_block(id);
    let sel = st.block == id;
    let c = if b.used { p.accent } else { p.line2 };
    let fill = if sel {
        mix(p.accent, 28.0, p.panel)
    } else if b.used {
        mix(p.accent, 11.0, p.panel)
    } else {
        p.panel2
    };
    cv.rect(x, y, w, h, 6.0, fill, Stroke::new(if sel { 2.5 } else { 1.2 }, c));
    let tc = if b.used { p.fg } else { p.fg2 };
    cv.text(x + w / 2.0, y + h / 2.0, Align2::CENTER_CENTER, b.title, 11.5, tc);
    if cv.hit(ui, id, x, y, w, h).on_hover_text(b.text).clicked() {
        st.block = id;
    }
}

fn blocks_tab(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    let (cv, _) = Canvas::new(ui, [0.0, 0.0, 1000.0, 470.0], 500.0);

    // Главная матрица AXI / AHB (D1/D2/D3)
    cv.rect(245.0, 20.0, 28.0, 425.0, 5.0, mix(p.clk, 26.0, p.panel), Stroke::new(1.2, p.clk));
    cv.text(259.0, 452.0, Align2::CENTER_TOP, "AXI / AHB 240 МГц", 10.5, p.clk);

    // Слева: Cortex-M7 + памяти D1/D2 + ETH
    draw_box(&cv, ui, &p, st, "CORE", 16.0, 20.0, 200.0, 74.0);
    cv.text(116.0, 80.0, Align2::CENTER_CENTER, "FPU · MPU · I/D-Cache · DWT", 9.5, p.muted);
    cv.line(&[(216.0, 57.0), (245.0, 57.0)], p.clk, 3.0);

    let left_ids = ["FLASH", "TCM", "AXI_SRAM", "D2_SRAM", "ETH"];
    for (i, id) in left_ids.iter().enumerate() {
        let y = 110.0 + i as f32 * 68.0;
        draw_box(&cv, ui, &p, st, id, 28.0, y, 188.0, 52.0);
        cv.line(&[(216.0, y + 26.0), (245.0, y + 26.0)], p.clk, 2.0);
    }

    // Шина APB2 (120 МГц) — сверху
    let y_apb2 = 132.0;
    cv.line(&[(273.0, y_apb2), (982.0, y_apb2)], p.sig, 5.0);
    cv.text(286.0, y_apb2 - 8.0, Align2::LEFT_BOTTOM, "мост D2 → APB2 · 120 МГц", 11.0, p.sig);
    let apb2 = ["SPI1", "USART1", "USART6", "SPI_G1", "DMA"];
    let dx2 = 690.0 / apb2.len() as f32;
    for (i, id) in apb2.iter().enumerate() {
        let x = 290.0 + i as f32 * dx2;
        draw_box(&cv, ui, &p, st, id, x, 34.0, dx2 - 10.0, 54.0);
        cv.line(&[(x + (dx2 - 10.0) / 2.0, 88.0), (x + (dx2 - 10.0) / 2.0, y_apb2)], p.sig, 2.0);
    }

    // Шина APB1 (120 МГц) — середина
    let y_apb1 = 278.0;
    cv.line(&[(273.0, y_apb1), (982.0, y_apb1)], p.refc, 5.0);
    cv.text(286.0, y_apb1 - 8.0, Align2::LEFT_BOTTOM, "мост D2 → APB1 · 120 МГц (TIM6 = 240 МГц)", 11.0, p.refc);
    let apb1 = ["SPI2", "USART2", "USART3", "TIM6", "FDCAN"];
    let dx1 = 690.0 / apb1.len() as f32;
    for (i, id) in apb1.iter().enumerate() {
        let x = 290.0 + i as f32 * dx1;
        draw_box(&cv, ui, &p, st, id, x, 178.0, dx1 - 10.0, 54.0);
        cv.line(&[(x + (dx1 - 10.0) / 2.0, 232.0), (x + (dx1 - 10.0) / 2.0, y_apb1)], p.refc, 2.0);
    }

    // Домен D3 (AHB4 / APB4 · 120 МГц) — снизу
    let y_d3 = 350.0;
    cv.line(&[(273.0, y_d3), (982.0, y_d3)], p.dig, 5.0);
    cv.text(286.0, y_d3 - 8.0, Align2::LEFT_BOTTOM, "домен D3 → AHB4 / APB4 · GPIO, EXTI, IWDG1, RTC", 11.0, p.dig);
    let d3 = ["GPIO", "EXTI", "IWDG1", "RTC"];
    let dx3 = 690.0 / d3.len() as f32;
    for (i, id) in d3.iter().enumerate() {
        let x = 290.0 + i as f32 * dx3;
        draw_box(&cv, ui, &p, st, id, x, 376.0, dx3 - 10.0, 54.0);
        cv.line(&[(x + (dx3 - 10.0) / 2.0, y_d3), (x + (dx3 - 10.0) / 2.0, 376.0)], p.dig, 2.0);
    }

    // Легенда
    ui.horizontal(|ui| {
        badge(ui, &p, "используется прошивкой", p.accent);
        badge(ui, &p, "свободно", p.muted);
        hint(ui, &p, "Нажмите на любой блок на схеме — описание и переход к коду ниже.");
    });
    ui.add_space(6.0);

    let b = find_block(st.block);
    card(ui, &p, b.title, |ui| {
        ui.horizontal(|ui| {
            let bus = match b.bus {
                "core" => "ядро Cortex-M7",
                "d1" => "домен D1 (AXI 240 МГц)",
                "d2" => "домен D2 (AHB 240 МГц)",
                "apb2" => "шина APB2 (120 МГц)",
                "apb1" => "шина APB1 (120 МГц)",
                _ => "домен D3 (AHB4 / APB4)",
            };
            badge(ui, &p, bus, p.clk);
            if b.used {
                badge(ui, &p, "используется в проекте", p.accent);
            }
        });
        para(ui, &p, b.text);
        if let Some(file) = b.code_file {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(file).monospace().color(p.fg2));
                if ui.button("Открыть в «Код»").clicked() {
                    sh.act(Act::OpenCode(file.into(), Some(b.code_anchor.into())));
                }
                if ui.button("Открыть в редакторе").clicked() {
                    sh.act(Act::OpenEditor(file.into(), Some(b.code_anchor.into())));
                }
            });
        }
    });
}

fn memory_tab(ui: &mut egui::Ui, sh: &Shared) {
    let p = sh.pal;
    card(ui, &p, "Адресное пространство STM32H743ZIT6", |ui| {
        egui::Grid::new("mcu_mem").num_columns(5).spacing([14.0, 6.0]).striped(true).show(ui, |ui| {
            for h in ["Регион", "Адрес", "Размер", "MPU / кэш", "Использование в прошивке БУ/БЗ"]
            {
                ui.label(RichText::new(h).strong().color(p.fg2));
            }
            ui.end_row();
            for r in h743::MEM_REGIONS {
                ui.label(RichText::new(r.name).strong().color(p.tone(r.tone)));
                ui.label(RichText::new(format!("0x{:08X}", r.start)).monospace());
                ui.label(RichText::new(format!("{} КБ", r.size_kb)).monospace());
                ui.label(RichText::new(r.mpu).small().color(p.fg2));
                ui.add(egui::Label::new(RichText::new(r.usage).small().color(p.fg2)).wrap());
                ui.end_row();
            }
        });
    });
}

fn clocks_tab(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    card(
        ui,
        &p,
        "Дерево тактирования STM32H743 (целевая конфигурация 480 МГц)",
        |ui| {
            egui::Grid::new("clk_grid").num_columns(3).spacing([16.0, 5.0]).striped(true).show(ui, |ui| {
                for h in ["Шина / источник", "Частота", "Назначение"] {
                    ui.label(RichText::new(h).strong().color(p.fg2));
                }
                ui.end_row();
                for (k, f, n) in [
                    ("HSE (ST-LINK MCO / кварц)", "8 МГц", "Вход PLL1 (BYPASS на NUCLEO-H743ZI2)"),
                    ("SYSCLK (D1 CPU)", "480 МГц", "Ядро Cortex-M7, ITCM, DTCM, DWT->CYCCNT (480 тактов = 1 мкс)"),
                    ("HCLK (AXI / AHB1..4)", "240 МГц", "AXI SRAM, Flash, D2 SRAM, ETH MAC, GPIO"),
                    ("PCLK1 / PCLK2 / PCLK3 / PCLK4", "120 МГц", "USART1/2/3/6, SPI1/2, SYSCFG, EXTI"),
                    ("TIM6 (APB1 ×2)", "240 МГц", "Делитель 24000 → 1 кГц для HAL_IncTick()"),
                    ("LSI", "32 кГц", "IWDG1 (Prescaler 64, Reload 1000 ≈ 2000 мс)"),
                    ("LSE (PC14/PC15)", "32.768 кГц", "RTC и backup-регистр BKP0R (last_role)"),
                    ("ETH RMII REF_CLK", "50 МГц", "От внешнего генератора PHY LAN8742A"),
                ] {
                    ui.label(RichText::new(k).color(p.fg));
                    ui.label(RichText::new(f).monospace().strong().color(p.clk));
                    ui.label(RichText::new(n).color(p.fg2));
                    ui.end_row();
                }
            });
        },
    );
    ui.add_space(8.0);
    card(ui, &p, "Калькулятор USART BRR (PCLK = 120 МГц)", |ui| {
        ui.horizontal(|ui| {
            ui.label("Скорость (бод):");
            ui.add(egui::TextEdit::singleline(&mut st.baud).desired_width(110.0));
            for preset in ["9600", "38400", "115200", "921600"] {
                if ui.small_button(preset).clicked() {
                    st.baud = preset.into();
                }
            }
        });
        if let Ok(baud) = st.baud.trim().parse::<f64>() {
            if baud > 0.0 {
                let pclk = 120_000_000.0;
                let brr = (pclk / baud).round().max(16.0);
                let real = pclk / brr;
                let err = ((real - baud) / baud) * 100.0;
                ui.label(
                    RichText::new(format!(
                        "BRR = {} (0x{:04X}) · факт {:.1} бод · погрешность {:+.3}%",
                        brr as u32, brr as u32, real, err
                    ))
                    .monospace()
                    .color(if err.abs() < 1.0 { p.ok } else { p.warn }),
                );
            }
        }
    });
}

fn pins_tab(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    ui.horizontal(|ui| {
        ui.label("Фильтр:");
        ui.add(
            egui::TextEdit::singleline(&mut st.pin_filter).desired_width(260.0).hint_text("PG14, SPI, USART, 1-Wire…"),
        );
        if ui.button("Очистить").clicked() {
            st.pin_filter.clear();
        }
        if ui.button("Открыть board_pins.h в редакторе").clicked() {
            sh.act(Act::OpenEditor("app/board/board_pins.h".into(), None));
        }
    });
    ui.add_space(6.0);
    let q = st.pin_filter.trim().to_ascii_lowercase();
    card(ui, &p, "Выводы STM32H743ZIT6 в прошивке БУ / БЗ", |ui| {
        egui::Grid::new("all_pins").num_columns(5).spacing([12.0, 5.0]).striped(true).show(ui, |ui| {
            for h in ["Вывод", "Сигнал", "Периферия", "Буфер Э3", "Назначение"] {
                ui.label(RichText::new(h).strong().color(p.fg2));
            }
            ui.end_row();
            for pin in h743::PINS {
                let hay = format!("{} {} {} {} {}", pin.pin, pin.signal, pin.periph, pin.board_ic, pin.note)
                    .to_ascii_lowercase();
                if !q.is_empty() && !hay.contains(&q) {
                    continue;
                }
                ui.label(RichText::new(pin.pin).monospace().strong().color(p.accent));
                ui.label(RichText::new(pin.signal).color(p.fg));
                ui.label(RichText::new(pin.periph).monospace().small().color(p.clk));
                ui.label(RichText::new(pin.board_ic).small().color(p.fg2));
                ui.label(RichText::new(pin.note).small().color(p.fg2));
                ui.end_row();
            }
        });
    });
}
