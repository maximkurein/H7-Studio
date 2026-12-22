//! Справочник протокола nanopb / Protobuf (`device_control.proto` + `device_control.options`).
//! Показывает структуру сервиса, сообщений, перечислений, wire-теги, статические лимиты nanopb
//! и подсвеченный исходник `.proto` с переходом в редактор.

use crate::app::{Act, Shared};
use crate::core::editor;
use crate::core::proto_doc::{self, EnumDef, MsgDef, ProtoDoc, ServiceDef, SourceKind, OPTIONS_REL, PROTO_REL};
use crate::theme::{mix, Pal};
use crate::widgets::*;
use eframe::egui::{self, text::LayoutJob, Color32, FontId, RichText, TextFormat};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Structure,
    Options,
    Source,
    Framing,
}

#[derive(Clone, PartialEq, Eq)]
enum Sel {
    Service(String),
    Message(String),
    Enum(String),
}

pub struct St {
    tab: Tab,
    doc: Option<ProtoDoc>,
    loaded_fw: Option<PathBuf>,
    sel: Sel,
    filter: String,
    src_filter: String,
    focus_line: Option<usize>,
    scroll_to_focus: bool,
}

impl Default for St {
    fn default() -> Self {
        St {
            tab: Tab::Structure,
            doc: None,
            loaded_fw: None,
            sel: Sel::Message("CommandRequest".into()),
            filter: String::new(),
            src_filter: String::new(),
            focus_line: None,
            scroll_to_focus: false,
        }
    }
}

impl St {
    fn ensure_loaded(&mut self, fw_dir: Option<&std::path::Path>) {
        let want = fw_dir.map(|p| p.to_path_buf());
        if self.doc.is_none() || self.loaded_fw != want {
            self.doc = Some(ProtoDoc::load(fw_dir));
            self.loaded_fw = want;
        }
    }

    /// Путь к файлу схемы в той папке, из которой она прочитана (у учебной платы — папка H743).
    fn file(&self, rel: &str) -> Option<String> {
        self.loaded_fw.as_ref().map(|d| d.join(rel).to_string_lossy().into_owned())
    }

    pub fn select_message(&mut self, name: &str) {
        self.tab = Tab::Structure;
        self.sel = Sel::Message(name.to_string());
    }

    fn jump_to_source(&mut self, line: usize) {
        self.tab = Tab::Source;
        self.focus_line = Some(line);
        self.scroll_to_focus = true;
    }
}

