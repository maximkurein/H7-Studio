//! Поток ввода-вывода: TCP к плате, виртуальная плата, лог USART3, OpenOCD.
//! UI ставит `Job` и читает копию `State`; сам UI никогда не ждёт сеть или порт.

use crate::core::catalog::{self, reg, Role};
use crate::core::client::{self, Client, Exchange};
use crate::core::frame::{self, ReadData};
use crate::core::openocd::{OcdConfig, OpenOcd};
use crate::core::pb::{self, DeviceNode, GetBlockStatusResponse};
use crate::core::serial::LogPort;
use crate::core::vboard::{self, Pg14, Snapshot, VBoard, VEvent};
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
    pub desc: String,
    pub state: String,
    pub sim: bool,
    pub idcode: Option<u32>,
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
}

#[derive(Clone, Debug, Default)]
pub struct State {
    /// Адрес, к которому подключены, и подключены ли к виртуальной плате.
    pub link: Option<String>,
    pub link_virtual: bool,
    pub link_role: Option<Role>,
    pub vboard: Option<(u16, Pg14)>,
    pub vsnap: Option<Snapshot>,
    pub vboard_gen: u32,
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
    pub swd: Option<SwdView>,
    pub checks: Vec<Check>,
    pub checks_t: Option<f64>,
    pub busy: Option<String>,
    pub toasts: Vec<(Tone, String)>,
    pub rev: u64,
}

