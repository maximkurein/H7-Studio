//! Экран «Правка кода»: исходники прошивки выбранной платы (`app/` или `rust/`), правка прямо
//! здесь или в выбранном редакторе (Zed, VS Code, Cursor, TextEdit, своя команда) — меню по
//! правой кнопке, — и горячая пересборка виртуальной платы без перезапуска H7 Studio.

use crate::app::{Act, Shared};
use crate::core::editor;
use crate::core::editors::EditorKind;
use crate::core::firmware::Kind;
use crate::theme::mix;
use crate::widgets::*;
use crate::worker::Job;
use eframe::egui::{self, RichText};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct St {
    root: Option<PathBuf>,
    files: Vec<String>,
    filter: String,
    selected: Option<String>,
    lines: Vec<String>,
    read_err: Option<String>,
    highlight_line: Option<usize>,
    need_scroll: bool,
    disk_mtime: Option<u64>,
    auto: bool,
    poll: Option<std::time::Instant>,
    pending: bool,
    /// Вид прошивки, для которого собран список файлов.
    kind: Kind,
    /// Правка в студии: текст (концы строк — `\n`), как он лежит на диске, были ли CRLF.
    draft: Option<String>,
    saved: String,
    crlf: bool,
    place_cursor: bool,
    /// Сообщение под панелью кода (сохранено, ошибка, «сначала сохраните»).
    note: Option<(bool, String)>,
    /// «Автосборка и прошивка при сохранении» на настоящую плату и последний учтённый срез исходников.
    auto_flash: bool,
    flash_seen: Option<(Option<u64>, std::time::Instant)>,
    flash_done: Option<u64>,
}

/// Что попросили меню или кнопки; выполняется после отрисовки.
enum Req {
    /// Открыть в редакторе: выбранном (`None`) или другом.
    Ext(String, Option<usize>, Option<EditorKind>),
    EditHere(String, usize),
    Copy(String),
    Select(String),
}

/// Пункты меню правой кнопки для файла `rel` (и строки `line`, если есть).
fn line_menu(ui: &mut egui::Ui, sh: &Shared, rel: &str, line: Option<usize>, editable: bool, req: &mut Option<Req>) {
    let name = editor::chosen_name(&sh.cfg).unwrap_or("редакторе");
    let at = line.map(|n| format!(", строка {n}")).unwrap_or_default();
    if ui.button(format!("↗ Открыть в {name}{at}")).clicked() {
        *req = Some(Req::Ext(rel.into(), line, None));
        ui.close();
    }
    ui.menu_button("Открыть в другом редакторе", |ui| {
        for k in [EditorKind::Zed, EditorKind::VsCode, EditorKind::Cursor, EditorKind::System, EditorKind::Custom] {
            let found = editor::chosen(&sh.cfg, Some(k)).is_some();
            let text = match (found, k) {
                (true, _) => k.label().to_string(),
                (false, EditorKind::Custom) => "Своя команда — не задана (Настройки)".to_string(),
                (false, _) => format!("{} — не найден", k.label()),
            };
            if ui.add_enabled(found, egui::Button::new(text)).clicked() {
                *req = Some(Req::Ext(rel.into(), line, Some(k)));
                ui.close();
            }
        }
    });
    if editable && ui.button("✎ Править здесь, в студии").clicked() {
        *req = Some(Req::EditHere(rel.into(), line.unwrap_or(1)));
        ui.close();
    }
    ui.separator();
    if ui.button("Копировать путь:строку").clicked() {
        *req = Some(Req::Copy(format!("{rel}{}", line.map(|n| format!(":{n}")).unwrap_or_default())));
        ui.close();
    }
}

impl St {
    pub fn snippet(&self) -> String {
        super::assistant::snippet(self.selected.as_deref().unwrap_or_default(), &self.lines, self.highlight_line)
    }