pub fn show(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    // Схема обмена есть только у проекта БУ/БЗ (H743). У учебной платы её нет: берём папку
    // прошивки H743 из её настроек, а если её нет на этом компьютере — снимок из сборки.
    let own = editor::resolve_fw_dir(&sh.cfg);
    let project = sh.cfg.profile().project;
    let fw_dir = if project {
        own
    } else {
        let h743 = crate::core::boards::BoardId::H743;
        let manual = sh.cfg.other_boards.get(&h743).map(|b| b.fw_dir.clone()).unwrap_or_default();
        editor::select_fw_dir_for(h743, &manual).filter(|d| d.join(PROTO_REL).is_file())
    };
    st.ensure_loaded(fw_dir.as_deref());

    crate::kit::title(
        ui,
        &p,
        "Протокол: Nano и gRPC",
        "Справочник device_control.proto и ограничений nanopb (device_control.options): RPC, сообщения, wire-теги, лимиты памяти и исходник.",
    );

    card(ui, &p, "Как работает Nano", |ui| {
        ui.label("UGCTL → H7 Studio: gRPC, только если включён мост. Сама студия может обращаться к плате без моста.");
        ui.label("H7 Studio → STM32H7: C-прошивка принимает команды только по nanopb-TCP (Nano) через Ethernet. Схема Protobuf общая, но кадр TCP не является вызовом gRPC.");
        ui.label("Виртуальная C-плата работает локально. В прототипах Rust TCP пока нет. Выбранный профиль не определяет, что записано во Flash.");
        ui.label("Отдельные каналы: USART3 / ST-Link VCP для лога, SWD / OpenOCD для отладки.");
    });

    if !project {
        hint(
            ui,
            &p,
            &format!(
                "У {} обмена Nano и gRPC нет: учебная прошивка общается только логом по USART3 (VCP) и по SWD. \
                 Ниже — схема основной платы NUCLEO-H743ZI2 для справки{}.",
                sh.cfg.profile().board,
                if fw_dir.is_some() { ", из её папки прошивки" } else { "" }
            ),
        );
    }

    let Some(doc) = st.doc.clone() else { return };

    // Верхняя строка: источник, статистика, действия
    ui.horizontal_wrapped(|ui| {
        match &doc.source {
            SourceKind::LiveDisk(path) => {
                badge(ui, &p, "живой файл прошивки", p.ok);
                ui.label(RichText::new(path).monospace().size(11.5).color(p.muted));
            }
            SourceKind::Embedded => {
                badge(ui, &p, "встроенный снимок", p.accent);
                let why = if project {
                    "папка прошивки не найдена — показана копия из сборки"
                } else {
                    "папки прошивки H743 на этом компьютере нет — показана копия из сборки"
                };
                ui.label(RichText::new(why).small().color(p.muted));
            }
            SourceKind::Missing => {
                badge(ui, &p, "proto не найден", p.err);
            }
        }
        if !doc.syntax.is_empty() {
            badge(ui, &p, &format!("{} · {}", doc.syntax, doc.package), p.clk);
        }
        badge(
            ui,
            &p,
            &format!("{} msg · {} enum · {} options", doc.messages.len(), doc.enums.len(), doc.options.len()),
            p.muted,
        );
    });

    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut st.tab, Tab::Structure, "Структура (RPC / msg / enum)");
        ui.selectable_value(&mut st.tab, Tab::Options, "nanopb лимиты (.options)");
        ui.selectable_value(&mut st.tab, Tab::Source, "Исходник .proto");
        ui.selectable_value(&mut st.tab, Tab::Framing, "Кадр TCP и C-код");

        ui.separator();
        if ui.button("↻ Обновить").on_hover_text("Перечитать device_control.proto и .options с диска").clicked()
        {
            st.doc = Some(ProtoDoc::load(fw_dir.as_deref()));
        }
        if let Some(dir) = &fw_dir {
            // абсолютный путь: у учебной платы файл лежит в папке H743, а не в своей
            let path = |rel: &str| dir.join(rel).to_string_lossy().into_owned();
            if ui.button("Открыть .proto в редакторе").clicked() {
                let anchor = st.focus_line.map(|n| n.to_string());
                sh.act(Act::OpenEditor(path(PROTO_REL), anchor));
            }
            if ui.button("Открыть .options в редакторе").clicked() {
                sh.act(Act::OpenEditor(path(OPTIONS_REL), None));
            }
        }
    });

    ui.add_space(8.0);

    if doc.source == SourceKind::Missing {
        card(ui, &p, "Файл device_control.proto не найден", |ui| {
            para(
                ui,
                &p,
                "Укажите папку прошивки STM32H743 (где есть app/proto/device_control.proto) на экране «Настройки» и нажмите «↻ Обновить».",
            );
        });
        return;
    }

    match st.tab {
        Tab::Structure => show_structure(ui, sh, st, &doc),
        Tab::Options => show_options(ui, sh, st, &doc),
        Tab::Source => show_source(ui, sh, st, &doc),
        Tab::Framing => show_framing(ui, sh, &doc),
    }
}

