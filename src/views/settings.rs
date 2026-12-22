//! Настройки: адреса ролей, порт виртуальной платы, таймауты, OpenOCD.

use crate::app::{Act, Shared};
use crate::core::config::Config;
use crate::core::editor;
use crate::core::editors::EditorKind;
use crate::core::firmware::Kind;
use crate::core::openocd::OcdConfig;
use crate::widgets::*;
use eframe::egui::{self, RichText};

#[derive(Default)]
pub struct St {
    draft: Option<Config>,
    args: String,
}

impl St {
    /// Настройки изменились с другого экрана: перечитать черновик.
    pub fn forget(&mut self) {
        self.draft = None;
    }
}

fn kind_text(d: &Config, k: EditorKind) -> String {
    match k {
        EditorKind::Auto => match editor::chosen(d, Some(EditorKind::Auto)) {
            Some(e) => format!("Автоматически ({})", e.kind.label()),
            None => "Автоматически".into(),
        },
        EditorKind::Custom => k.label().into(),
        k if editor::chosen(d, Some(k)).is_none() => format!("{} — не установлен", k.label()),
        k => k.label().into(),
    }
}

/// Выбор редактора: список и, где нужно, путь или своя команда. `true` — что-то изменилось.
pub fn editor_picker(ui: &mut egui::Ui, p: &crate::theme::Pal, d: &mut Config) -> bool {
    let mut changed = false;
    ui.vertical(|ui| {
        let found = editor::chosen(d, None);
        let combo = egui::ComboBox::from_id_salt("editor-kind")
            .width(240.0)
            .selected_text(kind_text(d, d.editor_kind))
            .show_ui(ui, |ui| {
                for k in EditorKind::ALL {
                    let text = kind_text(d, k);
                    if ui.selectable_label(d.editor_kind == k, text).clicked() && d.editor_kind != k {
                        d.editor_kind = k;
                        d.use_cursor = false;
                        changed = true;
                    }
                }
            });
        let field = match d.editor_kind {
            EditorKind::Zed => Some((&mut d.zed_exe, "пусто — автопоиск, либо путь к zed / cli")),
            EditorKind::Cursor => Some((&mut d.cursor_exe, "пусто — автопоиск, либо путь к cursor")),
            EditorKind::Custom => Some((&mut d.editor_cmd, "code -g {file}:{line}")),
            _ => None,
        };
        if let Some((text, hint_text)) = field {
            changed |= ui.add(line_edit(text).desired_width(420.0).hint_text(hint_text)).changed();
        }
        // путь найденного редактора — в подсказке, на экране только то, что требует внимания
        let note = match found {
            Some(e) if e.kind == EditorKind::Custom => "Своя команда: {file} — путь, {line} — строка.".to_string(),
            Some(e) if !e.jumps_to_line() => format!("{}: откроет файл, без перехода к строке.", e.kind.label()),
            Some(e) => {
                combo.response.on_hover_text(format!("{}: {}", e.kind.label(), e.exe));
                return;
            }
            None => "Редактор не найден: выберите другой или укажите путь.".into(),
        };
        ui.label(RichText::new(note).small().color(p.muted));
    });
    changed
}

