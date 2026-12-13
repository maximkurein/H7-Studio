//! Поиск папки прошивки, номеров строк в C-исходниках и запуск редактора Zed.

use crate::core::config::Config;
use crate::core::firmware::{self, Source};
use crate::core::vboard;
use std::path::{Path, PathBuf};
use std::process::Command;

pub use firmware::latest_app_mtime;

/// Последнее изменение исходников выбранного в настройках вида прошивки.
pub fn src_mtime(root: &Path, cfg: &Config) -> Option<u64> {
    firmware::latest_src_mtime(root, cfg.kind())
}

pub fn firmware_sources() -> Vec<Source> {
    let paths = std::env::var_os("H7_FW_DIR")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .into_iter()
        .chain(vboard::fw_dir().map(PathBuf::from))
        .collect();
    let anchors = std::env::current_dir()
        .ok()
        .into_iter()
        .chain(std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)));
    firmware::discover(paths, anchors)
}

/// Найти корень репозитория прошивки STM32H743 (`app/app_main.c`).
pub fn resolve_fw_dir(cfg: &Config) -> Option<PathBuf> {
    select_fw_dir(&cfg.fw_dir)
}

pub fn select_fw_dir(manual: &str) -> Option<PathBuf> {
    let manual = manual.trim();
    if manual.is_empty() {
        firmware_sources().into_iter().next().map(|s| s.path)
    } else {
        let path = Path::new(manual);
        let expanded = path.strip_prefix("~").ok().and_then(|rest| dirs::home_dir().map(|home| home.join(rest)));
        Source::open(expanded.unwrap_or_else(|| path.to_path_buf())).map(|s| s.path)
    }
}

/// Найти номер первой строки (1-based), содержащей `needle` в файле `path`.
pub fn find_line(path: &Path, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    text.lines().enumerate().find(|(_, l)| l.contains(needle)).map(|(i, _)| i + 1)
}

fn find_zed(custom: &str) -> Option<PathBuf> {
    let custom = custom.trim();
    if !custom.is_empty() {
        let p = PathBuf::from(custom);
        if p.is_file() {
            return Some(p);
        }
        let found = crate::core::config::find_tool(custom);
        if found.is_file() {
            return Some(found);
        }
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    for name in ["zed", "zed.exe", "zeditor"] {
        let p = crate::core::config::find_tool(name);
        if p.is_file() {
            candidates.push(p);
        }
    }
    if cfg!(windows) {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let l = PathBuf::from(local);
            candidates.push(l.join("Programs").join("Zed").join("bin").join("zed.exe"));
            candidates.push(l.join("Programs").join("Zed").join("Zed.exe"));
            candidates.push(l.join("Zed").join("zed.exe"));
        }
        if let Ok(pf) = std::env::var("ProgramFiles") {
            let p = PathBuf::from(pf);
            candidates.push(p.join("Zed").join("bin").join("zed.exe"));
            candidates.push(p.join("Zed").join("Zed.exe"));
        }
    } else if cfg!(target_os = "macos") {
        candidates.push(PathBuf::from("/Applications/Zed.app/Contents/MacOS/cli"));
        candidates.push(PathBuf::from("/Applications/Zed Preview.app/Contents/MacOS/cli"));
        if let Some(home) = dirs::home_dir() {
            candidates.push(home.join("Applications/Zed.app/Contents/MacOS/cli"));
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

pub fn open_editor(path: &Path, line: Option<usize>, cfg: &Config) -> Result<String, String> {
    if !cfg.use_cursor {
        return open_in_zed(path, line, &cfg.zed_exe);
    }
    if !path.exists() {
        return Err(format!("Файл не найден: {}", path.display()));
    }
    let custom = cfg.cursor_exe.trim();
    let exe = if custom.is_empty() {
        let mut paths = vec![crate::core::config::find_tool("cursor")];
        if cfg!(target_os = "macos") {
            paths.push("/Applications/Cursor.app/Contents/Resources/app/bin/cursor".into());
            if let Some(home) = dirs::home_dir() {
                paths.push(home.join("Applications/Cursor.app/Contents/Resources/app/bin/cursor"));
            }
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            paths.push(PathBuf::from(local).join("Programs/cursor/Cursor.exe"));
        }
        paths.into_iter().find(|p| p.is_file()).ok_or("Укажите команду Cursor в настройках")?
    } else {
        crate::core::config::find_tool(custom)
    };
    let mut cmd = Command::new(exe);
    if let Some(n) = line.filter(|&n| n > 0) {
        cmd.arg("-g").arg(format!("{}:{n}", path.display()));
    } else {
        cmd.arg(path);
    }
    let mut child = cmd.spawn().map_err(|e| format!("Cursor: {e}"))?;
    std::thread::spawn(move || child.wait());
    Ok(format!("Открыто в Cursor: {}", path.display()))
}

/// Открыть файл на указанной строке в Zed (без оболочки); без Zed — в системном редакторе.
pub fn open_in_zed(path: &Path, line: Option<usize>, custom_zed: &str) -> Result<String, String> {
    if !path.exists() {
        return Err(format!("Файл не найден: {}", path.display()));
    }
    let target = match line {
        Some(n) if n > 0 => format!("{}:{n}", path.display()),
        _ => path.display().to_string(),
    };
    if let Some(cli) = find_zed(custom_zed) {
        let mut cmd = Command::new(&cli);
        cmd.arg(&target);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        cmd.spawn()
            .map(|_| format!("Открыто в Zed: {target}"))
            .map_err(|e| format!("Не удалось запустить Zed ({}): {e}", cli.display()))
    } else {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            Command::new("cmd")
                .args(["/C", "start", "", &path.display().to_string()])
                .creation_flags(0x0800_0000)
                .spawn()
                .map(|_| format!("Zed не найден — открыто системным приложением: {}", path.display()))
                .map_err(|e| format!("Не удалось открыть файл: {e}"))
        }
        #[cfg(target_os = "macos")]
        {
            Command::new("open")
                .arg(path)
                .spawn()
                .map(|_| format!("Zed не найден — открыто через open: {}", path.display()))
                .map_err(|e| format!("Не удалось открыть файл: {e}"))
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            Command::new("xdg-open")
                .arg(path)
                .spawn()
                .map(|_| format!("Zed не найден — открыто через xdg-open: {}", path.display()))
                .map_err(|e| format!("Не удалось открыть файл: {e}"))
        }
    }
}
