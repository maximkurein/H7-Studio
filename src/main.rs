//! H7 Studio — отладочная студия общей платы контроллера БУ/БЗ (STM32H743ZIT6 /
//! NUCLEO-H743ZI2): роль по перемычке PG14, устройства и обмен nanopb-TCP, виртуальная
//! плата на настоящем коде прошивки, лог USART3, SWD через OpenOCD, автопроверки START.md.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod canvas;
mod core;
mod fmt;
mod fwtrust;
mod icons;
mod kit;
mod shots;
mod theme;
mod trust_view;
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
        #[cfg(windows)]
        wgpu_options: windows_graphics(),
        ..Default::default()
    };
    let result = eframe::run_native("H7 Studio", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))));
    #[cfg(all(windows, not(debug_assertions)))]
    if let Err(error) = &result {
        show_startup_error(error);
    }
    result
}

#[cfg(windows)]
fn windows_graphics() -> eframe::egui_wgpu::WgpuConfiguration {
    use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup, WgpuSetupCreateNew};

    let mut setup = WgpuSetupCreateNew::default();
    setup.instance_descriptor.backends = wgpu::Backends::DX12;
    WgpuConfiguration { wgpu_setup: WgpuSetup::CreateNew(setup), ..Default::default() }
}

#[cfg(all(windows, not(debug_assertions)))]
fn show_startup_error(error: &eframe::Error) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

    let title: Vec<_> = "H7 Studio\0".encode_utf16().collect();
    let message: Vec<_> = format!("Не удалось запустить H7 Studio.\n\n{error}\0").encode_utf16().collect();
    // Both UTF-16 strings remain valid and NUL-terminated for the duration of the call.
    unsafe { MessageBoxW(std::ptr::null_mut(), message.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR) };
}