pub fn show(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    crate::kit::title(
        ui,
        &p,
        "Настройки",
        "Хранятся в config.json студии. Адреса по умолчанию — как в прошивке (board_role.c).",
    );
    if st.draft.is_none() {
        st.args = sh.cfg.ocd.args.join(" ");
        st.draft = Some(sh.cfg.clone());
    }
    let d = st.draft.as_mut().unwrap();
    card(ui, &p, "Какая плата", |ui| {
        ui.horizontal_wrapped(|ui| {
            for b in crate::core::boards::BoardId::ALL {
                let pr = b.profile();
                let text = RichText::new(format!("{} · {}", pr.board, pr.role));
                if ui.selectable_label(sh.cfg.board == b, text).on_hover_text(pr.chip).clicked() && sh.cfg.board != b {
                    sh.act(Act::Board(b));
                }
            }
        });
        hint(
            ui,
            &p,
            "Переключается сразу (как в шапке). У каждой платы своя папка прошивки, вид (C / Rust), ELF и цель OpenOCD; несохранённые правки на этом экране сбросятся.",
        );
    });
    ui.add_space(8.0);
    card(ui, &p, "Связь с платой (адреса БУ / БЗ)", |ui| {
        egui::Grid::new("s1").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
            ui.label("БУ (PG14 = 0)");
            ui.add(line_edit(&mut d.addr_bu));
            ui.end_row();
            ui.label("БЗ (PG14 = 1)");
            ui.add(line_edit(&mut d.addr_bz));
            ui.end_row();
            ui.label("UNDEFINED (сервисный)");
            ui.add(line_edit(&mut d.addr_undef));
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
                line_edit(&mut d.node_addr)
                    .desired_width(220.0)
                    .hint_text("127.0.0.1:50050 — спрашивается только при конфликте"),
            );
            ui.end_row();
            ui.label("control_token узла");
            ui.add(line_edit(&mut d.node_token).desired_width(220.0).password(true));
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
            ui.add(line_edit(&mut d.ocd.exe));
            ui.end_row();
            ui.label("Аргументы");
            ui.add(line_edit(&mut st.args).desired_width(520.0));
            ui.end_row();
            ui.label("Подключение под сбросом");
            ui.checkbox(&mut d.ocd.under_reset, "NRST");
            ui.end_row();
            ui.label("GDB-порт (0 — закрыт)");
            ui.add(egui::DragValue::new(&mut d.ocd.gdb_port).range(0..=65535));
            ui.end_row();
        });
        let target = d.profile().ocd_target;
        let short = target.trim_start_matches("target/").trim_end_matches(".cfg");
        if ui.button(format!("Аргументы по умолчанию (ST-Link, {short})")).clicked() {
            st.args = OcdConfig::default().with_target(target).args.join(" ");
        }
    });
    ui.add_space(8.0);
    card(ui, &p, "Код прошивки и редактор", |ui| {
        egui::Grid::new("s3").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
            ui.label("Папка прошивки");
            ui.add(line_edit(&mut d.fw_dir).desired_width(520.0).hint_text("Авто — самая свежая версия"));
            ui.end_row();
            ui.label("Вид прошивки");
            ui.horizontal(|ui| {
                let built = Kind::parse(env!("H7_FW_KIND")).unwrap_or_default();
                if ui.selectable_label(d.fw_kind.trim().is_empty(), format!("Авто ({})", built.label())).clicked() {
                    d.fw_kind.clear();
                }
                for k in Kind::ALL {
                    if ui.selectable_label(d.fw_kind == k.id(), k.label()).clicked() {
                        d.fw_kind = k.id().into();
                    }
                }
            });
            ui.end_row();
            ui.label("ELF для SWD");
            let hint = d.kind().default_elf().unwrap_or_else(|| "путь к .elf из make / CubeIDE".into());
            ui.add(line_edit(&mut d.elf_path).desired_width(520.0).hint_text(hint));
            ui.end_row();
            ui.label("Открывать в");
            editor_picker(ui, &p, d);
            ui.end_row();
        });
        let auto = d.fw_dir.trim().is_empty();
        egui::ComboBox::from_id_salt("firmware-source")
            .selected_text(if auto {
                "Авто — самая свежая версия"
            } else {
                "Выбрать найденную папку"
            })
            .show_ui(ui, |ui| {
                if ui.selectable_label(auto, "Авто — самая свежая версия").clicked() {
                    d.fw_dir.clear();
                }
                for source in crate::core::editor::firmware_sources_for(d.board) {
                    let path = source.path.to_string_lossy();
                    if ui.selectable_label(d.fw_dir == path, firmware_label(&source)).clicked() {
                        d.fw_dir = path.into_owned();
                    }
                }
            });
        if let Some(found) = crate::core::editor::resolve_fw_dir(d).and_then(crate::core::firmware::Source::open) {
            hint(
                ui,
                &p,
                &format!("Выбрана прошивка {}. Применится при запуске или пересборке платы.", firmware_label(&found)),
            );
            let kind = d.kind();
            if !found.has(kind) {
                ui.label(
                    RichText::new(format!(
                        "В этой папке нет вида «{}»: нужен {}.",
                        kind.label(),
                        if kind.is_rust() {
                            format!("{}/Cargo.toml", kind.crate_dir().unwrap_or_default())
                        } else {
                            "app/app_main.c или Core/Src/main.c".into()
                        }
                    ))
                    .small()
                    .color(p.warn),
                );
            } else if kind.is_rust() {
                hint(
                    ui,
                    &p,
                    "Rust-прошивка: ELF, SWD, g_h7_diag, лог и команды v/r/s работают; обмена nanopb-TCP и моста UGCTL в ней пока нет. Виртуальная плата собирается из rust/ugctl-core через cargo.",
                );
            }
        } else if auto {
            if d.board == crate::core::boards::BoardId::H743 {
                hint(ui, &p, "Исходники не найдены. Если в студию встроена прошивка, загрузится она.");
            } else {
                hint(
                    ui,
                    &p,
                    &format!(
                        "Папка прошивки {} не найдена. Студия ищет {} в ~/Project и ~/Project/ProjectSTM; или укажите путь вручную (проект CubeIDE с Core/Src/main.c подойдёт).",
                        d.profile().board,
                        d.profile().fw_dirs.join(", ")
                    ),
                );
            }
        } else {
            ui.label(
                RichText::new("В указанной папке нет app/app_main.c, Core/Src/main.c и rust/<вариант>/Cargo.toml.")
                    .small()
                    .color(p.warn),
            );
        }
    });
    ui.add_space(8.0);
    card(ui, &p, "Дополнительные экраны", |ui| {
        ui.checkbox(&mut d.trust_enabled, "«Подлинность ПО» — подписанные пакеты прошивки и сверка Flash")
            .on_hover_text("Выключите, если подписанные пакеты сейчас не нужны: экран пропадёт из меню. Включить можно в любой момент.");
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

fn firmware_label(source: &crate::core::firmware::Source) -> String {
    let kinds: Vec<String> = source
        .kinds
        .iter()
        .map(|k| match source.version_of(*k) {
            Some(v) if *k == Kind::C => v,
            Some(v) => format!("Rust {v}"),
            None => k.label().into(),
        })
        .collect();
    format!("{} · {}", kinds.join(" + "), source.path.display())
}
