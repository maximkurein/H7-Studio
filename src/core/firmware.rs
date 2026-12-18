//! Поиск исходников прошивки для сборки студии и горячей пересборки платы.
//!
//! Прошивка бывает двух видов: C (`app/app_main.c`, версия в `app/common/version.h`) и Rust
//! (`rust/<вариант>/Cargo.toml`, версия — `FW_VERSION` в `src/main.rs` или `package.version`).
//! В одной папке могут быть оба (ветка `exp/rust`). Файл подключается и в `build.rs`,
//! поэтому здесь только `std`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Вид прошивки.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Kind {
    #[default]
    C,
    RustSuperloop,
    RustAsync,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::C, Kind::RustSuperloop, Kind::RustAsync];

    /// Имя для настроек и `H7_FW_KIND`: `c`, `rust-superloop`, `rust-async`.
    pub fn id(self) -> &'static str {
        match self {
            Kind::C => "c",
            Kind::RustSuperloop => "rust-superloop",
            Kind::RustAsync => "rust-async",
        }
    }
    pub fn parse(s: &str) -> Option<Kind> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "c" => Some(Kind::C),
            "rust-superloop" | "superloop" => Some(Kind::RustSuperloop),
            "rust-async" | "async" | "embassy" => Some(Kind::RustAsync),
            _ => None,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Kind::C => "C (CubeMX)",
            Kind::RustSuperloop => "Rust · суперцикл",
            Kind::RustAsync => "Rust · Embassy",
        }
    }
    pub fn is_rust(self) -> bool {
        self != Kind::C
    }
    /// Папка варианта внутри `rust/`.
    pub fn variant(self) -> Option<&'static str> {
        match self {
            Kind::C => None,
            Kind::RustSuperloop => Some("superloop"),
            Kind::RustAsync => Some("async"),
        }
    }
    /// Корень крейта варианта относительно папки прошивки.
    pub fn crate_dir(self) -> Option<String> {
        self.variant().map(|v| format!("rust/{v}"))
    }
    /// Главный исходник, относительно папки прошивки.
    pub fn main_file(self) -> &'static str {
        match self {
            Kind::C => "app/app_main.c",
            Kind::RustSuperloop => "rust/superloop/src/main.rs",
            Kind::RustAsync => "rust/async/src/main.rs",
        }
    }
    /// ELF по умолчанию относительно папки прошивки (для C — пусто: путь задаёт make/CubeIDE).
    pub fn default_elf(self) -> Option<String> {
        self.variant().map(|v| format!("rust/{v}/target/thumbv7em-none-eabihf/release/ugctl-{v}"))
    }
    /// Главный исходник в конкретной папке: у C-проекта CubeMX с Makefile — `Core/Src/main.c`.
    pub fn main_in(self, fw_dir: &Path) -> String {
        if self == Kind::C && make_target(fw_dir).is_some() {
            return "Core/Src/main.c".into();
        }
        self.main_file().into()
    }
    /// ELF в конкретной папке прошивки: имя пакета из `Cargo.toml` (у F767ZI — `f767-superloop`,
    /// `f767-async`), иначе `default_elf`. У C-проекта с Makefile — `build/<TARGET>.elf`.
    pub fn elf_in(self, fw_dir: &Path) -> Option<String> {
        if self == Kind::C {
            return make_target(fw_dir).map(|t| format!("build/{t}.elf"));
        }
        let dir = self.crate_dir()?;
        let name = fs::read_to_string(fw_dir.join(&dir).join("Cargo.toml")).ok().and_then(|s| {
            s.lines().find_map(|l| {
                let (k, v) = l.split_once('=')?;
                (k.trim() == "name").then(|| v.trim().trim_matches('"').to_string())
            })
        });
        match name {
            Some(n) => Some(format!("{dir}/target/thumbv7em-none-eabihf/release/{n}")),
            None => self.default_elf(),
        }
    }
    /// Есть ли в этой прошивке TCP-обмен nanopb (и мост UGCTL поверх него).
    pub fn has_exchange(self) -> bool {
        self == Kind::C
    }
}

