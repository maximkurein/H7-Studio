//! Разбор лога прошивки (USART3) одинаково для C и Rust: версия, роль, причина сброса.
//!
//! Единый формат — как C `ugctl_log` (`app/diag/uart_log.c`), его же печатает
//! `rust/ugctl-core`:
//!
//! ```text
//! [     0.016] === UGCTL STM32H743 1.1.1 ===
//! [     0.016] BOOT: reset_flags=0x0C000000
//! [     0.032] ROLE: BU (pin=PG14 raw=0 reads=0/16 jumper=open ip=192.168.1.50:50051)
//! [     5.120] VERSION: 0.1.0-rust-async        ← ответ на команду v (Rust)
//! ```
//!
//! Понимает и строки первых Rust-прототипов: `[ms] текст` (async), без метки (superloop),
//! `UGCTL Rust superloop X, RCC_RSR=0x…`, `role=Bu (0x01) PG14 high 0/16 -> ip:port`,
//! `version X`, `role Bu ip:port`.

use super::catalog::Role;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Version(String),
    Role { role: Role, endpoint: Option<String> },
    Reset(u32),
}

/// Что известно о прошивке по логу.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FwInfo {
    pub version: Option<String>,
    pub role: Option<Role>,
    pub endpoint: Option<String>,
    pub reset_flags: Option<u32>,
}

impl FwInfo {
    pub fn apply(&mut self, line: &str) {
        for e in parse(line) {
            match e {
                Event::Version(v) => self.version = Some(v),
                Event::Role { role, endpoint } => {
                    self.role = Some(role);
                    if endpoint.is_some() {
                        self.endpoint = endpoint;
                    }
                }
                Event::Reset(f) => self.reset_flags = Some(f),
            }
        }
    }
    pub fn is_rust(&self) -> bool {
        self.version.as_deref().is_some_and(|v| v.contains("rust"))
    }
}

/// Убрать метку времени: `[     1.234] ` (C и ugctl-core) или `[1234] ` (первый async).
pub fn strip_stamp(line: &str) -> &str {
    let t = line.trim();
    if let Some(rest) = t.strip_prefix('[') {
        if let Some((stamp, text)) = rest.split_once(']') {
            if stamp.trim().chars().all(|c| c.is_ascii_digit() || c == '.') {
                return text.trim_start();
            }
        }
    }
    t
}

fn hex(s: &str) -> Option<u32> {
    let s = s.trim().trim_start_matches("0x").trim_start_matches("0X");
    let digits: String = s.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    u32::from_str_radix(&digits, 16).ok()
}

fn role_word(w: &str) -> Option<Role> {
    match w.trim().trim_end_matches(',').to_ascii_uppercase().as_str() {
        "BU" => Some(Role::Bu),
        "BZ" => Some(Role::Bz),
        "UNDEFINED" => Some(Role::Undefined),
        _ => None,
    }
}

/// `a.b.c.d:port` в тексте после `ip=` или `->`, либо отдельным словом.
fn endpoint(text: &str) -> Option<String> {
    text.split(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == '=')
        .map(|w| w.trim_matches(|c: char| c == ',' || c == '>' || c == '-'))
        .find(|w| {
            w.split_once(':').is_some_and(|(ip, port)| {
                ip.split('.').count() == 4
                    && ip.split('.').all(|o| o.parse::<u8>().is_ok())
                    && port.parse::<u16>().is_ok()
            })
        })
        .map(str::to_string)
}

