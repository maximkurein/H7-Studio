//! SWD-отладка (в стиле Pill Studio): управление ядром Cortex-M7 через OpenOCD или
//! встроенный симулятор, дерево исходников и функций с вкладками файлов, регистры и стек,
//! дизассемблер + консоль OpenOCD, диагностика сбоя (CFSR/HFSR) и чтение регистров/адресов.

use crate::app::{Act, Shared};
use crate::core::catalog::reg;
use crate::core::openocd::cfsr_ru;
use crate::core::{editor, elf::Action};
use crate::fmt::bin_groups;
use crate::theme::mix;
use crate::widgets::*;
use crate::worker::Job;
use eframe::egui::{self, RichText};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Pane {
    #[default]
    Sources,
    Registers,
    Disassembly,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum TreeMode {
    #[default]
    Files,
    Functions,
}

#[derive(Default)]
struct FolderNode {
    folders: BTreeMap<String, FolderNode>,
    files: Vec<String>,
}

struct OpenTab {
    rel: String,
    lines: Vec<String>,
    err: Option<String>,
    highlight: Option<usize>,
    scroll: bool,
}

#[derive(Clone)]
struct FnItem {
    name: String,
    rel: String,
    line: usize,
}

#[derive(Default)]
pub struct St {
    help: bool,
    pane: Pane,
    tree_mode: TreeMode,
    query: String,
    bp_input: String,
    mem_input: String,
    console_input: String,
    root: Option<PathBuf>,
    tree: FolderNode,
    all_files: Vec<String>,
    funcs: Vec<FnItem>,
    tabs: Vec<OpenTab>,
    active_tab: Option<usize>,
    /// Прошлый снимок регистров ядра для подсветки изменившихся значений.
    seen_regs: Vec<(String, u32)>,
    prev_regs: Vec<(String, u32)>,
    /// Последний открытый в редакторе PC (чтобы не дёргать редактор на каждом кадре).
    last_zed_pc: Option<u32>,
    source_stamp: Option<u64>,
    last_scan: Option<std::time::Instant>,
}

impl St {
    pub fn snippet(&self) -> String {
        self.active_tab
            .and_then(|n| self.tabs.get(n))
            .map(|t| super::assistant::snippet(&t.rel, &t.lines, t.highlight))
            .unwrap_or_default()
    }

    fn ensure_scanned(&mut self, root: &Path) {
        if self.root.as_deref() == Some(root) && self.last_scan.is_some_and(|t| t.elapsed().as_millis() < 750) {
            return;
        }
        self.last_scan = Some(std::time::Instant::now());
        // Любой вид прошивки: C (app/) и Rust (rust/) — дерево общее.
        let stamp = editor::latest_app_mtime(root).max(crate::core::firmware::latest_rust_mtime(root));
        if self.root.as_deref() != Some(root) || self.source_stamp != stamp {
            self.source_stamp = stamp;
            self.rescan(root);
        }
    }

    fn rescan(&mut self, root: &Path) {
        self.tree = FolderNode::default();
        self.all_files.clear();
        self.funcs.clear();

        fn walk(base: &Path, dir: &Path, node: &mut FolderNode, all: &mut Vec<String>, funcs: &mut Vec<FnItem>) {
            let Ok(rd) = std::fs::read_dir(dir) else { return };
            let mut entries: Vec<_> = rd.flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                let p = e.path();
                let name = e.file_name().to_string_lossy().into_owned();
                if p.is_dir() {
                    if name.starts_with('.')
                        || matches!(name.to_ascii_lowercase().as_str(), "build" | "target" | "debug" | "release")
                    {
                        continue;
                    }
                    let mut child = FolderNode::default();
                    walk(base, &p, &mut child, all, funcs);
                    if !child.files.is_empty() || !child.folders.is_empty() {
                        node.folders.insert(name, child);
                    }
                } else if p
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|x| matches!(x, "c" | "h" | "rs" | "x" | "proto" | "options" | "ld" | "s" | "ioc"))
                    || name.eq_ignore_ascii_case("Cargo.toml")
                    || name.eq_ignore_ascii_case("Makefile")
                    || name.eq_ignore_ascii_case("CMakeLists.txt")
                    || name.eq_ignore_ascii_case("version.json")
                {
                    if let Ok(rel) = p.strip_prefix(base) {
                        let rel_s = rel.to_string_lossy().replace('\\', "/");
                        if rel_s.ends_with(".c") {
                            index_c_functions(&p, &rel_s, funcs);
                        } else if rel_s.ends_with(".rs") {
                            index_rs_functions(&p, &rel_s, funcs);
                        }
                        all.push(rel_s.clone());
                        node.files.push(rel_s);
                    }
                }
            }
        }

        walk(root, root, &mut self.tree, &mut self.all_files, &mut self.funcs);
        self.funcs.sort_by(|a, b| a.name.cmp(&b.name));
        self.root = Some(root.to_path_buf());

        if self.tabs.is_empty() {
            if let Some(first) = self
                .all_files
                .iter()
                .find(|f| f == &"app/app_main.c")
                .or_else(|| self.all_files.iter().find(|f| f.ends_with("dispatch.c")))
                .or_else(|| self.all_files.first())
                .cloned()
            {
                self.open_tab(root, &first, None);
            }
        } else {
            for t in &mut self.tabs {
                reload_tab(root, t);
            }
        }
    }

    fn open_tab(&mut self, root: &Path, rel: &str, line: Option<usize>) {
        if let Some(pos) = self.tabs.iter().position(|t| t.rel == rel) {
            self.active_tab = Some(pos);
            if line.is_some() {
                self.tabs[pos].highlight = line;
                self.tabs[pos].scroll = true;
            }
            return;
        }
        let mut tab =
            OpenTab { rel: rel.to_string(), lines: Vec::new(), err: None, highlight: line, scroll: line.is_some() };
        reload_tab(root, &mut tab);
        self.tabs.push(tab);
        self.active_tab = Some(self.tabs.len() - 1);
    }
}

