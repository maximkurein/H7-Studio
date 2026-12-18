//! Поток ввода-вывода: TCP к плате, виртуальная плата, лог USART3, OpenOCD.
//! UI ставит `Job` и читает копию `State`; сам UI никогда не ждёт сеть или порт.

use crate::core::bridge::{self, Bridge};
use crate::core::catalog::{self, reg, Role};
use crate::core::client::{self, Client, Exchange};
use crate::core::frame::{self, ReadData};
use crate::core::openocd::{OcdConfig, OpenOcd};
use crate::core::pb::{self, DeviceNode, GetBlockStatusResponse};
use crate::core::scope::Point;
use crate::core::serial::LogPort;
use crate::core::session::Session;
use crate::core::vboard::{self, Pg14, Snapshot, VBoard, VEvent};
use crate::core::{elf, node};
use eframe::egui;
use prost::Message;
use std::collections::VecDeque;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Ok,
    Info,
    Warn,
    Err,
}

#[derive(Clone, Debug)]
pub struct Txn {
    pub t: f64,
    pub tag: u8,
    pub what: String,
    pub tx: Vec<u8>,
    pub rx: Vec<u8>,
    pub ms: f64,
    pub result: String,
    pub ok: bool,
    pub external: bool,
    /// Расхождение с виртуальной платой (режим сверки).
    pub diff: Option<String>,
}

#[derive(Clone, Debug)]
pub struct CmdResult {
    pub device: String,
    pub cmd: i32,
    pub status: i32,
    pub message: String,
    pub read_data: Vec<u8>,
    pub decoded: Option<ReadData>,
    pub ms: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogSrc {
    Port,
    Virtual,
    External,
}

#[derive(Clone, Debug)]
pub struct LogLine {
    pub t: f64,
    pub src: LogSrc,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct Check {
    pub step: String,
    pub what: String,
    pub got: String,
    pub ok: Option<bool>,
}

#[derive(Clone, Debug, Default)]
pub struct SwdView {
    pub report: Option<crate::core::diag::Report>,
    pub timing: VecDeque<(u32, u32)>,
    pub verified: Option<Result<usize, String>>,
    pub vectors: Option<(u32, Vec<u32>)>,
    pub frames: Vec<String>,
    pub desc: String,
    pub state: String,
    pub sim: bool,
    pub idcode: Option<u32>,
    /// Какая из двух плат отвечает по SWD (по DBGMCU_IDCODE).
    pub chip: Option<crate::core::boards::BoardId>,
    pub core_regs: Vec<(String, u32)>,
    pub regs: Vec<(String, u32, Option<u32>)>,
    pub breaks: Vec<u32>,
    pub disasm: Vec<String>,
    /// (CFSR, HFSR, MMFAR, BFAR)
    pub faults: Option<(u32, u32, u32, u32)>,
    /// Последнее чтение произвольного адреса/регистра: (метка, адрес, слова).
    pub mem_probe: Option<(String, u32, Vec<u32>)>,
    pub console: Vec<String>,
    pub log: Vec<String>,
    /// Flash, сверенная с проверенным подписанным пакетом: (отпечаток пакета, итог).
    pub signed: Option<([u8; 32], crate::fwtrust::OnBoard)>,
}

/// Качество связи с платой с момента подключения.
#[derive(Clone, Debug, Default)]
pub struct LinkQ {
    pub last_ms: f64,
    pub avg_ms: f64,
    pub max_ms: f64,
    pub ok: u64,
    pub err: u64,
    /// Сколько раз связь восстанавливалась сама.
    pub reconnects: u32,
}

impl LinkQ {
    fn note(&mut self, ms: f64, ok: bool) {
        if ok {
            self.ok += 1;
            self.last_ms = ms;
            self.max_ms = self.max_ms.max(ms);
            self.avg_ms = if self.ok == 1 { ms } else { self.avg_ms * 0.9 + ms * 0.1 };
        } else {
            self.err += 1;
        }
    }
}

/// Автопереподключение после обрыва.
#[derive(Clone, Debug)]
pub struct Reconnect {
    pub addr: String,
    pub attempts: u32,
    pub last_err: String,
}

/// Устройство под наблюдением: последнее значение и история для графика.
#[derive(Clone, Debug)]
pub struct WatchItem {
    pub id: String,
    pub text: String,
    pub value: Option<f64>,
    pub crc_ok: bool,
    pub ok: bool,
    pub t: f64,
    pub ms: f64,
    pub hist: VecDeque<(f64, f64)>,
}

impl WatchItem {
    fn new(id: &str) -> WatchItem {
        WatchItem {
            id: id.to_string(),
            text: "—".into(),
            value: None,
            crc_ok: true,
            ok: false,
            t: 0.0,
            ms: 0.0,
            hist: VecDeque::new(),
        }
    }
}

/// Запись в журнал регулировки: было → задано → прочитано обратно.
#[derive(Clone, Debug)]
pub struct WriteRec {
    pub t: f64,
    pub device: String,
    pub before: Option<f64>,
    pub before_text: String,
    pub requested: String,
    pub requested_v: Option<f64>,
    pub readback: Option<f64>,
    pub readback_text: String,
    pub status: i32,
    pub message: String,
    pub ms: f64,
    /// Кто записал: `None` — студия, `Some(адрес)` — UGCTL через мост.
    pub by: Option<String>,
}

impl WriteRec {
    /// Записалось и прочиталось то, что просили (с точностью до ступени).
    pub fn verified(&self) -> Option<bool> {
        if self.status != 1 {
            return Some(false);
        }
        let (Some(want), Some(got)) = (self.requested_v, self.readback) else { return None };
        let tol = if catalog::kind_of(&self.device) == catalog::Kind::Db {
            catalog::att_spec(&self.device).0 as f64 / 2.0 + 1e-3
        } else {
            0.01
        };
        Some((want - got).abs() <= tol)
    }
}

#[derive(Clone, Debug)]
pub struct Trial {
    pub time: String,
    pub generation: u32,
    pub ms: f64,
    pub temp: f64,
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub trial: Option<Result<Trial, String>>,
    pub points: VecDeque<Arc<Point>>,
    pub image: Option<Arc<elf::Image>>,
    pub image_error: Option<String>,
    pub stale: bool,
    /// Последняя сборка / прошивка настоящей платы: удалась ли, хвост вывода cargo и OpenOCD.
    pub flash_run: Option<(bool, Vec<String>)>,
    /// Адрес, к которому подключены, и подключены ли к виртуальной плате.
    pub link: Option<String>,
    pub link_virtual: bool,
    pub link_role: Option<Role>,
    pub vboard: Option<(u16, Pg14)>,
    pub vsnap: Option<Snapshot>,
    pub vboard_gen: u32,
    pub builds: VecDeque<BuildRun>,
    pub vboard_built_mtime: u64,
    pub vboard_last_build: Option<String>,
    pub vboard_build_err: Option<String>,
    pub status: Option<GetBlockStatusResponse>,
    pub status_err: Option<String>,
    pub status_t: f64,
    pub devices: Vec<DeviceNode>,
    pub last_cmd: Option<CmdResult>,
    pub txns: VecDeque<Txn>,
    pub log: VecDeque<LogLine>,
    pub log_port: Option<String>,
    /// Версия, роль и причина сброса по логу настоящей платы (C и Rust одинаково).
    pub fw_info: crate::core::fwlog::FwInfo,
    /// То же по логу виртуальной платы.
    pub vfw_info: crate::core::fwlog::FwInfo,
    /// Вид прошивки из настроек (C / Rust): от него зависят обмен, трасса и виртуальная плата.
    pub fw_kind: crate::core::firmware::Kind,
    /// Плата, для которой работает поток (подтверждение `Job::Board`).
    pub board: crate::core::boards::BoardId,
    pub swd: Option<SwdView>,
    pub checks: Vec<Check>,
    pub checks_t: Option<f64>,
    pub busy: Option<String>,
    pub toasts: Vec<(Tone, String)>,
    pub rev: u64,
    pub link_q: LinkQ,
    pub reconnect: Option<Reconnect>,
    pub auto_reconnect: bool,
    pub watch: Vec<WatchItem>,
    pub watch_ms: u64,
    pub writes: VecDeque<WriteRec>,
    pub session_dir: Option<String>,
    /// Подсказка по сети компьютера, если плата не находится.
    pub net_hint: Option<String>,
    /// Последние прочитанные значения регулируемых устройств (аттенюаторы, ключи).
    pub known: std::collections::HashMap<String, f64>,
    /// Последний ответ на команду по каждому устройству (для панелей «Процесс» и «Блок»).
    pub reads: std::collections::HashMap<String, CmdResult>,
    /// Мост для UGCTL: адреса, если запущен; ошибка запуска; сколько запросов UGCTL прошло.
    pub bridge: Option<String>,
    pub bridge_err: Option<String>,
    /// Порт моста занят UGCTL Server Node (узел ответил на порту управления).
    pub bridge_node_busy: bool,
    pub bridge_n: u64,
    pub bridge_peer: Option<String>,
    pub bridge_writes: bool,
    /// Последний запрос UGCTL: время (часы сеанса), что, сколько мс от приёма до ответа.
    pub bridge_last: Option<(f64, String, f64)>,
    /// Сколько запросов мост не пустил и последняя причина.
    pub bridge_denied: u64,
    pub bridge_denied_last: Option<String>,
    /// Мост требует токен / пускает только свои сети.
    pub bridge_token: bool,
    pub bridge_private_only: bool,
    /// Плату держит блок узла (код блока), студия к ней не достучалась.
    pub board_busy_node: Option<String>,
    pub compare: bool,
    /// Сколько ответов сверили и сколько разошлись.
    pub compare_n: (u32, u32),
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct BuildRun {
    pub time: String,
    pub root: std::path::PathBuf,
    pub role: String,
    pub result: String,
    pub ok: bool,
    pub checks: Option<(usize, usize)>,
}

fn history_path() -> Option<std::path::PathBuf> {
    if cfg!(test) || std::env::var_os("APP_SHOTS").is_some() {
        return None;
    }
    dirs::config_dir().map(|d| d.join("h7-studio/builds.json"))
}

impl State {
    pub fn virtual_connected(&self) -> bool {
        self.link_virtual
            && self.vboard.is_some_and(|(port, _)| self.link.as_deref() == Some(&format!("127.0.0.1:{port}")))
    }

    /// Роль, которую сообщила плата (`board_role` в GetBlockStatus).
    pub fn board_role(&self) -> Option<Role> {
        self.status.as_ref().and_then(|s| s.parameters.get("board_role")).and_then(|r| Role::from_key(r))
    }
    pub fn param(&self, k: &str) -> Option<&str> {
        self.status.as_ref().and_then(|s| s.parameters.get(k)).map(String::as_str)
    }
}

pub enum Job {
    /// Подключиться к настоящей плате по адресу роли.
    Connect(Role, String),
    /// Запустить виртуальную плату (если не запущена) и подключиться к ней.
    ConnectVirtual {
        port: u16,
        pg14: Pg14,
        fw_dir: String,
    },
    Disconnect,
    VStop,
    /// Перезапуск виртуальной платы с другой перемычкой.
    VReset(Pg14),
    /// Горячая пересборка `app/` в DLL и подмена виртуальной платы без перезапуска студии.
    VRebuild(std::path::PathBuf, Pg14),
    Trial,
    VTest(std::path::PathBuf),
    /// Собрать Rust-вариант cargo и (если `flash`) прошить выбранную плату по SWD:
    /// `program … verify reset`, затем загрузить ELF и сверить Flash.
    BuildFlash { fw_dir: std::path::PathBuf, kind: crate::core::firmware::Kind, elf: std::path::PathBuf, ocd: OcdConfig, flash: bool },
    VTemp(f32),
    VStopSignal,
    Status,
    Devices,
    Command {
        device: String,
        cmd: i32,
        payload: Option<pb::Payload>,
    },
    Raw {
        tag: u8,
        pb: Vec<u8>,
    },
    Checks,
    VRoleTour,
    LogOpen(String),
    LogClose,
    /// Команда прошивке по VCP (`v`, `r`, `s`, `d` у Rust): в порт лога или в виртуальную плату.
    LogSend(String),
    /// Вид прошивки из настроек.
    FwKind(crate::core::firmware::Kind),
    /// Выбрана другая плата: SWD и проверки чипа — по её профилю.
    Board(crate::core::boards::BoardId),
    SwdStart(OcdConfig),
    SwdSim,
    SwdStop,
    SwdCmd(&'static str),
    Image(Option<(std::path::PathBuf, std::path::PathBuf)>),
    Verify,
    /// Сверить Flash платы с проверенным подписанным пакетом: (адрес, байты, отпечаток пакета).
    VerifySigned(u32, std::sync::Arc<[u8]>, [u8; 32]),
    Vectors,
    SourceStep(elf::Action),
    SwdStep,
    SwdBpSet(u32),
    SwdBpClr(u32),
    SwdReadFaults,
    SwdReadMem(String, u32, u32),
    SwdEval(String),
    SwdRead,
    ClearTxns,
    ClearLog,
    Timeout(u64),
    PollMs(u64),
    /// Найти плату: опросить адреса всех ролей и подключиться к той, что ответила.
    Discover(Vec<(Role, String)>),
    AutoReconnect(bool),
    /// Список наблюдаемых устройств (порядок сохраняется).
    WatchSet(Vec<String>),
    WatchMs(u64),
    WatchClear,
    /// Регулировка: READ (было) → WRITE → READ (стало), запись в журнал.
    Adjust {
        device: String,
        payload: pb::Payload,
        requested: String,
        value: Option<f64>,
    },
    ClearWrites,
    /// Писать сеанс в файлы.
    Record(bool),
    /// Адрес и токен порта управления UGCTL Server Node: узел спрашивается только при конфликте.
    NodeCfg(String, String),
    /// Мост для UGCTL: (IP привязки, порты по ролям); `None` — остановить.
    Bridge(Option<(String, Vec<(Role, u16)>)>),
    /// Остановить все блоки узла (он держит порты моста) и запустить мост.
    BridgeTakeOver(String, Vec<(Role, u16)>),
    /// Разрешена ли запись от UGCTL (замок студии и «UGCTL только читает»).
    BridgeWrites(bool),
    /// Кого пускать к мосту (меняется без перезапуска портов).
    BridgeAccess(crate::core::bridge::Access),
    /// Мост не пустил запрос: адрес клиента и причина.
    BridgeDenied(String, String),
    /// Запрос UGCTL, пришедший на мост.
    BridgeCall(bridge::Call),
    /// Остановить блок узла, который держит плату, и подключиться к ней: (блок, роль, адрес платы).
    ReleaseFromNode(String, Role, String),
    /// Сверять ответы настоящей платы с виртуальной.
    Compare(bool),
}

pub struct Worker {
    tx: Sender<Job>,
    st: Arc<Mutex<State>>,
}

impl Worker {
    pub fn spawn(ctx: egui::Context, timeout_ms: u64, poll_ms: u64) -> Worker {
        let (tx, rx) = channel();
        let builds = history_path()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        let st = Arc::new(Mutex::new(State { builds, rev: 1, ..State::default() }));
        let st2 = st.clone();
        let me = tx.clone();
        std::thread::Builder::new()
            .name("worker".into())
            .spawn(move || Io::new(ctx, st2, timeout_ms, poll_ms, me).run(rx))
            .expect("worker thread");
        Worker { tx, st }
    }

    pub fn send(&self, j: Job) {
        let _ = self.tx.send(j);
    }

    /// Копия состояния, если оно поменялось после `rev`; тосты забираются.
    pub fn take(&self, rev: u64) -> Option<State> {
        let mut g = self.st.lock().unwrap_or_else(|e| e.into_inner());
        if g.rev == rev && g.toasts.is_empty() {
            return None;
        }
        let s = g.clone();
        g.toasts.clear();
        Some(s)
    }
}

struct Io {
    /// Выбранная плата (H743 или F767): адреса IDCODE, памяти и регистров.
    board: crate::core::boards::BoardId,
    /// Вид прошивки, из которого собрана загруженная виртуальная плата.
    vboard_kind: crate::core::firmware::Kind,
    fw_kind: crate::core::firmware::Kind,
    ctx: egui::Context,
    st: Arc<Mutex<State>>,
    t0: Instant,
    client: Option<Client>,
    vb: Option<VBoard>,
    vboard_source: Option<(std::path::PathBuf, u64)>,
    log_sink: Arc<Mutex<Vec<String>>>,
    log_port: Option<LogPort>,
    gdb_port: u16,
    ocd: Option<OpenOcd>,
    timeout: Duration,
    poll: Duration,
    last_poll: Instant,
    last_v: Instant,
    last_swd: Instant,
    /// Куда подключаться заново после обрыва: (адрес, виртуальная, роль).
    want: Option<(String, bool, Option<Role>)>,
    auto_rc: bool,
    rc_attempts: u32,
    rc_next: Instant,
    watch: Vec<String>,
    watch_every: Duration,
    last_watch: Instant,
    session: Option<Session>,
    last_flush: Instant,
    /// Обрыв ожидаем (проверка битого кадра): не считать его потерей связи.
    expect_close: bool,
    node_addr: String,
    node_token: String,
    bridge: Option<Bridge>,
    bridge_writes: bool,
    bridge_access: crate::core::bridge::Access,
    /// Свой отправитель заданий — для моста.
    me: Sender<Job>,
    compare: bool,
    /// Роль, под которую перезапущена теневая виртуальная плата для сверки.
    shadow_role: Option<Role>,
}

impl Io {
    fn new(ctx: egui::Context, st: Arc<Mutex<State>>, timeout_ms: u64, poll_ms: u64, me: Sender<Job>) -> Io {
        Io {
            ctx,
            st,
            t0: Instant::now(),
            client: None,
            vb: None,
            vboard_source: vboard::fw_dir().map(|dir| {
                let mtime = option_env!("H7_FW_MTIME").and_then(|t| t.parse().ok()).unwrap_or(0);
                (dir.into(), mtime)
            }),
            log_sink: Arc::new(Mutex::new(vec![])),
            log_port: None,
            fw_kind: Default::default(),
            board: Default::default(),
            vboard_kind: Default::default(),
            gdb_port: 0,
            ocd: None,
            timeout: Duration::from_millis(timeout_ms.max(100)),
            poll: Duration::from_millis(poll_ms),
            last_poll: Instant::now(),
            last_v: Instant::now(),
            last_swd: Instant::now(),
            want: None,
            auto_rc: true,
            rc_attempts: 0,
            rc_next: Instant::now(),
            watch: vec![],
            watch_every: Duration::from_millis(1000),
            last_watch: Instant::now(),
            session: None,
            last_flush: Instant::now(),
            expect_close: false,
            node_addr: String::new(),
            node_token: String::new(),
            bridge: None,
            bridge_writes: false,
            bridge_access: crate::core::bridge::Access { private_only: true, token: None },
            me,
            compare: false,
            shadow_role: None,
        }
    }