fn show_structure(ui: &mut egui::Ui, sh: &Shared, st: &mut St, doc: &ProtoDoc) {
    let p = sh.pal;

    // Строка поиска и быстрые переходы к главным сообщениям платы STM32H743
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Поиск:").color(p.fg2));
        ui.add(line_edit(&mut st.filter).desired_width(240.0).hint_text("имя, поле, тег, комментарий…"));
        if !st.filter.is_empty() && ui.small_button("×").clicked() {
            st.filter.clear();
        }
        ui.separator();
        ui.label(RichText::new("Главные на STM32:").small().color(p.muted));
        for (lbl, target) in [
            ("Сервис", Sel::Service("DeviceControlService".into())),
            ("CommandRequest", Sel::Message("CommandRequest".into())),
            ("CommandResponse", Sel::Message("CommandResponse".into())),
            ("GetBlockStatusResponse", Sel::Message("GetBlockStatusResponse".into())),
            ("DeviceNode", Sel::Message("DeviceNode".into())),
            ("BlockType", Sel::Enum("BlockType".into())),
            ("CommandCode", Sel::Enum("CommandCode".into())),
        ] {
            let active = st.sel == target;
            if ui.selectable_label(active, RichText::new(lbl).small()).clicked() {
                st.sel = target;
            }
        }
    });

    ui.add_space(6.0);
    let q = st.filter.trim().to_lowercase();

    let total_w = ui.available_width();
    let left_w = 248.0_f32.min(total_w * 0.32).max(190.0);
    let right_w = (total_w - left_w - 12.0).max(320.0);

    ui.horizontal_top(|ui| {
        // Левая колонка — список элементов .proto
        ui.allocate_ui_with_layout(egui::vec2(left_w, 580.0), egui::Layout::top_down(egui::Align::Min), |ui| {
            egui::Frame::new()
                .fill(p.panel)
                .stroke(egui::Stroke::new(1.0, p.line))
                .corner_radius(10)
                .inner_margin(egui::Margin::same(10))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical().id_salt("proto_nav_scroll").max_height(560.0).show(ui, |ui| {
                        if !doc.services.is_empty() {
                            ui.label(RichText::new("СЕРВИС / RPC").small().strong().color(p.muted));
                            for s in &doc.services {
                                if !q.is_empty() && !matches_service(s, &q) {
                                    continue;
                                }
                                let sel = st.sel == Sel::Service(s.name.clone());
                                let txt = RichText::new(format!("⚡ {}", s.name)).monospace().color(if sel {
                                    p.accent
                                } else {
                                    p.fg
                                });
                                if ui.selectable_label(sel, txt).clicked() {
                                    st.sel = Sel::Service(s.name.clone());
                                }
                            }
                            ui.add_space(8.0);
                        }

                        ui.label(
                            RichText::new(format!("СООБЩЕНИЯ ({})", doc.messages.len()))
                                .small()
                                .strong()
                                .color(p.muted),
                        );
                        for m in &doc.messages {
                            if !q.is_empty() && !matches_msg(m, &q) {
                                continue;
                            }
                            let sel = st.sel == Sel::Message(m.name.clone());
                            let has_lim = m.fields.iter().any(|f| !f.nanopb_limits.is_empty());
                            let label = if has_lim {
                                format!("{}  [{}]", m.name, m.fields.len())
                            } else {
                                format!("{}  ({})", m.name, m.fields.len())
                            };
                            let txt =
                                RichText::new(label).monospace().size(11.5).color(if sel { p.accent } else { p.fg });
                            if ui.selectable_label(sel, txt).clicked() {
                                st.sel = Sel::Message(m.name.clone());
                            }
                        }

                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(format!("ПЕРЕЧИСЛЕНИЯ ({})", doc.enums.len()))
                                .small()
                                .strong()
                                .color(p.muted),
                        );
                        for e in &doc.enums {
                            if !q.is_empty() && !matches_enum(e, &q) {
                                continue;
                            }
                            let sel = st.sel == Sel::Enum(e.name.clone());
                            let txt = RichText::new(format!("{}  ({})", e.name, e.values.len()))
                                .monospace()
                                .size(11.5)
                                .color(if sel { p.accent } else { p.fg2 });
                            if ui.selectable_label(sel, txt).clicked() {
                                st.sel = Sel::Enum(e.name.clone());
                            }
                        }
                    });
                });
        });

        ui.add_space(10.0);

        // Правая колонка — детальная карточка выбранного элемента
        ui.allocate_ui_with_layout(egui::vec2(right_w, 580.0), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_min_width(right_w);
            match st.sel.clone() {
                Sel::Service(name) => {
                    if let Some(s) = doc.services.iter().find(|x| x.name == name) {
                        show_service_card(ui, sh, st, s);
                    }
                }
                Sel::Message(name) => {
                    if let Some(m) = doc.messages.iter().find(|x| x.name == name) {
                        show_message_card(ui, sh, st, doc, m);
                    }
                }
                Sel::Enum(name) => {
                    if let Some(e) = doc.enums.iter().find(|x| x.name == name) {
                        show_enum_card(ui, sh, st, e);
                    }
                }
            }
        });
    });
}

