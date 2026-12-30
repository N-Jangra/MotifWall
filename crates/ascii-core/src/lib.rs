//! `ascii-core`
//! Shared configuration, character ramps, color modes, palettes, style presets,
//! playlist scheduler (`playlist`), multi-monitor daemon state (`config`),
//! and cross-platform local IPC protocol (`ipc`).

pub mod backup;
pub mod config;
pub mod drivers;
pub mod filters;
pub use filters::Filters;
pub mod ipc;
pub mod playlist;

use serde::{Deserialize, Serialize};

pub use config::{
    BatteryPolicy, Performance, DaemonConfig, LayoutMode, MediaSourceSpec, MonitorConfig, PauseRule,
    PlaylistConfig, ProxyConfig, SmartPauseConfig, TransitionStyle,
};
pub use ipc::{
    ipc_endpoint_label, DaemonStatus, IpcClient, IpcRequest, IpcResponse, IpcServer, MonitorStatus, DaemonStats, MonitorStats, ProxyStats,
    StylePatch,
};
pub use playlist::{PlaylistRuntime, PlaylistScheduler, MEDIA_EXTENSIONS};

/// Built-in ASCII / Unicode density ramps ordered strictly dark -> bright.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RampPreset {
    Standard,
    Detailed,
    Minimal,
    Blocks,
    Braille,
    Katakana,
    Binary,
    Dots,
    Symbols,
    Letters,
    Numbers,
    Custom(String),
}

impl RampPreset {
    /// Returns the character ramp string ordered from lowest to highest ink density.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Standard => " .:-=+*#%@",
            Self::Detailed => " .'`^\",:;Il!i><~+_-?][}{1)(|/tfjrxnuvczXYUJCLQ0OZmwqpdbkhao*#MW&8%B@$",
            Self::Minimal => " .:+%@",
            Self::Blocks => " ░▒▓█",
            Self::Braille => " ⠄⠆⠖⠶⠷⠿⣿",
            Self::Katakana => " ･ｰｨﾄﾅﾆﾇﾈﾉﾊﾋﾌﾍﾎﾏﾐﾑﾒﾓﾔﾕﾖﾗﾘﾙﾚﾛﾜﾝ",
            Self::Binary => " .01",
            Self::Dots => " ·.:•●",
            Self::Symbols => " ^!*?%$&#@",
            Self::Letters => " rlcivtzjLfxsYTJunCyIoFewVhkaZSXPmGpbqAdUEKOHgDRQWNBM",
            Self::Numbers => " 7123456908",
            Self::Custom(s) if !s.is_empty() => s.as_str(),
            Self::Custom(_) => " .:-=+*#%@",
        }
    }

    /// Human-readable preset name for HUD/logs.
    pub fn label(&self) -> &str {
        match self {
            Self::Standard => "Standard",
            Self::Detailed => "Detailed",
            Self::Minimal => "Minimal",
            Self::Blocks => "Blocks",
            Self::Braille => "Braille",
            Self::Katakana => "Katakana",
            Self::Binary => "Binary",
            Self::Dots => "Dots",
            Self::Symbols => "Symbols",
            Self::Letters => "Letters",
            Self::Numbers => "Numbers",
            Self::Custom(_) => "Custom",
        }
    }

    /// Cycles cleanly to the next built-in ramp preset.
    pub fn next(&self) -> Self {
        match self {
            Self::Standard => Self::Detailed,
            Self::Detailed => Self::Minimal,
            Self::Minimal => Self::Blocks,
            Self::Blocks => Self::Braille,
            Self::Braille => Self::Katakana,
            Self::Katakana => Self::Binary,
            Self::Binary => Self::Dots,
            Self::Dots => Self::Symbols,
            Self::Symbols => Self::Letters,
            Self::Letters => Self::Numbers,
            Self::Numbers | Self::Custom(_) => Self::Standard,
        }
    }

    /// Parses a CLI ramp name (`standard`, `detailed`, `minimal`, `blocks`, `braille`, `katakana`, `binary`, `dots`, `symbols`, `letters`, `numbers`, or `custom:<chars>`).
    pub fn parse(raw: &str) -> Self {
        if let Some(custom) = raw.strip_prefix("custom:") {
            return Self::Custom(custom.to_string());
        }
        match raw.to_ascii_lowercase().as_str() {
            "standard" | "std" | "default" => Self::Standard,
            "detailed" | "detail" => Self::Detailed,
            "minimal" | "min" => Self::Minimal,
            "blocks" | "block" => Self::Blocks,
            "braille" => Self::Braille,
            "dots" => Self::Dots,
            "symbols" => Self::Symbols,
            "letters" | "alphabets" => Self::Letters,
            "numbers" | "digits" => Self::Numbers,
            "katakana" | "cyber" | "jp" => Self::Katakana,
            "binary" | "bin" => Self::Binary,
            other if other.chars().count() >= 2 => Self::Custom(raw.to_string()),
            _ => Self::Standard,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u32)]