fn reload_tab(root: &Path, tab: &mut OpenTab) {
    let full = root.join(&tab.rel);
    match std::fs::read_to_string(&full) {
        Ok(text) => {
            tab.lines = text.lines().map(|l| l.replace('\t', "    ")).collect();
            tab.err = None;
        }
        Err(e) => {
            tab.lines.clear();
            tab.err = Some(format!("{}: {e}", full.display()));
        }
    }
}

/// Функции Rust: строки `fn имя(` / `pub fn имя<…>(` / `async fn` (без разбора макросов).
fn index_rs_functions(path: &Path, rel: &str, out: &mut Vec<FnItem>) {
    let Ok(txt) = std::fs::read_to_string(path) else { return };
    for (idx, line) in txt.lines().enumerate() {
        let t = line.trim_start();
        if t.starts_with("//") {
            continue;
        }
        let Some(pos) = t.find("fn ") else { continue };
        let head = &t[..pos];
        if !head
            .split_whitespace()
            .all(|w| matches!(w, "pub" | "pub(crate)" | "async" | "unsafe" | "const" | "extern" | "\"C\""))
        {
            continue;
        }
        let name: String = t[pos + 3..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        if !name.is_empty() {
            out.push(FnItem { name, rel: rel.to_string(), line: idx + 1 });
        }
    }
}

fn index_c_functions(path: &Path, rel: &str, out: &mut Vec<FnItem>) {
    let Ok(txt) = std::fs::read_to_string(path) else { return };
    for (idx, line) in txt.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('/')
            || trimmed.starts_with('*')
            || trimmed.starts_with('#')
            || trimmed.starts_with("if")
            || trimmed.starts_with("for")
            || trimmed.starts_with("while")
            || trimmed.starts_with("switch")
            || trimmed.starts_with("return")
            || trimmed.ends_with(';')
        {
            continue;
        }
        if !line.starts_with(' ')
            && !line.starts_with('\t')
            && trimmed.contains('(')
            && (trimmed.contains('{') || trimmed.ends_with(')'))
        {
            if let Some(before) = trimmed.split('(').next() {
                if let Some(name) = before.split_whitespace().last() {
                    let clean = name.trim_start_matches('*');
                    if clean.len() >= 3 && clean.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                        out.push(FnItem { name: clean.to_string(), rel: rel.to_string(), line: idx + 1 });
                    }
                }
            }
        }
    }
}

