//! Sibling E-Ink monochrome theme, fonts, bundled Lucide icon textures, and frame/button helpers.

use eframe::egui;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActiveTab {
    Flash,
    Backup,
    Debug,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ThemeMode {
    PaperLight,
    ObsidianDark,
}

pub(crate) struct AppIcons {
    pub(crate) zap: egui::TextureHandle,
    pub(crate) archive: egui::TextureHandle,
    pub(crate) wrench: egui::TextureHandle,
    pub(crate) settings: egui::TextureHandle,
    pub(crate) about: egui::TextureHandle,
    pub(crate) refresh: egui::TextureHandle,
    pub(crate) folder: egui::TextureHandle,
    pub(crate) shield: egui::TextureHandle,
    pub(crate) alert: egui::TextureHandle,
    pub(crate) search: egui::TextureHandle,
    pub(crate) x: egui::TextureHandle,
    pub(crate) sun: egui::TextureHandle,
    pub(crate) moon: egui::TextureHandle,
}

fn load_icon_texture(ctx: &egui::Context, name: &str, png_bytes: &[u8]) -> egui::TextureHandle {
    let decoded = image::load_from_memory(png_bytes)
        .expect("bundled Lucide PNG icon must decode")
        .to_rgba8();
    let size = [decoded.width() as usize, decoded.height() as usize];
    let color_image = egui::ColorImage::from_rgba_unmultiplied(size, decoded.as_raw());
    ctx.load_texture(
        format!("lucide_{name}"),
        color_image,
        egui::TextureOptions::LINEAR,
    )
}

impl AppIcons {
    pub(crate) fn load(ctx: &egui::Context) -> Self {
        Self {
            zap: load_icon_texture(ctx, "zap", include_bytes!("../../../assets/icons/zap.png")),
            archive: load_icon_texture(
                ctx,
                "archive",
                include_bytes!("../../../assets/icons/archive.png"),
            ),
            wrench: load_icon_texture(
                ctx,
                "wrench",
                include_bytes!("../../../assets/icons/wrench.png"),
            ),
            settings: load_icon_texture(
                ctx,
                "settings",
                include_bytes!("../../../assets/icons/settings.png"),
            ),
            about: load_icon_texture(
                ctx,
                "about",
                include_bytes!("../../../assets/icons/about.png"),
            ),
            refresh: load_icon_texture(
                ctx,
                "refresh",
                include_bytes!("../../../assets/icons/refresh.png"),
            ),
            folder: load_icon_texture(
                ctx,
                "folder",
                include_bytes!("../../../assets/icons/folder.png"),
            ),
            shield: load_icon_texture(
                ctx,
                "shield",
                include_bytes!("../../../assets/icons/shield.png"),
            ),
            alert: load_icon_texture(
                ctx,
                "alert",
                include_bytes!("../../../assets/icons/alert.png"),
            ),
            search: load_icon_texture(
                ctx,
                "search",
                include_bytes!("../../../assets/icons/search.png"),
            ),
            x: load_icon_texture(ctx, "x", include_bytes!("../../../assets/icons/x.png")),
            sun: load_icon_texture(ctx, "sun", include_bytes!("../../../assets/icons/sun.png")),
            moon: load_icon_texture(
                ctx,
                "moon",
                include_bytes!("../../../assets/icons/moon.png"),
            ),
        }
    }
}

const APP_ICON_BYTES: &[u8] = include_bytes!("../../../assets/icon.png");

pub(crate) fn load_app_icon_texture(ctx: &egui::Context) -> egui::TextureHandle {
    let decoded = image::load_from_memory(APP_ICON_BYTES)
        .expect("bundled app icon PNG must decode")
        .to_rgba8();
    let size = [decoded.width() as usize, decoded.height() as usize];
    let img = egui::ColorImage::from_rgba_unmultiplied(size, decoded.as_raw());
    ctx.load_texture("nuflash_app_icon", img, egui::TextureOptions::LINEAR)
}

pub(crate) fn load_app_icon_data() -> Arc<egui::IconData> {
    let decoded = image::load_from_memory(APP_ICON_BYTES)
        .expect("bundled app icon PNG must decode")
        .to_rgba8();
    let (width, height) = decoded.dimensions();
    Arc::new(egui::IconData {
        rgba: decoded.into_raw(),
        width,
        height,
    })
}

/// Bundled sibling fonts: Bitter Pro Regular + Bold, DejaVu Sans fallback.
pub(crate) fn install_bundled_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "eink_bitter_regular".into(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../../../assets/BitterPro-Regular.ttf"
        ))),
    );
    fonts.font_data.insert(
        "eink_bitter_bold".into(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../../../assets/BitterPro-Bold.ttf"
        ))),
    );
    fonts.font_data.insert(
        "unicode".into(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../../../assets/DejaVuSans.ttf"
        ))),
    );
    let prop = fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default();
    prop.clear();
    prop.push("eink_bitter_regular".into());
    prop.push("unicode".into());
    let bold = fonts
        .families
        .entry(egui::FontFamily::Name("BitterBold".into()))
        .or_default();
    bold.clear();
    bold.push("eink_bitter_bold".into());
    bold.push("unicode".into());
    let mono = fonts
        .families
        .entry(egui::FontFamily::Monospace)
        .or_default();
    mono.insert(0, "unicode".into());
    ctx.set_fonts(fonts);
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        ctx.style_mut_of(theme, |style| {
            style.text_styles.insert(
                egui::TextStyle::Heading,
                egui::FontId::new(18.0, egui::FontFamily::Name("BitterBold".into())),
            );
            style.text_styles.insert(
                egui::TextStyle::Body,
                egui::FontId::new(13.0, egui::FontFamily::Proportional),
            );
            style.text_styles.insert(
                egui::TextStyle::Button,
                egui::FontId::new(13.0, egui::FontFamily::Proportional),
            );
            style.text_styles.insert(
                egui::TextStyle::Small,
                egui::FontId::new(9.0, egui::FontFamily::Proportional),
            );
            style.text_styles.insert(
                egui::TextStyle::Monospace,
                egui::FontId::new(13.0, egui::FontFamily::Monospace),
            );
            style.spacing.interact_size.y = style.spacing.interact_size.y.max(24.0);
            style.spacing.scroll.floating = false;
            style.spacing.scroll.bar_width = 10.0;
        });
    }
}

