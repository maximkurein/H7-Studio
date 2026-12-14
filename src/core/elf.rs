//! STM32H743 ELF32. Compare load addresses, display runtime addresses.
//!
//! Работает и для C-ELF (CubeIDE / make, `.isr_vector`), и для Rust-ELF (cortex-m-rt,
//! `.vector_table`): имена Rust раскодируются `rustc-demangle`, строки DWARF в `.rs`
//! привязываются к папке прошивки, код из `~/.cargo/registry` и стандартной библиотеки
//! показывается как внешний (абсолютный путь).
use super::{config::find_tool, firmware::Kind, openocd::OpenOcd};
use object::{read::elf::ProgramHeader, Object, ObjectSection, ObjectSymbol, SymbolKind};
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime},
};

#[derive(Debug)]
pub struct Item {
    /// Имя для людей: для Rust раскодированное и без хэша (`ugctl_superloop::main`).
    pub name: String,
    /// Имя в таблице символов (для Rust — `_ZN…E`), его понимают GDB и OpenOCD.
    pub raw: String,
    pub addr: u32,
    pub size: u32,
    pub code: bool,
}
type Instruction = (String, Option<(String, usize)>);
#[derive(Debug)]
pub struct Image {
    pub root: PathBuf,
    pub path: PathBuf,
    pub stamp: SystemTime,
    pub sections: Vec<Item>,
    pub symbols: Vec<Item>,
    pub vectors: Vec<u32>,
    pub lines: BTreeMap<u32, Instruction>,
    pub flash: Vec<(u32, Vec<u8>)>,
    pub warning: String,
    /// Вид прошивки по путям DWARF (`rust/superloop/…`, `rust/async/…`, иначе C).
    pub kind: Kind,
}

