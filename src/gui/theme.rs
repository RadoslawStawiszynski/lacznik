//! Visual identity: "ink and amber". A deep blue-black dark theme and a warm paper
//! light theme, sharing one amber accent.

use crate::config::Theme;
use crate::gui::highlight::Tok;
use eframe::egui::{self, Color32, CornerRadius, Stroke, Visuals};

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub panel: Color32,
    pub card: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub ok: Color32,
    pub danger: Color32,
    pub kw: Color32,
    pub func: Color32,
    pub string: Color32,
    pub number: Color32,
    pub comment: Color32,
    pub ident: Color32,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

pub fn palette(theme: Theme) -> Palette {
    match theme {
        Theme::Dark => Palette {
            bg: rgb(0x0d, 0x11, 0x17),
            panel: rgb(0x13, 0x19, 0x22),
            card: rgb(0x1a, 0x22, 0x2d),
            border: rgb(0x2a, 0x35, 0x44),
            text: rgb(0xd9, 0xe0, 0xe8),
            muted: rgb(0x8a, 0x97, 0xa8),
            accent: rgb(0xf5, 0xa5, 0x24),
            ok: rgb(0x3f, 0xc1, 0xa5),
            danger: rgb(0xf0, 0x6a, 0x6a),
            kw: rgb(0xf5, 0xa5, 0x24),
            func: rgb(0x6c, 0xb6, 0xff),
            string: rgb(0x7f, 0xd6, 0x8f),
            number: rgb(0xd1, 0x9a, 0xf0),
            comment: rgb(0x6b, 0x78, 0x89),
            ident: rgb(0x5e, 0xd4, 0xd0),
        },
        Theme::Light => Palette {
            bg: rgb(0xf7, 0xf4, 0xee),
            panel: rgb(0xee, 0xe9, 0xe0),
            card: rgb(0xff, 0xff, 0xfc),
            border: rgb(0xd5, 0xcc, 0xbd),
            text: rgb(0x22, 0x26, 0x2c),
            muted: rgb(0x6b, 0x70, 0x78),
            accent: rgb(0xc2, 0x61, 0x00),
            ok: rgb(0x0f, 0x8a, 0x6e),
            danger: rgb(0xc4, 0x2b, 0x2b),
            kw: rgb(0xb0, 0x4e, 0x00),
            func: rgb(0x1a, 0x5f, 0xb4),
            string: rgb(0x1f, 0x7a, 0x34),
            number: rgb(0x7b, 0x3f, 0xb8),
            comment: rgb(0x8a, 0x8f, 0x98),
            ident: rgb(0x0b, 0x75, 0x73),
        },
    }
}

pub fn tok_color(p: &Palette, t: Tok) -> Color32 {
    match t {
        Tok::Keyword => p.kw,
        Tok::Function => p.func,
        Tok::String => p.string,
        Tok::QuotedIdent => p.ident,
        Tok::Number => p.number,
        Tok::Comment => p.comment,
        Tok::Punct => p.muted,
        Tok::Plain => p.text,
    }
}

pub fn apply(ctx: &egui::Context, theme: Theme) {
    let p = palette(theme);
    let mut v = if theme == Theme::Dark { Visuals::dark() } else { Visuals::light() };
    v.panel_fill = p.panel;
    v.window_fill = p.card;
    v.extreme_bg_color = p.bg;
    v.faint_bg_color = p.card;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.override_text_color = Some(p.text);
    v.hyperlink_color = p.accent;
    v.selection.bg_fill = p.accent.gamma_multiply(0.35);
    v.selection.stroke = Stroke::new(1.0, p.accent);
    let r = CornerRadius::same(6);
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = r;
    }
    v.window_corner_radius = CornerRadius::same(10);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.inactive.bg_fill = p.card;
    v.widgets.inactive.weak_bg_fill = p.card;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.hovered.bg_fill = p.card;
    v.widgets.hovered.weak_bg_fill = p.border;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent);
    v.widgets.active.weak_bg_fill = p.accent.gamma_multiply(0.4);
    v.widgets.active.bg_stroke = Stroke::new(1.0, p.accent);
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(10.0, 4.0);
    });
}
