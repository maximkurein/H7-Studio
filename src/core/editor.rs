//! Поиск папки прошивки, номеров строк в C-исходниках и запуск редактора Zed.

use crate::core::config::Config;
use crate::core::vboard;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

/// Найти корень репозитория прошивки STM32H743 (`app/app_main.c`).
pub fn resolve_fw_dir(cfg: &Config) -> Option<PathBuf> {
    if !cfg.fw_dir.trim().is_empty() {
        let p = PathBuf::from(cfg.fw_dir.trim());
        if p.join("app").join("app_main.c").is_file() {
            return Some(p);
        }
    }
    if let Ok(env_dir) = std::env::var("H7_FW_DIR") {
        if !env_dir.trim().is_empty() {
            let p = PathBuf::from(env_dir.trim());
            if p.join("app").join("app_main.c").is_file() {
                return Some(p);
            }
        }
    }
    if let Some(baked) = vboard::fw_dir() {
        let p = PathBuf::from(baked);
        if p.join("app").join("app_main.c").is_file() {
            return Some(p);
        }
    }
    let mut candidates = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("..").join("ProjectSTM32").join("STM32H743"));
        candidates.push(cwd.join("..").join("H743ZI2"));
        candidates.push(cwd.join("..").join("ProjectSTM").join("H743ZI2"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for up in [dir, dir.parent().unwrap_or(dir), dir.parent().and_then(Path::parent).unwrap_or(dir)] {
                candidates.push(up.join("..").join("ProjectSTM32").join("STM32H743"));
                candidates.push(up.join("..").join("H743ZI2"));
            }
        }
    }
    if cfg!(windows) {
        candidates.push(PathBuf::from(r"C:\Project\ProjectSTM32\STM32H743"));
        candidates.push(PathBuf::from(r"C:\Project\H743ZI2"));
    } else if let Some(home) = dirs::home_dir() {
        candidates.push(home.join("Project").join("ProjectSTM").join("H743ZI2"));
        candidates.push(home.join("Project").join("ProjectSTM32").join("STM32H743"));
    }
    candidates.into_iter().find(|c| c.join("app").join("app_main.c").is_file())
}

/// Найти номер первой строки (1-based), содержащей `needle` в файле `path`.
pub fn find_line(path: &Path, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    text.lines().enumerate().find(|(_, l)| l.contains(needle)).map(|(i, _)| i + 1)
}

/// Максимальный mtime (в секундах Unix) среди всех `.c`/`.h` в `<fw_dir>/app`.
pub fn latest_app_mtime(fw_dir: &Path) -> Option<u64> {
    let mut latest = 0u64;
    fn walk(dir: &Path, latest: &mut u64) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                walk(&p, latest);
            } else if p.extension().and_then(|s| s.to_str()).is_some_and(|e| matches!(e, "c" | "h")) {
                if let Ok(m) = entry.metadata().and_then(|m| m.modified()) {
                    if let Ok(d) = m.duration_since(UNIX_EPOCH) {
                        *latest = (*latest).max(d.as_secs());
                    }
                }
            }
        }
    }
    let app = fw_dir.join("app");
    if !app.is_dir() {
        return None;
    }
    walk(&app, &mut latest);
    (latest > 0).then_some(latest)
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

/// Открыть всю папку прошивки в Zed.
pub fn open_dir_in_zed(dir: &Path, custom_zed: &str) -> Result<String, String> {
    open_in_zed(dir, None, custom_zed)
}
