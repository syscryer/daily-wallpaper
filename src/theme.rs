use gpui::{Hsla, Rgba, hsla, rgb, rgba};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeMode {
    #[default]
    Light,
    Dark,
}

impl ThemeMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Light => "浅色",
            Self::Dark => "深色",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub is_dark: bool,
    pub sidebar_bg: Rgba,
    pub sidebar_border: Rgba,
    pub nav_bg: Rgba,
    pub nav_active: Rgba,
    pub nav_hover: Rgba,
    pub canvas_bg: Rgba,
    pub settings_bg: Rgba,
    pub topbar_bg: Rgba,
    pub card_bg: Rgba,
    pub card_solid: Rgba,
    pub card_hover: Rgba,
    pub card_border: Rgba,
    pub card_border_active: Rgba,
    pub divider: Rgba,
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    pub text_muted: Rgba,
    pub accent: Rgba,
    pub accent_soft: Rgba,
    pub danger: Rgba,
    pub pill_bg: Rgba,
    pub pill_hover: Rgba,
    pub seg_track: Rgba,
    pub seg_active: Rgba,
    pub toggle_off: Rgba,
    pub menu_bg: Rgba,
    pub menu_border: Rgba,
    pub menu_shadow: Hsla,
    pub glass_bg: Rgba,
    pub glass_border: Rgba,
    pub icon_btn_bg: Rgba,
    pub cap_hover: Rgba,
    pub cap_hover_photo: Rgba,
}

impl ThemePalette {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Light => Self {
                is_dark: false,
                sidebar_bg: rgba(0xF4F7FCD9),
                sidebar_border: rgba(0x0F172A14),
                nav_bg: rgba(0xF5F7FAF4),
                nav_active: rgba(0x0F172A10),
                nav_hover: rgba(0x0F172A0A),
                canvas_bg: rgba(0xEEF2F7F0),
                settings_bg: rgb(0xFBFBFC),
                topbar_bg: rgba(0xF5F7FAF8),
                card_bg: rgba(0xFFFFFFE6),
                card_solid: rgb(0xFFFFFF),
                card_hover: rgba(0xFFFFFFFF),
                card_border: rgba(0x0F172A12),
                card_border_active: rgba(0x0067C077),
                divider: rgba(0x0F172A0C),
                text_primary: rgb(0x0F172A),
                text_secondary: rgb(0x475569),
                text_muted: rgb(0x64748B),
                accent: rgb(0x0067C0),
                accent_soft: rgba(0x0067C01A),
                danger: rgb(0xC42B1C),
                pill_bg: rgb(0xF1F5F9),
                pill_hover: rgb(0xE2E8F0),
                seg_track: rgb(0xF1F5F9),
                seg_active: rgb(0xFFFFFF),
                toggle_off: rgb(0xCBD5E1),
                menu_bg: rgba(0xFFFFFFF7),
                menu_border: rgba(0x0F172A1A),
                menu_shadow: hsla(0.0, 0.0, 0.0, 0.16),
                glass_bg: rgba(0xFFFFFFE2),
                glass_border: rgba(0xFFFFFFB0),
                icon_btn_bg: rgba(0xFFFFFFA8),
                cap_hover: rgba(0x00000012),
                cap_hover_photo: rgba(0xFFFFFF55),
            },
            ThemeMode::Dark => Self {
                is_dark: true,
                sidebar_bg: rgba(0x1E222AE8),
                sidebar_border: rgba(0xFFFFFF14),
                nav_bg: rgba(0x1B1F27F4),
                nav_active: rgba(0xFFFFFF16),
                nav_hover: rgba(0xFFFFFF0D),
                canvas_bg: rgba(0x14171DF6),
                settings_bg: rgb(0x181B21),
                topbar_bg: rgba(0x1E222AF8),
                card_bg: rgba(0x2A303BCC),
                card_solid: rgb(0x252A33),
                card_hover: rgba(0x323947E6),
                card_border: rgba(0xFFFFFF12),
                card_border_active: rgba(0x60A5FA88),
                divider: rgba(0xFFFFFF10),
                text_primary: rgb(0xF1F5F9),
                text_secondary: rgb(0xCBD5E1),
                text_muted: rgb(0x94A3B8),
                accent: rgb(0x4EA1FF),
                accent_soft: rgba(0x4EA1FF24),
                danger: rgb(0xF87171),
                pill_bg: rgb(0x333A46),
                pill_hover: rgb(0x3E4654),
                seg_track: rgb(0x1D222B),
                seg_active: rgb(0x333B48),
                toggle_off: rgb(0x475569),
                menu_bg: rgba(0x262B34F7),
                menu_border: rgba(0xFFFFFF1C),
                menu_shadow: hsla(0.0, 0.0, 0.0, 0.44),
                glass_bg: rgba(0x1E222AD8),
                glass_border: rgba(0xFFFFFF22),
                icon_btn_bg: rgba(0xFFFFFF14),
                cap_hover: rgba(0xFFFFFF18),
                cap_hover_photo: rgba(0xFFFFFF30),
            },
        }
    }
}
