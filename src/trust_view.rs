//! Инфографика подлинности прошивки: крупный итог, цепочка проверки и легенда трёх исходов.
//! Рисует только то, что вернул [`crate::fwtrust`], и ничего не решает сама.
//!
//! **Файл одинаковый в Pill Studio и H7 Studio: правку переносить в обе.**
#![allow(dead_code)]

use crate::fwtrust::{marks, Class, Failure, Mark, OnBoard, Step, VerifiedPackage};
use crate::theme::{mix, Pal};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, RichText, Sense, Stroke, StrokeKind};

pub fn color(p: &Pal, c: Class) -> Color32 {
    match c {
        Class::Genuine => p.ok,
        Class::Faulty => p.warn,
        Class::Forged => p.err,
        Class::Unknown => p.muted,
    }
}

/// Крупная плашка итога: значок, заголовок заглавными, что это значит.
pub fn banner(ui: &mut egui::Ui, p: &Pal, class: Class, icon: &str, headline: &str, meaning: &str) {
    let c = color(p, class);
    egui::Frame::new()
        .fill(mix(c, 16.0, p.panel))
        .stroke(Stroke::new(2.0, c))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(icon).size(34.0).color(c).strong());
                ui.vertical(|ui| {
                    ui.label(RichText::new(headline).size(18.0).color(c).strong());
                    ui.label(RichText::new(meaning).color(p.fg));
                });
            });
        });
}

/// Итог проверки пакета (или подсказка, если проверки ещё не было).
pub fn package_banner(ui: &mut egui::Ui, p: &Pal, result: Option<&Result<VerifiedPackage, Failure>>) {
    match result {
        None => banner(
            ui,
            p,
            Class::Unknown,
            "○",
            "ПАКЕТ НЕ ПРОВЕРЕН",
            "Укажите каталог пакета и отдельный доверенный ключ и нажмите «Проверить пакет». До проверки статус ПО неизвестен.",
        ),
        Some(Ok(v)) => {
            let g = crate::fwtrust::Verdict::Genuine;
            let text = format!(
                "{} Версия {} · {} · {} · ключ {}…",
                g.meaning(),
                v.version(),
                v.target(),
                v.variant(),
                v.key_short()
            );
            banner(ui, p, g.class(), g.icon(), g.headline(), &text);
        }
        Some(Err(f)) => {
            let text = format!("{}\n\nПричина: {}", f.verdict.meaning(), f.ru);
            banner(ui, p, f.verdict.class(), f.verdict.icon(), f.verdict.headline(), &text);
        }
    }
}

/// Плашка «что сейчас во Flash платы» относительно проверенного пакета.
pub fn board_banner(ui: &mut egui::Ui, p: &Pal, on_board: &OnBoard) {
    let icon = match on_board.class() {
        Class::Genuine => "✔",
        Class::Unknown => "?",
        _ => "✖",
    };
    banner(ui, p, on_board.class(), icon, &on_board.headline(), &on_board.meaning());
}

