//! «Подлинность ПО» для NUCLEO-H743ZI2 и учебной NUCLEO-F767ZI: тот же подписанный пакет v1 и та же цепочка, что в Pill Studio
//! (общие `fwtrust.rs` и `trust_view.rs`). Студия не прошивает плату: она проверяет пакет и сверяет
//! Flash по SWD с подписанным образом — «на плате подлинное ПО» или «на плате другое ПО».
use crate::app::Shared;
use crate::fwtrust::{self, Class, Failure, Payload, Spec, VerifiedPackage};
use crate::trust_view;
use crate::worker::Job;
use eframe::egui::{self, RichText};
use std::path::Path;
use std::time::{Duration, Instant};

/// ITCM, DTCM, AXI SRAM, SRAM1–3, SRAM4: где может быть вершина стека.
const RAM: &[(u32, u32)] = &[
    (0x0000_0000, 0x0001_0000),
    (0x2000_0000, 0x2002_0000),
    (0x2400_0000, 0x2408_0000),
    (0x3000_0000, 0x3004_8000),
    (0x3800_0000, 0x3801_0000),
];

pub const H743: Spec = Spec {
    id: "stm32h743zi",
    model: "H743ZI",
    board: "NUCLEO-H743ZI2",
    flash_base: 0x0800_0000,
    flash_size: 2 * 1024 * 1024,
    variants: &["c", "rust-superloop", "rust-async"],
    payload: Payload::Version { ram: RAM },
};

/// ITCM, DTCM, SRAM1, SRAM2 STM32F767.
const RAM_F767: &[(u32, u32)] = &[(0x0000_0000, 0x0000_4000), (0x2000_0000, 0x2008_0000)];

pub const F767: Spec = Spec {
    id: "stm32f767zi",
    model: "F767ZI",
    board: "NUCLEO-F767ZI",
    flash_base: 0x0800_0000,
    flash_size: 2 * 1024 * 1024,
    variants: &["c", "rust-superloop", "rust-async"],
    payload: Payload::Version { ram: RAM_F767 },
};

pub fn spec(board: crate::core::boards::BoardId) -> &'static Spec {
    match board {
        crate::core::boards::BoardId::H743 => &H743,
        crate::core::boards::BoardId::F767 => &F767,
    }
}

type Checked = Result<VerifiedPackage, Failure>;

#[derive(Default)]
pub struct St {
    package: String,
    key: String,
    /// Проверять вариант из настроек (C / Rust) или принять любой из трёх.
    any_variant: bool,
    result: Option<Checked>,
    note: Option<String>,
    watch: Option<Instant>,
    variant: Option<&'static str>,
    auto: bool,
    board: crate::core::boards::BoardId,
}

impl St {
    /// Пути заданы заранее (снимки экрана): проверка при первом показе.
    pub fn seeded(package: &str, key: &str) -> St {
        St { package: package.into(), key: key.into(), auto: true, ..St::default() }
    }

    fn wanted(&self) -> Option<&'static str> {
        if self.any_variant {
            None
        } else {
            self.variant
        }
    }

    fn read(&self) -> Option<Checked> {
        if self.package.trim().is_empty() || self.key.trim().is_empty() {
            return None;
        }
        Some(fwtrust::verify_package(
            Path::new(self.package.trim()),
            Path::new(self.key.trim()),
            spec(self.board),
            self.wanted(),
        ))
    }

    fn verify(&mut self) {
        self.note = None;
        self.result = self.read();
        if self.result.is_none() {
            self.note = Some("Укажите каталог пакета и отдельный доверенный открытый ключ.".into());
        }
        self.watch = Some(Instant::now());
    }

    fn recheck(&mut self) {
        let Some(old) = &self.result else { return };
        let fresh = self.read();
        let same = match (old, &fresh) {
            (Ok(a), Some(Ok(b))) => a.same_artifact(b),
            (Err(a), Some(Err(b))) => a == b,
            _ => false,
        };
        if !same {
            self.note = Some("Файлы пакета или ключа изменились на диске — итог пересчитан.".into());
            self.result = fresh;
        }
    }

    fn verified(&self) -> Option<&VerifiedPackage> {
        self.result.as_ref().and_then(|r| r.as_ref().ok())
    }
}

