//! Оболочка: навигация, верхняя строка со связями, тосты, кадр.
//! Экраны получают `&Shared` и ставят `Act`, которые выполняются после кадра.

use crate::core::catalog::Role;
use crate::core::config::Config;
use crate::core::editor;
use crate::core::serial::{self, PortInfo};
use crate::core::vboard;
use crate::theme::{self, Pal};
use crate::views;
use crate::widgets::chip;
use crate::worker::{Job, State, Tone, Worker};
use eframe::egui::{self, RichText};
use std::cell::RefCell;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Overview,
    State,
    Board,
    Mcu,
    Memory,
    Rtos,
    Role,
    Devices,
    Tune,
    Exchange,
    Proto,
    Code,
    Buses,
    Log,
    Checks,
    Swd,
    Trust,
    Settings,
}

/// Экран внутри пункта меню: (экран, вкладка, подсказка).
pub type Tab = (View, &'static str, &'static str);

/// Пункт меню: название и его экраны — один или несколько вкладками.
pub struct NavItem {
    pub title: &'static str,
    pub tabs: &'static [Tab],
}

const fn item(title: &'static str, tabs: &'static [Tab]) -> NavItem {
    NavItem { title, tabs }
}

/// Боковая панель: группы в порядке работы — связь и код, блок БУ / БЗ, железо, остальное.
pub const NAV: &[(&str, &[NavItem])] = &[
    (
        "",
        &[
            item(
                "Связь",
                &[(View::Overview, "", "что подключено и что делать дальше: плата, виртуальная плата, мост UGCTL")],
            ),
            item("Правка кода", &[(View::Code, "", "поправить исходник, собрать, проверить и прошить")]),
            item("SWD-отладка", &[(View::Swd, "", "шаги по исходнику, точки останова, регистры, разбор сбоя")]),
        ],
    ),
    (
        "Блок БУ / БЗ",
        &[
            item("Регулировка", &[(View::Tune, "", "тракт, процесс и пуск — с чтением обратно и откатом")]),
            item(
                "Состояние",
                &[
                    (View::State, "Датчики и события", "лампочки BLOCK_STATE, датчики, события"),
                    (View::Devices, "Все устройства", "READ / WRITE по каждому устройству роли"),
                ],
            ),
            item("Проверки", &[(View::Checks, "", "шаги START.md одной кнопкой")]),
        ],
    ),
    (
        "Прошивка в работе",
        &[
            item(
                "Журнал",
                &[
                    (View::Exchange, "Команды", "команды студии и UGCTL, разбор байтов"),
                    (View::Log, "Лог платы", "текстовый лог прошивки USART3"),
                    (View::Proto, "Протокол", "справочник device_control.proto, wire-теги и лимиты nanopb"),
                ],
            ),
            item("Исполнение", &[(View::Rtos, "", "задачи, стеки, куча, сторож, время прохода")]),
        ],
    ),
    (
        "Плата и чип",
        &[
            item(
                "Плата",
                &[
                    (View::Board, "Разъёмы и цепи", "выбранная NUCLEO: разъёмы, светодиоды, цепи"),
                    (View::Role, "Роль и перемычка", "PG14, DD25, адреса БУ / БЗ / UNDEFINED"),
                    (View::Buses, "Шины и выводы", "что прошивка выставила на шины и стробы"),
                ],
            ),
            item(
                "Контроллер",
                &[
                    (View::Mcu, "Структура и такты", "структура, шины, такты, выводы"),
                    (View::Memory, "Память и векторы", "Flash, RAM, ETH DMA, MPU и таблица NVIC"),
                ],
            ),
        ],
    ),
    (
        "Ещё",
        &[
            item(
                "Подлинность ПО",
                &[(View::Trust, "", "подписанный пакет: подлинное / ошибочное / подделка и сверка Flash платы")],
            ),
            item("Настройки", &[(View::Settings, "", "адреса, порты, OpenOCD, редактор, прошивка")]),
        ],
    ),
];

/// Все экраны в порядке меню.
pub fn screens() -> impl Iterator<Item = View> {
    NAV.iter().flat_map(|(_, items)| items.iter()).flat_map(|i| i.tabs.iter()).map(|t| t.0)
}

/// ⌘1…⌘9 — первые девять видимых пунктов.
const NAV_KEYS: [egui::Key; 9] = [
    egui::Key::Num1,
    egui::Key::Num2,
    egui::Key::Num3,
    egui::Key::Num4,
    egui::Key::Num5,
    egui::Key::Num6,
    egui::Key::Num7,
    egui::Key::Num8,
    egui::Key::Num9,
];