/// Раскодировать имя Rust (`_ZN…E` или `_R…`) без хэша. Остальные имена — как есть.
pub fn demangle(name: &str) -> String {
    match rustc_demangle::try_demangle(name) {
        Ok(d) => format!("{d:#}"),
        Err(_) => name.to_string(),
    }
}
pub fn stamp(p: &Path) -> Option<SystemTime> {
    p.metadata().ok()?.modified().ok()
}
fn tool(name: &str) -> Command {
    let cmd = Command::new(find_tool(&format!("arm-none-eabi-{name}")));
    #[cfg(windows)]
    let cmd = {
        use std::os::windows::process::CommandExt;
        let mut c = cmd;
        c.creation_flags(0x08000000);
        c
    };
    cmd
}
impl Image {
    pub fn load(path: PathBuf, root: &Path) -> Result<Self, String> {
        let before = stamp(&path).ok_or("Проверьте путь к ELF")?;
        let data = std::fs::read(&path).map_err(|e| e.to_string())?;
        let file = object::read::elf::ElfFile32::<object::LittleEndian>::parse(&*data).map_err(|e| e.to_string())?;
        if file.architecture() != object::Architecture::Arm || file.kind() != object::ObjectKind::Executable {
            return Err("Нужен исполняемый ARM ELF32".into());
        }
        let mut flash = vec![];
        for ph in file.elf_program_headers() {
            if ph.p_type(file.endian()) != object::elf::PT_LOAD {
                continue;
            }
            let a = ph.p_paddr(file.endian());
            let bytes = ph.data(file.endian(), &*data).map_err(|_| "Повреждён сегмент ELF")?;
            if !bytes.is_empty() && (0x08000000..0x08200000).contains(&a) {
                if bytes.len() > (0x08200000 - a) as usize {
                    return Err("Сегмент выходит за границы Flash H743".into());
                }
                flash.push((a, bytes.to_vec()));
            }
        }
        let sections = file
            .sections()
            .filter(|s| s.size() > 0 && matches!(s.flags(),object::SectionFlags::Elf{sh_flags} if sh_flags & 2 !=0))
            .map(|s| Item {
                name: s.name().unwrap_or("?").into(),
                raw: s.name().unwrap_or("?").into(),
                addr: s.address() as u32,
                size: s.size() as u32,
                code: s.kind() == object::SectionKind::Text,
            })
            .collect();
        let mut symbols: Vec<_> = file
            .symbols()
            .filter(|s| {
                s.is_definition() && matches!(s.kind(), SymbolKind::Text | SymbolKind::Data | SymbolKind::Unknown)
            })
            .filter_map(|s| {
                let n = s.name().ok()?;
                if n.is_empty() || n.starts_with('$') {
                    return None;
                }
                let code = s.kind() == SymbolKind::Text;
                Some(Item {
                    name: demangle(n),
                    raw: n.into(),
                    addr: s.address() as u32 & if code { !1 } else { !0 },
                    size: s.size() as u32,
                    code,
                })
            })
            .collect();
        symbols.sort_by_key(|s| s.addr);
        let vectors = file
            .section_by_name(".isr_vector")
            .or_else(|| file.section_by_name(".vector_table"))
            .or_else(|| file.section_by_name(".vectors"))
            .and_then(|s| s.data().ok())
            .map(|b| b.chunks_exact(4).take(166).map(|w| u32::from_le_bytes(w.try_into().unwrap())).collect())
            .unwrap_or_default();
        let mut img = Self {
            root: root.to_owned(),
            path,
            stamp: before,
            sections,
            symbols,
            flash,
            vectors,
            lines: BTreeMap::new(),
            warning: String::new(),
            kind: Kind::C,
        };
        match tool("objdump").args(["-d", "-l", "-w"]).arg(&img.path).output() {
            Ok(out) if out.status.success() => img.index(&String::from_utf8_lossy(&out.stdout), root),
            _ => img.warning = "Не удалось запустить arm-none-eabi-objdump".into(),
        }
        img.kind = img.detect_kind();
        if img.warning.is_empty() && img.lines.values().all(|l| l.1.is_none()) {
            img.warning = "Нет привязки к исходникам. Проверьте DWARF (-g) и папку проекта.".into();
        }
        if !img.current() {
            return Err("ELF изменён во время чтения".into());
        }
        Ok(img)
    }
    fn index(&mut self, text: &str, root: &Path) {
        let mut loc = None;
        let mut cache = std::collections::HashMap::new();
        for row in text.lines() {
            let row = row.trim();
            if row.ends_with(">:") || row.starts_with("Disassembly of section") {
                loc = None;
                continue;
            }
            if let Some((a, asm)) = row.split_once(':') {
                if let Ok(pc) = u32::from_str_radix(a, 16) {
                    self.lines.insert(pc, (asm.trim().to_owned(), loc.clone()));
                    continue;
                }
            }
            if let Some((path, line)) = row.rsplit_once(':') {
                if let Some(n) = line.split_whitespace().next().and_then(|v| v.parse::<usize>().ok()) {
                    let rel = cache.entry(path).or_insert_with(|| locate(root, path));
                    loc = rel.clone().map(|file| (file, n));
                }
            }
        }
    }
    /// Rust-вариант определяется по строкам в `rust/<вариант>/src`, иначе C.
    fn detect_kind(&self) -> Kind {
        let mut hits = std::collections::HashMap::new();
        for (file, _) in self.lines.values().filter_map(|l| l.1.as_ref()) {
            if let Some(k) = Kind::ALL.into_iter().find(|k| k.crate_dir().is_some_and(|d| file.starts_with(&format!("{d}/")))) {
                *hits.entry(k).or_insert(0usize) += 1;
            }
        }
        hits.into_iter().max_by_key(|(_, n)| *n).map_or(Kind::C, |(k, _)| k)
    }
    pub fn current(&self) -> bool {
        stamp(&self.path) == Some(self.stamp)
    }
    pub fn stale(&self) -> bool {
        let stamp = self.stamp.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_micros();
        super::firmware::latest_src_mtime(&self.root, self.kind).is_some_and(|t| t as u128 > stamp)
    }
    pub fn location(&self, pc: u32) -> Option<&(String, usize)> {
        self.lines.get(&(pc & !1))?.1.as_ref()
    }
    pub fn line_addr(&self, file: &str, n: usize) -> Option<u32> {
        self.lines
            .iter()
            .find(|(_, (_, loc))| loc.as_ref().is_some_and(|(f, l)| f == file && *l == n))
            .map(|(pc, _)| *pc)
    }
    /// Адрес функции по имени: точное имя (C, раскодированное Rust или `_ZN…`), иначе
    /// единственное совпадение по хвосту пути Rust (`crc16::modbus`). Неоднозначно — `None`.
    pub fn function(&self, name: &str) -> Option<u32> {
        let unique = |mut hits: Box<dyn Iterator<Item = &Item> + '_>| {
            let addr = hits.next()?.addr;
            hits.all(|s| s.addr == addr).then_some(addr)
        };
        let code = || self.symbols.iter().filter(|s| s.code);
        if code().any(|s| s.name == name || s.raw == name) {
            return unique(Box::new(code().filter(move |s| s.name == name || s.raw == name)));
        }
        let tail = format!("::{name}");
        unique(Box::new(code().filter(move |s| s.name.ends_with(&tail))))
    }
    pub fn label(&self, pc: u32) -> &str {
        self.symbols.iter().find(|s| s.code && s.addr == pc & !1).map_or("—", |s| &s.name)
    }
    pub fn compare(&self, mut read: impl FnMut(u32, u32) -> Result<Vec<u32>, String>) -> Result<usize, String> {
        if self.flash.is_empty() {
            return Err("Нет загружаемых сегментов Flash H743".into());
        }
        let mut count = 0;
        for (base, data) in &self.flash {
            for (i, b) in data.chunks(1024).enumerate() {
                let a = base + 1024 * i as u32;
                let skip = (a & 3) as usize;
                let bytes: Vec<_> =
                    read(a & !3, (skip + b.len()).div_ceil(4) as u32)?.into_iter().flat_map(u32::to_le_bytes).collect();
                if let Some(k) = b.iter().enumerate().position(|(k, x)| bytes.get(skip + k) != Some(x)) {
                    return Err(format!("Flash отличается от ELF с 0x{:08X}", a + k as u32));
                }
                count += b.len();
            }
        }
        Ok(count)
    }
}
/// Путь к исходнику для привязки строки: внутри прошивки — относительный (`app/…`,
/// `rust/superloop/src/main.rs`), код крейтов и стандартной библиотеки Rust — абсолютный
/// (его можно открыть в редакторе, но он не часть проекта).
pub fn locate(root: &Path, path: &str) -> Option<String> {
    relative(root, path).or_else(|| external(path))
}

