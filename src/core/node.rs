//! UGCTL Server Node: порт управления узлом (по умолчанию 127.0.0.1:50050).
//!
//! Протокол узла — одна строка JSON на запрос и одна на ответ (`control.rs` в UGCTL_Server_Node):
//! `{"cmd":"status"}`, `{"cmd":"start"|"stop"|"restart","block":"BU"}`, `{"cmd":"subscribe_log"}`.
//! Зачем студии: прошивка платы обслуживает **одного** TCP-клиента. Если блок узла с бэкендом
//! «Плата STM32» держит соединение, студия к плате не достучится — и наоборот. Отсюда студия
//! видит, кто держит плату, может остановить / запустить блок узла и смотреть, какие команды
//! UGCTL шлёт на плату через узел.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const DEFAULT_ADDR: &str = "127.0.0.1:50050";

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct BlockState {
    pub block: String,
    /// `running` | `stopped` | `starting` | `error`
    pub state: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub backend: String,
    #[serde(default)]
    pub detail: String,
}

impl BlockState {
    /// Блок узла сейчас ходит на плату с этим адресом (`Плата STM32 → ip:port`).
    pub fn holds(&self, board_addr: &str) -> bool {
        self.state == "running" && self.backend.contains(board_addr)
    }
    pub fn state_ru(&self) -> &'static str {
        match self.state.as_str() {
            "running" => "работает",
            "stopped" => "остановлен",
            "starting" => "запускается",
            "error" => "ошибка",
            _ => "?",
        }
    }
    pub fn name_ru(&self) -> &'static str {
        match self.block.as_str() {
            "BU" => "БУ",
            "BZ" => "БЗ",
            "BF" => "БФ",
            _ => "?",
        }
    }
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Response {
    pub ok: bool,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub blocks: Vec<BlockState>,
}

fn open(addr: &str, timeout: Duration) -> Result<TcpStream, String> {
    let sa = addr
        .to_socket_addrs()
        .map_err(|e| format!("{addr}: {e}"))?
        .next()
        .ok_or_else(|| format!("{addr}: адрес не разобран"))?;
    let s = TcpStream::connect_timeout(&sa, timeout).map_err(|e| format!("узел {addr}: {e}"))?;
    s.set_read_timeout(Some(Duration::from_secs(4))).ok();
    s.set_write_timeout(Some(Duration::from_secs(2))).ok();
    Ok(s)
}

fn line(cmd: &str, block: Option<&str>, token: &str) -> String {
    let mut v = serde_json::json!({ "cmd": cmd });
    if let Some(b) = block {
        v["block"] = b.into();
    }
    if !token.is_empty() {
        v["token"] = token.into();
    }
    format!("{v}\n")
}

/// Один запрос к узлу. `connect_timeout` короткий: узла может не быть вовсе.
pub fn request(addr: &str, token: &str, cmd: &str, block: Option<&str>) -> Result<Response, String> {
    let mut s = open(addr, Duration::from_millis(400))?;
    s.write_all(line(cmd, block, token).as_bytes()).map_err(|e| e.to_string())?;
    let mut r = BufReader::new(s);
    let mut l = String::new();
    r.read_line(&mut l).map_err(|e| format!("ответ узла: {e}"))?;
    serde_json::from_str::<Response>(&l).map_err(|e| format!("ответ узла не разобран: {e}"))
}

/// Подписка на журнал команд узла: строки складываются в `sink`, состояние блоков — в `blocks`.
pub struct LogSub {
    stop: Arc<AtomicBool>,
    pub error: Arc<Mutex<Option<String>>>,
}

