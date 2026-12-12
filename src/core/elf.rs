//! STM32H743 ELF32. Compare load addresses, display runtime addresses.
use super::{config::find_tool, openocd::OpenOcd};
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
    pub name: String,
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
                    name: n.into(),
                    addr: s.address() as u32 & if code { !1 } else { !0 },
                    size: s.size() as u32,
                    code,
                })
            })
            .collect();
        symbols.sort_by_key(|s| s.addr);
        let vectors = file
            .section_by_name(".isr_vector")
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
        };
        match tool("objdump").args(["-d", "-l", "-w"]).arg(&img.path).output() {
            Ok(out) if out.status.success() => img.index(&String::from_utf8_lossy(&out.stdout), root),
            _ => img.warning = "Не удалось запустить arm-none-eabi-objdump".into(),
        }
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
                    let rel = cache.entry(path).or_insert_with(|| relative(root, path));
                    loc = rel.clone().map(|file| (file, n));
                }
            }
        }
    }
    pub fn current(&self) -> bool {
        stamp(&self.path) == Some(self.stamp)
    }
    pub fn stale(&self) -> bool {
        let stamp = self.stamp.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_micros();
        super::editor::latest_app_mtime(&self.root).is_some_and(|t| t as u128 > stamp)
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
    pub fn function(&self, name: &str) -> Option<u32> {
        let mut hits = self.symbols.iter().filter(|s| s.code && s.name == name);
        let addr = hits.next()?.addr;
        hits.next().is_none().then_some(addr)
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