    fn now(&self) -> f64 {
        self.t0.elapsed().as_secs_f64()
    }

    fn edit(&self, f: impl FnOnce(&mut State)) {
        let mut g = self.st.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut g);
        g.rev += 1;
        drop(g);
        self.ctx.request_repaint();
    }

    fn toast(&self, t: Tone, s: impl Into<String>) {
        let s = s.into();
        self.edit(|st| st.toasts.push((t, s)));
    }

    fn busy(&self, s: Option<&str>) {
        let s = s.map(str::to_string);
        self.edit(|st| st.busy = s);
    }

    fn virtual_connected(&self) -> bool {
        let st = self.st.lock().unwrap_or_else(|e| e.into_inner());
        self.client.is_some() && st.virtual_connected() && self.vb.as_ref().is_some_and(|v| Some(v.addr()) == st.link)
    }

    /// Обмен nanopb-TCP есть только у C-прошивки. Для Rust честно сообщить и не подключаться.
    fn exchange_unavailable(&mut self, what: &str) -> bool {
        if self.fw_kind.has_exchange() {
            return false;
        }
        self.toast(
            Tone::Warn,
            format!("{what}: в Rust-прошивке ({}) ещё нет обмена nanopb-TCP. Доступны ELF, SWD, g_h7_diag, лог и команды VCP.", self.fw_kind.label()),
        );
        true
    }

    fn reload_virtual(&mut self, path: &std::path::Path, pg14: Pg14, test: bool) -> bool {
        self.busy(Some(if self.fw_kind.is_rust() { "сборка Rust-платы (cargo)…" } else { "пересборка виртуальной платы…" }));
        let result = vboard::rebuild_live_kind(path, self.fw_kind, pg14);
        match &result {
            Ok(info) => {
                self.vboard_source = Some((path.to_path_buf(), info.built_mtime));
                self.vboard_kind = self.fw_kind;
                let msg = format!("Сборка #{} ({}, {:.2} с)", info.gen, info.compiler, info.elapsed_ms as f64 / 1000.0);
                let t = self.now();
                let lines = vboard::take_log();
                let snap = vboard::snapshot();
                self.edit(|st| {
                    st.vboard_gen = info.gen;
                    st.vboard_built_mtime = info.built_mtime;
                    st.vboard_last_build = Some(msg.clone());
                    st.vboard_build_err = None;
                    st.vsnap = Some(snap);
                    push_log(st, t, LogSrc::Virtual, vec![format!("=== LIVE RELOAD: {msg} — {} ===", path.display())]);
                    push_log(st, t, LogSrc::Virtual, lines);
                });
                self.toast(Tone::Ok, format!("Виртуальная плата обновлена ({msg})"));
            }
            Err(err) => {
                let short = err.lines().take(2).collect::<Vec<_>>().join(" · ");
                self.edit(|st| st.vboard_build_err = Some(err.clone()));
                self.toast(Tone::Err, format!("Ошибка пересборки: {short}"));
            }
        }
        let checks = if test && result.is_ok() && self.virtual_connected() && self.fw_kind.has_exchange() {
            self.checks();
            let counts = {
                let st = self.st.lock().unwrap_or_else(|e| e.into_inner());
                let passed = st.checks.iter().filter(|c| c.ok == Some(true)).count();
                let total = st.checks.iter().filter(|c| c.ok.is_some()).count();
                (passed, total)
            };
            if self.virtual_connected() {
                self.status(true);
                self.devices();
            }
            Some(counts)
        } else {
            None
        };
        let run = BuildRun {
            root: path.to_owned(),
            role: pg14.label().into(),
            time: chrono::Local::now().format("%d.%m %H:%M:%S").to_string(),
            result: match &result {
                Ok(info) => format!("#{} · {} мс", info.gen, info.elapsed_ms),
                Err(err) => err.lines().next().unwrap_or("Ошибка сборки").chars().take(180).collect(),
            },
            ok: result.is_ok() && (!test || checks.is_some_and(|(passed, total)| total > 0 && passed == total)),
            checks,
        };
        self.edit(|st| {
            st.builds.push_front(run);
            st.builds.truncate(40);
        });
        if let Some(file) = history_path() {
            let bytes = serde_json::to_vec(&self.st.lock().unwrap_or_else(|e| e.into_inner()).builds);
            if let (Ok(data), Some(dir)) = (bytes, file.parent()) {
                if let Err(e) = std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&file, data)) {
                    self.toast(Tone::Warn, format!("История сборок: {e}"));
                }
            }
        }
        self.busy(None);
        result.is_ok()
    }

    fn run(mut self, rx: Receiver<Job>) {
        loop {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(j) => self.job(j),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.tick();
        }
    }

    fn tick(&mut self) {
        if self.vb.is_some() && self.last_v.elapsed() > Duration::from_millis(100) {
            self.last_v = Instant::now();
            let lines = vboard::take_log();
            let events = vboard::take_events();
            let snap = vboard::snapshot();
            let t = self.now();
            if let Some(ses) = &mut self.session {
                for l in &lines {
                    ses.log("V", l);
                }
            }
            let mut captured = vec![];
            self.edit(|st| {
                st.vsnap = Some(snap);
                push_log(st, t, LogSrc::Virtual, lines);
                push_vboard_events(st, t, events, &mut captured);
            });
            for point in captured {
                self.sample(point);
            }
        }
        let lines: Vec<String> = std::mem::take(&mut *self.log_sink.lock().unwrap_or_else(|e| e.into_inner()));
        if !lines.is_empty() {
            let t = self.now();
            if let Some(ses) = &mut self.session {
                for l in &lines {
                    ses.log("U", l);
                }
            }
            self.edit(|st| push_log(st, t, LogSrc::Port, lines));
        }
        let err = self.log_port.as_ref().and_then(|lp| lp.error.lock().unwrap_or_else(|e| e.into_inner()).take());
        if let Some(e) = err {
            self.log_port = None;
            self.edit(|st| st.log_port = None);
            self.toast(Tone::Err, format!("Лог USART3: {e}"));
        }
        if self.client.is_some() && !self.poll.is_zero() && self.last_poll.elapsed() >= self.poll {
            self.last_poll = Instant::now();
            self.status(false);
        }
        if self.client.is_some() && !self.watch.is_empty() && self.last_watch.elapsed() >= self.watch_every {
            self.last_watch = Instant::now();
            self.watch_poll();
        }
        if self.client.is_none() && self.auto_rc && self.want.is_some() && Instant::now() >= self.rc_next {
            self.try_reconnect();
        }
        if self.last_flush.elapsed() > Duration::from_secs(2) {
            self.last_flush = Instant::now();
            if let Some(ses) = &mut self.session {
                ses.flush();
            }
        }
        if self.last_swd.elapsed() > Duration::from_millis(700) {
            let image = self.st.lock().unwrap_or_else(|e| e.into_inner()).image.clone();
            if let Some(img) = image {
                let stale = img.stale();
                if !img.current() {
                    self.edit(|st| {
                        st.image = None;
                        st.image_error = Some("ELF изменён. Загрузите заново".into());
                        if let Some(s) = &mut st.swd {
                            s.report = None;
                            s.timing.clear();
                            s.verified = None;
                            s.frames.clear()
                        }
                    });
                } else if self.st.lock().unwrap_or_else(|e| e.into_inner()).stale != stale {
                    self.edit(|st| st.stale = stale);
                }
            }
            self.last_swd = Instant::now();
            self.swd_read();
        }
    }

    fn read_vectors(&mut self) -> Result<(u32, Vec<u32>), String> {
        let o = self.ocd.as_mut().ok_or("Нужен ST-Link")?;
        let p = self.board.profile();
        if o.read_words(p.idcode_addr, 1)?[0] & 0xfff != p.dev_id {
            return Err(format!("По SWD отвечает не {}", p.chip));
        }
        let base = o.read_words(0xe000ed08, 1)?[0];
        if !p.in_memory(base, p.vector_words * 4) || base & 0x7f != 0 {
            return Err(format!("VTOR 0x{base:08X} вне поддерживаемой памяти"));
        }
        Ok((base, o.read_words(base, p.vector_words)?))
    }

    /// Только чтение: Flash по SWD против байтов проверенного пакета.
    fn signed_readback(&mut self, base: u32, image: &[u8]) -> crate::fwtrust::OnBoard {
        use crate::fwtrust::OnBoard;
        let Some(o) = self.ocd.as_mut() else { return OnBoard::Unread("нужен ST-Link и настоящая плата".into()) };
        let p = self.board.profile();
        match o.read_words(p.idcode_addr, 1) {
            Ok(w) if w[0] & 0xfff == p.dev_id => {}
            Ok(_) => return OnBoard::Unread(format!("по SWD отвечает не {}", p.chip)),
            Err(e) => return OnBoard::Unread(e),
        }
        crate::fwtrust::compare_flash(image, base, |addr, len| {
            let words = o.read_words(addr, len.div_ceil(4) as u32)?;
            Ok(words.iter().flat_map(|w| w.to_le_bytes()).take(len).collect())
        })
    }

    fn image_job(&mut self, action: Option<elf::Action>) -> Result<(), String> {
        let img = {
            let st = self.st.lock().unwrap_or_else(|e| e.into_inner());
            if action.is_some() && !st.swd.as_ref().is_some_and(|s| matches!(s.verified, Some(Ok(_)))) {
                return Err("Сначала сверьте Flash с ELF".into());
            }
            st.image.clone().ok_or("Откройте ELF")?
        };
        let o = self.ocd.as_mut().ok_or("Нужна реальная плата")?;
        if !img.current() {
            return Err("ELF изменён. Загрузите снова".into());
        }
        let p = self.board.profile();
        if o.read_words(p.idcode_addr, 1)?[0] & 0xfff != p.dev_id {
            return Err(format!("Чип не соответствует {} — переключите плату", p.short));
        }
        if let Some(a) = action {
            if img.stale() {
                return Err("Исходники новее ELF".into());
            }
            if o.state() != "halted" {
                return Err("Сначала остановите ядро (F6)".into());
            }
            let frames = elf::gdb(o, self.gdb_port, &img, a);
            if o.state() != "halted" {
                o.eval("halt")?;
            }
            self.swd_read();
            let frames = frames?;
            self.edit(|st| {
                if let Some(s) = &mut st.swd {
                    s.frames = frames
                }
            });
        } else {
            let count = img.compare(|a, n| o.read_words(a, n))?;
            if !img.current() {
                return Err("ELF изменился во время сверки".into());
            }
            self.edit(|st| {
                if let Some(s) = &mut st.swd {
                    s.verified = Some(Ok(count))
                }
            });
        }
        Ok(())
    }

    /// «Собрать и прошить»: cargo build --release в `rust/<вариант>`, затем OpenOCD
    /// `program … verify reset` на выбранную плату (чип сверяется по IDCODE), ELF и сверка Flash.
    fn build_flash(
        &mut self,
        fw_dir: &std::path::Path,
        kind: crate::core::firmware::Kind,
        elf: &std::path::Path,
        ocd: OcdConfig,
        flash: bool,
    ) -> Result<String, String> {
        let p = self.board.profile();
        self.edit(|st| st.flash_run = Some((false, vec![])));
        let cargo = crate::core::vboard::cargo_bin();
        // Приложение из Finder получает урезанный PATH: добавляем cargo и arm-none-eabi-gcc (Homebrew, Arm GNU Toolchain).
        let mut dirs: Vec<std::path::PathBuf> = cargo.parent().map(|b| vec![b.to_path_buf()]).unwrap_or_default();
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(std::path::PathBuf::from));
        if let Ok(rd) = std::fs::read_dir("/Applications/ArmGNUToolchain") {
            dirs.extend(rd.flatten().map(|e| e.path().join("arm-none-eabi/bin")));
        }
        dirs.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
        let mut cmd = if let Some(dir) = kind.crate_dir() {
            self.busy(Some("cargo build --release"));
            let mut c = std::process::Command::new(&cargo);
            c.current_dir(fw_dir.join(dir)).args(["build", "--release", "--color", "never"]);
            c
        } else if crate::core::firmware::make_target(fw_dir).is_some() {
            self.busy(Some("make (C + FreeRTOS)"));
            let mut c = std::process::Command::new("make");
            let jobs = std::thread::available_parallelism().map_or(4, |n| n.get());
            c.current_dir(fw_dir).arg(format!("-j{jobs}"));
            c
        } else {
            return Err("У C-проекта нет полного образа для прошивки из студии: соберите его в CubeIDE или выберите вид Rust".into());
        };
        if let Ok(joined) = std::env::join_paths(dirs) {
            cmd.env("PATH", joined);
        }
        for var in ["CARGO_TARGET_DIR", "CARGO_BUILD_TARGET", "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "RUSTC_WRAPPER"] {
            cmd.env_remove(var);
        }
        let out = cmd.output().map_err(|e| format!("сборка: {e}"))?;
        // cargo пишет ход сборки в stderr, make — в stdout (а ошибки компилятора в stderr)
        let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        let tail: Vec<String> = text.lines().rev().take(40).collect::<Vec<_>>().into_iter().rev().map(str::to_string).collect();
        self.edit(|st| st.flash_run = Some((false, tail)));
        if !out.status.success() {
            return Err(format!("Ошибка сборки {}", kind.label()));
        }
        if !elf.is_file() {
            return Err(format!("Собрано, но нет ELF {}", elf.display()));
        }
        self.job(Job::Image(Some((elf.to_path_buf(), fw_dir.to_path_buf()))));
        if !flash {
            return Ok("Собрано".into());
        }
        if self.ocd.is_none() {
            self.job(Job::SwdStart(ocd));
        }
        self.busy(Some(&format!("прошивка {} по SWD", p.short)));
        let Some(o) = self.ocd.as_mut() else {
            return Err("SWD не подключён: проверьте ST-Link и OpenOCD".into());
        };
        let id = o.read_words(p.idcode_addr, 1).map_err(|e| format!("IDCODE: {e}"))?[0];
        if id & 0xfff != p.dev_id {
            let other = crate::core::boards::detect(self.board, |a| o.read_words(a, 1).ok().map(|v| v[0]));
            return Err(match other {
                Some((b, _)) => format!("По SWD отвечает {}, а выбрана {} — прошивка отменена", b.profile().board, p.board),
                None => format!("По SWD отвечает не {} (IDCODE 0x{id:08X}) — прошивка отменена", p.chip),
            });
        }
        let path = elf.to_string_lossy().replace('\\', "/");
        let command = format!("program {{{path}}} verify reset");
        // стирание секторов H743 (128 КБ) идёт секундами: ждём дольше обычных 30 с
        o.set_read_timeout(Duration::from_secs(120));
        let r = o.eval(&command);
        o.set_read_timeout(Duration::from_secs(30));
        let r = r?;
        let lines: Vec<String> = std::iter::once(command).chain(r.lines().map(str::to_string)).collect();
        self.edit(|st| {
            if let Some((_, out)) = st.flash_run.as_mut() {
                out.extend(lines);
            }
        });
        if r.contains("Error") || r.contains("failed") {
            return Err(format!("OpenOCD не прошил {}", p.board));
        }
        self.swd_read();
        self.job(Job::Verify);
        let verified = self.st.lock().ok().and_then(|s| s.swd.as_ref().and_then(|s| s.verified.clone()));
        match verified {
            Some(Ok(n)) => Ok(format!("Прошито и сверено: {} · {n} сегм. Flash = ELF, плата перезапущена", p.board)),
            Some(Err(e)) => Err(format!("Прошито, но сверка Flash не прошла: {e}")),
            None => Ok(format!("Прошито: {}, плата перезапущена", p.board)),
        }
    }