pub enum Act {
    Job(Box<Job>),
    Go(View),
    /// «Связь» с открытой карточкой узла схемы.
    Link(views::overview::Sel),
    SaveCfg(Box<Config>),
    RefreshPorts,
    Theme(bool),
    Assistant,
    /// Открыть файл прошивки внутри экрана «Правка кода» (относительный путь + якорь/номер строки).
    OpenCode(String, Option<String>),
    /// Открыть файл прошивки сразу в редакторе на нужной строке.
    OpenEditor(String, Option<String>),
    /// Открыть папку прошивки в редакторе.
    OpenDirEditor(PathBuf),
    /// Открыть файл на строке в другом редакторе (меню правой кнопки), не меняя настройку.
    OpenEditorWith(PathBuf, Option<usize>, crate::core::editors::EditorKind),
    /// Переключить плату: NUCLEO-H743ZI2 (основная) ↔ NUCLEO-F767ZI (учебная).
    Board(crate::core::boards::BoardId),
    /// Выбор редактора с экрана «Код»: сохраняется сразу.
    SetEditor(Box<Config>),
    /// Открыть справочник `.proto` (опционально выбрав конкретное сообщение).
    OpenProto(Option<String>),
    /// Снять / поставить предохранитель записи для текущей платы.
    Arm(bool),
    /// Новый список наблюдения (сохраняется без тоста).
    Watch(Vec<String>),
    /// Период наблюдения, мс.
    WatchMs(u64),
    /// Открыть папку в Finder / Проводнике.
    Reveal(PathBuf),
}

pub struct Shared {
    pub st: State,
    pub cfg: Config,
    pub ports: Vec<PortInfo>,
    pub pal: Pal,
    pub view: View,
    /// Адрес платы, для которой снят предохранитель записи.
    pub armed_link: Option<String>,
    acts: RefCell<Vec<Act>>,
}

impl Shared {
    pub fn act(&self, a: Act) {
        self.acts.borrow_mut().push(a);
    }
    pub fn job(&self, j: Job) {
        self.act(Act::Job(Box::new(j)));
    }
    pub fn connected(&self) -> bool {
        self.st.link.is_some()
    }
    pub fn connect_virtual(&self) {
        self.job(Job::ConnectVirtual {
            port: self.cfg.vboard_port,
            pg14: self.cfg.vboard_pg14,
            fw_dir: self.cfg.fw_dir.clone(),
        });
    }
    pub fn connect_real(&self, r: Role) {
        self.job(Job::Connect(r, self.cfg.addr(r).to_string()));
    }
    /// Опросить адреса всех ролей и подключиться к ответившей.
    pub fn discover(&self) {
        self.job(Job::Discover(Role::ALL.iter().map(|r| (*r, self.cfg.addr(*r).to_string())).collect()));
    }
    /// Есть ли обмен nanopb-TCP: он только у проекта БУ/БЗ и его C-прошивки (или уже подключённой платы).
    pub fn has_tcp(&self) -> bool {
        self.cfg.profile().project && (self.cfg.kind().has_exchange() || self.connected())
    }
    /// Нужен ли экран с выбранной платой, прошивкой и настройками.
    pub fn visible(&self, v: View) -> bool {
        match v {
            View::Tune | View::State | View::Devices | View::Checks => self.has_tcp(),
            View::Role | View::Buses => self.cfg.profile().project,
            View::Trust => self.cfg.trust_enabled,
            _ => true,
        }
    }
    /// WRITE разрешён: виртуальная плата, предохранитель выключен или снят для этой платы.
    pub fn write_allowed(&self) -> bool {
        self.st.link.is_some()
            && (self.st.link_virtual
                || !self.cfg.write_guard
                || self.armed_link.is_some() && self.armed_link == self.st.link)
    }
}

#[derive(Default)]
pub struct ViewState {
    pub overview: views::overview::St,
    pub board: views::board::St,
    pub mcu: views::mcu::St,
    pub memory: views::memory::St,
    pub rtos: views::rtos::St,
    pub code: views::code::St,
    pub assistant: views::assistant::Panel,
    pub devices: views::devices::St,
    pub tune: views::tune::St,
    pub exchange: views::exchange::St,
    pub proto: views::proto::St,
    pub log: views::log::St,
    pub settings: views::settings::St,
    pub role: views::role::St,
    pub swd: views::swd::St,
    pub trust: views::trust::St,
}

struct ToastMsg {
    tone: Tone,
    text: String,
    until: Instant,
}

