use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontFamily, FontId, Frame, Margin, Pos2, Rect, Shadow,
    Stroke, StrokeKind, TextStyle, Vec2 as EguiVec2,
};

// ============================================================================
// INDUSTRIAL WORKSTATION DESIGN SYSTEM (MATTE GRAPHITE — NO LIQUID GLASS)
// ============================================================================

pub const BG_CANVAS: Color32 = Color32::from_rgb(11, 13, 17);
pub const BG_BAR: Color32 = Color32::from_rgb(17, 20, 26);
pub const BG_PANEL: Color32 = Color32::from_rgb(21, 25, 33);
pub const BG_CARD: Color32 = Color32::from_rgb(27, 32, 42);
pub const BG_INPUT: Color32 = Color32::from_rgb(14, 17, 23);
pub const BG_WIDGET: Color32 = Color32::from_rgb(34, 40, 53);
pub const BG_WIDGET_HOVER: Color32 = Color32::from_rgb(43, 51, 67);
pub const BG_WIDGET_ACTIVE: Color32 = Color32::from_rgb(52, 63, 82);
pub const BG_HUD: Color32 = Color32::from_rgba_premultiplied(18, 22, 30, 246);

pub const BORDER_HAIRLINE: Color32 = Color32::from_rgb(38, 45, 58);
pub const BORDER_STRONG: Color32 = Color32::from_rgb(54, 64, 82);

pub const ACCENT_BLUE: Color32 = Color32::from_rgb(59, 130, 246);
pub const ACCENT_CYAN: Color32 = Color32::from_rgb(56, 163, 217);
pub const ACCENT_SKY_DIM: Color32 = Color32::from_rgb(27, 45, 72);
pub const ACCENT_EMERALD: Color32 = Color32::from_rgb(52, 199, 138);
pub const ACCENT_EMERALD_BTN: Color32 = Color32::from_rgb(28, 126, 78);
pub const ACCENT_AMBER: Color32 = Color32::from_rgb(238, 176, 52);
pub const ACCENT_AMBER_BTN: Color32 = Color32::from_rgb(178, 112, 22);
pub const ACCENT_ROSE: Color32 = Color32::from_rgb(232, 92, 100);
pub const ACCENT_ROSE_BTN: Color32 = Color32::from_rgb(168, 44, 52);
pub const ACCENT_VIOLET: Color32 = Color32::from_rgb(138, 132, 236);

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(229, 233, 240);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(157, 167, 184);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(109, 119, 138);