    pub fn tick(&mut self, ctx: &egui::Context, sh: &Shared) {
        if !self.auto {
            return;
        }
        if !sh.st.virtual_connected() {
            self.auto = false;
            self.pending = false;
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(450));
        if self.poll.is_some_and(|t| t.elapsed().as_millis() < 450) {
            return;
        }
        self.poll = Some(std::time::Instant::now());
        let Some(root) = editor::resolve_fw_dir(&sh.cfg).filter(|r| self.root.as_ref() == Some(r)) else {
            self.auto = false;
            self.pending = false;
            return;
        };
        let stamp = editor::src_mtime(&root, &sh.cfg);
        if stamp != self.disk_mtime {
            self.disk_mtime = stamp;
            self.pending = stamp.is_some();
            self.scan(&root);
        } else if self.pending && sh.st.busy.is_none() {
            self.pending = false;
            sh.job(Job::VTest(root));
        }
    }

    fn dirty(&self) -> bool {
        self.draft.as_ref().is_some_and(|d| *d != self.saved)
    }

    /// Начать правку выбранного файла в студии, курсор — на строке `line`.
    fn start_edit(&mut self, root: &Path, line: usize) {
        let Some(rel) = self.selected.clone() else { return };
        let read = std::fs::read(root.join(&rel))
            .map_err(|e| e.to_string())
            .and_then(|b| String::from_utf8(b).map_err(|_| "файл не в UTF-8 — править его здесь нельзя".to_string()));
        match read {
            Ok(raw) => {
                self.crlf = raw.contains("\r\n");
                self.saved = raw.replace("\r\n", "\n");
                self.draft = Some(self.saved.clone());
                self.highlight_line = Some(line.max(1));
                self.place_cursor = true;
                self.need_scroll = true;
                self.note = None;
            }
            Err(e) => self.note = Some((false, format!("{rel}: {e}"))),
        }
    }

    /// Записать правку, сохранив концы строк файла.
    fn save(&mut self, root: &Path) -> bool {
        let (Some(rel), Some(draft)) = (self.selected.clone(), self.draft.clone()) else { return false };
        let out = if self.crlf { draft.replace('\n', "\r\n") } else { draft.clone() };
        match std::fs::write(root.join(&rel), out) {
            Ok(()) => {
                self.saved = draft;
                self.load_file(root, &rel);
                self.note = Some((true, format!("Сохранено: {rel}")));
                true
            }
            Err(e) => {
                self.note = Some((false, format!("Не удалось сохранить {rel}: {e}")));
                false
            }
        }
    }

    /// Выбрать другой файл; несохранённую правку не теряем.
    fn select(&mut self, root: &Path, rel: &str) -> bool {
        if self.selected.as_deref() == Some(rel) {
            return true;
        }
        if self.dirty() {
            self.note = Some((false, "Сначала сохраните или отмените правку".into()));
            return false;
        }
        self.draft = None;
        self.selected = Some(rel.to_string());
        self.highlight_line = None;
        self.load_file(root, rel);
        true
    }

    /// Открыть относительный файл и подсветить строку по якорю (или номеру).
    pub fn open_rel(&mut self, fw_dir: Option<&Path>, rel: &str, anchor: Option<&str>) {
        let rel_norm = rel.replace('\\', "/");
        if self.dirty() && self.selected.as_deref() != Some(rel_norm.as_str()) {
            self.note = Some((false, "Сначала сохраните или отмените правку".into()));
            return;
        }
        if self.selected.as_deref() != Some(rel_norm.as_str()) {
            self.draft = None;
        }
        self.selected = Some(rel_norm);
        self.highlight_line = None;
        self.need_scroll = true;
        if let Some(root) = fw_dir {
            self.load_file(root, rel);
            if let Some(a) = anchor {
                if let Ok(n) = a.parse::<usize>() {
                    self.highlight_line = Some(n);
                } else {
                    self.highlight_line = editor::find_line(&root.join(rel), a);
                }
            }
        }
    }