pub struct App {
    sh: Shared,
    vs: ViewState,
    worker: Worker,
    toasts: Vec<ToastMsg>,
    shots: Option<crate::shots::Shots>,
    /// Что последним сказали мосту о записи от UGCTL.
    bridge_writes: Option<bool>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext) -> App {
        let mut cfg = if std::env::var_os("APP_SHOTS").is_some() { Config::default() } else { Config::load() };
        // Снимки учебной платы: APP_SHOTS_BOARD=f767 (и при желании H7_FW_KIND).
        if std::env::var_os("APP_SHOTS").is_some() && std::env::var("APP_SHOTS_BOARD").as_deref() == Ok("f767") {
            cfg.switch_board(crate::core::boards::BoardId::F767);
            if let Ok(k) = std::env::var("H7_FW_KIND") {
                cfg.fw_kind = k;
            }
        }
        // Снимки как в узком окне: APP_ZOOM=1.3
        if let Some(z) = std::env::var("APP_ZOOM").ok().and_then(|s| s.parse().ok()) {
            cc.egui_ctx.set_zoom_factor(z);
        }
        theme::install_fonts(&cc.egui_ctx);
        let pal = Pal::get(cfg.dark);
        theme::apply(&cc.egui_ctx, &pal);
        let worker = Worker::spawn(cc.egui_ctx.clone(), cfg.timeout_ms, cfg.poll_ms);
        worker.send(Job::AutoReconnect(cfg.auto_reconnect));
        worker.send(Job::WatchMs(cfg.watch_ms));
        worker.send(Job::WatchSet(cfg.watch.clone()));
        worker.send(Job::NodeCfg(cfg.node_addr.clone(), cfg.node_token.clone()));
        worker.send(Job::Compare(cfg.compare_virtual));
        worker.send(Job::Board(cfg.board));
        worker.send(Job::FwKind(cfg.kind()));
        worker.send(Job::BridgeAccess(cfg.bridge_access()));
        if cfg.bridge_on {
            worker.send(Job::Bridge(Some(cfg.bridge_spec())));
        }
        let sh = Shared {
            st: State::default(),
            ports: serial::list_ports(),
            cfg: cfg.clone(),
            pal,
            view: View::Overview,
            armed_link: None,
            acts: RefCell::new(vec![]),
        };
        let shots = crate::shots::Shots::from_env(screens().filter(|v| sh.visible(*v)).collect());
        if cfg.record_session && shots.is_none() {
            worker.send(Job::Record(true));
        }
        if std::env::var_os("APP_SHOTS_OFFLINE").is_some() {
            // снимки без платы: первый запуск
        } else if shots.is_some() && cfg.kind().is_rust() {
            // Rust-прошивка: обмена нет, показываем плату, лог и команды VCP.
            worker.send(Job::ConnectVirtual {
                port: cfg.vboard_port,
                pg14: cfg.vboard_pg14,
                fw_dir: cfg.fw_dir.clone(),
            });
            for c in ["v", "r", "s"] {
                worker.send(Job::LogSend(c.into()));
            }
        } else if shots.is_some() && vboard::AVAILABLE {
            worker.send(Job::ConnectVirtual {
                port: cfg.vboard_port,
                pg14: cfg.vboard_pg14,
                fw_dir: cfg.fw_dir.clone(),
            });
            worker.send(Job::Command {
                device: "bu_rfswitch_s1".into(),
                cmd: 2,
                payload: Some(crate::core::pb::Payload::Generic(vec![1])),
            });
            worker.send(Job::Checks);
            worker.send(Job::Bridge(Some(("127.0.0.1".into(), vec![(Role::Bu, 50151), (Role::Bz, 50152)]))));
            worker.send(Job::WatchMs(200));
            worker.send(Job::WatchSet(
                ["bu_temperature_sensor_1", "bu_attenuator_sd", "bu_attenuator_output"].map(String::from).to_vec(),
            ));
            use crate::core::pb::{Payload, CMD_INIT, CMD_PARAM, CMD_READ, CMD_WRITE};
            let mut init = 60.0f32.to_le_bytes().to_vec();
            init.extend(120.0f32.to_le_bytes());
            init.extend(0.5f32.to_le_bytes());
            let ms = chrono::Utc::now().timestamp_millis() as u64;
            for (dev, cmd, pl) in [
                ("bu_block_attenuation", CMD_INIT, Some(Payload::Generic(init))),
                ("bu_block_speed_direction", CMD_WRITE, Some(Payload::Generic(2.0f32.to_le_bytes().to_vec()))),
                ("system_controller", CMD_WRITE, Some(Payload::Generic(vec![1]))),
                ("bu_time_sync", CMD_PARAM, Some(Payload::Generic(crate::core::blockinfo::time_sync_payload(ms)))),
                ("bu_block_state", CMD_READ, None),
                ("bu_event_log", CMD_READ, None),
                ("bu_time_sync", CMD_READ, None),
                ("bu_server_uptime", CMD_READ, None),
                ("bu_controller_firmware", CMD_READ, None),
                ("bu_controller_serial", CMD_READ, None),
                ("bu_block_attenuation", CMD_READ, None),
                ("bu_block_speed_direction", CMD_READ, None),
            ] {
                worker.send(Job::Command { device: dev.into(), cmd, payload: pl });
            }
            for (dev, db) in [("bu_attenuator_sd", 12.5), ("bu_attenuator_output", 20.0), ("bu_attenuator_sd", 14.0)] {
                if let Some(payload) = crate::core::catalog::payload_for(dev, db) {
                    worker.send(Job::Adjust {
                        device: dev.into(),
                        payload,
                        requested: format!("{db} дБ"),
                        value: Some(db),
                    });
                }
            }
        }
        App {
            sh,
            vs: ViewState {
                // APP_SHOTS_TRUST=<пакет>::<ключ> — снимок экрана «Подлинность ПО» с проверенным пакетом.
                trust: std::env::var("APP_SHOTS_TRUST")
                    .ok()
                    .filter(|_| shots.is_some())
                    .and_then(|v| v.split_once("::").map(|(p, k)| views::trust::St::seeded(p, k)))
                    .unwrap_or_default(),
                ..ViewState::default()
            },
            worker,
            toasts: vec![],
            shots,
            bridge_writes: None,
        }
    }

    fn refresh(&mut self) {
        if let Some(mut s) = self.worker.take(self.sh.st.rev) {
            for (tone, text) in std::mem::take(&mut s.toasts) {
                self.toast(tone, text);
            }
            self.sh.st = s;
        }
    }

    fn toast(&mut self, tone: Tone, text: String) {
        let secs = if tone == Tone::Err { 8 } else { 4 };
        // повтор того же сообщения продлевает показ, а не плодит плашки
        self.toasts.retain(|t| t.text != text);
        self.toasts.push(ToastMsg { tone, text, until: Instant::now() + Duration::from_secs(secs) });
        if self.toasts.len() > 5 {
            self.toasts.remove(0);
        }
    }

    fn run(&mut self, ctx: &egui::Context, a: Act) {
        match a {
            Act::Job(j) => self.worker.send(*j),
            Act::Go(v) if self.sh.visible(v) => self.sh.view = v,
            Act::Go(_) => {}
            Act::SaveCfg(c) => {
                if c.fw_dir != self.sh.cfg.fw_dir || c.kind() != self.sh.cfg.kind() {
                    self.worker.send(Job::Image(None));
                }
                if c.kind() != self.sh.cfg.kind() {
                    self.worker.send(Job::FwKind(c.kind()));
                }
                if c.poll_ms != self.sh.cfg.poll_ms {
                    self.worker.send(Job::PollMs(c.poll_ms));
                }
                if c.timeout_ms != self.sh.cfg.timeout_ms {
                    self.worker.send(Job::Timeout(c.timeout_ms));
                }
                if c.auto_reconnect != self.sh.cfg.auto_reconnect {
                    self.worker.send(Job::AutoReconnect(c.auto_reconnect));
                }
                if c.record_session != self.sh.cfg.record_session {
                    self.worker.send(Job::Record(c.record_session));
                }
                if c.watch_ms != self.sh.cfg.watch_ms {
                    self.worker.send(Job::WatchMs(c.watch_ms));
                }
                if c.node_addr != self.sh.cfg.node_addr || c.node_token != self.sh.cfg.node_token {
                    self.worker.send(Job::NodeCfg(c.node_addr.clone(), c.node_token.clone()));
                }
                if c.compare_virtual != self.sh.cfg.compare_virtual {
                    self.worker.send(Job::Compare(c.compare_virtual));
                }
                if c.bridge_access() != self.sh.cfg.bridge_access() {
                    self.worker.send(Job::BridgeAccess(c.bridge_access()));
                }
                if (c.bridge_on, c.bridge_spec()) != (self.sh.cfg.bridge_on, self.sh.cfg.bridge_spec()) {
                    self.worker.send(Job::Bridge(c.bridge_on.then(|| c.bridge_spec())));
                }
                self.sh.cfg = *c;
                self.sh.cfg.save();
                self.toast(Tone::Ok, "Настройки сохранены".into());
            }
            Act::Link(sel) => {
                self.vs.overview.sel = sel;
                self.sh.view = View::Overview;
            }
            Act::RefreshPorts => self.sh.ports = serial::list_ports(),
            Act::Assistant => {
                let code = match self.sh.view {
                    View::Code => self.vs.code.snippet(),
                    View::Swd => self.vs.swd.snippet(),
                    _ => String::new(),
                };
                self.vs.assistant.show_snapshot(&self.sh, code);
            }
            Act::Theme(dark) => {
                self.sh.cfg.dark = dark;
                self.sh.cfg.save();
                self.sh.pal = Pal::get(dark);
                theme::apply(ctx, &self.sh.pal);
            }
            Act::OpenCode(rel, anchor) => {
                let fw = editor::resolve_fw_dir(&self.sh.cfg);
                self.vs.code.open_rel(fw.as_deref(), &rel, anchor.as_deref());
                self.sh.view = View::Code;
            }
            Act::OpenEditor(rel, anchor) => {
                if let Some(root) = editor::resolve_fw_dir(&self.sh.cfg) {
                    let full = root.join(&rel);
                    let line =
                        anchor.as_deref().and_then(|a| a.parse::<usize>().ok().or_else(|| editor::find_line(&full, a)));
                    match editor::open_editor(&full, line, &self.sh.cfg) {
                        Ok(msg) => self.toast(Tone::Ok, msg),
                        Err(err) => self.toast(Tone::Err, err),
                    }
                } else {
                    self.toast(Tone::Warn, "Папка прошивки не найдена — укажите её в Настройках".into());
                }
            }
            Act::OpenDirEditor(dir) => match editor::open_editor(&dir, None, &self.sh.cfg) {
                Ok(msg) => self.toast(Tone::Ok, msg),
                Err(err) => self.toast(Tone::Err, err),
            },
            Act::OpenEditorWith(path, line, kind) => match editor::open_with(Some(kind), &path, line, &self.sh.cfg) {
                Ok(msg) => self.toast(Tone::Ok, msg),
                Err(err) => self.toast(Tone::Err, err),
            },
            Act::Board(b) if b == self.sh.cfg.board => {}
            Act::Board(b) => {
                let old_kind = self.sh.cfg.kind();
                self.sh.cfg.switch_board(b);
                self.sh.cfg.save();
                self.vs.settings.forget();
                self.worker.send(Job::Board(b));
                self.worker.send(Job::Image(None));
                if self.sh.cfg.kind() != old_kind {
                    self.worker.send(Job::FwKind(self.sh.cfg.kind()));
                }
                let p = b.profile();
                self.toast(Tone::Ok, format!("Плата: {} · {}", p.board, p.role));
            }
            Act::SetEditor(c) => {
                self.sh.cfg.editor_kind = c.editor_kind;
                self.sh.cfg.use_cursor = c.use_cursor;
                self.sh.cfg.zed_exe = c.zed_exe;
                self.sh.cfg.cursor_exe = c.cursor_exe;
                self.sh.cfg.editor_cmd = c.editor_cmd;
                self.sh.cfg.save();
                self.vs.settings.forget();
            }
            Act::Arm(on) => {
                self.sh.armed_link = if on { self.sh.st.link.clone() } else { None };
                if on {
                    self.toast(Tone::Warn, "Запись на плату разрешена — изменения сразу уходят в железо".into());
                }
            }
            Act::Watch(ids) => {
                self.sh.cfg.watch = ids.clone();
                self.sh.cfg.save();
                self.worker.send(Job::WatchSet(ids));
            }
            Act::WatchMs(ms) => {
                self.sh.cfg.watch_ms = ms;
                self.sh.cfg.save();
                self.worker.send(Job::WatchMs(ms));
            }
            Act::Reveal(dir) => {
                if let Err(e) = crate::core::session::reveal(&dir) {
                    self.toast(Tone::Err, e);
                }
            }
            Act::OpenProto(msg) => {
                if let Some(name) = msg {
                    self.vs.proto.select_message(&name);
                }
                self.sh.view = View::Proto;
            }
        }
    }

    fn top_bar(&self, ctx: &egui::Context) {
        let sh = &self.sh;
        let p = sh.pal;
        egui::TopBottomPanel::top("top")
            .frame(egui::Frame::new().fill(p.bg2).inner_margin(egui::Margin::symmetric(14, 8)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("H7 Studio").size(17.0).strong().color(p.fg));
                    board_switch(ui, sh);
                    ui.add_space(12.0);
                    if sh.has_tcp() || sh.connected() {
                        board_chip(ui, sh);
                    }
                    let log = sh.st.log_port.as_deref().map(short_port).or(sh.st.vboard.map(|_| "виртуальный"));
                    let tip = if log.is_some() { "Лог USART3 платы" } else { "Лог USART3 не открыт. Нажмите, чтобы выбрать порт на экране «Связь»" };
                    if chip(ui, &p, "Лог", log).on_hover_text(tip).clicked() {
                        sh.act(if log.is_some() { Act::Go(View::Log) } else { Act::Link(views::overview::Sel::Studio) });
                    }
                    if sh.has_tcp() {
                        let n = sh.st.bridge.as_ref().map(|_| format!("{} запросов", sh.st.bridge_n));
                        let r = chip(ui, &p, if sh.st.bridge_err.is_some() { "UGCTL: порт занят" } else { "UGCTL" }, n.as_deref());
                        if r.on_hover_text(match &sh.st.bridge {
                            Some(d) => format!("H7 Studio — сервер для UGCTL вместо узла: {d}."),
                            None => "Мост для UGCTL выключен. Нажмите, чтобы включить на экране «Связь».".into(),
                        })
                        .clicked()
                        {
                            sh.act(Act::Link(views::overview::Sel::Ugctl));
                        }
                    }
                    let swd = sh.st.swd.as_ref().map(|s| s.state.clone());
                    let tip = sh.st.swd.as_ref().map_or("SWD не подключён. Нажмите, чтобы открыть отладку".into(), |s| s.desc.clone());
                    if chip(ui, &p, "SWD", swd.as_deref()).on_hover_text(tip).clicked() {
                        sh.act(Act::Go(View::Swd));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let dark = sh.cfg.dark;
                        if ui
                            .button(if dark { "☀" } else { "☾" })
                            .on_hover_text(if dark { "Светлая тема" } else { "Тёмная тема" })
                            .clicked()
                        {
                            sh.act(Act::Theme(!dark));
                        }
                        if ui
                            .button(RichText::new("✦ ИИ-помощник").color(p.accent))
                            .on_hover_text("Снимок связи, сборки, лога и выбранных строк кода — для Cursor, Codex, Ollama или OpenAI")
                            .clicked()
                        {
                            sh.act(Act::Assistant);
                        }
                        if let Some(b) = &sh.st.busy {
                            ui.spinner();
                            ui.label(RichText::new(b).color(p.warn));
                        }
                    });
                });
            });
    }

    fn sidebar(&self, ctx: &egui::Context) {
        let sh = &self.sh;
        let p = sh.pal;
        egui::SidePanel::left("nav")
            .resizable(false)
            .exact_width(212.0)
            .frame(egui::Frame::new().fill(p.bg2).inner_margin(egui::Margin::symmetric(8, 10)))
            .show(ctx, |ui| {
                egui::TopBottomPanel::bottom("nav_foot")
                    .frame(egui::Frame::new())
                    .show_separator_line(false)
                    .show_inside(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let mut line = format!("v{}", env!("CARGO_PKG_VERSION"));
                        if !vboard::AVAILABLE {
                            line += " · без встроенной прошивки";
                        }
                        ui.label(RichText::new(line).small().color(p.muted));
                        ui.label(RichText::new("Developer Kurein MN").small().color(p.muted));
                        ui.hyperlink_to(
                            RichText::new("github.com/maximkurein/H7-Studio").small(),
                            "https://github.com/maximkurein/H7-Studio",
                        );
                    });
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let mut n = 0;
                    for (group, items) in NAV {
                        let mut head = !group.is_empty();
                        for it in items.iter() {
                            let Some(first) = it.tabs.iter().find(|t| sh.visible(t.0)) else { continue };
                            if std::mem::take(&mut head) {
                                ui.add_space(12.0);
                                ui.horizontal(|ui| {
                                    ui.add_space(10.0);
                                    ui.label(RichText::new(*group).small().color(p.muted));
                                });
                            }
                            let sel = it.tabs.iter().any(|t| t.0 == sh.view);
                            let key =
                                NAV_KEYS.get(n).map(|k| egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, *k));
                            n += 1;
                            let hint =
                                it.tabs.iter().filter(|t| sh.visible(t.0)).map(|t| t.2).collect::<Vec<_>>().join("\n");
                            let tip = match &key {
                                Some(k) => format!("{hint}  ({})", ctx.format_shortcut(k)),
                                None => hint,
                            };
                            let pressed = key.is_some_and(|k| ui.input_mut(|i| i.consume_shortcut(&k)));
                            if (nav_item(ui, &p, first.0, it.title, sel).on_hover_text(tip).clicked() || pressed)
                                && !sel
                            {
                                sh.act(Act::Go(first.0));
                            }
                        }
                    }
                });
            });
    }

    fn show_toasts(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.toasts.retain(|t| t.until > now);
        if self.toasts.is_empty() {
            return;
        }
        let p = self.sh.pal;
        egui::Area::new(egui::Id::new("toasts")).anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -16.0)).show(
            ctx,
            |ui| {
                ui.set_max_width(460.0);
                for t in &self.toasts {
                    let c = match t.tone {
                        Tone::Ok => p.ok,
                        Tone::Info => p.accent,
                        Tone::Warn => p.warn,
                        Tone::Err => p.err,
                    };
                    egui::Frame::new()
                        .fill(p.panel)
                        .stroke(egui::Stroke::new(1.0_f32, c))
                        .corner_radius(8)
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.label(RichText::new(&t.text).color(p.fg));
                        });
                    ui.add_space(6.0);
                }
            },
        );
        ctx.request_repaint_after(Duration::from_millis(250));
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some((view, dark)) = self.shots.as_ref().and_then(|s| s.current()) {
            self.sh.view = view;
            if self.sh.pal.dark != dark {
                self.sh.pal = Pal::get(dark);
                theme::apply(ctx, &self.sh.pal);
            }
        }
        self.refresh();
        // сменили плату или прошивку — экрана может больше не быть
        if !self.sh.visible(self.sh.view) {
            self.sh.view = View::Overview;
        }
        let w = self.sh.write_allowed() && !self.sh.cfg.bridge_read_only;
        if self.bridge_writes != Some(w) {
            self.bridge_writes = Some(w);
            self.worker.send(Job::BridgeWrites(w));
        }
        self.vs.code.tick(ctx, &self.sh);
        self.vs.assistant.window(ctx, &self.sh, || match self.sh.view {
            View::Code => self.vs.code.snippet(),
            View::Swd => self.vs.swd.snippet(),
            _ => String::new(),
        });
        self.top_bar(ctx);
        self.sidebar(ctx);
        let p = self.sh.pal;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin::symmetric(18, 14)))
            .show(ctx, |ui| {
                let sh = &self.sh;
                let vs = &mut self.vs;
                tab_strip(ui, sh);
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match sh.view {
                    View::Overview => views::overview::show(ui, sh, &mut vs.overview),
                    View::State => views::state::show(ui, sh, &mut vs.tune),
                    View::Board => views::board::show(ui, sh, &mut vs.board),
                    View::Mcu => views::mcu::show(ui, sh, &mut vs.mcu),
                    View::Memory => views::memory::show(ui, sh, &mut vs.memory),
                    View::Rtos => views::rtos::show(ui, sh, &mut vs.rtos),
                    View::Role => views::role::show(ui, sh, &mut vs.role),
                    View::Devices => views::devices::show(ui, sh, &mut vs.devices),
                    View::Tune => views::tune::show(ui, sh, &mut vs.tune),
                    View::Exchange => views::exchange::show(ui, sh, &mut vs.exchange),
                    View::Proto => views::proto::show(ui, sh, &mut vs.proto),
                    View::Code => views::code::show(ui, sh, &mut vs.code),
                    View::Buses => views::buses::show(ui, sh),
                    View::Log => views::log::show(ui, sh, &mut vs.log),
                    View::Checks => views::checks::show(ui, sh),
                    View::Swd => views::swd::show(ui, sh, &mut vs.swd),
                    View::Trust => views::trust::show(ui, sh, &mut vs.trust),
                    View::Settings => views::settings::show(ui, sh, &mut vs.settings),
                });
            });
        self.show_toasts(ctx);
        let acts: Vec<Act> = self.sh.acts.borrow_mut().drain(..).collect();
        for a in acts {
            self.run(ctx, a);
        }
        if self.sh.st.vboard.is_some()
            || self.sh.st.link.is_some()
            || self.sh.st.log_port.is_some()
            || self.sh.st.swd.is_some()
        {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        if let Some(s) = &mut self.shots {
            s.tick(ctx);
        }
    }

    fn on_exit(&mut self, #[cfg(not(windows))] _gl: Option<&eframe::glow::Context>) {
        if self.shots.is_none() {
            self.sh.cfg.save();
        }
    }
}

