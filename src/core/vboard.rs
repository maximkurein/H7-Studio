//! Виртуальная плата: настоящий код прошивки `app/` (собран в build.rs) поверх модели HAL
//! `vboard/hal_mock.c`. Слушает TCP на 127.0.0.1, как плата на своём порту, поэтому к ней
//! подключаются и студия, и `ugctl-node backend BU stm32 127.0.0.1:<порт>`.

use super::catalog::Role;
use super::firmware::Kind;
use std::ffi::{c_char, c_void, CString};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

pub const DEFAULT_PORT: u16 = 51051;

/// Перемычка виртуальной платы.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Pg14 {
    Low,
    High,
    Bounce,
}

impl Pg14 {
    pub fn code(self) -> u8 {
        match self {
            Pg14::Low => 0,
            Pg14::High => 1,
            Pg14::Bounce => 2,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Pg14::Low => "PG14 = 0 → БУ",
            Pg14::High => "PG14 = 1 → БЗ",
            Pg14::Bounce => "дребезг → UNDEFINED",
        }
    }
    pub fn expect(self) -> Role {
        match self {
            Pg14::Low => Role::Bu,
            Pg14::High => Role::Bz,
            Pg14::Bounce => Role::Undefined,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Snapshot {
    pub tick_ms: u32,
    pub pg14_mode: u8,
    pub leds: [u8; 3],
    pub bus_dir_write: u8,
    pub bus_data_out: u16,
    pub latched: [u16; 16],
    pub strobes: [u32; 16],
    pub last_spi_bus: u8,
    pub last_spi_len: u8,
    pub last_spi_tx: [u8; 16],
    pub spi_le: [u32; 4],
    pub dac_rst_active: u8,
    pub last_uart_rs485_de: u8,
    pub last_uart_tx_len: u8,
    pub last_uart_tx: [u8; 64],
    pub rudat_att_db: f32,
    pub iwdg_kicks: u32,
    pub backup0: u32,
    pub role: u8,
    pub last_role: u8,
    pub jumper: u8,
    pub jumper_state: u8,
    pub raw_level: u8,
    pub high_reads: u8,
    pub block_id: u8,
    pub proto_block_type: u8,
    pub tcp_port: u16,
    pub ip: [u8; 4],
    pub reason: [u8; 64],
}

impl Default for Snapshot {
    fn default() -> Self {
        // SAFETY: plain-old-data, все поля — числа и массивы чисел.
        unsafe { std::mem::zeroed() }
    }
}

impl Snapshot {
    pub fn reason(&self) -> String {
        let end = self.reason.iter().position(|&b| b == 0).unwrap_or(self.reason.len());
        String::from_utf8_lossy(&self.reason[..end]).into_owned()
    }
    pub fn uart_tx(&self) -> &[u8] {
        &self.last_uart_tx[..(self.last_uart_tx_len as usize).min(64)]
    }
    pub fn spi_tx(&self) -> &[u8] {
        &self.last_spi_tx[..(self.last_spi_len as usize).min(16)]
    }
}

#[cfg(not(no_vboard))]
mod ffi {
    use super::Snapshot;
    extern "C" {
        pub fn vb_reset(pg14_mode: u8, now_ms: u32);
        pub fn vb_set_time(now_ms: u32);
        pub fn vb_step_10ms();
        pub fn vb_process_frame(inp: *const u8, in_len: usize, out: *mut u8, cap: usize) -> usize;
        pub fn vb_snapshot(out: *mut Snapshot);
        pub fn vb_take_log(out: *mut u8, cap: usize) -> usize;
        pub fn vb_set_temp_c(c: f32);
        pub fn vb_external_interrupt();
    }
}

const EMBEDDED_VBOARD_H: &str = include_str!("../../vboard/vboard.h");
/// Виртуальная плата для Rust-прошивки (cdylib поверх `rust/ugctl-core`).
const EMBEDDED_RUST_LIB: &str = include_str!("../../vboard/rust/lib.rs");
const EMBEDDED_HAL_MOCK_C: &str = include_str!("../../vboard/hal_mock.c");

pub const AVAILABLE: bool = cfg!(not(no_vboard));

/// Папка прошивки, из которой собрана виртуальная плата.
pub fn fw_dir() -> Option<&'static str> {
    // Без встроенной платы build.rs не задаёт H7_FW_DIR, но option_env! видит и переменную
    // окружения сборки (например, H7_FW_DIR на несуществующую папку).
    if AVAILABLE {
        option_env!("H7_FW_DIR")
    } else {
        None
    }
}

/// Результат горячей пересборки виртуальной платы из исходников `app/`.
#[derive(Clone, Debug)]
pub struct ReloadInfo {
    pub gen: u32,
    pub elapsed_ms: u64,
    pub compiler: String,
    pub built_mtime: u64,
}

static LIVE_GEN: AtomicU32 = AtomicU32::new(0);

struct DynLib {
    handle: *mut c_void,
    path: PathBuf,
}

// SAFETY: хендл библиотеки используется только под мьютексом CORE.
unsafe impl Send for DynLib {}

#[cfg(windows)]
mod os_dl {
    use std::ffi::{c_char, c_void};
    extern "system" {
        pub fn LoadLibraryW(name: *const u16) -> *mut c_void;
        pub fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
        pub fn FreeLibrary(module: *mut c_void) -> i32;
    }
}

#[cfg(unix)]
mod os_dl {
    use std::ffi::{c_char, c_void};
    pub const RTLD_NOW: i32 = 2;
    extern "C" {
        pub fn dlopen(filename: *const c_char, flag: i32) -> *mut c_void;
        pub fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        pub fn dlclose(handle: *mut c_void) -> i32;
    }
}

impl DynLib {
    fn load(path: &Path) -> Result<Self, String> {
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
            let h = unsafe { os_dl::LoadLibraryW(wide.as_ptr()) };
            if h.is_null() {
                return Err(format!("LoadLibraryW не загрузил {}", path.display()));
            }
            Ok(DynLib { handle: h, path: path.to_path_buf() })
        }
        #[cfg(unix)]
        {
            let cpath = CString::new(path.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
            let h = unsafe { os_dl::dlopen(cpath.as_ptr(), os_dl::RTLD_NOW) };
            if h.is_null() {
                return Err(format!("dlopen не загрузил {}", path.display()));
            }
            Ok(DynLib { handle: h, path: path.to_path_buf() })
        }
    }

    unsafe fn sym<T>(&self, name: &str) -> Result<T, String> {
        let cname = CString::new(name).map_err(|e| e.to_string())?;
        #[cfg(windows)]
        let ptr = os_dl::GetProcAddress(self.handle, cname.as_ptr() as *const c_char);
        #[cfg(unix)]
        let ptr = os_dl::dlsym(self.handle, cname.as_ptr() as *const c_char);
        if ptr.is_null() {
            return Err(format!("в библиотеке не найден символ {name}"));
        }
        Ok(std::mem::transmute_copy(&ptr))
    }
}

impl Drop for DynLib {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            #[cfg(windows)]
            unsafe {
                os_dl::FreeLibrary(self.handle);
            }
            #[cfg(unix)]
            unsafe {
                os_dl::dlclose(self.handle);
            }
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

struct Api {
    _lib: Option<DynLib>,
    vb_reset: unsafe extern "C" fn(u8, u32),
    vb_set_time: unsafe extern "C" fn(u32),
    vb_step_10ms: unsafe extern "C" fn(),
    vb_process_frame: unsafe extern "C" fn(*const u8, usize, *mut u8, usize) -> usize,
    vb_snapshot: unsafe extern "C" fn(*mut Snapshot),
    vb_take_log: unsafe extern "C" fn(*mut u8, usize) -> usize,
    vb_set_temp_c: unsafe extern "C" fn(f32),
    vb_external_interrupt: unsafe extern "C" fn(),
    /// Расширение ABI у Rust-платы: байты с VCP (команды прошивке). У C-платы нет.
    vb_uart_rx: Option<unsafe extern "C" fn(*const u8, usize)>,
}

impl Api {
    #[cfg(not(no_vboard))]
    fn builtin() -> Self {
        Api {
            _lib: None,
            vb_reset: ffi::vb_reset,
            vb_set_time: ffi::vb_set_time,
            vb_step_10ms: ffi::vb_step_10ms,
            vb_process_frame: ffi::vb_process_frame,
            vb_snapshot: ffi::vb_snapshot,
            vb_take_log: ffi::vb_take_log,
            vb_set_temp_c: ffi::vb_set_temp_c,
            vb_external_interrupt: ffi::vb_external_interrupt,
            vb_uart_rx: None,
        }
    }

    fn from_lib(lib: DynLib) -> Result<Self, String> {
        // SAFETY: сигнатуры C-функций строго соответствуют vboard/vboard.h.
        unsafe {
            Ok(Api {
                vb_reset: lib.sym("vb_reset")?,
                vb_set_time: lib.sym("vb_set_time")?,
                vb_step_10ms: lib.sym("vb_step_10ms")?,
                vb_process_frame: lib.sym("vb_process_frame")?,
                vb_snapshot: lib.sym("vb_snapshot")?,
                vb_take_log: lib.sym("vb_take_log")?,
                vb_set_temp_c: lib.sym("vb_set_temp_c")?,
                vb_external_interrupt: lib.sym("vb_external_interrupt")?,
                vb_uart_rx: lib.sym("vb_uart_rx").ok(),
                _lib: Some(lib),
            })
        }
    }
}

/// Код прошивки один на процесс (глобальные переменные C): всё идёт через этот замок.
struct Core {
    timing: super::diag::Timing,
    api: Option<Api>,
    t0: Instant,
    log_tail: Vec<u8>,
}

static CORE: Mutex<Option<Core>> = Mutex::new(None);

fn with_core<R>(f: impl FnOnce(&mut Core, &Api) -> R) -> Option<R> {
    let mut g = CORE.lock().unwrap_or_else(|e| e.into_inner());
    let c = g.get_or_insert_with(|| {
        #[cfg(not(no_vboard))]
        let api = Some(Api::builtin());
        #[cfg(no_vboard)]
        let api = None;
        Core { api, t0: Instant::now(), timing: Default::default(), log_tail: vec![] }
    });
    let api_ptr: *const Api = c.api.as_ref()? as *const Api;
    // SAFETY: `api` живёт внутри `c` и не заменяется во время `f`; вызовы C сериализованы мьютексом CORE.
    unsafe {
        ((*api_ptr).vb_set_time)(c.t0.elapsed().as_millis() as u32 + 1000);
        Some(f(c, &*api_ptr))
    }
}

/// Обработать кадр так, как его обработала бы плата.
pub fn process(frame_in: &[u8]) -> Vec<u8> {
    with_core(|_, api| {
        let mut out = vec![0u8; 20 * 1024];
        // SAFETY: буферы живы на время вызова, длины переданы честно.
        let n = unsafe { (api.vb_process_frame)(frame_in.as_ptr(), frame_in.len(), out.as_mut_ptr(), out.len()) };
        out.truncate(n);
        out
    })
    .unwrap_or_default()
}

pub fn snapshot() -> Snapshot {
    let mut s = Snapshot::default();
    let _ = with_core(|_, api| unsafe { (api.vb_snapshot)(&mut s) });
    s
}

/// Строки лога USART3 виртуальной платы, накопленные с прошлого вызова.
pub fn take_log() -> Vec<String> {
    with_core(|c, api| {
        let mut buf = vec![0u8; 16384];
        // SAFETY: буфер жив, cap = его длина.
        let n = unsafe { (api.vb_take_log)(buf.as_mut_ptr(), buf.len()) };
        c.log_tail.extend_from_slice(&buf[..n]);
        let mut lines = vec![];
        while let Some(i) = c.log_tail.iter().position(|&b| b == b'\n') {
            let l: Vec<u8> = c.log_tail.drain(..=i).collect();
            let s = String::from_utf8_lossy(&l).trim_end().to_string();
            if !s.is_empty() {
                lines.push(s);
            }
        }
        lines
    })
    .unwrap_or_default()
}

pub fn set_temp(c: f32) {
    let _ = with_core(|_, api| unsafe { (api.vb_set_temp_c)(c) });
}

/// Байты в VCP виртуальной платы. `false` — плата не принимает команды (C-плата).
pub fn uart_rx(bytes: &[u8]) -> bool {
    with_core(|_, api| match api.vb_uart_rx {
        // SAFETY: буфер жив на время вызова.
        Some(f) => unsafe {
            f(bytes.as_ptr(), bytes.len());
            true
        },
        None => false,
    })
    .unwrap_or(false)
}

pub fn external_interrupt() {
    let _ = with_core(|_, api| unsafe { (api.vb_external_interrupt)() });
}

/// Перезапуск виртуальной платы с перемычкой `pg14` (backup-регистры сохраняются).
pub fn reset(pg14: Pg14) {
    let _ = with_core(|c, api| unsafe {
        c.timing = Default::default();
        (api.vb_reset)(pg14.code(), c.t0.elapsed().as_millis() as u32 + 1000)
    });
}

fn step() {
    let _ = with_core(|c, api| {
        let start = Instant::now();
        // SAFETY: with_core holds the lock throughout the C call.
        unsafe { (api.vb_step_10ms)() };
        c.timing.record(start, start.elapsed().as_micros().min(u32::MAX as u128) as u32);
    });
}

pub fn timings() -> Vec<(u32, u32)> {
    CORE.lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|c| c.timing.points.iter().copied().collect())
        .unwrap_or_default()
}

fn collect_c_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_c_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "c") && p.file_name().is_some_and(|n| n != "stm32h7_hal_port.c") {
            out.push(p);
        }
    }
}