pub enum ColorMode { TrueColor = 0, Duotone = 1, Inverted = 2, AmberCrt = 3, MatrixGreen = 4 }

impl ColorMode {
    pub fn label(self) -> &'static str {
        match self { Self::TrueColor => "truecolor", Self::Duotone => "duotone", Self::Inverted => "inverted", Self::AmberCrt => "amber-crt", Self::MatrixGreen => "matrix-green" }
    }
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "truecolor" | "true-color" | "true" | "auto" | "color" => Some(Self::TrueColor),
            "duotone" | "palette" => Some(Self::Duotone),
            "inverted" | "invert" => Some(Self::Inverted),
            "amber" | "amber-crt" | "crt" => Some(Self::AmberCrt),
            "matrix" | "matrix-green" | "green" => Some(Self::MatrixGreen),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u32)]
pub enum FitMode { Fill = 0, Fit = 1, Stretch = 2 }

impl FitMode {
    pub fn label(self) -> &'static str {
        match self { Self::Fill => "fill", Self::Fit => "fit", Self::Stretch => "stretch" }
    }
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() { "fill" | "cover" => Some(Self::Fill), "fit" | "contain" => Some(Self::Fit), "stretch" | "distort" => Some(Self::Stretch), _ => None }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct DuotonePalette {
    pub name: &'static str,
    pub c1: [f32; 4],
    pub c2: [f32; 4],
    pub c3: [f32; 4],
    pub c4: [f32; 4],
}

/// Built-in curated 4-stop palettes.
pub const PALETTES: &[DuotonePalette] = &[
    DuotonePalette {
        name: "Cyber Cyan",
        c1: [0.02, 0.05, 0.14, 1.0],
        c2: [0.05, 0.42, 0.82, 1.0],
        c3: [0.22, 0.90, 0.98, 1.0],
        c4: [0.94, 0.99, 1.00, 1.0],
    },
    DuotonePalette {
        name: "Solar Ember",
        c1: [0.12, 0.02, 0.03, 1.0],
        c2: [0.78, 0.18, 0.10, 1.0],
        c3: [1.00, 0.64, 0.16, 1.0],
        c4: [1.00, 0.97, 0.86, 1.0],
    },
    DuotonePalette {
        name: "Synth Violet",
        c1: [0.09, 0.02, 0.18, 1.0],
        c2: [0.56, 0.16, 0.86, 1.0],
        c3: [0.98, 0.42, 0.80, 1.0],
        c4: [1.00, 0.94, 0.99, 1.0],
    },
    DuotonePalette {
        name: "Emerald Abyss",
        c1: [0.01, 0.10, 0.08, 1.0],
        c2: [0.06, 0.58, 0.44, 1.0],
        c3: [0.38, 0.94, 0.72, 1.0],
        c4: [0.94, 1.00, 0.97, 1.0],
    },
    DuotonePalette {
        name: "Blueprint Ice",
        c1: [0.01, 0.04, 0.12, 1.0],
        c2: [0.08, 0.28, 0.64, 1.0],
        c3: [0.44, 0.78, 1.00, 1.0],
        c4: [0.95, 0.98, 1.00, 1.0],
    },
    DuotonePalette {
        name: "Sakura Gold",
        c1: [0.14, 0.03, 0.09, 1.0],
        c2: [0.76, 0.22, 0.46, 1.0],
        c3: [1.00, 0.66, 0.76, 1.0],
        c4: [1.00, 0.96, 0.90, 1.0],
    },
];