pub fn parse(line: &str) -> Vec<Event> {
    let text = strip_stamp(line);
    let mut out = vec![];
    if let Some(rest) = text.strip_prefix("=== UGCTL STM32H743 ") {
        if let Some(v) = rest.strip_suffix("===") {
            out.push(Event::Version(v.trim().to_string()));
        }
    } else if let Some(v) = text.strip_prefix("VERSION:").or_else(|| text.strip_prefix("version ")) {
        out.push(Event::Version(v.trim().to_string()));
    } else if let Some(rest) = text.strip_prefix("UGCTL Rust ") {
        // Старый баннер superloop: "UGCTL Rust superloop 0.1.0-rust-superloop, RCC_RSR=0x…"
        if let Some(v) = rest.split_whitespace().nth(1) {
            out.push(Event::Version(v.trim_end_matches(',').to_string()));
        }
    } else if let Some(rest) = text.strip_prefix("ROLE:").or_else(|| text.strip_prefix("role ")) {
        if let Some(role) = rest.split_whitespace().next().and_then(role_word) {
            out.push(Event::Role { role, endpoint: endpoint(rest) });
        }
    } else if let Some(rest) = text.strip_prefix("role=") {
        if let Some(role) = rest.split_whitespace().next().and_then(role_word) {
            out.push(Event::Role { role, endpoint: endpoint(rest) });
        }
    }
    if let Some((_, f)) = text.split_once("reset_flags=").or_else(|| text.split_once("RCC_RSR=")) {
        if let Some(v) = hex(f) {
            out.push(Event::Reset(v));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(lines: &[&str]) -> FwInfo {
        let mut i = FwInfo::default();
        for l in lines {
            i.apply(l);
        }
        i
    }

    #[test]
    fn c_log() {
        let i = info(&[
            "[     0.016] === UGCTL STM32H743 1.1.1 ===",
            "[     0.032] ROLE: BU (pin=PG14 raw=0 reads=0/16 jumper=open ip=192.168.1.50:50051)",
            "[     0.040] BOOT: reset_flags=0x0C000000",
            "[     0.041] FAULT_PREV: kind=3 file=x.c:1 extra=0x00000000",
        ]);
        assert_eq!(i.version.as_deref(), Some("1.1.1"));
        assert_eq!(i.role, Some(Role::Bu));
        assert_eq!(i.endpoint.as_deref(), Some("192.168.1.50:50051"));
        assert_eq!(i.reset_flags, Some(0x0C00_0000));
        assert!(!i.is_rust());
    }

    #[test]
    fn unified_rust_log_and_commands() {
        let i = info(&[
            "[     0.016] === UGCTL STM32H743 0.1.0-rust-async ===",
            "[     0.016] BOOT: reset_flags=0x00E00000",
            "[     0.032] ROLE: UNDEFINED (pin=PG14 raw=0 reads=7/16 jumper=unstable ip=192.168.1.59:50059)",
            "[     5.300] ROLE: UNDEFINED ip=192.168.1.59:50059",
            "[     5.120] VERSION: 0.1.0-rust-async",
        ]);
        assert_eq!(i.version.as_deref(), Some("0.1.0-rust-async"));
        assert_eq!((i.role, i.reset_flags), (Some(Role::Undefined), Some(0x00E0_0000)));
        assert!(i.is_rust());
    }

    #[test]
    fn first_prototype_lines() {
        let s = info(&[
            "",
            "UGCTL Rust superloop 0.1.0-rust-superloop, RCC_RSR=0x0C000000",
            "role=Bz (0x02) PG14 high 16/16 -> 192.168.1.51:50052",
        ]);
        assert_eq!(s.version.as_deref(), Some("0.1.0-rust-superloop"));
        assert_eq!(s.reset_flags, Some(0x0C00_0000));
        assert_eq!((s.role, s.endpoint.as_deref()), (Some(Role::Bz), Some("192.168.1.51:50052")));
        let a = info(&[
            "[17] UGCTL Rust async 0.1.0-rust-async",
            "[1200] version 0.1.0-rust-async",
            "[1300] role Bu 192.168.1.50:50051",
        ]);
        assert_eq!(a.version.as_deref(), Some("0.1.0-rust-async"));
        assert_eq!(a.role, Some(Role::Bu));
        assert_eq!(strip_stamp("[  12.345] STOP: edge PD12=1"), "STOP: edge PD12=1");
        assert_eq!(strip_stamp("[not a stamp] x"), "[not a stamp] x");
        assert!(parse("ROLE: maybe").is_empty());
    }
}