pub fn show(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    let fw_dir = editor::resolve_fw_dir(&sh.cfg);
    if let Some(root) = fw_dir.as_deref() {
        st.ensure_scanned(root);
    }

    let swd_connected = sh.st.swd.is_some();
    let swd_state = sh.st.swd.as_ref().map(|s| s.state.as_str()).unwrap_or("");
    let halted = swd_state == "halted";
    let running = swd_state == "running";

    // Отслеживаем изменившиеся регистры ядра
    if let Some(s) = &sh.st.swd {
        if st.seen_regs != s.core_regs {
            if !st.seen_regs.is_empty() {
                st.prev_regs.clone_from(&st.seen_regs);
            }
            st.seen_regs.clone_from(&s.core_regs);
        }
        let pc = s.core_regs.iter().find(|r| r.0 == "pc").map(|r| r.1).filter(|_| halted && super::image::matched(sh));
        if pc != st.last_zed_pc {
            st.last_zed_pc = pc;
            if let Some(a) = pc {
                if let Some((file, n)) = sh.st.image.as_ref().and_then(|i| i.location(a)) {
                    if let Some(root) = fw_dir.as_deref() {
                        st.open_tab(root, file, Some(*n));
                        st.pane = Pane::Sources;
                        if sh.cfg.zed_follow {
                            sh.act(Act::OpenEditor(file.clone(), Some(n.to_string())))
                        }
                    }
                } else {
                    st.pane = Pane::Disassembly;
                }
            }
        }
    } else {
        st.last_zed_pc = None;
    }
    let ready = halted && super::image::matched(sh) && sh.st.busy.is_none();
    let bp = |st: &St| {
        parse_addr(&st.bp_input).or_else(|| {
            if !super::image::matched(sh) {
                return None;
            }
            let img = sh.st.image.as_ref()?;
            if !st.bp_input.trim().is_empty() {
                return img.function(st.bp_input.trim());
            }
            let tab = st.tabs.get(st.active_tab?)?;
            img.line_addr(&tab.rel, tab.highlight?)
        })
    };
    let toggle = |a: u32| {
        if sh.st.swd.as_ref().is_some_and(|s| s.breaks.contains(&(a & !1))) {
            sh.job(Job::SwdBpClr(a))
        } else {
            sh.job(Job::SwdBpSet(a))
        }
    };

    // Горячие клавиши F5/F6/F9/F10/F11/Shift+F5
    if sh.st.busy.is_none() {
        let keys: Vec<(bool, egui::Key)> = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. }
                        if !modifiers.ctrl && !modifiers.command =>
                    {
                        Some((modifiers.shift, *key))
                    }
                    _ => None,
                })
                .collect()
        });
        for (shift, key) in keys {
            match (shift, key) {
                (false, egui::Key::F5) if !swd_connected => sh.job(Job::SwdStart(sh.cfg.ocd.clone())),
                (false, egui::Key::F5) if halted => sh.job(Job::SwdCmd("resume")),
                (true, egui::Key::F5) if swd_connected => sh.job(Job::SwdStop),
                (false, egui::Key::F6) if swd_connected && !halted => sh.job(Job::SwdCmd("halt")),
                (false, egui::Key::F10) if ready => sh.job(Job::SourceStep(Action::Over)),
                (false, egui::Key::F11) if ready => sh.job(Job::SourceStep(Action::Into)),
                (true, egui::Key::F11) if ready => sh.job(Job::SourceStep(Action::Out)),
                (false, egui::Key::F9) if swd_connected => {
                    if let Some(addr) = bp(st) {
                        toggle(addr);
                    }
                }
                _ => {}
            }
        }
    }

    crate::kit::title(
        ui,
        &p,
        "SWD-отладка",
        "Шаг идёт по инструкциям и исходнику. F5 продолжить, F6 пауза, F10/F11 шаг, F9 точка останова, Shift+F5 отключить. OpenOCD также отдаёт GDB :3333.",
    );

    super::image::bar(ui, sh);
    if let Some(s) = sh.st.swd.as_ref().filter(|_| halted) {
        if let Some((_, pc)) = s.core_regs.iter().find(|r| r.0 == "pc") {
            ui.horizontal_wrapped(|ui| {
                ui.monospace(format!("PC 0x{pc:08X}"));
                if let Some(img) = sh.st.image.as_ref().filter(|_| ready) {
                    if let Some((f, l)) = img.location(*pc) {
                        if ui.link(format!("{f}:{l}")).clicked() {
                            if let Some(root) = &fw_dir {
                                st.open_tab(root, f, Some(*l));
                                st.pane = Pane::Sources;
                            }
                        }
                    }
                    if let Some((asm, _)) = img.lines.get(pc) {
                        ui.monospace(asm);
                    }
                }
            });
        }
        for frame in &s.frames {
            let target = frame.rsplit_once(" at ").and_then(|(_, loc)| loc.rsplit_once(':')).and_then(|(file, n)| {
                let root = fw_dir.as_ref()?;
                Some((crate::core::elf::relative(root, file)?, n.parse::<usize>().ok()?))
            });
            if let (Some((file, n)), Some(root)) = (target, fw_dir.as_ref()) {
                if ui.link(frame).clicked() {
                    st.open_tab(root, &file, Some(n));
                    st.pane = Pane::Sources;
                }
            } else {
                ui.monospace(frame);
            }
        }
    }
    let help_lbl = if st.help {
        "✕ Скрыть описание SWD"
    } else {
        "ℹ Что такое SWD и как это работает"
    };
    if ui.button(help_lbl).clicked() {
        st.help = !st.help;
    }
    if st.help {
        ui.add_space(6.0);
        let pr = sh.cfg.profile();
        card(ui, &p, &format!("Что такое SWD и как это работает на {}", pr.board), |ui| {
            if !pr.project {
                para(
                    ui,
                    &p,
                    &format!(
                        "SWD (Serial Wire Debug) — двухпроводной отладочный интерфейс ARM Cortex-M (SWDIO = PA13, SWCLK = PA14 + GND и NRST). \
                         На {} встроенный {} подключён к USB CN1 и даёт SWD через OpenOCD ({}; TCL :6667, GDB :3333) и виртуальный COM-порт (USART3 PD8/PD9). \
                         Регистры {} и GPIO читаются на лету без остановки ядра; светодиоды LD1 PB0, LD2 PB7, LD3 PB14 видны в GPIOB_ODR.",
                        pr.board, pr.stlink, pr.ocd_target, pr.reset_reg.0
                    ),
                );
                return;
            }
            para(
                ui,
                &p,
                "SWD (Serial Wire Debug) — двухпроводной отладочный интерфейс ARM Cortex-M (SWDIO = PA13, SWCLK = PA14 + GND и NRST). \
                 На плате NUCLEO-H743ZI2 встроенный отладчик ST-LINK/V3E подключён к USB CN1 и одновременно даёт:\n\
                 • SWD-отладку через OpenOCD (TCL-порт :6667 для H7 Studio и GDB-порт :3333 для VS Code / CubeIDE);\n\
                 • виртуальный COM-порт ST-Link VCP (USART3 PD8/PD9, 115200 8N1) для текстового лога.\n\
                 Регистры периферии (RCC_RSR, GPIOG_IDR, GPIOF_ODR) читаются по SWD на лету без остановки ядра. \
                 Для проверки сторожа IWDG1 (шаг 10 START.md): нажмите «Пауза F6», подождите > 2 с и нажмите «Продолжить F5» — плата перезапустится, а RCC_RSR покажет IWDG1.",
            );
        });
    }

    // Полоса свежести прошивки
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        if let Some(root) = &fw_dir {
            let dirty = editor::src_mtime(root, &sh.cfg)
                .is_some_and(|m| sh.st.vboard_built_mtime > 0 && m > sh.st.vboard_built_mtime);
            let txt = if dirty {
                format!("⚠ Исходники в {} изменены после последней сборки виртуальной платы", root.display())
            } else {
                format!(
                    "✓ Исходники прошивки: {} · {}",
                    root.display(),
                    if swd_connected {
                        "SWD подключён"
                    } else {
                        "плата не сверена: нет ST-Link"
                    }
                )
            };
            ui.label(RichText::new(txt).small().color(if dirty { p.warn } else { p.muted }));
            if dirty && sh.st.vboard.is_some() && ui.small_button("⟳ Пересобрать виртуальную плату").clicked()
            {
                sh.job(Job::VRebuild(root.clone(), sh.cfg.vboard_pg14));
            }
        } else {
            hint(ui, &p, "Папка прошивки не найдена — укажите путь на экране «Настройки».");
        }
    });
    ui.add_space(4.0);

    // Карточка управления отладчиком (как на скриншоте Pill Studio)
    card(ui, &p, "", |ui| {
        ui.horizontal_wrapped(|ui| {
            if let Some(s) = &sh.st.swd {
                let (lbl, col) = if s.sim {
                    (format!("симулятор · {}", s.state), p.clk)
                } else if halted {
                    ("остановлено".into(), p.warn)
                } else if running {
                    ("выполняется".into(), p.ok)
                } else {
                    (s.state.clone(), p.muted)
                };
                badge(ui, &p, &lbl, col);
                if let Some(id) = s.idcode {
                    let dev = id & 0xFFF;
                    let pr = sh.cfg.profile();
                    let ok = dev == pr.dev_id;
                    let name = match s.chip {
                        Some(c) if ok => format!(" · {}", c.profile().short),
                        Some(c) => format!(" · {}, а выбрана {}", c.profile().short, pr.short),
                        None => format!(" · не {}!", pr.short),
                    };
                    badge(ui, &p, &format!("DEV_ID 0x{dev:03x}{name}"), if ok { p.ok } else { p.err });
                }
                if ui.button("Отключить").clicked() {
                    sh.job(Job::SwdStop);
                }
            } else {
                badge(ui, &p, "нет связи", p.muted);
                if primary(ui, &p, "Подключить ST-Link").clicked() {
                    sh.job(Job::SwdStart(sh.cfg.ocd.clone()));
                }
                if ui
                    .button("Симулятор")
                    .on_hover_text("Запустить режим SWD-симулятора поверх виртуальной платы (без физического ST-Link)")
                    .clicked()
                {
                    sh.job(Job::SwdSim);
                }
            }

            let on = swd_connected && sh.st.busy.is_none();
            if ui.add_enabled(on && !halted, egui::Button::new("Пауза  F6")).clicked() {
                sh.job(Job::SwdCmd("halt"));
            }
            if ui.add_enabled(on && halted, egui::Button::new("Продолжить  F5")).clicked() {
                sh.job(Job::SwdCmd("resume"));
            }
            if ui.add_enabled(on, egui::Button::new("Сброс")).clicked() {
                sh.job(Job::SwdCmd("reset run"));
            }
            if ui.add_enabled(on, egui::Button::new("Инструкция")).clicked() {
                sh.job(Job::SwdStep)
            }
            for (name, action) in [
                ("В функцию  F11", Action::Into),
                ("Строка  F10", Action::Over),
                ("Выйти  Shift+F11", Action::Out),
                ("Стек GDB", Action::Stack),
            ] {
                if ui
                    .add_enabled(ready, egui::Button::new(name))
                    .on_disabled_hover_text("Нужны актуальный ELF, сверенная Flash и остановленное ядро H743")
                    .on_hover_text("Использует порт OpenOCD. Отключите внешний GDB.")
                    .clicked()
                {
                    sh.job(Job::SourceStep(action))
                }
            }
            if on && ui.button("⟳").on_hover_text("Прочитать регистры сейчас").clicked() {
                sh.job(Job::SwdRead);
            }
        });

        ui.add_space(4.0);
        let mut zed_follow = sh.cfg.zed_follow;
        if ui
            .checkbox(
                &mut zed_follow,
                match crate::core::editor::chosen_name(&sh.cfg) {
                    Some(name) => format!("Открывать строку в {name} при остановке"),
                    None => "Открывать строку в редакторе при остановке".to_string(),
                },
            )
            .on_hover_text("При остановке ядра открывать активный файл и строку в редакторе")
            .changed()
        {
            let mut c = sh.cfg.clone();
            c.zed_follow = zed_follow;
            sh.act(Act::SaveCfg(Box::new(c)));
        }
        if !swd_connected {
            hint(
                ui,
                &p,
                &format!("Не подключено. Подключите {} к USB ST-LINK (CN1) или нажмите «Симулятор». Если ST-Link молчит — включите «подключение под сбросом (NRST)» в Настройках.", sh.cfg.profile().board),
            );
        }

        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.add(line_edit(&mut st.bp_input).desired_width(290.0).hint_text("адрес, функция или пусто для строки"));
            let parsed = bp(st);
            if ui.add_enabled(swd_connected && parsed.is_some(), egui::Button::new("Точка вкл/выкл · F9")).clicked()
            {
                if let Some(a) = parsed {
                    toggle(a);
                }
            }
            if let Some(s) = &sh.st.swd {
                for &bp in &s.breaks {
                    if ui.small_button(format!("● 0x{bp:08x} ×")).on_hover_text("Снять точку останова").clicked()
                    {
                        sh.job(Job::SwdBpClr(bp));
                    }
                }
            }
        });
    });

    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.selectable_value(&mut st.pane, Pane::Sources, "Исходники");
        ui.selectable_value(&mut st.pane, Pane::Registers, "Регистры и стек");
        ui.selectable_value(&mut st.pane, Pane::Disassembly, "Дизассемблер");
    });
    ui.add_space(6.0);

    match st.pane {
        Pane::Sources => sources_pane(ui, sh, st, fw_dir.as_deref()),
        Pane::Registers => registers_pane(ui, sh, st),
        Pane::Disassembly => disasm_pane(ui, sh, st),
    }

    ui.add_space(8.0);
    // Нижние карточки (как на скриншоте Pill Studio)
    card(ui, &p, "Диагностика сбоя", |ui| {
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(swd_connected, egui::Button::new("CFSR/HFSR сейчас")).clicked() {
                sh.job(Job::SwdReadFaults);
            }
            if ui.button("Открыть fault_record.c в редакторе").clicked() {
                sh.act(Act::OpenEditor("app/diag/fault_record.c".into(), Some("ugctl_fault_record".into())));
            }
            if let Some(s) = &sh.st.swd {
                if let Some((cfsr, hfsr, mmfar, bfar)) = s.faults {
                    badge(
                        ui,
                        &p,
                        &format!("CFSR=0x{cfsr:08x} · HFSR=0x{hfsr:08x}"),
                        if cfsr == 0 && hfsr == 0 { p.ok } else { p.err },
                    );
                    if cfsr != 0 {
                        ui.label(
                            RichText::new(format!("MMFAR=0x{mmfar:08x} · BFAR=0x{bfar:08x}"))
                                .monospace()
                                .size(11.5)
                                .color(p.fg2),
                        );
                    }
                }
            }
        });
        if let Some(s) = &sh.st.swd {
            if let Some((cfsr, _, _, _)) = s.faults {
                let decoded = cfsr_ru(cfsr);
                if decoded.is_empty() {
                    hint(ui, &p, "CFSR = 0: флагов аппаратных исключений Cortex-M7 нет.");
                } else {
                    for line in decoded {
                        ui.label(RichText::new(format!("• {line}")).color(p.err));
                    }
                }
            }
        }
        hint(
            ui,
            &p,
            "Прошивка записывает причину любого сбоя (HardFault, сторож IWDG, UNDEFINED) в .noinit структуру ugctl_fault_record_t — область RAM, которая не очищается при сбросе.",
        );
    });

    ui.add_space(6.0);
    card(ui, &p, "Чтение регистра или адреса памяти", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.add(line_edit(&mut st.mem_input).desired_width(240.0).hint_text(format!(
                "0x{:08X} или {} / GPIOB_ODR",
                sh.cfg.profile().reset_reg.1,
                sh.cfg.profile().reset_reg.0
            )));
            let pr = sh.cfg.profile();
            let resolved = resolve_mem_target(pr, &st.mem_input);
            if ui.add_enabled(swd_connected && resolved.is_some(), egui::Button::new("Прочитать")).clicked() {
                if let Some((lbl, addr)) = resolved {
                    sh.job(Job::SwdReadMem(lbl, addr, 1));
                }
            }
            let quick: Vec<(&str, u32)> = if pr.project {
                vec![("RCC_RSR", reg::RCC_RSR), ("GPIOG_IDR", reg::GPIOG_IDR), ("GPIOF_ODR", reg::GPIOF_ODR)]
            } else {
                vec![(pr.reset_reg.0, pr.reset_reg.1), ("GPIOB_ODR", pr.odr('B')), ("GPIOC_IDR", pr.idr('C'))]
            };
            for (name, addr) in quick.into_iter().chain([("SCB_VTOR", 0xE000_ED08), ("SCB_CFSR", 0xE000_ED28)]) {
                if ui.add_enabled(swd_connected, egui::Button::new(name).small()).clicked() {
                    st.mem_input = name.into();
                    sh.job(Job::SwdReadMem(name.into(), addr, 1));
                }
            }
        });
        if let Some((lbl, addr, words)) = sh.st.swd.as_ref().and_then(|s| s.mem_probe.as_ref()) {
            ui.add_space(4.0);
            for (i, &w) in words.iter().enumerate() {
                ui.label(
                    RichText::new(format!(
                        "{lbl} @ 0x{:08x} = 0x{w:08x} ({w})  bin {}",
                        addr + i as u32 * 4,
                        bin_groups(w, 32)
                    ))
                    .monospace()
                    .color(p.clk),
                );
            }
        }
    });
}