pub struct Source {
    pub path: PathBuf,
    /// Версия C-прошивки (`UGCTL_FW_VERSION_STR`).
    pub version: Option<[u32; 3]>,
    /// Какие виды прошивки есть в папке.
    pub kinds: Vec<Kind>,
    version_mtime: Option<SystemTime>,
}

impl Source {
    pub fn has(&self, kind: Kind) -> bool {
        self.kinds.contains(&kind)
    }

    /// Версия выбранного вида строкой: `1.1.1` для C, `0.1.0-rust-superloop` для Rust.
    pub fn version_of(&self, kind: Kind) -> Option<String> {
        if !self.has(kind) {
            return None;
        }
        match kind {
            Kind::C => self.version.map(|[a, b, c]| format!("{a}.{b}.{c}")),
            _ => rust_version(&self.path, kind),
        }
    }

    pub fn open(path: PathBuf) -> Option<Self> {
        let app = path.join("app");
        let mut kinds: Vec<Kind> =
            Kind::ALL.into_iter().filter(|k| k.is_rust() && path.join(k.crate_dir().unwrap()).join("Cargo.toml").is_file()).collect();
        // проект БУ/БЗ (app/) или обычный проект CubeIDE (Core/Src/main.c) — оба на C
        if app.join("app_main.c").is_file() || path.join("Core/Src/main.c").is_file() {
            kinds.insert(0, Kind::C);
        }
        if kinds.is_empty() {
            return None;
        }
        let header = app.join("common/version.h");
        let version = fs::read_to_string(&header).ok().and_then(|s| {
            let value = s.lines().find_map(|line| {
                let mut words = line.split_whitespace();
                (words.next()? == "#define" && words.next()? == "UGCTL_FW_VERSION_STR").then(|| words.next()).flatten()
            })?;
            let mut parts = value.trim_matches('"').split('.');
            let version = [parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?];
            parts.next().is_none().then_some(version)
        });
        let version_mtime =
            fs::metadata(&header).or_else(|_| fs::metadata(app.join("app_main.c"))).and_then(|m| m.modified()).ok();
        Some(Self { path, version, kinds, version_mtime })
    }
}

/// Версия Rust-прошивки: `const FW_VERSION: &str = "…"` в `src/main.rs`, иначе `package.version`.
pub fn rust_version(fw_dir: &Path, kind: Kind) -> Option<String> {
    let dir = fw_dir.join(kind.crate_dir()?);
    let quoted = |line: &str| line.split('"').nth(1).map(str::to_string);
    if let Ok(src) = fs::read_to_string(dir.join("src/main.rs")) {
        if let Some(v) = src.lines().find(|l| l.contains("FW_VERSION") && l.contains("const")).and_then(quoted) {
            return Some(v);
        }
    }
    let toml = fs::read_to_string(dir.join("Cargo.toml")).ok()?;
    let mut in_package = false;
    for line in toml.lines().map(str::trim) {
        if line.starts_with('[') {
            in_package = line == "[package]";
        } else if in_package && line.starts_with("version") && line[7..].trim_start().starts_with('=') {
            return quoted(line);
        }
    }
    None
}

/// Последнее изменение исходников выбранного вида (мкс от эпохи): `app/**/*.{c,h}` для C,
/// `rust/<вариант>`, `rust/ugctl-core`, `rust/h7-diag` (`*.rs`, `Cargo.toml`) для Rust.
/// C-проект CubeMX / CubeIDE, который студия собирает сама: `Core/Src/main.c`, своего `app/` нет,
/// в `Makefile` есть `TARGET := имя` (ELF — `build/имя.elf`). Так устроен C + FreeRTOS у F767ZI.
pub fn make_target(fw_dir: &Path) -> Option<String> {
    if !fw_dir.join("Core/Src/main.c").is_file() || fw_dir.join("app/app_main.c").is_file() {
        return None;
    }
    let mk = fs::read_to_string(fw_dir.join("Makefile")).ok()?;
    mk.lines()
        .find_map(|l| {
            let (k, v) = l.split_once(":=").or_else(|| l.split_once('='))?;
            (k.trim() == "TARGET").then(|| v.trim().to_string())
        })
        .filter(|t| !t.is_empty() && !t.contains(['$', ' ', '/']))
}

