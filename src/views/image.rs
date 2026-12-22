use crate::{
    app::{Act, Shared},
    core::{editor, elf::Image},
    worker::Job,
};
use eframe::egui;
use std::path::PathBuf;

pub fn matched(sh: &Shared) -> bool {
    !sh.st.stale
        && sh.st.image.is_some()
        && sh.st.swd.as_ref().is_some_and(|s| !s.sim && matches!(s.verified, Some(Ok(_))))
}
pub fn bar(ui: &mut egui::Ui, sh: &Shared) {
    let id = egui::Id::new("elf_path");
    let mut path = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| {
        // Подсказка из настроек: ELF выбранного вида (у Rust — target/…/ugctl-<вариант>).
        editor::resolve_fw_dir(&sh.cfg)
            .and_then(|root| sh.cfg.elf_for(&root))
            .filter(|p| p.is_file())
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    });
    if let Some(p) = ui.input(|i| {
        i.raw.dropped_files.iter().find_map(|f| f.path.clone().filter(|p| p.extension().is_some_and(|x| x == "elf")))
    }) {
        path = p.display().to_string();
    }
    let idle = sh.st.busy.is_none();
    let real = sh.st.swd.as_ref().is_some_and(|s| !s.sim);
    ui.horizontal_wrapped(|ui| {
        ui.label("ELF");
        ui.add(crate::widgets::line_edit(&mut path).desired_width(325.).hint_text("Перетащите .elf или вставьте путь"));
        if ui.add_enabled(idle && !path.trim().is_empty(), egui::Button::new("Загрузить")).clicked() {
            let root = editor::resolve_fw_dir(&sh.cfg).unwrap_or_default();
            let file = PathBuf::from(path.trim().trim_matches('"'));
            sh.job(Job::Image(Some((if file.is_absolute() { file } else { root.join(file) }, root))));
        }
        if let Some(img) = &sh.st.image {
            if ui.small_button("×").on_hover_text("Выгрузить ELF").clicked() {
                sh.job(Job::Image(None))
            }
            ui.label(img.path.file_name().unwrap_or_default().to_string_lossy())
                .on_hover_text(img.path.display().to_string());
            if ui.add_enabled(idle && real, egui::Button::new("Сверить Flash")).clicked() {
                sh.job(Job::Verify)
            }
            match sh.st.swd.as_ref().and_then(|s| s.verified.as_ref()) {
                Some(Ok(n)) => ui.colored_label(sh.pal.ok, format!("Flash = локальный ELF · {n} Б")).on_hover_text(
                    "Сборка разработчика: подпись не проверялась. Подлинность — экран «Подлинность ПО».",
                ),
                Some(Err(e)) => ui.colored_label(sh.pal.err, e),
                None => ui.colored_label(sh.pal.muted, "Flash не сверена"),
            };
            if sh.st.stale {
                ui.colored_label(
                    sh.pal.warn,
                    if img.kind.is_rust() {
                        "исходники rust/ новее ELF — cargo build --release"
                    } else {
                        "app/ новее ELF"
                    },
                );
            }
            if img.kind.is_rust() {
                ui.colored_label(sh.pal.muted, img.kind.label());
            }
            if !img.warning.is_empty() {
                ui.colored_label(sh.pal.warn, &img.warning);
            }
        }
        if let Some(e) = &sh.st.image_error {
            ui.colored_label(sh.pal.err, e);
        }
    });
    ui.data_mut(|d| d.insert_temp(id, path));
}

fn address(ui: &mut egui::Ui, sh: &Shared, img: &Image, addr: u32) {
    let text = format!("0x{addr:08X}");
    if let Some((file, n)) = img.location(addr) {
        let ext =
            if crate::core::elf::is_external(file) { " · внешний код (крейт или core)" } else { "" };
        if ui.link(text).on_hover_text(format!("{file}:{n}{ext}")).clicked() {
            sh.act(Act::OpenCode(file.clone(), Some(n.to_string())))
        }
    } else {
        ui.monospace(text);
    }
}

