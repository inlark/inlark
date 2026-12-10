use gpui::{App, Hsla, Window, px, rgb, rgba};
use gpui_component::{Theme, ThemeMode};

#[derive(Clone, Copy)]
pub struct Skin {
    pub bg: Hsla,
    pub sidebar: Hsla,
    pub surface: Hsla,
    pub raised: Hsla,
    pub hover: Hsla,
    pub active: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub text: Hsla,
    pub strong: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    pub accent: Hsla,
    pub accent_solid: Hsla,
    pub accent_tint: Hsla,
    pub danger: Hsla,
    pub success: Hsla,
}

pub fn skin(cx: &App) -> Skin {
    let dark = Theme::global(cx).is_dark();
    let color = |d, l| rgb(if dark { d } else { l }).into();
    let alpha = |d, l| rgba(if dark { d } else { l }).into();
    Skin {
        bg: color(0x171718, 0xfcfcfd),
        sidebar: color(0x111112, 0xf7f8fa),
        surface: color(0x1e1e20, 0xffffff),
        raised: color(0x252527, 0xffffff),
        hover: color(0x242426, 0xeff0f2),
        active: color(0x2a2a2c, 0xe8e9ec),
        border: alpha(0xffffff0b, 0x17191f0b),
        border_strong: alpha(0xffffff1a, 0x17191f1d),
        text: color(0xdedee1, 0x383a40),
        strong: color(0xf2f2f3, 0x202127),
        muted: color(0x96969e, 0x70737d),
        faint: color(0x77777f, 0x838691),
        accent: color(0xaaa6ec, 0x635db5),
        accent_solid: color(0x6d67cb, 0x6962c1),
        accent_tint: alpha(0xaaa6ec12, 0x6962c10c),
        danger: color(0xea9198, 0xb94d55),
        success: color(0x76bc9a, 0x3d9066),
    }
}

pub fn apply(preference: &str, window: &mut Window, cx: &mut App) {
    let mode = match preference {
        "light" => ThemeMode::Light,
        "system" => window.appearance().into(),
        _ => ThemeMode::Dark,
    };
    Theme::change(mode, Some(window), cx);
    let s = skin(cx);
    let t = Theme::global_mut(cx);
    t.font_family = "Inter Variable".into();
    t.font_size = px(14.);
    t.title_bar = s.sidebar;
    t.title_bar_border = s.sidebar;
    t.background = s.bg;
    t.foreground = s.text;
    t.border = s.border_strong;
    t.input = s.border_strong;
    t.primary = s.accent_solid;
    t.ring = s.accent;
    t.muted = s.raised;
    t.muted_foreground = s.muted;
    t.caret = s.accent;
    t.popover = s.raised;
    t.popover_foreground = s.strong;
    t.link = s.accent;
    t.accent = s.hover;
    t.accent_foreground = s.text;
}