/// Вкладки экранов одного пункта меню.
fn tab_strip(ui: &mut egui::Ui, sh: &Shared) {
    let Some(it) = NAV.iter().flat_map(|(_, i)| i.iter()).find(|i| i.tabs.iter().any(|t| t.0 == sh.view)) else {
        return;
    };
    let tabs: Vec<_> = it.tabs.iter().filter(|t| sh.visible(t.0)).collect();
    if tabs.len() < 2 {
        return;
    }
    let names: Vec<_> = tabs.iter().map(|t| t.1).collect();
    let cur = tabs.iter().position(|t| t.0 == sh.view).unwrap_or(0);
    if let Some(i) = crate::kit::segments(ui, &sh.pal, &names, cur) {
        sh.act(Act::Go(tabs[i].0));
    }
    ui.add_space(8.0);
}

/// Пункт меню: значок, название слева, полоска у открытого экрана.
fn nav_item(ui: &mut egui::Ui, p: &Pal, view: View, title: &str, sel: bool) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::click());
    r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, sel, title));
    let hot = r.hovered() || r.has_focus();
    let painter = ui.painter();
    if sel || hot {
        painter.rect_filled(rect, 7.0, theme::mix(p.accent, if sel { 20.0 } else { 8.0 }, p.bg2));
    }
    if sel {
        let bar = egui::Rect::from_min_size(rect.min + egui::vec2(0.0, 7.0), egui::vec2(3.0, rect.height() - 14.0));
        painter.rect_filled(bar, 1.5, p.accent);
    }
    let icon = egui::Rect::from_center_size(rect.left_center() + egui::vec2(20.0, 0.0), egui::Vec2::splat(16.0));
    crate::icons::paint(painter, icon, view, if sel { p.accent } else { p.muted });
    painter.text(
        rect.left_center() + egui::vec2(38.0, 0.0),
        egui::Align2::LEFT_CENTER,
        title,
        egui::FontId::proportional(14.0),
        if sel || hot { p.fg } else { p.fg2 },
    );
    r
}