    fn job(&mut self, j: Job) {
        match j {
            Job::Connect(..) | Job::Discover(_) if self.exchange_unavailable("Подключение к плате") => {}
            Job::Bridge(Some(_)) if self.exchange_unavailable("Мост UGCTL") => {}
            Job::Checks | Job::VRoleTour if self.exchange_unavailable("Автопроверки") => {}
            Job::Connect(role, addr) => {
                self.busy(Some(&format!("подключение к {addr}")));
                self.connect(&addr, false, Some(role));
                self.busy(None);
            }
            Job::ConnectVirtual { fw_dir, .. }
                if self.board != crate::core::boards::BoardId::H743
                    && crate::core::editor::select_fw_dir_for(self.board, &fw_dir)
                        .is_none_or(|p| !p.join("app/app_main.c").is_file()) =>
            {
                self.toast(
                    Tone::Warn,
                    "Виртуальная плата исполняет проект БУ/БЗ. В папке прошивки учебной F767 его нет (app/app_main.c) — переключитесь на H743 или укажите перенесённый проект в Настройках",
                );
            }
            Job::ConnectVirtual { port, pg14, fw_dir } => {
                let active_pg14 = self.vb.as_ref().filter(|v| v.port == port).map_or(pg14, |v| v.pg14);
                let manual = !fw_dir.trim().is_empty();
                if let Some(path) = crate::core::editor::select_fw_dir_for(self.board, &fw_dir) {
                    let mtime = crate::core::firmware::latest_src_mtime(&path, self.fw_kind).unwrap_or(0);
                    if (self.vboard_kind != self.fw_kind
                        || self.vboard_source.as_ref().is_none_or(|(loaded, stamp)| *loaded != path || *stamp != mtime))
                        && !self.reload_virtual(&path, active_pg14, false)
                        && (manual || self.vboard_source.is_none() || self.fw_kind.is_rust())
                    {
                        return;
                    }
                } else if manual {
                    return self.toast(Tone::Err, format!("В {} нет прошивки (app/app_main.c или rust/<вариант>/Cargo.toml)", fw_dir.trim()));
                }
                if self.vb.as_ref().is_none_or(|v| v.port != port) {
                    self.vb = None;
                    match VBoard::start(port, pg14) {
                        Ok(v) => {
                            let p = v.port;
                            self.vb = Some(v);
                            let init_mtime = self.vboard_source.as_ref().map_or(0, |(_, mtime)| *mtime);
                            self.edit(|st| {
                                st.vboard = Some((p, pg14));
                                if st.vboard_built_mtime == 0 {
                                    st.vboard_built_mtime = init_mtime;
                                }
                            });
                        }
                        Err(e) => return self.toast(Tone::Err, e),
                    }
                }
                if !self.fw_kind.has_exchange() {
                    // Rust-плата работает (роль, шаг 10 мс, лог, команды), но TCP-обмена нет.
                    self.toast(
                        Tone::Info,
                        format!("Виртуальная плата {} запущена: лог и команды VCP на экране «Лог», обмена nanopb-TCP нет", self.fw_kind.label()),
                    );
                    return;
                }
                let addr = self.vb.as_ref().map(|v| v.addr()).unwrap_or_default();
                self.connect(&addr, true, None);
            }
            Job::Disconnect => {
                self.client = None;
                self.want = None;
                vboard::set_studio_peer(None);
                self.edit(|st| {
                    st.link = None;
                    st.status = None;
                    st.devices.clear();
                });
            }
            Job::VStop => {
                self.vb = None;
                vboard::set_studio_peer(None);
                let _ = vboard::take_events();
                if self.client.as_ref().is_some_and(|c| c.addr.starts_with("127.0.0.1")) {
                    self.client = None;
                    self.edit(|st| {
                        st.link = None;
                        st.status = None;
                    });
                }
                if self.want.as_ref().is_some_and(|w| w.1) {
                    self.want = None;
                }
                self.edit(|st| {
                    st.reconnect = None;
                    st.vboard = None;
                    st.vsnap = None;
                });
            }
            Job::VReset(pg14) => {
                if self.vb.is_none() {
                    return self.toast(Tone::Warn, "Виртуальная плата не запущена");
                }
                vboard::reset(pg14);
                if let Some(v) = &mut self.vb {
                    v.pg14 = pg14;
                }
                self.edit(|st| {
                    st.vboard = st.vboard.map(|(p, _)| (p, pg14));
                });
                self.status(true);
                self.devices();
                self.toast(Tone::Info, format!("Виртуальная плата перезапущена: {}", pg14.label()));
            }
            Job::Trial => {
                let result = self.trial();
                self.edit(|s| s.trial = Some(result));
            }
            Job::VTest(path) => {
                if !self.virtual_connected() {
                    self.toast(Tone::Warn, "Для автопроверки подключите виртуальную плату");
                    return;
                }
                if let Some(pg14) = self.vb.as_ref().map(|v| v.pg14) {
                    self.reload_virtual(&path, pg14, true);
                }
            }
            Job::VRebuild(fw_dir, pg14) => {
                let active_pg14 = self.vb.as_ref().map(|v| v.pg14).unwrap_or(pg14);
                if self.reload_virtual(&fw_dir, active_pg14, false) && self.client.is_some() && self.virtual_connected()
                {
                    self.status(true);
                    self.devices();
                }
            }
            Job::VTemp(c) => vboard::set_temp(c),
            Job::VStopSignal => {
                vboard::external_interrupt();
                self.toast(Tone::Info, "СТОП (INT0, PD12) подан на виртуальную плату");
            }
            Job::Status => self.status(true),
            Job::Devices => self.devices(),
            Job::Command { device, cmd, payload } => self.command(&device, cmd, payload),
            Job::Raw { tag, pb } => {
                let Some(ex) = self.rpc(tag, &pb, "сырой кадр") else { return };
                if ex.err.is_some() {
                    self.client = None;
                    self.edit(|st| st.link = None);
                }
            }
            Job::Checks => self.checks(),
            Job::VRoleTour => self.role_tour(),
            Job::LogOpen(port) => {
                self.log_port = None;
                match LogPort::open(&port, self.log_sink.clone()) {
                    Ok(lp) => {
                        self.log_port = Some(lp);
                        self.edit(|st| st.log_port = Some(port.clone()));
                        self.toast(Tone::Ok, format!("Лог USART3: {port}, 115200"));
                    }
                    Err(e) => self.toast(Tone::Err, e),
                }
            }
            Job::LogClose => {
                self.log_port = None;
                self.edit(|st| st.log_port = None);
            }
            Job::LogSend(cmd) => {
                let line = format!("{}\r", cmd.trim());
                if let Some(lp) = &self.log_port {
                    if let Err(e) = lp.send(line.as_bytes()) {
                        self.toast(Tone::Err, format!("USART3: {e}"));
                    }
                } else if self.vb.is_some() {
                    if !vboard::uart_rx(line.as_bytes()) {
                        self.toast(Tone::Warn, "Виртуальная плата C не принимает команды VCP");
                    }
                } else {
                    self.toast(Tone::Warn, "Откройте порт лога USART3 или запустите виртуальную плату");
                }
            }
            Job::Board(board) => {
                if self.board != board {
                    self.board = board;
                    // OpenOCD был запущен с целью прежней платы
                    if self.ocd.take().is_some() {
                        self.edit(|st| st.swd = None);
                    }
                    self.edit(|st| st.board = board);
                }
            }
            Job::BuildFlash { fw_dir, kind, elf, ocd, flash } => {
                let r = self.build_flash(&fw_dir, kind, &elf, ocd, flash);
                let ok = r.is_ok();
                let mut out = self.st.lock().map(|s| s.flash_run.clone()).ok().flatten().map(|f| f.1).unwrap_or_default();
                match r {
                    Ok(msg) => {
                        out.push(msg.clone());
                        self.toast(Tone::Ok, msg);
                    }
                    Err(e) => {
                        out.push(e.clone());
                        self.toast(Tone::Err, e);
                    }
                }
                self.edit(|st| st.flash_run = Some((ok, out)));
                self.busy(None);
            }
            Job::FwKind(kind) => {
                self.fw_kind = kind;
                self.edit(|st| st.fw_kind = kind);
            }
            Job::Image(file) => {
                self.busy(Some("ELF и DWARF"));
                let result = file.map(|(path, root)| elf::Image::load(path, &root)).transpose();
                self.edit(|st| {
                    if let Some(s) = &mut st.swd {
                        s.report = None;
                        s.timing.clear();
                        s.verified = None;
                        s.frames.clear();
                    }
                    st.image_error = result.as_ref().err().cloned();
                    st.image = result.ok().flatten().map(Arc::new);
                    st.stale = st.image.as_ref().is_some_and(|img| img.stale());
                });
                self.busy(None);
            }
            Job::Verify | Job::SourceStep(_) => {
                let action = if let Job::SourceStep(a) = j { Some(a) } else { None };
                self.busy(Some(if action.is_some() { "GDB" } else { "Сверка Flash" }));
                self.edit(|st| {
                    if let Some(s) = &mut st.swd {
                        s.frames.clear();
                        if action.is_none() {
                            s.report = None;
                            s.timing.clear();
                            s.verified = None
                        }
                    }
                });
                if let Err(e) = self.image_job(action) {
                    if action.is_none() {
                        self.edit(|st| {
                            if let Some(s) = &mut st.swd {
                                s.verified = Some(Err(e.clone()))
                            }
                        });
                    }
                    self.toast(Tone::Err, e);
                }
                self.busy(None);
            }
            Job::VerifySigned(base, image, evidence) => {
                self.busy(Some("Сверка с подписанным пакетом"));
                let result = self.signed_readback(base, &image);
                let (tone, msg) = match &result {
                    crate::fwtrust::OnBoard::Genuine { bytes } => (Tone::Ok, format!("На плате подлинное ПО: {bytes} Б совпадают с подписанным образом")),
                    crate::fwtrust::OnBoard::Other { at } => (Tone::Warn, format!("На плате другое ПО: отличие от подписанного образа с 0x{at:08X}")),
                    crate::fwtrust::OnBoard::Unread(e) => (Tone::Err, format!("Сверка не состоялась: {e}")),
                };
                self.edit(|st| {
                    if let Some(s) = &mut st.swd {
                        s.signed = Some((evidence, result));
                    }
                });
                self.toast(tone, msg);
                self.busy(None);
            }
            Job::Vectors => {
                let r = self.read_vectors();
                if let Err(e) = &r {
                    self.toast(Tone::Err, e.clone());
                }
                self.edit(|st| {
                    if let Some(s) = &mut st.swd {
                        s.vectors = r.ok()
                    }
                });
            }
            Job::SwdStart(cfg) => {
                self.gdb_port = cfg.gdb_port;
                self.edit(|st| st.swd = None);
                self.busy(Some("запуск OpenOCD"));
                self.ocd = None;
                match OpenOcd::start(&cfg) {
                    Ok(o) => {
                        self.ocd = Some(o);
                        self.edit(|st| {
                            st.swd = Some(SwdView { desc: "ST-Link · OpenOCD".into(), ..Default::default() })
                        });
                        self.swd_read();
                        self.toast(Tone::Ok, "SWD подключён");
                    }
                    Err(e) => self.toast(Tone::Err, e),
                }
                self.busy(None);
            }
            Job::SwdSim => {
                self.ocd = None;
                let snap = vboard::snapshot();
                let mut swd = SwdView {
                    desc: "Симулятор SWD (виртуальная плата)".into(),
                    state: "halted".into(),
                    sim: true,
                    idcode: Some((0x2003 << 16) | reg::DEV_ID_H743),
                    core_regs: vec![
                        ("pc".into(), 0x0800_1240),
                        ("lr".into(), 0x0800_0F89),
                        ("sp".into(), 0x2001_FF80),
                        ("xPSR".into(), 0x6100_0000),
                        ("msp".into(), 0x2001_FF80),
                        ("psp".into(), 0x2400_4800),
                        ("primask".into(), 0),
                        ("basepri".into(), 0),
                        ("control".into(), 2),
                        ("r0".into(), snap.role as u32),
                        ("r1".into(), snap.tick_ms),
                        ("r2".into(), snap.bus_data_out as u32),
                        ("r3".into(), snap.iwdg_kicks),
                        ("r12".into(), 0),
                    ],
                    regs: sim_swd_regs(&snap),
                    disasm: vec![
                        "0x08001238: b510       push   {r4, lr}          ; app_step_10ms".into(),
                        "0x0800123a: f7ff ff82  bl     0x08001142        ; hw_hal_tick_ms".into(),
                        "0x0800123e: 4604       mov    r4, r0".into(),
                        "0x08001240: f7ff ff99  bl     0x08001176        ; ugctl_dispatch_tick  <-- PC".into(),
                        "0x08001244: 4620       mov    r0, r4".into(),
                        "0x08001246: f7ff ffb1  bl     0x080011ac        ; ugctl_wdt_service".into(),
                        "0x0800124a: bd10       pop    {r4, pc}".into(),
                    ],
                    faults: Some((0, 0, 0, 0)),
                    log: vec!["Симулятор SWD подключён (данные GPIOF/GPIOG/LED берутся из виртуальной платы).".into()],
                    ..Default::default()
                };
                swd.console.push("Симулятор SWD активен. Регистры периферии обновляются из виртуальной платы.".into());
                self.edit(|st| st.swd = Some(swd));
                self.toast(Tone::Info, "Запущен симулятор SWD (без ST-Link)");
            }
            Job::SwdStop => {
                self.ocd = None;
                self.edit(|st| st.swd = None);
            }
            Job::SwdCmd(c) => {
                if let Some(o) = &mut self.ocd {
                    let r = o.eval(c);
                    if let Err(e) = r {
                        self.toast(Tone::Err, format!("OpenOCD {c}: {e}"));
                    }
                    self.swd_read();
                } else {
                    self.edit(|st| {
                        if let Some(s) = &mut st.swd {
                            if s.sim {
                                s.state = if c == "halt" { "halted".into() } else { "running".into() };
                                if c == "reset run" {
                                    if let Some(pc) = s.core_regs.iter_mut().find(|r| r.0 == "pc") {
                                        pc.1 = 0x0800_1238;
                                    }
                                }
                                s.console.push(format!("> {c}  →  {}", s.state));
                            }
                        }
                    });
                }
            }
            Job::SwdStep => {
                if let Some(o) = &mut self.ocd {
                    if o.state() != "halted" {
                        let _ = o.eval("halt");
                    } else if let Err(e) = o.eval("step") {
                        self.toast(Tone::Err, format!("OpenOCD step: {e}"));
                    }
                    self.swd_read();
                } else {
                    let snap = vboard::snapshot();
                    self.edit(|st| {
                        if let Some(s) = &mut st.swd {
                            if s.sim {
                                s.state = "halted".into();
                                if let Some(pc) = s.core_regs.iter_mut().find(|r| r.0 == "pc") {
                                    pc.1 = if pc.1 >= 0x0800_124a { 0x0800_1238 } else { pc.1 + 2 };
                                }
                                s.regs = sim_swd_regs(&snap);
                                s.console.push("> step (симулятор)".into());
                            }
                        }
                    });
                }
            }
            Job::SwdBpSet(addr) => {
                let a = addr & !1;
                if let Some(o) = &mut self.ocd {
                    match o.eval(&format!("bp 0x{a:08x} 2 hw")) {
                        Ok(_) => {
                            self.edit(|st| {
                                if let Some(s) = &mut st.swd {
                                    if !s.breaks.contains(&a) {
                                        s.breaks.push(a);
                                    }
                                }
                            });
                            self.toast(Tone::Ok, format!("Точка останова: 0x{a:08x}"));
                        }
                        Err(e) => self.toast(Tone::Err, format!("bp 0x{a:08x}: {e}")),
                    }
                } else {
                    self.edit(|st| {
                        if let Some(s) = &mut st.swd {
                            if s.sim && !s.breaks.contains(&a) {
                                s.breaks.push(a);
                                s.console.push(format!("> bp 0x{a:08x} (симулятор)"));
                            }
                        }
                    });
                }
            }
            Job::SwdBpClr(addr) => {
                let a = addr & !1;
                if let Some(o) = &mut self.ocd {
                    let _ = o.eval(&format!("rbp 0x{a:08x}"));
                }
                self.edit(|st| {
                    if let Some(s) = &mut st.swd {
                        s.breaks.retain(|&x| x != a);
                    }
                });
            }
            Job::SwdReadFaults => {
                if let Some(o) = &mut self.ocd {
                    match o.read_words(0xE000_ED28, 5) {
                        Ok(w) => {
                            let f = (w[0], w[1], w[3], w[4]);
                            self.edit(|st| {
                                if let Some(s) = &mut st.swd {
                                    s.faults = Some(f);
                                }
                            });
                            self.toast(Tone::Info, format!("CFSR=0x{:08x} HFSR=0x{:08x}", f.0, f.1));
                        }
                        Err(e) => self.toast(Tone::Err, format!("Чтение CFSR/HFSR: {e}")),
                    }
                } else {
                    self.edit(|st| {
                        if let Some(s) = &mut st.swd {
                            if s.sim {
                                s.faults = Some((0, 0, 0, 0));
                            }
                        }
                    });
                    self.toast(Tone::Info, "Симулятор: CFSR=0x00000000 HFSR=0x00000000 (сбоев нет)");
                }
            }
            Job::SwdReadMem(label, addr, count) => {
                let cnt = count.clamp(1, 16);
                if let Some(o) = &mut self.ocd {
                    match o.read_words(addr, cnt) {
                        Ok(words) => self.edit(|st| {
                            if let Some(s) = &mut st.swd {
                                s.mem_probe = Some((label, addr, words));
                            }
                        }),
                        Err(e) => self.toast(Tone::Err, format!("Чтение 0x{addr:08x}: {e}")),
                    }
                } else {
                    let snap = vboard::snapshot();
                    let val = sim_swd_regs(&snap)
                        .into_iter()
                        .find(|(_, a, _)| *a == addr)
                        .and_then(|(_, _, v)| v)
                        .unwrap_or(0);
                    self.edit(|st| {
                        if let Some(s) = &mut st.swd {
                            if s.sim {
                                s.mem_probe = Some((label, addr, vec![val]));
                            }
                        }
                    });
                }
            }
            Job::SwdEval(cmd) => {
                let trimmed = cmd.trim().to_string();
                if trimmed.is_empty() {
                    return;
                }
                if let Some(o) = &mut self.ocd {
                    let res = o.capture(&trimmed).unwrap_or_else(|e| format!("ERR: {e}"));
                    self.edit(|st| {
                        if let Some(s) = &mut st.swd {
                            s.console.push(format!("> {trimmed}"));
                            for line in res.lines().take(30) {
                                s.console.push(line.to_string());
                            }
                            if s.console.len() > 200 {
                                let drop_n = s.console.len() - 150;
                                s.console.drain(..drop_n);
                            }
                        }
                    });
                    self.swd_read();
                } else {
                    self.edit(|st| {
                        if let Some(s) = &mut st.swd {
                            s.console.push(format!("> {trimmed} (нет подключения OpenOCD)"));
                        }
                    });
                }
            }
            Job::SwdRead => self.swd_read(),
            Job::ClearTxns => self.edit(|st| st.txns.clear()),
            Job::ClearLog => self.edit(|st| st.log.clear()),
            Job::Timeout(ms) => self.timeout = Duration::from_millis(ms.max(100)),
            Job::PollMs(ms) => self.poll = Duration::from_millis(ms),
            Job::Discover(addrs) => self.discover(addrs),
            Job::AutoReconnect(on) => {
                self.auto_rc = on;
                self.edit(|st| {
                    st.auto_reconnect = on;
                    if !on {
                        st.reconnect = None;
                    }
                });
            }
            Job::WatchSet(ids) => {
                self.watch = ids.clone();
                self.edit(|st| {
                    let mut old = std::mem::take(&mut st.watch);
                    st.watch = ids
                        .iter()
                        .map(|id| match old.iter().position(|w| &w.id == id) {
                            Some(i) => old.swap_remove(i),
                            None => WatchItem::new(id),
                        })
                        .collect();
                });
                self.last_watch = Instant::now() - self.watch_every;
            }
            Job::WatchMs(ms) => {
                self.watch_every = Duration::from_millis(ms.max(100));
                self.edit(|st| st.watch_ms = ms.max(100));
            }
            Job::WatchClear => self.edit(|st| {
                for w in &mut st.watch {
                    w.hist.clear();
                }
            }),
            Job::Adjust { device, payload, requested, value } => self.adjust(&device, payload, requested, value),
            Job::ClearWrites => self.edit(|st| st.writes.clear()),
            Job::NodeCfg(addr, token) => {
                self.node_addr = addr;
                self.node_token = token;
            }
            Job::Bridge(None) => {
                self.bridge = None;
                self.edit(|st| {
                    st.bridge = None;
                    st.bridge_err = None;
                    st.bridge_node_busy = false;
                });
            }
            Job::Bridge(Some((ip, ports))) => self.bridge_start(&ip, &ports),
            Job::BridgeTakeOver(ip, ports) => {
                self.busy(Some("останавливаю блоки UGCTL Server Node…"));
                let r = node::request(self.node_or_default(), &self.node_token, "stop", None);
                self.busy(None);
                match r {
                    Ok(r) => {
                        self.toast(Tone::Ok, format!("Узел: {}", r.message.lines().next().unwrap_or("")));
                        std::thread::sleep(Duration::from_millis(500));
                        self.bridge_start(&ip, &ports);
                    }
                    Err(e) => self.toast(Tone::Err, e),
                }
            }
            Job::BridgeWrites(on) => {
                self.bridge_writes = on;
                self.edit(|st| st.bridge_writes = on);
            }
            Job::BridgeCall(c) => self.bridge_call(c),
            Job::BridgeAccess(a) => {
                if let Some(b) = &self.bridge {
                    b.set_access(a.clone());
                }
                self.edit(|st| {
                    st.bridge_token = a.token.is_some();
                    st.bridge_private_only = a.private_only;
                });
                self.bridge_access = a;
            }
            Job::BridgeDenied(peer, why) => {
                let t = self.now();
                let line = format!("UGCTL [{peer}] → не пущен: {why}");
                if let Some(ses) = &mut self.session {
                    ses.log("U", &line);
                }
                self.edit(|st| {
                    st.bridge_denied += 1;
                    st.bridge_denied_last = Some(format!("{peer}: {why}"));
                    push_log(st, t, LogSrc::External, vec![line]);
                });
            }
            Job::ReleaseFromNode(block, role, addr) => {
                self.busy(Some("останавливаю блок узла, чтобы освободить плату…"));
                match node::request(self.node_or_default(), &self.node_token, "stop", Some(&block)) {
                    Ok(_) => {
                        // узел закрыл соединение с платой; прошивке нужно мгновение, чтобы принять новое
                        std::thread::sleep(Duration::from_millis(400));
                        self.busy(None);
                        self.connect(&addr, false, Some(role));
                    }
                    Err(e) => {
                        self.busy(None);
                        self.toast(Tone::Err, e);
                    }
                }
            }
            Job::Compare(on) => {
                self.compare = on && vboard::AVAILABLE;
                self.shadow_role = None;
                let c = self.compare;
                self.edit(|st| {
                    st.compare = c;
                    st.compare_n = (0, 0);
                });
            }
            Job::Record(on) => {
                if on && self.session.is_none() {
                    match Session::open() {
                        Ok(s) => {
                            let d = s.dir.display().to_string();
                            self.session = Some(s);
                            self.edit(|st| st.session_dir = Some(d));
                        }
                        Err(e) => self.toast(Tone::Warn, format!("Запись сеанса не начата: {e}")),
                    }
                } else if !on {
                    self.session = None;
                    self.edit(|st| st.session_dir = None);
                }
            }
        }
    }

