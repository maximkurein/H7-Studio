//! H7 Studio — отладочная студия общей платы контроллера БУ/БЗ (STM32H743ZIT6 /
//! NUCLEO-H743ZI2): роль по перемычке PG14, устройства и обмен nanopb-TCP, виртуальная
//! плата на настоящем коде прошивки, лог USART3, SWD через OpenOCD, автопроверки START.md.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod canvas;
mod core;
mod fmt;
mod kit;
mod shots;
mod theme;
mod views;
mod widgets;
mod worker;

const ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");

fn main() -> eframe::Result {
    let mut viewport = eframe::egui::ViewportBuilder::default();
    match eframe::icon_data::from_png_bytes(ICON_PNG) {
        Ok(icon) => viewport = viewport.with_icon(icon),
        Err(e) => eprintln!("app icon not loaded: {e}"),
    }
    let options = eframe::NativeOptions {
        viewport: viewport
            .with_title("H7 Studio")
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([1100.0, 680.0]),
        ..Default::default()
    };
    eframe::run_native("H7 Studio", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}