/// `/dev/cu.usbmodem1103` → `usbmodem1103`.
fn short_port(port: &str) -> &str {
    let name = port.rsplit('/').next().unwrap_or(port);
    name.strip_prefix("cu.").unwrap_or(name)
}

/// Связь с платой в шапке: роль, время ответа, замок записи; адрес и подробности — в подсказке.
fn board_chip(ui: &mut egui::Ui, sh: &Shared) {
    let p = sh.pal;
    let Some(addr) = &sh.st.link else {
        let r = match &sh.st.reconnect {
            Some(rc) => {
                ui.spinner();
                chip(ui, &p, &format!("Плата: попытка {}", rc.attempts + 1), None)
                    .on_hover_text(format!("Переподключение к {}\nПоследняя ошибка: {}", rc.addr, rc.last_err))
            }
            None => {
                chip(ui, &p, "Плата", None).on_hover_text("Не подключена. Нажмите, чтобы подключить на экране «Связь»")
            }
        };
        if r.clicked() {
            sh.act(Act::Link(views::overview::Sel::Board));
        }
        return;
    };
    let q = &sh.st.link_q;
    let role = sh.st.board_role();
    let mut text = role.map_or("роль ?", |r| r.name()).to_string();
    if sh.st.link_virtual {
        text += " · виртуальная";
    }
    text += &format!(" · {:.1} мс", q.last_ms);
    let r = chip(ui, &p, "Плата", Some(&text)).on_hover_text(format!(
        "{addr}\nВремя ответа: последнее {:.1} мс, среднее {:.1} мс, максимум {:.1} мс\nОбменов {}, ошибок {}, автопереподключений {}",
        q.last_ms, q.avg_ms, q.max_ms, q.ok, q.err, q.reconnects
    ));
    if r.clicked() {
        sh.act(Act::Link(views::overview::Sel::Board));
    }
    if role == Some(Role::Undefined) {
        crate::widgets::badge(ui, &p, "роль не определена", p.err);
    }
    if !sh.st.link_virtual && sh.cfg.write_guard {
        let armed = sh.write_allowed();
        let (t, c) = if armed {
            ("🔓 запись разрешена", p.warn)
        } else {
            ("🔒 запись закрыта", p.muted)
        };
        if ui
            .add(egui::Button::new(RichText::new(t).size(12.0).color(c)).corner_radius(12))
            .on_hover_text("Предохранитель WRITE на настоящей плате. Нажмите, чтобы переключить.")
            .clicked()
        {
            sh.act(Act::Arm(!armed));
        }
    }
}