pub(crate) fn bold_text(text: &str, size: f32) -> egui::RichText {
    egui::RichText::new(text)
        .family(egui::FontFamily::Name("BitterBold".into()))
        .size(size)
}

pub(crate) fn heading(ui: &mut egui::Ui, text: &str) {
    ui.label(bold_text(text, 18.0));
}

pub(crate) fn icon_widget(
    tex: Option<&egui::TextureHandle>,
    size: f32,
    tint: egui::Color32,
) -> Option<egui::Image<'static>> {
    tex.map(|handle| {
        let sized = egui::load::SizedTexture::new(handle.id(), egui::vec2(size, size));
        egui::Image::from_texture(sized)
            .fit_to_exact_size(egui::vec2(size, size))
            .tint(tint)
    })
}

pub(crate) fn draw_icon(ui: &mut egui::Ui, tex: Option<&egui::TextureHandle>, size: f32) {
    if let Some(img) = icon_widget(tex, size, ui.visuals().text_color()) {
        ui.add(img.alt_text(""));
    }
}

/// Top-bar tab button: icon + label, inverted when active.
pub(crate) fn nav_item(
    ui: &mut egui::Ui,
    current: &mut ActiveTab,
    tab: ActiveTab,
    icon: Option<&egui::TextureHandle>,
    label: &str,
) {
    let active = *current == tab;
    let dark = ui.visuals().dark_mode;
    let (fill, fg) = if active {
        if dark {
            (egui::Color32::WHITE, egui::Color32::BLACK)
        } else {
            (egui::Color32::BLACK, egui::Color32::WHITE)
        }
    } else if dark {
        (egui::Color32::BLACK, egui::Color32::WHITE)
    } else {
        (egui::Color32::WHITE, egui::Color32::BLACK)
    };
    let text = egui::RichText::new(label).color(fg).size(13.0);
    let img = icon_widget(icon, 15.0, fg);
    let btn = egui::Button::opt_image_and_text(img, Some(text.into()))
        .fill(fill)
        .stroke(egui::Stroke::new(
            1.0_f32,
            if active {
                fill
            } else if dark {
                egui::Color32::WHITE
            } else {
                egui::Color32::BLACK
            },
        ))
        .corner_radius(egui::CornerRadius::ZERO)
        .min_size(egui::vec2(0.0, 26.0));
    if ui.add(btn).clicked() {
        *current = tab;
    }
}

