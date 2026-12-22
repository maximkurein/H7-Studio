//! Обход экранов для визуальной проверки: `APP_SHOTS=<папка> h7-studio` проходит все
//! экраны (тёмная, затем светлая тема), сохраняет `NN_name.bmp` и закрывает окно.
//! Данные — виртуальная плата; `APP_SHOTS_OFFLINE=1` — без платы, `APP_ZOOM=1.3` — как в узком окне.

use crate::app::View;
use eframe::egui::{self, ColorImage};
use std::path::PathBuf;

/// `APP_SHOTS_ONLY=Trust` — снять только этот экран (имя варианта `View`).
fn steps(views: &[View]) -> Vec<(View, bool)> {
    let only = std::env::var("APP_SHOTS_ONLY").ok();
    let pick = |v: &View| only.as_ref().is_none_or(|o| *o == format!("{v:?}"));
    let mut v: Vec<_> = views.iter().filter(|n| pick(n)).map(|n| (*n, true)).collect();
    v.extend(views.iter().filter(|n| pick(n)).map(|n| (*n, false)));
    v
}

pub struct Shots {
    dir: PathBuf,
    steps: Vec<(View, bool)>,
    idx: usize,
    frames: u32,
    pending: bool,
}

impl Shots {
    pub fn from_env(views: Vec<View>) -> Option<Shots> {
        let dir = PathBuf::from(std::env::var_os("APP_SHOTS")?);
        std::fs::create_dir_all(&dir).ok()?;
        Some(Shots { dir, steps: steps(&views), idx: 0, frames: 0, pending: false })
    }

    pub fn current(&self) -> Option<(View, bool)> {
        self.steps.get(self.idx).copied()
    }

    pub fn tick(&mut self, ctx: &egui::Context) {
        let Some((view, dark)) = self.current() else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        };
        let image = ctx.input(|i| {
            i.raw.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(img) = image {
            let name = format!("{:02}_{:?}_{}.bmp", self.idx + 1, view, if dark { "dark" } else { "light" });
            let _ = write_bmp(&self.dir.join(name), &img);
            self.idx += 1;
            self.frames = 0;
            self.pending = false;
        } else if !self.pending {
            self.frames += 1;
            let settle = if self.idx == 0 { 200 } else { 25 };
            if self.frames > settle {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
                self.pending = true;
            }
        }
        ctx.request_repaint();
    }
}

fn write_bmp(path: &std::path::Path, img: &ColorImage) -> std::io::Result<()> {
    let [w, h] = img.size;
    let row = (w * 3).div_ceil(4) * 4;
    let size = 54 + row * h;
    let mut b = Vec::with_capacity(size);
    b.extend_from_slice(b"BM");
    b.extend_from_slice(&(size as u32).to_le_bytes());
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&54u32.to_le_bytes());
    b.extend_from_slice(&40u32.to_le_bytes());
    b.extend_from_slice(&(w as i32).to_le_bytes());
    b.extend_from_slice(&(h as i32).to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&24u16.to_le_bytes());
    b.extend_from_slice(&[0; 24]);
    for y in (0..h).rev() {
        let start = b.len();
        for x in 0..w {
            let c = img.pixels[y * w + x];
            b.extend_from_slice(&[c.b(), c.g(), c.r()]);
        }
        b.resize(start + row, 0);
    }
    std::fs::write(path, b)
}
