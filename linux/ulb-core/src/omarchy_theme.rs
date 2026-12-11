use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// RGB color normalized to `0.0..=1.0` for Cairo rendering.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgb {
    pub r: f64,
    pub g: f64,
    pub b: f64,
}

impl Rgb {
    pub const fn new(r: f64, g: f64, b: f64) -> Self {
        Self { r, g, b }
    }

    pub fn from_u8(r: u8, g: u8, b: u8) -> Self {
        Self {
            r: f64::from(r) / 255.0,
            g: f64::from(g) / 255.0,
            b: f64::from(b) / 255.0,
        }
    }

    pub fn parse_hex(raw: &str) -> Option<Self> {
        let hex = raw.trim().strip_prefix('#')?;
        if hex.len() != 6 && hex.len() != 8 {
            return None;
        }
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        Some(Self::from_u8(r, g, b))
    }

    pub fn rgba(self, a: f64) -> (f64, f64, f64, f64) {
        (self.r, self.g, self.b, a)
    }

    pub fn mix(self, other: Self, t: f64) -> Self {
        let k = t.clamp(0.0, 1.0);
        Self {
            r: self.r + (other.r - self.r) * k,
            g: self.g + (other.g - self.g) * k,
            b: self.b + (other.b - self.b) * k,
        }
    }

    pub fn luminance(self) -> f64 {
        0.2126 * self.r + 0.7152 * self.g + 0.0722 * self.b
    }

    pub fn to_css_hex(self) -> String {
        let r = (self.r.clamp(0.0, 1.0) * 255.0).round() as u8;
        let g = (self.g.clamp(0.0, 1.0) * 255.0).round() as u8;
        let b = (self.b.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("#{r:02x}{g:02x}{b:02x}")
    }
}

/// Resolved browser chrome palette derived from Omarchy's active `colors.toml`
/// (with classic dark Safari fallback when running outside Omarchy).
#[derive(Debug, Clone, PartialEq)]
pub struct ToolbarPalette {
    pub is_light: bool,
    pub bar_top: Rgb,
    pub bar_bottom: Rgb,
    pub private_top: Rgb,
    pub private_bottom: Rgb,
    pub border: Rgb,
    pub active_pill: Rgb,
    pub active_pill_focused: Rgb,
    pub active_pill_private: Rgb,
    pub active_stroke: Rgb,
    pub inactive_pill: Rgb,
    pub inactive_pill_hover: Rgb,
    pub inactive_pill_private: Rgb,
    pub btn_hover: Rgb,
    pub text: Rgb,
    pub text_muted: Rgb,
    pub accent: Rgb,
    pub lock_green: Rgb,
    pub private_badge: Rgb,
    pub entry_bg: Rgb,
}

impl Default for ToolbarPalette {
    fn default() -> Self {
        Self::safari_fallback()
    }
}

impl ToolbarPalette {
    pub fn safari_fallback() -> Self {
        Self {
            is_light: false,
            bar_top: Rgb::from_u8(44, 46, 52),
            bar_bottom: Rgb::from_u8(38, 40, 45),
            private_top: Rgb::from_u8(40, 34, 52),
            private_bottom: Rgb::from_u8(32, 27, 43),
            border: Rgb::from_u8(21, 22, 26),
            active_pill: Rgb::from_u8(59, 63, 71),
            active_pill_focused: Rgb::from_u8(30, 32, 37),
            active_pill_private: Rgb::from_u8(58, 50, 74),
            active_stroke: Rgb::from_u8(75, 79, 88),
            inactive_pill: Rgb::from_u8(47, 50, 56),
            inactive_pill_hover: Rgb::from_u8(56, 59, 66),
            inactive_pill_private: Rgb::from_u8(44, 38, 56),
            btn_hover: Rgb::from_u8(58, 61, 68),
            text: Rgb::from_u8(240, 240, 245),
            text_muted: Rgb::from_u8(168, 171, 178),
            accent: Rgb::from_u8(61, 139, 253),
            lock_green: Rgb::from_u8(153, 209, 138),
            private_badge: Rgb::from_u8(92, 62, 150),
            entry_bg: Rgb::from_u8(30, 32, 37),
        }
    }

