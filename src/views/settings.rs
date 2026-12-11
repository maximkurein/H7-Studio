//! Настройки: адреса ролей, порт виртуальной платы, таймауты, OpenOCD.

use crate::app::{Act, Shared};
use crate::core::config::Config;
use crate::core::openocd::OcdConfig;
use crate::widgets::*;
use eframe::egui::{self, RichText};

#[derive(Default)]
pub struct St {
    draft: Option<Config>,
    args: String,
}

pub fn show(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    h1(ui, &p, "Настройки", "Хранятся в config.json студии. Адреса по умолчанию — как в прошивке (board_role.c).");
    if st.draft.is_none() {
        st.args = sh.cfg.ocd.args.join(" ");
        st.draft = Some(sh.cfg.clone());
    }
    let d = st.draft.as_mut().unwrap();
    card(ui, &p, "Плата", |ui| {
        egui::Grid::new("s1").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
            ui.label("БУ (PG14 = 0)");
            ui.text_edit_singleline(&mut d.addr_bu);
            ui.end_row();
            ui.label("БЗ (PG14 = 1)");
            ui.text_edit_singleline(&mut d.addr_bz);
            ui.end_row();
            ui.label("UNDEFINED (сервисный)");
            ui.text_edit_singleline(&mut d.addr_undef);
            ui.end_row();
            ui.label("Таймаут ответа, мс");
            ui.add(egui::DragValue::new(&mut d.timeout_ms).range(100..=10_000));
            ui.end_row();
            ui.label("Опрос GetBlockStatus, мс (0 — выкл)");
            ui.add(egui::DragValue::new(&mut d.poll_ms).range(0..=60_000));
            ui.end_row();
            ui.label("Порт виртуальной платы");
            ui.add(egui::DragValue::new(&mut d.vboard_port).range(1024..=65535));
            ui.end_row();
        });
    });
    ui.add_space(8.0);
    card(ui, &p, "Работа с настоящей платой", |ui| {
        egui::Grid::new("s4").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
            ui.label("Автопереподключение");
            ui.checkbox(&mut d.auto_reconnect, "после сброса, перепрошивки или обрыва кабеля");
            ui.end_row();
            ui.label("Предохранитель записи");
            ui.checkbox(&mut d.write_guard, "WRITE на настоящую плату только после явного «разрешить»");
            ui.end_row();
            ui.label("Опрос наблюдения, мс");
            ui.add(egui::DragValue::new(&mut d.watch_ms).range(100..=60_000));
            ui.end_row();
            ui.label("Запись сеанса");
            ui.checkbox(&mut d.record_session, "лог USART3, обмен и журнал записей в файлы");
            ui.end_row();
            ui.label("Сверка с виртуальной платой");
            ui.checkbox(
                &mut d.compare_virtual,
                "каждый запрос к плате — и в код прошивки студии, расхождения в «Журнале»",
            );
            ui.end_row();
            ui.label("Порты моста для UGCTL (БУ / БЗ)");
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut d.bridge_port_bu).range(1..=65535));
                ui.add(egui::DragValue::new(&mut d.bridge_port_bz).range(1..=65535));
            });
            ui.end_row();
            ui.label("UGCTL Server Node (порт управления)");
            ui.add(
                egui::TextEdit::singleline(&mut d.node_addr)
                    .desired_width(220.0)
                    .hint_text("127.0.0.1:50050 — спрашивается только при конфликте"),
            );
            ui.end_row();
            ui.label("control_token узла");
            ui.add(egui::TextEdit::singleline(&mut d.node_token).desired_width(220.0).password(true));
            ui.end_row();
        });
        ui.horizontal(|ui| {
            hint(ui, &p, &format!("Папка сеансов: {}", crate::core::session::root().display()));
            if ui.small_button("открыть").clicked() {
                sh.act(Act::Reveal(crate::core::session::root()));
            }
        });
    });
    ui.add_space(8.0);
    card(ui, &p, "OpenOCD", |ui| {
        egui::Grid::new("s2").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
            ui.label("Программа");
            ui.text_edit_singleline(&mut d.ocd.exe);
            ui.end_row();
            ui.label("Аргументы");
            ui.add(egui::TextEdit::singleline(&mut st.args).desired_width(520.0));
            ui.end_row();
            ui.label("Подключение под сбросом");
            ui.checkbox(&mut d.ocd.under_reset, "NRST");
            ui.end_row();
            ui.label("GDB-порт (0 — закрыт)");
            ui.add(egui::DragValue::new(&mut d.ocd.gdb_port).range(0..=65535));
            ui.end_row();
        });
        if ui.button("Аргументы по умолчанию (ST-Link, stm32h7x)").clicked() {
            st.args = OcdConfig::default().args.join(" ");
        }
    });
    ui.add_space(8.0);
    card(ui, &p, "Код прошивки и редактор Zed", |ui| {
        egui::Grid::new("s3").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
            ui.label("Папка прошивки (пусто = авто)");
            ui.add(
                egui::TextEdit::singleline(&mut d.fw_dir)
                    .desired_width(520.0)
                    .hint_text(r"C:\Project\ProjectSTM32\STM32H743"),
            );
            ui.end_row();
            ui.label("Редактор Zed (пусто = автопоиск)");
            ui.add(egui::TextEdit::singleline(&mut d.zed_exe).desired_width(520.0).hint_text("zed / путь к zed.exe"));
            ui.end_row();
        });
        if let Some(found) = crate::core::editor::resolve_fw_dir(d) {
            hint(ui, &p, &format!("Найдена прошивка: {}", found.display()));
        } else {
            hint(ui, &p, "Папка прошивки не найдена автоматически — укажите путь к STM32H743.");
        }
    });
    ui.add_space(8.0);
    let mut reset = false;
    ui.horizontal(|ui| {
        if primary(ui, &p, "Сохранить").clicked() {
            let mut c = d.clone();
            c.ocd.args = st.args.split_whitespace().map(str::to_string).collect();
            sh.act(Act::SaveCfg(Box::new(c)));
        }
        if ui.button("Отменить").clicked() {
            reset = true;
        }
        ui.label(RichText::new("Адреса применяются при следующем подключении.").small().color(p.muted));
    });
    if reset {
        st.draft = None;
    }
}
