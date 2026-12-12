//! Настройки студии: `~/.config/h7-studio/config.json` (Windows: %APPDATA%).

use super::catalog::Role;
use super::openocd::OcdConfig;
use super::vboard::{Pg14, DEFAULT_PORT};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Config {
    pub dark: bool,
    /// Адреса настоящей платы по ролям (IP:порт).
    pub addr_bu: String,
    pub addr_bz: String,
    pub addr_undef: String,
    /// С какой ролью подключаться к настоящей плате.
    pub role: Role,
    pub vboard_port: u16,
    pub vboard_pg14: Pg14,
    pub log_port: String,
    pub ocd: OcdConfig,
    pub timeout_ms: u64,
    /// Опрос GetBlockStatus, мс (0 = выкл).
    pub poll_ms: u64,
    /// Путь к папке прошивки STM32H743 (для Zed и горячей пересборки виртуальной платы).
    pub fw_dir: String,
    /// Путь к редактору Zed (пусто = автопоиск `zed` / `zed.exe`).
    pub zed_exe: String,
    pub use_cursor: bool,
    pub cursor_exe: String,
    /// Открывать файл в Zed автоматически при остановке в SWD-отладке.
    pub zed_follow: bool,
    /// Переподключаться к плате сама после обрыва (сброс, перепрошивка, кабель).
    pub auto_reconnect: bool,
    /// Устройства под наблюдением на экране «Регулировка».
    pub watch: Vec<String>,
    /// Период опроса наблюдаемых устройств, мс.
    pub watch_ms: u64,
    /// Предохранитель: WRITE на настоящей плате разрешён только после явного снятия.
    pub write_guard: bool,
    /// Писать лог USART3 и журнал обмена в папку сеансов.
    pub record_session: bool,
    /// Порт управления UGCTL Server Node (пусто — не спрашивать узел).
    pub node_addr: String,
    /// `control_token` узла, если задан.
    pub node_token: String,
    /// Сверять ответы настоящей платы с виртуальной (тот же код прошивки), как `--compare` у узла.
    pub compare_virtual: bool,
    /// Мост для UGCTL: студия — gRPC-сервер вместо UGCTL Server Node (режим регулировки).
    pub bridge_on: bool,
    /// Слушать все сети (0.0.0.0) — UGCTL на другом ПК; иначе только 127.0.0.1.
    pub bridge_lan: bool,
    /// UGCTL может только читать, даже если запись на плату открыта.
    pub bridge_read_only: bool,
    pub bridge_port_bu: u16,
    pub bridge_port_bz: u16,
    /// Пускать к мосту только этот ПК, локальные сети и Tailscale.
    pub bridge_private_only: bool,
    /// Требовать токен от UGCTL (`UGCTL_GRPC_TOKEN` в UGCTL / `grpc_token` у узла).
    pub bridge_token_on: bool,
    pub bridge_token: String,
}

impl Config {
    /// Адрес привязки и порты моста.
    pub fn bridge_spec(&self) -> (String, Vec<(Role, u16)>) {
        (
            if self.bridge_lan { "0.0.0.0" } else { "127.0.0.1" }.to_string(),
            vec![(Role::Bu, self.bridge_port_bu), (Role::Bz, self.bridge_port_bz)],
        )
    }

    /// Кого пускает мост.
    pub fn bridge_access(&self) -> super::bridge::Access {
        super::bridge::Access {
            private_only: self.bridge_private_only,
            token: (self.bridge_token_on && !self.bridge_token.trim().is_empty())
                .then(|| self.bridge_token.trim().to_string()),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            dark: true,
            addr_bu: format!("{}:{}", Role::Bu.ip(), Role::Bu.port()),
            addr_bz: format!("{}:{}", Role::Bz.ip(), Role::Bz.port()),
            addr_undef: format!("{}:{}", Role::Undefined.ip(), Role::Undefined.port()),
            role: Role::Bu,
            vboard_port: DEFAULT_PORT,
            vboard_pg14: Pg14::Low,
            log_port: String::new(),
            ocd: OcdConfig::default(),
            timeout_ms: 1000,
            poll_ms: 1000,
            fw_dir: String::new(),
            zed_exe: String::new(),
            use_cursor: false,
            cursor_exe: String::new(),
            zed_follow: false,
            auto_reconnect: true,
            watch: vec![],
            watch_ms: 1000,
            write_guard: true,
            record_session: true,
            node_addr: super::node::DEFAULT_ADDR.into(),
            node_token: String::new(),
            compare_virtual: false,
            bridge_on: false,
            bridge_lan: false,
            bridge_read_only: false,
            bridge_port_bu: super::bridge::DEFAULT_PORTS[0].1,
            bridge_port_bz: super::bridge::DEFAULT_PORTS[1].1,
            bridge_private_only: true,
            bridge_token_on: false,
            bridge_token: String::new(),
        }
    }
}

fn path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("h7-studio").join("config.json"))
}

impl Config {
    pub fn load() -> Config {
        path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str::<Config>(&s).ok())
            .map(|mut c| {
                c.ocd = c.ocd.for_this_machine();
                c
            })
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(p) = path() else { return };
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(p, s);
        }
    }

    pub fn addr(&self, r: Role) -> &str {
        match r {
            Role::Bu => &self.addr_bu,
            Role::Bz => &self.addr_bz,
            Role::Undefined => &self.addr_undef,
        }
    }
}

/// Полный путь к программе: как есть, если это путь, иначе поиск в PATH и Homebrew
/// (приложение, запущенное из Dock, не получает PATH оболочки).
pub fn find_tool(name: &str) -> PathBuf {
    let given = Path::new(name);
    if name.is_empty() || given.components().count() > 1 {
        return given.to_path_buf();
    }
    let mut dirs: Vec<PathBuf> =
        std::env::var_os("PATH").map(|v| std::env::split_paths(&v).collect()).unwrap_or_default();
    if !cfg!(windows) {
        dirs.push("/opt/homebrew/bin".into());
        dirs.push("/usr/local/bin".into());
    }
    let file = if cfg!(windows) && given.extension().is_none() { format!("{name}.exe") } else { name.to_string() };
    dirs.iter().map(|d| d.join(&file)).find(|p| p.is_file()).unwrap_or_else(|| given.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_firmware_addresses() {
        let c = Config::default();
        assert_eq!(c.addr(Role::Bu), "192.168.1.50:50051");
        assert_eq!(c.addr(Role::Bz), "192.168.1.51:50052");
        assert_eq!(c.addr(Role::Undefined), "192.168.1.59:50059");
        assert!(c.ocd.args.iter().any(|a| a == "target/stm32h7x.cfg"));
        let old: Config = serde_json::from_str(r#"{"dark":false}"#).unwrap();
        assert!(!old.dark && old.vboard_port == DEFAULT_PORT);
    }
}