#[cfg(test)]
#[test]
fn every_screen_is_reachable_and_fits_the_board() {
    use crate::core::boards::BoardId;
    let all: Vec<_> = screens().collect();
    for (i, v) in all.iter().enumerate() {
        assert!(!all[..i].contains(v), "{v:?} в меню дважды");
    }
    let mut sh = Shared {
        st: State::default(),
        ports: vec![],
        cfg: Config { fw_kind: "c".into(), ..Config::default() },
        pal: Pal::get(true),
        view: View::Overview,
        armed_link: None,
        acts: RefCell::default(),
    };
    assert!(all.iter().all(|v| sh.visible(*v)), "у H743 с C-прошивкой видно всё");
    sh.cfg.fw_kind = "rust-async".into();
    assert!(!sh.visible(View::Tune) && sh.visible(View::Role), "у Rust нет обмена по TCP");
    sh.cfg.switch_board(BoardId::F767);
    for v in [View::Tune, View::State, View::Devices, View::Checks, View::Role, View::Buses] {
        assert!(!sh.visible(v), "{v:?} относится к проекту БУ/БЗ");
    }
    assert!(sh.visible(View::Log) && sh.visible(View::Proto) && sh.visible(View::Code));
}

#[cfg(test)]
#[test]
fn nano_route_overview_and_protocol() {
    use egui::{Event, Modifiers, PointerButton};
    for (profile, width, bridge) in
        [("c", 1080.0, true), ("rust-async", 580.0, false), ("rust-superloop", 940.0, false)]
    {
        let mut sh = Shared {
            st: State::default(),
            ports: Vec::new(),
            cfg: Config { fw_kind: profile.into(), ..Config::default() },
            pal: Pal::get(bridge),
            view: View::Overview,
            armed_link: None,
            acts: RefCell::default(),
        };
        sh.st.bridge = bridge.then(|| "test".into());
        let ctx = egui::Context::default();
        let mut vs = ViewState::default();
        let mut frame = |events, protocol| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1200.0))),
                events,
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if protocol {
                        views::proto::show(ui, &sh, &mut vs.proto);
                    } else {
                        views::overview::show(ui, &sh, &mut vs.overview);
                    }
                });
            });
            output
                .shapes
                .into_iter()
                .filter_map(|s| match s.shape {
                    egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.pos + t.galley.size() * 0.5)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        frame(vec![], false);
        let texts = frame(vec![], false);
        assert_eq!(texts.iter().any(|(s, _)| s == "gRPC"), bridge);
        let expected = if profile == "c" { "К плате: nanopb-TCP" } else { "TCP не предусмотрен" };
        assert!(texts.iter().any(|(s, _)| s.contains(expected)));
        let pos = texts.iter().find(|(s, _)| s == "Как работает Nano?").unwrap().1;
        frame(vec![Event::PointerMoved(pos)], false);
        for pressed in [true, false] {
            let click =
                Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            frame(vec![Event::PointerMoved(pos), click], false);
        }
        assert!(sh.acts.borrow().iter().any(|a| matches!(a, Act::Go(View::Proto))), "{profile} {pos:?}");
        assert!(frame(vec![], true).iter().any(|(s, _)| s.contains("Как работает Nano")));
    }
}

