//! H7 Studio — виртуальная плата для Rust-прошивки: ядро `rust/ugctl-core` прошивки поверх
//! программной модели железа, с тем же C-ABI `vb_*`, что `vboard/vboard.h` у C-платы.
//!
//! Студия копирует этот файл во временную папку, дописывает Cargo.toml с path-зависимостью
//! на `<прошивка>/rust/ugctl-core`, собирает `cargo build --release` (cdylib) и грузит через
//! dlopen, как C-плату при горячей пересборке. Версия и вариант прошивки приходят из
//! переменных `H7_VB_FW_VERSION` и `H7_VB_FW_KIND` во время сборки.
//!
//! Обмена nanopb-TCP в Rust-прошивке пока нет: `vb_process_frame` возвращает 0, студия
//! показывает «обмен недоступен». Есть роль по PG14, шаг 10 мс, светодиоды, СТОП, лог и
//! команды VCP (`vb_uart_rx`, расширение ABI: у C-платы его нет).

use std::sync::Mutex;
use ugctl_core::{Board, Hw, Leds, Role, Stats};

const VERSION: &str = env!("H7_VB_FW_VERSION");
const KIND: &str = env!("H7_VB_FW_KIND");

/// Зеркало `vb_snapshot_t` из `vboard/vboard.h` (поле в поле).
#[repr(C)]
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

/// Модель железа для `ugctl-core`: время задаёт студия, лог копится до `vb_take_log`.
struct Sim {
    tick_ms: u32,
    leds: Leds,
    log: Vec<u8>,
}

impl Hw for Sim {
    fn now_ms(&self) -> u32 {
        self.tick_ms
    }
    fn set_leds(&mut self, l: Leds) {
        self.leds = l;
    }
    fn write_log(&mut self, line: &[u8]) {
        if self.log.len() + line.len() <= 16384 {
            self.log.extend_from_slice(line);
        }
    }
}

struct Plate {
    sim: Sim,
    board: Board,
    pg14_mode: u8,
    last_role: Role,
    iwdg_kicks: u32,
    resets: u32,
    stop_level: bool,
    max_late_us: u32,
}

static PLATE: Mutex<Option<Plate>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Plate) -> R) -> Option<R> {
    PLATE.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(f)
}

/// 16 чтений PG14: 0 — все нули (БУ), 1 — все единицы (БЗ), 2 — дребезг (половина единиц).
fn high_reads(mode: u8) -> u8 {
    match mode {
        0 => 0,
        1 => ugctl_core::PG14_SAMPLES,
        _ => ugctl_core::PG14_SAMPLES / 2,
    }
}

#[no_mangle]
pub extern "C" fn vb_reset(pg14_mode: u8, now_ms: u32) {
    let mut g = PLATE.lock().unwrap_or_else(|e| e.into_inner());
    let (last_role, resets) = g.as_ref().map_or((Role::Undefined, 0), |p| (p.board.role, p.resets + 1));
    let mut sim = Sim { tick_ms: now_ms, leds: Leds::default(), log: g.take().map(|p| p.sim.log).unwrap_or_default() };
    // RCC_RSR: первый запуск — питание (POR | PIN | BOR), дальше — программный сброс (SFT).
    let rsr = if resets == 0 { 0x00E0_0000 } else { 0x0100_0000 };
    let board = Board::start(&mut sim, VERSION, high_reads(pg14_mode), Some(rsr));
    *g = Some(Plate { sim, board, pg14_mode, last_role, iwdg_kicks: 0, resets, stop_level: false, max_late_us: 0 });
}

#[no_mangle]
pub extern "C" fn vb_set_time(now_ms: u32) {
    with(|p| p.sim.tick_ms = now_ms);
}

#[no_mangle]
pub extern "C" fn vb_step_10ms() {
    with(|p| {
        p.board.step_10ms(&mut p.sim);
        p.iwdg_kicks = p.iwdg_kicks.wrapping_add(1);
    });
}

/// Обмена nanopb-TCP в Rust-прошивке пока нет: ответа нет, студия закрывает соединение.
#[no_mangle]
pub extern "C" fn vb_process_frame(_inp: *const u8, _in_len: usize, _out: *mut u8, _cap: usize) -> usize {
    0
}

/// # Safety
/// `out` указывает на `vb_snapshot_t` (студия передаёт свою структуру того же layout).
#[no_mangle]
pub unsafe extern "C" fn vb_snapshot(out: *mut Snapshot) {
    if out.is_null() {
        return;
    }
    let s: Snapshot = unsafe { std::mem::zeroed() };
    unsafe { out.write(s) };
    let o = unsafe { &mut *out };
    with(|p| {
        let role = p.board.role;
        let high = p.board.high_reads;
        o.tick_ms = p.sim.tick_ms;
        o.pg14_mode = p.pg14_mode;
        o.leds = [p.sim.leds.heartbeat as u8, p.sim.leds.role as u8, p.sim.leds.fault as u8];
        o.iwdg_kicks = p.iwdg_kicks;
        o.role = role as u8;
        o.last_role = p.last_role as u8;
        o.jumper = match high {
            0 => 0,
            ugctl_core::PG14_SAMPLES => 1,
            _ => 2,
        };
        o.jumper_state = (o.jumper == 2) as u8;
        o.raw_level = (high >= ugctl_core::PG14_SAMPLES / 2) as u8;
        o.high_reads = high;
        o.block_id = role as u8;
        o.proto_block_type = role as u8;
        o.tcp_port = role.port();
        o.ip = role.ip();
        let reason = format!("rust {KIND}: reads={high}/16 jumper={}", ugctl_core::jumper_name(high));
        let n = reason.len().min(63);
        o.reason[..n].copy_from_slice(&reason.as_bytes()[..n]);
    });
}

/// # Safety
/// `out` — буфер длиной `cap`.
#[no_mangle]
pub unsafe extern "C" fn vb_take_log(out: *mut u8, cap: usize) -> usize {
    with(|p| {
        let n = p.sim.log.len().min(cap);
        unsafe { std::ptr::copy_nonoverlapping(p.sim.log.as_ptr(), out, n) };
        p.sim.log.drain(..n);
        n
    })
    .unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn vb_set_temp_c(_c: f32) {}

#[no_mangle]
pub extern "C" fn vb_set_adc_raw(_ch: u8, _raw: u16) {}

#[no_mangle]
pub extern "C" fn vb_set_pg14_live(mode: u8) {
    with(|p| p.pg14_mode = mode);
}

/// СТОП (PD12): каждый вызов — фронт, уровень чередуется.
#[no_mangle]
pub extern "C" fn vb_external_interrupt() {
    with(|p| {
        p.stop_level = !p.stop_level;
        p.board.stop_edge(&mut p.sim, p.stop_level);
    });
}

/// Байты с VCP (команды `v`, `r`, `s`). Расширение ABI, у C-платы его нет.
///
/// # Safety
/// `inp` — буфер длиной `len`.
#[no_mangle]
pub unsafe extern "C" fn vb_uart_rx(inp: *const u8, len: usize) {
    let bytes = unsafe { std::slice::from_raw_parts(inp, len) };
    with(|p| {
        let stats = if KIND == "rust-async" {
            Stats { max_loop_ms: None, max_late_us: Some(p.max_late_us) }
        } else {
            Stats { max_loop_ms: Some(0), max_late_us: None }
        };
        for &b in bytes {
            p.board.rx_byte(&mut p.sim, b, stats);
        }
    });
}