/// Пересобрать `app/` прошивки в динамическую библиотеку и горячо подменить виртуальную плату
/// без перезапуска H7 Studio и без остановки TCP-сервера.
pub fn rebuild_live(fw_dir: &Path, pg14: Pg14) -> Result<ReloadInfo, String> {
    let t0 = Instant::now();
    let app_dir = fw_dir.join("app");
    if !app_dir.join("app_main.c").is_file() {
        return Err(format!("В {} не найден app/app_main.c", fw_dir.display()));
    }
    let mut sources = Vec::new();
    collect_c_files(&app_dir, &mut sources);
    sources.sort();
    if sources.is_empty() {
        return Err("В папке app/ не найдено .c файлов".into());
    }

    let stage = std::env::temp_dir().join(format!("h7-studio-vboard-live-{}", std::process::id()));
    let obj_dir = stage.join("obj");
    std::fs::create_dir_all(&obj_dir).map_err(|e| format!("mkdir {}: {e}", obj_dir.display()))?;
    let vboard_h = stage.join("vboard.h");
    let hal_mock_c = stage.join("hal_mock.c");
    std::fs::write(&vboard_h, EMBEDDED_VBOARD_H).map_err(|e| e.to_string())?;
    std::fs::write(&hal_mock_c, EMBEDDED_HAL_MOCK_C).map_err(|e| e.to_string())?;
    sources.push(hal_mock_c);

    let next_gen = LIVE_GEN.load(Ordering::Relaxed) + 1;
    let stamp = std::time::SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let ext = if cfg!(windows) {
        "dll"
    } else if cfg!(target_os = "macos") {
        "dylib"
    } else {
        "so"
    };
    let out_lib = stage.join(format!("h7vboard_live_{next_gen}_{stamp}.{ext}"));

    let built_mtime = crate::core::editor::latest_app_mtime(fw_dir).unwrap_or(0);
    let compiler = compile_shared_lib(&app_dir, &stage, &obj_dir, &sources, &out_lib)?;

    if crate::core::editor::latest_app_mtime(fw_dir) != Some(built_mtime) {
        return Err("Исходники изменились во время сборки. Повторите сборку.".into());
    }
    install(&out_lib, pg14)?;
    LIVE_GEN.store(next_gen, Ordering::Relaxed);
    Ok(ReloadInfo { gen: next_gen, elapsed_ms: t0.elapsed().as_millis() as u64, compiler, built_mtime })
}