    fn scan(&mut self, root: &Path) {
        self.files.clear();
        fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
            let Ok(rd) = std::fs::read_dir(dir) else { return };
            let mut entries: Vec<_> = rd.flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                let p = e.path();
                if p.is_dir() {
                    if e.file_name() != "target" {
                        walk(base, &p, out);
                    }
                } else if p
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|x| matches!(x, "c" | "h" | "rs" | "toml" | "x" | "proto" | "options"))
                {
                    if let Ok(rel) = p.strip_prefix(base) {
                        out.push(rel.to_string_lossy().replace('\\', "/"));
                    }
                }
            }
        }
        if let Some(variant) = self.kind.crate_dir() {
            for dir in [variant.as_str(), "rust/ugctl-core", "rust/h7-diag"] {
                walk(root, &root.join(dir), &mut self.files);
            }
            for extra in ["rust/README.md", "rust/.cargo/config.toml"] {
                if root.join(extra).is_file() {
                    self.files.push(extra.to_string());
                }
            }
        } else if crate::core::firmware::make_target(root).is_some() {
            // C + FreeRTOS по раскладке CubeMX: свой код в Core/, HAL и ядро — библиотеки
            walk(root, &root.join("Core"), &mut self.files);
            if let Ok(rd) = std::fs::read_dir(root) {
                let mut top: Vec<String> = rd
                    .flatten()
                    .filter_map(|e| e.file_name().into_string().ok())
                    .filter(|n| n == "Makefile" || n.ends_with(".ioc") || n.ends_with(".ld"))
                    .collect();
                top.sort();
                self.files.extend(top);
            }
        } else {
            walk(root, &root.join("app"), &mut self.files);
        }
        for extra in [
            "version.json",
            "tools/main_template_freertos.c",
            "docs/CUBEMX_SETUP.md",
            "ugctl-ctrl.ioc",
            "CMakeLists.txt",
        ] {
            if root.join(extra).is_file() {
                self.files.push(extra.to_string());
            }
        }
        self.root = Some(root.to_path_buf());
        if self.selected.is_none() {
            let main = self.kind.main_in(root);
            let first =
                self.files.iter().find(|f| f.ends_with("dispatch.c") || **f == main).or_else(|| self.files.first());
            if let Some(first) = first {
                let f = first.clone();
                self.selected = Some(f.clone());
                self.load_file(root, &f);
            }
        } else if let Some(sel) = self.selected.clone() {
            self.load_file(root, &sel);
        }
    }

    fn load_file(&mut self, root: &Path, rel: &str) {
        let full = root.join(rel);
        match std::fs::read_to_string(&full) {
            Ok(txt) => {
                self.lines = txt.lines().map(|l| l.replace('\t', "    ")).collect();
                self.read_err = None;
                if self.draft.is_some() && !self.dirty() {
                    // файл поменяли снаружи (в редакторе): правка без изменений следует за диском
                    self.crlf = txt.contains("\r\n");
                    self.saved = txt.replace("\r\n", "\n");
                    self.draft = Some(self.saved.clone());
                }
            }
            Err(e) => {
                self.lines.clear();
                self.read_err = Some(format!("{}: {e}", full.display()));
            }
        }
    }
}

