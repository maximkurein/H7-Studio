//! Лог USART3 (ST-Link VCP, 115200 8N1): список портов, фоновое чтение строк и
//! отправка команд прошивке (у Rust-прототипов `v`, `r`, `s`).

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const LOG_BAUD: u32 = 115_200;

#[derive(Clone, Debug)]
pub struct PortInfo {
    pub name: String,
    pub desc: String,
}

pub fn list_ports() -> Vec<PortInfo> {
    let mut v: Vec<PortInfo> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        // на macOS у каждого порта есть пара tty.* / cu.*: берём cu.*
        .filter(|p| !p.port_name.contains("/tty."))
        .map(|p| {
            let desc = match p.port_type {
                serialport::SerialPortType::UsbPort(u) => {
                    let name = u.product.unwrap_or_default();
                    let stlink = u.vid == 0x0483;
                    format!("{}{}", if stlink { "ST-Link VCP · " } else { "" }, name)
                }
                _ => String::new(),
            };
            PortInfo { name: p.port_name, desc }
        })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

pub struct LogPort {
    stop: Arc<AtomicBool>,
    pub error: Arc<Mutex<Option<String>>>,
    /// Вторая ручка того же порта для команд прошивке (`v`, `r`, `s`).
    writer: Mutex<Box<dyn serialport::SerialPort>>,
}

impl LogPort {
    pub fn open(name: &str, sink: Arc<Mutex<Vec<String>>>) -> Result<LogPort, String> {
        let mut port = serialport::new(name, LOG_BAUD)
            .timeout(Duration::from_millis(50))
            .open()
            .map_err(|e| format!("{name}: {e} (порт занят другой программой?)"))?;
        let writer = Mutex::new(port.try_clone().map_err(|e| format!("{name}: {e}"))?);
        let stop = Arc::new(AtomicBool::new(false));
        let error = Arc::new(Mutex::new(None));
        let (stop2, err2) = (stop.clone(), error.clone());
        std::thread::Builder::new()
            .name("usart3-log".into())
            .spawn(move || {
                let mut line: Vec<u8> = vec![];
                let mut buf = [0u8; 512];
                while !stop2.load(Ordering::Relaxed) {
                    match port.read(&mut buf) {
                        Ok(n) => {
                            for &b in &buf[..n] {
                                if b == b'\n' {
                                    let s = String::from_utf8_lossy(&line).trim_end_matches('\r').to_string();
                                    line.clear();
                                    if !s.is_empty() {
                                        sink.lock().unwrap_or_else(|e| e.into_inner()).push(s);
                                    }
                                } else if line.len() < 512 {
                                    line.push(b);
                                }
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
                        Err(e) => {
                            *err2.lock().unwrap_or_else(|e| e.into_inner()) = Some(e.to_string());
                            break;
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(LogPort { stop, error, writer })
    }

    /// Отправить байты в VCP (команда прошивке вместе с `\r`).
    pub fn send(&self, bytes: &[u8]) -> Result<(), String> {
        use std::io::Write;
        let mut w = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        w.write_all(bytes).and_then(|_| w.flush()).map_err(|e| e.to_string())
    }
}

impl Drop for LogPort {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
