//! Экран «Плата NUCLEO» выбранной платы: интерактивный чертёж NUCLEO-144, фильтры цепей,
//! подробности выводов. У NUCLEO-H743ZI2 — цепи контроллера БУ/БЗ (Э3/Э4),
//! у учебной NUCLEO-F767ZI — то, что разведено на самой плате (LD1..3, B1, VCP, ETH, USB).

use crate::app::{Act, Shared};
use crate::canvas::Canvas;
use crate::core::boards::{BoardId, Profile};
use crate::core::h743::PinDef;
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
    Led,
    Usb,
}

#[derive(Default)]
pub struct St {
    filter: Filter,
    selected: Option<usize>,
    board: BoardId,
}

fn filter_matches(f: Filter, p: &PinDef) -> bool {
    group_matches(f, p.group)
}

fn group_matches(f: Filter, g: &str) -> bool {
    match f {
        Filter::All => true,
        Filter::Bus16 => g == "bus16" || g == "role",
        Filter::Spi => g == "spi",
        Filter::Uart => g == "uart" || g == "swd",
        Filter::OneWire => g == "ow",
        Filter::Exti => g == "exti",
        Filter::Eth => g == "eth",
        Filter::Led => g == "led" || g == "button",
        Filter::Usb => g == "usb",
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
        "button" => pal.warn,
        "swd" => pal.sig,
        "clk" => pal.clk,
        "usb" => pal.dig,
        _ => pal.ok,
    }
}