pub fn show(ui: &mut egui::Ui, sh: &Shared, st: &mut St) {
    let p = sh.pal;
    let kind = sh.cfg.kind();
    if st.variant != Some(kind.id()) || st.board != sh.cfg.board {
        st.variant = Some(kind.id());
        st.board = sh.cfg.board;
        st.result = None;
    }
    if std::mem::take(&mut st.auto) {
        st.verify();
    }
    if let Some(last) = st.watch {
        if last.elapsed() >= Duration::from_secs(1) {
            st.watch = Some(Instant::now());
            st.recheck();
        }
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }
    let swd = sh.st.swd.as_ref();
    let real = swd.is_some_and(|s| !s.sim);
    let on_board = swd
        .and_then(|s| s.signed.as_ref())
        .filter(|(ev, _)| st.verified().is_some_and(|v| v.evidence() == *ev))
        .map(|(_, b)| b);

    crate::kit::title(
        ui,
        &p,
        "Подлинность ПО",
        &format!(
            "{} ({}) · вариант прошивки из настроек: {}",
            sh.cfg.profile().board,
            sh.cfg.profile().chip,
            kind.label()
        ),
    );
    trust_view::help_button(ui, &p);
    ui.add_space(6.0);
    trust_view::package_banner(ui, &p, st.result.as_ref());
    if let Some(b) = on_board {
        ui.add_space(6.0);
        trust_view::board_banner(ui, &p, b);
    }
    ui.add_space(8.0);
    trust_view::chain(ui, &p, st.result.as_ref(), on_board, if real { "«Сверить»" } else { "нет ST-Link" });
    ui.add_space(6.0);
    let class = match (&st.result, on_board) {
        (_, Some(b)) if b.class() != Class::Unknown => Some(b.class()),
        (Some(Ok(_)), _) => Some(Class::Genuine),
        (Some(Err(f)), _) => Some(f.verdict.class()),
        (None, _) => None,
    };
    trust_view::legend(ui, &p, class);
    if let Some(n) = &st.note {
        ui.label(RichText::new(n).color(p.warn));
    }
    ui.add_space(8.0);

    crate::widgets::card(ui, &p, "Пакет и ключ", |ui| {
        ui.label("Каталог пакета (manifest.json, manifest.sig, firmware.bin)");
        let a = ui
            .add(
                crate::widgets::line_edit(&mut st.package)
                    .desired_width(f32::INFINITY)
                    .hint_text("Полный путь к каталогу"),
            )
            .changed();
        ui.label("Доверенный открытый ключ издателя (.sec1, 65 байт) — из отдельного источника");
        let b = ui
            .add(
                crate::widgets::line_edit(&mut st.key)
                    .desired_width(f32::INFINITY)
                    .hint_text("Ключ, полученный не вместе с пакетом"),
            )
            .changed();
        let c = ui
            .checkbox(&mut st.any_variant, "Принять любой вариант (C, Rust · суперцикл, Rust · Embassy)")
            .on_hover_text(
                "Иначе пакет обязан быть того варианта, что выбран в «Настройках»: другой вариант — «ошибочное ПО».",
            )
            .changed();
        if a || b || c {
            st.result = None;
            st.note = None;
            st.watch = None;
        }
        crate::widgets::hint(
            ui,
            &p,
            "Ключ из самого пакета ничего не доказывает: подделку можно подписать её собственным ключом.",
        );
        if crate::widgets::primary(ui, &p, "Проверить пакет").clicked() {
            st.verify();
        }
    });

    crate::widgets::card(ui, &p, "Плата: сверка Flash по SWD", |ui| {
        if !real {
            ui.label(
                RichText::new("Подключите ST-Link на экране «SWD-отладка», чтобы сверить плату с пакетом.")
                    .color(p.muted),
            );
        }
        let ready = real && sh.st.busy.is_none() && st.verified().is_some();
        if ui
            .add_enabled(ready, egui::Button::new(RichText::new("Сверить плату с пакетом").strong()))
            .on_hover_text("Только чтение: перед сверкой файлы перечитываются и проверяются заново, затем Flash по SWD сравнивается с подписанным образом байт в байт.")
            .clicked()
        {
            // Файлы перечитываются: сверяем ровно то, что проверено сейчас.
            match (st.verified().cloned(), st.read()) {
                (Some(v), Some(Ok(fresh))) if v.same_artifact(&fresh) => {
                    sh.job(Job::VerifySigned(v.base(), v.image(), v.evidence()));
                }
                (_, fresh) => {
                    st.result = fresh;
                    st.note = Some("Пакет изменился после проверки — итог пересчитан, сверка не запущена.".into());
                }
            }
        }
        crate::widgets::hint(
            ui,
            &p,
            "H7 Studio не прошивает плату. Прошейте пакет своим инструментом (STM32CubeProgrammer, OpenOCD: \
             program firmware.bin 0x08000000 verify reset) и затем сверьте здесь.",
        );
    });
    trust_view::dev_note(ui, &p);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_screen_renders_and_spec_fits_h743() {
        for b in crate::core::boards::BoardId::ALL {
            let pr = b.profile();
            let flash = pr.mem.iter().find(|r| r.start == 0x0800_0000).unwrap();
            assert_eq!(spec(b).flash_size, flash.size_kb * 1024);
            assert_eq!(spec(b).board, pr.board);
            for (lo, hi) in match spec(b).payload {
                Payload::Version { ram } => ram,
                _ => unreachable!(),
            } {
                assert!(pr.in_memory(*lo, 4) && pr.in_memory(hi - 4, 4), "{}: RAM 0x{lo:08X}", pr.short);
            }
        }
        let mut st = St::default();
        st.verify();
        assert!(st.result.is_none() && st.note.is_some());
        st.package = "/nonexistent".into();
        st.key = "/nonexistent.sec1".into();
        st.verify();
        assert!(matches!(&st.result, Some(Err(f)) if f.verdict == fwtrust::Verdict::Input));
    }
}
