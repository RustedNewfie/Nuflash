//! Painted language flags for the Settings picker (sibling Nuframe parity;
//! egui has no color-emoji font, so flags are drawn with the painter).

use eframe::egui;

pub fn paint_flag_icon(ui: &mut egui::Ui, lang: &str) -> egui::Response {
    paint_flag_icon_with_sense(ui, lang, egui::Sense::click())
}

pub fn paint_flag_icon_static(ui: &mut egui::Ui, lang: &str) -> egui::Response {
    paint_flag_icon_with_sense(ui, lang, egui::Sense::hover())
}

fn paint_flag_icon_with_sense(ui: &mut egui::Ui, lang: &str, sense: egui::Sense) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(18.0, 12.0), sense);
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let p = ui.painter();
    let r = egui::CornerRadius::same(2);
    let band_h = |top: f32, bot: f32| {
        egui::Rect::from_min_max(
            egui::pos2(rect.left(), rect.top() + rect.height() * top),
            egui::pos2(rect.right(), rect.top() + rect.height() * bot),
        )
    };
    let band_v = |left: f32, right: f32| {
        egui::Rect::from_min_max(
            egui::pos2(rect.left() + rect.width() * left, rect.top()),
            egui::pos2(rect.left() + rect.width() * right, rect.bottom()),
        )
    };
    let white = egui::Color32::from_rgb(248, 250, 252);
    let black = egui::Color32::from_rgb(24, 24, 27);
    let red = egui::Color32::from_rgb(214, 40, 40);
    let blue = egui::Color32::from_rgb(29, 78, 216);
    let dark_blue = egui::Color32::from_rgb(17, 56, 130);
    let light_blue = egui::Color32::from_rgb(56, 146, 227);
    let yellow = egui::Color32::from_rgb(250, 204, 21);
    let green = egui::Color32::from_rgb(21, 128, 61);
    let orange = egui::Color32::from_rgb(234, 88, 12);
    let maroon = egui::Color32::from_rgb(140, 30, 60);

    match lang {
        "en" => {
            p.rect_filled(rect, r, dark_blue);
            let s_w = egui::Stroke::new(2.2_f32, white);
            let s_r = egui::Stroke::new(1.1_f32, red);
            p.line_segment([rect.left_top(), rect.right_bottom()], s_w);
            p.line_segment([rect.left_bottom(), rect.right_top()], s_w);
            p.line_segment([rect.left_top(), rect.right_bottom()], s_r);
            p.line_segment([rect.left_bottom(), rect.right_top()], s_r);
            p.rect_filled(band_h(0.36, 0.64), 0.0, white);
            p.rect_filled(band_v(0.40, 0.60), 0.0, white);
            p.rect_filled(band_h(0.42, 0.58), 0.0, red);
            p.rect_filled(band_v(0.44, 0.56), 0.0, red);
        }
        "es" => {
            p.rect_filled(band_h(0.0, 0.25), 0.0, red);
            p.rect_filled(band_h(0.25, 0.75), 0.0, yellow);
            p.rect_filled(band_h(0.75, 1.0), 0.0, red);
        }
        "fr" => {
            p.rect_filled(band_v(0.0, 0.34), 0.0, blue);
            p.rect_filled(band_v(0.33, 0.67), 0.0, white);
            p.rect_filled(band_v(0.66, 1.0), 0.0, red);
        }
        "pt" => {
            p.rect_filled(band_v(0.0, 0.40), 0.0, green);
            p.rect_filled(band_v(0.40, 1.0), 0.0, red);
            p.circle_filled(
                egui::pos2(rect.left() + rect.width() * 0.40, rect.center().y),
                2.5,
                yellow,
            );
        }
        "de" => {
            p.rect_filled(band_h(0.0, 0.34), 0.0, black);
            p.rect_filled(band_h(0.33, 0.67), 0.0, red);
            p.rect_filled(band_h(0.66, 1.0), 0.0, yellow);
        }
        "tr" => {
            p.rect_filled(rect, r, red);
            let c = egui::pos2(rect.left() + rect.width() * 0.40, rect.center().y);
            p.circle_filled(c, 3.3, white);
            p.circle_filled(egui::pos2(c.x + 1.1, c.y), 2.5, red);
            p.circle_filled(
                egui::pos2(rect.left() + rect.width() * 0.68, rect.center().y),
                1.1,
                white,
            );
        }
        "pl" => {
            p.rect_filled(band_h(0.0, 0.50), 0.0, white);
            p.rect_filled(band_h(0.50, 1.0), 0.0, red);
        }
        "cs" => {
            p.rect_filled(band_h(0.0, 0.50), 0.0, white);
            p.rect_filled(band_h(0.50, 1.0), 0.0, red);
            p.add(egui::Shape::convex_polygon(
                vec![
                    rect.left_top(),
                    egui::pos2(rect.left() + rect.width() * 0.50, rect.center().y),
                    rect.left_bottom(),
                ],
                dark_blue,
                egui::Stroke::NONE,
            ));
        }
        "sv" => {
            p.rect_filled(rect, r, blue);
            p.rect_filled(band_h(0.40, 0.60), 0.0, yellow);
            p.rect_filled(band_v(0.28, 0.41), 0.0, yellow);
        }
        "fi" => {
            p.rect_filled(rect, r, white);
            p.rect_filled(band_h(0.38, 0.62), 0.0, blue);
            p.rect_filled(band_v(0.28, 0.43), 0.0, blue);
        }
        "no" => {
            p.rect_filled(rect, r, red);
            p.rect_filled(band_h(0.35, 0.65), 0.0, white);
            p.rect_filled(band_v(0.26, 0.44), 0.0, white);
            p.rect_filled(band_h(0.42, 0.58), 0.0, dark_blue);
            p.rect_filled(band_v(0.30, 0.40), 0.0, dark_blue);
        }
        "da" => {
            p.rect_filled(rect, r, red);
            p.rect_filled(band_h(0.41, 0.59), 0.0, white);
            p.rect_filled(band_v(0.28, 0.40), 0.0, white);
        }
        "sk" => {
            p.rect_filled(band_h(0.0, 0.34), 0.0, white);
            p.rect_filled(band_h(0.33, 0.67), 0.0, blue);
            p.rect_filled(band_h(0.66, 1.0), 0.0, red);
            p.rect_filled(
                egui::Rect::from_center_size(
                    egui::pos2(rect.left() + rect.width() * 0.30, rect.center().y),
                    egui::vec2(4.2, 5.2),
                ),
                1.0,
                red,
            );
        }
        "sl" => {
            p.rect_filled(band_h(0.0, 0.34), 0.0, white);
            p.rect_filled(band_h(0.33, 0.67), 0.0, blue);
            p.rect_filled(band_h(0.66, 1.0), 0.0, red);
            p.rect_filled(
                egui::Rect::from_center_size(
                    egui::pos2(
                        rect.left() + rect.width() * 0.28,
                        rect.top() + rect.height() * 0.32,
                    ),
                    egui::vec2(3.4, 3.6),
                ),
                0.8,
                dark_blue,
            );
        }
        "hr" => {
            p.rect_filled(band_h(0.0, 0.34), 0.0, red);
            p.rect_filled(band_h(0.33, 0.67), 0.0, white);
            p.rect_filled(band_h(0.66, 1.0), 0.0, blue);
            p.rect_filled(
                egui::Rect::from_center_size(rect.center(), egui::vec2(3.8, 4.4)),
                0.6,
                red,
            );
        }
        "it" => {
            p.rect_filled(band_v(0.0, 0.34), 0.0, green);
            p.rect_filled(band_v(0.33, 0.67), 0.0, white);
            p.rect_filled(band_v(0.66, 1.0), 0.0, red);
        }
        "nl" => {
            p.rect_filled(band_h(0.0, 0.34), 0.0, red);
            p.rect_filled(band_h(0.33, 0.67), 0.0, white);
            p.rect_filled(band_h(0.66, 1.0), 0.0, dark_blue);
        }
        "hu" => {
            p.rect_filled(band_h(0.0, 0.34), 0.0, red);
            p.rect_filled(band_h(0.33, 0.67), 0.0, white);
            p.rect_filled(band_h(0.66, 1.0), 0.0, green);
        }
        "ro" => {
            p.rect_filled(band_v(0.0, 0.34), 0.0, dark_blue);
            p.rect_filled(band_v(0.33, 0.67), 0.0, yellow);
            p.rect_filled(band_v(0.66, 1.0), 0.0, red);
        }
        "lt" => {
            p.rect_filled(band_h(0.0, 0.34), 0.0, yellow);
            p.rect_filled(band_h(0.33, 0.67), 0.0, green);
            p.rect_filled(band_h(0.66, 1.0), 0.0, red);
        }
        "lv" => {
            p.rect_filled(band_h(0.0, 0.40), 0.0, maroon);
            p.rect_filled(band_h(0.40, 0.60), 0.0, white);
            p.rect_filled(band_h(0.60, 1.0), 0.0, maroon);
        }
        "et" => {
            p.rect_filled(band_h(0.0, 0.34), 0.0, blue);
            p.rect_filled(band_h(0.33, 0.67), 0.0, black);
            p.rect_filled(band_h(0.66, 1.0), 0.0, white);
        }
        "is" => {
            p.rect_filled(rect, r, blue);
            p.rect_filled(band_h(0.35, 0.65), 0.0, white);
            p.rect_filled(band_v(0.26, 0.44), 0.0, white);
            p.rect_filled(band_h(0.42, 0.58), 0.0, red);
            p.rect_filled(band_v(0.30, 0.40), 0.0, red);
        }
        "ca" => {
            p.rect_filled(rect, r, yellow);
            for i in [1, 3, 5, 7] {
                let t = i as f32 / 9.0;
                let b = (i + 1) as f32 / 9.0;
                p.rect_filled(band_h(t, b), 0.0, red);
            }
        }
        "eu" => {
            p.rect_filled(rect, r, red);
            let s_g = egui::Stroke::new(2.0_f32, green);
            p.line_segment([rect.left_top(), rect.right_bottom()], s_g);
            p.line_segment([rect.left_bottom(), rect.right_top()], s_g);
            p.rect_filled(band_h(0.40, 0.60), 0.0, white);
            p.rect_filled(band_v(0.42, 0.58), 0.0, white);
        }
        "gl" => {
            p.rect_filled(rect, r, white);
            p.line_segment(
                [rect.left_top(), rect.right_bottom()],
                egui::Stroke::new(2.6_f32, light_blue),
            );
        }
        "cy" => {
            p.rect_filled(band_h(0.0, 0.50), 0.0, white);
            p.rect_filled(band_h(0.50, 1.0), 0.0, green);
            p.rect_filled(
                egui::Rect::from_center_size(rect.center(), egui::vec2(7.0, 4.0)),
                1.0,
                red,
            );
        }
        "ga" => {
            p.rect_filled(band_v(0.0, 0.34), 0.0, green);
            p.rect_filled(band_v(0.33, 0.67), 0.0, white);
            p.rect_filled(band_v(0.66, 1.0), 0.0, orange);
        }
        "mt" => {
            p.rect_filled(band_v(0.0, 0.50), 0.0, white);
            p.rect_filled(band_v(0.50, 1.0), 0.0, red);
            p.rect_filled(
                egui::Rect::from_center_size(
                    egui::pos2(rect.left() + 3.2, rect.top() + 3.2),
                    egui::vec2(2.6, 2.6),
                ),
                0.4,
                egui::Color32::from_gray(170),
            );
        }
        "sq" => {
            p.rect_filled(rect, r, red);
            p.rect_filled(
                egui::Rect::from_center_size(rect.center(), egui::vec2(5.2, 5.4)),
                1.0,
                black,
            );
        }
        "vi" => {
            p.rect_filled(rect, r, red);
            p.circle_filled(rect.center(), 2.6, yellow);
        }
        "id" => {
            p.rect_filled(band_h(0.0, 0.50), 0.0, red);
            p.rect_filled(band_h(0.50, 1.0), 0.0, white);
        }
        "ms" => {
            p.rect_filled(rect, r, white);
            for i in [0, 2, 4, 6] {
                let t = i as f32 / 7.0;
                let b = (i + 1) as f32 / 7.0;
                p.rect_filled(band_h(t, b), 0.0, red);
            }
            p.rect_filled(
                egui::Rect::from_min_max(
                    rect.left_top(),
                    egui::pos2(rect.left() + rect.width() * 0.50, rect.center().y),
                ),
                0.0,
                dark_blue,
            );
            p.circle_filled(
                egui::pos2(
                    rect.left() + rect.width() * 0.24,
                    rect.top() + rect.height() * 0.26,
                ),
                1.7,
                yellow,
            );
        }
        "fil" => {
            p.rect_filled(band_h(0.0, 0.50), 0.0, blue);
            p.rect_filled(band_h(0.50, 1.0), 0.0, red);
            p.add(egui::Shape::convex_polygon(
                vec![
                    rect.left_top(),
                    egui::pos2(rect.left() + rect.width() * 0.48, rect.center().y),
                    rect.left_bottom(),
                ],
                white,
                egui::Stroke::NONE,
            ));
            p.circle_filled(
                egui::pos2(rect.left() + rect.width() * 0.17, rect.center().y),
                1.6,
                yellow,
            );
        }
        "sw" => {
            p.rect_filled(band_h(0.0, 0.30), 0.0, black);
            p.rect_filled(band_h(0.30, 0.70), 0.0, red);
            p.rect_filled(band_h(0.70, 1.0), 0.0, green);
            p.rect_filled(band_h(0.30, 0.35), 0.0, white);
            p.rect_filled(band_h(0.65, 0.70), 0.0, white);
        }
        "uk" => {
            p.rect_filled(band_h(0.0, 0.50), 0.0, blue);
            p.rect_filled(band_h(0.50, 1.0), 0.0, yellow);
        }
        "bg" => {
            p.rect_filled(band_h(0.0, 0.34), 0.0, white);
            p.rect_filled(band_h(0.33, 0.67), 0.0, green);
            p.rect_filled(band_h(0.66, 1.0), 0.0, red);
        }
        "sr" => {
            p.rect_filled(band_h(0.0, 0.34), 0.0, red);
            p.rect_filled(band_h(0.33, 0.67), 0.0, blue);
            p.rect_filled(band_h(0.66, 1.0), 0.0, white);
            p.rect_filled(
                egui::Rect::from_center_size(
                    egui::pos2(rect.left() + rect.width() * 0.33, rect.center().y),
                    egui::vec2(3.6, 4.6),
                ),
                0.7,
                yellow,
            );
        }
        "ru" => {
            p.rect_filled(band_h(0.0, 0.34), 0.0, white);
            p.rect_filled(band_h(0.33, 0.67), 0.0, blue);
            p.rect_filled(band_h(0.66, 1.0), 0.0, red);
        }
        "be" => {
            p.rect_filled(band_h(0.0, 0.66), 0.0, red);
            p.rect_filled(band_h(0.66, 1.0), 0.0, green);
            p.rect_filled(band_v(0.0, 0.16), 0.0, white);
        }
        "mk" => {
            p.rect_filled(rect, r, red);
            let s_y = egui::Stroke::new(1.3_f32, yellow);
            p.line_segment([rect.left_top(), rect.right_bottom()], s_y);
            p.line_segment([rect.left_bottom(), rect.right_top()], s_y);
            p.rect_filled(band_h(0.42, 0.58), 0.0, yellow);
            p.rect_filled(band_v(0.44, 0.56), 0.0, yellow);
            p.circle_filled(rect.center(), 2.6, yellow);
        }
        "el" => {
            p.rect_filled(rect, r, white);
            for i in [0, 2, 4, 6, 8] {
                let t = i as f32 / 9.0;
                let b = (i + 1) as f32 / 9.0;
                p.rect_filled(band_h(t, b), 0.0, blue);
            }
            p.rect_filled(
                egui::Rect::from_min_max(
                    rect.left_top(),
                    egui::pos2(
                        rect.left() + rect.width() * 0.44,
                        rect.top() + rect.height() * 0.56,
                    ),
                ),
                0.0,
                blue,
            );
            p.rect_filled(band_h(0.22, 0.34), 0.0, white);
            p.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(rect.left() + rect.width() * 0.17, rect.top()),
                    egui::pos2(
                        rect.left() + rect.width() * 0.27,
                        rect.top() + rect.height() * 0.56,
                    ),
                ),
                0.0,
                white,
            );
        }
        "hy" => {
            p.rect_filled(band_h(0.0, 0.34), 0.0, red);
            p.rect_filled(band_h(0.33, 0.67), 0.0, blue);
            p.rect_filled(band_h(0.66, 1.0), 0.0, orange);
        }
        "ka" => {
            p.rect_filled(rect, r, white);
            p.rect_filled(band_h(0.39, 0.61), 0.0, red);
            p.rect_filled(band_v(0.42, 0.58), 0.0, red);
            for (fx, fy) in [(0.20, 0.20), (0.80, 0.20), (0.20, 0.80), (0.80, 0.80)] {
                p.circle_filled(
                    egui::pos2(
                        rect.left() + rect.width() * fx,
                        rect.top() + rect.height() * fy,
                    ),
                    1.1,
                    red,
                );
            }
        }

        "ar" => {
            p.rect_filled(band_h(0.0, 0.34), 0.0, green);
            p.rect_filled(band_h(0.33, 0.67), 0.0, white);
            p.rect_filled(band_h(0.66, 1.0), 0.0, black);
        }
        "he" => {
            p.rect_filled(rect, r, white);
            p.rect_filled(band_h(0.14, 0.30), 0.0, blue);
            p.rect_filled(band_h(0.70, 0.86), 0.0, blue);
            p.circle_stroke(rect.center(), 2.2, egui::Stroke::new(0.9_f32, blue));
        }
        "fa" => {
            p.rect_filled(band_h(0.0, 0.34), 0.0, green);
            p.rect_filled(band_h(0.33, 0.67), 0.0, white);
            p.rect_filled(band_h(0.66, 1.0), 0.0, red);
            p.circle_filled(rect.center(), 1.8, red);
        }
        "hi" => {
            p.rect_filled(band_h(0.0, 0.34), 0.0, orange);
            p.rect_filled(band_h(0.33, 0.67), 0.0, white);
            p.rect_filled(band_h(0.66, 1.0), 0.0, green);
            p.circle_stroke(rect.center(), 1.9, egui::Stroke::new(0.9_f32, dark_blue));
        }
        "bn" => {
            p.rect_filled(rect, r, green);
            p.circle_filled(
                egui::pos2(rect.left() + rect.width() * 0.45, rect.center().y),
                3.4,
                red,
            );
        }
        "th" => {
            p.rect_filled(band_h(0.0, 0.17), 0.0, red);
            p.rect_filled(band_h(0.17, 0.33), 0.0, white);
            p.rect_filled(band_h(0.33, 0.67), 0.0, dark_blue);
            p.rect_filled(band_h(0.67, 0.83), 0.0, white);
            p.rect_filled(band_h(0.83, 1.0), 0.0, red);
        }
        "zh-CN" => {
            p.rect_filled(rect, r, red);
            p.circle_filled(
                egui::pos2(
                    rect.left() + rect.width() * 0.22,
                    rect.top() + rect.height() * 0.28,
                ),
                2.0,
                yellow,
            );
        }
        "zh-TW" => {
            p.rect_filled(rect, r, red);
            p.rect_filled(
                egui::Rect::from_min_max(
                    rect.left_top(),
                    egui::pos2(rect.left() + rect.width() * 0.5, rect.center().y),
                ),
                0.0,
                dark_blue,
            );
            p.circle_filled(
                egui::pos2(
                    rect.left() + rect.width() * 0.25,
                    rect.top() + rect.height() * 0.25,
                ),
                1.9,
                white,
            );
        }
        "ja" => {
            p.rect_filled(rect, r, white);
            p.circle_filled(rect.center(), 3.2, red);
        }
        "ko" => {
            p.rect_filled(rect, r, white);
            p.circle_filled(rect.center(), 3.2, red);
            p.rect_filled(band_h(0.5, 0.72), 0.0, white);
            p.circle_filled(
                egui::pos2(rect.center().x, rect.top() + rect.height() * 0.61),
                1.6,
                blue,
            );
        }
        _ => {
            p.rect_filled(rect, r, white);
        }
    }
    p.rect_stroke(
        rect,
        r,
        egui::Stroke::new(0.6_f32, egui::Color32::from_gray(135)),
        egui::StrokeKind::Middle,
    );
    response
}