impl LogSub {
    pub fn start(
        addr: &str,
        token: &str,
        sink: Arc<Mutex<Vec<String>>>,
        blocks: Arc<Mutex<Option<Vec<BlockState>>>>,
    ) -> Result<LogSub, String> {
        let mut s = open(addr, Duration::from_millis(800))?;
        s.set_read_timeout(Some(Duration::from_millis(500))).ok();
        s.write_all(line("subscribe_log", None, token).as_bytes()).map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let error = Arc::new(Mutex::new(None));
        let (stop2, err2) = (stop.clone(), error.clone());
        std::thread::Builder::new()
            .name("node-log".into())
            .spawn(move || {
                let mut r = BufReader::new(s);
                let mut l = String::new();
                let mut quiet = 0u32;
                while !stop2.load(Ordering::Relaxed) {
                    l.clear();
                    match r.read_line(&mut l) {
                        Ok(0) => {
                            *err2.lock().unwrap_or_else(|e| e.into_inner()) = Some("узел закрыл соединение".into());
                            break;
                        }
                        Ok(_) => {
                            quiet = 0;
                            if let Some(text) = render(&l, &blocks) {
                                sink.lock().unwrap_or_else(|e| e.into_inner()).push(text);
                            }
                        }
                        Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                            // узел шлёт состояние каждые 2 с: 10 с тишины — связь потеряна
                            quiet += 1;
                            if quiet > 20 {
                                *err2.lock().unwrap_or_else(|e| e.into_inner()) = Some("узел молчит 10 с".into());
                                break;
                            }
                        }
                        Err(e) => {
                            *err2.lock().unwrap_or_else(|e| e.into_inner()) = Some(e.to_string());
                            break;
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(LogSub { stop, error })
    }
}

impl Drop for LogSub {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Строка потока узла → строка лога студии (или `None`, если показывать нечего).
fn render(l: &str, blocks: &Arc<Mutex<Option<Vec<BlockState>>>>) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(l.trim()).ok()?;
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let set_blocks = |b: &serde_json::Value| {
        if let Ok(list) = serde_json::from_value::<Vec<BlockState>>(b.clone()) {
            *blocks.lock().unwrap_or_else(|e| e.into_inner()) = Some(list);
        }
    };
    match v.get("kind").and_then(|k| k.as_str()) {
        Some("log") => Some(format!("NODE {}", s("text"))),
        Some("entry") => {
            let us = v.get("duration_us").and_then(|x| x.as_u64()).unwrap_or(0);
            let ok = v.get("ok").and_then(|x| x.as_bool()).unwrap_or(true);
            Some(format!(
                "NODE {} {} [{}] {} {} → {}{} ({:.1} мс)",
                s("time"),
                s("block"),
                s("client"),
                s("command"),
                s("device_id"),
                s("status"),
                if ok { "" } else { " ОШИБКА" },
                us as f64 / 1000.0
            ))
        }
        Some("status") => {
            set_blocks(v.get("blocks")?);
            None
        }
        Some("lagged") => {
            Some(format!("NODE пропущено строк: {}", v.get("skipped").and_then(|x| x.as_u64()).unwrap_or(0)))
        }
        _ => {
            // первая строка — ответ как на status
            if let Some(b) = v.get("blocks") {
                set_blocks(b);
            }
            (v.get("ok").and_then(|x| x.as_bool()) == Some(false)).then(|| format!("NODE {}", s("message")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_entry_and_status() {
        let b = Arc::new(Mutex::new(None));
        let e = r#"{"kind":"entry","time":"10:15:02","block":"BU","client":"127.0.0.1:5000","device_id":"bu_attenuator_sd","command":"WRITE","status":"SUCCESS","ok":true,"duration_us":1500,"layers":[]}"#;
        let t = render(e, &b).unwrap();
        assert!(t.contains("WRITE bu_attenuator_sd → SUCCESS") && t.contains("1.5 мс"), "{t}");
        let st = r#"{"kind":"status","blocks":[{"block":"BU","state":"running","port":50051,"backend":"Плата STM32 → 192.168.1.50:50051","detail":""}]}"#;
        assert!(render(st, &b).is_none());
        let g = b.lock().unwrap();
        assert!(g.as_ref().unwrap()[0].holds("192.168.1.50:50051"));
        assert_eq!(line("stop", Some("BU"), ""), "{\"block\":\"BU\",\"cmd\":\"stop\"}\n");
    }
}