/// Схема цепочки: шесть шагов слева направо, каждый кружок — ✔, ✖ или ○ (не проверялся).
/// Наведите на шаг — подсказка, что он проверяет.
pub fn chain(
    ui: &mut egui::Ui,
    p: &Pal,
    result: Option<&Result<VerifiedPackage, Failure>>,
    on_board: Option<&OnBoard>,
    board_hint: &str,
) {
    let mut m: Vec<Mark> = marks(result).to_vec();
    m.push(match on_board {
        Some(OnBoard::Genuine { .. }) => Mark::Ok,
        Some(OnBoard::Other { .. }) => Mark::Fail,
        _ => Mark::Skip,
    });
    let fail_class = match result {
        Some(Err(f)) => f.verdict.class(),
        _ => Class::Forged,
    };
    let n = Step::CHAIN.len();
    let width = ui.available_width().max(360.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 92.0), Sense::hover());
    let painter = ui.painter_at(rect);
    let step_w = width / n as f32;
    let r = 17.0;
    let cy = rect.top() + 28.0;
    let center = |i: usize| pos2(rect.left() + step_w * (i as f32 + 0.5), cy);
    let node_color = |i: usize| match m[i] {
        Mark::Ok => p.ok,
        Mark::Fail if i == n - 1 => p.err,
        Mark::Fail => color(p, fail_class),
        Mark::Skip => p.muted,
    };
    for i in 0..n - 1 {
        let (a, b) = (center(i), center(i + 1));
        let c = if m[i] == Mark::Ok && m[i + 1] != Mark::Skip { node_color(i + 1) } else { mix(p.muted, 50.0, p.bg) };
        let w = if m[i] == Mark::Ok { 3.0 } else { 1.5 };
        painter.line_segment([pos2(a.x + r + 2.0, a.y), pos2(b.x - r - 6.0, b.y)], Stroke::new(w, c));
        // стрелка
        let tip = pos2(b.x - r - 2.0, b.y);
        painter.add(egui::Shape::convex_polygon(
            vec![tip, pos2(tip.x - 8.0, tip.y - 5.0), pos2(tip.x - 8.0, tip.y + 5.0)],
            c,
            Stroke::NONE,
        ));
    }
    for (i, step) in Step::CHAIN.iter().enumerate() {
        let c = node_color(i);
        let at = center(i);
        let (fill, glyph) = match m[i] {
            Mark::Ok => (c, "✔"),
            Mark::Fail => (c, "✖"),
            Mark::Skip => (p.panel, "○"),
        };
        painter.circle(at, r, fill, Stroke::new(2.0, c));
        let glyph_color = if m[i] == Mark::Skip { p.muted } else { p.bg };
        painter.text(at, Align2::CENTER_CENTER, glyph, FontId::proportional(17.0), glyph_color);
        painter.text(
            pos2(at.x, cy + r + 8.0),
            Align2::CENTER_TOP,
            step.title(),
            FontId::proportional(13.0),
            if m[i] == Mark::Skip { p.muted } else { p.fg },
        );
        let state = match m[i] {
            Mark::Ok => "пройден",
            Mark::Fail => "ОШИБКА",
            Mark::Skip if i == n - 1 && on_board.is_none() => board_hint,
            Mark::Skip => "не проверялся",
        };
        painter.text(
            pos2(at.x, cy + r + 26.0),
            Align2::CENTER_TOP,
            state,
            FontId::proportional(11.0),
            if m[i] == Mark::Fail { c } else { p.muted },
        );
        let hit = egui::Rect::from_center_size(pos2(at.x, cy + 18.0), vec2(step_w, 72.0));
        let mut tip = step.what().to_string();
        if let (Mark::Fail, Some(Err(f))) = (m[i], result) {
            if f.step == *step {
                tip = format!("{tip}\n\nОшибка: {}", f.ru);
            }
        }
        if let (Step::Flash, Some(b)) = (step, on_board) {
            tip = format!("{tip}\n\n{}", b.meaning());
        }
        ui.interact(hit, ui.id().with(("trust_step", i)), Sense::hover()).on_hover_text(tip);
    }
    painter.rect_stroke(rect.shrink(1.0), 6.0, Stroke::new(1.0, p.line), StrokeKind::Inside);
}

/// Легенда трёх исходов; текущий выделен рамкой.
pub fn legend(ui: &mut egui::Ui, p: &Pal, current: Option<Class>) {
    let items = [
        (Class::Genuine, "✔ Подлинное", "подпись доверенного ключа верна, байты те, что подписаны, плата та"),
        (Class::Faulty, "⚠ Ошибочное", "подпись верна, но образ битый, не та сборка или не та плата"),
        (Class::Forged, "✖ Не подтверждено", "подписи нет, она не сходится или ключ чужой — возможная подделка"),
    ];
    ui.columns(3, |cols| {
        for (col, (class, title, text)) in cols.iter_mut().zip(items) {
            let c = color(p, class);
            let on = current == Some(class);
            egui::Frame::new()
                .fill(if on { mix(c, 18.0, p.panel) } else { p.panel })
                .stroke(Stroke::new(if on { 2.0 } else { 1.0 }, if on { c } else { p.line }))
                .corner_radius(6)
                .inner_margin(8)
                .show(col, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(title).color(c).strong());
                    ui.label(RichText::new(text).small().color(if on { p.fg } else { p.muted }));
                });
        }
    });
}

/// Метка у обычных кнопок «Прошить ELF» / «Сверить»: подпись в этом пути не проверяется.
pub fn dev_note(ui: &mut egui::Ui, p: &Pal) {
    ui.label(
        RichText::new("Сборка разработчика: подпись не проверяется. «Совпадает с ELF» значит «на плате эта локальная сборка», а не «подлинное ПО».")
            .small()
            .color(p.muted),
    );
}

/// Кнопка «❓ Справка» и окно справки по технологии: как устроено, почему так и от чего защищает.
pub fn help_button(ui: &mut egui::Ui, p: &Pal) {
    let id = egui::Id::new("fwtrust_help_open");
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    if ui
        .button(RichText::new("❓ Справка: как это работает и от чего защищает").strong())
        .on_hover_text("Технология подписи, почему сделано именно так, от чего защищает и от чего нет")
        .clicked()
    {
        open = !open;
    }
    if open {
        egui::Window::new("Подлинность ПО — справка")
            .id(egui::Id::new("fwtrust_help_window"))
            .open(&mut open)
            .default_size([720.0, 640.0])
            .max_width(760.0)
            .default_pos(ui.ctx().content_rect().center_top() + vec2(-360.0, 40.0))
            .vscroll(true)
            .collapsible(false)
            .show(ui.ctx(), |ui| help_body(ui, p));
    }
    ui.data_mut(|d| d.insert_temp(id, open));
}