/// Загрузить собранную библиотеку платы и подменить ею текущую (TCP-сервер не трогаем).
fn install(out_lib: &Path, pg14: Pg14) -> Result<(), String> {
    let dyn_lib = DynLib::load(out_lib)?;
    let new_api = Api::from_lib(dyn_lib)?;

    {
        let mut g = CORE.lock().unwrap_or_else(|e| e.into_inner());
        let c = g.get_or_insert_with(|| Core {
            api: None,
            t0: Instant::now(),
            timing: Default::default(),
            log_tail: vec![],
        });
        c.api = Some(new_api);
        c.log_tail.clear();
        c.timing = Default::default();
        if let Some(api) = c.api.as_ref() {
            unsafe {
                (api.vb_reset)(pg14.code(), c.t0.elapsed().as_millis() as u32 + 1000);
            }
        }
    }
    Ok(())
}

/// Пересборка для выбранного вида прошивки: C — `app/` через cc, Rust — `rust/ugctl-core`
/// через cargo (cdylib с тем же ABI `vb_*`).
pub fn rebuild_live_kind(fw_dir: &Path, kind: Kind, pg14: Pg14) -> Result<ReloadInfo, String> {
    if kind.is_rust() {
        rebuild_live_rust(fw_dir, kind, pg14)
    } else {
        rebuild_live(fw_dir, pg14)
    }
}

