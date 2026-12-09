//! Виртуальная плата: настоящий код прошивки `app/` (собран в build.rs) поверх модели HAL
//! `vboard/hal_mock.c`. Слушает TCP на 127.0.0.1, как плата на своём порту, поэтому к ней
//! подключаются и студия, и `ugctl-node backend BU stm32 127.0.0.1:<порт>`.

use super::catalog::Role;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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

pub const AVAILABLE: bool = cfg!(not(no_vboard));

/// Папка прошивки, из которой собрана виртуальная плата.
pub fn fw_dir() -> Option<&'static str> {
    option_env!("H7_FW_DIR")
}

/// Код прошивки один на процесс (глобальные переменные C): всё идёт через этот замок.
#[cfg(not(no_vboard))]
struct Core {
    t0: Instant,
    log_tail: Vec<u8>,
}

#[cfg(not(no_vboard))]
static CORE: Mutex<Option<Core>> = Mutex::new(None);

#[cfg(not(no_vboard))]
fn with_core<R>(f: impl FnOnce(&mut Core) -> R) -> R {
    let mut g = CORE.lock().unwrap_or_else(|e| e.into_inner());
    let c = g.get_or_insert_with(|| Core { t0: Instant::now(), log_tail: vec![] });
    // SAFETY: вызовы C под замком CORE, по одному.
    unsafe { ffi::vb_set_time(c.t0.elapsed().as_millis() as u32 + 1000) };
    f(c)
}

/// Обработать кадр так, как его обработала бы плата.
pub fn process(frame_in: &[u8]) -> Vec<u8> {
    #[cfg(not(no_vboard))]
    {
        with_core(|_| {
            let mut out = vec![0u8; 20 * 1024];
            // SAFETY: буферы живы на время вызова, длины переданы честно.
            let n = unsafe { ffi::vb_process_frame(frame_in.as_ptr(), frame_in.len(), out.as_mut_ptr(), out.len()) };
            out.truncate(n);
            out
        })
    }
    #[cfg(no_vboard)]
    {
        let _ = frame_in;
        vec![]
    }
}

pub fn snapshot() -> Snapshot {
    #[allow(unused_mut)]
    let mut s = Snapshot::default();
    #[cfg(not(no_vboard))]
    with_core(|_| unsafe { ffi::vb_snapshot(&mut s) });
    s
}

/// Строки лога USART3 виртуальной платы, накопленные с прошлого вызова.
pub fn take_log() -> Vec<String> {
    #[cfg(not(no_vboard))]
    {
        with_core(|c| {
            let mut buf = vec![0u8; 16384];
            // SAFETY: буфер жив, cap = его длина.
            let n = unsafe { ffi::vb_take_log(buf.as_mut_ptr(), buf.len()) };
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
    }
    #[cfg(no_vboard)]
    vec![]
}

pub fn set_temp(c: f32) {
    #[cfg(not(no_vboard))]
    with_core(|_| unsafe { ffi::vb_set_temp_c(c) });
    #[cfg(no_vboard)]
    let _ = c;
}

pub fn external_interrupt() {
    #[cfg(not(no_vboard))]
    with_core(|_| unsafe { ffi::vb_external_interrupt() });
}

/// Перезапуск виртуальной платы с перемычкой `pg14` (backup-регистры сохраняются).
pub fn reset(pg14: Pg14) {
    #[cfg(not(no_vboard))]
    with_core(|c| unsafe { ffi::vb_reset(pg14.code(), c.t0.elapsed().as_millis() as u32 + 1000) });
    #[cfg(no_vboard)]
    let _ = pg14;
}

fn step() {
    #[cfg(not(no_vboard))]
    with_core(|_| unsafe { ffi::vb_step_10ms() });
}

/// События внешних клиентов (ugctl-node / UGCTL), подключённых к виртуальной плате.
#[derive(Clone, Debug)]
pub enum VEvent {
    Connected(String),
    Disconnected(String),
    Frame {
        peer: String,
        tag: u8,
        tx: Vec<u8>,
        rx: Vec<u8>,
        ms: f64,
    },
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
pub struct VBoard {
    stop: Arc<AtomicBool>,
    pub port: u16,
    pub pg14: Pg14,
}

impl VBoard {
    pub fn start(port: u16, pg14: Pg14) -> Result<VBoard, String> {
        if !AVAILABLE {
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

#[cfg(all(test, not(no_vboard)))]
mod tests {
    use super::*;
    use crate::core::client::{self, Client};
    use crate::core::frame;
    use crate::core::pb;
    use prost::Message;

    /// Один тест на всё: код прошивки — глобальное состояние, параллельно гонять нельзя.
    #[test]
    fn firmware_over_tcp_all_roles() {
        let vb = VBoard::start(51900, Pg14::Low).unwrap();
        let mut c = Client::connect(&vb.addr(), Duration::from_secs(2)).unwrap();
        set_studio_peer(c.local_addr());
        let _ = take_events();

        let st = client::decode_status(&c.rpc(frame::TAG_GET_BLOCK_STATUS, &[])).unwrap();
        assert_eq!(st.parameters.get("board_role").map(String::as_str), Some("BU"));
        assert_eq!(st.parameters.get("board_kind").map(String::as_str), Some("stm32"));
        assert!(take_events().is_empty(), "собственный клиент студии не попадает во внешние события");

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
        assert_eq!(r.read_data, vec![0x01, 0x01, 0x00, 0x01, 0x0b, 0x01, 0x1a, 0xfa, 0x74]);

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
    }
}