    fn connect(&mut self, addr: &str, virt: bool, role: Option<Role>) {
        self.connect_ex(addr, virt, role, false);
    }

    /// Подключение. `quiet` — попытка автопереподключения: без тоста об ошибке.
    fn connect_ex(&mut self, addr: &str, virt: bool, role: Option<Role>, quiet: bool) -> bool {
        // адрес «своего» клиента нужен только виртуальной плате; подключение к настоящей его не трогает
        if self.client.take().is_some() && self.st.lock().unwrap_or_else(|e| e.into_inner()).link_virtual || virt {
            vboard::set_studio_peer(None);
        }
        let timeout = if quiet { self.timeout.min(Duration::from_millis(800)) } else { self.timeout };
        let probed = Client::connect(addr, timeout).and_then(|mut c| {
            // прошивка обслуживает одного клиента: TCP примет и чужой занятый сервер, поэтому
            // подключение считается состоявшимся только после ответа на GetBlockStatus
            let ex = c.rpc(frame::TAG_GET_BLOCK_STATUS, &[]);
            match ex.err {
                None => Ok(c),
                Some(e) => Err(format!("{addr}: TCP принят, но плата не отвечает ({e})")),
            }
        });
        let busy_hint = |s: &Self, e: &str| -> (Option<String>, Option<String>) {
            if virt || !e.contains("TCP принят") {
                return (None, None);
            }
            // узел спрашиваем только сейчас, когда плата занята: опроса в фоне нет
            let holder = node::request(s.node_or_default(), &s.node_token, "status", None)
                .ok()
                .and_then(|r| r.blocks.into_iter().find(|b| b.holds(addr)));
            match holder {
                Some(b) => (
                    Some(format!(
                        "Плату держит блок {} в UGCTL Server Node ({}). Прошивка обслуживает одного клиента за раз: остановите блок в узле — кнопка «Освободить плату» ниже.",
                        b.name_ru(),
                        b.backend
                    )),
                    Some(b.block),
                ),
                None => (
                    Some("Плата приняла TCP, но не отвечает. Прошивка обслуживает одного клиента за раз: скорее всего, к ней уже подключены ugctl-node, UGCTL или другая H7 Studio.".into()),
                    None,
                ),
            }
        };
        match probed {
            Ok(c) => {
                if virt {
                    vboard::set_studio_peer(c.local_addr());
                }
                self.client = Some(c);
                let same = self.want.as_ref().is_some_and(|w| w.0 == addr);
                self.want = Some((addr.to_string(), virt, role));
                self.rc_attempts = 0;
                let a = addr.to_string();
                self.edit(|st| {
                    st.link = Some(a);
                    st.link_virtual = virt;
                    st.link_role = role;
                    st.status_err = None;
                    st.reconnect = None;
                    st.net_hint = None;
                    st.board_busy_node = None;
                    let rc = if same && quiet {
                        st.link_q.reconnects + 1
                    } else if same {
                        st.link_q.reconnects
                    } else {
                        0
                    };
                    st.link_q = LinkQ { reconnects: rc, ..Default::default() };
                });
                self.status(true);
                self.devices();
                self.last_watch = Instant::now() - self.watch_every;
                if quiet {
                    self.toast(Tone::Ok, format!("Связь восстановлена: {addr}"));
                    let line = format!("=== студия: связь с {addr} восстановлена ===");
                    let t = self.now();
                    if let Some(ses) = &mut self.session {
                        ses.log("S", &line);
                    }
                    self.edit(|st| push_log(st, t, LogSrc::External, vec![line]));
                } else {
                    self.toast(
                        Tone::Ok,
                        format!("Подключено: {addr}{}", if virt { " (виртуальная плата)" } else { "" }),
                    );
                }
                true
            }
            Err(e) => {
                let (busy, by_node) = busy_hint(self, &e);
                if quiet {
                    if busy.is_some() {
                        self.edit(|st| {
                            st.net_hint = busy;
                            st.board_busy_node = by_node;
                        });
                    }
                    return false;
                }
                let hint = busy.clone().or_else(|| if virt { None } else { net_hint(addr) });
                self.edit(|st| {
                    st.link = None;
                    st.status_err = Some(e.clone());
                    st.net_hint = hint;
                    st.board_busy_node = by_node;
                });
                self.toast(Tone::Err, format!("Нет связи: {e}"));
                false
            }
        }
    }

    /// Связь оборвалась посреди обмена: запомнить и, если можно, ждать платы обратно.
    fn lost(&mut self, e: String) {
        if self.client.is_none() {
            return;
        }
        self.client = None;
        if self.expect_close {
            return;
        }
        let rc = self.auto_rc && self.want.is_some();
        self.rc_attempts = 0;
        self.rc_next = Instant::now() + Duration::from_millis(300);
        let addr = self.want.as_ref().map(|w| w.0.clone()).unwrap_or_default();
        let t = self.now();
        let line = format!("=== студия: связь с {addr} потеряна: {e} ===");
        if let Some(ses) = &mut self.session {
            ses.log("S", &line);
        }
        self.edit(|st| {
            st.link = None;
            st.status_err = Some(e.clone());
            st.link_q.err += 1;
            st.reconnect = rc.then(|| Reconnect { addr: addr.clone(), attempts: 0, last_err: e.clone() });
            push_log(st, t, LogSrc::External, vec![line]);
        });
        self.toast(
            Tone::Warn,
            if rc {
                format!("Связь потеряна ({e}). Жду плату и переподключусь сама.")
            } else {
                format!("Связь потеряна: {e}")
            },
        );
    }

    fn try_reconnect(&mut self) {
        let Some((addr, virt, role)) = self.want.clone() else { return };
        if virt && self.vb.is_none() {
            self.want = None;
            return self.edit(|st| st.reconnect = None);
        }
        if self.connect_ex(&addr, virt, role, true) {
            return;
        }
        self.rc_attempts += 1;
        let back = Duration::from_millis((400u64 << self.rc_attempts.min(4)).min(5000));
        self.rc_next = Instant::now() + back;
        let n = self.rc_attempts;
        self.edit(|st| {
            st.reconnect = Some(Reconnect {
                addr: addr.clone(),
                attempts: n,
                last_err: st.status_err.clone().unwrap_or_default(),
            });
        });
    }