fn sources_pane(ui: &mut egui::Ui, sh: &Shared, st: &mut St, fw_dir: Option<&Path>) {
    let p = sh.pal;
    let Some(root) = fw_dir else {
        card(ui, &p, "Исходники прошивки", |ui| {
            para(ui, &p, "Папка прошивки не найдена. Укажите путь к STM32H743 в Настройках.");
        });
        return;
    };

    let mut open_req: Option<(String, Option<usize>)> = None;

    ui.horizontal_top(|ui| {
        // Левая панель: Файлы / Функции + дерево папок
        ui.vertical(|ui| {
            ui.set_width(270.0);
            card(ui, &p, "", |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut st.tree_mode, TreeMode::Files, "Файлы");
                    ui.selectable_value(&mut st.tree_mode, TreeMode::Functions, "Функции");
                    if ui.small_button("⟳").on_hover_text("Пересканировать исходники с диска").clicked()
                    {
                        st.rescan(root);
                    }
                });
                ui.add(line_edit(&mut st.query).desired_width(240.0).hint_text(if st.tree_mode == TreeMode::Files {
                    "Имя файла или путь"
                } else {
                    "Имя C-функции"
                }));
                ui.add_space(4.0);
                let q = st.query.trim().to_ascii_lowercase();
                egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                    ui.spacing_mut().interact_size.y = 0.0;
                    match st.tree_mode {
                        TreeMode::Files => {
                            if !q.is_empty() {
                                for f in &st.all_files {
                                    if f.to_ascii_lowercase().contains(&q)
                                        && ui.selectable_label(false, RichText::new(f).monospace().size(11.5)).clicked()
                                    {
                                        open_req = Some((f.clone(), None));
                                    }
                                }
                            } else {
                                draw_folder(ui, &st.tree, &mut open_req, 0);
                            }
                        }
                        TreeMode::Functions => {
                            for f in st.funcs.iter().take(300) {
                                if !q.is_empty() && !f.name.to_ascii_lowercase().contains(&q) {
                                    continue;
                                }
                                if ui
                                    .selectable_label(
                                        false,
                                        RichText::new(format!("{}  ({}:{})", f.name, short_name(&f.rel), f.line))
                                            .monospace()
                                            .size(11.5),
                                    )
                                    .clicked()
                                {
                                    open_req = Some((f.rel.clone(), Some(f.line)));
                                }
                            }
                        }
                    }
                });
            });
        });

        // Правая панель: вкладки файлов + просмотр кода + «Открыть в редакторе»
        ui.vertical(|ui| {
            card(ui, &p, "", |ui| {
                let mut close_idx: Option<usize> = None;
                ui.horizontal_wrapped(|ui| {
                    if ui.small_button("К останову").on_hover_text("Перейти к app_step_10ms()").clicked()
                    {
                        open_req = Some((
                            "app/app_main.c".into(),
                            editor::find_line(&root.join("app/app_main.c"), "app_step_10ms("),
                        ));
                    }
                    for (i, tab) in st.tabs.iter().enumerate() {
                        let active = st.active_tab == Some(i);
                        egui::Frame::new()
                            .fill(if active { mix(p.accent, 22.0, p.panel) } else { p.panel2 })
                            .stroke(egui::Stroke::new(1.0, if active { p.accent } else { p.line }))
                            .corner_radius(6)
                            .inner_margin(egui::Margin::symmetric(6, 2))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    if ui
                                        .selectable_label(active, RichText::new(short_name(&tab.rel)).small())
                                        .clicked()
                                    {
                                        st.active_tab = Some(i);
                                    }
                                    if ui.small_button("×").clicked() {
                                        close_idx = Some(i);
                                    }
                                });
                            });
                    }
                    if let Some(tab) = st.active_tab.and_then(|i| st.tabs.get(i)) {
                        if ui.small_button("Открыть в редакторе").clicked() {
                            sh.act(Act::OpenEditor(tab.rel.clone(), tab.highlight.map(|n| n.to_string())));
                        }
                    }
                });

                if let Some(ci) = close_idx {
                    st.tabs.remove(ci);
                    st.active_tab =
                        if st.tabs.is_empty() { None } else { Some(ci.saturating_sub(1).min(st.tabs.len() - 1)) };
                }

                if let Some(tab) = st.active_tab.and_then(|i| st.tabs.get_mut(i)) {
                    ui.label(RichText::new(&tab.rel).monospace().size(11.5).color(p.muted));
                    ui.separator();
                    if let Some(err) = &tab.err {
                        ui.label(RichText::new(err).color(p.err));
                    } else {
                        let scroll = std::mem::take(&mut tab.scroll);
                        let rel_copy = tab.rel.clone();
                        egui::ScrollArea::both().auto_shrink([false, false]).max_height(355.0).show(ui, |ui| {
                            ui.spacing_mut().interact_size.y = 0.0;
                            ui.spacing_mut().item_spacing.y = 3.0;
                            for (idx, line) in tab.lines.iter().enumerate() {
                                let ln = idx + 1;
                                let hl = tab.highlight == Some(ln);
                                let resp = ui
                                    .horizontal(|ui| {
                                        if hl {
                                            let r = ui.available_rect_before_wrap();
                                            ui.painter().rect_filled(
                                                egui::Rect::from_min_size(
                                                    r.min,
                                                    egui::vec2(r.width().max(500.0), 17.0),
                                                ),
                                                2.0,
                                                mix(p.accent, 20.0, p.panel),
                                            );
                                        }
                                        ui.label(
                                            RichText::new(format!("{ln:4}")).monospace().size(11.5).color(if hl {
                                                p.accent
                                            } else {
                                                p.muted
                                            }),
                                        );
                                        let lresp = ui.add(
                                            egui::Label::new(RichText::new(line).monospace().size(11.5).color(if hl {
                                                p.fg
                                            } else {
                                                p.fg2
                                            }))
                                            .sense(egui::Sense::click()),
                                        );
                                        if lresp.clicked() {
                                            tab.highlight = Some(ln);
                                        }
                                        if lresp.double_clicked() {
                                            sh.act(Act::OpenEditor(rel_copy.clone(), Some(ln.to_string())));
                                        }
                                    })
                                    .response;
                                if scroll && hl {
                                    resp.scroll_to_me(Some(egui::Align::Center));
                                }
                            }
                        });
                    }
                } else {
                    hint(ui, &p, "Выберите файл или функцию в дереве слева.");
                }
            });
        });
    });

    if let Some((rel, line)) = open_req {
        st.open_tab(root, &rel, line);
    }
}

