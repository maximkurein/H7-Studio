//! Значки боковой панели: тонкие линии на сетке 16×16, как в Pill Studio —
//! один стиль для всех экранов и никакой зависимости от глифов системного шрифта.

use crate::app::View;
use eframe::egui::{pos2, vec2, Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind};
use std::f32::consts::PI;

pub fn paint(painter: &Painter, rect: Rect, view: View, color: Color32) {
    let k = rect.width() / 16.0;
    let at = |x: f32, y: f32| rect.min + vec2(x, y) * k;
    let s = Stroke::new(1.4 * k, color);
    let line = |pts: &[(f32, f32)]| {
        painter.add(Shape::line(pts.iter().map(|&(x, y)| at(x, y)).collect(), s));
    };
    let frame = |x0: f32, y0: f32, x1: f32, y1: f32| {
        painter.rect_stroke(Rect::from_min_max(at(x0, y0), at(x1, y1)), 1.5 * k, s, StrokeKind::Middle);
    };
    let dot = |x: f32, y: f32, r: f32| {
        painter.circle_filled(at(x, y), r * k, color);
    };
    match view {
        // две точки и канал между ними
        View::Overview => {
            painter.circle_stroke(at(3.5, 8.0), 2.2 * k, s);
            painter.circle_stroke(at(12.5, 8.0), 2.2 * k, s);
            line(&[(5.7, 8.0), (10.3, 8.0)]);
        }
        View::Code => {
            line(&[(5.0, 4.0), (1.5, 8.0), (5.0, 12.0)]);
            line(&[(11.0, 4.0), (14.5, 8.0), (11.0, 12.0)]);
            line(&[(9.3, 3.0), (6.7, 13.0)]);
        }
        View::Swd => {
            painter.circle_stroke(at(8.0, 8.0), 5.0 * k, s);
            dot(8.0, 8.0, 1.6);
            for (a, b) in [
                ((8.0, 1.0), (8.0, 4.5)),
                ((8.0, 11.5), (8.0, 15.0)),
                ((1.0, 8.0), (4.5, 8.0)),
                ((11.5, 8.0), (15.0, 8.0)),
            ] {
                line(&[a, b]);
            }
        }
        // ручка регулятора
        View::Tune => {
            painter.circle_stroke(at(8.0, 8.0), 6.0 * k, s);
            line(&[(8.0, 8.0), (11.6, 4.4)]);
        }
        // стрелочный прибор
        View::State | View::Devices => {
            let arc: Vec<Pos2> = (0..=20)
                .map(|i| PI + PI * i as f32 / 20.0)
                .map(|a| pos2(at(8.0, 11.0).x + 6.3 * k * a.cos(), at(8.0, 11.0).y + 6.3 * k * a.sin()))
                .collect();
            painter.add(Shape::line(arc, s));
            line(&[(1.7, 11.0), (14.3, 11.0)]);
            line(&[(8.0, 11.0), (10.6, 7.2)]);
        }
        View::Exchange | View::Log | View::Proto => {
            line(&[(2.0, 5.5), (14.0, 5.5), (11.0, 2.5)]);
            line(&[(14.0, 10.5), (2.0, 10.5), (5.0, 13.5)]);
        }
        View::Checks => {
            for y in [4.0, 11.5] {
                line(&[(1.5, y), (3.2, y + 1.7), (6.0, y - 1.6)]);
                line(&[(8.5, y), (14.5, y)]);
            }
        }
        View::Rtos => line(&[(1.0, 8.5), (4.5, 8.5), (6.5, 3.0), (9.5, 13.0), (11.5, 8.5), (15.0, 8.5)]),
        View::Board | View::Role | View::Buses => {
            frame(1.5, 4.0, 14.5, 12.0);
            for i in 0..4 {
                dot(4.0 + i as f32 * 2.7, 6.0, 0.8);
                dot(4.0 + i as f32 * 2.7, 10.0, 0.8);
            }
        }
        View::Mcu | View::Memory => {
            frame(4.0, 4.0, 12.0, 12.0);
            for c in [6.0, 10.0] {
                line(&[(c, 1.5), (c, 4.0)]);
                line(&[(c, 12.0), (c, 14.5)]);
                line(&[(1.5, c), (4.0, c)]);
                line(&[(12.0, c), (14.5, c)]);
            }
        }
        View::Trust => {
            line(&[(8.0, 1.5), (13.5, 3.5), (13.0, 9.5), (8.0, 14.5), (3.0, 9.5), (2.5, 3.5), (8.0, 1.5)]);
            line(&[(5.5, 7.5), (7.5, 9.5), (10.8, 5.8)]);
        }
        View::Settings => {
            for (y, x) in [(3.5, 10.5), (8.0, 5.0), (12.5, 9.0)] {
                line(&[(1.5, y), (14.5, y)]);
                dot(x, y, 2.0);
            }
        }
    }
}