pub fn latest_src_mtime(fw_dir: &Path, kind: Kind) -> Option<u64> {
    if kind == Kind::C && make_target(fw_dir).is_some() {
        let t = walk(&fw_dir.join("Core"), &["c", "h", "s"])?;
        return u64::try_from(t.duration_since(UNIX_EPOCH).ok()?.as_micros()).ok();
    }
    let Some(variant) = kind.crate_dir() else { return latest_app_mtime(fw_dir) };
    let dirs = [variant, "rust/ugctl-core".into(), "rust/h7-diag".into()];
    let t = dirs.iter().filter_map(|d| walk(&fw_dir.join(d), &["rs", "toml", "x"])).max()?;
    u64::try_from(t.duration_since(UNIX_EPOCH).ok()?.as_micros()).ok()
}

/// Последнее изменение любых Rust-исходников в `rust/` (для дерева файлов SWD).
pub fn latest_rust_mtime(fw_dir: &Path) -> Option<u64> {
    let t = walk(&fw_dir.join("rust"), &["rs", "toml", "x"])?;
    u64::try_from(t.duration_since(UNIX_EPOCH).ok()?.as_micros()).ok()
}

fn walk(dir: &Path, exts: &[&str]) -> Option<SystemTime> {
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let kind = entry.file_type().ok()?;
            if kind.is_dir() {
                (entry.file_name() != "target").then(|| walk(&entry.path(), exts)).flatten()
            } else if entry.path().extension().and_then(|s| s.to_str()).is_some_and(|e| exts.contains(&e)) {
                entry.metadata().ok()?.modified().ok()
            } else {
                None
            }
        })
        .max()
}