pub fn configure_modern_theme(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();

    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new(14.0, FontFamily::Proportional),
    );
    style
        .text_styles
        .insert(TextStyle::Body, FontId::new(11.8, FontFamily::Proportional));
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(11.4, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(10.8, FontFamily::Monospace),
    );
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new(10.0, FontFamily::Proportional),
    );

    style.spacing.item_spacing = EguiVec2::new(6.0, 5.0);
    style.spacing.button_padding = EguiVec2::new(8.0, 4.0);
    style.spacing.window_margin = Margin::same(12);
    style.spacing.indent = 12.0;
    style.spacing.slider_width = 138.0;
    style.spacing.combo_height = 280.0;
    style.spacing.scroll = egui::style::ScrollStyle {
        floating: true,
        bar_width: 6.0,
        handle_min_length: 24.0,
        ..Default::default()
    };

    let mut v = egui::Visuals::dark();
    v.dark_mode = true;
    v.panel_fill = BG_PANEL;
    v.window_fill = BG_CARD;
    v.extreme_bg_color = BG_INPUT;
    v.faint_bg_color = Color32::from_rgb(23, 27, 36);
    v.code_bg_color = BG_INPUT;

    v.window_corner_radius = CornerRadius::same(6);
    v.menu_corner_radius = CornerRadius::same(5);
    v.window_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    v.window_shadow = Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_rgba_unmultiplied(0, 0, 0, 128),
    };
    v.popup_shadow = Shadow {
        offset: [0, 4],
        blur: 12,
        spread: 0,
        color: Color32::from_rgba_unmultiplied(0, 0, 0, 120),
    };

    v.selection.bg_fill = ACCENT_SKY_DIM;
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT_BLUE);
    v.hyperlink_color = ACCENT_BLUE;

    let r_sm = CornerRadius::same(4);
    v.widgets.noninteractive.bg_fill = BG_CARD;
    v.widgets.noninteractive.weak_bg_fill = BG_CARD;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_HAIRLINE);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_SECONDARY);
    v.widgets.noninteractive.corner_radius = r_sm;

    v.widgets.inactive.bg_fill = BG_WIDGET;
    v.widgets.inactive.weak_bg_fill = Color32::from_rgb(26, 31, 41);
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_HAIRLINE);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    v.widgets.inactive.corner_radius = r_sm;

    v.widgets.hovered.bg_fill = BG_WIDGET_HOVER;
    v.widgets.hovered.weak_bg_fill = BG_WIDGET_HOVER;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    v.widgets.hovered.fg_stroke = Stroke::new(1.1_f32, Color32::WHITE);
    v.widgets.hovered.corner_radius = r_sm;
    v.widgets.hovered.expansion = 0.0;

    v.widgets.active.bg_fill = BG_WIDGET_ACTIVE;
    v.widgets.active.weak_bg_fill = BG_WIDGET_ACTIVE;
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT_BLUE);
    v.widgets.active.fg_stroke = Stroke::new(1.2_f32, Color32::WHITE);
    v.widgets.active.corner_radius = r_sm;
    v.widgets.active.expansion = 0.0;

    v.widgets.open.bg_fill = BG_WIDGET_HOVER;
    v.widgets.open.weak_bg_fill = BG_WIDGET_HOVER;
    v.widgets.open.bg_stroke = Stroke::new(1.0_f32, ACCENT_BLUE);
    v.widgets.open.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.widgets.open.corner_radius = r_sm;

    v.slider_trailing_fill = true;

    style.visuals = v;
    ctx.set_style(style);
}

pub fn card_frame() -> Frame {
    Frame::new()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::symmetric(10, 8))
}

pub fn hud_frame(border_col: Color32) -> Frame {
    Frame::new()
        .fill(BG_HUD)
        .stroke(Stroke::new(1.0_f32, border_col))
        .corner_radius(CornerRadius::same(5))
        .shadow(Shadow {
            offset: [0, 3],
            blur: 10,
            spread: 0,
            color: Color32::from_rgba_unmultiplied(0, 0, 0, 110),
        })
        .inner_margin(Margin::symmetric(10, 6))
}

pub fn studio_card(
    ui: &mut egui::Ui,
    title: &str,
    accent: Color32,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    card_frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        section_header(ui, title, accent);
        let sep_y = ui.cursor().top() + 2.0;
        let x0 = ui.min_rect().left();
        let x1 = x0 + ui.available_width();
        ui.painter().line_segment(
            [Pos2::new(x0, sep_y), Pos2::new(x1, sep_y)],
            Stroke::new(1.0_f32, BORDER_HAIRLINE),
        );
        ui.add_space(6.0);
        add_contents(ui);
    });
    ui.add_space(5.0);
}

pub fn section_header(ui: &mut egui::Ui, title: &str, accent: Color32) {
    ui.horizontal(|ui| {
        let (bar_r, _) = ui.allocate_exact_size(EguiVec2::new(2.5, 11.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(bar_r, CornerRadius::same(1), accent);
        ui.label(
            egui::RichText::new(title)
                .strong()
                .size(10.5)
                .color(TEXT_PRIMARY),
        );
    });
}

pub fn segmented_bar(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    Frame::new()
        .fill(BG_INPUT)
        .stroke(Stroke::new(1.0_f32, BORDER_HAIRLINE))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::same(2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                add_contents(ui);
            });
        });
}

pub fn segment_button(
    ui: &mut egui::Ui,
    label: &str,
    active: bool,
    accent: Color32,
) -> egui::Response {
    let btn = egui::Button::new(
        egui::RichText::new(label)
            .strong()
            .size(11.0)
            .color(if active {
                Color32::WHITE
            } else {
                TEXT_SECONDARY
            }),
    )
    .fill(if active {
        Color32::from_rgb(31, 41, 58)
    } else {
        Color32::TRANSPARENT
    })
    .stroke(if active {
        Stroke::new(1.0_f32, accent)
    } else {
        Stroke::NONE
    })
    .corner_radius(CornerRadius::same(3));
    ui.add(btn)
}