fn h(ui: &mut egui::Ui, p: &Pal, text: &str) {
    ui.add_space(8.0);
    ui.label(RichText::new(text).size(16.0).strong().color(p.fg));
}

fn para(ui: &mut egui::Ui, p: &Pal, text: &str) {
    ui.label(RichText::new(text).color(p.fg2));
}

fn rows(ui: &mut egui::Ui, p: &Pal, _id: &str, rows: &[(&str, &str, &str)]) {
    for (mark, what, why) in rows {
        let c = match *mark {
            "✔" => p.ok,
            "✖" => p.err,
            "⚠" => p.warn,
            _ => p.accent,
        };
        ui.horizontal_top(|ui| {
            ui.add_sized([18.0, 18.0], egui::Label::new(RichText::new(*mark).color(c).strong()));
            ui.vertical(|ui| {
                ui.label(RichText::new(*what).color(p.fg).strong());
                ui.add(egui::Label::new(RichText::new(*why).color(p.fg2)).wrap());
            });
        });
        ui.add_space(3.0);
    }
}

/// Текст справки. Общий для Pill Studio и H7 Studio.
pub fn help_body(ui: &mut egui::Ui, p: &Pal) {
    h(ui, p, "Коротко");
    para(
        ui,
        p,
        "Издатель прошивки один раз подписывает пакет своим закрытым ключом. У вас есть только его открытый ключ. \
         Студия по открытому ключу проверяет, что пакет выпустил владелец закрытого ключа и после подписи в нём не \
         изменился ни один байт. Подделать такую подпись без закрытого ключа практически невозможно, а открытый ключ \
         не позволяет подписывать — его можно спокойно раздавать.",
    );

    h(ui, p, "Что лежит в пакете");
    rows(
        ui,
        p,
        "fwtrust_help_files",
        &[
            ("•", "firmware.bin", "сам образ Flash с адреса 0x08000000, ровно те байты, что будут записаны"),
            ("•", "manifest.json", "паспорт: плата (target), вариант сборки, версия, Git-commit, адрес и размер Flash, длина и SHA-256 образа, отпечаток ключа"),
            ("•", "manifest.sig", "подпись ECDSA P-256 над точными байтами manifest.json (64 байта)"),
            ("•", "ключ .sec1", "открытый ключ издателя, 65 байт. НЕ входит в пакет — берётся из отдельного доверенного источника"),
        ],
    );

    h(ui, p, "Как идёт проверка");
    para(
        ui,
        p,
        "1. Ключ: берётся из отдельного файла, а не из пакета.\n\
         2. Подпись: подпись manifest.json сходится с ключом — значит, паспорт выпустил издатель и его никто не менял.\n\
         3. Манифест: формат v1, отпечаток ключа, версия, commit.\n\
         4. Плата: пакет для выбранной платы и варианта, адрес и размер Flash совпадают.\n\
         5. Образ: SHA-256 firmware.bin равен записанному в паспорте; векторы сброса и строка версии подходят этой плате.\n\
         6. Flash платы: по SWD читается записанный диапазон и сравнивается с подписанными байтами.\n\
         Первая ошибка останавливает цепочку: на схеме видно, на каком шаге и почему.",
    );

    h(ui, p, "Почему сделано именно так");
    rows(
        ui,
        p,
        "fwtrust_help_why",
        &[
            ("•", "ECDSA P-256 + SHA-256", "стандарт NIST (FIPS 186-5, FIPS 180-4), тот же, что в MCUboot, TF-M и безопасной загрузке STM32. Ключ маленький, проверка быстрая, библиотеки проверены"),
            ("•", "Подписан паспорт, а не только образ", "в подписи заодно закреплены плата, вариант, версия и адрес. Нельзя подсунуть образ Blue Pill в пакет Black Pill или выдать старую сборку за новую — паспорт перестанет сходиться"),
            ("•", "SHA-256 образа внутри паспорта", "образ может быть большим; подписывается короткий паспорт, а он однозначно указывает на эти байты"),
            ("•", "Ключ отдельно от пакета", "если брать ключ из пакета, злоумышленник подпишет подделку своим ключом и положит его рядом — проверка «пройдёт». Кому вы доверяете, решает происхождение ключа"),
            ("•", "Цель выбираете вы, а не пакет", "плата и вариант берутся из выбора в студии, иначе пакет сам бы сказал, для чего он годится"),
            ("•", "Перепроверка перед записью", "файлы читаются и проверяются ещё раз прямо перед прошивкой, а пишутся байты из памяти — подмена файла между проверкой и записью не пройдёт"),
            ("•", "Сверка Flash после записи", "подпись доказывает подлинность файла, а чтение по SWD — что в чипе лежат именно эти байты (сбой записи, другая прошивка)"),
            ("•", "Три цвета", "жёлтое «ошибочное» — пакет издателя, но битый или не тот: это авария, нужен правильный файл. Красное «не подтверждено» — происхождение не доказано: так выглядит подделка"),
        ],
    );

    h(ui, p, "От чего защищает");
    rows(
        ui,
        p,
        "fwtrust_help_yes",
        &[
            ("✔", "Порча файла", "битый при копировании или скачивании образ — «ОШИБОЧНОЕ», прошивка запрещена"),
            ("✔", "Не тот пакет", "пакет другой платы или варианта (Blue ↔ Black, C ↔ Rust) — «ОШИБОЧНОЕ»"),
            ("✔", "Подделка и изменение", "образ или паспорт, изменённые без закрытого ключа, неподписанный или чужой пакет — «НЕ ПОДТВЕРЖДЕНО»"),
            ("✔", "Ключ из пакета", "попытка «подтвердить» пакет его же ключом — отказ"),
            ("✔", "Подмена после проверки", "смена файлов на диске сразу пересчитывает итог; запись идёт только из проверенной памяти"),
            ("✔", "Не та прошивка на плате", "сверка по SWD показывает «НА ПЛАТЕ ДРУГОЕ ПО» с адресом первого отличия"),
        ],
    );

    h(ui, p, "От чего НЕ защищает");
    rows(
        ui,
        p,
        "fwtrust_help_no",
        &[
            ("✖", "Прошивка мимо студии", "в чипе нет Secure Boot: ST-Link, CubeProgrammer или UART-загрузчик запишут и запустят любой код. Проверка — на стороне студии, а не чипа"),
            ("✖", "Кража закрытого ключа", "кто владеет закрытым ключом, тот подпишет что угодно. Ключ хранить вне Git, CI и рабочих ПК; пилотные ключи не выпускные"),
            ("✖", "Откат на старую версию", "старый подписанный пакет остаётся подлинным: security_counter подписан, но минимум нигде не хранится"),
            ("✖", "Чтение и копирование", "подпись не шифрует: образ открыт, Flash читается по SWD (RDP не включён)"),
            ("✖", "Остаток Flash", "сверяется только диапазон образа; что лежит за ним, не проверяется"),
            ("⚠", "«Версия со слов платы»", "ответ по UART — это то, что прошивка говорит о себе. CRC16 в UART защищает от помех, а не от умысла"),
        ],
    );

    h(ui, p, "Как сделать сильнее (следующие шаги)");
    para(
        ui,
        p,
        "• Secure Boot в самом чипе (например MCUboot): загрузчик проверяет подпись при каждом старте и не запустит чужой код.\n\
         • Защищённый счётчик версий — запрет отката.\n\
         • RDP/WRP — запрет чтения и перезаписи Flash по SWD (снятие RDP стирает чип).\n\
         • Аппаратный корень доверия: STM32H5/U5 с TrustZone и защищённым хранением ключа; аттестация — устройство само доказывает, что в нём.\n\
         • Закрытый ключ — в HSM или на отдельном офлайн-подписчике, с планом отзыва и замены.",
    );
    ui.add_space(6.0);
    ui.label(RichText::new("Подробно: FIRMWARE_TRUST_GUIDE.md (Pill Studio) и FIRMWARE_TRUST.md (H7 Studio).").small().color(p.muted));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fwtrust::{Verdict, Step};

    #[test]
    fn draws_every_state_offscreen() {
        let ctx = egui::Context::default();
        let p = crate::theme::Pal::get(true);
        let fails = [Verdict::WrongTarget, Verdict::Faulty, Verdict::Forged, Verdict::Input].map(|v| {
            Err(Failure { step: Step::Signature, verdict: v, detail: "x".into(), ru: "пример".into() })
        });
        for r in fails.iter().map(Some).chain([None]) {
            for b in [None, Some(OnBoard::Genuine { bytes: 8 }), Some(OnBoard::Other { at: 0x0800_0004 })] {
                let out = ctx.run(Default::default(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        package_banner(ui, &p, r);
                        chain(ui, &p, r, b.as_ref(), "нет SWD");
                        legend(ui, &p, r.and_then(|r| r.as_ref().err()).map(|f| f.verdict.class()));
                        if let Some(b) = &b {
                            board_banner(ui, &p, b);
                        }
                    });
                });
                assert!(!out.shapes.is_empty());
            }
        }
        let out = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                help_button(ui, &p);
                help_body(ui, &p);
            });
        });
        assert!(!out.shapes.is_empty());
    }
}
