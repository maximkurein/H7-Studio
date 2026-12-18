//! 1) Виртуальная плата: собрать код прошивки `app/` (кроме порта STM32 HAL) вместе с
//!    `vboard/hal_mock.c`. Папка прошивки: `H7_FW_DIR` или самая свежая найденная версия.
//!    Нет прошивки — студия собирается без виртуальной платы (cfg `no_vboard`).
//! 2) Windows: вшить иконку в exe.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[path = "src/core/firmware.rs"]
#[allow(dead_code)]
mod firmware;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(no_vboard)");
    println!("cargo:rerun-if-env-changed=H7_FW_DIR");
    println!("cargo:rerun-if-env-changed=H7_FW_KIND");
    // Вид прошивки по умолчанию для студии (настройка в config.json важнее). Встроенная
    // виртуальная плата всегда собирается из C app/: Rust-плата грузится как cdylib.
    let kind = env::var("H7_FW_KIND").ok().and_then(|k| firmware::Kind::parse(&k)).unwrap_or_default();
    println!("cargo:rustc-env=H7_FW_KIND={}", kind.id());
    println!("cargo:rerun-if-changed=vboard");
    let fw = fw_dir();
    vboard(fw.as_deref());
    embed_proto(fw.as_deref());
    icon();
}

fn embed_proto(fw: Option<&Path>) {
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let mut proto = String::new();
    let mut opts = String::new();
    if let Some(fw) = fw {
        let p = fw.join("app").join("proto").join("device_control.proto");
        let o = fw.join("app").join("proto").join("device_control.options");
        if p.is_file() {
            println!("cargo:rerun-if-changed={}", p.display());
            proto = fs::read_to_string(&p).unwrap_or_default();
        }
        if o.is_file() {
            println!("cargo:rerun-if-changed={}", o.display());
            opts = fs::read_to_string(&o).unwrap_or_default();
        }
    }
    fs::write(out_dir.join("embedded_device_control.proto"), proto).expect("write embedded proto");
    fs::write(out_dir.join("embedded_device_control.options"), opts).expect("write embedded options");
}

fn fw_dir() -> Option<PathBuf> {
    if let Some(env_dir) = env::var_os("H7_FW_DIR").filter(|v| !v.is_empty()) {
        return firmware::Source::open(PathBuf::from(env_dir)).filter(|s| s.has(firmware::Kind::C)).map(|s| s.path);
    }
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let mut sources = firmware::discover_named(vec![], [manifest], &["H743ZI2", "STM32H743"]);
    sources.retain(|s| s.has(firmware::Kind::C));
    for source in &sources {
        let header = source.path.join("app/common/version.h");
        if header.is_file() {
            println!("cargo:rerun-if-changed={}", header.display());
        }
    }
    sources.into_iter().next().map(|s| s.path)
}

fn c_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            c_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "c") && p.file_name().is_some_and(|n| n != "stm32h7_hal_port.c") {
            out.push(p);
        }
    }
}

fn vboard(fw: Option<&Path>) {
    let Some(fw) = fw else {
        println!("cargo:warning=прошивка H743ZI2 не найдена: студия собрана без встроенной виртуальной платы");
        println!("cargo:rustc-cfg=no_vboard");
        return;
    };
    let app = fw.join("app");
    println!("cargo:rerun-if-changed={}", app.display());
    println!("cargo:rustc-env=H7_FW_DIR={}", fw.display());
    println!("cargo:rustc-env=H7_FW_MTIME={}", firmware::latest_app_mtime(fw).unwrap_or(0));
    let mut files = vec![];
    c_files(&app, &mut files);
    files.sort();
    let mut b = cc::Build::new();
    b.files(&files).file("vboard/hal_mock.c").include(&app).include("vboard").warnings(false);
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        b.flag("/D_CRT_SECURE_NO_WARNINGS").flag("/std:c11");
    } else {
        b.flag("-std=c11");
    }
    b.compile("h7vboard");
}

fn icon() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=assets/icon.png");
    let png = fs::read("assets/icon.png").expect("assets/icon.png");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let ico = out_dir.join("icon.ico");
    fs::write(&ico, png_ico(&png)).expect("write icon.ico");
    let rc = out_dir.join("app.rc");
    let ico_rc = ico.display().to_string().replace('\\', "/");
    fs::write(&rc, format!("1 ICON \"{ico_rc}\"\r\n")).expect("write app.rc");
    embed_resource::compile(&rc, embed_resource::NONE).manifest_optional().expect("embed Windows icon");
}

fn png_ico(png: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(22 + png.len());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&(png.len() as u32).to_le_bytes());
    out.extend_from_slice(&22u32.to_le_bytes());
    out.extend_from_slice(png);
    out
}