pub fn show(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    let fw = editor::resolve_fw_dir(&sh.cfg);
    let ed_name = editor::chosen_name(&sh.cfg).unwrap_or("редакторе");

    let pr = sh.cfg.profile();
    crate::kit::title(
        ui,
        &p,
        "Правка кода",
        &format!(
            "{}: правьте здесь или в своём редакторе → сохраните → соберите и прошейте отсюда. Правая кнопка по файлу или строке — меню, двойной щелчок — строка в редакторе.",
            pr.board
        ),
    );

    let Some(root) = fw else {
        card(ui, &p, "Папка прошивки не найдена", |ui| {
            para(
                ui,
                &p,
                &format!(
                    "Укажите папку прошивки {} в «Настройках» → «Папка прошивки». Студия сама ищет {} в ~/Project и ~/Project/ProjectSTM.",
                    pr.board,
                    pr.fw_dirs.join(", ")
                ),
            );
        });
        return;
    };
    let flashable = sh.cfg.kind().is_rust() || crate::core::firmware::make_target(&root).is_some();
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Редактор").color(p.fg2));
        let mut c = sh.cfg.clone();
        if super::settings::editor_picker(ui, &p, &mut c) {
            sh.act(Act::SetEditor(Box::new(c)));
        }
        if ui.button(format!("Папка в {ed_name}")).on_hover_text(root.display().to_string()).clicked() {
            sh.act(Act::OpenDirEditor(root.clone()));
        }
    });
    ui.add_space(6.0);
    if flashable {
        flash_card(ui, sh, st, &root);
        ui.add_space(8.0);
    }

    if st.root.as_deref() != Some(root.as_path()) || st.kind != sh.cfg.kind() {
        st.kind = sh.cfg.kind();
        st.selected = None;
        st.draft = None;
        st.scan(&root);
        st.disk_mtime = editor::src_mtime(&root, &sh.cfg);
        st.auto = false;
        st.pending = false;
    }
    if !st.auto && st.poll.is_none_or(|t| t.elapsed().as_millis() >= 500) {
        st.poll = Some(std::time::Instant::now());
        let stamp = editor::src_mtime(&root, &sh.cfg);
        if stamp != st.disk_mtime {
            st.disk_mtime = stamp;
            st.scan(&root);
        }
    }
    let dirty = st.disk_mtime.is_some_and(|m| sh.st.vboard_built_mtime > 0 && m > sh.st.vboard_built_mtime);
    let mut req: Option<Req> = None;

    if sh.cfg.profile().project {
        card(ui, &p, "Виртуальная плата", |ui| {
            ui.horizontal_wrapped(|ui| {
            let connected = sh.st.virtual_connected();
            let idle = sh.st.busy.is_none();
            let (text, tip) = if connected {
                ("Собрать и проверить", "Пересобрать виртуальную плату из исходников и прогнать проверки")
            } else {
                (
                    "Собрать",
                    "Собрать виртуальную плату в динамическую библиотеку (C: app/*.c через cc, Rust: rust/ugctl-core через cargo) \
                     и подменить её без перезапуска студии и без разрыва связи с UGCTL",
                )
            };
            let b = egui::Button::new(RichText::new(text).strong().color(p.accent_fg)).fill(if dirty { p.warn } else { p.accent });
            if ui.add_enabled(idle, b).on_hover_text(tip).clicked() {
                st.pending = false;
                sh.job(if connected { Job::VTest(root.clone()) } else { Job::VRebuild(root.clone(), sh.cfg.vboard_pg14) });
            }
            if !connected && !sh.connected() && ui.add_enabled(idle, egui::Button::new("Подключить")).clicked() {
                sh.connect_virtual();
            }
            if ui.add_enabled(connected, egui::Checkbox::new(&mut st.auto, "при каждом сохранении"))
                .on_hover_text("Сохранили файл прошивки (здесь или в редакторе) — студия пересоберёт виртуальную плату и прогонит проверки.")
                .on_disabled_hover_text("Нужна подключённая виртуальная плата")
                .changed() {
                st.pending = false;
                st.disk_mtime = editor::src_mtime(&root, &sh.cfg);
            }
            if dirty {
                badge(ui, &p, "код изменён после сборки", p.warn);
            } else if let Some(msg) = sh.st.vboard_last_build.as_ref().filter(|_| sh.st.vboard_build_err.is_none()) {
                badge(ui, &p, msg, p.ok);
            } else if sh.st.vboard.is_some() && sh.st.vboard_gen == 0 {
                badge(ui, &p, "встроенная сборка", p.muted);
            }
            if let Some(last) = sh.st.builds.front().filter(|b| b.root == root) {
                if let Some((passed,total)) = last.checks {
                    let text = format!("Проверки {passed}/{total}");
                    ui.colored_label(if last.ok { p.ok } else { p.err }, text).on_hover_text(format!("Последняя сборка {}",last.time));
                }
            }
            if !sh.st.checks.is_empty() && ui.link("К проверкам").clicked() {
                sh.act(Act::Go(crate::app::View::Checks));
            }
        });
            if !flashable {
                egui::CollapsingHeader::new(RichText::new("Как прошить настоящую плату").color(p.fg2))
                    .id_salt("howflash")
                    .show(ui, |ui| rust_kinds(ui, sh, &root));
            }
            if !sh.st.builds.is_empty() {
                ui.collapsing(format!("История сборок · {}", sh.st.builds.len()), |ui| {
                    egui::ScrollArea::vertical().id_salt("builds").max_height(155.0).show(ui, |ui| {
                        for run in &sh.st.builds {
                            let tests = run
                                .checks
                                .map(|(pass, total)| format!(" · проверки {pass}/{total}"))
                                .unwrap_or_default();
                            let status = if run.ok { "✓" } else { "✕" };
                            ui.colored_label(
                                if run.ok { p.ok } else { p.err },
                                format!("{status} {} · {} · {}{tests}", run.time, run.role, run.result),
                            )
                            .on_hover_text(run.root.display().to_string());
                        }
                    });
                });
            }
            if let Some(err) = &sh.st.vboard_build_err {
                ui.add_space(6.0);
                egui::Frame::new()
                    .fill(mix(p.err, 12.0, p.panel))
                    .stroke(egui::Stroke::new(1.0, p.err))
                    .corner_radius(6)
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("Ошибка пересборки виртуальной платы (работает предыдущая сборка):")
                                .strong()
                                .color(p.err),
                        );
                        egui::ScrollArea::vertical().max_height(110.0).show(ui, |ui| {
                            ui.add(egui::Label::new(RichText::new(err).monospace().size(11.5).color(p.fg)).wrap());
                        });
                    });
            }
        });
        ui.add_space(8.0);
    }

    // Основная зона: слева список файлов, справа исходник (просмотр или правка)
    let avail_h = ui.available_height().max(320.0);
    let mut save_and_build = false;
    let mut save_and_flash = false;
    let mut save_now = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S)) && st.draft.is_some();
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(275.0);
            card(ui, &p, "Файлы", |ui| {
                ui.add(line_edit(&mut st.filter).desired_width(245.0).hint_text("фильтр: dispatch, bu_…"));
                ui.add_space(4.0);
                let q = st.filter.trim().to_ascii_lowercase();
                egui::ScrollArea::vertical().max_height((avail_h - 90.0).max(200.0)).show(ui, |ui| {
                    ui.spacing_mut().interact_size.y = 0.0;
                    ui.spacing_mut().item_spacing.y = 1.0;
                    for f in &st.files {
                        if !q.is_empty() && !f.to_ascii_lowercase().contains(&q) {
                            continue;
                        }
                        let sel = st.selected.as_deref() == Some(f.as_str());
                        let r = ui.selectable_label(sel, RichText::new(f).monospace().size(11.5));
                        if r.clicked() {
                            req = Some(Req::Select(f.clone()));
                        }
                        if r.double_clicked() {
                            req = Some(Req::Ext(f.clone(), None, None));
                        }
                        r.context_menu(|ui| line_menu(ui, sh, f, None, false, &mut req));
                    }
                });
            });
        });

        ui.vertical(|ui| {
            let cur_title = st.selected.clone().unwrap_or_else(|| "Выберите файл".into());
            card(ui, &p, "", |ui| {
                let editing = st.draft.is_some();
                let is_dirty = st.dirty();
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&cur_title).monospace().strong().size(13.5).color(p.accent));
                    if let Some(ln) = st.highlight_line {
                        badge(ui, &p, &format!("строка {ln}"), p.clk);
                    }
                    if let Some(rel) = st.selected.clone() {
                        if primary(ui, &p, &format!("↗ Открыть в {ed_name}")).clicked() {
                            req = Some(Req::Ext(rel.clone(), st.highlight_line, None));
                        }
                        if !editing {
                            if ui
                                .button("✎ Править здесь")
                                .on_hover_text("Правка прямо в студии; ⌘S / Ctrl+S — сохранить")
                                .clicked()
                            {
                                req = Some(Req::EditHere(rel.clone(), st.highlight_line.unwrap_or(1)));
                            }
                            if ui.button("Обновить").clicked() {
                                st.load_file(&root, &rel);
                            }
                        } else {
                            if ui
                                .add_enabled(is_dirty, egui::Button::new("💾 Сохранить"))
                                .on_hover_text("⌘S / Ctrl+S")
                                .clicked()
                            {
                                save_now = true;
                            }
                            let connected = sh.st.virtual_connected();
                            let what = if connected {
                                "💾 Сохранить, собрать и проверить"
                            } else {
                                "💾 Сохранить и пересобрать"
                            };
                            if sh.cfg.profile().project
                                && ui
                                    .add_enabled(sh.st.busy.is_none(), egui::Button::new(what))
                                    .on_hover_text(
                                        "Сохранить и обновить виртуальную плату (с проверками, если она подключена)",
                                    )
                                    .clicked()
                            {
                                save_now = true;
                                save_and_build = true;
                            }
                            if sh.cfg.kind().is_rust()
                                && ui
                                    .add_enabled(
                                        sh.st.busy.is_none(),
                                        egui::Button::new(format!("💾 Сохранить и прошить {}", sh.cfg.profile().short)),
                                    )
                                    .on_hover_text(
                                        "Сохранить, собрать cargo и прошить выбранную плату по SWD со сверкой Flash",
                                    )
                                    .clicked()
                            {
                                save_now = true;
                                save_and_flash = true;
                            }
                            let done = if is_dirty {
                                "Отменить правки"
                            } else {
                                "Закончить правку"
                            };
                            if ui.button(done).clicked() {
                                st.draft = None;
                                st.note = None;
                            }
                            if is_dirty {
                                ui.colored_label(p.warn, "● не сохранено");
                            }
                        }
                    }
                });
                if let Some((ok, msg)) = &st.note {
                    ui.colored_label(if *ok { p.ok } else { p.warn }, msg);
                }
                ui.separator();

                if let Some(err) = &st.read_err {
                    ui.label(RichText::new(err).color(p.err));
                    return;
                }
                let height = (avail_h - 105.0).max(200.0);
                let rel = st.selected.clone().unwrap_or_default();
                if let Some(draft) = st.draft.as_mut() {
                    edit_view(
                        ui,
                        sh,
                        &rel,
                        st.highlight_line,
                        &mut st.need_scroll,
                        &mut st.place_cursor,
                        draft,
                        height,
                        &mut req,
                    );
                    return;
                }

                let target_line = st.highlight_line;
                let scroll_now = std::mem::take(&mut st.need_scroll);
                egui::ScrollArea::both().auto_shrink([false, false]).max_height(height).show(ui, |ui| {
                    ui.spacing_mut().interact_size.y = 0.0;
                    ui.spacing_mut().item_spacing.y = 3.0;
                    for (idx, line) in st.lines.iter().enumerate() {
                        let ln = idx + 1;
                        let is_hl = target_line == Some(ln);
                        let resp = ui
                            .horizontal(|ui| {
                                if is_hl {
                                    let r = ui.available_rect_before_wrap();
                                    let row_r =
                                        egui::Rect::from_min_size(r.min, egui::vec2(r.width().max(600.0), 18.0));
                                    ui.painter().rect_filled(row_r, 2.0, mix(p.accent, 22.0, p.panel));
                                }
                                ui.label(RichText::new(format!("{ln:4}")).monospace().size(11.5).color(if is_hl {
                                    p.accent
                                } else {
                                    p.muted
                                }));
                                let lresp = ui.add(
                                    egui::Label::new(RichText::new(line).monospace().size(11.5).color(if is_hl {
                                        p.fg
                                    } else {
                                        p.fg2
                                    }))
                                    .sense(egui::Sense::click()),
                                );
                                if lresp.clicked() || lresp.secondary_clicked() {
                                    st.highlight_line = Some(ln);
                                }
                                if lresp.double_clicked() {
                                    req = Some(Req::Ext(rel.clone(), Some(ln), None));
                                }
                                lresp.context_menu(|ui| line_menu(ui, sh, &rel, Some(ln), true, &mut req));
                            })
                            .response;
                        if scroll_now && is_hl {
                            resp.scroll_to_me(Some(egui::Align::Center));
                        }
                    }
                });
            });
        });
    });

    if save_now && save_and_flash && st.save(&root) {
        st.flash_done = editor::src_mtime(&root, &sh.cfg);
        st.flash_seen = None;
        sh.job(flash_job(sh, &root, true));
    } else if save_now && st.save(&root) && save_and_build {
        st.pending = false;
        st.disk_mtime = editor::src_mtime(&root, &sh.cfg);
        if sh.st.virtual_connected() {
            sh.job(Job::VTest(root.clone()));
        } else {
            sh.job(Job::VRebuild(root.clone(), sh.cfg.vboard_pg14));
        }
    }
    match req {
        Some(Req::Select(rel)) => {
            st.select(&root, &rel);
        }
        Some(Req::Ext(rel, line, kind)) => match kind {
            None => sh.act(Act::OpenEditor(rel, line.map(|n| n.to_string()))),
            Some(k) => sh.act(Act::OpenEditorWith(root.join(rel), line, k)),
        },
        Some(Req::EditHere(rel, line)) => {
            if st.select(&root, &rel) {
                st.start_edit(&root, line);
            }
        }
        Some(Req::Copy(text)) => ui.ctx().copy_text(text),
        None => {}
    }
}