fn show_service_card(ui: &mut egui::Ui, sh: &Shared, st: &mut St, s: &ServiceDef) {
    let p = sh.pal;
    card(ui, &p, &format!("service {}", s.name), |ui| {
        ui.horizontal_wrapped(|ui| {
            badge(ui, &p, &format!("строка {}", s.line), p.muted);
            if ui.small_button("Исходник").clicked() {
                st.jump_to_source(s.line);
            }
            if let Some(f) = st.file(PROTO_REL).filter(|_| ui.small_button("Открыть в редакторе").clicked())
            {
                sh.act(Act::OpenEditor(f, Some(s.line.to_string())));
            }
        });
        if !s.comment.is_empty() {
            ui.add_space(4.0);
            para(ui, &p, &s.comment);
        }
        ui.add_space(8.0);

        egui::Grid::new("proto_srv_grid").striped(true).num_columns(5).spacing([12.0, 6.0]).show(ui, |ui| {
            for h in ["RPC", "STM32 TCP тег", "Запрос", "Ответ", "Описание"] {
                ui.label(RichText::new(h).strong().color(p.fg2));
            }
            ui.end_row();
            for rpc in &s.rpcs {
                if ui
                    .add(
                        egui::Label::new(RichText::new(&rpc.name).monospace().strong().color(p.fg))
                            .sense(egui::Sense::click()),
                    )
                    .on_hover_text(format!("Перейти к строке {} в .proto", rpc.line))
                    .clicked()
                {
                    st.jump_to_source(rpc.line);
                }
                if let Some(tag) = rpc.tcp_tag {
                    badge(ui, &p, &format!("0x{tag:02x}"), p.ok);
                } else {
                    badge(ui, &p, "только gRPC", p.muted);
                }
                let req_lbl = if rpc.req_stream { format!("stream {}", rpc.req) } else { rpc.req.clone() };
                if ui.link(RichText::new(req_lbl).monospace()).clicked() {
                    st.sel = Sel::Message(rpc.req.clone());
                }
                let resp_lbl = if rpc.resp_stream { format!("stream {}", rpc.resp) } else { rpc.resp.clone() };
                if ui.link(RichText::new(resp_lbl).monospace()).clicked() {
                    st.sel = Sel::Message(rpc.resp.clone());
                }
                ui.add(egui::Label::new(RichText::new(&rpc.comment).small().color(p.fg2)).wrap());
                ui.end_row();
            }
        });

        ui.add_space(8.0);
        hint(
            ui,
            &p,
            "На плате STM32H743 реализованы три унарных вызова поверх TCP: 0x01 SendCommand, 0x02 GetDevices, 0x03 GetBlockStatus. Потоковые SubscribeEvents / SubscribeTrace обслуживает UGCTL Server Node.",
        );
    });
}