/// Поиск папок прошивки с именами `names` (свои у каждой платы).
pub fn discover_named(mut paths: Vec<PathBuf>, anchors: impl IntoIterator<Item = PathBuf>, names: &[&str]) -> Vec<Source> {
    let mut roots: Vec<PathBuf> =
        anchors.into_iter().flat_map(|p| p.ancestors().take(4).map(Path::to_path_buf).collect::<Vec<_>>()).collect();
    if let Some(home) = std::env::home_dir() {
        roots.push(home.join("Project"));
    }
    if cfg!(windows) {
        roots.push(PathBuf::from(r"C:\Project"));
    }
    for root in roots {
        paths.push(root.join("target/h7-firmware"));
        for parent in [&root, &root.join("ProjectSTM"), &root.join("ProjectSTM32")] {
            for name in names {
                paths.push(parent.join(name));
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    let mut resolved = std::collections::HashSet::new();
    let mut sources: Vec<_> = paths
        .into_iter()
        .filter(|p| seen.insert(p.clone()))
        .filter_map(Source::open)
        .filter(|s| resolved.insert(s.path.canonicalize().unwrap_or_else(|_| s.path.clone())))
        .collect();
    sources.sort_by_key(|s| std::cmp::Reverse((s.version, s.version_mtime)));
    sources
}

pub fn latest_app_mtime(fw_dir: &Path) -> Option<u64> {
    let micros = walk(&fw_dir.join("app"), &["c", "h"])?.duration_since(UNIX_EPOCH).ok()?.as_micros();
    u64::try_from(micros).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cubemx_project_with_makefile_builds_in_the_studio() {
        let d = std::env::temp_dir().join(format!("h7-make-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("Core/Src")).unwrap();
        fs::write(d.join("Core/Src/main.c"), "int main(void){}").unwrap();
        assert_eq!(make_target(&d), None, "без Makefile собирает CubeIDE");
        fs::write(d.join("Makefile"), "# x\nTARGET  := f767-freertos\nBUILD := build\n").unwrap();
        assert_eq!(make_target(&d).as_deref(), Some("f767-freertos"));
        assert_eq!(Kind::C.elf_in(&d).as_deref(), Some("build/f767-freertos.elf"));
        assert_eq!(Kind::C.main_in(&d), "Core/Src/main.c");
        assert!(latest_src_mtime(&d, Kind::C).is_some());
        // проект БУ/БЗ (app/) остаётся за CubeIDE и виртуальной платой
        fs::create_dir_all(d.join("app")).unwrap();
        fs::write(d.join("app/app_main.c"), "").unwrap();
        assert_eq!(make_target(&d), None);
        assert_eq!(Kind::C.main_in(&d), "app/app_main.c");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn finds_both_project_layouts_and_sorts_firmware_versions_numerically() {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("h7-firmware-discovery-{}-{stamp}", std::process::id()));
        let older = root.join("ProjectSTM32/H743ZI2");
        let newer = root.join("ProjectSTM/H743ZI2");
        for (path, version) in [(&newer, "1.10.0"), (&older, "1.2.9")] {
            fs::create_dir_all(path.join("app/common")).unwrap();
            fs::write(path.join("app/app_main.c"), "").unwrap();
            fs::write(path.join("app/common/version.h"), format!("#define UGCTL_FW_VERSION_STR \"{version}\"\n"))
                .unwrap();
        }
        let found = discover_named(vec![older.clone()], [root.clone()], &["H743ZI2", "STM32H743"])
            .into_iter()
            .map(|s| s.path)
            .filter(|p| p.starts_with(&root))
            .collect::<Vec<_>>();
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(found, vec![newer, older]);
    }

    #[test]
    fn detects_c_rust_and_both() {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("h7-fw-kinds-{}-{stamp}", std::process::id()));
        let rust_only = root.join("rust-only");
        let both = root.join("both");
        let none = root.join("none");
        for (dir, v) in [(&rust_only, "superloop"), (&both, "superloop"), (&both, "async")] {
            let c = dir.join("rust").join(v);
            fs::create_dir_all(c.join("src")).unwrap();
            fs::write(c.join("Cargo.toml"), "[package]\nname = \"x\"\nversion = \"0.3.1\"\n[dependencies]\nversion = \"9\"\n").unwrap();
        }
        fs::write(both.join("rust/superloop/src/main.rs"), "const FW_VERSION: &str = \"0.1.0-rust-superloop\";\n").unwrap();
        fs::create_dir_all(both.join("app/common")).unwrap();
        fs::write(both.join("app/app_main.c"), "").unwrap();
        fs::write(both.join("app/common/version.h"), "#define UGCTL_FW_VERSION_STR \"1.1.1\"\n").unwrap();
        fs::create_dir_all(&none).unwrap();

        let r = Source::open(rust_only.clone()).unwrap();
        assert_eq!(r.kinds, vec![Kind::RustSuperloop]);
        assert_eq!(r.version_of(Kind::RustSuperloop).as_deref(), Some("0.3.1"));
        assert_eq!(r.version_of(Kind::C), None);
        let b = Source::open(both.clone()).unwrap();
        assert_eq!(b.kinds, Kind::ALL.to_vec());
        assert_eq!(b.version_of(Kind::C).as_deref(), Some("1.1.1"));
        assert_eq!(b.version_of(Kind::RustSuperloop).as_deref(), Some("0.1.0-rust-superloop"));
        assert_eq!(b.version_of(Kind::RustAsync).as_deref(), Some("0.3.1"));
        assert!(Source::open(none).is_none());
        assert!(latest_src_mtime(&both, Kind::RustSuperloop).is_some());
        assert!(latest_src_mtime(&rust_only, Kind::C).is_none());
        fs::remove_dir_all(&root).unwrap();

        for k in Kind::ALL {
            assert_eq!(Kind::parse(k.id()), Some(k));
        }
        assert_eq!(Kind::parse(""), Some(Kind::C));
        assert_eq!(Kind::parse("zig"), None);
        assert_eq!(
            Kind::RustAsync.default_elf().as_deref(),
            Some("rust/async/target/thumbv7em-none-eabihf/release/ugctl-async")
        );
    }

    #[test]
    fn elf_name_comes_from_the_crate() {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("h7-elf-name-{}-{stamp}", std::process::id()));
        fs::create_dir_all(root.join("rust/superloop")).unwrap();
        fs::write(root.join("rust/superloop/Cargo.toml"), "[package]\nname = \"f767-superloop\"\n").unwrap();
        let elf = Kind::RustSuperloop.elf_in(&root);
        let other = Kind::RustAsync.elf_in(&root);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(elf.as_deref(), Some("rust/superloop/target/thumbv7em-none-eabihf/release/f767-superloop"));
        assert_eq!(other, Kind::RustAsync.default_elf());
    }
}