pub fn map(ui: &mut egui::Ui, sh: &Shared, img: &Image, filter: &mut String) {
    ui.label("ELF · адреса при исполнении");
    for r in sh.cfg.profile().mem {
        let end = r.start + r.size_kb * 1024;
        let size: u32 = img
            .sections
            .iter()
            .map(|s| s.addr.saturating_add(s.size).min(end).saturating_sub(s.addr.max(r.start)))
            .sum();
        if size == 0 {
            continue;
        }
        ui.add(
            egui::ProgressBar::new(size as f32 / (r.size_kb * 1024) as f32)
                .text(format!("{} · 0x{:08X} · {size} Б / {} КБ", r.name, r.start, r.size_kb)),
        );
    }
    ui.collapsing("Секции и буферы", |ui| {
        for s in &img.sections {
            let r = sh.cfg.profile().mem.iter().find(|r| (r.start..r.start + r.size_kb * 1024).contains(&s.addr));
            ui.monospace(format!(
                "0x{:08X}  {:>8} Б  {:20} {}",
                s.addr,
                s.size,
                s.name,
                r.map_or("вне карты", |r| r.name)
            ));
        }
    });
    ui.horizontal(|ui| {
        ui.label(format!("Символы · {}", img.symbols.len()));
        ui.add(crate::widgets::line_edit(filter).hint_text("функция, переменная, ETH…"));
    });
    let q = filter.to_lowercase();
    let hits: Vec<_> = img.symbols.iter().filter(|s| q.is_empty() || s.name.to_lowercase().contains(&q)).collect();
    egui::ScrollArea::vertical().id_salt("symbol_list").max_height(330.).show_rows(ui, 19., hits.len(), |ui, range| {
        for n in range {
            let s = hits[n];
            ui.horizontal(|ui| {
                address(ui, sh, img, s.addr);
                ui.monospace(format!("{:>7} Б   {}   {}", s.size, if s.code { "код" } else { "симв." }, s.name));
            });
        }
    });
}
pub fn vectors(ui: &mut egui::Ui, sh: &Shared) {
    let img = sh.st.image.as_deref();
    let live = sh.st.swd.as_ref().and_then(|s| s.vectors.as_ref());
    if ui
        .add_enabled(
            sh.st.busy.is_none() && sh.st.swd.as_ref().is_some_and(|s| !s.sim),
            egui::Button::new("Прочитать VTOR и векторы по SWD"),
        )
        .clicked()
    {
        sh.job(Job::Vectors)
    }
    let words = img.map_or(&[][..], |i| i.vectors.as_slice());
    if let Some((base, _)) = live {
        ui.label(format!("Снимок VTOR = 0x{base:08X}"));
    }
    let count = words.len().max(live.map_or(0, |(_, l)| l.len()));
    if count == 0 {
        ui.label("Нет таблицы векторов. Откройте ELF с .isr_vector или прочитайте VTOR.");
        return;
    }
    egui::Grid::new("actual_vectors").striped(true).show(ui, |ui| {
        for h in ["IRQ", "Вектор", "ELF", "SWD", "Символ ELF"] {
            ui.strong(h);
        }
        ui.end_row();
        for n in 0..count {
            let val = words.get(n).copied();
            let got = live.and_then(|(_, v)| v.get(n)).copied();
            ui.monospace((n as i32 - 16).to_string());
            ui.label(sh.cfg.profile().vectors.iter().find(|v| v.offset as usize == n * 4).map_or("—", |v| v.name));
            if let (Some(i), Some(a)) = (img, val) {
                address(ui, sh, i, a)
            } else {
                ui.label("—");
            }
            let changed = val.is_some() && got.is_some() && val != got;
            ui.colored_label(
                if changed { sh.pal.warn } else { sh.pal.fg },
                got.map_or("—".into(), |x| format!("0x{x:08X}")),
            );
            ui.label(if n == 0 { "MSP" } else { img.zip(val).map_or("—", |(i, a)| i.label(a)) });
            ui.end_row();
        }
    });
}
pub fn boot(ui: &mut egui::Ui, sh: &Shared, img: &Image) {
    ui.label("Статический маршрут по ELF. Стрелки показывают ожидаемый порядок, исполнение не измерено.");
    for (n, title) in ["Начальный MSP", "Сброс"].iter().enumerate() {
        if let Some(a) = img.vectors.get(n) {
            ui.horizontal(|ui| {
                ui.strong(*title);
                address(ui, sh, img, *a);
                ui.label(img.label(*a));
            });
        }
    }
    for name in [
        "SystemInit",
        "__libc_init_array",
        "main",
        "app_init_before_kernel",
        "app_main",
        "ugctl_rtos_start",
        "vTaskStartScheduler",
    ] {
        if let Some(a) = img.function(name) {
            ui.horizontal(|ui| {
                ui.label("↓");
                address(ui, sh, img, a);
                ui.strong(name);
            });
        }
    }
    ui.label("До main стартовый код обычно копирует .data из Flash в RAM и обнуляет .bss. Точный порядок задаёт реализация Reset_Handler.");
}