fn show_message_card(ui: &mut egui::Ui, sh: &Shared, st: &mut St, doc: &ProtoDoc, m: &MsgDef) {
    let p = sh.pal;
    card(ui, &p, &format!("message {}", m.name), |ui| {
        ui.horizontal_wrapped(|ui| {
            badge(ui, &p, &format!("{} полей", m.fields.len()), p.accent);
            badge(ui, &p, &format!("строка {}", m.line), p.muted);
            if ui.small_button("Показать в исходнике").clicked() {
                st.jump_to_source(m.line);
            }
            if let Some(f) = st.file(PROTO_REL).filter(|_| ui.small_button("Открыть в редакторе").clicked())
            {
                sh.act(Act::OpenEditor(f, Some(m.line.to_string())));
            }
        });
        if !m.comment.is_empty() {
            ui.add_space(4.0);
            para(ui, &p, &m.comment);
        }
        ui.add_space(8.0);

        if m.fields.is_empty() {
            hint(ui, &p, "Пустое сообщение (без полей).");
        } else {
            egui::ScrollArea::horizontal().id_salt("proto_msg").show(ui, |ui| {
                egui::Grid::new(("proto_msg_grid", &m.name)).striped(true).num_columns(6).spacing([10.0, 5.0]).show(
                    ui,
                    |ui| {
                        for h in ["Тег", "Wire hex", "Тип", "Поле", "nanopb (.options)", "Описание"] {
                            ui.label(RichText::new(h).strong().color(p.fg2));
                        }
                        ui.end_row();
                        for f in &m.fields {
                            let is_enum = doc.has_enum(&f.ty) || m.nested_enums.iter().any(|ne| ne.name == f.ty);
                            let wire_hex = proto_doc::wire_tag_hex(f.tag, &f.ty, f.repeated, f.is_map, is_enum);
                            let wire_tip = proto_doc::wire_type_label(&f.ty, f.is_map, is_enum);

                            if ui
                                .add(
                                    egui::Label::new(
                                        RichText::new(format!("={}", f.tag)).monospace().strong().color(p.clk),
                                    )
                                    .sense(egui::Sense::click()),
                                )
                                .on_hover_text(format!("Перейти к строке {} в .proto", f.line))
                                .clicked()
                            {
                                st.jump_to_source(f.line);
                            }
                            ui.label(RichText::new(&wire_hex).monospace().size(11.5).color(p.dig))
                                .on_hover_text(format!("Байт(ы) ключа поля в protobuf: {wire_hex} ({wire_tip})"));

                            // Кликабельный тип, если это message или enum из этого .proto
                            ui.horizontal(|ui| {
                                if f.repeated && !f.is_map {
                                    ui.label(RichText::new("repeated").monospace().size(11.5).color(p.muted));
                                }
                                if doc.has_message(&f.ty) {
                                    if ui.link(RichText::new(&f.ty).monospace()).clicked() {
                                        st.sel = Sel::Message(f.ty.clone());
                                    }
                                } else if doc.has_enum(&f.ty) {
                                    if ui.link(RichText::new(&f.ty).monospace().color(p.clk)).clicked() {
                                        st.sel = Sel::Enum(f.ty.clone());
                                    }
                                } else {
                                    ui.label(RichText::new(&f.ty).monospace().color(p.fg2));
                                }
                            });

                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&f.name).monospace().strong().color(p.fg));
                                if let Some(oo) = &f.oneof {
                                    badge(ui, &p, "oneof", p.warn);
                                    ui.label(RichText::new(oo).small().color(p.muted));
                                }
                            });

                            if f.nanopb_limits.is_empty() {
                                ui.label(RichText::new("—").color(p.muted));
                            } else {
                                ui.horizontal(|ui| {
                                    for lim in &f.nanopb_limits {
                                        badge(ui, &p, lim, p.warn);
                                    }
                                });
                            }

                            ui.scope(|ui| {
                                ui.set_min_width(260.0);
                                ui.set_max_width(420.0);
                                ui.add(egui::Label::new(RichText::new(&f.comment).small().color(p.fg2)).wrap());
                            });
                            ui.end_row();
                        }
                    },
                );
            });
        }

        for ne in &m.nested_enums {
            ui.add_space(10.0);
            ui.label(RichText::new(format!("Вложенный enum {}.{}", m.name, ne.name)).strong().color(p.fg));
            ui.add_space(4.0);
            show_enum_table(ui, &p, st, ne);
        }
    });
}

fn show_enum_card(ui: &mut egui::Ui, sh: &Shared, st: &mut St, e: &EnumDef) {
    let p = sh.pal;
    card(ui, &p, &format!("enum {}", e.name), |ui| {
        ui.horizontal_wrapped(|ui| {
            badge(ui, &p, &format!("{} значений", e.values.len()), p.clk);
            badge(ui, &p, &format!("строка {}", e.line), p.muted);
            if ui.small_button("Показать в исходнике").clicked() {
                st.jump_to_source(e.line);
            }
            if let Some(f) = st.file(PROTO_REL).filter(|_| ui.small_button("Открыть в редакторе").clicked())
            {
                sh.act(Act::OpenEditor(f, Some(e.line.to_string())));
            }
        });
        if !e.comment.is_empty() {
            ui.add_space(4.0);
            para(ui, &p, &e.comment);
        }
        ui.add_space(8.0);
        show_enum_table(ui, &p, st, e);
    });
}

fn show_enum_table(ui: &mut egui::Ui, p: &Pal, st: &mut St, e: &EnumDef) {
    egui::Grid::new(("proto_enum_grid", &e.name, e.line)).striped(true).num_columns(3).spacing([14.0, 4.0]).show(
        ui,
        |ui| {
            for h in ["Код", "Имя", "Описание"] {
                ui.label(RichText::new(h).strong().color(p.fg2));
            }
            ui.end_row();
            for v in &e.values {
                if ui
                    .add(
                        egui::Label::new(RichText::new(v.number.to_string()).monospace().strong().color(p.clk))
                            .sense(egui::Sense::click()),
                    )
                    .on_hover_text(format!("Перейти к строке {} в .proto", v.line))
                    .clicked()
                {
                    st.jump_to_source(v.line);
                }
                ui.label(RichText::new(&v.name).monospace().color(p.fg));
                ui.add(egui::Label::new(RichText::new(&v.comment).small().color(p.fg2)).wrap());
                ui.end_row();
            }
        },
    );
}