    /// Параллельно стучимся по адресам всех ролей и берём первый ответивший с GetBlockStatus.
    fn discover(&mut self, addrs: Vec<(Role, String)>) {
        self.busy(Some("поиск платы по адресам БУ / БЗ / UNDEFINED…"));
        let (tx, rx) = channel();
        let timeout = self.timeout.min(Duration::from_millis(900));
        for (role, addr) in addrs.clone() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let ok = Client::connect(&addr, timeout).map(|mut c| {
                    let ex = c.rpc(frame::TAG_GET_BLOCK_STATUS, &[]);
                    client::decode_status(&ex).ok().and_then(|s| s.parameters.get("board_role").cloned())
                });
                let _ = tx.send((role, addr, ok));
            });
        }
        drop(tx);
        let mut found: Option<(Role, String)> = None;
        let mut errs = vec![];
        let deadline = Instant::now() + timeout * 3;
        while let Ok((role, addr, res)) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            match res {
                Ok(board_role) => {
                    let r = board_role.as_deref().and_then(Role::from_key).unwrap_or(role);
                    found = Some((r, addr));
                    break;
                }
                Err(e) => errs.push(e),
            }
        }
        self.busy(None);
        match found {
            Some((role, addr)) => {
                self.toast(Tone::Info, format!("Плата найдена: {} на {addr}", role.name()));
                self.connect(&addr, false, Some(role));
            }
            None => {
                let hint = addrs.first().and_then(|(_, a)| net_hint(a));
                self.edit(|st| st.net_hint = hint.clone());
                self.toast(
                    Tone::Err,
                    format!(
                        "Плата не ответила ни по одному адресу ({}). {}",
                        addrs.iter().map(|(_, a)| a.as_str()).collect::<Vec<_>>().join(", "),
                        hint.unwrap_or_else(|| "Проверьте кабель Ethernet и питание платы.".into())
                    ),
                );
            }
        }
    }

    /// Теневая виртуальная плата для сверки: тот же код прошивки в той же роли, что настоящая.
    /// Пока запущен сервер виртуальной платы, тень не трогаем — у них общее ядро.
    fn shadow_sync(&mut self, role: Option<Role>) {
        let real = !self.st.lock().unwrap_or_else(|e| e.into_inner()).link_virtual;
        if !self.compare || !real || self.vb.is_some() {
            self.shadow_role = None;
            return;
        }
        if role.is_some() && role != self.shadow_role {
            let pg = match role {
                Some(Role::Bz) => Pg14::High,
                Some(Role::Undefined) => Pg14::Bounce,
                _ => Pg14::Low,
            };
            vboard::reset(pg);
            let _ = vboard::take_log();
            self.shadow_role = role;
        }
    }

    /// Тот же кадр — в теневую виртуальную плату; `Some(описание)`, если ответы разошлись.
    fn shadow_diff(&mut self, ex: &Exchange) -> Option<String> {
        if !self.compare || self.shadow_role.is_none() || self.vb.is_some() {
            return None;
        }
        let real = client::decode_command(ex).ok()?;
        let vrx = vboard::process(&ex.tx);
        let _ = vboard::take_log();
        let vex = Exchange { tag: ex.tag, tx: ex.tx.clone(), rx: vrx, ms: 0.0, err: None };
        let virt = match client::decode_command(&vex) {
            Ok(v) => v,
            Err(e) => return Some(format!("виртуальная плата: {e}")),
        };
        let req = pb::CommandRequest::decode(&ex.tx[frame::HEADER..]).ok()?;
        compare_responses(&req.device_id, req.command_code, &real, &virt)
    }

    fn node_or_default(&self) -> &str {
        if self.node_addr.is_empty() {
            node::DEFAULT_ADDR
        } else {
            &self.node_addr
        }
    }

    fn bridge_start(&mut self, ip: &str, ports: &[(Role, u16)]) {
        self.bridge = None;
        let me = std::sync::Mutex::new(self.me.clone());
        let ctx = self.ctx.clone();
        let me2 = std::sync::Mutex::new(self.me.clone());
        let ctx2 = self.ctx.clone();
        let r = Bridge::start(
            ip,
            ports,
            self.bridge_access.clone(),
            move |c| {
                let ok = me.lock().unwrap_or_else(|e| e.into_inner()).send(Job::BridgeCall(c)).is_ok();
                ctx.request_repaint();
                ok
            },
            move |peer, why| {
                let _ = me2.lock().unwrap_or_else(|e| e.into_inner()).send(Job::BridgeDenied(peer, why));
                ctx2.request_repaint();
            },
        );
        match r {
            Ok(b) => {
                let d = b.describe();
                self.bridge = Some(b);
                self.toast(Tone::Ok, format!("Мост для UGCTL: {d}"));
                self.edit(|st| {
                    st.bridge = Some(d);
                    st.bridge_err = None;
                    st.bridge_node_busy = false;
                });
            }
            Err(e) => {
                let node_busy = e.contains("занят")
                    && node::request(self.node_or_default(), &self.node_token, "status", None)
                        .is_ok_and(|r| r.blocks.iter().any(|b| b.state == "running"));
                let msg = if node_busy {
                    format!("{e}: его держит UGCTL Server Node. Студия заменяет узел в регулировке — остановите блоки узла.")
                } else if e.contains("занят") {
                    format!("{e}: его держит другая программа (ugctl-node, grpc-com-server, вторая H7 Studio).")
                } else {
                    e
                };
                self.toast(Tone::Err, format!("Мост для UGCTL не запущен: {msg}"));
                self.edit(|st| {
                    st.bridge = None;
                    st.bridge_err = Some(msg);
                    st.bridge_node_busy = node_busy;
                });
            }
        }
    }

    /// Запрос UGCTL: та же очередь и то же соединение, что у студии.
    fn bridge_call(&mut self, c: bridge::Call) {
        let bridge::Call { role, tag, pb: req_pb, trace, reply } = c;
        let t0 = Instant::now();
        let cmd_err = |msg: String, status: i32| -> Result<Vec<u8>, tonic::Status> {
            Ok(pb::CommandResponse { status, message: msg, read_data: vec![] }.encode_to_vec())
        };
        let fail = |msg: String| -> Result<Vec<u8>, tonic::Status> {
            if tag == frame::TAG_SEND_COMMAND {
                cmd_err(msg, 2)
            } else {
                Err(tonic::Status::unavailable(msg))
            }
        };
        let (board_role, link) = {
            let g = self.st.lock().unwrap_or_else(|e| e.into_inner());
            (
                g.status.as_ref().and_then(|s| s.parameters.get("board_role")).and_then(|r| Role::from_key(r)),
                g.link.clone(),
            )
        };
        let req =
            (tag == frame::TAG_SEND_COMMAND).then(|| pb::CommandRequest::decode(req_pb.as_slice()).ok()).flatten();
        let what = match &req {
            Some(r) => format!("{} {}", pb::cmd_name(r.command_code), r.device_id),
            None => match tag {
                frame::TAG_GET_DEVICES => "GetDevices".into(),
                frame::TAG_GET_BLOCK_STATUS => "GetBlockStatus".into(),
                _ => "?".into(),
            },
        };
        let label = format!("UGCTL [{} → {}] {what}", trace.peer, role.name());
        // значение до записи UGCTL — для строки «было → задано → стало» в журнале регулировки
        let before = req
            .as_ref()
            .filter(|r| r.command_code == pb::CMD_WRITE)
            .and_then(|r| self.st.lock().unwrap_or_else(|e| e.into_inner()).known.get(&r.device_id).copied());
        self.edit(|st| {
            st.bridge_n += 1;
            st.bridge_peer = Some(trace.peer.clone());
        });
        let answer = if self.client.is_none() || link.is_none() {
            fail("H7 Studio не подключена к плате — подключитесь на экране «Связь»".into())
        } else if board_role.is_some_and(|r| r != role) {
            fail(format!(
                "плата сейчас в роли {}, а запрос пришёл на порт {}",
                board_role.map(|r| r.name()).unwrap_or("?"),
                role.name()
            ))
        } else if req.as_ref().is_some_and(|r| r.command_code != pb::CMD_READ) && !self.bridge_writes {
            let t = self.now();
            let line = format!("{label} → отклонено: запись от UGCTL закрыта в H7 Studio");
            if let Some(ses) = &mut self.session {
                ses.log("U", &line);
            }
            self.edit(|st| push_log(st, t, LogSrc::External, vec![line]));
            cmd_err("H7 Studio: запись от UGCTL закрыта (замок 🔒 или «UGCTL только читает»)".into(), 2)
        } else {
            match self.rpc_as(tag, &req_pb, &label, true) {
                None => fail("нет связи с платой".into()),
                Some(ex) => match &ex.err {
                    Some(e) if tag == frame::TAG_SEND_COMMAND => cmd_err(
                        e.clone(),
                        if e.contains("timed out") || e.contains("Resource temporarily") { 3 } else { 2 },
                    ),
                    Some(e) => Err(tonic::Status::unavailable(e.clone())),
                    None => {
                        let body = ex.rx[frame::HEADER..].to_vec();
                        if let (Some(r), Ok(resp)) = (&req, client::decode_command(&ex)) {
                            self.after_ugctl(r, resp, ex.ms, &trace.peer, before);
                        }
                        Ok(body)
                    }
                },
            }
        };
        let (t, ms_all) = (self.now(), t0.elapsed().as_secs_f64() * 1000.0);
        let what_ok = match &answer {
            Ok(_) => what.clone(),
            Err(e) => format!("{what} — {}", e.message()),
        };
        self.edit(|st| st.bridge_last = Some((t, what_ok, ms_all)));
        if tag == frame::TAG_SEND_COMMAND {
            if let (Some(b), Ok(resp)) = (&mut self.bridge, &answer) {
                let us = u32::try_from(t0.elapsed().as_micros()).unwrap_or(u32::MAX);
                let bt = req.as_ref().map_or(0, |r| r.block_type);
                let handler = if self.st.lock().unwrap_or_else(|e| e.into_inner()).link_virtual {
                    "H7 Studio → виртуальная плата"
                } else {
                    "H7 Studio → плата STM32"
                };
                b.trace(role, bt, trace, us, &req_pb, resp, handler);
            }
        }
        let _ = reply.send(answer);
    }

    /// После команды UGCTL: значения на «Регулировке» и в «Устройствах» — как после своей команды.
    fn after_ugctl(
        &mut self,
        r: &pb::CommandRequest,
        resp: pb::CommandResponse,
        ms: f64,
        peer: &str,
        before: Option<f64>,
    ) {
        let device = r.device_id.clone();
        let readback =
            if r.command_code == pb::CMD_WRITE { self.ugctl_write_rec(r, &resp, ms, peer, before) } else { None };
        let (resp, ms, cmd) = if r.command_code != pb::CMD_READ && resp.status == 1 {
            // UGCTL записал: перечитать, чтобы студия показала, что теперь на плате
            match readback.map(Ok).unwrap_or_else(|| self.read_quiet(&device)) {
                Ok((rr, m)) => (rr, m, pb::CMD_READ),
                Err(_) => return,
            }
        } else {
            (resp, ms, r.command_code)
        };
        let res = CmdResult {
            device: device.clone(),
            cmd,
            status: resp.status,
            decoded: frame::decode_read_data(&resp.read_data),
            message: resp.message,
            read_data: resp.read_data,
            ms,
        };
        let t = self.now();
        self.edit(|st| {
            if let (true, Some(v)) = (
                cmd == pb::CMD_READ && res.status == 1,
                res.decoded.as_ref().and_then(|d| frame::value_for(&device, d)),
            ) {
                if !matches!(catalog::kind_of(&device), catalog::Kind::Read | catalog::Kind::Hex) {
                    st.known.insert(device.clone(), v);
                }
                if let Some(w) = st.watch.iter_mut().find(|w| w.id == device) {
                    w.t = t;
                    apply_read(
                        w,
                        &Ok((
                            pb::CommandResponse {
                                status: res.status,
                                message: res.message.clone(),
                                read_data: res.read_data.clone(),
                            },
                            ms,
                        )),
                    );
                }
            }
            st.reads.insert(device, res);
        });
    }

    /// WRITE от UGCTL в журнале регулировки: было → задано → стало, со сверкой, как у своей записи.
    fn ugctl_write_rec(
        &mut self,
        r: &pb::CommandRequest,
        resp: &pb::CommandResponse,
        ms: f64,
        peer: &str,
        before: Option<f64>,
    ) -> Option<(pb::CommandResponse, f64)> {
        let device = r.device_id.clone();
        let (requested, requested_v) = ugctl_requested(r);
        let after = if resp.status == 1 { self.read_quiet(&device).ok() } else { None };
        let (av, at) = read_value(&device, &after);
        let rec = WriteRec {
            t: self.now(),
            device: device.clone(),
            before,
            before_text: before.map(fmt_value).unwrap_or_else(|| "—".into()),
            requested,
            requested_v,
            readback: av,
            readback_text: at,
            status: resp.status,
            message: resp.message.clone(),
            ms,
            by: Some(peer.to_string()),
        };
        if let Some(ses) = &mut self.session {
            ses.write(
                &device,
                &rec.before_text,
                &format!("{} (UGCTL {peer})", rec.requested),
                &rec.readback_text,
                pb::status_name(rec.status),
                rec.ms,
                &rec.message,
            );
        }
        match rec.verified() {
            Some(false) if rec.status != 1 => self.toast(
                Tone::Err,
                format!("UGCTL: {device} = {} — {}: {}", rec.requested, pb::status_name(rec.status), rec.message),
            ),
            Some(false) => self
                .toast(Tone::Err, format!("UGCTL: {device} задано {}, на плате {}", rec.requested, rec.readback_text)),
            _ => {}
        }
        self.edit(|st| {
            if let Some(v) = rec.readback {
                st.known.insert(rec.device.clone(), v);
            }
            st.writes.push_back(rec);
            while st.writes.len() > 300 {
                st.writes.pop_front();
            }
        });
        after
    }

    /// Тихий READ (без записи в журнал обмена) для наблюдения и регулировки.
    fn trial(&mut self) -> Result<Trial, String> {
        if !self.virtual_connected() || !matches!(self.vb.as_ref().map(|v| v.pg14), Some(Pg14::Low)) {
            return Err("Нужна встроенная виртуальная БУ".into());
        }
        let id = "bu_temperature_sensor_1";
        let (mut ms, mut temp) = (0., 0.);
        for _ in 0..10 {
            let (r, t) = self.read_quiet(id)?;
            let d = frame::decode_read_data(&r.read_data)
                .filter(|d| r.status == 1 && d.crc_ok)
                .ok_or("Ошибка статуса или CRC")?;
            temp += frame::value_for(id, &d).ok_or("Нет температуры")?;
            ms += t;
        }
        let generation = self.st.lock().unwrap_or_else(|e| e.into_inner()).vboard_gen;
        Ok(Trial {
            time: chrono::Local::now().format("%F %T%.3f").to_string(),
            generation,
            ms: ms / 10.,
            temp: temp / 10.,
        })
    }

    fn read_quiet(&mut self, id: &str) -> Result<(pb::CommandResponse, f64), String> {
        let bt = self.block_type();
        let req =
            pb::CommandRequest { block_type: bt, device_id: id.into(), command_code: pb::CMD_READ, payload: None };
        let c = self.client.as_mut().ok_or("нет связи")?;
        let ex = c.rpc(frame::TAG_SEND_COMMAND, &req.encode_to_vec());
        let ok = ex.err.is_none();
        self.edit(|st| st.link_q.note(ex.ms, ok));
        if let Some(e) = ex.err.clone() {
            self.lost(e.clone());
            return Err(e);
        }
        client::decode_command(&ex).map(|r| (r, ex.ms))
    }

    fn sample(&mut self, p: Point) {
        if let Some(session) = &mut self.session {
            if let Err(e) = session.point(&p) {
                self.session = None;
                self.edit(|s| s.session_dir = None);
                self.toast(Tone::Err, format!("Запись остановлена: {e}"));
            }
        }
        self.edit(|s| {
            s.points.push_back(Arc::new(p));
            while s.points.len() > 4096 {
                s.points.pop_front();
            }
        });
    }

    fn watch_poll(&mut self) {
        for id in self.watch.clone() {
            if self.client.is_none() {
                return;
            }
            let res = self.read_quiet(&id);
            let t = self.now();
            let mut point = None;
            self.edit(|st| {
                let Some(w) = st.watch.iter_mut().find(|w| w.id == id) else { return };
                w.t = t;
                apply_read(w, &res);
                let valid = w.ok && w.crc_ok;
                point = Some(Point {
                    t,
                    id: id.clone(),
                    value: w.value.filter(|v| valid && v.is_finite()),
                    event: if valid { String::new() } else { w.text.clone() },
                    error: !valid,
                });
            });
            if let Some(p) = point {
                self.sample(p);
            }
        }
    }

    fn adjust(&mut self, device: &str, payload: pb::Payload, requested: String, value: Option<f64>) {
        if self.client.is_none() {
            return self.toast(Tone::Warn, "Нет связи с платой");
        }
        let before = self.read_quiet(device).ok();
        let (bv, bt) = read_value(device, &before);
        let req = pb::CommandRequest {
            block_type: self.block_type(),
            device_id: device.to_string(),
            command_code: pb::CMD_WRITE,
            payload: Some(payload),
        };
        let Some(ex) =
            self.rpc(frame::TAG_SEND_COMMAND, &req.encode_to_vec(), &format!("WRITE {device} = {requested}"))
        else {
            return self.toast(Tone::Warn, "Нет связи с платой");
        };
        let (status, message) = match client::decode_command(&ex) {
            Ok(r) => (r.status, r.message),
            Err(e) => (0, e),
        };
        let after = if status == 1 { self.read_quiet(device).ok() } else { None };
        let (av, at) = read_value(device, &after);
        let rec = WriteRec {
            t: self.now(),
            device: device.to_string(),
            before: bv,
            before_text: bt,
            requested: requested.clone(),
            requested_v: value,
            readback: av,
            readback_text: at,
            status,
            message,
            ms: ex.ms,
            by: None,
        };
        if let Some(ses) = &mut self.session {
            ses.write(
                device,
                &rec.before_text,
                &requested,
                &rec.readback_text,
                pb::status_name(status),
                rec.ms,
                &rec.message,
            );
        }
        match rec.verified() {
            Some(false) if status != 1 => {
                self.toast(Tone::Err, format!("{device}: {} — {}", pb::status_name(status), rec.message))
            }
            Some(false) => {
                self.toast(Tone::Warn, format!("{device}: задано {requested}, прочитано {}", rec.readback_text))
            }
            _ => {}
        }
        let t = rec.t;
        self.edit(|st| {
            if let (Some(w), Some(r)) = (st.watch.iter_mut().find(|w| w.id == device), after.as_ref()) {
                w.t = t;
                apply_read(w, &Ok(r.clone()));
            }
            if let Some(v) = rec.readback {
                st.known.insert(rec.device.clone(), v);
            }
            st.writes.push_back(rec);
            while st.writes.len() > 300 {
                st.writes.pop_front();
            }
        });
    }

    /// Обмен с записью в журнал. `None` — нет соединения.
    fn rpc(&mut self, tag: u8, pb_req: &[u8], what: &str) -> Option<Exchange> {
        self.rpc_as(tag, pb_req, what, false)
    }

    /// `external` — запрос пришёл от UGCTL через мост.
    fn rpc_as(&mut self, tag: u8, pb_req: &[u8], what: &str, external: bool) -> Option<Exchange> {
        let c = self.client.as_mut()?;
        let ex = c.rpc(tag, pb_req);
        let addr = c.addr.clone();
        let t = self.now();
        let (result, ok) = summarize(&ex);
        if let Some(ses) = &mut self.session {
            ses.txn(&addr, what, ex.ms, ok, &result, &ex.tx, &ex.rx);
        }
        let link_ok = ex.err.is_none() || self.expect_close;
        let diff = if tag == frame::TAG_SEND_COMMAND && ex.err.is_none() { self.shadow_diff(&ex) } else { None };
        let event = if external {
            format!("UGCTL · {what}")
        } else if !ok || tag == frame::TAG_SEND_COMMAND {
            what.to_string()
        } else {
            String::new()
        };
        self.sample(Point::rtt(t, ex.ms, event, !ok || diff.is_some()));
        let txn = Txn {
            t,
            tag,
            what: what.to_string(),
            tx: ex.tx.clone(),
            rx: ex.rx.clone(),
            ms: ex.ms,
            result,
            ok,
            external,
            diff: diff.clone(),
        };
        if let Some(d) = &diff {
            let line = format!("≠ вирт.: {what}: {d}");
            if let Some(ses) = &mut self.session {
                ses.log("C", &line);
            }
        }
        let compared = self.compare && tag == frame::TAG_SEND_COMMAND && ex.err.is_none() && self.shadow_role.is_some();
        self.edit(|st| {
            if compared {
                st.compare_n.0 += 1;
                if diff.is_some() {
                    st.compare_n.1 += 1;
                }
            }
            st.link_q.note(ex.ms, link_ok);
            st.txns.push_back(txn);
            while st.txns.len() > 400 {
                st.txns.pop_front();
            }
        });
        if let Some(e) = ex.err.clone() {
            self.lost(e);
        }
        Some(ex)
    }

    fn status(&mut self, log: bool) {
        let Some(ex) = (if log {
            self.rpc(frame::TAG_GET_BLOCK_STATUS, &[], "GetBlockStatus")
        } else {
            // фоновый опрос в журнал не пишем
            let ex = self.client.as_mut().map(|c| c.rpc(frame::TAG_GET_BLOCK_STATUS, &[]));
            if let Some(ex) = &ex {
                let ok = ex.err.is_none();
                self.edit(|st| st.link_q.note(ex.ms, ok));
                if let Some(e) = ex.err.clone() {
                    self.lost(e);
                }
            }
            ex
        }) else {
            return;
        };
        let t = self.now();
        match client::decode_status(&ex) {
            Ok(s) => {
                let role = s.parameters.get("board_role").and_then(|r| Role::from_key(r));
                self.shadow_sync(role);
                self.edit(|st| {
                    st.status = Some(s);
                    st.status_err = None;
                    st.status_t = t;
                })
            }
            Err(e) => self.edit(|st| st.status_err = Some(e)),
        }
    }

    fn devices(&mut self) {
        let Some(ex) = self.rpc(frame::TAG_GET_DEVICES, &[], "GetDevices") else { return };
        if let Ok(d) = client::decode_devices(&ex) {
            let adj: Vec<String> = d
                .devices
                .iter()
                .map(|x| x.id.clone())
                .filter(|id| {
                    matches!(
                        catalog::kind_of(id),
                        catalog::Kind::Db | catalog::Kind::OnOff | catalog::Kind::Code | catalog::Kind::Process
                    )
                })
                .collect();
            self.edit(|st| {
                st.devices = d.devices;
                st.known.clear();
            });
            // начальное состояние регуляторов, чтобы экран «Регулировка» показал, что стоит на плате
            for id in adj {
                if self.client.is_none() {
                    break;
                }
                let (v, _) = read_value(&id, &self.read_quiet(&id).ok());
                if let Some(v) = v {
                    self.edit(|st| {
                        st.known.insert(id, v);
                    });
                }
            }
        }
    }

    fn block_type(&self) -> i32 {
        let st = self.st.lock().unwrap_or_else(|e| e.into_inner());
        st.status.as_ref().map(|s| s.block_type).unwrap_or(0)
    }

    fn command(&mut self, device: &str, cmd: i32, payload: Option<pb::Payload>) {
        let req = pb::CommandRequest {
            block_type: self.block_type(),
            device_id: device.to_string(),
            command_code: cmd,
            payload,
        };
        let what = format!("{} {}", pb::cmd_name(cmd), device);
        let Some(ex) = self.rpc(frame::TAG_SEND_COMMAND, &req.encode_to_vec(), &what) else {
            return self.toast(Tone::Warn, "Нет связи с платой");
        };
        if let Ok(r) = client::decode_command(&ex) {
            let res = CmdResult {
                device: device.to_string(),
                cmd,
                status: r.status,
                decoded: frame::decode_read_data(&r.read_data),
                message: r.message,
                read_data: r.read_data,
                ms: ex.ms,
            };
            if res.status != 1 {
                self.toast(
                    Tone::Warn,
                    format!("{} {device}: {} — {}", pb::cmd_name(cmd), pb::status_name(res.status), res.message),
                );
            }
            self.edit(|st| {
                if let (true, Some(v)) =
                    (cmd == pb::CMD_READ, res.decoded.as_ref().and_then(|d| frame::value_for(device, d)))
                {
                    if !matches!(catalog::kind_of(device), catalog::Kind::Read | catalog::Kind::Hex) {
                        st.known.insert(device.to_string(), v);
                    }
                }
                st.reads.insert(device.to_string(), res.clone());
                st.last_cmd = Some(res);
            });
        }
    }

    fn read(&mut self, bt: i32, id: &str) -> Result<(pb::CommandResponse, f64), String> {
        let req =
            pb::CommandRequest { block_type: bt, device_id: id.into(), command_code: pb::CMD_READ, payload: None };
        let ex = self.rpc(frame::TAG_SEND_COMMAND, &req.encode_to_vec(), &format!("READ {id}")).ok_or("нет связи")?;
        client::decode_command(&ex).map(|r| (r, ex.ms))
    }

    /// Шаги 6–8 START.md, автоматически, против текущего соединения.
    fn checks(&mut self) {
        self.busy(Some("проверки"));
        let mut out: Vec<Check> = vec![];
        let add = |out: &mut Vec<Check>, step: &str, what: &str, got: String, ok: Option<bool>| {
            out.push(Check { step: step.into(), what: what.into(), got, ok })
        };
        let link = self.st.lock().unwrap_or_else(|e| e.into_inner()).link.clone();
        let Some(addr) = link else {
            add(&mut out, "6", "есть соединение с платой", "нет — подключитесь на экране «Связь»".into(), Some(false));
            return self.finish_checks(out);
        };
        add(&mut out, "6", "TCP-соединение", addr.clone(), Some(true));
        let Some(ex) = self.rpc(frame::TAG_GET_BLOCK_STATUS, &[], "проверка: GetBlockStatus") else {
            add(&mut out, "6", "GetBlockStatus", "нет ответа".into(), Some(false));
            return self.finish_checks(out);
        };
        let st = match client::decode_status(&ex) {
            Ok(s) => s,
            Err(e) => {
                add(&mut out, "6", "GetBlockStatus разбирается", e, Some(false));
                return self.finish_checks(out);
            }
        };
        add(&mut out, "6", "GetBlockStatus разбирается", format!("{:.1} мс", ex.ms), Some(true));
        let kind = st.parameters.get("board_kind").cloned().unwrap_or_default();
        add(&mut out, "6", "board_kind = stm32", kind.clone(), Some(kind == "stm32"));
        let role = st.parameters.get("board_role").and_then(|r| Role::from_key(r));
        let expect = {
            let g = self.st.lock().unwrap_or_else(|e| e.into_inner());
            if g.link_virtual {
                g.vboard.map(|(_, p)| p.expect())
            } else {
                g.link_role
            }
        };
        let got_role = role.map(|r| r.key().to_string()).unwrap_or("нет".into());
        match expect {
            Some(e) => add(&mut out, "5/8", &format!("роль = {}", e.key()), got_role, Some(role == Some(e))),
            None => add(&mut out, "5/8", "роль сообщается", got_role, Some(role.is_some())),
        }
        let jumper = st.parameters.get("board_jumper").cloned().unwrap_or_default();
        let jumper_ok = match role {
            Some(Role::Bu) => jumper == "open",
            Some(Role::Bz) => jumper == "closed",
            Some(Role::Undefined) => jumper == "unstable",
            None => false,
        };
        add(&mut out, "5/8", "перемычка согласована с ролью", jumper, Some(jumper_ok));
        let ls = st.link_stats.as_ref();
        add(
            &mut out,
            "6",
            "LinkStats: нет ошибок кадров",
            ls.map(|l| format!("ok {} · ошибок {}", l.frames_ok, l.frame_errors)).unwrap_or("нет поля".into()),
            ls.map(|l| l.frame_errors == 0),
        );
        let bt = st.block_type;
        let role = role.unwrap_or(Role::Undefined);
        let p = role.prefix();
        for (id, need_crc) in [(format!("{p}_controller_firmware"), true), (format!("{p}_server_uptime"), true)] {
            match self.read(bt, &id) {
                Ok((r, ms)) => {
                    let d = frame::decode_read_data(&r.read_data);
                    let ok = r.status == 1 && (!need_crc || d.as_ref().is_some_and(|d| d.crc_ok));
                    let got = format!(
                        "{} · {} · {:.1} мс",
                        pb::status_name(r.status),
                        d.map(|d| d.meaning).unwrap_or_default(),
                        ms
                    );
                    add(&mut out, "6", &format!("READ {id}"), got, Some(ok));
                }
                Err(e) => add(&mut out, "6", &format!("READ {id}"), e, Some(false)),
            }
        }
        if role == Role::Undefined {
            let w = pb::CommandRequest {
                block_type: bt,
                device_id: "bu_rfswitch_s1".into(),
                command_code: pb::CMD_WRITE,
                payload: Some(pb::Payload::Generic(vec![1])),
            };
            match self
                .rpc(frame::TAG_SEND_COMMAND, &w.encode_to_vec(), "проверка: WRITE в UNDEFINED")
                .map(|ex| client::decode_command(&ex))
            {
                Some(Ok(r)) => add(
                    &mut out,
                    "8",
                    "WRITE в UNDEFINED отклоняется",
                    pb::status_name(r.status).into(),
                    Some(r.status != 1),
                ),
                _ => add(&mut out, "8", "WRITE в UNDEFINED отклоняется", "нет ответа".into(), Some(false)),
            }
        } else {
            match self.read(bt, &format!("{p}_block_state")) {
                Ok((r, _)) => add(&mut out, "9.3", &format!("READ {p}_block_state"), r.message, Some(r.status == 1)),
                Err(e) => add(&mut out, "9.3", &format!("READ {p}_block_state"), e, Some(false)),
            }
            for i in 1..=4 {
                let id = format!("{p}_temperature_sensor_{i}");
                let r = self.read(bt, &id);
                let (got, ok) = match r {
                    Ok((r, _)) => {
                        let v = frame::decode_read_data(&r.read_data)
                            .filter(|d| d.body.len() == 4)
                            .map(|d| f32::from_be_bytes([d.body[0], d.body[1], d.body[2], d.body[3]]));
                        let plaus = v.is_some_and(|v| (-55.0..=125.0).contains(&v) && v != 85.0);
                        (v.map(|v| format!("{v:.2} °C")).unwrap_or(r.message), r.status == 1 && plaus)
                    }
                    Err(e) => (e, false),
                };
                add(&mut out, "9.1", &format!("{id}: −55…125 °C, не 85"), got, Some(ok));
            }
            for i in 1..=7 {
                let id = format!("{p}_voltage_indicator_{i}");
                let (got, ok) = match self.read(bt, &id) {
                    Ok((r, _)) => {
                        let v = frame::decode_read_data(&r.read_data)
                            .filter(|d| d.body.len() == 4)
                            .map(|d| f32::from_be_bytes([d.body[0], d.body[1], d.body[2], d.body[3]]));
                        (
                            v.map(|v| format!("{v:.3} В")).unwrap_or(r.message),
                            r.status == 1 && v.is_some_and(|v| (0.0..=5.5).contains(&v)),
                        )
                    }
                    Err(e) => (e, false),
                };
                add(&mut out, "9.2", &format!("{id}: 0…5,5 В"), got, Some(ok));
            }
        }
        match self.rpc(frame::TAG_GET_DEVICES, &[], "проверка: GetDevices").map(|ex| client::decode_devices(&ex))
        {
            Some(Ok(d)) => {
                let foreign: Vec<_> = d
                    .devices
                    .iter()
                    .filter(|x| !x.id.starts_with(p) && role != Role::Undefined)
                    .map(|x| x.id.clone())
                    .collect();
                add(
                    &mut out,
                    "6",
                    "GetDevices: только устройства своей роли",
                    format!(
                        "{} устройств{}",
                        d.devices.len(),
                        if foreign.is_empty() {
                            String::new()
                        } else {
                            format!(", чужие: {}", foreign.join(", "))
                        }
                    ),
                    Some(!d.devices.is_empty() && foreign.is_empty()),
                );
            }
            _ => add(&mut out, "6", "GetDevices", "нет ответа".into(), Some(false)),
        }
        // Битый кадр: плата обязана закрыть соединение и принять новое (tcp_server.c).
        self.expect_close = true;
        let bad = self.rpc(0x7F, &[], "проверка: кадр с неверным тегом");
        self.expect_close = false;
        let closed = bad.is_some_and(|ex| ex.err.is_some());
        let reopened = Client::connect(&addr, self.timeout);
        let ok = closed && reopened.is_ok();
        if let Ok(c) = reopened {
            if self.st.lock().unwrap_or_else(|e| e.into_inner()).link_virtual {
                vboard::set_studio_peer(c.local_addr());
            }
            self.client = Some(c);
            let a = addr.clone();
            self.edit(|st| {
                st.link = Some(a);
                st.status_err = None;
            });
        }
        add(
            &mut out,
            "6",
            "неверный тег: соединение закрыто, новое принято",
            if ok { "да".into() } else { format!("закрыто: {closed}") },
            Some(ok),
        );
        self.finish_checks(out);
    }

    fn finish_checks(&mut self, out: Vec<Check>) {
        let bad = out.iter().filter(|c| c.ok == Some(false)).count();
        let t = self.now();
        self.edit(|st| {
            st.checks = out;
            st.checks_t = Some(t);
        });
        self.busy(None);
        self.toast(
            if bad == 0 { Tone::Ok } else { Tone::Warn },
            if bad == 0 {
                "Проверки: всё прошло".to_string()
            } else {
                format!("Проверки: не прошло {bad}")
            },
        );
    }

    /// Виртуальная плата: все три положения перемычки по очереди, роль и порт по каждому.
    fn role_tour(&mut self) {
        if self.vb.is_none() {
            return self.toast(Tone::Warn, "Сначала запустите виртуальную плату");
        }
        let keep = self.vb.as_ref().map(|v| v.pg14).unwrap_or(Pg14::Low);
        let mut out = vec![];
        for p in [Pg14::Low, Pg14::High, Pg14::Bounce] {
            vboard::reset(p);
            let s = vboard::snapshot();
            let got = Role::from_fw(s.role);
            out.push(Check {
                step: "PG14".into(),
                what: format!("{} → {} {}:{}", p.label(), p.expect().key(), p.expect().ip(), p.expect().port()),
                got: format!(
                    "{} {}.{}.{}.{}:{} · чтений HIGH {}/16 · {}",
                    got.key(),
                    s.ip[0],
                    s.ip[1],
                    s.ip[2],
                    s.ip[3],
                    s.tcp_port,
                    s.high_reads,
                    s.reason()
                ),
                ok: Some(got == p.expect() && s.tcp_port == p.expect().port()),
            });
        }
        vboard::reset(keep);
        self.status(true);
        self.devices();
        let mut g = self.st.lock().unwrap_or_else(|e| e.into_inner());
        g.checks.retain(|c| c.step != "PG14");
        g.checks.extend(out);
        g.checks_t = Some(self.t0.elapsed().as_secs_f64());
        g.rev += 1;
        drop(g);
        self.ctx.request_repaint();
    }

    fn swd_read(&mut self) {
        let Some(o) = &mut self.ocd else { return };
        if !o.alive() {
            self.ocd = None;
            self.edit(|st| st.swd = None);
            return self.toast(Tone::Err, "OpenOCD завершился");
        }
        o.set_read_timeout(Duration::from_secs(2));
        let state = o.state();
        let found = crate::core::boards::detect(self.board, |a| o.read_words(a, 1).ok().map(|v| v[0]));
        let chip = found.map(|f| f.0);
        let idcode = found.map(|f| f.1);
        let image = {
            let st = self.st.lock().unwrap_or_else(|e| e.into_inner());
            st.image
                .clone()
                .filter(|_| st.swd.as_ref().is_some_and(|s| s.idcode == idcode && matches!(s.verified, Some(Ok(_)))))
        };
        let report = image.and_then(|i| crate::core::diag::Report::read(&i, o));
        // регистры той платы, что отвечает; не узнали чип — выбранной
        let list = chip.unwrap_or(self.board).profile().swd_regs();
        let regs: Vec<(String, u32, Option<u32>)> =
            list.into_iter().map(|(n, a)| { let v = o.read_words(a, 1).ok().map(|v| v[0]); (n, a, v) }).collect();
        let mut core_regs = Vec::new();
        let mut disasm = Vec::new();
        if state == "halted" {
            if let Ok(cr) = o.core_regs() {
                if let Some((_, pc)) = cr.iter().find(|r| r.0 == "pc") {
                    let base = pc.saturating_sub(8) & !1;
                    if let Ok(txt) = o.capture(&format!("arm disassemble 0x{base:08x} 20 thumb")) {
                        disasm = txt.lines().map(str::to_string).collect();
                    }
                }
                core_regs = cr;
            }
        }
        let log = o.log_tail(40);
        self.edit(|st| {
            if let Some(s) = &mut st.swd {
                if s.core_regs != core_regs || state != "halted" {
                    s.frames.clear();
                }
                if s.idcode != idcode {
                    s.report = None;
                    s.timing.clear();
                    s.verified = None;
                    s.vectors = None;
                }
                if let Some(r) = &report {
                    if r.0[3] != u32::MAX
                        && r.0[4] != u32::MAX
                        && s.report.as_ref().is_none_or(|old| old.0[1] != r.0[1])
                    {
                        s.timing.push_back((r.0[3], r.0[4]));
                        if s.timing.len() > 240 {
                            s.timing.pop_front();
                        }
                    }
                }
                s.report = report;
                s.state = state;
                s.idcode = idcode;
                s.chip = chip;
                s.regs = regs;
                s.core_regs = core_regs;
                s.disasm = disasm;
                s.log = log;
            }
        });
    }
}

