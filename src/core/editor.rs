//! Поиск папки прошивки, номеров строк в исходниках и запуск внешнего редактора
//! (Zed, VS Code, Cursor, TextEdit / Блокнот или своя команда).

use crate::core::boards::BoardId;
use crate::core::config::Config;
use crate::core::editors::{self, Editor, EditorKind};
use crate::core::firmware::{self, Source};
use crate::core::vboard;
use std::path::{Path, PathBuf};
use std::process::Command;

pub use firmware::latest_app_mtime;

/// Последнее изменение исходников выбранного в настройках вида прошивки.
pub fn src_mtime(root: &Path, cfg: &Config) -> Option<u64> {
    firmware::latest_src_mtime(root, cfg.kind())
}

/// Папки прошивки выбранной платы: для H743 ещё `H7_FW_DIR` и встроенная в студию.
pub fn firmware_sources_for(board: BoardId) -> Vec<Source> {
    let paths = if board == BoardId::H743 {
        std::env::var_os("H7_FW_DIR")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .into_iter()
            .chain(vboard::fw_dir().map(PathBuf::from))
            .collect()
    } else {
        vec![]
    };
    let anchors = std::env::current_dir()
        .ok()
        .into_iter()
        .chain(std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)));
    firmware::discover_named(paths, anchors, board.profile().fw_dirs)
}

/// Найти корень репозитория прошивки STM32H743 (`app/app_main.c`).
pub fn resolve_fw_dir(cfg: &Config) -> Option<PathBuf> {
    select_fw_dir_for(cfg.board, &cfg.fw_dir)
}

pub fn select_fw_dir_for(board: BoardId, manual: &str) -> Option<PathBuf> {
    let manual = manual.trim();
    if manual.is_empty() {
        firmware_sources_for(board).into_iter().next().map(|s| s.path)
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

/// Какой редактор выбран: `kind` из меню «Открыть в другом редакторе» или из настроек.
/// Старый config.json с `use_cursor` даёт Cursor.
pub fn chosen(cfg: &Config, kind: Option<EditorKind>) -> Option<Editor> {
    let kind = match kind.unwrap_or(cfg.editor_kind) {
        EditorKind::Auto if cfg.use_cursor => EditorKind::Cursor,
        k => k,
    };
    let custom = |exe: &str, k| {
        let exe = exe.trim();
        (!exe.is_empty()).then(|| Editor { kind: k, exe: crate::core::config::find_tool(exe).to_string_lossy().into_owned(), template: String::new() })
    };
    match kind {
        EditorKind::Zed => find_zed(&cfg.zed_exe).map(|p| Editor { kind, exe: p.to_string_lossy().into_owned(), template: String::new() }),
        EditorKind::Cursor => custom(&cfg.cursor_exe, kind).or_else(|| editors::resolve(kind, "")),
        EditorKind::Auto => {
            let zed = find_zed(&cfg.zed_exe).map(|p| Editor { kind: EditorKind::Zed, exe: p.to_string_lossy().into_owned(), template: String::new() });
            zed.or_else(|| editors::resolve(EditorKind::Auto, ""))
        }
        k => editors::resolve(k, &cfg.editor_cmd),
    }
}

/// Название редактора для кнопок: «Zed», «VS Code» …; `None` — не найден.
pub fn chosen_name(cfg: &Config) -> Option<&'static str> {
    chosen(cfg, None).map(|e| e.kind.label())
}

/// Открыть файл (на строке) или папку в редакторе из настроек.
pub fn open_editor(path: &Path, line: Option<usize>, cfg: &Config) -> Result<String, String> {
    open_with(None, path, line, cfg)
}

/// Открыть в выбранном редакторе; без найденного — Zed, затем системное приложение.
pub fn open_with(kind: Option<EditorKind>, path: &Path, line: Option<usize>, cfg: &Config) -> Result<String, String> {
    if !path.exists() {
        return Err(format!("Файл не найден: {}", path.display()));
    }
    let Some(ed) = chosen(cfg, kind) else {
        let want = kind.unwrap_or(cfg.editor_kind);
        if matches!(want, EditorKind::Auto | EditorKind::Zed) {
            return open_in_zed(path, line, &cfg.zed_exe);
        }
        return Err(format!("{} не найден — укажите путь или команду в Настройках", want.label()));
    };
    let file = path.display().to_string();
    let (exe, args) = match line.filter(|&n| n > 0 && path.is_file()) {
        Some(n) => ed.command(&file, n as u32),
        None => match ed.kind {
            EditorKind::System if cfg!(target_os = "macos") && path.is_file() => ("open".into(), vec!["-a".into(), "TextEdit".into(), file.clone()]),
            EditorKind::System if cfg!(target_os = "macos") => ("open".into(), vec![file.clone()]),
            EditorKind::Custom => ed.command(&file, 1),
            _ => (ed.exe.clone(), vec![file.clone()]),
        },
    };
    let mut cmd = Command::new(crate::core::config::find_tool(&exe));
    cmd.args(&args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let name = ed.kind.label();
    let mut child = cmd.spawn().map_err(|e| format!("Не удалось запустить {name} ({exe}): {e}"))?;
    std::thread::spawn(move || child.wait());
    let at = line.filter(|_| ed.jumps_to_line()).map(|n| format!(":{n}")).unwrap_or_default();
    Ok(format!("Открыто в {name}: {file}{at}"))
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
