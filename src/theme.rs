use eframe::egui::{
    self, Color32, FontFamily, FontId, Margin, Response, RichText, Rounding, Stroke, Ui, Vec2,
};

#[derive(Clone, Copy)]
pub struct Pal {
    pub bg: Color32,
    pub card: Color32,
    pub faint: Color32,
    pub border: Color32,
    pub input: Color32,
    pub muted_fg: Color32,
    pub fg: Color32,
    pub primary: Color32,
    pub primary_fg: Color32,
    pub accent: Color32,
    pub destructive: Color32,
    pub ring: Color32,
}

impl Pal {
    pub fn dark() -> Self {
        let c = Color32::from_rgb;
        Self {
            bg: c(9, 9, 11),
            card: c(15, 15, 18),
            faint: c(24, 24, 27),
            border: c(39, 39, 42),
            input: c(63, 63, 70),
            muted_fg: c(161, 161, 170),
            fg: c(250, 250, 250),
            primary: c(250, 250, 250),
            primary_fg: c(24, 24, 27),
            accent: c(39, 39, 42),
            destructive: c(239, 68, 68),
            ring: c(113, 113, 122),
        }
    }
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

pub fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let load =
        |file: &str| std::fs::read(std::path::Path::new(&dir).join("Fonts").join(file)).ok();

    let mut prop = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    if let Some(bytes) = load("segoeui.ttf") {
        fonts
            .font_data
            .insert("segoe".into(), egui::FontData::from_owned(bytes));
        prop.insert(0, "segoe".into());
        fonts
            .families
            .insert(FontFamily::Proportional, prop.clone());
    }
    let mut bold_family = prop;
    if let Some(bytes) = load("seguisb.ttf").or_else(|| load("segoeuib.ttf")) {
        fonts.font_data.insert(
            "segoe-bold".into(),
            egui::FontData::from_owned(bytes),
        );
        bold_family.insert(0, "segoe-bold".into());
    }
    fonts
        .families
        .insert(FontFamily::Name("bold".into()), bold_family);
    ctx.set_fonts(fonts);
}

pub fn apply_theme(ctx: &egui::Context, p: &Pal) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = p.bg;
    v.window_fill = p.card;
    v.window_stroke = Stroke::new(1.0_f32, p.border);
    v.window_rounding = Rounding::same(10.0);
    v.extreme_bg_color = p.card;
    v.faint_bg_color = p.faint;
    v.selection.bg_fill = Color32::from_rgb(63, 63, 70);
    v.selection.stroke = Stroke::new(1.5_f32, p.ring);

    let r = Rounding::same(6.0);
    v.widgets.noninteractive.rounding = r;
    v.widgets.inactive.rounding = r;
    v.widgets.hovered.rounding = r;
    v.widgets.active.rounding = r;
    v.widgets.open.rounding = r;

    v.widgets.noninteractive.bg_fill = p.card;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.fg);

    v.widgets.inactive.bg_fill = p.card;
    v.widgets.inactive.weak_bg_fill = p.card;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.input);
    v.widgets.inactive.fg_stroke = Stroke::new(1.5_f32, p.fg);

    v.widgets.hovered.bg_fill = p.accent;
    v.widgets.hovered.weak_bg_fill = p.accent;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.ring);
    v.widgets.hovered.fg_stroke = Stroke::new(1.5_f32, p.fg);

    v.widgets.active.bg_fill = p.accent;
    v.widgets.active.weak_bg_fill = p.accent;
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, p.ring);
    v.widgets.active.fg_stroke = Stroke::new(1.5_f32, p.fg);

    let mut style = (*ctx.style()).clone();
    style.visuals = v;
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    style.spacing.menu_margin = Margin::same(6.0);
    style.spacing.window_margin = Margin::same(10.0);
    style.text_styles = [
        (egui::TextStyle::Heading, bold(20.0)),
        (
            egui::TextStyle::Body,
            FontId::new(14.0, FontFamily::Proportional),
        ),
        (
            egui::TextStyle::Button,
            FontId::new(14.0, FontFamily::Proportional),
        ),
        (
            egui::TextStyle::Small,
            FontId::new(12.0, FontFamily::Proportional),
        ),
        (
            egui::TextStyle::Monospace,
            FontId::new(13.0, FontFamily::Monospace),
        ),
    ]
    .into_iter()
    .collect();
    ctx.set_style(style);
}

pub fn card<R>(ui: &mut Ui, p: &Pal, margin: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::none()
        .fill(p.card)
        .stroke(Stroke::new(1.0_f32, p.border))
        .rounding(Rounding::same(10.0))
        .inner_margin(Margin::same(margin))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            add(ui)
        })
        .inner
}

pub fn muted(p: &Pal, text: impl Into<String>) -> RichText {
    RichText::new(text.into()).size(13.0).color(p.muted_fg)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Variant {
    Primary,
    Outline,
    Ghost,
    Destructive,
}

pub fn button(
    ui: &mut Ui,
    p: &Pal,
    label: &str,
    variant: Variant,
    enabled: bool,
) -> Response {
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_string(), bold(13.5), Color32::PLACEHOLDER);
    let width = galley.size().x + 32.0;
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(width, 34.0),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let hovered = enabled && response.hovered();
    let (fill, stroke, text) = match variant {
        Variant::Primary => (
            if hovered {
                p.primary.gamma_multiply(0.88)
            } else {
                p.primary
            },
            Stroke::NONE,
            p.primary_fg,
        ),
        Variant::Outline => (
            if hovered { p.accent } else { p.card },
            Stroke::new(1.0_f32, p.input),
            p.fg,
        ),
        Variant::Ghost => (
            if hovered {
                p.accent
            } else {
                Color32::TRANSPARENT
            },
            Stroke::NONE,
            p.fg,
        ),
        Variant::Destructive => (
            if hovered {
                p.destructive.gamma_multiply(0.88)
            } else {
                p.destructive
            },
            Stroke::NONE,
            Color32::from_rgb(250, 250, 250),
        ),
    };
    let alpha = if enabled { 1.0 } else { 0.45 };
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect(
            rect,
            Rounding::same(6.0),
            fill.gamma_multiply(alpha),
            Stroke::new(stroke.width, stroke.color.gamma_multiply(alpha)),
        );
        let pos = rect.center() - galley.size() / 2.0;
        painter.galley(pos, galley, text.gamma_multiply(alpha));
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}