fn draw_folder(ui: &mut egui::Ui, node: &FolderNode, open: &mut Option<(String, Option<usize>)>, depth: usize) {
    for (name, sub) in &node.folders {
        let open_default = depth == 0 && name == "app";
        egui::CollapsingHeader::new(name).default_open(open_default).show(ui, |ui| {
            draw_folder(ui, sub, open, depth + 1);
        });
    }
    for rel in &node.files {
        if ui.selectable_label(false, RichText::new(short_name(rel)).monospace().size(11.5)).clicked() {
            *open = Some((rel.clone(), None));
        }
    }
}

fn registers_pane(ui: &mut egui::Ui, sh: &Shared, st: &St) {
    let p = sh.pal;
    let Some(s) = &sh.st.swd else {
        card(ui, &p, "Регистры и стек", |ui| {
            para(ui, &p, "Подключите ST-Link или запустите «Симулятор» выше, чтобы увидеть регистры Cortex-M7 и периферии STM32H743.");
        });
        return;
    };

    ui.columns(2, |cols| {
        card(&mut cols[0], &p, "Регистры ядра Cortex-M7", |ui| {
            if s.core_regs.is_empty() {
                hint(ui, &p, "Нажмите «Пауза F6», чтобы прочитать регистры ядра (PC, LR, SP, R0..R12).");
            } else {
                egui::Grid::new("core_regs").striped(true).num_columns(3).spacing([14.0, 4.0]).show(ui, |ui| {
                    for (name, val) in &s.core_regs {
                        let changed = st.prev_regs.iter().find(|r| &r.0 == name).is_some_and(|r| r.1 != *val);
                        ui.label(RichText::new(name).monospace().strong().color(if changed {
                            p.warn
                        } else {
                            p.accent
                        }));
                        ui.label(RichText::new(format!("0x{val:08x}")).monospace().color(if changed {
                            p.warn
                        } else {
                            p.fg
                        }));
                        ui.label(RichText::new(format!("{val}")).monospace().size(11.5).color(p.muted));
                        ui.end_row();
                    }
                });
            }
        });

        let pr = s.chip.unwrap_or(sh.cfg.board).profile();
        card(&mut cols[1], &p, &format!("Периферия {} и разбор", pr.chip), |ui| {
            egui::Grid::new("per_regs").striped(true).num_columns(3).spacing([10.0, 4.0]).show(ui, |ui| {
                for (name, addr, val) in &s.regs {
                    ui.label(RichText::new(name).small().color(p.fg2));
                    ui.label(RichText::new(format!("0x{addr:08x}")).monospace().size(11.5).color(p.muted));
                    ui.label(
                        RichText::new(val.map(|v| format!("0x{v:08x}")).unwrap_or("—".into())).monospace().size(11.5),
                    );
                    ui.end_row();
                }
            });
            ui.add_space(6.0);
            let get = |a: u32| s.regs.iter().find(|r| r.1 == a).and_then(|r| r.2);
            if let Some(rsr) = get(pr.reset_reg.1) {
                ui.label(RichText::new(format!("Причина сброса ({}):", pr.reset_reg.0)).strong());
                let reasons = pr.reset_reasons(rsr);
                if reasons.is_empty() {
                    ui.label("флагов нет");
                } else {
                    for x in reasons {
                        ui.label(format!("• {x}"));
                    }
                }
            }
            if let Some(b) = get(pr.odr('B')).filter(|_| !pr.project) {
                for (name, port, bit) in pr.leds.iter().filter(|l| l.1 == 'B') {
                    let _ = port;
                    ui.label(format!("{name} = {}", if (b >> bit) & 1 == 1 { "горит" } else { "погашен" }));
                }
            }
            if let Some(c) = get(pr.idr('C')).filter(|_| !pr.project) {
                ui.label(format!("B1 USER (PC13) = {}", if (c >> 13) & 1 == 1 { "нажата" } else { "отпущена" }));
            }
            if let Some(g) = get(reg::GPIOG_IDR).filter(|_| pr.project) {
                ui.label(format!("PG14 = {} → {}", (g >> 14) & 1, if (g >> 14) & 1 == 0 { "БУ" } else { "БЗ" }));
            }
            if let Some(f) = get(reg::GPIOF_ODR).filter(|_| pr.project) {
                ui.label(RichText::new(format!("шина PF: {}", bin_groups(f & 0xFFFF, 16))).monospace().size(11.5));
            }
        });
    });
}

