pub mod assistant;
pub mod board;
pub mod buses;
pub mod checks;
pub mod code;
pub mod devices;
pub mod exchange;
pub mod log;
pub mod mcu;
pub mod memory;
pub mod overview;
pub mod proto;
pub mod role;
pub mod rtos;
pub mod settings;
pub mod state;
pub mod swd;
pub mod tune;
pub mod image;
pub mod scope;
pub mod trust;

/// Плашка «обмена нет» для Rust-прошивки на экранах обмена, устройств, регулировки и проверок.
/// Возвращает `true`, если показана (обмен недоступен).
pub fn no_exchange(ui: &mut eframe::egui::Ui, p: &crate::theme::Pal, kind: crate::core::firmware::Kind) -> bool {
    use eframe::egui;
    if kind.has_exchange() {
        return false;
    }
    egui::Frame::new().fill(p.warn.gamma_multiply(0.15)).corner_radius(6.0).inner_margin(8.0).show(ui, |ui| {
        ui.label(
            egui::RichText::new(format!(
                "{}: обмена nanopb-TCP и моста UGCTL в этой прошивке пока нет, студия не подключается по TCP. \
                 Работают ELF и SWD, g_h7_diag (экран «Исполнение»), лог USART3 с командами v / r / s и \
                 виртуальная плата из rust/ugctl-core.",
                kind.label()
            ))
            .color(p.fg),
        );
    });
    ui.add_space(6.0);
    true
}