fn show_options(ui: &mut egui::Ui, sh: &Shared, st: &mut St, doc: &ProtoDoc) {
    let p = sh.pal;
    card(ui, &p, "Статические ограничения nanopb (device_control.options)", |ui| {
        para(
            ui,
            &p,
            "nanopb на STM32H743 работает без динамического malloc: все строки, массивы байт и repeated-поля размещаются в статических структурах C фиксированного размера. Превышение любого лимита при декодировании даёт ошибку nanopb.",
        );
        ui.add_space(6.0);
        egui::Grid::new("proto_opts_grid").striped(true).num_columns(4).spacing([14.0, 5.0]).show(ui, |ui| {
            for h in ["Сообщение.поле", "Ограничение", "Строка", ""] {
                ui.label(RichText::new(h).strong().color(p.fg2));
            }
            ui.end_row();
            for o in &doc.options {
                ui.label(RichText::new(&o.target).monospace().color(p.fg));
                badge(ui, &p, &o.constraint, p.warn);
                ui.label(RichText::new(format!(":{}", o.line)).monospace().size(11.5).color(p.muted));
                // Попробовать выделить имя сообщения (`devicecontrol.CommandRequest.device_id` -> `CommandRequest`)
                let parts: Vec<&str> = o.target.split('.').collect();
                let msg_name = if parts.len() >= 3 { Some(parts[1]) } else { None };
                if let Some(mn) = msg_name.filter(|n| doc.has_message(n)) {
                    if ui.small_button("К сообщению").clicked() {
                        st.select_message(mn);
                    }
                } else {
                    ui.label("");
                }
                ui.end_row();
            }
        });
    });

    ui.add_space(8.0);
    card(ui, &p, "Исходник app/proto/device_control.options", |ui| {
        ui.horizontal(|ui| {
            if ui.small_button("Копировать").clicked() {
                ui.ctx().copy_text(doc.raw_options.clone());
            }
            if let Some(f) = st.file(OPTIONS_REL).filter(|_| ui.small_button("Открыть в редакторе").clicked())
            {
                sh.act(Act::OpenEditor(f, None));
            }
        });
        ui.add_space(4.0);
        egui::Frame::new()
            .fill(p.panel2)
            .stroke(egui::Stroke::new(1.0, p.line))
            .corner_radius(8)
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(RichText::new(&doc.raw_options).monospace().size(11.5).color(p.fg))
                        .selectable(true),
                );
            });
    });
}

fn show_source(ui: &mut egui::Ui, sh: &Shared, st: &mut St, doc: &ProtoDoc) {
    let p = sh.pal;
    card(ui, &p, "app/proto/device_control.proto", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Фильтр строк:").color(p.fg2));
            ui.add(
                line_edit(&mut st.src_filter)
                    .desired_width(240.0)
                    .hint_text("например CommandRequest, LinkStats, 100…"),
            );
            if !st.src_filter.is_empty() && ui.small_button("×").clicked() {
                st.src_filter.clear();
            }
            if let Some(ln) = st.focus_line {
                badge(ui, &p, &format!("строка {ln}"), p.accent);
                if ui.small_button("Снять метку").clicked() {
                    st.focus_line = None;
                }
            }
            ui.separator();
            if ui.small_button("Копировать .proto").clicked() {
                ui.ctx().copy_text(doc.raw_proto.clone());
            }
            if let Some(f) = st.file(PROTO_REL).filter(|_| ui.small_button("Открыть в редакторе").clicked())
            {
                sh.act(Act::OpenEditor(f, st.focus_line.map(|n| n.to_string())));
            }
        });

        ui.add_space(6.0);
        let q = st.src_filter.trim().to_lowercase();
        let scroll_to = std::mem::take(&mut st.scroll_to_focus);

        egui::Frame::new()
            .fill(p.panel2)
            .stroke(egui::Stroke::new(1.0, p.line))
            .corner_radius(8)
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                egui::ScrollArea::both().id_salt("proto_raw_scroll").max_height(560.0).show(ui, |ui| {
                    for (idx, line) in doc.raw_proto.lines().enumerate() {
                        let ln = idx + 1;
                        if !q.is_empty() && !line.to_lowercase().contains(&q) {
                            continue;
                        }
                        let is_focus = st.focus_line == Some(ln);
                        let resp = egui::Frame::new()
                            .fill(if is_focus { mix(p.accent, 22.0, p.panel2) } else { Color32::TRANSPARENT })
                            .inner_margin(egui::Margin::symmetric(4, 1))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let num_txt = RichText::new(format!("{ln:>4}"))
                                        .monospace()
                                        .size(11.5)
                                        .color(if is_focus { p.accent } else { p.muted });
                                    if ui
                                        .add(egui::Label::new(num_txt).sense(egui::Sense::click()))
                                        .on_hover_text("Нажмите, чтобы отметить строку и открыть её в редакторе")
                                        .clicked()
                                    {
                                        st.focus_line = Some(ln);
                                    }
                                    ui.add_space(6.0);
                                    let job = highlight_proto_line(line, &p);
                                    ui.add(egui::Label::new(job).selectable(true));
                                });
                            })
                            .response;
                        if is_focus && scroll_to {
                            resp.scroll_to_me(Some(egui::Align::Center));
                        }
                    }
                });
            });
    });
}