fn disasm_pane(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    let Some(s) = &sh.st.swd else {
        card(ui, &p, "Дизассемблер и консоль OpenOCD", |ui| {
            para(ui, &p, "Подключите ST-Link или «Симулятор» выше.");
        });
        return;
    };

    card(ui, &p, "Дизассемблер вокруг PC", |ui| {
        if let Some((img, pc)) = sh
            .st
            .image
            .as_ref()
            .filter(|_| super::image::matched(sh) && s.state == "halted")
            .zip(s.core_regs.iter().find(|r| r.0 == "pc").map(|r| r.1))
            .filter(|(img, pc)| img.lines.contains_key(pc))
        {
            for (a, (asm, _)) in img.lines.range(pc.saturating_sub(12)..).take(18) {
                ui.colored_label(if *a == pc { p.warn } else { p.fg }, format!("0x{a:08X}  {asm}"));
            }
        } else if s.disasm.is_empty() {
            hint(ui, &p, "Нажмите «Пауза F6», чтобы получить дизассемблер вокруг текущего PC.");
        } else {
            for line in &s.disasm {
                let hl = line.contains("<-- PC");
                ui.label(RichText::new(line).monospace().size(11.5).color(if hl { p.warn } else { p.fg2 }));
            }
        }
    });

    ui.add_space(6.0);
    card(ui, &p, "Консоль OpenOCD (TCL)", |ui| {
        ui.horizontal(|ui| {
            let resp = ui.add(
                line_edit(&mut st.console_input)
                    .desired_width(380.0)
                    .hint_text("например: targets, reg pc, mdw 0x580244d0"),
            );
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.button("Выполнить").clicked() || enter) && !st.console_input.trim().is_empty() {
                let cmd = std::mem::take(&mut st.console_input);
                sh.job(Job::SwdEval(cmd));
            }
        });
        egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
            for l in &s.console {
                ui.label(RichText::new(l).monospace().size(11.5).color(p.fg2));
            }
            if !s.log.is_empty() {
                ui.separator();
                for l in &s.log {
                    ui.label(RichText::new(l).monospace().size(11.5).color(p.muted));
                }
            }
        });
    });
}