fn sim_swd_regs(snap: &Snapshot) -> Vec<(String, u32, Option<u32>)> {
    let g_idr = ((snap.raw_level as u32 & 1) << 14) | ((snap.bus_dir_write as u32 & 1) << 15);
    let b_odr = (snap.leds[0] as u32 & 1) | ((snap.leds[1] as u32 & 1) << 14);
    let e_odr = (snap.leds[2] as u32 & 1) << 1;
    vec![
        ("RCC_RSR — причина сброса".into(), reg::RCC_RSR, Some(1 << 23)),
        ("GPIOG_IDR — PG14 перемычка, PG0..8 стробы".into(), reg::GPIOG_IDR, Some(g_idr)),
        ("GPIOG_ODR".into(), reg::GPIOG_ODR, Some(g_idr)),
        ("GPIOF_ODR — шина PF0..15".into(), reg::GPIOF_ODR, Some(snap.bus_data_out as u32)),
        ("GPIOF_IDR".into(), reg::GPIOF_IDR, Some(snap.bus_data_out as u32)),
        ("GPIOB_ODR — LD1 PB0, LD2 PB14".into(), reg::GPIOB_ODR, Some(b_odr)),
        ("GPIOE_ODR — LD3 PE1".into(), reg::GPIOE_ODR, Some(e_odr)),
        ("DBGMCU_IDCODE".into(), reg::DBGMCU_IDCODE, Some((0x2003 << 16) | reg::DEV_ID_H743)),
    ]
}