/// Внешний исходник Rust: `~/.cargo/registry/…`, `…/lib/rustlib/src/rust/library/…`,
/// а `/rustc/<хэш>/library/…` переводится в установленный компонент `rust-src`.
pub fn external(path: &str) -> Option<String> {
    let normalized = path.replace('\\', "/");
    if !normalized.ends_with(".rs") {
        return None;
    }
    let file = Path::new(&normalized);
    if file.is_absolute() && file.is_file() && !normalized.starts_with("/rustc/") {
        return Some(normalized);
    }
    let tail = normalized.strip_prefix("/rustc/")?.split_once('/')?.1;
    let toolchains = dirs::home_dir()?.join(".rustup/toolchains");
    std::fs::read_dir(toolchains)
        .ok()?
        .flatten()
        .map(|t| t.path().join("lib/rustlib/src/rust").join(tail))
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().replace('\\', "/"))
}

/// Внешний ли это файл (абсолютный путь из [`external`]).
pub fn is_external(file: &str) -> bool {
    Path::new(file).is_absolute()
}

pub fn relative(root: &Path, path: &str) -> Option<String> {
    let root = root.canonicalize().ok()?;
    let normalized = path.replace('\\', "/");
    let file = Path::new(&normalized);
    let resolve = |p: PathBuf| -> Option<String> {
        let p = p.canonicalize().ok()?;
        p.is_file().then_some(())?;
        Some(p.strip_prefix(&root).ok()?.to_str()?.replace('\\', "/"))
    };
    resolve(root.join(file)).or_else(|| {
        let (_, tail) = normalized.rsplit_once("/app/")?;
        resolve(root.join("app").join(tail))
    })
}

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Over,
    Into,
    Out,
    Stack,
}
pub fn gdb(o: &mut OpenOcd, port: u16, img: &Image, action: Action) -> Result<Vec<String>, String> {
    if port == 0 || o.state() != "halted" {
        return Err("Остановите ядро и включите порт GDB".into());
    }
    let mut cmd = tool("gdb");
    cmd.env("LC_ALL", "C").args([
        "-nx",
        "-nh",
        "-q",
        "-batch",
        "-iex",
        "set auto-load off",
        "-iex",
        "set debuginfod enabled off",
        "-ex",
        "set pagination off",
        "-ex",
        "set print frame-arguments none",
        "-ex",
        "set width 0",
        "-ex",
        &format!("target extended-remote 127.0.0.1:{port}"),
    ]);
    match action {
        Action::Over => cmd.args(["-ex", "next"]),
        Action::Into => cmd.args(["-ex", "step"]),
        Action::Out => cmd.args(["-ex", "finish"]),
        Action::Stack => &mut cmd,
    };
    let mut child = cmd
        .args(["-ex", "bt 24", "-ex", "disconnect", "--se"])
        .arg(&img.path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .spawn()
        .map_err(|e| format!("arm-none-eabi-gdb: {e}"))?;
    let drain = |mut pipe: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut b = String::new();
            let _ = pipe.read_to_string(&mut b);
            b
        })
    };
    let stdout = drain(Box::new(child.stdout.take().unwrap()));
    let stderr = drain(Box::new(child.stderr.take().unwrap()));
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            let out = stdout.join().unwrap_or_default();
            let err = stderr.join().unwrap_or_default();
            let frames: Vec<_> = out.lines().filter(|s| s.starts_with('#')).map(str::to_string).collect();
            if !status.success() || frames.is_empty() {
                return Err(format!("GDB: {}", err.trim()));
            }
            return Ok(frames);
        }
        if start.elapsed() > Duration::from_secs(8) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Таймаут GDB. Проверьте порт и отключите внешний отладчик.".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_is_confined_to_project() {
        let root = Path::new(".");
        assert_eq!(relative(root, "src/worker.rs").as_deref(), Some("src/worker.rs"));
        assert_eq!(relative(root, "../H743ZI2/README.md"), None);
    }

    #[test]
    fn rust_names_and_external_sources() {
        assert_eq!(demangle("_ZN15ugctl_superloop18__cortex_m_rt_main17hf2aba7e4620e3001E"), "ugctl_superloop::__cortex_m_rt_main");
        assert_eq!(demangle("ugctl_crc16_modbus"), "ugctl_crc16_modbus");
        assert_eq!(demangle("Reset"), "Reset");
        let here = std::env::current_dir().unwrap().join("src/core/elf.rs");
        let abs = here.to_string_lossy().to_string();
        let abs_norm = abs.replace('\\', "/");
        assert_eq!(locate(Path::new("."), &abs).as_deref(), Some("src/core/elf.rs"));
        assert_eq!(locate(Path::new("src/views"), &abs).as_deref(), Some(abs_norm.as_str()), "вне корня — внешний");
        assert!(is_external(&abs) && !is_external("app/common/crc16.c"));
        assert_eq!(external("/rustc/0000/library/core/src/does_not_exist.rs"), None);
        assert_eq!(external("/tmp/x.c"), None);
    }

    fn sym(name: &str, addr: u32) -> Item {
        Item { name: demangle(name), raw: name.into(), addr, size: 4, code: true }
    }

    #[test]
    fn function_lookup_by_rust_path() {
        let img = Image {
            root: ".".into(),
            path: "x".into(),
            stamp: SystemTime::UNIX_EPOCH,
            sections: vec![],
            symbols: vec![
                sym("main", 0x100),
                sym("_ZN15ugctl_superloop18__cortex_m_rt_main17hf2aba7e4620e3001E", 0x200),
                sym("_ZN15ugctl_superloop5crc166modbus17h0123456789abcdefE", 0x300),
                sym("_ZN10ugctl_core4Role15from_high_count17h0123456789abcdefE", 0x400),
                sym("_ZN9other_crt4Role15from_high_count17h0123456789abcdefE", 0x500),
            ],
            vectors: vec![],
            lines: BTreeMap::new(),
            flash: vec![],
            warning: String::new(),
            kind: Kind::C,
        };
        assert_eq!(img.function("main"), Some(0x100));
        assert_eq!(img.function("ugctl_superloop::__cortex_m_rt_main"), Some(0x200));
        assert_eq!(img.function("crc16::modbus"), Some(0x300));
        assert_eq!(img.function("_ZN15ugctl_superloop5crc166modbus17h0123456789abcdefE"), Some(0x300));
        assert_eq!(img.function("from_high_count"), None, "два крейта — неоднозначно");
        assert_eq!(img.function("ugctl_core::Role::from_high_count"), Some(0x400));
        assert_eq!(img.label(0x301), "ugctl_superloop::crc16::modbus");
    }

    #[test]
    #[ignore = "sh tests/elf/build.sh before running this test"]
    fn offline_m7() {
        let root = std::env::var_os("H7_FW_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("../H743ZI2"));
        let img = Image::load("target/fixture/offline.elf".into(), &root).unwrap();
        let pc = img.function("ugctl_crc16_modbus").unwrap();
        let (file, line) = img.location(pc | 1).unwrap();
        assert_eq!(file, "app/common/crc16.c");
        assert_eq!(img.line_addr(file, *line), Some(pc));
        println!("0x{pc:08X} → {file}:{line}");
        assert_eq!(img.vectors[1] & !1, img.function("Reset_Handler").unwrap());
        assert_eq!(img.vectors[0], 0x20020000);
        assert!(img.flash.iter().any(|(a, b)| *a == 0x08001000 && b.starts_with(&7u32.to_le_bytes())));
        assert!(img.compare(|_, n| Ok(vec![0; n as usize])).is_err());
        let copied = img
            .compare(|a, n| {
                let mut out = vec![0; n as usize * 4];
                for (base, data) in &img.flash {
                    for (offset, byte) in data.iter().enumerate() {
                        if let Some(i) = (*base + offset as u32).checked_sub(a).and_then(|i| out.get_mut(i as usize)) {
                            *i = *byte;
                        }
                    }
                }
                Ok(out.chunks_exact(4).map(|w| u32::from_le_bytes(w.try_into().unwrap())).collect())
            })
            .unwrap();
        assert_eq!(copied, img.flash.iter().map(|(_, b)| b.len()).sum::<usize>());
        assert!(img.compare(|_, _| Ok(vec![])).is_err());
    }
}

