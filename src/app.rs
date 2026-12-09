//! Оболочка: навигация, верхняя строка со связями, тосты, кадр.
//! Экраны получают `&Shared` и ставят `Act`, которые выполняются после кадра.

use crate::core::catalog::Role;
use crate::core::config::Config;
use crate::core::serial::{self, PortInfo};
use crate::core::vboard;
use crate::theme::{self, Pal};
use crate::views;
use crate::widgets::chip;
use crate::worker::{Job, State, Tone, Worker};
use eframe::egui::{self, RichText};
use std::cell::RefCell;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Overview,
    Role,
    Devices,
    Exchange,
    Buses,
    Log,
    Checks,
    Swd,
    Settings,
}

/// (экран, значок, название, подсказка)
pub const NAV: &[(View, &str, &str, &str)] = &[
    (View::Overview, "◉", "Обзор", "связи и главное о плате"),
    (View::Role, "⇅", "Роль и перемычка", "PG14, DD25, адреса БУ / БЗ / UNDEFINED"),
    (View::Devices, "▦", "Устройства", "READ / WRITE по каждому устройству роли"),
    (View::Exchange, "⇄", "Обмен", "кадры nanopb-TCP в hex, свой кадр"),
    (View::Buses, "≣", "Шины и выводы", "что прошивка выставила на шины и стробы"),
    (View::Log, "☰", "Лог USART3", "текстовый лог прошивки"),
    (View::Checks, "✓", "Проверки", "шаги START.md автоматически"),
    (View::Swd, "⚙", "SWD", "OpenOCD: ядро, регистры, причина сброса"),
    (View::Settings, "⚒", "Настройки", "адреса, порты, OpenOCD"),
];

pub enum Act {
    Job(Box<Job>),
    Go(View),
    SaveCfg(Box<Config>),
    RefreshPorts,
    Theme(bool),
}

pub struct Shared {
    pub st: State,
    pub cfg: Config,
    pub ports: Vec<PortInfo>,
    pub pal: Pal,
    pub view: View,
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
        self.job(Job::ConnectVirtual(self.cfg.vboard_port, self.cfg.vboard_pg14));
    }
    pub fn connect_real(&self, r: Role) {
        self.job(Job::Connect(r, self.cfg.addr(r).to_string()));
    }
}

#[derive(Default)]
pub struct ViewState {
    pub devices: views::devices::St,
    pub exchange: views::exchange::St,
    pub log: views::log::St,
    pub settings: views::settings::St,
    pub role: views::role::St,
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
}