fn show_framing(ui: &mut egui::Ui, sh: &Shared, _doc: &ProtoDoc) {
    let p = sh.pal;

    card(ui, &p, "Транспортный кадр nanopb-TCP на STM32H743", |ui| {
        para(
            ui,
            &p,
            "Между UGCTL Server Node / H7 Studio и платой STM32H743 поверх TCP (порты 50051 для БУ, 50052 для БЗ, 50059 для UNDEFINED, 51051 для виртуальной платы) ходит простой двоичный кадр без HTTP/2:",
        );
        ui.add_space(6.0);
        egui::Frame::new()
            .fill(p.panel2)
            .stroke(egui::Stroke::new(1.0, p.line2))
            .corner_radius(8)
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.label(
                    RichText::new("[ length : uint32 LE (4 байта) ]  [ tag : uint8 (1 байт) ]  [ protobuf : length байт ]")
                        .monospace()
                        .strong()
                        .color(p.accent),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Важно: поле length задаёт длину ТОЛЬКО protobuf-тела (без учёта байта tag). Максимум: 1536 байт.")
                        .small()
                        .color(p.fg2),
                );
            });

        ui.add_space(8.0);
        egui::Grid::new("proto_tags_grid").striped(true).num_columns(4).spacing([14.0, 5.0]).show(ui, |ui| {
            for h in ["Тег", "Операция", "Запрос (proto)", "Ответ (proto)"] {
                ui.label(RichText::new(h).strong().color(p.fg2));
            }
            ui.end_row();
            for (tag, op, req, resp) in [
                ("0x01", "SendCommand", "CommandRequest", "CommandResponse"),
                ("0x02", "GetDevices", "GetDeviceRequest", "GetDeviceResponse"),
                ("0x03", "GetBlockStatus", "GetBlockStatusRequest", "GetBlockStatusResponse"),
            ] {
                badge(ui, &p, tag, p.ok);
                ui.label(RichText::new(op).monospace().strong().color(p.fg));
                ui.label(RichText::new(req).monospace().color(p.clk));
                ui.label(RichText::new(resp).monospace().color(p.dig));
                ui.end_row();
            }
        });

        ui.add_space(8.0);
        hint(
            ui,
            &p,
            "CRC-16/MODBUS (полином 0xA001, init 0xFFFF, LE на конце) кладётся внутрь CommandResponse.read_data и CommandRequest.generic_payload для совместимости с UDP-протоколом UGCTL.",
        );
    });

    ui.add_space(8.0);
    card(ui, &p, "Связанные файлы в прошивке STM32H743", |ui| {
        let files = [
            (PROTO_REL, "Исходная схема Protobuf (синхронизирована с UDP_gRPC_COM_Lite)"),
            (OPTIONS_REL, "Ограничения статической памяти nanopb (max_size / max_count)"),
            ("app/proto/device_control.pb.h", "Сгенерированные nanopb структуры и дескрипторы C"),
            ("app/proto/device_control.pb.c", "Сгенерированные таблицы полей nanopb"),
            ("app/proto/proto_dispatch.c", "Разбор тега 0x01/0x02/0x03, pb_decode → обработчик → pb_encode"),
            ("app/net/tcp_server.c", "Приём [len LE][tag][protobuf] по TCP и отправка ответа"),
        ];
        egui::Grid::new("proto_files_grid").striped(true).num_columns(3).spacing([12.0, 5.0]).show(ui, |ui| {
            for (rel, desc) in files {
                ui.label(RichText::new(rel).monospace().color(p.fg));
                ui.label(RichText::new(desc).small().color(p.fg2));
                ui.horizontal(|ui| {
                    // у учебной платы этих файлов нет: проект БУ/БЗ только у H743
                    if !sh.cfg.profile().project {
                        return;
                    }
                    if ui.small_button("Код").clicked() {
                        sh.act(Act::OpenCode(rel.into(), None));
                    }
                    if ui.small_button("Редактор").clicked() {
                        sh.act(Act::OpenEditor(rel.into(), None));
                    }
                });
                ui.end_row();
            }
        });
    });
}

