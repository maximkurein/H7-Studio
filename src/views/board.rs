//! Экран «Плата NUCLEO-H743ZI2»: интерактивный чертёж платы, фильтры шин,
//! подробности выводов и таблица цепей контроллера БУ/БЗ (Э3/Э4).

use crate::app::{Act, Shared};
use crate::canvas::Canvas;
use crate::core::h743::{self, PinDef};
use crate::theme::{mix, Pal};
use crate::widgets::*;
use eframe::egui::{self, Align2, Color32, RichText, Stroke};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    Bus16,
    Spi,
    Uart,
    OneWire,
    Exti,
    Eth,
}

#[derive(Default)]
pub struct St {
    filter: Filter,
    selected: Option<usize>,
}

fn filter_matches(f: Filter, p: &PinDef) -> bool {
    match f {
        Filter::All => true,
        Filter::Bus16 => p.group == "bus16" || p.group == "role",
        Filter::Spi => p.group == "spi",
        Filter::Uart => p.group == "uart",
        Filter::OneWire => p.group == "ow",
        Filter::Exti => p.group == "exti",
        Filter::Eth => p.group == "eth",
    }
}

fn group_color(pal: &Pal, group: &str) -> Color32 {
    match group {
        "role" => pal.pwr,
        "bus16" => pal.accent,
        "spi" => pal.sig,
        "uart" => pal.clk,
        "ow" => pal.dig,
        "exti" => pal.err,
        "eth" => pal.refc,
        _ => pal.ok,
    }
}

pub fn show(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    egui::ScrollArea::vertical().show(ui, |ui| {
        h1(
            ui,
            &p,
            "Плата NUCLEO-H743ZI2 · STM32H743ZIT6",
            "Базовая плата отладки и плата контроллера БУ/БЗ (Э3). Нажмите на узел на плате или строку в таблице — подробности и переход в board_pins.h в редакторе.",
        );
        ui.horizontal_wrapped(|ui| {
            ui.label("Подсветить:");
            for (f, lbl) in [
                (Filter::All, "все цепи проекта"),
                (Filter::Bus16, "16-бит шина + PG14"),
                (Filter::Spi, "SPI (АЦП / ГС / ZX76 / ЦАП)"),
                (Filter::Uart, "USART (RS-232 / RS-485 / VCP)"),
                (Filter::OneWire, "1-Wire DS18B20"),
                (Filter::Exti, "Прерывания EXTI"),
                (Filter::Eth, "Ethernet RMII"),
            ] {
                ui.selectable_value(&mut st.filter, f, lbl);
            }
            if ui.button("Открыть board_pins.h в редакторе").clicked() {
                sh.act(Act::OpenEditor("app/board/board_pins.h".into(), Some("UGCTL_BLK_SEL".into())));
            }
        });
        ui.add_space(6.0);

        draw_nucleo(ui, sh, st);
        ui.add_space(8.0);

        ui.columns(2, |cols| {
            card(&mut cols[0], &p, "Выбранный узел / цепь", |ui| {
                if let Some(idx) = st.selected.and_then(|i| h743::PINS.get(i)) {
                    ui.horizontal(|ui| {
                        badge(ui, &p, idx.pin, group_color(&p, idx.group));
                        badge(ui, &p, idx.periph, p.clk);
                        badge(ui, &p, idx.header, p.muted);
                    });
                    ui.add_space(4.0);
                    egui::Grid::new("pin_det").num_columns(2).spacing([14.0, 4.0]).show(ui, |ui| {
                        kv(ui, &p, "Сигнал", idx.signal);
                        kv(ui, &p, "Буфер на плате Э3", idx.board_ic);
                        kv(ui, &p, "Примечание", idx.note);
                    });
                    if let Some(s) = &sh.st.vsnap {
                        if idx.pin == "PG14" {
                            ui.add_space(4.0);
                            badge(
                                ui,
                                &p,
                                &format!("Вирт. плата: PG14 raw={} · high_reads={}/16", s.raw_level, s.high_reads),
                                p.ok,
                            );
                        }
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button("Показать в «Код»").clicked() {
                            sh.act(Act::OpenCode("app/board/board_pins.h".into(), Some(idx.pin.split(' ').next().unwrap_or("PG14").into())));
                        }
                        if ui.button("Открыть в редакторе").clicked() {
                            sh.act(Act::OpenEditor("app/board/board_pins.h".into(), Some(idx.pin.split(' ').next().unwrap_or("PG14").into())));
                        }
                    });
                } else {
                    para(ui, &p, "Нажмите на любой разъём/блок на чертеже NUCLEO-H743ZI2 или на строку справа.");
                    ui.add_space(4.0);
                    egui::Grid::new("board_spec").num_columns(2).spacing([14.0, 4.0]).show(ui, |ui| {
                        kv(ui, &p, "Плата", "ST NUCLEO-H743ZI2 (MB1364)");
                        kv(ui, &p, "МК", "STM32H743ZIT6 (LQFP144, 480 МГц)");
                        kv(ui, &p, "Память", "Flash 2 МБ · RAM 1 МБ (TCM + AXI + D2 + D3)");
                        kv(ui, &p, "Отладчик", "ST-LINK/V3E (SWD + VCP USART3 PD8/PD9)");
                        kv(ui, &p, "Ethernet", "PHY LAN8742A (RMII) + RJ45 CN14");
                        kv(ui, &p, "Питание", "5 В USB ST-LINK или +5 В платы контроллера A2");
                    });
                }
            });
            card(&mut cols[1], &p, "Цепи платы контроллера БУ / БЗ (Э3)", |ui| {
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    egui::Grid::new("board_wiring").num_columns(3).spacing([10.0, 4.0]).striped(true).show(ui, |ui| {
                        for h in ["Вывод", "Сигнал", "Назначение"] {
                            ui.label(RichText::new(h).strong().color(p.fg2));
                        }
                        ui.end_row();
                        for (i, pin) in h743::PINS.iter().enumerate() {
                            if !filter_matches(st.filter, pin) {
                                continue;
                            }
                            let sel = st.selected == Some(i);
                            if ui.selectable_label(sel, RichText::new(pin.pin).monospace().color(group_color(&p, pin.group))).clicked() {
                                st.selected = Some(i);
                            }
                            ui.label(RichText::new(pin.signal).color(p.fg));
                            ui.label(RichText::new(pin.note).small().color(p.fg2));
                            ui.end_row();
                        }
                    });
                });
            });
        });
    });
}