impl State {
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
    ConnectVirtual(u16, Pg14),
    Disconnect,
    VStop,
    /// Перезапуск виртуальной платы с другой перемычкой.
    VReset(Pg14),
    /// Горячая пересборка `app/` в DLL и подмена виртуальной платы без перезапуска студии.
    VRebuild(std::path::PathBuf, Pg14),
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
    SwdStart(OcdConfig),
    SwdSim,
    SwdStop,
    SwdCmd(&'static str),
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
}

pub struct Worker {
    tx: Sender<Job>,
    st: Arc<Mutex<State>>,
}

impl Worker {
    pub fn spawn(ctx: egui::Context, timeout_ms: u64, poll_ms: u64) -> Worker {
        let (tx, rx) = channel();
        let st = Arc::new(Mutex::new(State::default()));
        let st2 = st.clone();
        std::thread::Builder::new()
            .name("worker".into())
            .spawn(move || Io::new(ctx, st2, timeout_ms, poll_ms).run(rx))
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
    ctx: egui::Context,
    st: Arc<Mutex<State>>,
    t0: Instant,
    client: Option<Client>,
    vb: Option<VBoard>,
    log_sink: Arc<Mutex<Vec<String>>>,
    log_port: Option<LogPort>,
    ocd: Option<OpenOcd>,
    timeout: Duration,
    poll: Duration,
    last_poll: Instant,
    last_v: Instant,
    last_swd: Instant,
}

impl Io {
    fn new(ctx: egui::Context, st: Arc<Mutex<State>>, timeout_ms: u64, poll_ms: u64) -> Io {
        Io {
            ctx,
            st,
            t0: Instant::now(),
            client: None,
            vb: None,
            log_sink: Arc::new(Mutex::new(vec![])),
            log_port: None,
            ocd: None,
            timeout: Duration::from_millis(timeout_ms.max(100)),
            poll: Duration::from_millis(poll_ms),
            last_poll: Instant::now(),
            last_v: Instant::now(),
            last_swd: Instant::now(),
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
            self.edit(|st| {
                st.vsnap = Some(snap);
                push_log(st, t, LogSrc::Virtual, lines);
                push_vboard_events(st, t, events);
            });
        }
        let lines: Vec<String> = std::mem::take(&mut *self.log_sink.lock().unwrap_or_else(|e| e.into_inner()));
        if !lines.is_empty() {
            let t = self.now();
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
        if self.ocd.is_some() && self.last_swd.elapsed() > Duration::from_millis(700) {
            self.last_swd = Instant::now();
            self.swd_read();
        }
    }

    fn job(&mut self, j: Job) {
        match j {
            Job::Connect(role, addr) => {
                self.busy(Some(&format!("подключение к {addr}")));
                self.connect(&addr, false, Some(role));
                self.busy(None);
            }
            Job::ConnectVirtual(port, pg14) => {
                if self.vb.as_ref().is_none_or(|v| v.port != port) {
                    self.vb = None;
                    match VBoard::start(port, pg14) {
                        Ok(v) => {
                            let p = v.port;
                            self.vb = Some(v);
                            let init_mtime = vboard::fw_dir()
                                .map(std::path::Path::new)
                                .and_then(crate::core::editor::latest_app_mtime)
                                .unwrap_or(0);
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
                let addr = self.vb.as_ref().map(|v| v.addr()).unwrap_or_default();
                self.connect(&addr, true, None);
            }
            Job::Disconnect => {
                self.client = None;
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
                self.edit(|st| {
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
            Job::VRebuild(fw_dir, pg14) => {
                self.busy(Some("пересборка виртуальной платы…"));
                let active_pg14 = self.vb.as_ref().map(|v| v.pg14).unwrap_or(pg14);
                match vboard::rebuild_live(&fw_dir, active_pg14) {
                    Ok(info) => {
                        let msg = format!(
                            "Сборка #{} ({}, {:.2} с)",
                            info.gen,
                            info.compiler,
                            info.elapsed_ms as f64 / 1000.0
                        );
                        let t = self.now();
                        let lines = vboard::take_log();
                        let snap = vboard::snapshot();
                        self.edit(|st| {
                            st.vboard_gen = info.gen;
                            st.vboard_built_mtime = info.built_mtime;
                            st.vboard_last_build = Some(msg.clone());
                            st.vboard_build_err = None;
                            st.vsnap = Some(snap);
                            push_log(st, t, LogSrc::Virtual, vec![format!("=== LIVE RELOAD: {msg} ===")] );
                            push_log(st, t, LogSrc::Virtual, lines);
                        });
                        if self.client.is_some() {
                            self.status(true);
                            self.devices();
                        }
                        self.toast(
                            Tone::Ok,
                            format!("Виртуальная плата обновлена ({msg}) — делайте новый запрос в UGCTL"),
                        );
                    }
                    Err(err) => {
                        let short = err.lines().take(2).collect::<Vec<_>>().join(" · ");
                        self.edit(|st| st.vboard_build_err = Some(err));
                        self.toast(Tone::Err, format!("Ошибка пересборки: {short}"));
                    }
                }
                self.busy(None);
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
            Job::SwdStart(cfg) => {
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
        }
    }

    fn connect(&mut self, addr: &str, virt: bool, role: Option<Role>) {
        self.client = None;
        vboard::set_studio_peer(None);
        match Client::connect(addr, self.timeout) {
            Ok(c) => {
                if virt {
                    vboard::set_studio_peer(c.local_addr());
                }
                self.client = Some(c);
                let a = addr.to_string();
                self.edit(|st| {
                    st.link = Some(a);
                    st.link_virtual = virt;
                    st.link_role = role;
                    st.status_err = None;
                });
                self.status(true);
                self.devices();
                self.toast(Tone::Ok, format!("Подключено: {addr}{}", if virt { " (виртуальная плата)" } else { "" }));
            }
            Err(e) => {
                self.edit(|st| {
                    st.link = None;
                    st.status_err = Some(e.clone());
                });
                self.toast(Tone::Err, format!("Нет связи: {e}"));
            }
        }
    }

    /// Обмен с записью в журнал. `None` — нет соединения.
    fn rpc(&mut self, tag: u8, pb_req: &[u8], what: &str) -> Option<Exchange> {
        let c = self.client.as_mut()?;
        let ex = c.rpc(tag, pb_req);
        let t = self.now();
        let (result, ok) = summarize(&ex);
        let txn = Txn {
            t,
            tag,
            what: what.to_string(),
            tx: ex.tx.clone(),
            rx: ex.rx.clone(),
            ms: ex.ms,
            result,
            ok,
            external: false,
        };
        self.edit(|st| {
            st.txns.push_back(txn);
            while st.txns.len() > 400 {
                st.txns.pop_front();
            }
        });
        if ex.err.is_some() {
            self.client = None;
            let e = ex.err.clone().unwrap_or_default();
            self.edit(|st| {
                st.link = None;
                st.status_err = Some(e);
            });
        }
        Some(ex)
    }

    fn status(&mut self, log: bool) {
        let Some(ex) = (if log {
            self.rpc(frame::TAG_GET_BLOCK_STATUS, &[], "GetBlockStatus")
        } else {
            // фоновый опрос в журнал не пишем
            self.client.as_mut().map(|c| c.rpc(frame::TAG_GET_BLOCK_STATUS, &[]))
        }) else {
            return;
        };
        let t = self.now();
        match client::decode_status(&ex) {
            Ok(s) => self.edit(|st| {
                st.status = Some(s);
                st.status_err = None;
                st.status_t = t;
            }),
            Err(e) => {
                if ex.err.is_some() {
                    self.client = None;
                }
                self.edit(|st| {
                    st.status_err = Some(e);
                    if ex.err.is_some() {
                        st.link = None;
                    }
                });
            }
        }
    }

    fn devices(&mut self) {
        let Some(ex) = self.rpc(frame::TAG_GET_DEVICES, &[], "GetDevices") else { return };
        if let Ok(d) = client::decode_devices(&ex) {
            self.edit(|st| st.devices = d.devices);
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
            self.edit(|st| st.last_cmd = Some(res));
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
            add(&mut out, "6", "есть соединение с платой", "нет — подключитесь на Обзоре".into(), Some(false));
            return self.finish_checks(out);
        };
        add(&mut out, "6", "TCP-соединение", addr.clone(), Some(true));
        let Some(ex) = self.rpc(frame::TAG_GET_BLOCK_STATUS, &[], "проверка: GetBlockStatus") else {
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
        let bad = self.rpc(0x7F, &[], "проверка: кадр с неверным тегом");
        let closed = bad.is_some_and(|ex| ex.err.is_some());
        let reopened = Client::connect(&addr, self.timeout);
        let ok = closed && reopened.is_ok();
        if let Ok(c) = reopened {
            if self.st.lock().unwrap_or_else(|e| e.into_inner()).link_virtual {
                vboard::set_studio_peer(c.local_addr());
            }
            self.client = Some(c);
            let a = addr.clone();
            self.edit(|st| st.link = Some(a));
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
        let idcode = o.read_words(reg::DBGMCU_IDCODE, 1).ok().map(|v| v[0]);
        let list: [(&str, u32); 8] = [
            ("RCC_RSR — причина сброса", reg::RCC_RSR),
            ("GPIOG_IDR — PG14 перемычка, PG0..8 стробы", reg::GPIOG_IDR),
            ("GPIOG_ODR", reg::GPIOG_ODR),
            ("GPIOF_ODR — шина PF0..15", reg::GPIOF_ODR),
            ("GPIOF_IDR", reg::GPIOF_IDR),
            ("GPIOB_ODR — LD1 PB0, LD2 PB14", reg::GPIOB_ODR),
            ("GPIOE_ODR — LD3 PE1", reg::GPIOE_ODR),
            ("DBGMCU_IDCODE", reg::DBGMCU_IDCODE),
        ];
        let regs: Vec<(String, u32, Option<u32>)> =
            list.iter().map(|(n, a)| (n.to_string(), *a, o.read_words(*a, 1).ok().map(|v| v[0]))).collect();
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
                s.state = state;
                s.idcode = idcode;
                s.regs = regs;
                if !core_regs.is_empty() {
                    s.core_regs = core_regs;
                }
                if !disasm.is_empty() {
                    s.disasm = disasm;
                }
                s.log = log;
            }
        });
        let _ = catalog::reg::DEV_ID_H743;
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

fn push_vboard_events(st: &mut State, t: f64, events: Vec<VEvent>) {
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
