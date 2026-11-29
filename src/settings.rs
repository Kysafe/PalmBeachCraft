use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

pub const FRAME_LIMIT_PRESETS: &[&str] = &[
    "60",
    "75",
    "90",
    "120",
    "144",
    "165",
    "240",
    "VSync",
    "Unlimited",
];

pub const RESOLUTION_PRESETS: &[(u32, u32)] = &[
    (1280, 720),
    (1366, 768),
    (1600, 900),
    (1920, 1080),
    (2560, 1440),
    (3840, 2160),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameLimit {
    Fps(u32),
    VSync,
    Unlimited,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FsrMode {
    #[default]
    Off,
    UltraQuality,
    Quality,
    Balanced,
    Performance,
}

impl FsrMode {
    pub const ALL: &'static [Self] = &[
        Self::Off,
        Self::UltraQuality,
        Self::Quality,
        Self::Balanced,
        Self::Performance,
    ];

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ultraquality" | "ultra_quality" | "ultra" => Self::UltraQuality,
            "quality" => Self::Quality,
            "balanced" => Self::Balanced,
            "performance" => Self::Performance,
            _ => Self::Off,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::UltraQuality => "UltraQuality",
            Self::Quality => "Quality",
            Self::Balanced => "Balanced",
            Self::Performance => "Performance",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off (100%)",
            Self::UltraQuality => "Ultra Quality (77%)",
            Self::Quality => "Quality (67%)",
            Self::Balanced => "Balanced (59%)",
            Self::Performance => "Performance (50%)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::UltraQuality => "Ultra Quality",
            Self::Quality => "Quality",
            Self::Balanced => "Balanced",
            Self::Performance => "Performance",
        }
    }

    pub fn scale(self) -> f32 {
        match self {
            Self::Off => 1.0,
            Self::UltraQuality => 0.77,
            Self::Quality => 0.67,
            Self::Balanced => 0.59,
            Self::Performance => 0.50,
        }
    }

    pub fn step(self, forward: bool) -> Self {
        let idx = Self::ALL.iter().position(|&m| m == self).unwrap_or(0);
        let len = Self::ALL.len();
        let next = if forward {
            (idx + 1) % len
        } else {
            (idx + len - 1) % len
        };
        Self::ALL[next]
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GameSettings {
    pub render_distance: u8,
    pub fov: f32,
    pub day_speed: f32,
    pub creative: bool,
    pub drop_rate: f32,
    pub muted: bool,
    pub resource_pack: Option<String>,
    pub selected_pack: Option<String>,
    pub shaders_enabled: bool,
    pub shader_profile: String,
    /// "smaa", "taa" (Solari only), or "off"; applied at startup.
    pub anti_aliasing: String,
    pub cas_strength: f32,
    pub bsl_exposure: f32,
    pub gamma: f32,
    pub shadows_enabled: bool,
    pub bloom_enabled: bool,
    pub saturation: f32,
    /// Target FPS cap ("60", "75", "90", "120", "144", "165", "240", "VSync", "Unlimited").
    pub frame_limit: String,
    pub window_width: u32,
    pub window_height: u32,
    pub fullscreen: bool,
    /// Temporal super-resolution upscaling preset ("Off", "UltraQuality", "Quality", "Balanced", "Performance").
    pub fsr_mode: String,
}

impl Default for GameSettings {
    fn default() -> Self {
        Self {
            render_distance: 12,
            fov: 75.0,
            day_speed: 1.0,
            creative: false,
            drop_rate: 1.0,
            muted: false,
            resource_pack: Some("resourcepacks".into()),
            selected_pack: Some("Faithful 64x - Release 15.zip".into()),
            shaders_enabled: true,
            shader_profile: "High".into(),
            anti_aliasing: "smaa".into(),
            cas_strength: 0.3,
            bsl_exposure: 0.0,
            gamma: 1.0,
            shadows_enabled: true,
            bloom_enabled: true,
            saturation: 1.0,
            frame_limit: "VSync".into(),
            window_width: 1280,
            window_height: 720,
            fullscreen: false,
            fsr_mode: "Off".into(),
        }
    }
}

impl GameSettings {
    pub fn load_or_default(p: impl AsRef<Path>) -> Self {
        let mut settings = fs::read_to_string(p)
            .ok()
            .and_then(|s| serde_json::from_str::<Self>(&s).ok())
            .unwrap_or_default();
        if settings.resource_pack.is_none() {
            settings.resource_pack = Some("resourcepacks".into());
        }
        if settings.selected_pack.is_none() {
            settings.selected_pack = Some("Faithful 64x - Release 15.zip".into());
        }
        if !settings.gamma.is_finite() || settings.gamma <= 0.0 {
            settings.gamma = 1.0;
        }
        if !settings.saturation.is_finite() {
            settings.saturation = 1.0;
        }
        if !settings.bsl_exposure.is_finite() {
            settings.bsl_exposure = 0.0;
        }
        if !settings.cas_strength.is_finite() {
            settings.cas_strength = 0.3;
        }
        settings.window_width = settings.window_width.clamp(640, 7680);
        settings.window_height = settings.window_height.clamp(480, 4320);
        settings.frame_limit = match settings.frame_limit_mode() {
            FrameLimit::Fps(fps) => fps.to_string(),
            FrameLimit::VSync => "VSync".into(),
            FrameLimit::Unlimited => "Unlimited".into(),
        };
        settings.fsr_mode = FsrMode::parse(&settings.fsr_mode).as_str().into();
        settings
    }

    pub fn save(&self, p: impl AsRef<Path>) -> Result<(), String> {
        let data = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        fs::write(p, data).map_err(|e| e.to_string())
    }

    pub fn frame_limit_mode(&self) -> FrameLimit {
        let raw = self.frame_limit.trim();
        if raw.eq_ignore_ascii_case("vsync") || raw == "0" {
            return FrameLimit::VSync;
        }
        if raw.eq_ignore_ascii_case("unlimited") || raw.eq_ignore_ascii_case("uncapped") {
            return FrameLimit::Unlimited;
        }
        if let Ok(fps) = raw.parse::<u32>() {
            return FrameLimit::Fps(fps.clamp(60, 240));
        }
        FrameLimit::VSync
    }

    pub fn frame_limit_label(&self) -> String {
        match self.frame_limit_mode() {
            FrameLimit::Fps(fps) => format!("{fps} FPS"),
            FrameLimit::VSync => "VSync".into(),
            FrameLimit::Unlimited => "Unlimited".into(),
        }
    }

    pub fn step_frame_limit(&mut self, forward: bool) {
        let current = match self.frame_limit_mode() {
            FrameLimit::Fps(fps) => fps.to_string(),
            FrameLimit::VSync => "VSync".to_string(),
            FrameLimit::Unlimited => "Unlimited".to_string(),
        };
        let idx = FRAME_LIMIT_PRESETS
            .iter()
            .position(|&p| p.eq_ignore_ascii_case(&current))
            .unwrap_or(FRAME_LIMIT_PRESETS.len() - 2);
        let len = FRAME_LIMIT_PRESETS.len();
        let next = if forward {
            (idx + 1) % len
        } else {
            (idx + len - 1) % len
        };
        self.frame_limit = FRAME_LIMIT_PRESETS[next].to_string();
    }

    pub fn resolution_label(&self) -> String {
        format!("{}x{}", self.window_width, self.window_height)
    }

    pub fn step_resolution(&mut self, forward: bool) {
        let current = (self.window_width, self.window_height);
        let len = RESOLUTION_PRESETS.len();
        let idx = RESOLUTION_PRESETS
            .iter()
            .position(|&r| r == current)
            .unwrap_or_else(|| {
                if forward {
                    len - 1
                } else {
                    0
                }
            });
        let next = if forward {
            (idx + 1) % len
        } else {
            (idx + len - 1) % len
        };
        let (w, h) = RESOLUTION_PRESETS[next];
        self.window_width = w;
        self.window_height = h;
    }

    pub fn fsr_mode_enum(&self) -> FsrMode {
        FsrMode::parse(&self.fsr_mode)
    }

    pub fn step_fsr_mode(&mut self, forward: bool) {
        self.fsr_mode = self.fsr_mode_enum().step(forward).as_str().into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_limit_presets_cycle_cleanly() {
        let mut s = GameSettings::default();
        assert_eq!(s.frame_limit_mode(), FrameLimit::VSync);
        s.step_frame_limit(true);
        assert_eq!(s.frame_limit_mode(), FrameLimit::Unlimited);
        s.step_frame_limit(true);
        assert_eq!(s.frame_limit_mode(), FrameLimit::Fps(60));
        s.step_frame_limit(false);
        assert_eq!(s.frame_limit_mode(), FrameLimit::Unlimited);
    }

    #[test]
    fn resolution_and_fsr_presets_cycle() {
        let mut s = GameSettings::default();
        assert_eq!((s.window_width, s.window_height), (1280, 720));
        s.step_resolution(true);
        assert_eq!((s.window_width, s.window_height), (1366, 768));
        s.step_fsr_mode(true);
        assert_eq!(s.fsr_mode_enum(), FsrMode::UltraQuality);
        assert!((s.fsr_mode_enum().scale() - 0.77).abs() < 1e-6);
    }
}