fn draw_nucleo(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    let (cv, _) = Canvas::new(ui, [0.0, 0.0, 1000.0, 390.0], 400.0);

    // Белая/тёмная PCB NUCLEO-144 (MB1364)
    let pcb = if p.dark { Color32::from_rgb(0x16, 0x1d, 0x2a) } else { Color32::from_rgb(0xf0, 0xf3, 0xf8) };
    let pcb_border = if p.dark { Color32::from_rgb(0x3a, 0x48, 0x62) } else { Color32::from_rgb(0x9a, 0xa8, 0xbe) };
    let silk = if p.dark { Color32::from_rgb(0xdc, 0xe4, 0xf2) } else { Color32::from_rgb(0x1f, 0x29, 0x37) };

    // Основной контур платы NUCLEO-144 (горизонтально: слева ST-LINK, справа RJ45 + USB OTG)
    cv.rect(40.0, 22.0, 920.0, 346.0, 14.0, pcb, Stroke::new(1.8, pcb_border));
    // Линия отлома ST-LINK V3
    cv.line(&[(210.0, 24.0), (210.0, 366.0)], mix(pcb_border, 65.0, pcb), 1.4);
    cv.text(125.0, 40.0, Align2::CENTER_TOP, "ST-LINK / V3E", 12.5, silk);
    cv.text(125.0, 58.0, Align2::CENTER_TOP, "SWD + VCP USART3", 10.0, p.muted);

    // USB CN1 ST-LINK
    let c_vcp = if matches!(st.filter, Filter::All | Filter::Uart) { p.clk } else { p.line2 };
    cv.rect(20.0, 150.0, 62.0, 86.0, 6.0, mix(c_vcp, 20.0, pcb), Stroke::new(1.5, c_vcp));
    cv.text(51.0, 185.0, Align2::CENTER_CENTER, "CN1 USB", 10.5, silk);
    cv.text(51.0, 202.0, Align2::CENTER_CENTER, "PD8/PD9", 9.5, p.muted);
    if cv
        .hit(ui, "cn1_usb", 20.0, 150.0, 62.0, 86.0)
        .on_hover_text("ST-LINK V3 USB: прошивка SWD + лог USART3 (115200 8N1)")
        .clicked()
    {
        st.selected = h743::PINS.iter().position(|x| x.signal.contains("USART3"));
    }

    // Кнопки B1 / B2
    cv.circle(135.0, 140.0, 15.0, Color32::from_rgb(0x2d, 0x62, 0xc8), Stroke::new(1.5, silk));
    cv.text(135.0, 162.0, Align2::CENTER_TOP, "B1 USER (PC13)", 9.5, silk);
    cv.circle(135.0, 245.0, 15.0, Color32::from_rgb(0x3a, 0x3f, 0x4b), Stroke::new(1.5, silk));
    cv.text(135.0, 267.0, Align2::CENTER_TOP, "B2 RESET (NRST)", 9.5, silk);
    if cv
        .hit(ui, "b2_rst", 115.0, 225.0, 40.0, 45.0)
        .on_hover_text("Аппаратный сброс — повторно читает перемычку PG14")
        .clicked()
    {
        st.selected = h743::PINS.iter().position(|x| x.signal.contains("B1 USER"));
    }

    // Светодиоды LD1 / LD2 / LD3 (живые при виртуальной плате!)
    let leds = sh.st.vsnap.map(|s| s.leds).unwrap_or([0, 0, 0]);
    for (idx, (lbl, bx, col_on)) in
        [("LD1 PB0", 255.0, p.ok), ("LD2 PE1", 315.0, p.warn), ("LD3 PB14", 375.0, p.err)].iter().enumerate()
    {
        let on = leds[idx] != 0;
        let fill = if on { *col_on } else { mix(*col_on, 20.0, pcb) };
        cv.circle(*bx, 48.0, 8.0, fill, Stroke::new(1.2, *col_on));
        cv.text(*bx, 62.0, Align2::CENTER_TOP, *lbl, 9.0, silk);
    }

    // Центральный МК STM32H743ZIT6 LQFP144
    cv.rect(470.0, 122.0, 156.0, 146.0, 8.0, Color32::from_rgb(0x1f, 0x24, 0x30), Stroke::new(2.0, p.accent));
    cv.text(548.0, 166.0, Align2::CENTER_CENTER, "STM32H743ZIT6", 13.0, Color32::WHITE);
    cv.text(548.0, 188.0, Align2::CENTER_CENTER, "Cortex-M7 · 480 МГц", 10.5, p.clk);
    cv.text(548.0, 208.0, Align2::CENTER_CENTER, "LQFP144 · 2МБ / 1МБ", 10.0, Color32::from_rgb(0xb8, 0xc2, 0xd4));
    cv.text(548.0, 232.0, Align2::CENTER_CENTER, "БУ/БЗ контроллер", 10.0, p.ok);

    // Ethernet RJ45 CN14 + PHY LAN8742A справа
    let c_eth = if matches!(st.filter, Filter::All | Filter::Eth) { p.refc } else { p.line2 };
    cv.rect(865.0, 108.0, 110.0, 116.0, 6.0, mix(c_eth, 20.0, pcb), Stroke::new(1.6, c_eth));
    cv.text(920.0, 152.0, Align2::CENTER_CENTER, "RJ45 CN14", 11.5, silk);
    cv.text(920.0, 172.0, Align2::CENTER_CENTER, "LAN8742 RMII", 9.5, p.muted);
    cv.text(920.0, 190.0, Align2::CENTER_CENTER, ".50 / .51 / .59", 9.5, c_eth);
    if cv
        .hit(ui, "eth_rj45", 865.0, 108.0, 110.0, 116.0)
        .on_hover_text("Ethernet 100 Мбит (RMII): nanopb-TCP сервер платы")
        .clicked()
    {
        st.selected = h743::PINS.iter().position(|x| x.group == "eth");
    }

    // USB User CN13
    cv.rect(895.0, 250.0, 72.0, 64.0, 5.0, p.panel2, Stroke::new(1.0, p.line2));
    cv.text(931.0, 282.0, Align2::CENTER_CENTER, "USB OTG", 9.5, p.muted);

    // Блоки выводов сверху (CN11 / CN7 / CN8) и снизу (CN12 / CN9 / CN10)
    let top_blocks: &[(&str, &str, &str, f32, f32, usize)] = &[
        ("CN11: 1-Wire", "PC10 / PC11", "ow", 240.0, 84.0, 5),
        ("CN7/12: SPI1 АЦП", "PB3/4/5 + PC0/2/8/12", "spi", 365.0, 84.0, 7),
        ("CN11: UART_B", "PD5/6 + PG10 DE", "uart", 655.0, 84.0, 17),
    ];
    let bot_blocks: &[(&str, &str, &str, f32, f32, usize)] = &[
        ("CN12:31 BLK_SEL", "PG14 (0=БУ, 1=БЗ)", "role", 240.0, 304.0, 0),
        ("CN9/10/11: Шина 16-бит", "PF0..15 + PG0..8/15", "bus16", 415.0, 304.0, 1),
        ("CN10/12: SPI2 + EXTI", "PB10/15/12 · PD12 СТОП", "exti", 640.0, 304.0, 21),
    ];

    for &(title, sub, grp, x, y, pin_idx) in top_blocks.iter().chain(bot_blocks.iter()) {
        let active = st.filter == Filter::All
            || (st.filter == Filter::Bus16 && (grp == "bus16" || grp == "role"))
            || (st.filter == Filter::Spi && grp == "spi")
            || (st.filter == Filter::Uart && grp == "uart")
            || (st.filter == Filter::OneWire && grp == "ow")
            || (st.filter == Filter::Exti && grp == "exti");
        let c = if active { group_color(&p, grp) } else { p.line2 };
        let sel = st.selected == Some(pin_idx);
        let fill = if sel {
            mix(c, 30.0, pcb)
        } else if active {
            mix(c, 14.0, pcb)
        } else {
            p.panel2
        };
        let w = if grp == "bus16" { 205.0 } else { 155.0 };
        cv.rect(x, y, w, 46.0, 6.0, fill, Stroke::new(if sel { 2.4 } else { 1.3 }, c));
        cv.text(x + w / 2.0, y + 15.0, Align2::CENTER_CENTER, title, 11.0, if active { silk } else { p.muted });
        cv.text(x + w / 2.0, y + 32.0, Align2::CENTER_CENTER, sub, 9.5, if active { c } else { p.muted });
        if cv
            .hit(ui, title, x, y, w, 46.0)
            .on_hover_text(format!("{title} ({sub}) — нажмите для подробностей"))
            .clicked()
        {
            st.selected = Some(pin_idx);
        }
    }
}