    pub fn from_colors_toml(toml_text: &str) -> Self {
        let mut mode: Option<String> = None;
        let mut bg: Option<Rgb> = None;
        let mut dark_bg: Option<Rgb> = None;
        let mut lighter_bg: Option<Rgb> = None;
        let mut fg: Option<Rgb> = None;
        let mut dark_fg: Option<Rgb> = None;
        let mut bright_fg: Option<Rgb> = None;
        let mut accent: Option<Rgb> = None;
        let mut selection: Option<Rgb> = None;
        let mut muted: Option<Rgb> = None;
        let mut green: Option<Rgb> = None;

        for line in toml_text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let Some((k, raw_v)) = trimmed.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let vtrim = raw_v.trim();
            let val = if let Some(rest) = vtrim.strip_prefix('"') {
                rest.split('"').next().unwrap_or("")
            } else if let Some(rest) = vtrim.strip_prefix('\'') {
                rest.split('\'').next().unwrap_or("")
            } else {
                vtrim.split('#').next().unwrap_or("").trim()
            };
            match key {
                "mode" => mode = Some(val.to_ascii_lowercase()),
                "background" => bg = Rgb::parse_hex(val),
                "dark_background" => dark_bg = Rgb::parse_hex(val),
                "lighter_background" => lighter_bg = Rgb::parse_hex(val),
                "foreground" => fg = Rgb::parse_hex(val),
                "dark_foreground" => dark_fg = Rgb::parse_hex(val),
                "bright_foreground" => bright_fg = Rgb::parse_hex(val),
                "accent" => accent = Rgb::parse_hex(val),
                "selection" => selection = Rgb::parse_hex(val),
                "muted" => muted = Rgb::parse_hex(val),
                "green" => green = Rgb::parse_hex(val),
                _ => {}
            }
        }

        let Some(background) = bg else {
            return Self::safari_fallback();
        };

        let is_light = match mode.as_deref() {
            Some("light") => true,
            Some("dark") => false,
            _ => background.luminance() > 0.5,
        };

        let foreground = fg.unwrap_or_else(|| {
            if is_light {
                Rgb::from_u8(36, 41, 47)
            } else {
                Rgb::from_u8(230, 232, 238)
            }
        });
        let text = bright_fg.unwrap_or(foreground);
        let text_muted = dark_fg.unwrap_or_else(|| foreground.mix(background, 0.42));
        let accent_col = accent.unwrap_or_else(|| Rgb::from_u8(61, 139, 253));
        let lock_green = green.unwrap_or_else(|| Rgb::from_u8(110, 185, 115));

        if is_light {
            let bar_top = lighter_bg.unwrap_or_else(|| background.mix(Rgb::new(1.0, 1.0, 1.0), 0.35));
            let bar_bottom = background;
            let border = muted.unwrap_or_else(|| background.mix(foreground, 0.16));
            let active_pill = Rgb::new(1.0, 1.0, 1.0).mix(background, 0.15);
            let active_pill_focused = Rgb::new(1.0, 1.0, 1.0);
            let inactive_pill = dark_bg.unwrap_or_else(|| background.mix(foreground, 0.06));
            let inactive_pill_hover = selection.unwrap_or_else(|| background.mix(foreground, 0.12));
            let purple_tint = Rgb::from_u8(112, 82, 168);
            Self {
                is_light: true,
                bar_top,
                bar_bottom,
                private_top: bar_top.mix(purple_tint, 0.18),
                private_bottom: bar_bottom.mix(purple_tint, 0.20),
                border,
                active_pill,
                active_pill_focused,
                active_pill_private: active_pill.mix(purple_tint, 0.14),
                active_stroke: border,
                inactive_pill,
                inactive_pill_hover,
                inactive_pill_private: inactive_pill.mix(purple_tint, 0.14),
                btn_hover: inactive_pill_hover,
                text,
                text_muted,
                accent: accent_col,
                lock_green,
                private_badge: purple_tint,
                entry_bg: active_pill_focused,
            }
        } else {
            let bar_top = lighter_bg.unwrap_or_else(|| background.mix(foreground, 0.08));
            let bar_bottom = background.mix(bar_top, 0.35);
            let border = dark_bg.unwrap_or_else(|| background.mix(Rgb::new(0.0, 0.0, 0.0), 0.45));
            let active_pill = selection.unwrap_or_else(|| bar_top.mix(foreground, 0.10));
            let active_pill_focused = dark_bg.unwrap_or_else(|| background.mix(Rgb::new(0.0, 0.0, 0.0), 0.25));
            let inactive_pill = background.mix(bar_top, 0.55);
            let inactive_pill_hover = active_pill.mix(inactive_pill, 0.35);
            let purple_tint = Rgb::from_u8(92, 62, 150);
            Self {
                is_light: false,
                bar_top,
                bar_bottom,
                private_top: bar_top.mix(purple_tint, 0.22),
                private_bottom: bar_bottom.mix(purple_tint, 0.24),
                border,
                active_pill,
                active_pill_focused,
                active_pill_private: active_pill.mix(purple_tint, 0.32),
                active_stroke: muted.unwrap_or_else(|| active_pill.mix(foreground, 0.18)),
                inactive_pill,
                inactive_pill_hover,
                inactive_pill_private: inactive_pill.mix(purple_tint, 0.22),
                btn_hover: inactive_pill_hover,
                text,
                text_muted,
                accent: accent_col,
                lock_green,
                private_badge: purple_tint,
                entry_bg: active_pill_focused,
            }
        }
    }

