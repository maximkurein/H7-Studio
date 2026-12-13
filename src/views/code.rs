//! Экран «Код и сборка»: встроенный просмотр исходников прошивки `STM32H743/app/`,
//! быстрый переход в редактор на нужную строку и горячая пересборка
//! виртуальной платы без перезапуска H7 Studio.

use crate::app::{Act, Shared};
use crate::core::editor;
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

    /// Открыть относительный файл и подсветить строку по якорю (или номеру).
    pub fn open_rel(&mut self, fw_dir: Option<&Path>, rel: &str, anchor: Option<&str>) {
        self.selected = Some(rel.replace('\\', "/"));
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
            let main = self.kind.main_file();
            let first = self.files.iter().find(|f| f.ends_with("dispatch.c") || *f == main).or_else(|| self.files.first());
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

    h1(
        ui,
        &p,
        "Код прошивки и редактор",
        "Двойной щелчок по строке открывает её в Cursor или Zed. Сборка обновляет только виртуальную плату.",
    );

    let Some(root) = fw else {
        card(ui, &p, "Папка прошивки не найдена", |ui| {
            para(ui, &p, "Укажите путь к репозиторию STM32H743 (где лежит app/app_main.c) на экране «Настройки» → «Папка прошивки».");
        });
        return;
    };

    if st.root.as_deref() != Some(root.as_path()) || st.kind != sh.cfg.kind() {
        st.kind = sh.cfg.kind();
        st.selected = None;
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

    card(ui, &p, "", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("Прошивка: {}", root.display())).monospace().small().color(p.fg2));
            let folder = if sh.cfg.use_cursor { "Папка в Cursor" } else { "Папка в Zed" };
            if ui.button(folder).clicked() {
                sh.act(Act::OpenDirEditor(root.clone()));
            }
            if ui.button("⟳ Перечитать файл").clicked() {
                if let Some(sel) = st.selected.clone() {
                    st.load_file(&root, &sel);
                }
            }
            ui.separator();
            let rebuild_lbl = if dirty {
                "⟳ Пересобрать виртуальную плату (код изменён!)"
            } else {
                "⟳ Пересобрать виртуальную плату"
            };
            let btn = if dirty {
                egui::Button::new(RichText::new(rebuild_lbl).strong().color(p.accent_fg)).fill(p.warn)
            } else {
                egui::Button::new(RichText::new(rebuild_lbl).color(p.accent_fg)).fill(p.accent)
            };
            if ui
                .add_enabled(sh.st.busy.is_none(), btn)
                .on_hover_text(
                    "Собрать виртуальную плату в динамическую библиотеку (C: app/*.c через cc, Rust: rust/ugctl-core \
                     через cargo) и горячо подменить её без перезапуска H7 Studio и без разрыва связи с UGCTL Server Node.",
                )
                .clicked()
            {
                st.pending = false;
                sh.job(Job::VRebuild(root.clone(), sh.cfg.vboard_pg14));
            }
            if let Some(msg) = sh.st.vboard_last_build.as_ref().filter(|_| sh.st.vboard_build_err.is_none()) {
                badge(ui, &p, msg, p.ok);
            } else if sh.st.vboard.is_some() && sh.st.vboard_gen == 0 {
                badge(ui, &p, "встроенная сборка", p.muted);
            }
        });
        ui.horizontal_wrapped(|ui| {
            let connected = sh.st.virtual_connected();
            if !connected && !sh.connected() && ui.add_enabled(sh.st.busy.is_none(), egui::Button::new("Подключить виртуальную плату")).clicked() {
                sh.connect_virtual();
            }
            if ui.add_enabled(connected, egui::Checkbox::new(&mut st.auto, "При сохранении собрать и проверить"))
                .on_hover_text("Следить за app/*.c и *.h на всех экранах. Сборка сбрасывает виртуальную плату, тест переподключает TCP.")
                .on_disabled_hover_text("Нужна активная виртуальная плата")
                .changed() {
                st.pending = false;
                st.disk_mtime = editor::src_mtime(&root, &sh.cfg);
            }
            if ui.add_enabled(connected && sh.st.busy.is_none(), egui::Button::new("Собрать и проверить")).clicked() {
                st.pending = false;
                sh.job(Job::VTest(root.clone()));
            }
            if !sh.st.checks.is_empty() && ui.link("К проверкам").clicked() {
                sh.act(Act::Go(crate::app::View::Checks));
            }
            if let Some(last) = sh.st.builds.front().filter(|b| b.root == root) {
                if let Some((passed,total)) = last.checks {
                    let text = format!("Проверки {passed}/{total}");
                    ui.colored_label(if last.ok { p.ok } else { p.err }, text).on_hover_text(format!("Последняя сборка {}",last.time));
                }
            }
        });
        if !sh.st.builds.is_empty() {
            ui.collapsing(format!("История сборок · {}", sh.st.builds.len()), |ui| {
                egui::ScrollArea::vertical().id_salt("builds").max_height(155.0).show(ui, |ui| {
                    for run in &sh.st.builds {
                        let tests =
                            run.checks.map(|(pass, total)| format!(" · проверки {pass}/{total}")).unwrap_or_default();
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
                        ui.add(egui::Label::new(RichText::new(err).monospace().small().color(p.fg)).wrap());
                    });
                });
        }
    });

    ui.add_space(6.0);

    // Основная зона: слева список файлов, справа исходник + кнопка «Открыть в редакторе»
    let avail_h = ui.available_height().max(320.0);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(275.0);
            card(ui, &p, "Файлы прошивки", |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut st.filter).desired_width(245.0).hint_text("фильтр: dispatch, bu_…"),
                );
                ui.add_space(4.0);
                let q = st.filter.trim().to_ascii_lowercase();
                egui::ScrollArea::vertical().max_height((avail_h - 90.0).max(200.0)).show(ui, |ui| {
                    let mut clicked_file: Option<String> = None;
                    for f in &st.files {
                        if !q.is_empty() && !f.to_ascii_lowercase().contains(&q) {
                            continue;
                        }
                        let sel = st.selected.as_deref() == Some(f.as_str());
                        if ui.selectable_label(sel, RichText::new(f).monospace().small()).clicked() {
                            clicked_file = Some(f.clone());
                        }
                    }
                    if let Some(f) = clicked_file {
                        st.selected = Some(f.clone());
                        st.highlight_line = None;
                        st.load_file(&root, &f);
                    }
                });
            });
        });

        ui.vertical(|ui| {
            let cur_title = st.selected.clone().unwrap_or_else(|| "Выберите файл".into());
            card(ui, &p, "", |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&cur_title).monospace().strong().size(13.5).color(p.accent));
                    if let Some(ln) = st.highlight_line {
                        badge(ui, &p, &format!("строка {ln}"), p.clk);
                    }
                    if let Some(rel) = &st.selected {
                        if primary(ui, &p, "Открыть в редакторе").clicked() {
                            let anchor = st.highlight_line.map(|n| n.to_string());
                            sh.act(Act::OpenEditor(rel.clone(), anchor));
                        }
                        if ui.button("Обновить").clicked() {
                            let r = rel.clone();
                            st.load_file(&root, &r);
                        }
                    }
                    hint(ui, &p, "Нажмите на строку кода — выбрать строку для перехода в редактор");
                });
                ui.separator();

                if let Some(err) = &st.read_err {
                    ui.label(RichText::new(err).color(p.err));
                    return;
                }

                let target_line = st.highlight_line;
                let scroll_now = std::mem::take(&mut st.need_scroll);
                egui::ScrollArea::both().max_height((avail_h - 105.0).max(200.0)).show(ui, |ui| {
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
                                ui.label(RichText::new(format!("{ln:4}")).monospace().small().color(if is_hl {
                                    p.accent
                                } else {
                                    p.muted
                                }));
                                let lresp = ui.add(
                                    egui::Label::new(RichText::new(line).monospace().small().color(if is_hl {
                                        p.fg
                                    } else {
                                        p.fg2
                                    }))
                                    .sense(egui::Sense::click()),
                                );
                                if lresp.clicked() {
                                    st.highlight_line = Some(ln);
                                }
                                if lresp.double_clicked() {
                                    if let Some(rel) = &st.selected {
                                        sh.act(Act::OpenEditor(rel.clone(), Some(ln.to_string())));
                                    }
                                }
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
}