pub fn cargo_bin() -> PathBuf {
    if let Some(c) = std::env::var_os("CARGO").map(PathBuf::from).filter(|p| p.is_file()) {
        return c;
    }
    let home = dirs::home_dir().map(|h| h.join(".cargo/bin").join(if cfg!(windows) { "cargo.exe" } else { "cargo" }));
    home.filter(|p| p.is_file()).unwrap_or_else(|| crate::core::config::find_tool("cargo"))
}

/// Собрать Rust-плату: временный крейт cdylib с path-зависимостью на `<fw>/rust/ugctl-core`.
/// Папка сборки постоянная для пары (прошивка, вид), поэтому повторная сборка инкрементальная.
pub fn rebuild_live_rust(fw_dir: &Path, kind: Kind, pg14: Pg14) -> Result<ReloadInfo, String> {
    let t0 = Instant::now();
    let core_dir = fw_dir.join("rust/ugctl-core");
    if !core_dir.join("Cargo.toml").is_file() {
        return Err(format!(
            "В {} нет rust/ugctl-core: виртуальная плата для Rust собирается из общего ядра прошивки (ветка exp/rust)",
            fw_dir.display()
        ));
    }
    let version = super::firmware::rust_version(fw_dir, kind).unwrap_or_else(|| "0.0.0-rust".into());
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        fw_dir.hash(&mut h);
        h.finish()
    };
    let stage = std::env::temp_dir().join(format!("h7-studio-vboard-rust-{key:016x}"));
    std::fs::create_dir_all(stage.join("src")).map_err(|e| format!("mkdir {}: {e}", stage.display()))?;
    let core_path_raw = core_dir.canonicalize().unwrap_or(core_dir).to_string_lossy().replace('\\', "/");
    let core_path = core_path_raw.strip_prefix("//?/").unwrap_or(&core_path_raw);
    let manifest = format!(
        "[package]\nname = \"h7vboard_rust\"\nversion = \"0.1.0\"\nedition = \"2021\"\npublish = false\n\n\
         [lib]\npath = \"src/lib.rs\"\ncrate-type = [\"cdylib\"]\n\n\
         [dependencies]\nugctl-core = {{ path = \"{core_path}\" }}\n\n\
         [profile.release]\nopt-level = 1\ndebug = 0\n\n[workspace]\n"
    );
    let write_if_changed = |path: PathBuf, text: &str| -> Result<(), String> {
        if std::fs::read_to_string(&path).ok().as_deref() != Some(text) {
            std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        Ok(())
    };
    write_if_changed(stage.join("Cargo.toml"), &manifest)?;
    write_if_changed(stage.join("src/lib.rs"), EMBEDDED_RUST_LIB)?;

    let built_mtime = super::firmware::latest_src_mtime(fw_dir, kind).unwrap_or(0);
    let mut cmd = Command::new(cargo_bin());
    cmd.current_dir(&stage)
        .args(["build", "--release", "--offline", "--quiet", "--target-dir"])
        .arg(stage.join("target"))
        .env("H7_VB_FW_VERSION", &version)
        .env("H7_VB_FW_KIND", kind.id());
    for var in ["CARGO_TARGET_DIR", "CARGO_BUILD_TARGET", "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "RUSTC_WRAPPER"] {
        cmd.env_remove(var);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().map_err(|e| format!("cargo: {e}"))?;
    if !out.status.success() {
        return Err(format!("Ошибка сборки cargo (Rust-плата):\n{}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    if super::firmware::latest_src_mtime(fw_dir, kind) != Some(built_mtime) {
        return Err("Исходники изменились во время сборки. Повторите сборку.".into());
    }
    let (prefix, ext) = if cfg!(windows) {
        ("", "dll")
    } else if cfg!(target_os = "macos") {
        ("lib", "dylib")
    } else {
        ("lib", "so")
    };
    let built = stage.join("target/release").join(format!("{prefix}h7vboard_rust.{ext}"));
    let next_gen = LIVE_GEN.load(Ordering::Relaxed) + 1;
    let stamp = std::time::SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    // Копия под новым именем: dlopen кэширует по пути, а DynLib удаляет файл при выгрузке.
    let live = stage.join(format!("h7vboard_rust_live_{next_gen}_{stamp}.{ext}"));
    std::fs::copy(&built, &live).map_err(|e| format!("{}: {e}", built.display()))?;
    install(&live, pg14)?;
    LIVE_GEN.store(next_gen, Ordering::Relaxed);
    Ok(ReloadInfo {
        gen: next_gen,
        elapsed_ms: t0.elapsed().as_millis() as u64,
        compiler: format!("cargo · Rust {version}"),
        built_mtime,
    })
}

fn compile_shared_lib(
    app_dir: &Path,
    stage: &Path,
    obj_dir: &Path,
    sources: &[PathBuf],
    out_lib: &Path,
) -> Result<String, String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let vcvars_candidates = [
            r"C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat",
            r"C:\Program Files\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat",
            r"C:\Program Files\Microsoft Visual Studio\2022\Professional\VC\Auxiliary\Build\vcvars64.bat",
            r"C:\Program Files\Microsoft Visual Studio\2022\Enterprise\VC\Auxiliary\Build\vcvars64.bat",
        ];
        if let Some(vcvars) = vcvars_candidates.iter().find(|p| Path::new(p).is_file()) {
            let rsp_path = stage.join("compile_dll.rsp");
            let mut lines = vec![
                "/nologo".to_string(),
                "/LD".to_string(),
                "/std:c11".to_string(),
                "/O2".to_string(),
                "/W3".to_string(),
                "/DH7_VBOARD_DLL".to_string(),
                "/D_CRT_SECURE_NO_WARNINGS".to_string(),
                format!("/I\"{}\"", app_dir.display()),
                format!("/I\"{}\"", stage.display()),
                format!("/Fo\"{}/\"", obj_dir.display().to_string().replace('\\', "/")),
                format!("/Fe\"{}\"", out_lib.display()),
            ];
            for s in sources {
                lines.push(format!("\"{}\"", s.display()));
            }
            std::fs::write(&rsp_path, lines.join("\r\n")).map_err(|e| e.to_string())?;

            let bat_path = stage.join("build_dll.bat");
            let bat = format!(
                "@echo off\r\ncall \"{vcvars}\" >nul\r\nif errorlevel 1 exit /b %errorlevel%\r\ncl.exe @\"{}\"\r\n",
                rsp_path.display()
            );
            std::fs::write(&bat_path, bat).map_err(|e| e.to_string())?;

            let out = Command::new("cmd.exe")
                .arg("/C")
                .arg(&bat_path)
                .current_dir(stage)
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .map_err(|e| format!("cmd.exe: {e}"))?;
            if !out.status.success() {
                let msg = format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
                return Err(format!("Ошибка компиляции MSVC cl.exe:\n{}", msg.trim()));
            }
            return Ok("MSVC cl.exe".into());
        }

        // Фолбэк: gcc / clang в PATH на Windows
        for cc in ["gcc", "clang"] {
            let tool = crate::core::config::find_tool(cc);
            if tool.is_file() {
                let mut cmd = Command::new(&tool);
                cmd.args(["-shared", "-std=c11", "-O2", "-DH7_VBOARD_DLL"])
                    .arg(format!("-I{}", app_dir.display()))
                    .arg(format!("-I{}", stage.display()))
                    .args(sources)
                    .args(["-lm", "-o"])
                    .arg(out_lib)
                    .creation_flags(CREATE_NO_WINDOW);
                let out = cmd.output().map_err(|e| format!("{cc}: {e}"))?;
                if !out.status.success() {
                    return Err(format!("Ошибка компиляции {cc}:\n{}", String::from_utf8_lossy(&out.stderr).trim()));
                }
                return Ok(cc.into());
            }
        }
        Err("Не найден компилятор C (Visual Studio 2022 cl.exe / gcc / clang) для пересборки виртуальной платы.".into())
    }

    #[cfg(unix)]
    {
        let _ = obj_dir;
        let cc = crate::core::config::find_tool("cc");
        let mut cmd = Command::new(&cc);
        cmd.args(["-shared", "-fPIC", "-std=c11", "-O2", "-DH7_VBOARD_DLL"])
            .arg(format!("-I{}", app_dir.display()))
            .arg(format!("-I{}", stage.display()))
            .args(sources)
            .args(["-lm", "-o"])
            .arg(out_lib);
        let out = cmd.output().map_err(|e| format!("cc: {e}"))?;
        if !out.status.success() {
            return Err(format!("Ошибка компиляции cc:\n{}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok("cc".into())
    }
}

/// События внешних клиентов (ugctl-node / UGCTL), подключённых к виртуальной плате.
#[derive(Clone, Debug)]
pub enum VEvent {
    Connected(String),
    Disconnected(String),
    Frame { peer: String, tag: u8, tx: Vec<u8>, rx: Vec<u8>, ms: f64 },
}

static STUDIO_PEER: Mutex<Option<SocketAddr>> = Mutex::new(None);
static EVENTS: Mutex<Vec<VEvent>> = Mutex::new(Vec::new());

/// Запомнить локальный адрес клиента самой студии, чтобы не дублировать его обмены как внешние.
pub fn set_studio_peer(addr: Option<SocketAddr>) {
    *STUDIO_PEER.lock().unwrap_or_else(|e| e.into_inner()) = addr;
}

fn is_studio_peer(peer: Option<SocketAddr>) -> bool {
    let sp = *STUDIO_PEER.lock().unwrap_or_else(|e| e.into_inner());
    sp.is_some() && sp == peer
}

fn push_event(ev: VEvent) {
    let mut g = EVENTS.lock().unwrap_or_else(|e| e.into_inner());
    if g.len() >= 2000 {
        let drop_n = g.len() - 1500;
        g.drain(..drop_n);
    }
    g.push(ev);
}

pub fn take_events() -> Vec<VEvent> {
    std::mem::take(&mut *EVENTS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Запущенная виртуальная плата: TCP-сервер и задача 10 мс.
/// Прошивка в студии одна на процесс: тесты с виртуальной платой идут по очереди.
#[cfg(test)]
pub static TEST_LOCK: Mutex<()> = Mutex::new(());

pub struct VBoard {
    stop: Arc<AtomicBool>,
    pub port: u16,
    pub pg14: Pg14,
}

impl VBoard {
    pub fn start(port: u16, pg14: Pg14) -> Result<VBoard, String> {
        if with_core(|_, _| ()).is_none() {
            return Err(
                "студия собрана без исходников прошивки: виртуальной платы нет (см. BUILD.md, H7_FW_DIR)".into()
            );
        }
        let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("127.0.0.1:{port}: {e}"))?;
        listener.set_nonblocking(true).ok();
        reset(pg14);
        let stop = Arc::new(AtomicBool::new(false));
        let s1 = stop.clone();
        std::thread::Builder::new()
            .name("vboard-step".into())
            .spawn(move || {
                while !s1.load(Ordering::Relaxed) {
                    step();
                    std::thread::sleep(Duration::from_millis(10));
                }
            })
            .map_err(|e| e.to_string())?;
        let s2 = stop.clone();
        std::thread::Builder::new()
            .name("vboard-tcp".into())
            .spawn(move || {
                while !s2.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((sock, peer)) => {
                            let s3 = s2.clone();
                            std::thread::spawn(move || serve(sock, Some(peer), s3));
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(30)),
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(VBoard { stop, port, pg14 })
    }

    pub fn addr(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }
}

impl Drop for VBoard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Как `ugctl_tcp_server_task`: кадр за кадром; ошибка разбора — закрыть соединение.
fn serve(mut sock: TcpStream, peer: Option<SocketAddr>, stop: Arc<AtomicBool>) {
    sock.set_nonblocking(false).ok();
    sock.set_read_timeout(Some(Duration::from_millis(200))).ok();
    sock.set_nodelay(true).ok();
    let peer_str = peer.map(|a| a.to_string()).unwrap_or_else(|| "внешн".into());
    let mut logged_conn = false;
    while !stop.load(Ordering::Relaxed) {
        let mut hdr = [0u8; super::frame::HEADER];
        match sock.read_exact(&mut hdr) {
            Ok(()) => {}
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
            Err(_) => break,
        }
        let external = !is_studio_peer(peer);
        if external && !logged_conn {
            push_event(VEvent::Connected(peer_str.clone()));
            logged_conn = true;
        }
        let Ok((len, tag)) = super::frame::parse_header(&hdr) else {
            if external {
                push_event(VEvent::Frame {
                    peer: peer_str.clone(),
                    tag: hdr[4],
                    tx: hdr.to_vec(),
                    rx: vec![],
                    ms: 0.0,
                });
            }
            break;
        };
        let mut f = hdr.to_vec();
        f.resize(super::frame::HEADER + len, 0);
        sock.set_read_timeout(Some(Duration::from_secs(2))).ok();
        if sock.read_exact(&mut f[super::frame::HEADER..]).is_err() {
            break;
        }
        sock.set_read_timeout(Some(Duration::from_millis(200))).ok();
        let t0 = Instant::now();
        let out = process(&f);
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        if external {
            push_event(VEvent::Frame { peer: peer_str.clone(), tag, tx: f, rx: out.clone(), ms });
        }
        if out.is_empty() || sock.write_all(&out).is_err() {
            break;
        }
    }
    if logged_conn {
        push_event(VEvent::Disconnected(peer_str));
    }
}

/// Rust-плата через cdylib: нужен `rust/ugctl-core` в папке прошивки (`H7_FW_DIR`,
/// иначе `../H743ZI2`). Без него тест пропускается.
#[cfg(test)]
mod rust_tests {
    use super::*;

    fn rust_fw() -> Option<PathBuf> {
        std::env::var_os("H7_FW_DIR")
            .map(PathBuf::from)
            .into_iter()
            .chain(["../H743ZI2".into()])
            .find(|p| p.join("rust/ugctl-core/Cargo.toml").is_file() && p.join("rust/async/Cargo.toml").is_file())
    }

    #[test]
    fn rust_cdylib_vb_abi() {
        let Some(fw) = rust_fw() else {
            eprintln!("пропуск: нет rust/ugctl-core рядом (H7_FW_DIR)");
            return;
        };
        let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let info = rebuild_live_rust(&fw, Kind::RustAsync, Pg14::High).expect("cargo build Rust-платы");
        assert!(info.compiler.contains("cargo"));
        let log = take_log().join("\n");
        assert!(log.contains("=== UGCTL STM32H743 0.1.0-rust-async ==="), "{log}");
        assert!(log.contains("BOOT: reset_flags=0x"), "{log}");
        assert!(log.contains("ROLE: BZ (pin=PG14 raw=1 reads=16/16 jumper=closed ip=192.168.1.51:50052)"), "{log}");
        let s = snapshot();
        assert_eq!((Role::from_fw(s.role), s.tcp_port, s.ip, s.jumper), (Role::Bz, 50052, [192, 168, 1, 51], 1));
        assert!(s.reason().contains("rust-async"));
        for _ in 0..100 {
            step();
        }
        let s = snapshot();
        assert!(s.iwdg_kicks >= 100);
        assert!(uart_rx(b"v\rs\r"));
        external_interrupt();
        let log = take_log().join("\n");
        assert!(log.contains("VERSION: 0.1.0-rust-async") && log.contains("STAT: uptime="), "{log}");
        assert!(log.contains("STOP: edge PD12=1"), "{log}");
        assert!(process(&[0, 0, 0, 0, 1]).is_empty(), "обмена nanopb в Rust-прошивке нет");

        reset(Pg14::Bounce);
        let s = snapshot();
        assert_eq!((Role::from_fw(s.role), Role::from_fw(s.last_role), s.leds[2]), (Role::Undefined, Role::Bz, 1));
        assert!(take_log().iter().any(|l| l.contains("ROLE: UNDEFINED") && l.contains("reads=8/16")));
        let fw_log: Vec<_> = take_log();
        assert!(fw_log.is_empty());

        // Повторная сборка инкрементальная и снова грузится (горячая подмена).
        let again = rebuild_live_kind(&fw, Kind::RustSuperloop, Pg14::Low).unwrap();
        assert!(again.gen > info.gen);
        assert!(take_log().iter().any(|l| l.contains("0.1.0-rust-superloop") && l.contains("===")));
        assert_eq!(Role::from_fw(snapshot().role), Role::Bu);
        let mut f = crate::core::fwlog::FwInfo::default();
        vboard_reset_and_parse(&mut f);
        assert_eq!(f.role, Some(Role::Bu));
        assert!(f.is_rust());

        // Вернуть C-плату для остальных тестов процесса.
        #[cfg(not(no_vboard))]
        {
            let mut g = CORE.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(c) = g.as_mut() {
                c.api = Some(Api::builtin());
                c.log_tail.clear();
            }
        }
    }

    fn vboard_reset_and_parse(f: &mut crate::core::fwlog::FwInfo) {
        reset(Pg14::Low);
        for l in take_log() {
            f.apply(&l);
        }
    }
}

#[cfg(all(test, not(no_vboard)))]
mod tests {
    use super::*;

    /// Версия прошивки: блок БУ, MAJ.MIN.PATCH, день, месяц, год и CRC16 (номер меняется с прошивкой).
    fn assert_fw_version(rd: &[u8]) {
        assert_eq!(rd.len(), 9, "{rd:02x?}");
        assert_eq!(rd[0], 0x01);
        assert!(rd[1] >= 1, "major {}", rd[1]);
        let crc = crate::core::frame::crc16(&rd[..7]);
        assert_eq!(&rd[7..], &crc.to_le_bytes(), "{rd:02x?}");
    }
    use crate::core::client::{self, Client};
    use crate::core::frame;
    use crate::core::pb;
    use prost::Message;

    /// Один тест на всё: код прошивки — глобальное состояние, параллельно гонять нельзя.
    #[test]
    fn firmware_over_tcp_all_roles() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let vb = VBoard::start(51900, Pg14::Low).unwrap();
        let mut c = Client::connect(&vb.addr(), Duration::from_secs(2)).unwrap();
        set_studio_peer(c.local_addr());
        let _ = take_events();

        let st = client::decode_status(&c.rpc(frame::TAG_GET_BLOCK_STATUS, &[])).unwrap();
        assert_eq!(st.parameters.get("board_role").map(String::as_str), Some("BU"));
        assert_eq!(st.parameters.get("board_kind").map(String::as_str), Some("stm32"));
        // другие тесты могут дописать сюда отключение своих клиентов — смотрим только на свой адрес
        let me = c.local_addr().map(|a| a.to_string()).unwrap_or_default();
        let mine = |e: &VEvent| match e {
            VEvent::Connected(p) | VEvent::Disconnected(p) => *p == me,
            VEvent::Frame { peer, .. } => *peer == me,
        };
        assert!(!take_events().iter().any(mine), "собственный клиент студии не попадает во внешние события");

        let mut ext = Client::connect(&vb.addr(), Duration::from_secs(2)).unwrap();
        let ext_req = pb::CommandRequest {
            block_type: pb::BLOCK_BU,
            device_id: "bu_controller_firmware".into(),
            command_code: pb::CMD_READ,
            payload: None,
        };
        let ext_r = client::decode_command(&ext.rpc(frame::TAG_SEND_COMMAND, &ext_req.encode_to_vec())).unwrap();
        assert_eq!(ext_r.status, 1);
        drop(ext);
        let evs = take_events();
        assert!(evs.iter().any(|e| matches!(e, VEvent::Connected(_))));
        assert!(evs.iter().any(|e| matches!(e, VEvent::Frame { tag, .. } if *tag == frame::TAG_SEND_COMMAND)));

        let req = pb::CommandRequest {
            block_type: pb::BLOCK_BU,
            device_id: "bu_controller_firmware".into(),
            command_code: pb::CMD_READ,
            payload: None,
        };
        let r = client::decode_command(&c.rpc(frame::TAG_SEND_COMMAND, &req.encode_to_vec())).unwrap();
        assert_eq!(r.status, 1);
        assert_fw_version(&r.read_data);

        let devs = client::decode_devices(&c.rpc(frame::TAG_GET_DEVICES, &[])).unwrap();
        assert!(devs.devices.iter().any(|d| d.id == "bu_rfswitch_s1"));

        let w = pb::CommandRequest {
            block_type: pb::BLOCK_BU,
            device_id: "bu_rfswitch_s1".into(),
            command_code: pb::CMD_WRITE,
            payload: Some(pb::Payload::Generic(vec![1])),
        };
        let r = client::decode_command(&c.rpc(frame::TAG_SEND_COMMAND, &w.encode_to_vec())).unwrap();
        assert_eq!(r.status, 1);
        assert_ne!(snapshot().latched[2] & (1 << 6), 0, "S1 → бит 6 банка DD12/DD13 (PG2)");

        reset(Pg14::High);
        let st = client::decode_status(&c.rpc(frame::TAG_GET_BLOCK_STATUS, &[])).unwrap();
        assert_eq!(st.parameters.get("board_role").map(String::as_str), Some("BZ"));
        assert_eq!(st.parameters.get("board_role_last").map(String::as_str), Some("BU"));

        reset(Pg14::Bounce);
        let s = snapshot();
        assert_eq!(Role::from_fw(s.role), Role::Undefined);
        assert_eq!(s.tcp_port, 50059);
        let w = pb::CommandRequest {
            block_type: 0,
            device_id: "bu_rfswitch_s1".into(),
            command_code: pb::CMD_WRITE,
            payload: Some(pb::Payload::Generic(vec![1])),
        };
        let r = client::decode_command(&c.rpc(frame::TAG_SEND_COMMAND, &w.encode_to_vec())).unwrap();
        assert_ne!(r.status, 1, "в UNDEFINED запись запрещена");
        assert!(take_log().iter().any(|l| l.contains("ROLE: UNDEFINED")));

        // Проверка горячей пересборки виртуальной платы в DLL и обработки кадра после подмены
        if let Some(dir) = fw_dir() {
            let info = rebuild_live(Path::new(dir), Pg14::Low).expect("live DLL rebuild must succeed");
            assert!(info.gen >= 1);
            let st_live = client::decode_status(&c.rpc(frame::TAG_GET_BLOCK_STATUS, &[])).unwrap();
            assert_eq!(st_live.parameters.get("board_role").map(String::as_str), Some("BU"));
            let r_live = client::decode_command(&c.rpc(frame::TAG_SEND_COMMAND, &req.encode_to_vec())).unwrap();
            assert_eq!(r_live.status, 1);
            assert_fw_version(&r_live.read_data);
        }
    }
}