/// Animated ASCII themes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u32)]
pub enum Effect { #[default] None = 0, Rain = 1, Wave = 2, Glitch = 3, Shimmer = 4, Scan = 5 }

impl Effect {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "none" | "off" => Some(Self::None),
            "rain" | "matrix-rain" => Some(Self::Rain),
            "wave" => Some(Self::Wave),
            "glitch" => Some(Self::Glitch),
            "shimmer" => Some(Self::Shimmer),
            "scan" => Some(Self::Scan),
            _ => None,
        }
    }
}

/// Complete visual parameters for the GPU ASCII shader.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AsciiSettings {
    /// Width of one ASCII character cell in physical pixels (height is derived as ~1.85x).
    pub cell_width_px: f32,
    /// Aspect ratio of each glyph cell (height / width). Typical monospace is 1.8 - 2.0.
    pub cell_aspect: f32,
    /// Selected ASCII character density ramp.
    pub ramp: RampPreset,
    /// Color grading mode.
    pub color_mode: ColorMode,
    /// Active index into `PALETTES` when `ColorMode::Duotone` is enabled.
    pub palette_index: usize,
    /// Aspect-ratio fit mode.
    pub fit_mode: FitMode,
    /// Enable Sobel 3x3 edge-aware directional glyphs (`|`, `-`, `/`, `\`).
    pub edge_aware: bool,
    /// Gradient magnitude threshold for Sobel edge glyph substitution (0.08..0.60).
    pub edge_threshold: f32,
    /// Enable subtle CRT scanline darkening.
    pub scanlines: bool,
    /// Phosphor bloom halo strength around bright ASCII cells (0.0 = off, 0.35 = subtle, 0.8 = intense).
    #[serde(default = "default_bloom_strength")]
    pub bloom_strength: f32,
    /// Contrast multiplier (default 1.15).
    pub contrast: f32,
    /// Gamma exponent (default 1.0).
    pub gamma: f32,
    /// Brightness gain (default 1.05).
    pub brightness: f32,
    /// Background color [R, G, B] in linear 0..1 space.
    pub background_rgb: [f32; 3],
    /// How much of the cell's video color bleeds softly into the cell background (0.0..0.35).
    pub bg_tint_mix: f32,
    /// Optional path to a custom `.ttf` / `.otf` monospace font.
    pub font_path: Option<String>,
    /// Target FPS cap for video playback (e.g., 30 or 60).
    pub fps_cap: u32,
    /// Animation drawn over the ASCII art.
    #[serde(default)]
    pub effect: Effect,
    /// Show the video or picture itself instead of ASCII art.
    #[serde(default)]
    pub plain_video: bool,
    /// One frame of a video, shown as a picture: nothing is decoded after it.
    #[serde(default)]
    pub still: bool,
    /// Off leaves the normal desktop wallpaper on this screen.
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub filters: Filters,
}

fn default_enabled() -> bool {
    true
}

fn default_bloom_strength() -> f32 {
    0.25
}

impl Default for AsciiSettings {
    fn default() -> Self {
        Self {
            cell_width_px: 10.0,
            cell_aspect: 1.85,
            ramp: RampPreset::Standard,
            color_mode: ColorMode::TrueColor,
            palette_index: 0,
            fit_mode: FitMode::Fill,
            edge_aware: true,
            edge_threshold: 0.24,
            scanlines: false,
            bloom_strength: 0.25,
            contrast: 1.18,
            gamma: 1.0,
            brightness: 1.08,
            background_rgb: [0.015, 0.018, 0.025],
            bg_tint_mix: 0.06,
            font_path: None,
            fps_cap: 30,
            effect: Effect::None,
            plain_video: false,
            still: false,
            enabled: true,
            filters: Filters::default(),
        }
    }
}

/// Curated one-command Sprint 5 visual presets.
pub const STYLE_PRESET_NAMES: &[&str] = &[
    "cyberpunk",
    "matrix",
    "amber-crt",
    "braille-hd",
    "blocks-retro",
    "blueprint",
    "ink-paper",
    "solar-ember",
];