    pub fn load_from_dir(theme_dir: &Path) -> Self {
        let colors_path = theme_dir.join("colors.toml");
        match fs::read_to_string(&colors_path) {
            Ok(txt) => Self::from_colors_toml(&txt),
            Err(_) => Self::safari_fallback(),
        }
    }

    pub fn load_active() -> Self {
        resolve_omarchy_theme_dir()
            .map(|d| Self::load_from_dir(&d))
            .unwrap_or_default()
    }
}

/// Resolves Omarchy's active theme directory (`$XDG_STATE_HOME/omarchy/current/theme`
/// on Omarchy 4.6+, falling back to `$XDG_CONFIG_HOME/omarchy/current/theme`).
pub fn resolve_omarchy_theme_dir() -> Option<PathBuf> {
    let state_base = env::var_os("XDG_STATE_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")));
    if let Some(base) = state_base {
        let p = base.join("omarchy/current/theme");
        if p.join("colors.toml").is_file() {
            return Some(p);
        }
    }

    let config_base = env::var_os("XDG_CONFIG_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
    if let Some(base) = config_base {
        let p = base.join("omarchy/current/theme");
        if p.join("colors.toml").is_file() {
            return Some(p);
        }
    }
    None
}

/// Reads a compact token that changes whenever Omarchy reapplies a theme.
pub fn read_theme_generation_token() -> String {
    let state_base = env::var_os("XDG_STATE_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")));
    if let Some(base) = state_base {
        let gen_file = base.join("omarchy/current/theme.generation");
        if let Ok(tok) = fs::read_to_string(&gen_file) {
            return tok.trim().to_string();
        }
    }
    resolve_omarchy_theme_dir()
        .and_then(|d| fs::read_to_string(d.join("colors.toml")).ok())
        .unwrap_or_default()
}

/// Returns true when Omarchy's compositor marked the active session as software-rendered.
pub fn omarchy_software_rendering_active() -> bool {
    let Some(runtime) = env::var_os("XDG_RUNTIME_DIR").filter(|s| !s.is_empty()) else {
        return false;
    };
    let Some(sig) = env::var_os("HYPRLAND_INSTANCE_SIGNATURE").filter(|s| !s.is_empty()) else {
        return false;
    };
    PathBuf::from(runtime)
        .join("hypr")
        .join(sig)
        .join("omarchy-software-rendering")
        .exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dark_tokyo_night_colors_toml() {
        let toml = r##"
mode = "dark"
accent = "#7aa2f7"
selection = "#292e42"
muted = "#414868"
background = "#1a1b26"
dark_background = "#13141c"
lighter_background = "#24283b"
foreground = "#a9b1d6"
bright_foreground = "#c0caf5"
green = "#9ece6a"
"##;
        let pal = ToolbarPalette::from_colors_toml(toml);
        assert!(!pal.is_light);
        assert_eq!(pal.accent, Rgb::parse_hex("#7aa2f7").unwrap());
        assert_eq!(pal.active_pill, Rgb::parse_hex("#292e42").unwrap());
        assert_eq!(pal.text, Rgb::parse_hex("#c0caf5").unwrap());
    }

    #[test]
    fn parses_light_theme_colors_toml() {
        let toml = r##"
mode = "light"
accent = "#1e66f5"
background = "#eff1f5"
foreground = "#4c4f69"
"##;
        let pal = ToolbarPalette::from_colors_toml(toml);
        assert!(pal.is_light);
        assert_eq!(pal.accent, Rgb::parse_hex("#1e66f5").unwrap());
        assert_eq!(pal.bar_bottom, Rgb::parse_hex("#eff1f5").unwrap());
    }

    #[test]
    fn falls_back_safely_on_empty_or_invalid_input() {
        assert_eq!(
            ToolbarPalette::from_colors_toml("not valid"),
            ToolbarPalette::safari_fallback()
        );
    }
}
