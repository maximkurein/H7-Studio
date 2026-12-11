//! UGCTL Server Node: порт управления узлом (по умолчанию 127.0.0.1:50050).
//!
//! Протокол узла — одна строка JSON на запрос и одна на ответ (`control.rs` в UGCTL_Server_Node):
//! `{"cmd":"status"}`, `{"cmd":"stop","block":"BU"}`.
//! Зачем студии: прошивка платы обслуживает **одного** TCP-клиента. Если блок узла с бэкендом
//! «Плата STM32» держит соединение, студия к плате не достучится — и наоборот. Отсюда студия
//! узнаёт, кто держит плату или порты моста, и может остановить блоки узла. Фонового опроса нет:
//! узел спрашивается только при конфликте.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

pub const DEFAULT_ADDR: &str = "127.0.0.1:50050";

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct BlockState {
    pub block: String,
    /// `running` | `stopped` | `starting` | `error`
    pub state: String,
    #[serde(default)]
    pub backend: String,
}

impl BlockState {
    /// Блок узла сейчас ходит на плату с этим адресом (`Плата STM32 → ip:port`).
    pub fn holds(&self, board_addr: &str) -> bool {
        self.state == "running" && self.backend.contains(board_addr)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_line_and_holder() {
        assert_eq!(line("stop", Some("BU"), ""), "{\"block\":\"BU\",\"cmd\":\"stop\"}\n");
        let r: Response = serde_json::from_str(
            r#"{"ok":true,"message":"","blocks":[{"block":"BU","state":"running","port":50051,"backend":"Плата STM32 → 192.168.1.50:50051","detail":""}]}"#,
        )
        .unwrap();
        assert!(r.blocks[0].holds("192.168.1.50:50051"));
        assert!(!r.blocks[0].holds("192.168.1.51:50052"));
    }
}
