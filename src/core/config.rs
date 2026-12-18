//! Настройки студии: `~/.config/h7-studio/config.json` (Windows: %APPDATA%).

use super::boards::{BoardId, Profile};
use super::catalog::Role;
use super::firmware::Kind;
use super::openocd::OcdConfig;
use super::vboard::{Pg14, DEFAULT_PORT};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Config {
    pub dark: bool,
    /// Выбранная плата: NUCLEO-H743ZI2 (основная) или NUCLEO-F767ZI (учебная).
    pub board: BoardId,
    /// Папка прошивки, вид и ELF другой платы — возвращаются при переключении.
    pub other_boards: std::collections::BTreeMap<BoardId, BoardCfg>,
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
    /// Вид прошивки: `c`, `rust-superloop`, `rust-async`; пусто — как собрана студия
    /// (`H7_FW_KIND`, по умолчанию C).
    pub fw_kind: String,
    /// ELF для SWD; пусто — по умолчанию для вида (у Rust `rust/<вариант>/target/…/ugctl-<вариант>`).
    pub elf_path: String,
    /// Путь к редактору Zed (пусто = автопоиск `zed` / `zed.exe`).
    pub zed_exe: String,
    /// Старый выбор «Zed / Cursor»; новый — `editor_kind`.
    pub use_cursor: bool,
    pub cursor_exe: String,
    /// Редактор для «Открыть в …»: авто, Zed, VS Code, Cursor, TextEdit / Блокнот, своя команда.
    pub editor_kind: super::editors::EditorKind,
    /// Своя команда с `{file}` и `{line}` (для `editor_kind = custom`).
    pub editor_cmd: String,
    /// Показывать экран «Подлинность ПО» (подписанные пакеты нужны не всегда).
    pub trust_enabled: bool,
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

/// То, что у каждой платы своё.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BoardCfg {
    pub fw_dir: String,
    pub fw_kind: String,
    pub elf_path: String,
}

impl Config {
    pub fn profile(&self) -> &'static Profile {
        self.board.profile()
    }

    /// Переключить плату: свои папка прошивки, вид и ELF, OpenOCD с целью этой платы.
    pub fn switch_board(&mut self, to: BoardId) {
        if to == self.board {
            return;
        }
        let mine = BoardCfg { fw_dir: self.fw_dir.clone(), fw_kind: self.fw_kind.clone(), elf_path: self.elf_path.clone() };
        self.other_boards.insert(self.board, mine);
        let next = self.other_boards.remove(&to).unwrap_or_default();
        self.fw_dir = next.fw_dir;
        self.fw_kind = next.fw_kind;
        self.elf_path = next.elf_path;
        self.board = to;
        self.ocd = self.ocd.with_target(to.profile().ocd_target);
    }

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
            board: BoardId::H743,
            other_boards: Default::default(),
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
            fw_kind: String::new(),
            elf_path: String::new(),
            zed_exe: String::new(),
            use_cursor: false,
            cursor_exe: String::new(),
            editor_kind: Default::default(),
            editor_cmd: String::new(),
            trust_enabled: true,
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

    /// Выбранный вид прошивки.
    pub fn kind(&self) -> Kind {
        let built = Kind::parse(env!("H7_FW_KIND")).unwrap_or_default();
        if self.fw_kind.trim().is_empty() {
            built
        } else {
            Kind::parse(&self.fw_kind).unwrap_or(built)
        }
    }

    /// ELF по умолчанию: заданный путь (относительный — от папки прошивки) или путь вида.
    pub fn elf_for(&self, fw_root: &Path) -> Option<PathBuf> {
        let given = self.elf_path.trim();
        let rel = if given.is_empty() { self.kind().elf_in(fw_root)? } else { given.to_string() };
        let p = PathBuf::from(rel);
        Some(if p.is_absolute() { p } else { fw_root.join(p) })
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
        assert_eq!(old.board, BoardId::H743, "старый config.json — основная плата");
        assert!(old.trust_enabled, "старый config.json — экран подлинности виден");
        assert_eq!(old.kind(), Kind::parse(env!("H7_FW_KIND")).unwrap(), "старый config.json — вид из сборки");
        let rust: Config = serde_json::from_str(r#"{"fw_kind":"rust-async"}"#).unwrap();
        assert_eq!(rust.kind(), Kind::RustAsync);
        assert_eq!(
            rust.elf_for(Path::new("/fw")).unwrap(),
            Path::new("/fw/rust/async/target/thumbv7em-none-eabihf/release/ugctl-async")
        );
        let c = Config { fw_kind: "c".into(), ..Config::default() };
        assert_eq!(c.elf_for(Path::new("/fw")), None);
        let abs = Config { elf_path: "/x/fw.elf".into(), ..c };
        assert_eq!(abs.elf_for(Path::new("/fw")).unwrap(), Path::new("/x/fw.elf"));
    }

    #[test]
    fn each_board_keeps_its_own_firmware() {
        let mut c = Config { fw_dir: "/fw/h743".into(), fw_kind: "rust-async".into(), ..Config::default() };
        c.switch_board(BoardId::F767);
        assert_eq!((c.board, c.fw_dir.as_str(), c.fw_kind.as_str()), (BoardId::F767, "", ""));
        assert!(c.ocd.args.iter().any(|a| a == "target/stm32f7x.cfg"));
        c.fw_dir = "/fw/f767".into();
        let c2: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        let mut c = c2;
        c.switch_board(BoardId::H743);
        assert_eq!((c.fw_dir.as_str(), c.fw_kind.as_str()), ("/fw/h743", "rust-async"));
        assert!(c.ocd.args.iter().any(|a| a == "target/stm32h7x.cfg"));
        c.switch_board(BoardId::F767);
        assert_eq!(c.fw_dir, "/fw/f767");
    }
}