impl App {
    pub fn new(cc: &eframe::CreationContext) -> App {
        let cfg = Config::load();
        theme::install_fonts(&cc.egui_ctx);
        let pal = Pal::get(cfg.dark);
        theme::apply(&cc.egui_ctx, &pal);
        let worker = Worker::spawn(cc.egui_ctx.clone(), cfg.timeout_ms, cfg.poll_ms);
        let shots = crate::shots::Shots::from_env();
        if shots.is_some() && vboard::AVAILABLE {
            worker.send(Job::ConnectVirtual(cfg.vboard_port, cfg.vboard_pg14));
            worker.send(Job::Command {
                device: "bu_rfswitch_s1".into(),
                cmd: 2,
                payload: Some(crate::core::pb::Payload::Generic(vec![1])),
            });
            worker.send(Job::Checks);
        }
        App {
            sh: Shared {
                st: State::default(),
                ports: serial::list_ports(),
                cfg,
                pal,
                view: View::Overview,
                acts: RefCell::new(vec![]),
            },
            vs: ViewState::default(),
            worker,
            toasts: vec![],
            shots,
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
        self.toasts.push(ToastMsg { tone, text, until: Instant::now() + Duration::from_secs(secs) });
        if self.toasts.len() > 5 {
            self.toasts.remove(0);
        }
    }

    fn run(&mut self, ctx: &egui::Context, a: Act) {
        match a {
            Act::Job(j) => self.worker.send(*j),
            Act::Go(v) => self.sh.view = v,
            Act::SaveCfg(c) => {
                if c.poll_ms != self.sh.cfg.poll_ms {
                    self.worker.send(Job::PollMs(c.poll_ms));
                }
                if c.timeout_ms != self.sh.cfg.timeout_ms {
                    self.worker.send(Job::Timeout(c.timeout_ms));
                }
                self.sh.cfg = *c;
                self.sh.cfg.save();
                self.toast(Tone::Ok, "Настройки сохранены".into());
            }
            Act::RefreshPorts => self.sh.ports = serial::list_ports(),
            Act::Theme(dark) => {
                self.sh.cfg.dark = dark;
                self.sh.cfg.save();
                self.sh.pal = Pal::get(dark);
                theme::apply(ctx, &self.sh.pal);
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
                    ui.label(RichText::new("STM32H743ZIT6 · плата контроллера БУ/БЗ").color(p.muted));
                    ui.add_space(12.0);
                    let link = sh.st.link.as_deref().map(|a| {
                        if sh.st.link_virtual {
                            format!("{a} · виртуальная")
                        } else {
                            a.to_string()
                        }
                    });
                    if chip(ui, &p, "Плата", link.as_deref().unwrap_or("нет"), link.is_some()).clicked() {
                        sh.act(Act::Go(View::Overview));
                    }
                    if let Some(r) = sh.st.board_role() {
                        let c = match r {
                            Role::Undefined => p.err,
                            _ => p.ok,
                        };
                        crate::widgets::badge(ui, &p, &format!("роль {}", r.name()), c);
                    }
                    let lp = sh.st.log_port.as_deref();
                    if chip(
                        ui,
                        &p,
                        "USART3",
                        lp.unwrap_or(if sh.st.vboard.is_some() { "виртуальный" } else { "нет" }),
                        lp.is_some() || sh.st.vboard.is_some(),
                    )
                    .clicked()
                    {
                        sh.act(Act::Go(View::Log));
                    }
                    let swd = sh.st.swd.as_ref().map(|s| format!("{} · {}", s.desc, s.state));
                    if chip(ui, &p, "SWD", swd.as_deref().unwrap_or("нет"), swd.is_some()).clicked() {
                        sh.act(Act::Go(View::Swd));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let dark = sh.cfg.dark;
                        if ui.button(if dark { "☀ Светлая" } else { "☾ Тёмная" }).clicked() {
                            sh.act(Act::Theme(!dark));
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
                for (v, icon, title, hint) in NAV {
                    let sel = sh.view == *v;
                    let text =
                        RichText::new(format!("{icon}  {title}")).size(14.0).color(if sel { p.accent } else { p.fg });
                    if ui.add_sized([196.0, 30.0], egui::Button::selectable(sel, text)).on_hover_text(*hint).clicked() {
                        sh.act(Act::Go(*v));
                    }
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    ui.hyperlink_to(
                        RichText::new("github.com/maximkurein/H7-Studio").small(),
                        "https://github.com/maximkurein/H7-Studio",
                    );
                    ui.label(RichText::new("Developer Kurein MN").small().color(p.muted));
                    ui.label(RichText::new(format!("v{}", env!("CARGO_PKG_VERSION"))).small().color(p.muted));
                    if !vboard::AVAILABLE {
                        ui.label(RichText::new("собрано без виртуальной платы").small().color(p.warn));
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
        self.top_bar(ctx);
        self.sidebar(ctx);
        let p = self.sh.pal;
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.bg).inner_margin(egui::Margin::symmetric(18, 14)))
            .show(ctx, |ui| {
                let sh = &self.sh;
                let vs = &mut self.vs;
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match sh.view {
                    View::Overview => views::overview::show(ui, sh),
                    View::Role => views::role::show(ui, sh, &mut vs.role),
                    View::Devices => views::devices::show(ui, sh, &mut vs.devices),
                    View::Exchange => views::exchange::show(ui, sh, &mut vs.exchange),
                    View::Buses => views::buses::show(ui, sh),
                    View::Log => views::log::show(ui, sh, &mut vs.log),
                    View::Checks => views::checks::show(ui, sh),
                    View::Swd => views::swd::show(ui, sh),
                    View::Settings => views::settings::show(ui, sh, &mut vs.settings),
                });
            });
        self.show_toasts(ctx);
        let acts: Vec<Act> = self.sh.acts.borrow_mut().drain(..).collect();
        for a in acts {
            self.run(ctx, a);
        }
        if self.sh.st.vboard.is_some() || self.sh.st.link.is_some() || self.sh.st.log_port.is_some() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        if let Some(s) = &mut self.shots {
            s.tick(ctx);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.sh.cfg.save();
    }
}