/// Правка в студии: номера строк слева, текст без переноса, курсор ставится на `line`.
#[allow(clippy::too_many_arguments)]
fn edit_view(
    ui: &mut egui::Ui,
    sh: &Shared,
    rel: &str,
    line: Option<usize>,
    jump: &mut bool,
    place_cursor: &mut bool,
    draft: &mut String,
    height: f32,
    req: &mut Option<Req>,
) {
    let p = sh.pal;
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let row_height = ui.fonts_mut(|f| f.row_height(&font));
    let rows = draft.split('\n').count().max(1);
    let numbers = (1..=rows).map(|n| format!("{n:5}")).collect::<Vec<_>>().join("\n");
    let mut scroll = egui::ScrollArea::both().id_salt(("edit", rel)).auto_shrink([false, false]).max_height(height);
    if std::mem::take(jump) {
        let focus = line.unwrap_or(1).saturating_sub(1) as f32;
        scroll = scroll.vertical_scroll_offset((focus * row_height - height * 0.35).max(0.0));
    }
    let start =
        line.map(|l| draft.split_inclusive('\n').take(l.saturating_sub(1)).map(|s| s.chars().count()).sum::<usize>());
    let fg = p.fg;
    scroll.show(ui, |ui| {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.label(RichText::new(numbers).font(font.clone()).color(p.muted));
            let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _wrap: f32| {
                let job = egui::text::LayoutJob::simple(text.as_str().to_owned(), font.clone(), fg, f32::INFINITY);
                ui.fonts_mut(|f| f.layout_job(job))
            };
            let out = egui::TextEdit::multiline(draft)
                .code_editor()
                .frame(false)
                .margin(egui::Margin::ZERO)
                .desired_width(f32::INFINITY)
                .desired_rows(rows)
                .lock_focus(true)
                .layouter(&mut layouter)
                .show(ui);
            if std::mem::take(place_cursor) {
                if let Some(idx) = start {
                    let mut state = out.state.clone();
                    let at = egui::text::CCursor::new(idx);
                    state.cursor.set_char_range(Some(egui::text::CCursorRange::one(at)));
                    state.store(ui.ctx(), out.response.id);
                }
                out.response.request_focus();
            }
            let cursor_line = out
                .cursor_range
                .map(|r| draft.chars().take(r.primary.index).filter(|c| *c == '\n').count() + 1)
                .or(line)
                .unwrap_or(1);
            out.response.context_menu(|ui| line_menu(ui, sh, rel, Some(cursor_line), false, req));
        });
    });
}