pub fn primary_button(label: impl Into<String>, fill: Color32, fg: Color32) -> egui::Button<'static> {
    egui::Button::new(
        egui::RichText::new(label.into())
            .strong()
            .size(11.2)
            .color(fg),
    )
    .fill(fill)
    .stroke(Stroke::new(1.0_f32, fill.gamma_multiply(1.18)))
    .corner_radius(CornerRadius::same(4))
}

pub fn status_badge(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) {
    Frame::new()
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, fg.gamma_multiply(0.38)))
        .corner_radius(CornerRadius::same(3))
        .inner_margin(Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(text)
                    .strong()
                    .monospace()
                    .size(9.8)
                    .color(fg),
            );
        });
}

pub fn keycap_badge(ui: &mut egui::Ui, key_text: &str) {
    Frame::new()
        .fill(BG_WIDGET)
        .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
        .corner_radius(CornerRadius::same(3))
        .inner_margin(Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            ui.label(
                egui::RichText::new(key_text)
                    .monospace()
                    .strong()
                    .size(10.2)
                    .color(TEXT_PRIMARY),
            );
        });
}

/// Solid matte dark engineering HUD plate with crisp hairline border and optional left accent bar.
pub fn draw_hud_plate(
    painter: &egui::Painter,
    rect: Rect,
    border_col: Color32,
    left_accent: Option<Color32>,
) {
    let shadow_r = rect.translate(EguiVec2::new(0.0, 2.0)).expand(1.0);
    painter.rect_filled(
        shadow_r,
        CornerRadius::same(5),
        Color32::from_rgba_unmultiplied(0, 0, 0, 96),
    );
    painter.rect_filled(rect, CornerRadius::same(4), BG_HUD);
    if let Some(acc) = left_accent {
        let strip = Rect::from_min_max(
            Pos2::new(rect.min.x, rect.min.y + 1.0),
            Pos2::new(rect.min.x + 2.5, rect.max.y - 1.0),
        );
        painter.rect_filled(strip, CornerRadius::same(1), acc);
    }
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0_f32, border_col),
        StrokeKind::Outside,
    );
}

/// Shared non-intrusive status notification toast bar for viewport actions.
pub fn draw_toast(
    painter: &egui::Painter,
    rect: Rect,
    y_bottom_offset: f32,
    msg: &str,
    alpha: f32,
) {
    let w = (msg.len() as f32 * 6.8 + 34.0).clamp(240.0, (rect.width() - 32.0).max(240.0));
    let toast_r = Rect::from_center_size(
        Pos2::new(rect.center().x, rect.max.y - y_bottom_offset),
        EguiVec2::new(w, 26.0),
    );
    let bg = Color32::from_rgba_unmultiplied(20, 25, 34, (244.0 * alpha) as u8);
    let border = Color32::from_rgba_unmultiplied(
        BORDER_STRONG.r(),
        BORDER_STRONG.g(),
        BORDER_STRONG.b(),
        (240.0 * alpha) as u8,
    );
    let acc = Color32::from_rgba_unmultiplied(
        ACCENT_EMERALD.r(),
        ACCENT_EMERALD.g(),
        ACCENT_EMERALD.b(),
        (235.0 * alpha) as u8,
    );
    painter.rect_filled(toast_r, CornerRadius::same(4), bg);
    painter.rect_filled(
        Rect::from_min_max(
            Pos2::new(toast_r.min.x, toast_r.min.y + 1.0),
            Pos2::new(toast_r.min.x + 3.0, toast_r.max.y - 1.0),
        ),
        CornerRadius::same(1),
        acc,
    );
    painter.rect_stroke(
        toast_r,
        CornerRadius::same(4),
        Stroke::new(1.0_f32, border),
        StrokeKind::Outside,
    );
    painter.text(
        Pos2::new(toast_r.min.x + 12.0, toast_r.center().y),
        Align2::LEFT_CENTER,
        msg,
        FontId::monospace(10.8),
        Color32::from_rgba_unmultiplied(226, 234, 244, (255.0 * alpha) as u8),
    );
}