impl AsciiSettings {
    /// Applies a named Sprint 5 visual style preset onto these settings.
    pub fn apply_named_preset(&mut self, name: &str) -> bool {
        match name.to_ascii_lowercase().as_str() {
            "cyberpunk" | "cyber" => {
                self.ramp = RampPreset::Katakana;
                self.color_mode = ColorMode::Duotone;
                self.palette_index = 2; // Synth Violet
                self.cell_width_px = 10.0;
                self.edge_aware = true;
                self.edge_threshold = 0.22;
                self.scanlines = true;
                self.bloom_strength = 0.50;
                self.contrast = 1.24;
                self.brightness = 1.12;
                self.bg_tint_mix = 0.08;
                true
            }
            "matrix" => {
                self.ramp = RampPreset::Katakana;
                self.color_mode = ColorMode::MatrixGreen;
                self.cell_width_px = 9.0;
                self.edge_aware = false;
                self.scanlines = true;
                self.bloom_strength = 0.48;
                self.contrast = 1.26;
                self.brightness = 1.12;
                self.bg_tint_mix = 0.02;
                true
            }
            "amber-crt" | "amber" | "crt" => {
                self.ramp = RampPreset::Detailed;
                self.color_mode = ColorMode::AmberCrt;
                self.cell_width_px = 8.0;
                self.edge_aware = true;
                self.edge_threshold = 0.26;
                self.scanlines = true;
                self.bloom_strength = 0.42;
                self.contrast = 1.22;
                self.brightness = 1.10;
                self.bg_tint_mix = 0.03;
                true
            }
            "braille-hd" | "braille" => {
                self.ramp = RampPreset::Braille;
                self.color_mode = ColorMode::TrueColor;
                self.cell_width_px = 7.0;
                self.edge_aware = false;
                self.scanlines = false;
                self.bloom_strength = 0.22;
                self.contrast = 1.20;
                self.brightness = 1.14;
                self.bg_tint_mix = 0.06;
                true
            }
            "blocks-retro" | "blocks" => {
                self.ramp = RampPreset::Blocks;
                self.color_mode = ColorMode::TrueColor;
                self.cell_width_px = 11.0;
                self.edge_aware = false;
                self.scanlines = false;
                self.bloom_strength = 0.28;
                self.contrast = 1.16;
                self.brightness = 1.08;
                self.bg_tint_mix = 0.10;
                true
            }
            "blueprint" => {
                self.ramp = RampPreset::Standard;
                self.color_mode = ColorMode::Duotone;
                self.palette_index = 4; // Blueprint Ice
                self.cell_width_px = 9.0;
                self.edge_aware = true;
                self.edge_threshold = 0.16;
                self.scanlines = false;
                self.bloom_strength = 0.34;
                self.contrast = 1.25;
                self.brightness = 1.10;
                self.bg_tint_mix = 0.04;
                true
            }
            "ink-paper" | "ink" | "light" => {
                self.ramp = RampPreset::Detailed;
                self.color_mode = ColorMode::Inverted;
                self.cell_width_px = 8.0;
                self.edge_aware = true;
                self.edge_threshold = 0.24;
                self.scanlines = false;
                self.bloom_strength = 0.0;
                self.contrast = 1.22;
                self.brightness = 1.04;
                self.bg_tint_mix = 0.0;
                true
            }
            "solar-ember" | "solar" => {
                self.ramp = RampPreset::Standard;
                self.color_mode = ColorMode::Duotone;
                self.palette_index = 1; // Solar Ember
                self.cell_width_px = 9.0;
                self.edge_aware = true;
                self.edge_threshold = 0.22;
                self.scanlines = false;
                self.bloom_strength = 0.48;
                self.contrast = 1.22;
                self.brightness = 1.12;
                self.bg_tint_mix = 0.07;
                true
            }
            _ => false,
        }
    }

    /// Returns the active 4-stop palette safely wrapped to `PALETTES.len()`.
    pub fn active_palette(&self) -> &'static DuotonePalette {
        &PALETTES[self.palette_index % PALETTES.len()]
    }
}