fn push_log(st: &mut State, t: f64, src: LogSrc, lines: Vec<String>) {
    for text in lines {
        match src {
            LogSrc::Port => st.fw_info.apply(&text),
            LogSrc::Virtual => st.vfw_info.apply(&text),
            LogSrc::External => {}
        }
        st.log.push_back(LogLine { t, src, text });
    }
    while st.log.len() > 5000 {
        st.log.pop_front();
    }
}

fn describe_request(tag: u8, tx: &[u8]) -> String {
    let body = if tx.len() >= frame::HEADER { &tx[frame::HEADER..] } else { &[] };
    match tag {
        frame::TAG_SEND_COMMAND => match pb::CommandRequest::decode(body) {
            Ok(req) => {
                let extra = match &req.payload {
                    Some(pb::Payload::SetLedState(p)) => format!(" ({})", if p.state { "вкл" } else { "выкл" }),
                    Some(pb::Payload::SetAttenuator(p)) => format!(" ({:.2} дБ)", p.attenuation_value_db),
                    Some(pb::Payload::Generic(b)) if !b.is_empty() => format!(" [{}]", frame::hex(b)),
                    _ => String::new(),
                };
                format!("{} {}{}", pb::cmd_name(req.command_code), req.device_id, extra)
            }
            Err(_) => "SendCommand (не разобран)".into(),
        },
        frame::TAG_GET_DEVICES => "GetDevices".into(),
        frame::TAG_GET_BLOCK_STATUS => "GetBlockStatus".into(),
        _ => format!("кадр 0x{tag:02x}"),
    }
}

fn push_vboard_events(st: &mut State, t: f64, events: Vec<VEvent>, captured: &mut Vec<Point>) {
    for ev in events {
        match ev {
            VEvent::Connected(peer) => {
                push_log(st, t, LogSrc::External, vec![format!("NET: подключён внешний клиент {peer}")]);
            }
            VEvent::Disconnected(peer) => {
                push_log(st, t, LogSrc::External, vec![format!("NET: отключён внешний клиент {peer}")]);
            }
            VEvent::Frame { peer, tag, tx, rx, ms } => {
                let what = describe_request(tag, &tx);
                let ex = Exchange {
                    tag,
                    tx: tx.clone(),
                    rx: rx.clone(),
                    ms,
                    err: (rx.len() < frame::HEADER).then(|| "соединение закрыто (ошибка кадра)".into()),
                };
                let (result, ok) = summarize(&ex);
                captured.push(Point::rtt(t, ms, format!("Внешний · {what}"), !ok));
                let line = format!("RPC [{peer}] {what} → {result} ({ms:.1} мс)");
                push_log(st, t, LogSrc::External, vec![line]);
                st.txns.push_back(Txn {
                    t,
                    tag,
                    what: format!("[{peer}] {what}"),
                    tx,
                    rx,
                    ms,
                    result,
                    ok,
                    external: true,
                    diff: None,
                });
                while st.txns.len() > 400 {
                    st.txns.pop_front();
                }
            }
        }
    }
}

/// Короткий итог обмена для журнала.
fn summarize(ex: &Exchange) -> (String, bool) {
    if let Some(e) = &ex.err {
        return (e.clone(), false);
    }
    match ex.tag {
        frame::TAG_SEND_COMMAND => match client::decode_command(ex) {
            Ok(r) => (
                format!("{} · {} · read_data {} Б", pb::status_name(r.status), r.message, r.read_data.len()),
                r.status == 1,
            ),
            Err(e) => (e, false),
        },
        frame::TAG_GET_BLOCK_STATUS => match client::decode_status(ex) {
            Ok(s) => (
                format!("role={} · {}", s.parameters.get("board_role").cloned().unwrap_or_default(), s.status_message),
                s.connected,
            ),
            Err(e) => (e, false),
        },
        frame::TAG_GET_DEVICES => match client::decode_devices(ex) {
            Ok(d) => (format!("{} устройств", d.devices.len()), true),
            Err(e) => (e, false),
        },
        _ => ("ответ на неизвестный тег".into(), false),
    }
}

/// Что просил UGCTL: текст для журнала и число для сверки.
fn ugctl_requested(r: &pb::CommandRequest) -> (String, Option<f64>) {
    match &r.payload {
        Some(pb::Payload::SetAttenuator(a)) => {
            let v = a.attenuation_value_db as f64;
            (format!("{} дБ", fmt_value(v)), v.is_finite().then_some(v))
        }
        Some(pb::Payload::SetLedState(l)) => {
            ((if l.state { "вкл" } else { "выкл" }).into(), Some(l.state as u8 as f64))
        }
        Some(pb::Payload::Generic(b)) if catalog::kind_of(&r.device_id) == catalog::Kind::Db && b.len() >= 4 => {
            let v = f32::from_be_bytes([b[0], b[1], b[2], b[3]]) as f64;
            (format!("{} дБ", fmt_value(v)), v.is_finite().then_some(v))
        }
        Some(pb::Payload::Generic(b)) if b.len() == 1 => (b[0].to_string(), Some(b[0] as f64)),
        Some(pb::Payload::Generic(b)) if b.len() == 2 => {
            let v = u16::from_be_bytes([b[0], b[1]]);
            (v.to_string(), Some(v as f64))
        }
        Some(pb::Payload::Generic(b)) => (frame::hex(b), None),
        None => ("—".into(), None),
    }
}

fn read_value(id: &str, r: &Option<(pb::CommandResponse, f64)>) -> (Option<f64>, String) {
    match r {
        Some((resp, _)) if resp.status == 1 => match frame::decode_read_data(&resp.read_data) {
            Some(d) => {
                let v = frame::value_for(id, &d);
                (v, v.map(fmt_value).unwrap_or_else(|| frame::hex(&d.body)))
            }
            None => (None, frame::hex(&resp.read_data)),
        },
        Some((resp, _)) => (None, pb::status_name(resp.status).to_string()),
        None => (None, "—".into()),
    }
}

/// Число без лишних нулей: 10, 10.25, 23.438.
pub fn fmt_value(v: f64) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" {
        "0".into()
    } else {
        s.to_string()
    }
}

fn apply_read(w: &mut WatchItem, res: &Result<(pb::CommandResponse, f64), String>) {
    w.value = None;
    w.crc_ok = true;
    match res {
        Ok((r, ms)) => {
            w.ms = *ms;
            w.ok = r.status == 1;
            if r.status != 1 {
                w.text = format!("{} {}", pb::status_name(r.status), r.message);
                return;
            }
            match frame::decode_read_data(&r.read_data) {
                Some(d) => {
                    w.crc_ok = d.crc_ok;
                    w.value = frame::value_for(&w.id, &d);
                    w.text = match w.value {
                        Some(v) => fmt_value(v),
                        None if !d.meaning.is_empty() => d.meaning.clone(),
                        None => frame::hex(&d.body),
                    };
                    if let Some(v) = w.value {
                        w.hist.push_back((w.t, v));
                        while w.hist.len() > 900 {
                            w.hist.pop_front();
                        }
                    }
                }
                None => {
                    w.value = None;
                    w.text = frame::hex(&r.read_data);
                }
            }
        }
        Err(e) => {
            w.ok = false;
            w.text = e.clone();
        }
    }
}

/// Если компьютер не в подсети платы — сказать, что поправить. Маршрут смотрим через UDP
/// «connect» (пакеты не уходят): ОС выбирает исходный адрес под нужный адрес назначения.
fn net_hint(addr: &str) -> Option<String> {
    let host = addr.rsplit_once(':').map(|(h, _)| h).unwrap_or(addr);
    let target: std::net::Ipv4Addr = host.parse().ok()?;
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    let local = match sock.connect((target, 9)).and_then(|_| sock.local_addr()) {
        Ok(std::net::SocketAddr::V4(a)) => *a.ip(),
        _ => {
            return Some(format!(
                "Нет маршрута до {target}: задайте на сетевом адаптере компьютера 192.168.1.10 / 255.255.255.0."
            ))
        }
    };
    let t = target.octets();
    let l = local.octets();
    if l[..3] != t[..3] {
        Some(format!(
            "Компьютер выходит к {target} с адреса {local}, а не из подсети {}.{}.{}.0/24: задайте на адаптере, к которому подключена плата, 192.168.1.10 / 255.255.255.0.",
            t[0], t[1], t[2]
        ))
    } else {
        None
    }
}

/// Устройства, значения которых меняются сами по себе: их ответы с виртуальной платой не сверяем
/// (как предупреждает HW_MIGRATION.md узла).
fn volatile(id: &str) -> bool {
    [
        "uptime",
        "time_sync",
        "temperature",
        "voltage",
        "event_log",
        "block_state",
        "sd_detector",
        "_serial",
        "_ram",
        "_rom",
        "firmware",
    ]
    .iter()
    .any(|k| id.contains(k))
}