/// Sibling secondary button: paper fill, ink border/text, square.
pub(crate) fn secondary_icon_button(
    tex: Option<&egui::TextureHandle>,
    label: &str,
    ui: &egui::Ui,
    enabled: bool,
) -> egui::Button<'static> {
    let is_dark = ui.visuals().dark_mode;
    let bg = if is_dark {
        egui::Color32::from_rgb(0, 0, 0)
    } else {
        egui::Color32::from_rgb(255, 255, 255)
    };
    let fg = if !enabled {
        if is_dark {
            egui::Color32::from_gray(166)
        } else {
            egui::Color32::from_gray(89)
        }
    } else if is_dark {
        egui::Color32::from_rgb(255, 255, 255)
    } else {
        egui::Color32::from_rgb(0, 0, 0)
    };
    let border = if !enabled {
        if is_dark {
            egui::Color32::from_gray(60)
        } else {
            egui::Color32::from_gray(200)
        }
    } else if is_dark {
        egui::Color32::from_rgb(255, 255, 255)
    } else {
        egui::Color32::from_rgb(0, 0, 0)
    };
    let text = egui::RichText::new(label).color(fg).size(12.0);
    let img = icon_widget(tex, 14.0, fg);
    egui::Button::opt_image_and_text(img, Some(text.into()))
        .fill(bg)
        .stroke(egui::Stroke::new(1.0_f32, border))
        .corner_radius(egui::CornerRadius::ZERO)
        .min_size(egui::vec2(0.0, 26.0))
}

/// Sibling primary button: inverted ink fill, Bitter Bold label.
pub(crate) fn primary_icon_button(
    tex: Option<&egui::TextureHandle>,
    label: &str,
    ui: &egui::Ui,
    enabled: bool,
) -> egui::Button<'static> {
    let is_dark = ui.visuals().dark_mode;
    let (fill, fg) = if !enabled {
        (
            if is_dark {
                egui::Color32::from_gray(30)
            } else {
                egui::Color32::from_gray(230)
            },
            if is_dark {
                egui::Color32::from_gray(200)
            } else {
                egui::Color32::from_gray(89)
            },
        )
    } else if is_dark {
        (egui::Color32::WHITE, egui::Color32::BLACK)
    } else {
        (egui::Color32::BLACK, egui::Color32::WHITE)
    };
    let border = if is_dark {
        egui::Color32::WHITE
    } else {
        egui::Color32::BLACK
    };
    let text = egui::RichText::new(label)
        .color(fg)
        .family(egui::FontFamily::Name("BitterBold".into()))
        .size(12.0);
    let img = icon_widget(tex, 14.0, fg);
    egui::Button::opt_image_and_text(img, Some(text.into()))
        .fill(fill)
        .stroke(egui::Stroke::new(1.0_f32, border))
        .corner_radius(egui::CornerRadius::ZERO)
        .min_size(egui::vec2(0.0, 26.0))
}