fn short_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

fn parse_addr(s: &str) -> Option<u32> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).ok()
    } else {
        t.parse::<u32>().ok()
    }
}

fn resolve_mem_target(pr: &crate::core::boards::Profile, s: &str) -> Option<(String, u32)> {
    let t = s.trim();
    if let Some(a) = parse_addr(t) {
        return Some((format!("0x{a:08x}"), a));
    }
    let up = t.to_ascii_uppercase();
    // GPIOx_ODR / GPIOx_IDR любого порта A..K выбранной платы
    if let Some(rest) = up.strip_prefix("GPIO") {
        let mut it = rest.chars();
        if let (Some(port @ 'A'..='K'), Some('_')) = (it.next(), it.next()) {
            match it.as_str() {
                "ODR" => return Some((up.clone(), pr.odr(port))),
                "IDR" => return Some((up.clone(), pr.idr(port))),
                _ => {}
            }
        }
    }
    let table: &[(&str, u32)] = &[
        ("DBGMCU_IDCODE", pr.idcode_addr),
        (pr.reset_reg.0, pr.reset_reg.1),
        ("SCB_ICSR", 0xE000_ED04),
        ("SCB_VTOR", 0xE000_ED08),
        ("SCB_CFSR", 0xE000_ED28),
        ("SCB_HFSR", 0xE000_ED2C),
        ("SCB_MMFAR", 0xE000_ED34),
        ("SCB_BFAR", 0xE000_ED38),
    ];
    table.iter().find(|(n, _)| *n == up).map(|(n, a)| ((*n).to_string(), *a))
}