#[cfg(test)]
mod rust_fixture {
    use super::*;

    /// Rust-ELF под thumbv7em-none-eabihf: cortex-m-rt-подобная `.vector_table`, DWARF в `.rs`.
    #[test]
    #[ignore = "sh tests/rust_elf/build.sh before running this test"]
    fn offline_rust_m7() {
        let img = Image::load("target/rust_fixture/thumbv7em-none-eabihf/release/h7-rust-fixture".into(), Path::new("."))
            .unwrap();
        assert!(img.warning.is_empty(), "{}", img.warning);
        let pc = img.function("crc::modbus").unwrap();
        assert_eq!(img.label(pc), "h7_rust_fixture::crc::modbus");
        let (file, line) = img.location(pc | 1).unwrap().clone();
        assert_eq!(file, "tests/rust_elf/src/crc.rs");
        let back = img.line_addr(&file, line).unwrap();
        assert_eq!(img.location(back).map(|l| l.1), Some(line));
        println!("0x{pc:08X} → {file}:{line}");
        let reset = img.function("Reset").unwrap();
        assert_eq!(img.vectors[1] & !1, reset);
        assert_eq!(img.vectors[0], 0x20020000);
        assert!(img.sections.iter().any(|s| s.name == ".vector_table" && s.addr == 0x08000000));
        assert!(img.flash.iter().any(|(_, b)| b.windows(4).any(|w| w == 7u32.to_le_bytes())), ".data во Flash");
        assert!(img.lines.values().filter_map(|l| l.1.as_ref()).any(|(f, _)| f == "tests/rust_elf/src/main.rs"));
        assert!(!img.stale());
    }