fn compare_responses(id: &str, cmd: i32, real: &pb::CommandResponse, virt: &pb::CommandResponse) -> Option<String> {
    if real.status != virt.status {
        return Some(format!("статус {} ≠ {}", pb::status_name(real.status), pb::status_name(virt.status)));
    }
    if cmd != pb::CMD_READ && cmd != pb::CMD_WRITE || volatile(id) {
        return None;
    }
    if real.read_data != virt.read_data {
        return Some(format!("read_data {} ≠ {}", frame::hex(&real.read_data), frame::hex(&virt.read_data)));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(w: &Worker, secs: f64, what: &str, f: impl Fn(&State) -> bool) -> State {
        let t0 = Instant::now();
        loop {
            let s = w.st.lock().unwrap().clone();
            if f(&s) {
                return s;
            }
            assert!(t0.elapsed().as_secs_f64() < secs, "не дождались: {what}");
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    #[test]
    fn auto_checks_only_on_owned_virtual_link() {
        let mut st =
            State { link: Some("127.0.0.1:1234".into()), vboard: Some((1234, Pg14::Low)), ..Default::default() };
        assert!(!st.virtual_connected());
        st.link_virtual = true;
        assert!(st.virtual_connected());
        st.link = Some("192.168.1.1:1234".into());
        assert!(!st.virtual_connected());
        st.link = None;
        assert!(!st.virtual_connected());
    }

    #[test]
    fn record_two_virtual_sessions() {
        if !vboard::AVAILABLE {
            return;
        }
        let _guard = vboard::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let w = Worker::spawn(egui::Context::default(), 1000, 0);
        w.send(Job::ConnectVirtual { port: 51949, pg14: Pg14::Low, fw_dir: String::new() });
        wait(&w, 15., "виртуальная связь", |s| s.virtual_connected());
        let id = "bu_temperature_sensor_1";
        w.send(Job::Trial);
        let sample = wait(&w, 5., "10 чтений", |s| s.trial.is_some());
        assert!(sample.trial.unwrap().unwrap().ms >= 0.);
        w.send(Job::WatchMs(100));
        w.send(Job::WatchSet(vec![id.into()]));
        let mut values = vec![];
        for temp in [24., 31.] {
            w.send(Job::VTemp(temp));
            w.send(Job::Record(true));
            let started = wait(&w, 5., "начало записи", |s| s.session_dir.is_some());
            let path = std::path::PathBuf::from(started.session_dir.unwrap());
            w.send(Job::Status);
            let start = started.points.back().map_or(0., |p| p.t);
            wait(&w, 5., "датчик", |s| {
                s.points.iter().filter(|p| p.t > start && p.id == id && p.value.is_some()).count() >= 2
            });
            w.send(Job::Record(false));
            wait(&w, 5., "конец записи", |s| s.session_dir.is_none());
            let data = crate::core::scope::load(&path.join("scope.jsonl")).unwrap();
            assert!(data.iter().any(|p| p.id == crate::core::scope::RTT));
            values.push(data.iter().rev().find(|p| p.id == id).unwrap().value.unwrap());
            std::fs::remove_dir_all(path).unwrap();
        }
        assert!(values[1] > values[0], "{values:?}");
        w.send(Job::VStop);
    }

    #[test]
    fn rebuild_and_check_virtual_board() {
        let Some(dir) = vboard::fw_dir() else { return };
        let _guard = vboard::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let w = Worker::spawn(egui::Context::default(), 1200, 0);
        w.send(Job::ConnectVirtual { port: 51948, pg14: Pg14::Low, fw_dir: dir.into() });
        wait(&w, 15.0, "виртуальная плата", |s| s.virtual_connected() && s.busy.is_none());
        w.send(Job::VTest(dir.into()));
        let st = wait(&w, 45.0, "проверки", |s| {
            s.builds.front().is_some_and(|b| b.checks.is_some()) || s.vboard_build_err.is_some()
        });
        assert!(st.builds[0].ok, "{:?} {:?} {:?}", st.vboard_build_err, st.builds, st.checks);
        assert!(st.virtual_connected());
        let temp = std::env::temp_dir().join(format!("h7-bad-source-{}", std::process::id()));
        std::fs::create_dir_all(temp.join("app")).unwrap();
        std::fs::write(temp.join("app/app_main.c"), "#error broken_source_test").unwrap();
        w.send(Job::VTest(temp.clone()));
        let failed = wait(&w, 15.0, "ошибка сборки", |s| s.builds.front().is_some_and(|b| b.root == temp));
        assert_eq!(failed.vboard_gen, st.vboard_gen);
        assert!(failed.builds[0].checks.is_none() && !failed.builds[0].ok);
        w.send(Job::Status);
        wait(&w, 5.0, "ответ предыдущей сборки", |s| {
            s.status_t > failed.status_t && s.status.is_some()
        });
        let _ = std::fs::remove_file(temp.join("app/app_main.c"));
        let _ = std::fs::remove_dir(temp.join("app"));
        let _ = std::fs::remove_dir(temp);
        w.send(Job::VStop);
    }

    /// Плата «перезагружается» посреди работы: студия сама подключается снова,
    /// регулировка пишет, читает обратно и сверяет; наблюдение строит историю.
    #[test]
    fn real_board_flow_reconnect_adjust_watch() {
        if !vboard::AVAILABLE {
            return;
        }
        let _g = vboard::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let port = 51921;
        let addr = format!("127.0.0.1:{port}");
        let vb = VBoard::start(port, Pg14::Low).unwrap();
        let w = Worker::spawn(egui::Context::default(), 800, 0);
        w.send(Job::AutoReconnect(true));
        w.send(Job::WatchMs(100));
        w.send(Job::Connect(Role::Bu, addr.clone()));
        let s = wait(&w, 5.0, "подключение", |s| s.link.is_some() && !s.devices.is_empty());
        assert!(s.devices.iter().any(|d| d.id == "bu_attenuator_sd"));

        w.send(Job::WatchSet(vec!["bu_attenuator_sd".into(), "bu_temperature_sensor_1".into()]));
        w.send(Job::Adjust {
            device: "bu_attenuator_sd".into(),
            payload: catalog::payload_for("bu_attenuator_sd", 12.5).unwrap(),
            requested: "12.5 дБ".into(),
            value: Some(12.5),
        });
        let s = wait(&w, 5.0, "запись в журнале", |s| !s.writes.is_empty());
        let r = &s.writes[0];
        assert_eq!(r.status, 1, "{}", r.message);
        assert_eq!(r.readback, Some(12.5));
        assert_eq!(r.verified(), Some(true));
        wait(&w, 5.0, "история наблюдения", |s| s.watch.iter().all(|x| x.hist.len() >= 3));

        // «перезагрузка»: сервер пропал и вернулся на том же адресе
        drop(vb);
        std::thread::sleep(Duration::from_millis(400));
        wait(&w, 5.0, "обрыв замечен", |s| s.link.is_none() && s.reconnect.is_some());
        let _vb = VBoard::start(port, Pg14::Low).unwrap();
        let s =
            wait(&w, 10.0, "связь восстановлена", |s| s.link.is_some() && s.link_q.reconnects == 1);
        assert_eq!(s.link.as_deref(), Some(addr.as_str()));
        assert!(s.reconnect.is_none());
    }

    fn adj(w: &Worker, id: &str, v: f64) {
        w.send(Job::Adjust {
            device: id.into(),
            payload: catalog::payload_for(id, v).unwrap(),
            requested: v.to_string(),
            value: Some(v),
        });
    }

    fn cmd(w: &Worker, id: &str, cmd: i32, payload: Option<pb::Payload>) {
        w.send(Job::Command { device: id.into(), cmd, payload });
    }

    /// Всё, что умеет UGCTL по протоколу, кроме памяти: коды, процесс, SYSTEM, BLOCK_STATE,
    /// журнал событий и TIME_SYNC — против настоящего кода прошивки, роли БУ и БЗ.
    #[test]
    fn protocol_panels_bu_and_bz() {
        use crate::core::blockinfo as bi;
        if !vboard::AVAILABLE {
            return;
        }
        let _g = vboard::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let port = 51923;
        let addr = format!("127.0.0.1:{port}");
        let w = Worker::spawn(egui::Context::default(), 800, 0);

        // БУ: МКВЧ A1, процесс ослабления, SYSTEM, состояние блока
        let vb = VBoard::start(port, Pg14::Low).unwrap();
        w.send(Job::Connect(Role::Bu, addr.clone()));
        wait(&w, 5.0, "БУ", |s| s.link.is_some() && !s.devices.is_empty());
        adj(&w, "bu_mkvc_a1", 2.0);
        adj(&w, "bu_block_attenuation", 75.5);
        let s = wait(&w, 5.0, "две записи", |s| s.writes.len() >= 2);
        for r in &s.writes {
            assert_eq!(r.verified(), Some(true), "{} {:?} → {:?}", r.device, r.requested_v, r.readback);
        }
        let mut init = 60.0f32.to_le_bytes().to_vec();
        init.extend(120.0f32.to_le_bytes());
        init.extend(0.5f32.to_le_bytes());
        cmd(&w, "bu_block_attenuation", pb::CMD_INIT, Some(pb::Payload::Generic(init)));
        cmd(&w, "bu_block_attenuation", pb::CMD_READ, None);
        let s = wait(&w, 5.0, "INIT", |s| s.known.get("bu_block_attenuation") == Some(&60.0));
        assert_eq!(s.reads["bu_block_attenuation"].status, 1);
        adj(&w, "bu_block_speed_direction", 5.0);
        cmd(&w, "system_controller", pb::CMD_WRITE, Some(pb::Payload::Generic(vec![1])));
        cmd(&w, "bu_block_state", pb::CMD_READ, None);
        let s = wait(&w, 5.0, "BLOCK_STATE", |s| s.reads.contains_key("bu_block_state"));
        let b = bi::block_state(&s.reads["bu_block_state"].decoded.as_ref().unwrap().body).unwrap();
        assert!(b.status & 0x80 != 0, "READY");
        assert!(b.status & 0x10 != 0, "BUSY после ПУСК");
        cmd(&w, "system_controller", pb::CMD_WRITE, Some(pb::Payload::Generic(vec![0])));
        cmd(&w, "bu_event_log", pb::CMD_READ, None);
        let s = wait(&w, 5.0, "журнал", |s| s.reads.contains_key("bu_event_log"));
        let (total, ev) = bi::event_log(&s.reads["bu_event_log"].decoded.as_ref().unwrap().body).unwrap();
        assert!(total >= 1 && ev.iter().any(|e| e.code == 0x01), "BOOT в журнале");
        cmd(&w, "bu_time_sync", pb::CMD_PARAM, Some(pb::Payload::Generic(bi::time_sync_payload(1_774_094_400_000))));
        cmd(&w, "bu_time_sync", pb::CMD_READ, None);
        let s = wait(&w, 5.0, "время", |s| s.reads.contains_key("bu_time_sync"));
        let (_, _, ms) = bi::time_sync(&s.reads["bu_time_sync"].decoded.as_ref().unwrap().body).unwrap();
        assert!((1_774_094_400_000..1_774_094_500_000).contains(&ms));
        w.send(Job::Disconnect);
        w.send(Job::ClearWrites);
        drop(vb);
        std::thread::sleep(Duration::from_millis(400));

        // БЗ: ЛЗП (2 байта BE), МВОК, корректор АЧХ
        let _vb = VBoard::start(port, Pg14::High).unwrap();
        w.send(Job::Connect(Role::Bz, addr));
        wait(&w, 5.0, "БЗ", |s| s.link.is_some() && s.devices.iter().any(|d| d.id == "bz_lzp"));
        adj(&w, "bz_lzp", 700.0);
        adj(&w, "bz_mvok_2", 9.0);
        adj(&w, "bz_afc_corrector", 200.0);
        let s = wait(&w, 5.0, "три записи БЗ", |s| s.writes.len() >= 3);
        for r in &s.writes {
            assert_eq!(r.verified(), Some(true), "{} {:?} → {:?}", r.device, r.requested_v, r.readback);
        }
    }

    /// Плата занята другим клиентом (TCP принят, ответа нет), а узел сообщает, что её держит его блок БУ:
    /// студия не считает это подключением и называет виновника.
    #[test]
    fn busy_board_held_by_node() {
        use std::io::{BufRead, BufReader, Write};
        let board = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let board_addr = board.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            let mut keep = vec![];
            for c in board.incoming().flatten() {
                keep.push(c); // принимает и молчит, как прошивка, занятая другим клиентом
            }
        });
        let nodel = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let node_addr = nodel.local_addr().unwrap().to_string();
        let ba = board_addr.clone();
        std::thread::spawn(move || {
            for c in nodel.incoming().flatten() {
                let mut r = BufReader::new(c.try_clone().unwrap());
                let mut l = String::new();
                let _ = r.read_line(&mut l);
                let mut c = c;
                let _ = writeln!(
                    c,
                    r#"{{"ok":true,"message":"ok","blocks":[{{"block":"BU","state":"running","port":50051,"backend":"Плата STM32 → {ba}","detail":""}}]}}"#
                );
            }
        });
        let w = Worker::spawn(egui::Context::default(), 300, 0);
        w.send(Job::NodeCfg(node_addr, String::new()));
        w.send(Job::Connect(Role::Bu, board_addr));
        let s = wait(&w, 5.0, "диагноз", |s| s.board_busy_node.is_some());
        assert!(s.link.is_none());
        assert_eq!(s.board_busy_node.as_deref(), Some("BU"));
        assert!(s.net_hint.unwrap_or_default().contains("UGCTL Server Node"));
    }

    /// UGCTL без узла: gRPC-клиент (как UGCTL) ходит в мост студии, студия — в виртуальную плату.
    /// Статус, чтение, запрет записи замком, запись, трасса, чужой порт и значение на «Регулировке».
    #[test]
    fn ugctl_bridge_without_node() {
        if !vboard::AVAILABLE {
            return;
        }
        use prost::Message;
        let _g = vboard::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let port = 51935;
        let _vb = VBoard::start(port, Pg14::Low).unwrap();
        let w = Worker::spawn(egui::Context::default(), 800, 0);
        w.send(Job::Connect(Role::Bu, format!("127.0.0.1:{port}")));
        wait(&w, 5.0, "подключение", |s| s.link.is_some() && s.status.is_some());
        let listeners = [(); 2].map(|_| std::net::TcpListener::bind("127.0.0.1:0").unwrap());
        let [bu_port, bz_port] = listeners.each_ref().map(|listener| listener.local_addr().unwrap().port());
        drop(listeners);
        w.send(Job::Bridge(Some(("127.0.0.1".into(), vec![(Role::Bu, bu_port), (Role::Bz, bz_port)]))));
        wait(&w, 5.0, "мост", |s| s.bridge.is_some());

        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let call_tok =
            |port: u16, method: &str, body: Vec<u8>, token: Option<&str>| -> Result<Vec<u8>, tonic::Status> {
                rt.block_on(async {
                    let ch = tonic::transport::Endpoint::from_shared(format!("http://127.0.0.1:{port}"))
                        .unwrap()
                        .connect()
                        .await
                        .map_err(|e| tonic::Status::unavailable(e.to_string()))?;
                    let mut g = tonic::client::Grpc::new(ch);
                    g.ready().await.map_err(|e| tonic::Status::unavailable(e.to_string()))?;
                    let path = format!("/{}/{method}", bridge::SERVICE).parse().unwrap();
                    let mut req = tonic::Request::new(body);
                    if let Some(t) = token {
                        req.metadata_mut().insert(bridge::TOKEN_HEADER, t.parse().unwrap());
                    }
                    g.unary(req, path, crate::core::bridge::test_codec()).await.map(|r| r.into_inner())
                })
            };
        let call = |port: u16, method: &str, body: Vec<u8>| call_tok(port, method, body, None);
        let send = |id: &str, code: i32, payload: Option<pb::Payload>| -> pb::CommandResponse {
            let req =
                pb::CommandRequest { block_type: pb::BLOCK_BU, device_id: id.into(), command_code: code, payload };
            pb::CommandResponse::decode(call(bu_port, "SendCommand", req.encode_to_vec()).unwrap().as_slice()).unwrap()
        };

        let st =
            pb::GetBlockStatusResponse::decode(call(bu_port, "GetBlockStatus", vec![]).unwrap().as_slice()).unwrap();
        assert_eq!(st.parameters.get("board_role").map(String::as_str), Some("BU"));
        let devs = pb::GetDeviceResponse::decode(call(bu_port, "GetDevices", vec![]).unwrap().as_slice()).unwrap();
        assert!(devs.devices.len() > 10);
        assert_eq!(send("bu_controller_firmware", pb::CMD_READ, None).status, 1);

        // запись закрыта, пока студия не разрешила
        w.send(Job::BridgeWrites(false));
        let r = send("bu_attenuator_msv", pb::CMD_WRITE, catalog::payload_for("bu_attenuator_msv", 9.0));
        assert_eq!(r.status, 2);
        assert!(r.message.contains("закрыта"), "{}", r.message);

        w.send(Job::BridgeWrites(true));
        wait(&w, 2.0, "запись открыта", |s| s.bridge_writes);
        let r = send("bu_attenuator_msv", pb::CMD_WRITE, catalog::payload_for("bu_attenuator_msv", 9.0));
        assert_eq!(r.status, 1, "{}", r.message);
        let s = wait(&w, 3.0, "значение на Регулировке", |s| {
            s.known.get("bu_attenuator_msv") == Some(&9.0)
        });
        assert!(s
            .txns
            .iter()
            .any(|t| t.external && t.what.starts_with("UGCTL") && t.what.contains("WRITE bu_attenuator_msv")));
        assert!(s.bridge_n >= 5);
        assert!(s.bridge_last.is_some());
        // запись UGCTL — в журнале регулировки: было → задано → стало
        let rec = s.writes.iter().rev().find(|w| w.device == "bu_attenuator_msv").expect("запись UGCTL в журнале");
        assert!(rec.by.is_some());
        assert_eq!(rec.readback, Some(9.0));
        assert_eq!(rec.verified(), Some(true));
        // вне диапазона прошивка отказывает, журнал это показывает
        let r = send(
            "bu_attenuator_msv",
            pb::CMD_WRITE,
            Some(pb::Payload::SetAttenuator(pb::SetAttenuatorPayload { attenuation_value_db: 200.0 })),
        );
        assert_eq!(r.status, 2, "{}", r.message);
        assert!(r.message.contains("out of range"), "{}", r.message);
        let s = wait(&w, 3.0, "отказ в журнале", |s| {
            s.writes.back().is_some_and(|w| w.status == 2 && w.by.is_some())
        });
        assert_eq!(s.writes.back().unwrap().verified(), Some(false));
        assert_eq!(s.known.get("bu_attenuator_msv"), Some(&9.0));

        // токен: без него и с чужим — отказ, с верным — проходит
        w.send(Job::BridgeAccess(bridge::Access { private_only: true, token: Some("t-123".into()) }));
        wait(&w, 2.0, "токен", |s| s.bridge_token);
        assert_eq!(call(bu_port, "GetBlockStatus", vec![]).unwrap_err().code(), tonic::Code::Unauthenticated);
        assert_eq!(
            call_tok(bu_port, "GetBlockStatus", vec![], Some("nope")).unwrap_err().code(),
            tonic::Code::Unauthenticated
        );
        assert!(call_tok(bu_port, "GetBlockStatus", vec![], Some("t-123")).is_ok());
        wait(&w, 2.0, "отказ учтён", |s| s.bridge_denied >= 2);
        w.send(Job::BridgeAccess(bridge::Access { private_only: true, token: None }));
        wait(&w, 2.0, "без токена", |s| !s.bridge_token);

        // порт БЗ, а плата в роли БУ — честный отказ
        let e = call(bz_port, "GetBlockStatus", vec![]).unwrap_err();
        assert_eq!(e.code(), tonic::Code::Unavailable);
        assert!(e.message().contains("роли"), "{}", e.message());
        // неизвестный метод
        assert_eq!(call(bu_port, "Nope", vec![]).unwrap_err().code(), tonic::Code::Unimplemented);

        // второй мост на тех же портах не встанет и скажет почему
        let again = Bridge::start("127.0.0.1", &[(Role::Bu, bu_port)], Default::default(), |_| true, |_, _| {});
        assert!(again.err().unwrap().contains("занят"));

        w.send(Job::Bridge(None));
        wait(&w, 2.0, "мост остановлен", |s| s.bridge.is_none());
        assert!(call(bu_port, "GetBlockStatus", vec![]).is_err());
    }

    /// Обрыв и возврат: плата пропала — UGCTL сразу получает ошибку (не зависает),
    /// студия переподключается сама, и мост снова отвечает; перезапуск моста — то же.
    #[test]
    fn ugctl_bridge_survives_board_and_bridge_restart() {
        if !vboard::AVAILABLE {
            return;
        }
        use prost::Message;
        let _g = vboard::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let port = 51937;
        let vb = VBoard::start(port, Pg14::Low).unwrap();
        let w = Worker::spawn(egui::Context::default(), 800, 0);
        w.send(Job::Connect(Role::Bu, format!("127.0.0.1:{port}")));
        wait(&w, 5.0, "подключение", |s| s.link.is_some() && s.status.is_some());
        let bu_port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let bridge_on = || w.send(Job::Bridge(Some(("127.0.0.1".into(), vec![(Role::Bu, bu_port)]))));
        bridge_on();
        wait(&w, 5.0, "мост", |s| s.bridge.is_some());

        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let read = || -> Result<i32, tonic::Status> {
            rt.block_on(async {
                let ch = tonic::transport::Endpoint::from_shared(format!("http://127.0.0.1:{bu_port}"))
                    .unwrap()
                    .connect_timeout(Duration::from_secs(2))
                    .timeout(Duration::from_secs(3))
                    .connect()
                    .await
                    .map_err(|e| tonic::Status::unavailable(e.to_string()))?;
                let mut g = tonic::client::Grpc::new(ch);
                g.ready().await.map_err(|e| tonic::Status::unavailable(e.to_string()))?;
                let req = pb::CommandRequest {
                    block_type: pb::BLOCK_BU,
                    device_id: "bu_controller_firmware".into(),
                    command_code: pb::CMD_READ,
                    payload: None,
                };
                let path = format!("/{}/SendCommand", bridge::SERVICE).parse().unwrap();
                let r =
                    g.unary(tonic::Request::new(req.encode_to_vec()), path, crate::core::bridge::test_codec()).await?;
                Ok(pb::CommandResponse::decode(r.into_inner().as_slice()).unwrap().status)
            })
        };
        assert_eq!(read().unwrap(), 1);

        // плата пропала: ответ приходит быстро и честно
        drop(vb);
        // её сокеты закрываются за один тайм-аут чтения (200 мс)
        std::thread::sleep(Duration::from_millis(450));
        let t = Instant::now();
        let r = read();
        assert!(t.elapsed() < Duration::from_secs(4), "мост завис на {:?}", t.elapsed());
        assert!(r.is_err() || r.as_ref().is_ok_and(|s| *s != 1), "{r:?}");
        wait(&w, 3.0, "студия заметила обрыв", |s| s.link.is_none());

        // плата вернулась на тот же порт — студия переподключилась сама
        let _vb = VBoard::start(port, Pg14::Low).unwrap();
        wait(&w, 10.0, "переподключение", |s| s.link.is_some());
        let mut ok = false;
        for _ in 0..20 {
            if read().is_ok_and(|s| s == 1) {
                ok = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        assert!(ok, "мост не ожил после возврата платы");

        // перезапуск моста: клиент UGCTL просто подключается снова
        w.send(Job::Bridge(None));
        wait(&w, 2.0, "мост остановлен", |s| s.bridge.is_none());
        assert!(read().is_err());
        bridge_on();
        wait(&w, 5.0, "мост снова", |s| s.bridge.is_some());
        assert_eq!(read().unwrap(), 1);
        w.send(Job::Bridge(None));
    }

    /// Сверка с виртуальной платой: одинаковый код прошивки — расхождений нет;
    /// разный read_data — расхождение, но аптайм не сверяется.
    #[test]
    fn compare_with_virtual() {
        let ok = pb::CommandResponse { status: 1, read_data: vec![1, 2], ..Default::default() };
        let other = pb::CommandResponse { status: 1, read_data: vec![1, 3], ..Default::default() };
        assert!(compare_responses("bu_attenuator_sd", pb::CMD_READ, &ok, &other).is_some());
        assert!(compare_responses("bu_server_uptime", pb::CMD_READ, &ok, &other).is_none());
        if !vboard::AVAILABLE {
            return;
        }
        let _g = vboard::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let port = 51925;
        let _vb = VBoard::start(port, Pg14::Low).unwrap();
        let w = Worker::spawn(egui::Context::default(), 800, 0);
        w.send(Job::Compare(true));
        w.send(Job::Connect(Role::Bu, format!("127.0.0.1:{port}")));
        wait(&w, 5.0, "подключение", |s| s.link.is_some() && !s.devices.is_empty());
        adj(&w, "bu_attenuator_msv", 7.0);
        cmd(&w, "bu_rfswitch_s3", pb::CMD_READ, None);
        let s = wait(&w, 5.0, "сверка", |s| s.compare_n.0 >= 2);
        assert_eq!(s.compare_n.1, 0, "{:?}", s.txns.iter().filter_map(|t| t.diff.clone()).collect::<Vec<_>>());
    }

    #[test]
    fn values_print_short() {
        assert_eq!(fmt_value(10.0), "10");
        assert_eq!(fmt_value(10.25), "10.25");
        assert_eq!(fmt_value(-0.0), "0");
    }
}