pub(crate) fn square_icon_button(
    tex: Option<&egui::TextureHandle>,
    ui: &egui::Ui,
    fallback: &str,
) -> egui::Button<'static> {
    let is_dark = ui.visuals().dark_mode;
    let bg = if is_dark {
        egui::Color32::BLACK
    } else {
        egui::Color32::WHITE
    };
    let fg = if is_dark {
        egui::Color32::WHITE
    } else {
        egui::Color32::BLACK
    };
    let img = icon_widget(tex, 14.0, fg);
    let label = if img.is_some() {
        None
    } else {
        Some(egui::WidgetText::from(
            egui::RichText::new(fallback).color(fg).size(12.0),
        ))
    };
    egui::Button::opt_image_and_text(img, label)
        .fill(bg)
        .stroke(egui::Stroke::new(1.0_f32, fg))
        .corner_radius(egui::CornerRadius::ZERO)
        .min_size(egui::vec2(26.0, 26.0))
}

pub(crate) fn eink_card_frame(ui: &egui::Ui) -> egui::Frame {
    eink_card_frame_padded(ui, 12)
}

pub(crate) fn eink_card_frame_padded(ui: &egui::Ui, pad: i8) -> egui::Frame {
    let ink = ui.visuals().widgets.noninteractive.fg_stroke.color;
    let bg = ui.visuals().panel_fill;
    egui::Frame::NONE
        .fill(bg)
        .stroke(egui::Stroke::new(1.0_f32, ink))
        .inner_margin(egui::Margin::same(pad))
}

pub(crate) fn eink_subtle_box_frame(ui: &egui::Ui) -> egui::Frame {
    let dark = ui.visuals().dark_mode;
    let border = if dark {
        egui::Color32::from_gray(140)
    } else {
        egui::Color32::from_gray(110)
    };
    let bg = if dark {
        egui::Color32::from_gray(16)
    } else {
        egui::Color32::from_gray(250)
    };
    egui::Frame::NONE
        .fill(bg)
        .stroke(egui::Stroke::new(1.0_f32, border))
        .inner_margin(egui::Margin::same(12))
}

pub(crate) fn flash_console_frame(theme: ThemeMode) -> egui::Frame {
    let (bg, border) = match theme {
        ThemeMode::PaperLight => (egui::Color32::BLACK, egui::Color32::BLACK),
        ThemeMode::ObsidianDark => (egui::Color32::from_gray(12), egui::Color32::WHITE),
    };
    egui::Frame::NONE
        .fill(bg)
        .stroke(egui::Stroke::new(1.0_f32, border))
        .inner_margin(egui::Margin::same(16))
}

pub(crate) fn flash_console_well_frame(theme: ThemeMode) -> egui::Frame {
    let bg = match theme {
        ThemeMode::PaperLight => egui::Color32::from_gray(16),
        ThemeMode::ObsidianDark => egui::Color32::BLACK,
    };
    egui::Frame::NONE
        .fill(bg)
        .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_gray(72)))
        .inner_margin(egui::Margin::same(12))
}

pub(crate) fn ok_color(theme: ThemeMode) -> egui::Color32 {
    match theme {
        ThemeMode::PaperLight => egui::Color32::from_rgb(22, 101, 52),
        ThemeMode::ObsidianDark => egui::Color32::from_rgb(134, 239, 172),
    }
}

pub(crate) fn eink_status_ok_frame(theme: ThemeMode) -> egui::Frame {
    let (bg, border) = match theme {
        ThemeMode::PaperLight => (
            egui::Color32::from_rgb(240, 253, 244),
            egui::Color32::from_rgb(22, 101, 52),
        ),
        ThemeMode::ObsidianDark => (
            egui::Color32::from_rgb(10, 32, 18),
            egui::Color32::from_rgb(74, 222, 128),
        ),
    };
    egui::Frame::NONE
        .fill(bg)
        .stroke(egui::Stroke::new(1.0_f32, border))
        .corner_radius(egui::CornerRadius::ZERO)
        .inner_margin(egui::Margin::symmetric(14, 10))
}

pub(crate) fn warning_color(theme: ThemeMode) -> egui::Color32 {
    match theme {
        ThemeMode::PaperLight => egui::Color32::from_rgb(146, 64, 14),
        ThemeMode::ObsidianDark => egui::Color32::from_rgb(252, 211, 77),
    }
}