/// Выбор платы в шапке и подсказка, если по SWD отвечает другая.
fn board_switch(ui: &mut egui::Ui, sh: &Shared) {
    use crate::core::boards::BoardId;
    let p = sh.pal;
    let cur = sh.cfg.profile();
    egui::ComboBox::from_id_salt("board-switch")
        .selected_text(RichText::new(format!("{} · {}", cur.board, cur.chip)).color(p.fg2))
        .width(250.0)
        .show_ui(ui, |ui| {
            for b in BoardId::ALL {
                let pr = b.profile();
                let text = format!("{} · {}\n{}", pr.board, pr.chip, pr.role);
                if ui.selectable_label(b == sh.cfg.board, text).clicked() {
                    sh.act(Act::Board(b));
                }
            }
        })
        .response
        .on_hover_text(format!("{} — {}. Папка прошивки, вид и ELF у каждой платы свои.", cur.board, cur.role));
    if let Some(other) = sh.st.swd.as_ref().and_then(|s| s.chip).filter(|c| *c != sh.cfg.board) {
        let o = other.profile();
        if ui
            .add(egui::Button::new(RichText::new(format!("⚠ по SWD {} — переключить", o.short)).color(p.warn)))
            .on_hover_text(format!("ST-Link видит {} ({}), а выбрана {}.", o.board, o.chip, cur.board))
            .clicked()
        {
            sh.act(Act::Board(other));
        }
    }
}