pub fn show(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    let pr = sh.cfg.profile();
    if st.board != pr.id {
        *st = St { board: pr.id, ..St::default() };
    }
    egui::ScrollArea::vertical().show(ui, |ui| {
        if pr.project {
            crate::kit::title(
                ui,
                &p,
                &format!("Плата {} · {}", pr.board, pr.chip),
                "Основная плата: отладка и контроллер БУ/БЗ (Э3). Нажмите на узел на плате или строку в таблице — подробности и переход в board_pins.h в редакторе.",
            );
        } else {
            crate::kit::title(
                ui,
                &p,
                &format!("Плата {} · {}", pr.board, pr.chip),
                "Учебная плата для проверки возможностей: светодиоды, кнопка, VCP, Ethernet и USB на самой плате. Проекта БУ/БЗ на ней нет — переключите плату в шапке, чтобы вернуться к H743.",
            );
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Подсветить:");
            let filters: &[(Filter, &str)] = if pr.project {
                &[
                    (Filter::All, "все цепи проекта"),
                    (Filter::Bus16, "16-бит шина + PG14"),
                    (Filter::Spi, "SPI (АЦП / ГС / ZX76 / ЦАП)"),
                    (Filter::Uart, "USART (RS-232 / RS-485 / VCP)"),
                    (Filter::OneWire, "1-Wire DS18B20"),
                    (Filter::Exti, "Прерывания EXTI"),
                    (Filter::Eth, "Ethernet RMII"),
                ]
            } else {
                &[
                    (Filter::All, "всё на плате"),
                    (Filter::Led, "светодиоды и кнопки"),
                    (Filter::Uart, "VCP и SWD"),
                    (Filter::Eth, "Ethernet RMII"),
                    (Filter::Usb, "USB OTG FS"),
                ]
            };
            for &(f, lbl) in filters {
                ui.selectable_value(&mut st.filter, f, lbl);
            }
            if pr.project && ui.button("Открыть board_pins.h в редакторе").clicked() {
                sh.act(Act::OpenEditor("app/board/board_pins.h".into(), Some("UGCTL_BLK_SEL".into())));
            }
        });
        ui.add_space(6.0);

        draw_nucleo(ui, sh, st);
        ui.add_space(8.0);

        ui.columns(2, |cols| {
            card(&mut cols[0], &p, "Выбранный узел / цепь", |ui| {
                if let Some(idx) = st.selected.and_then(|i| pr.pins.get(i)) {
                    ui.horizontal(|ui| {
                        badge(ui, &p, idx.pin, group_color(&p, idx.group));
                        badge(ui, &p, idx.periph, p.clk);
                        badge(ui, &p, idx.header, p.muted);
                    });
                    ui.add_space(4.0);
                    egui::Grid::new("pin_det").num_columns(2).spacing([14.0, 4.0]).show(ui, |ui| {
                        kv(ui, &p, "Сигнал", idx.signal);
                        kv(ui, &p, if pr.project { "Буфер на плате Э3" } else { "На плате" }, idx.board_ic);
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
                    if pr.project { ui.horizontal(|ui| {
                        if ui.button("Показать в «Правке кода»").clicked() {
                            sh.act(Act::OpenCode("app/board/board_pins.h".into(), Some(idx.pin.split(' ').next().unwrap_or("PG14").into())));
                        }
                        if ui.button("Открыть в редакторе").clicked() {
                            sh.act(Act::OpenEditor("app/board/board_pins.h".into(), Some(idx.pin.split(' ').next().unwrap_or("PG14").into())));
                        }
                    }); }
                } else {
                    para(ui, &p, &format!("Нажмите на любой разъём/блок на чертеже {} или на строку справа.", pr.board));
                    ui.add_space(4.0);
                    egui::Grid::new("board_spec").num_columns(2).spacing([14.0, 4.0]).show(ui, |ui| {
                        kv(ui, &p, "Плата", format!("ST {} ({}) · {}", pr.board, pr.board_code, pr.role));
                        kv(ui, &p, "МК", format!("{} (LQFP144, {} МГц)", pr.chip, pr.core_mhz));
                        if pr.project {
                            kv(ui, &p, "Память", "Flash 2 МБ · RAM 1 МБ (TCM + AXI + D2 + D3)");
                        } else {
                            kv(ui, &p, "Память", "Flash 2 МБ · RAM 512 КБ (ITCM 16 + DTCM 128 + SRAM1 368 + SRAM2 16)");
                        }
                        kv(ui, &p, "Отладчик", format!("{} (SWD + VCP USART3 PD8/PD9)", pr.stlink));
                        kv(ui, &p, "Ethernet", "PHY LAN8742A (RMII) + RJ45 CN14");
                        kv(ui, &p, "Питание", if pr.project { "5 В USB ST-LINK или +5 В платы контроллера A2" } else { "5 В USB ST-LINK (CN1)" });
                    });
                }
            });
            let title = if pr.project { "Цепи платы контроллера БУ / БЗ (Э3)" } else { "Выводы на плате" };
            card(&mut cols[1], &p, title, |ui| {
                egui::ScrollArea::both().id_salt(("board_wiring", pr.id)).auto_shrink([false, true]).max_height(300.0).show(ui, |ui| {
                    egui::Grid::new("board_wiring").num_columns(3).spacing([10.0, 4.0]).striped(true).show(ui, |ui| {
                        for h in ["Вывод", "Сигнал", "Назначение"] {
                            ui.label(RichText::new(h).strong().color(p.fg2));
                        }
                        ui.end_row();
                        for (i, pin) in pr.pins.iter().enumerate() {
                            if !filter_matches(st.filter, pin) {
                                continue;
                            }
                            let sel = st.selected == Some(i);
                            if ui.selectable_label(sel, RichText::new(pin.pin).monospace().color(group_color(&p, pin.group))).clicked() {
                                st.selected = Some(i);
                            }
                            ui.label(RichText::new(pin.signal).color(p.fg));
                            ui.add(egui::Label::new(RichText::new(pin.note).small().color(p.fg2)).wrap());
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
    let pr: &Profile = sh.cfg.profile();
    let find = |f: &dyn Fn(&PinDef) -> bool| pr.pins.iter().position(f);
    let (cv, _) = Canvas::new(ui, [0.0, 0.0, 1000.0, 390.0], 400.0);

    // Белая/тёмная PCB NUCLEO-144 (MB1364)
    let pcb = if p.dark { Color32::from_rgb(0x16, 0x1d, 0x2a) } else { Color32::from_rgb(0xf0, 0xf3, 0xf8) };
    let pcb_border = if p.dark { Color32::from_rgb(0x3a, 0x48, 0x62) } else { Color32::from_rgb(0x9a, 0xa8, 0xbe) };
    let silk = if p.dark { Color32::from_rgb(0xdc, 0xe4, 0xf2) } else { Color32::from_rgb(0x1f, 0x29, 0x37) };

    // Основной контур платы NUCLEO-144 (горизонтально: слева ST-LINK, справа RJ45 + USB OTG)
    cv.rect(40.0, 22.0, 920.0, 346.0, 14.0, pcb, Stroke::new(1.8, pcb_border));
    // Линия отлома ST-LINK V3
    cv.line(&[(210.0, 24.0), (210.0, 366.0)], mix(pcb_border, 65.0, pcb), 1.4);
    cv.text(125.0, 40.0, Align2::CENTER_TOP, pr.stlink, 12.5, silk);
    cv.text(125.0, 58.0, Align2::CENTER_TOP, "SWD + VCP USART3", 10.0, p.muted);

    // USB CN1 ST-LINK
    let c_vcp = if matches!(st.filter, Filter::All | Filter::Uart) { p.clk } else { p.line2 };
    cv.rect(20.0, 150.0, 62.0, 86.0, 6.0, mix(c_vcp, 20.0, pcb), Stroke::new(1.5, c_vcp));
    cv.text(51.0, 185.0, Align2::CENTER_CENTER, "CN1 USB", 10.5, silk);
    cv.text(51.0, 202.0, Align2::CENTER_CENTER, "PD8/PD9", 9.5, p.muted);
    if cv
        .hit(ui, "cn1_usb", 20.0, 150.0, 62.0, 86.0)
        .on_hover_text(format!("{} USB: прошивка SWD + лог USART3 (115200 8N1)", pr.stlink))
        .clicked()
    {
        st.selected = find(&|x| x.signal.contains("USART3"));
    }

    // Кнопки B1 / B2
    cv.circle(135.0, 140.0, 15.0, Color32::from_rgb(0x2d, 0x62, 0xc8), Stroke::new(1.5, silk));
    cv.text(135.0, 162.0, Align2::CENTER_TOP, "B1 USER (PC13)", 9.5, silk);
    cv.circle(135.0, 245.0, 15.0, Color32::from_rgb(0x3a, 0x3f, 0x4b), Stroke::new(1.5, silk));
    cv.text(135.0, 267.0, Align2::CENTER_TOP, "B2 RESET (NRST)", 9.5, silk);
    if cv
        .hit(ui, "b2_rst", 115.0, 225.0, 40.0, 45.0)
        .on_hover_text(if pr.project {
            "Аппаратный сброс — повторно читает перемычку PG14"
        } else {
            "Аппаратный сброс NRST"
        })
        .clicked()
    {
        st.selected = find(&|x| x.signal.contains("B2 RESET") || x.signal.contains("B1 USER"));
    }
    if cv.hit(ui, "b1_user", 115.0, 120.0, 40.0, 45.0).on_hover_text("Кнопка пользователя B1 — PC13").clicked()
    {
        st.selected = find(&|x| x.signal.contains("B1 USER"));
    }

    // Светодиоды LD1 / LD2 / LD3 (живые при виртуальной плате!)
    // H743 — с виртуальной платы; любая плата — по SWD из ODR, если ST-Link подключён к ней
    let swd_led = |i: usize| {
        let (_, port, bit) = pr.leds[i];
        let s = sh.st.swd.as_ref().filter(|s| !s.sim && s.chip == Some(pr.id))?;
        s.regs.iter().find(|r| r.1 == pr.odr(port)).and_then(|r| r.2).map(|v| ((v >> bit) & 1) as u8)
    };
    let virt = sh.st.vsnap.filter(|_| pr.project).map(|s| s.leds).unwrap_or([0, 0, 0]);
    let leds: [u8; 3] = std::array::from_fn(|i| swd_led(i).unwrap_or(virt[i]));
    let ld2 = if pr.project { p.warn } else { p.accent };
    for (idx, (lbl, bx, col_on)) in
        [(pr.leds[0].0, 255.0, p.ok), (pr.leds[1].0, 315.0, ld2), (pr.leds[2].0, 375.0, p.err)].iter().enumerate()
    {
        let on = leds[idx] != 0;
        let fill = if on { *col_on } else { mix(*col_on, 20.0, pcb) };
        cv.circle(*bx, 48.0, 8.0, fill, Stroke::new(1.2, *col_on));
        cv.text(*bx, 62.0, Align2::CENTER_TOP, *lbl, 9.0, silk);
    }

    // Центральный МК STM32H743ZIT6 LQFP144
    cv.rect(470.0, 122.0, 156.0, 146.0, 8.0, Color32::from_rgb(0x1f, 0x24, 0x30), Stroke::new(2.0, p.accent));
    cv.text(548.0, 166.0, Align2::CENTER_CENTER, pr.chip, 13.0, Color32::WHITE);
    cv.text(548.0, 188.0, Align2::CENTER_CENTER, format!("Cortex-M7 · {} МГц", pr.core_mhz), 10.5, p.clk);
    let ram = if pr.project { "LQFP144 · 2МБ / 1МБ" } else { "LQFP144 · 2МБ / 512КБ" };
    cv.text(548.0, 208.0, Align2::CENTER_CENTER, ram, 10.0, Color32::from_rgb(0xb8, 0xc2, 0xd4));
    let role =
        if pr.project { ("БУ/БЗ контроллер", p.ok) } else { ("учебная плата", p.warn) };
    cv.text(548.0, 232.0, Align2::CENTER_CENTER, role.0, 10.0, role.1);

    // Ethernet RJ45 CN14 + PHY LAN8742A справа
    let c_eth = if matches!(st.filter, Filter::All | Filter::Eth) { p.refc } else { p.line2 };
    cv.rect(865.0, 108.0, 110.0, 116.0, 6.0, mix(c_eth, 20.0, pcb), Stroke::new(1.6, c_eth));
    cv.text(920.0, 152.0, Align2::CENTER_CENTER, "RJ45 CN14", 11.5, silk);
    cv.text(920.0, 172.0, Align2::CENTER_CENTER, "LAN8742 RMII", 9.5, p.muted);
    if pr.project {
        cv.text(920.0, 190.0, Align2::CENTER_CENTER, ".50 / .51 / .59", 9.5, c_eth);
    }
    if cv
        .hit(ui, "eth_rj45", 865.0, 108.0, 110.0, 116.0)
        .on_hover_text(if pr.project {
            "Ethernet 100 Мбит (RMII): nanopb-TCP сервер платы"
        } else {
            "Ethernet 100 Мбит (RMII), PHY LAN8742A"
        })
        .clicked()
    {
        st.selected = find(&|x| x.group == "eth");
    }

    // USB User CN13
    let c_usb = if !pr.project && matches!(st.filter, Filter::All | Filter::Usb) { p.dig } else { p.line2 };
    cv.rect(895.0, 250.0, 72.0, 64.0, 5.0, p.panel2, Stroke::new(1.0, c_usb));
    cv.text(931.0, 282.0, Align2::CENTER_CENTER, "USB OTG", 9.5, p.muted);
    if cv.hit(ui, "usb_otg", 895.0, 250.0, 72.0, 64.0).on_hover_text("USB OTG FS, разъём CN13").clicked() {
        st.selected = find(&|x| x.group == "usb");
    }

    // Блоки выводов сверху (CN11 / CN7 / CN8) и снизу (CN12 / CN9 / CN10)
    type Blk = (&'static str, &'static str, &'static str, f32, f32, usize);
    let (top_blocks, bot_blocks): (&[Blk], &[Blk]) = if pr.project {
        (
            &[
                ("CN11: 1-Wire", "PC10 / PC11", "ow", 240.0, 84.0, 5),
                ("CN7/12: SPI1 АЦП", "PB3/4/5 + PC0/2/8/12", "spi", 410.0, 84.0, 7),
                ("CN11: UART_B", "PD5/6 + PG10 DE", "uart", 655.0, 84.0, 17),
            ],
            &[
                ("CN12:31 BLK_SEL", "PG14 (0=БУ, 1=БЗ)", "role", 240.0, 304.0, 0),
                ("CN9/10/11: Шина 16-бит", "PF0..15 + PG0..8/15", "bus16", 415.0, 304.0, 1),
                ("CN10/12: SPI2 + EXTI", "PB10/15/12 · PD12 СТОП", "exti", 640.0, 304.0, 21),
            ],
        )
    } else {
        // индексы — в f767::PINS
        (
            &[
                ("SWD + SWO", "PA13 / PA14 / PB3", "swd", 430.0, 84.0, 7),
                ("Тактирование", "HSE 8 МГц (MCO) · LSE", "clk", 655.0, 84.0, 10),
            ],
            &[
                ("B1 USER", "PC13 · EXTI13", "button", 240.0, 304.0, 3),
                ("VCP USART3", "PD8 TX / PD9 RX", "uart", 415.0, 304.0, 5),
                ("USB OTG FS", "PA8..12 · PG6 / PG7", "usb", 640.0, 304.0, 21),
            ],
        )
    };

    for &(title, sub, grp, x, y, pin_idx) in top_blocks.iter().chain(bot_blocks.iter()) {
        let active = st.filter != Filter::Eth && group_matches(st.filter, grp);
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