fn flash_job(sh: &Shared, root: &Path, flash: bool) -> Job {
    let kind = sh.cfg.kind();
    let elf = sh.cfg.elf_for(root).unwrap_or_default();
    Job::BuildFlash { fw_dir: root.to_path_buf(), kind, elf, ocd: sh.cfg.ocd.clone(), flash }
}

/// C `app/` H743 студия не прошивает: объяснение и выбор Rust-варианта.
fn rust_kinds(ui: &mut egui::Ui, sh: &Shared, root: &Path) {
    para(
        ui,
        &sh.pal,
        "Полный образ C-прошивки (с HAL и startup) собирает и прошивает CubeIDE. Из студии на плату прошиваются Rust-варианты:",
    );
    let kinds = crate::core::firmware::Source::open(root.to_path_buf()).map(|s| s.kinds).unwrap_or_default();
    ui.horizontal_wrapped(|ui| {
        for k in kinds.into_iter().filter(|k| k.is_rust()) {
            if ui.button(k.label()).clicked() {
                let mut c = sh.cfg.clone();
                c.fw_kind = k.id().into();
                sh.act(Act::SaveCfg(Box::new(c)));
            }
        }
    });
}

/// «Сборка и прошивка»: Rust-вариант — cargo и OpenOCD на выбранную плату, как в Pill Studio.
fn flash_card(ui: &mut egui::Ui, sh: &Shared, st: &mut St, root: &Path) {
    let p = sh.pal;
    let pr = sh.cfg.profile();
    let kind = sh.cfg.kind();
    let idle = sh.st.busy.is_none();
    card(ui, &p, &format!("Сборка и прошивка {}", pr.board), |ui| {
        ui.set_min_width(ui.available_width());
        let make = crate::core::firmware::make_target(root);
        // Автосборка и прошивка: исходники изменились и 1.5 с не менялись.
        let stamp = editor::src_mtime(root, &sh.cfg);
        if st.auto_flash {
            if st.flash_seen.as_ref().is_none_or(|(s, _)| *s != stamp) {
                st.flash_seen = Some((stamp, std::time::Instant::now()));
            }
            let settled = st.flash_seen.as_ref().is_some_and(|(_, t)| t.elapsed().as_millis() > 1500);
            if stamp.is_some() && stamp != st.flash_done && settled && idle {
                st.flash_done = stamp;
                sh.job(flash_job(sh, root, true));
            }
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(400));
        }
        ui.horizontal_wrapped(|ui| {
            let go = egui::Button::new(
                RichText::new(format!("⚡ Собрать и прошить {}", pr.short)).strong().color(p.accent_fg),
            )
            .fill(p.accent);
            if ui
                .add_enabled(idle, go)
                .on_hover_text(match &make {
                    Some(t) if !kind.is_rust() => format!(
                        "make → build/{t}.elf → OpenOCD program … verify reset ({}) → сверка Flash с ELF",
                        pr.ocd_target
                    ),
                    _ => format!(
                        "cargo build --release в {} → OpenOCD program … verify reset ({}) → сверка Flash с ELF",
                        kind.crate_dir().unwrap_or_default(),
                        pr.ocd_target
                    ),
                })
                .clicked()
            {
                st.flash_done = stamp;
                sh.job(flash_job(sh, root, true));
            }
            if ui.add_enabled(idle, egui::Button::new("Только собрать")).clicked() {
                sh.job(flash_job(sh, root, false));
            }
            let r = ui.checkbox(&mut st.auto_flash, "Автосборка и прошивка при сохранении").on_hover_text(
                "После каждого сохранения (⌘S здесь или в редакторе) студия сама соберёт и прошьёт плату.",
            );
            if r.changed() && st.auto_flash {
                // только сохранения с этого момента
                st.flash_done = stamp;
                st.flash_seen = None;
            }
        });
        let swd = sh.st.swd.as_ref().filter(|s| !s.sim);
        let chip = swd.and_then(|s| s.chip);
        let line = match (swd, chip) {
            (None, _) => format!("ST-Link не подключён — студия подключит его сама ({}).", pr.ocd_target),
            (Some(_), Some(c)) if c == pr.id => format!("По SWD отвечает {} — можно прошивать.", pr.chip),
            (Some(_), Some(c)) => {
                format!("⚠ По SWD отвечает {}, а выбрана {}: прошивка будет отменена.", c.profile().board, pr.board)
            }
            (Some(_), None) => "SWD подключён, чип не опознан.".to_string(),
        };
        hint(
            ui,
            &p,
            &format!(
                "{} · вариант «{}» · {}",
                line,
                kind.label(),
                sh.cfg.elf_for(root).map(|e| e.display().to_string()).unwrap_or_default()
            ),
        );
        if let Some(job) = sh.st.busy.as_ref() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(job.as_str());
            });
        }
        if let Some((ok, out)) = &sh.st.flash_run {
            let (text, color) = match (ok, out.last()) {
                (true, Some(last)) => (format!("✓ {last}"), p.ok),
                (false, Some(last)) if idle => (format!("✕ {last}"), p.err),
                _ => (String::new(), p.muted),
            };
            if !text.is_empty() {
                ui.label(RichText::new(text).strong().color(color));
            }
            if out.len() > 1 {
                ui.collapsing(format!("Вывод сборки и OpenOCD · {} строк", out.len()), |ui| {
                    egui::ScrollArea::vertical().id_salt("flash_out").max_height(180.0).show(ui, |ui| {
                        for l in out {
                            ui.label(RichText::new(l).monospace().size(11.5).color(p.fg2));
                        }
                    });
                });
            }
        }
    });
}