    /// Настоящие ELF прототипов из exp/rust, если они собраны (`H7_FW_DIR` — папка прошивки).
    #[test]
    #[ignore = "cargo build --release in rust/superloop and rust/async of the firmware first"]
    fn firmware_rust_elfs() {
        let root = std::env::var_os("H7_FW_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("../H743ZI2"));
        for kind in [Kind::RustSuperloop, Kind::RustAsync] {
            let img = Image::load(root.join(kind.default_elf().unwrap()), &root).unwrap();
            assert_eq!(img.kind, kind);
            assert_eq!(img.vectors[1] & !1, img.function("Reset").unwrap());
            let diag = img.symbols.iter().find(|s| s.name == "g_h7_diag").unwrap();
            assert_eq!((diag.size, diag.code, diag.addr >> 24), (224, false, 0x24));
            let main = kind.main_file();
            let (pc, _) = img.lines.iter().find(|(_, l)| l.1.as_ref().is_some_and(|(f, _)| f == main)).unwrap();
            let (file, line) = img.location(*pc).unwrap();
            assert_eq!(img.location(img.line_addr(file, *line).unwrap()).unwrap().1, *line);
            assert!(img.lines.values().filter_map(|l| l.1.as_ref()).any(|(f, _)| is_external(f) && f.contains(".cargo/registry")));
            println!("{kind:?}: {} символов, {} строк", img.symbols.len(), img.lines.len());
        }
    }
}