fn matches_service(s: &ServiceDef, q: &str) -> bool {
    s.name.to_lowercase().contains(q)
        || s.comment.to_lowercase().contains(q)
        || s.rpcs.iter().any(|r| {
            r.name.to_lowercase().contains(q)
                || r.req.to_lowercase().contains(q)
                || r.resp.to_lowercase().contains(q)
                || r.comment.to_lowercase().contains(q)
        })
}

fn matches_msg(m: &MsgDef, q: &str) -> bool {
    m.name.to_lowercase().contains(q)
        || m.comment.to_lowercase().contains(q)
        || m.fields.iter().any(|f| {
            f.name.to_lowercase().contains(q)
                || f.ty.to_lowercase().contains(q)
                || f.tag.to_string() == q
                || f.comment.to_lowercase().contains(q)
                || f.nanopb_limits.iter().any(|l| l.to_lowercase().contains(q))
        })
}

fn matches_enum(e: &EnumDef, q: &str) -> bool {
    e.name.to_lowercase().contains(q)
        || e.comment.to_lowercase().contains(q)
        || e.values.iter().any(|v| {
            v.name.to_lowercase().contains(q) || v.number.to_string() == q || v.comment.to_lowercase().contains(q)
        })
}

/// Лёгкая подсветка синтаксиса одной строки `.proto`.
fn highlight_proto_line(line: &str, p: &Pal) -> LayoutJob {
    let mut job = LayoutJob::default();
    let font = FontId::monospace(12.5);
    let fmt = |c: Color32| TextFormat { font_id: font.clone(), color: c, ..Default::default() };

    // Находим `//` вне кавычек
    let bytes = line.as_bytes();
    let mut in_str = false;
    let mut comment_pos = None;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            in_str = !in_str;
        } else if !in_str && i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            comment_pos = Some(i);
            break;
        }
        i += 1;
    }

    let (code, comment) = match comment_pos {
        Some(pos) => (&line[..pos], Some(&line[pos..])),
        None => (line, None),
    };

    let mut pos = 0;
    let cb = code.as_bytes();
    while pos < cb.len() {
        let ch = code[pos..].chars().next().unwrap();
        if ch == '"' {
            let start = pos;
            pos += 1;
            while pos < cb.len() && cb[pos] != b'"' {
                pos += 1;
            }
            if pos < cb.len() {
                pos += 1;
            }
            job.append(&code[start..pos], 0.0, fmt(p.ok));
        } else if ch.is_ascii_alphabetic() || ch == '_' {
            let start = pos;
            while pos < cb.len() && (cb[pos].is_ascii_alphanumeric() || cb[pos] == b'_') {
                pos += 1;
            }
            let word = &code[start..pos];
            let color = if matches!(
                word,
                "syntax"
                    | "package"
                    | "message"
                    | "enum"
                    | "service"
                    | "rpc"
                    | "returns"
                    | "stream"
                    | "oneof"
                    | "repeated"
                    | "optional"
                    | "map"
                    | "import"
                    | "option"
            ) {
                p.accent
            } else if matches!(
                word,
                "bool"
                    | "string"
                    | "bytes"
                    | "float"
                    | "double"
                    | "int32"
                    | "int64"
                    | "uint32"
                    | "uint64"
                    | "sint32"
                    | "sint64"
                    | "fixed32"
                    | "fixed64"
            ) {
                p.clk
            } else if word.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                p.dig
            } else {
                p.fg
            };
            job.append(word, 0.0, fmt(color));
        } else if ch.is_ascii_digit() {
            let start = pos;
            while pos < cb.len() && cb[pos].is_ascii_digit() {
                pos += 1;
            }
            job.append(&code[start..pos], 0.0, fmt(p.warn));
        } else {
            let end = pos + ch.len_utf8();
            job.append(&code[pos..end], 0.0, fmt(p.fg2));
            pos = end;
        }
    }

    if let Some(c) = comment {
        job.append(c, 0.0, fmt(p.muted));
    }
    job
}
