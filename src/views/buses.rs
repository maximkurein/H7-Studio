//! Шины и выводы: что код прошивки выставил на 16-битную шину, стробы, SPI и UART_B.
//! Виртуальная плата — снимок модели HAL; настоящая — регистры GPIO по SWD.

use crate::app::Shared;
use crate::core::catalog::{self, reg};
use crate::core::frame;
use crate::fmt::bin_groups;
use crate::widgets::*;
use eframe::egui::{self, RichText};

pub fn show(ui: &mut egui::Ui, sh: &Shared) {
    let p = sh.pal;
    crate::kit::title(
        ui,
        &p,
        "Шины и выводы",
        "Банки 1564ИР23 по стробам PG0..PG8, SPI, UART_B. Изменилось после WRITE — значит прошивка дошла до вывода.",
    );
    ui.columns(2, |c| {
        card(
            &mut c[0],
            &p,
            "16-битная шина PF0..15 → защёлки (виртуальная плата)",
            |ui| {
                let Some(s) = &sh.st.vsnap else {
                    ui.label(RichText::new("виртуальная плата не запущена").color(p.muted));
                    return;
                };
                ui.label(format!(
                    "направление: {} · на шине сейчас 0x{:04x}",
                    if s.bus_dir_write != 0 { "запись (PG15=1)" } else { "чтение" },
                    s.bus_data_out
                ));
                egui::Grid::new("banks").striped(true).num_columns(4).spacing([12.0, 4.0]).show(ui, |ui| {
                    for h in ["строб", "защёлкнуто", "стробов", "что это"] {
                        ui.label(RichText::new(h).strong().color(p.fg2));
                    }
                    ui.end_row();
                    for (pin, name, what) in catalog::BANKS {
                        let v = s.latched[*pin as usize];
                        ui.label(RichText::new(*name).monospace());
                        ui.label(
                            RichText::new(format!("0x{v:04x}  {}", bin_groups(v as u32, 16)))
                                .monospace()
                                .color(if v != 0 { p.accent } else { p.fg2 }),
                        );
                        ui.label(s.strobes[*pin as usize].to_string());
                        ui.add(egui::Label::new(RichText::new(*what).small().color(p.muted)).wrap());
                        ui.end_row();
                    }
                });
            },
        );
        card(&mut c[1], &p, "SPI, UART_B, ЦАП (виртуальная плата)", |ui| {
            let Some(s) = &sh.st.vsnap else {
                ui.label(RichText::new("виртуальная плата не запущена").color(p.muted));
                return;
            };
            egui::Grid::new("spi").num_columns(2).spacing([14.0, 4.0]).show(ui, |ui| {
                kv(
                    ui,
                    &p,
                    "последний SPI",
                    format!(
                        "{} · {}",
                        catalog::SPI_BUSES.get(s.last_spi_bus as usize).unwrap_or(&"?"),
                        frame::hex(s.spi_tx())
                    ),
                );
                for (i, b) in catalog::SPI_BUSES.iter().enumerate() {
                    kv(ui, &p, &format!("импульсов LE, шина {i}"), format!("{} — {b}", s.spi_le[i]));
                }
                let tx = s.uart_tx();
                let shown = if tx.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
                    String::from_utf8_lossy(tx).into_owned()
                } else {
                    frame::hex(tx)
                };
                kv(
                    ui,
                    &p,
                    "UART_B последнее",
                    format!(
                        "{} · {}",
                        if s.last_uart_rs485_de != 0 {
                            "RS-485, DE поднят (БЗ)"
                        } else {
                            "RS-232 RUDAT (БУ)"
                        },
                        shown
                    ),
                );
                kv(ui, &p, "RUDAT ослабление", format!("{:.2} дБ", s.rudat_att_db));
                kv(ui, &p, "ЦАП RST_R (PD4)", if s.dac_rst_active != 0 { "активен" } else { "снят" });
                kv(ui, &p, "IWDG сбросов", s.iwdg_kicks.to_string());
            });
        });
    });
    ui.add_space(8.0);
    card(ui, &p, "Настоящая плата по SWD", |ui| {
        let Some(s) = &sh.st.swd else {
            hint(ui, &p, "Подключите SWD (SWD-отладка) — здесь появятся GPIOF/GPIOG без остановки ядра.");
            return;
        };
        egui::Grid::new("swdgpio").num_columns(3).spacing([14.0, 4.0]).show(ui, |ui| {
            for (name, addr, val) in &s.regs {
                if ![reg::GPIOF_ODR, reg::GPIOF_IDR, reg::GPIOG_IDR, reg::GPIOG_ODR].contains(addr) {
                    continue;
                }
                ui.label(RichText::new(name).color(p.fg2));
                ui.label(RichText::new(format!("0x{addr:08x}")).monospace().size(11.5).color(p.muted));
                ui.label(
                    RichText::new(
                        val.map(|v| format!("0x{:04x}  {}", v & 0xFFFF, bin_groups(v & 0xFFFF, 16)))
                            .unwrap_or("—".into()),
                    )
                    .monospace(),
                );
                ui.end_row();
            }
        });
    });
}