pub(crate) fn error_color(theme: ThemeMode) -> egui::Color32 {
    match theme {
        ThemeMode::PaperLight => egui::Color32::from_rgb(185, 28, 28),
        ThemeMode::ObsidianDark => egui::Color32::from_rgb(252, 165, 165),
    }
}

/// Exact sibling monochrome E-Ink dual-theme visuals: zero rounding, zero shadows, 1px hairlines.
pub(crate) fn nuflash_visuals(theme: ThemeMode) -> egui::Visuals {
    let dark = theme == ThemeMode::ObsidianDark;
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    let (bg, ink, hover_bg, track_bg) = if dark {
        (
            egui::Color32::from_rgb(0, 0, 0),
            egui::Color32::from_rgb(255, 255, 255),
            egui::Color32::from_gray(38),
            egui::Color32::from_gray(72),
        )
    } else {
        (
            egui::Color32::from_rgb(255, 255, 255),
            egui::Color32::from_rgb(0, 0, 0),
            egui::Color32::from_gray(232),
            egui::Color32::from_gray(216),
        )
    };
    visuals.dark_mode = dark;
    visuals.override_text_color = None;
    visuals.button_frame = true;
    visuals.panel_fill = bg;
    visuals.window_fill = bg;
    visuals.window_stroke = egui::Stroke::new(1.5_f32, ink);
    visuals.window_corner_radius = egui::CornerRadius::ZERO;
    visuals.window_shadow = egui::Shadow::NONE;
    visuals.popup_shadow = egui::Shadow::NONE;
    visuals.widgets.noninteractive.bg_fill = bg;
    visuals.widgets.noninteractive.weak_bg_fill = bg;
    visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, ink);
    visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0_f32, ink);
    visuals.widgets.noninteractive.corner_radius = egui::CornerRadius::ZERO;
    visuals.widgets.noninteractive.expansion = 0.0;
    visuals.widgets.inactive.bg_fill = track_bg;
    visuals.widgets.inactive.weak_bg_fill = bg;
    visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, ink);
    visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0_f32, ink);
    visuals.widgets.inactive.corner_radius = egui::CornerRadius::ZERO;
    visuals.widgets.inactive.expansion = 0.0;
    visuals.widgets.hovered.bg_fill = hover_bg;
    visuals.widgets.hovered.weak_bg_fill = hover_bg;
    visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.5_f32, ink);
    visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.5_f32, ink);
    visuals.widgets.hovered.corner_radius = egui::CornerRadius::ZERO;
    visuals.widgets.hovered.expansion = 0.0;
    visuals.widgets.active.bg_fill = hover_bg;
    visuals.widgets.active.weak_bg_fill = hover_bg;
    visuals.widgets.active.bg_stroke = egui::Stroke::new(2.5_f32, ink);
    visuals.widgets.active.fg_stroke = egui::Stroke::new(2.0_f32, ink);
    visuals.widgets.active.corner_radius = egui::CornerRadius::ZERO;
    visuals.widgets.active.expansion = 0.0;
    visuals.widgets.open.bg_fill = bg;
    visuals.widgets.open.weak_bg_fill = bg;
    visuals.widgets.open.bg_stroke = egui::Stroke::new(1.5_f32, ink);
    visuals.widgets.open.fg_stroke = egui::Stroke::new(1.0_f32, ink);
    visuals.widgets.open.corner_radius = egui::CornerRadius::ZERO;
    visuals.widgets.open.expansion = 0.0;
    visuals.selection.bg_fill = ink;
    visuals.selection.stroke = egui::Stroke::new(1.0_f32, bg);
    visuals.extreme_bg_color = bg;
    visuals.faint_bg_color = bg;
    visuals.hyperlink_color = if dark {
        egui::Color32::from_rgb(96, 175, 255)
    } else {
        egui::Color32::from_rgb(0, 122, 204)
    };
    visuals
}
