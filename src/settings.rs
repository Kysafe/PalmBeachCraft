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
    /// Natywna rozdzielczość + FSR AA (brak upscalingu, tylko wygładzanie).
    /// Natywny odpowiednik „Native AA” — najostrzejszy obraz, koszt dodatkowego
    /// passa AA (temporal gdy FSR 2/3/4, przestrzenny fallback przy FSR 1).
    NativeAa,
    UltraQuality,
    Quality,
    Balanced,
    Performance,
    UltraPerformance,
}

impl FsrMode {
    pub const ALL: &'static [Self] = &[
        Self::Off,
        Self::NativeAa,
        Self::UltraQuality,
        Self::Quality,
        Self::Balanced,
        Self::Performance,
        Self::UltraPerformance,
    ];

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "nativeaa" | "native_aa" | "native-aa" | "native" | "naa" | "native_aa_100"
            | "nativeaa100" => Self::NativeAa,
            "ultraquality" | "ultra_quality" | "ultra" => Self::UltraQuality,
            "quality" => Self::Quality,
            "balanced" => Self::Balanced,
            "performance" => Self::Performance,
            "ultraperformance" | "ultra_performance" | "ultra-perf" => Self::UltraPerformance,
            _ => Self::Off,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::NativeAa => "NativeAa",
            Self::UltraQuality => "UltraQuality",
            Self::Quality => "Quality",
            Self::Balanced => "Balanced",
            Self::Performance => "Performance",
            Self::UltraPerformance => "UltraPerformance",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off (100%)",
            Self::NativeAa => "Native AA (100%)",
            Self::UltraQuality => "Ultra Quality (77%)",
            Self::Quality => "Quality (67%)",
            Self::Balanced => "Balanced (59%)",
            Self::Performance => "Performance (50%)",
            Self::UltraPerformance => "Ultra Performance (33%)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::NativeAa => "Native AA",
            Self::UltraQuality => "Ultra Quality",
            Self::Quality => "Quality",
            Self::Balanced => "Balanced",
            Self::Performance => "Performance",
            Self::UltraPerformance => "Ultra Performance",
        }
    }

    pub fn scale(self) -> f32 {
        match self {
            Self::Off => 1.0,
            Self::NativeAa => 1.0,
            Self::UltraQuality => 0.77,
            Self::Quality => 0.67,
            Self::Balanced => 0.59,
            Self::Performance => 0.50,
            Self::UltraPerformance => 0.33,
        }
    }

    /// Czy tryb renderuje w natywnej rozdzielczości, ale z AA z FSR?
    pub fn is_native_aa(self) -> bool {
        self == Self::NativeAa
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

/// Wersja algorytmu PalmBeachFSR (odpowiednik generacji AMD FSR 1→4).
///
/// Z AMD FidelityFX SDK (Windows Vulkan) wymusza konkretnego providera
/// (`2.3.4` / `3.1.6` / `4.1.2`); bez SDK działa drabinka przestrzenna
/// o rosnącym koszcie (patrz `spatial_mode` / `refine_taps`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FsrVersion {
    V1,
    #[default]
    V2,
    V3,
    V4,
}

impl FsrVersion {
    pub const ALL: &'static [Self] = &[Self::V1, Self::V2, Self::V3, Self::V4];

    pub fn parse(raw: &str) -> Self {
        let lower = raw.trim().to_ascii_lowercase();
        let core = lower.trim_start_matches("fsr").trim();
        match core {
            "1" | "1.0" | "v1" => Self::V1,
            "3" | "3.1" | "3.1.6" | "v3" => Self::V3,
            "4" | "4.1" | "4.1.2" | "v4" => Self::V4,
            _ => Self::V2,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::V1 => "1",
            Self::V2 => "2",
            Self::V3 => "3",
            Self::V4 => "4",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::V1 => "FSR 1.0",
            Self::V2 => "FSR 2.3.4",
            Self::V3 => "FSR 3.1.6",
            Self::V4 => "FSR 4.1.2",
        }
    }

    /// Nazwa providera AMD FidelityFX dla tej wersji (`None` = bez SDK, czysto przestrzenna).
    pub fn ffx_provider(self) -> Option<&'static str> {
        match self {
            Self::V1 => None,
            Self::V2 => Some("2.3.4"),
            Self::V3 => Some("3.1.6"),
            Self::V4 => Some("4.1.2"),
        }
    }

    /// Tryb shadera przestrzennego: 0 = lekki 4-tap, 1 = pełny EASU 12-tap.
    pub fn spatial_mode(self) -> u32 {
        if self == Self::V1 {
            0
        } else {
            1
        }
    }

    /// Liczba tapów drugiego passu wyostrzającego (0 = brak drugiego passu).
    pub fn refine_taps(self) -> u32 {
        match self {
            Self::V3 => 5,
            Self::V4 => 9,
            _ => 0,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MotionBlurMode {
    #[default]
    Off,
    Low,
    Medium,
    High,
}

impl MotionBlurMode {
    pub const ALL: &'static [Self] = &[Self::Off, Self::Low, Self::Medium, Self::High];

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "low" => Self::Low,
            "medium" | "med" => Self::Medium,
            "high" => Self::High,
            _ => Self::Off,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
        }
    }

    pub fn shutter_angle(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Low => 0.25,
            Self::Medium => 0.45,
            Self::High => 0.70,
        }
    }

    pub fn samples(self) -> u32 {
        match self {
            Self::Off => 0,
            Self::Low => 1,
            Self::Medium => 2,
            Self::High => 3,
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

/// AMD Radeon Anti-Lag mode via Vulkan `VK_AMD_anti_lag`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AntiLagMode {
    #[default]
    Driver,
    On,
    Off,
}

impl AntiLagMode {
    pub const ALL: &'static [Self] = &[Self::Driver, Self::On, Self::Off];

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "on" | "1" | "true" | "enabled" => Self::On,
            "off" | "0" | "false" | "disabled" => Self::Off,
            _ => Self::Driver,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Driver => "Driver",
            Self::On => "On",
            Self::Off => "Off",
        }
    }

    pub fn vk_mode(self) -> u32 {
        match self {
            Self::Driver => 0,
            Self::On => 1,
            Self::Off => 2,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GraphicsApi {
    #[default]
    Vulkan,
    Dx12,
    OpenGl,
    Auto,
}

impl GraphicsApi {
    pub fn available() -> &'static [Self] {
        #[cfg(target_os = "windows")]
        {
            &[Self::Vulkan, Self::Dx12, Self::OpenGl, Self::Auto]
        }
        #[cfg(target_os = "linux")]
        {
            &[Self::Vulkan, Self::OpenGl, Self::Auto]
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        {
            &[Self::Auto]
        }
    }

    pub fn parse(raw: &str) -> Self {
        let parsed = match raw.trim().to_ascii_lowercase().as_str() {
            "vk" | "vulkan" => Self::Vulkan,
            "dx12" | "directx12" | "d3d12" => Self::Dx12,
            "gl" | "opengl" => Self::OpenGl,
            "auto" | "primary" => Self::Auto,
            _ => Self::Vulkan,
        };
        let avail = Self::available();
        if avail.contains(&parsed) {
            parsed
        } else {
            avail[0]
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vulkan => "Vulkan",
            Self::Dx12 => "DX12",
            Self::OpenGl => "OpenGL",
            Self::Auto => "Auto",
        }
    }

    pub fn step(self, forward: bool) -> Self {
        let avail = Self::available();
        let idx = avail.iter().position(|&m| m == self).unwrap_or(0);
        let len = avail.len();
        let next = if forward {
            (idx + 1) % len
        } else {
            (idx + len - 1) % len
        };
        avail[next]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RenderEngineMode {
    #[default]
    Raster, // Future+ — raster forward+
    UltraPerformance, // Compatibility — najlżejszy
    Raytracing,       // Solari RT
    /// Legacy — stary Pathtracing jako osobny silnik, teraz Max preset = Pathtracing Overdrive.
    Pathtracing,
    /// Legacy Overdrive engine — teraz max preset Raytracingu (Pathtracing Overdrive), zostaje dla migracji starych save'ów.
    Overdrive,
}

impl RenderEngineMode {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "rtshadows" | "rt_shadows" | "shadows_rt" | "shadowsrt" | "shadows" => Self::Raster,
            // Nowe nazwy silników: Future+ i Compatibility
            "future" | "future+" | "futureplus" | "future_plus" | "raster" | "normal"
            | "normalny" => Self::Raster,
            "compatibility" | "compat" | "compat+" | "ultra" | "ultraperformance"
            | "ultra_performance" | "performance" | "fast" | "potato" => Self::UltraPerformance,
            "rt" | "raytracing" | "solari" | "solari_rt" => Self::Raytracing,
            "pt" | "pathtracing" | "path_tracing" | "solari_pt" => Self::Pathtracing,
            "overdrive"
            | "pt_overdrive"
            | "path_tracing_overdrive"
            | "overdrive_pt"
            | "cyberpunk" => Self::Overdrive,
            _ => Self::Raster,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Raster => "Raster",
            Self::UltraPerformance => "UltraPerformance",
            Self::Raytracing => "Raytracing",
            Self::Pathtracing => "Pathtracing",
            Self::Overdrive => "Overdrive",
        }
    }

    pub fn label_localized(self, lang: UiLanguage) -> &'static str {
        match self {
            // W UI mają być 3: Future+ / Compatibility / Solari RT
            Self::Raster => match lang {
                UiLanguage::En => "Future+",
                UiLanguage::Pl => "Future+",
            },
            Self::UltraPerformance => match lang {
                UiLanguage::En => "Compatibility",
                UiLanguage::Pl => "Compatibility",
            },
            Self::Raytracing => match lang {
                UiLanguage::En => "Solari RT",
                UiLanguage::Pl => "Solari RT",
            },
            Self::Pathtracing => match lang {
                UiLanguage::En => "Solari RT (Path Tracing)",
                UiLanguage::Pl => "Solari RT (Path Tracing)",
            },
            Self::Overdrive => match lang {
                UiLanguage::En => "Pathtracing Overdrive",
                UiLanguage::Pl => "Pathtracing Overdrive",
            },
        }
    }

    pub fn uses_raytracing(self) -> bool {
        matches!(self, Self::Raytracing | Self::Pathtracing | Self::Overdrive)
    }

    pub fn uses_solari_gi(self) -> bool {
        matches!(self, Self::Raytracing | Self::Pathtracing | Self::Overdrive)
    }

    pub fn step(self, forward: bool) -> Self {
        // UI: 3 silniki — Future+ / Compatibility / Solari RT (Overdrive jest presetem Max w Solari RT)
        const ALL: [RenderEngineMode; 3] = [
            RenderEngineMode::Raster,
            RenderEngineMode::UltraPerformance,
            RenderEngineMode::Raytracing,
        ];
        // Legacy Pathtracing/Overdrive traktujemy jako Solari RT w cyklu.
        let cur = match self {
            Self::Pathtracing | Self::Overdrive => Self::Raytracing,
            other => other,
        };
        let idx = ALL.iter().position(|&m| m == cur).unwrap_or(0);
        let len = ALL.len();
        let next = if forward {
            (idx + 1) % len
        } else {
            (idx + len - 1) % len
        };
        ALL[next]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum UiLanguage {
    #[default]
    En,
    Pl,
}

impl UiLanguage {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pl" | "polish" | "polski" => Self::Pl,
            _ => Self::En,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Pl => "pl",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Pl => "Polski",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::En => Self::Pl,
            Self::Pl => Self::En,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum ShaderEffect {
    Clouds = 0,
    Stars = 1,
    SkyLights = 2,
    CloudHaze = 3,
    Pbr = 4,
    NormalMaps = 5,
    AmbientOcclusion = 6,
    Environment = 7,
    WaterWaves = 8,
    WaterDisplacement = 9,
    WaterSsr = 10,
    Caustics = 11,
    Wind = 12,
    ColorGrade = 13,
    TorchGlow = 14,
    DistanceFog = 15,
    VolumetricFog = 16,
    SunShafts = 17,
    DepthOfField = 18,
    Underwater = 19,
    LensFlare = 20,
    Vignette = 21,
    WaterDepth = 22,
    TerrainVariation = 23,
    IceNormals = 24,
}

impl ShaderEffect {
    pub const ALL: [Self; 25] = [
        Self::Clouds,
        Self::Stars,
        Self::SkyLights,
        Self::CloudHaze,
        Self::Pbr,
        Self::NormalMaps,
        Self::AmbientOcclusion,
        Self::Environment,
        Self::WaterWaves,
        Self::WaterDisplacement,
        Self::WaterSsr,
        Self::Caustics,
        Self::Wind,
        Self::ColorGrade,
        Self::TorchGlow,
        Self::DistanceFog,
        Self::VolumetricFog,
        Self::SunShafts,
        Self::DepthOfField,
        Self::Underwater,
        Self::LensFlare,
        Self::Vignette,
        Self::WaterDepth,
        Self::TerrainVariation,
        Self::IceNormals,
    ];

    pub fn labels(self) -> (&'static str, &'static str) {
        match self {
            Self::Clouds => ("Volumetric clouds", "Chmury wolumetryczne"),
            Self::Stars => ("Star map", "Mapa gwiazd"),
            Self::SkyLights => ("Sun and moon", "Slonce i ksiezyc"),
            Self::CloudHaze => ("Cloud haze", "Mgla chmur"),
            Self::Pbr => ("PBR materials", "Materialy PBR"),
            Self::NormalMaps => ("Terrain normals", "Normalmapy terenu"),
            Self::AmbientOcclusion => ("Material AO", "AO materialow"),
            Self::Environment => ("Sky reflections", "Odbicia nieba"),
            Self::WaterWaves => ("Water normals", "Normalmapy wody"),
            Self::WaterDisplacement => ("Water displacement", "Geometria fal"),
            Self::WaterSsr => ("Water SSR", "Odbicia SSR wody"),
            Self::Caustics => ("Caustics", "Kaustyka"),
            Self::Wind => ("Vegetation wind", "Wiatr roslinnosci"),
            Self::ColorGrade => ("Color grading", "Korekcja kolorow"),
            Self::TorchGlow => ("Voxel torch glow", "Poswiata pochodni"),
            Self::DistanceFog => ("Distance fog", "Mgla dystansowa"),
            Self::VolumetricFog => ("Volumetric fog", "Mgla wolumetryczna"),
            Self::SunShafts => ("Sun / moon shafts", "Promienie slonca i ksiezyca"),
            Self::DepthOfField => ("Depth of field", "Glebia ostrosci"),
            Self::Underwater => ("Underwater tint and fog", "Mgla i kolor pod woda"),
            Self::LensFlare => ("Lens flare", "Flara obiektywu"),
            Self::Vignette => ("Vignette", "Winieta"),
            Self::WaterDepth => ("Water depth tint / opacity", "Kolor i krycie glebin"),
            Self::IceNormals => ("Ice normal maps", "Normalmapy lodu"),
            Self::TerrainVariation => ("Terrain color variation", "Zroznicowanie terenu"),
        }
    }

    pub const fn bit(self) -> u32 {
        1 << self as u32
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PostProcessPreset {
    #[default]
    Current,
    NoAa,
    Minimal,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RtTonemapper {
    Aces,
    #[default]
    AgX,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RtColorGrade {
    #[default]
    Neutral,
    Warm,
    Cool,
    Cinematic,
}

impl PostProcessPreset {
    pub fn step(self, forward: bool) -> Self {
        match (self, forward) {
            (Self::Current, true) | (Self::Minimal, false) => Self::NoAa,
            (Self::NoAa, true) | (Self::Current, false) => Self::Minimal,
            _ => Self::Current,
        }
    }

    pub fn camera_aa(self) -> bool {
        self == Self::Current
    }

    pub fn camera_cas(self) -> bool {
        self != Self::Minimal
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShadowBudget {
    #[default]
    Profile,
    Compact,
    Near,
}

impl ShadowBudget {
    pub fn step(self, forward: bool) -> Self {
        match (self, forward) {
            (Self::Profile, true) | (Self::Near, false) => Self::Compact,
            (Self::Compact, true) | (Self::Profile, false) => Self::Near,
            _ => Self::Profile,
        }
    }

    /// (Map edge, number of cascades, maximum view depth in blocks).
    pub fn layout(self, profile_size: usize) -> (usize, usize, f32) {
        match self {
            Self::Profile if profile_size <= 1024 => (profile_size, 2, 64.0),
            Self::Profile => (profile_size, 4, 110.0),
            Self::Compact => (profile_size.min(2048), 3, 72.0),
            Self::Near => (profile_size.min(1024), 2, 48.0),
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SolariQuality {
    /// Zero selects the renderer's preset rather than a fixed value.
    pub primary: u8,
    pub secondary: u8,
    pub bounces: u8,
    /// 0 = Auto, 1 = On, 2 = Off.
    pub restir: u8,
    /// 0 = Auto, 1 = Low, 2 = Medium, 3 = High, 4 = Ultra.
    pub world_cache: u8,
    /// 0 = Auto, otherwise GI ray distance in meters (48, 96, 144, 192).
    pub gi_distance: u8,
    #[serde(default = "default_true")]
    pub rt_shadows: bool,
    #[serde(default = "default_true")]
    pub rt_reflections: bool,
    #[serde(default = "default_true")]
    pub rt_colored_glass: bool,
    /// 0 = Auto, 1 = Temporal, 2 = Strong, 3 = Off.
    pub denoiser: u8,
    /// 0 = Custom/Auto, 1 = Lite, 2 = Balance, 3 = Max.
    pub preset: u8,
    /// Keep the Lite scene radius when individual quality options are edited.
    pub nearby_scene_only: Option<bool>,
}

impl Default for SolariQuality {
    fn default() -> Self {
        Self {
            primary: 0,
            secondary: 0,
            bounces: 0,
            restir: 0,
            world_cache: 0,
            gi_distance: 0,
            rt_shadows: true,
            rt_reflections: true,
            rt_colored_glass: true,
            denoiser: 0,
            preset: 0,
            nearby_scene_only: None,
        }
    }
}

impl SolariQuality {
    pub fn uses_nearby_scene(self) -> bool {
        self.nearby_scene_only.unwrap_or(self.preset == 1)
    }

    pub fn mark_custom(&mut self) {
        self.nearby_scene_only = Some(self.uses_nearby_scene());
        self.preset = 0;
    }

    pub const SAMPLES: [u8; 5] = [0, 1, 2, 4, 8];
    pub const BOUNCES: [u8; 7] = [0, 1, 2, 3, 4, 5, 7];
    pub const RESTIR: [u8; 3] = [0, 1, 2];
    pub const WORLD_CACHE: [u8; 6] = [0, 1, 2, 3, 4, 5];
    pub const GI_DISTANCE: [u8; 6] = [0, 48, 96, 144, 192, 255]; // 256m clamp do u8::MAX — praktycznie Overdrive 256m
    pub const DENOISER: [u8; 4] = [0, 1, 2, 3];

    pub fn apply_preset(&mut self, pathtracing: bool, preset: u8) {
        self.preset = preset;
        self.nearby_scene_only = Some(preset == 1);
        // Dla wybieralnego Raytracingu preset Max (3) to teraz „Path Tracing” jako wyznacznik mocy.
        // Dlatego (false,3) dostaje parametry dawnego (true,3): 8/8/5/192 — najcięższy.
        match (pathtracing, preset) {
            (false, 1) => {
                self.primary = 1;
                self.secondary = 1;
                self.bounces = 2;
                self.restir = 2;
                self.world_cache = 1;
                self.gi_distance = 48;
                self.denoiser = 0;
                self.rt_shadows = true;
                // Szkło: kolorowe szkło i odbicia RT domyślnie włączone nawet w Lite — szkło ma być farbowane kolorem obramówki i odbijać
                self.rt_reflections = true;
                self.rt_colored_glass = true;
            }
            // GI 1-2: GI działa (2 odbicia), Color Bleeding via world_cache Low, AO/Reflections/Caustics/Volumetria zależą od ShaderProfile
            // PT Max musi mieć wszystkie 7 elementów fotorealizmu — patrz audyt niżej
            (false, 2) => {
                self.primary = 2;
                self.secondary = 2;
                self.bounces = 3;
                self.restir = 1;
                self.world_cache = 2;
                self.gi_distance = 96;
                self.denoiser = 1;
                self.rt_shadows = true;
                self.rt_reflections = true;
                self.rt_colored_glass = true;
            }
            (false, 3) => {
                // Max preset = Pathtracing Overdrive — przebija Cyberpunka: 12 próbek, 7 odbić, cache 96k, 255m
                self.primary = 12;
                self.secondary = 8;
                self.bounces = 7;
                self.restir = 1;
                self.world_cache = 5;
                self.gi_distance = 255;
                self.denoiser = 1;
                self.rt_shadows = true;
                self.rt_reflections = true;
                self.rt_colored_glass = true;
            }
            (true, 1) => {
                self.primary = 2;
                self.secondary = 2;
                self.bounces = 3;
                self.restir = 1;
                self.world_cache = 2;
                self.gi_distance = 96;
                self.denoiser = 2;
                self.rt_shadows = true;
                self.rt_reflections = true;
                self.rt_colored_glass = true;
            }
            (true, 2) => {
                self.primary = 4;
                self.secondary = 4;
                self.bounces = 4;
                self.restir = 1;
                self.world_cache = 3;
                self.gi_distance = 144;
                self.denoiser = 1;
                self.rt_shadows = true;
                self.rt_reflections = true;
                self.rt_colored_glass = true;
            }
            (true, 3) => {
                // Legacy PT Max też jako Overdrive
                self.primary = 12;
                self.secondary = 8;
                self.bounces = 7;
                self.restir = 1;
                self.world_cache = 5;
                self.gi_distance = 255;
                self.denoiser = 1;
                self.rt_shadows = true;
                self.rt_reflections = true;
                self.rt_colored_glass = true;
            }
            _ => {
                self.preset = 0;
            }
        }
    }

    pub fn step(value: &mut u8, choices: &[u8], forward: bool) {
        let index = choices.iter().position(|&n| n == *value).unwrap_or(0);
        let step = if forward { 1 } else { choices.len() - 1 };
        *value = choices[(index + step) % choices.len()];
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameSettings {
    pub render_distance: u8,
    /// Full-detail radius in chunks; zero disables terrain mesh LOD.
    pub terrain_detail_distance: u8,
    pub fov: f32,
    pub day_speed: f32,
    pub creative: bool,
    pub drop_rate: f32,
    pub muted: bool,
    pub master_volume: f32,
    pub music_volume: f32,
    pub sfx_volume: f32,
    pub ambient_volume: f32,
    pub music_enabled: bool,
    pub music_album: String,
    pub resource_pack: Option<String>,
    pub selected_pack: Option<String>,
    pub shaders_enabled: bool,
    pub shader_effects: u32,
    pub sunshafts_power: u8,
    pub sunshafts_samples: u8,
    pub sunshafts_blur: u8,
    pub cloud_voronoi: u8,
    pub cloud_perlin: u8,
    pub cloud_density: u8,
    pub cloud_density_threshold: u8,
    /// Render a simple blocky 2D cloud layer instead of volumetric clouds.
    pub classic_clouds: bool,
    /// Dedicated volumetric cloud settings used only by the Solari RT renderer.
    pub rt_clouds_enabled: bool,
    pub rt_cloud_base: u16,
    pub rt_cloud_top: u16,
    pub rt_cloud_density: u8,
    pub rt_cloud_wind_speed: u8,
    pub rt_cloud_shadow_strength: u8,
    pub rt_cloud_steps: u8,
    /// Dedicated Solari RT display transform and camera effects.
    pub rt_fx_tonemapper: RtTonemapper,
    pub rt_fx_bloom_enabled: bool,
    pub rt_fx_bloom_strength: u8,
    pub rt_fx_dof_enabled: bool,
    pub rt_fx_focus_distance: u8,
    pub rt_fx_color_grade: RtColorGrade,
    /// Rain particle density as a percentage of the default amount; 0 disables visible rain.
    pub rain_density: u8,
    /// Maximum storm cloud darkening at full rain intensity, in percent.
    pub storm_darkening: u8,
    pub caustics_threshold: u8,
    pub caustics_brightness: u8,
    pub caustics_speed: u16,
    pub shader_profile: String,
    pub shader_profile_custom: bool,
    pub gui_scale_step: u8,
    pub solari_rt: SolariQuality,
    pub solari_pt: SolariQuality,
    pub pbr_format: String,
    /// "smaa", "taa" (Solari only), or "off"; applied at startup.
    pub anti_aliasing: String,
    pub post_process_preset: PostProcessPreset,
    pub shadow_budget: ShadowBudget,
    /// Opt into the baked-light voxel shader in Raster; mandatory in Compatibility Mode.
    pub lightweight_terrain: bool,
    pub cas_strength: f32,
    pub bsl_exposure: f32,
    pub gamma: f32,
    pub ambient_light: f32,
    pub shadows_enabled: bool,
    pub bloom_enabled: bool,
    pub saturation: f32,
    /// Target FPS cap ("60", "75", "90", "120", "144", "165", "240", "VSync", "Unlimited").
    pub frame_limit: String,
    pub window_width: u32,
    pub window_height: u32,
    pub fullscreen: bool,
    /// Spatial EASU+RCAS upscaling preset ("Off", "UltraQuality", "Quality", "Balanced", "Performance").
    pub fsr_mode: String,
    /// Wersja algorytmu PalmBeachFSR ("1", "2", "3", "4"); patrz `FsrVersion`.
    pub fsr_version: String,
    /// Per-pixel camera motion blur preset ("Off", "Low", "Medium", "High").
    pub motion_blur: String,
    /// AMD Radeon Anti-Lag mode via `VK_AMD_anti_lag` ("Driver", "On", "Off").
    pub anti_lag: String,
    /// Graphics backend preference ("Vulkan", "DX12", "OpenGL", "Auto"); applied on restart.
    pub graphics_api: String,
    /// Render engine ("Raster", "UltraPerformance", "Raytracing", or "Pathtracing").
    pub render_engine: String,
    /// UI language ("en" or "pl").
    pub language: String,
    /// Chunk meshing worker threads ("0" = auto: logical CPUs minus 2, clamped 1..=32). Applied at startup.
    pub chunk_threads: u8,
    /// Pause mesh-rebuild dispatch while chunks are still streaming in (Sodium-style
    /// "Always Defer Chunk Updates"): fewer rebuild storms while moving.
    pub defer_chunk_updates: bool,
    pub chunk_update_limit: u8,
    pub object_shadow_distance: u8,
    pub object_lod_distance: u8,
}

impl Default for GameSettings {
    fn default() -> Self {
        Self {
            render_distance: 12,
            terrain_detail_distance: 0,
            fov: 75.0,
            day_speed: 1.0,
            creative: false,
            drop_rate: 1.0,
            muted: false,
            master_volume: 1.0,
            music_volume: 0.7,
            sfx_volume: 1.0,
            ambient_volume: 1.0,
            music_enabled: true,
            music_album: "All".into(),
            resource_pack: Some("resourcepacks".into()),
            selected_pack: Some("Faithful 64x - Release 15.zip".into()),
            shaders_enabled: true,
            shader_effects: u32::MAX & !ShaderEffect::DepthOfField.bit(),
            sunshafts_power: 1,
            sunshafts_samples: 8,
            sunshafts_blur: 2,
            cloud_voronoi: 28,
            cloud_perlin: 28,
            cloud_density: 75,
            cloud_density_threshold: 55,
            classic_clouds: false,
            rt_clouds_enabled: true,
            rt_cloud_base: 220,
            rt_cloud_top: 300,
            rt_cloud_density: 75,
            rt_cloud_wind_speed: 70,
            rt_cloud_shadow_strength: 55,
            rt_cloud_steps: 24,
            rt_fx_tonemapper: RtTonemapper::AgX,
            rt_fx_bloom_enabled: true,
            rt_fx_bloom_strength: 5,
            rt_fx_dof_enabled: false,
            rt_fx_focus_distance: 24,
            rt_fx_color_grade: RtColorGrade::Neutral,
            rain_density: 175,
            storm_darkening: 85,
            caustics_threshold: 40,
            caustics_brightness: 48,
            caustics_speed: 200,
            shader_profile: "High".into(),
            shader_profile_custom: false,
            gui_scale_step: 0,
            solari_rt: SolariQuality::default(),
            solari_pt: SolariQuality::default(),
            pbr_format: "Auto".into(),
            anti_aliasing: "smaa".into(),
            post_process_preset: PostProcessPreset::Current,
            shadow_budget: ShadowBudget::Profile,
            lightweight_terrain: false,
            cas_strength: 0.3,
            bsl_exposure: 0.0,
            gamma: 1.0,
            ambient_light: 1.0,
            shadows_enabled: true,
            bloom_enabled: true,
            saturation: 1.0,
            frame_limit: "VSync".into(),
            window_width: 1280,
            window_height: 720,
            fullscreen: false,
            fsr_mode: "Off".into(),
            fsr_version: "2".into(),
            motion_blur: "Off".into(),
            anti_lag: "Driver".into(),
            graphics_api: GraphicsApi::available()[0].as_str().into(),
            render_engine: "Raster".into(),
            language: "en".into(),
            chunk_threads: 0,
            defer_chunk_updates: true,
            chunk_update_limit: 2,
            object_shadow_distance: 48,
            object_lod_distance: 72,
        }
    }
}

impl GameSettings {
    pub const CHUNK_UPDATE_LIMITS: [u8; 5] = [1, 2, 4, 6, 8];
    pub const OBJECT_SHADOW_DISTANCES: [u8; 5] = [0, 24, 48, 72, 96];
    pub const OBJECT_LOD_DISTANCES: [u8; 5] = [24, 48, 72, 96, 0];

    pub fn chunk_update_caps(&self) -> (usize, usize, usize) {
        match self.chunk_update_limit {
            1 => (1, 2, 6),
            2 => (2, 3, 10),
            4 => (4, 5, 14),
            6 => (6, 8, 18),
            8 => (8, 10, 24),
            _ => (2, 3, 10),
        }
    }

    pub fn terrain_lod_radius(&self) -> Option<i32> {
        let render = self.render_distance.clamp(2, 32);
        let detail = self.terrain_detail_distance.clamp(2, 32);
        (self.terrain_detail_distance != 0 && detail < render).then_some(i32::from(detail))
    }

    /// Ignore reserved bits written by older settings files.
    pub fn active_shader_effects(&self) -> u32 {
        if self.shaders_enabled {
            // Compatibility and Solari RT modes do not run the raster shader stack.
            // Keep saved shader settings intact so they resume in Raster.
            if self.render_engine_mode() == RenderEngineMode::UltraPerformance
                || self.render_engine_mode().uses_raytracing()
            {
                return 0;
            }
            let mask = self.shader_effects & ((1 << ShaderEffect::ALL.len()) - 1);
            if self.sunshafts_multiplier() > 0.0 {
                mask
            } else {
                mask & !ShaderEffect::SunShafts.bit()
            }
        } else {
            0
        }
    }

    pub const SHAFT_SAMPLE_OPTIONS: [u8; 6] = [4, 8, 12, 16, 24, 32];

    pub fn sunshafts_level(&self) -> u8 {
        if self.shader_effects & ShaderEffect::SunShafts.bit() == 0 {
            0
        } else {
            self.sunshafts_power.min(6)
        }
    }

    pub fn sunshafts_multiplier(&self) -> f32 {
        f32::from(self.sunshafts_level())
    }

    pub fn shader_effect(&self, effect: ShaderEffect) -> bool {
        if self.render_engine_mode() == RenderEngineMode::UltraPerformance
            || self.render_engine_mode().uses_raytracing()
        {
            return false;
        }
        if effect == ShaderEffect::SunShafts {
            self.sunshafts_level() != 0
        } else {
            self.shader_effects & effect.bit() != 0
        }
    }

    pub fn load_or_default(p: impl AsRef<Path>) -> Self {
        let mut settings = fs::read_to_string(p)
            .ok()
            .and_then(|s| serde_json::from_str::<Self>(&s).ok())
            .unwrap_or_else(|| Self {
                shaders_enabled: false,
                lightweight_terrain: true,
                shadows_enabled: false,
                bloom_enabled: false,
                post_process_preset: PostProcessPreset::Minimal,
                rt_clouds_enabled: false,
                rt_fx_bloom_enabled: false,
                solari_rt: {
                    let mut quality = SolariQuality::default();
                    quality.apply_preset(false, 1);
                    quality
                },
                ..Self::default()
            });
        settings.render_distance = settings.render_distance.clamp(2, 32);
        settings.terrain_detail_distance = match settings.terrain_detail_distance {
            0 => 0,
            distance => distance.clamp(2, 32),
        };
        settings.rt_cloud_base = settings.rt_cloud_base.clamp(120, 260);
        settings.rt_cloud_top = settings
            .rt_cloud_top
            .clamp(settings.rt_cloud_base.saturating_add(16), 320);
        settings.rt_cloud_density = settings.rt_cloud_density.clamp(25, 200);
        settings.rt_cloud_wind_speed = settings.rt_cloud_wind_speed.min(200);
        settings.rt_cloud_shadow_strength = settings.rt_cloud_shadow_strength.min(100);
        settings.rt_cloud_steps = match settings.rt_cloud_steps {
            8 | 12 | 16 | 24 | 32 | 48 => settings.rt_cloud_steps,
            _ => 24,
        };
        settings.rt_fx_bloom_strength = match settings.rt_fx_bloom_strength {
            3 | 5 | 8 | 12 => settings.rt_fx_bloom_strength,
            value if value < 4 => 3,
            value if value < 7 => 5,
            value if value < 10 => 8,
            _ => 12,
        };
        settings.rt_fx_focus_distance = match settings.rt_fx_focus_distance {
            8 | 12 | 16 | 24 | 32 | 48 | 64 => settings.rt_fx_focus_distance,
            value if value < 10 => 8,
            value if value < 14 => 12,
            value if value < 20 => 16,
            value if value < 28 => 24,
            value if value < 40 => 32,
            value if value < 56 => 48,
            _ => 64,
        };
        if settings.shader_effects == u32::MAX {
            settings.shader_effects &= !ShaderEffect::DepthOfField.bit();
        }
        if settings.resource_pack.is_none() {
            settings.resource_pack = Some("resourcepacks".into());
        }
        if settings.selected_pack.is_none() {
            settings.selected_pack = Some("Faithful 64x - Release 15.zip".into());
        }
        if !settings.gamma.is_finite() || settings.gamma <= 0.0 {
            settings.gamma = 1.0;
        }
        if !settings.ambient_light.is_finite() {
            settings.ambient_light = 1.0;
        } else {
            settings.ambient_light = settings.ambient_light.clamp(0.0, 2.0);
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
        settings.master_volume = sanitize_volume(settings.master_volume, 1.0);
        settings.music_volume = sanitize_volume(settings.music_volume, 0.7);
        settings.sfx_volume = sanitize_volume(settings.sfx_volume, 1.0);
        settings.ambient_volume = sanitize_volume(settings.ambient_volume, 1.0);
        if settings.music_album.trim().is_empty() {
            settings.music_album = "All".into();
        }
        settings.window_width = settings.window_width.clamp(640, 7680);
        settings.window_height = settings.window_height.clamp(480, 4320);
        settings.frame_limit = match settings.frame_limit_mode() {
            FrameLimit::Fps(fps) => fps.to_string(),
            FrameLimit::VSync => "VSync".into(),
            FrameLimit::Unlimited => "Unlimited".into(),
        };
        settings.fsr_mode = FsrMode::parse(&settings.fsr_mode).as_str().into();
        settings.fsr_version = FsrVersion::parse(&settings.fsr_version).as_str().into();
        settings.motion_blur = MotionBlurMode::parse(&settings.motion_blur).as_str().into();
        settings.anti_lag = AntiLagMode::parse(&settings.anti_lag).as_str().into();
        settings.graphics_api = GraphicsApi::parse(&settings.graphics_api).as_str().into();
        // Migracja: stary Pathtracing/Overdrive — staje się Raytracing + preset Max (Path Tracing jako wyznacznik mocy)
        let parsed_engine = RenderEngineMode::parse(&settings.render_engine);
        if parsed_engine == RenderEngineMode::Pathtracing
            || parsed_engine == RenderEngineMode::Overdrive
        {
            settings.render_engine = RenderEngineMode::Raytracing.as_str().into();
            // Jeśli użytkownik miał PT jako silnik, przenieś jego jakość PT na RT jako Max, jeśli RT było domyślne
            if settings.solari_rt.preset == 0 && settings.solari_pt.preset != 0 {
                settings.solari_rt = settings.solari_pt;
            } else if settings.solari_rt.preset == 0 {
                settings.solari_rt.apply_preset(false, 3);
            }
        } else {
            settings.render_engine = parsed_engine.as_str().into();
        }
        if let Ok(v) = std::env::var("VOXEL_RT") {
            match v.trim().to_ascii_lowercase().as_str() {
                "1" | "true" | "yes" | "on" | "rt" => {
                    settings.render_engine = RenderEngineMode::Raytracing.as_str().into();
                }
                "pt" | "pathtracing" => {
                    // Legacy PT alias — mapuj na Raytracing + Max (=PT)
                    settings.render_engine = RenderEngineMode::Raytracing.as_str().into();
                    settings.solari_rt.apply_preset(false, 3);
                }
                "shadows" | "rtshadows" => {
                    // Legacy hybrid-RT mode is gone; "rtshadows" now enables
                    // the remaining hardware-RT engine (Solari RT).
                    settings.render_engine = RenderEngineMode::Raytracing.as_str().into();
                }
                _ => {}
            }
        }
        settings.language = UiLanguage::parse(&settings.language).as_str().into();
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
            .unwrap_or_else(|| if forward { len - 1 } else { 0 });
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

    pub fn fsr_version_enum(&self) -> FsrVersion {
        FsrVersion::parse(&self.fsr_version)
    }

    pub fn step_fsr_version(&mut self, forward: bool) {
        self.fsr_version = self.fsr_version_enum().step(forward).as_str().into();
    }

    pub fn motion_blur_mode(&self) -> MotionBlurMode {
        MotionBlurMode::parse(&self.motion_blur)
    }

    pub fn step_motion_blur(&mut self, forward: bool) {
        self.motion_blur = self.motion_blur_mode().step(forward).as_str().into();
    }

    pub fn anti_lag_mode(&self) -> AntiLagMode {
        AntiLagMode::parse(&self.anti_lag)
    }

    pub fn step_anti_lag(&mut self, forward: bool) {
        self.anti_lag = self.anti_lag_mode().step(forward).as_str().into();
    }

    pub fn graphics_api_enum(&self) -> GraphicsApi {
        GraphicsApi::parse(&self.graphics_api)
    }

    pub fn step_graphics_api(&mut self, forward: bool) {
        self.graphics_api = self.graphics_api_enum().step(forward).as_str().into();
    }

    pub fn render_engine_mode(&self) -> RenderEngineMode {
        if crate::render_engine::compatibility_backend() {
            RenderEngineMode::UltraPerformance
        } else {
            RenderEngineMode::parse(&self.render_engine)
        }
    }

    pub fn step_render_engine(&mut self, forward: bool) {
        let prev = self.render_engine_mode();
        let next = prev.step(forward);
        self.render_engine = next.as_str().into();
        // Rendering mode and upscaling are independent user choices. Preserve
        // Off as well as an explicit preset, including when leaving RT.
    }

    pub fn solari_quality(&self, mode: RenderEngineMode) -> SolariQuality {
        if mode == RenderEngineMode::Pathtracing || mode == RenderEngineMode::Overdrive {
            self.solari_pt
        } else {
            self.solari_rt
        }
    }

    pub fn solari_quality_mut(&mut self) -> &mut SolariQuality {
        if self.render_engine_mode() == RenderEngineMode::Pathtracing
            || self.render_engine_mode() == RenderEngineMode::Overdrive
        {
            &mut self.solari_pt
        } else {
            &mut self.solari_rt
        }
    }

    pub fn solari_overdrive_quality(&self) -> SolariQuality {
        // Overdrive = solari_pt zapisany jako osobny profil żeby nie mieszać z RT Balance
        self.solari_pt
    }

    pub fn any_rt_requested(&self) -> bool {
        self.render_engine_mode().uses_raytracing()
    }

    pub fn ui_language(&self) -> UiLanguage {
        UiLanguage::parse(&self.language)
    }

    pub fn toggle_language(&mut self) {
        self.language = self.ui_language().toggle().as_str().into();
    }

    pub fn step_volume(current: f32, forward: bool) -> f32 {
        let cur_idx = if current.is_finite() {
            (current.clamp(0.0, 1.0) * 10.0).round() as usize
        } else {
            10
        }
        .min(10);
        let next_idx = if forward {
            (cur_idx + 1) % 11
        } else {
            (cur_idx + 10) % 11
        };
        (next_idx as f32) * 0.1
    }

    pub fn step_gamma(&mut self, forward: bool) {
        const PRESETS: &[f32] = &[0.6, 0.8, 1.0, 1.2, 1.4, 1.6];
        let idx = PRESETS
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                (*a - self.gamma)
                    .abs()
                    .partial_cmp(&(*b - self.gamma).abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(i, _)| i)
            .unwrap_or(2);
        let len = PRESETS.len();
        let next = if forward {
            (idx + 1) % len
        } else {
            (idx + len - 1) % len
        };
        self.gamma = PRESETS[next];
    }

    pub fn step_ambient_light(&mut self, forward: bool) {
        const PRESETS: &[f32] = &[0.0, 0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];
        let idx = PRESETS
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                (*a - self.ambient_light)
                    .abs()
                    .partial_cmp(&(*b - self.ambient_light).abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(i, _)| i)
            .unwrap_or(4);
        let len = PRESETS.len();
        let next = if forward {
            (idx + 1) % len
        } else {
            (idx + len - 1) % len
        };
        self.ambient_light = PRESETS[next];
    }

    pub fn step_music_album(&mut self, albums: &[String], forward: bool) {
        let mut options = Vec::with_capacity(albums.len() + 1);
        options.push("All".to_string());
        for a in albums {
            if !a.eq_ignore_ascii_case("All") && !options.iter().any(|x| x == a) {
                options.push(a.clone());
            }
        }
        if options.len() <= 1 {
            self.music_album = "All".into();
            return;
        }
        let idx = options
            .iter()
            .position(|x| x.eq_ignore_ascii_case(&self.music_album))
            .unwrap_or(0);
        let len = options.len();
        let next = if forward {
            (idx + 1) % len
        } else {
            (idx + len - 1) % len
        };
        self.music_album = options[next].clone();
    }

    /// Chunk-thread presets: 0 = auto (logical CPUs minus 2, clamped 1..=32). Applied at startup.
    pub const CHUNK_THREAD_PRESETS: &[u8] = &[0, 1, 2, 4, 6, 8, 12, 16, 24, 32];

    pub fn step_chunk_threads(&mut self, forward: bool) {
        let presets = Self::CHUNK_THREAD_PRESETS;
        let idx = presets
            .iter()
            .position(|&n| n == self.chunk_threads)
            .unwrap_or(0);
        let len = presets.len();
        let next = if forward {
            (idx + 1) % len
        } else {
            (idx + len - 1) % len
        };
        self.chunk_threads = presets[next];
    }
}

fn sanitize_volume(val: f32, default: f32) -> f32 {
    if val.is_finite() {
        val.clamp(0.0, 1.0)
    } else {
        default
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classic_clouds_persist_and_old_settings_default_to_volumetric() {
        let mut settings: GameSettings = serde_json::from_str("{}").unwrap();
        assert!(!settings.classic_clouds);
        settings.classic_clouds = true;
        let saved = serde_json::to_string(&settings).unwrap();
        assert!(serde_json::from_str::<GameSettings>(&saved).unwrap().classic_clouds);
    }

    #[test]
    fn fresh_settings_start_with_lightweight_raster_and_solari() {
        let absent = std::env::temp_dir().join(format!(
            "pbc-fresh-settings-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let settings = GameSettings::load_or_default(absent);
        assert_eq!(settings.render_engine_mode(), RenderEngineMode::Raster);
        assert!(settings.lightweight_terrain);
        assert_eq!(settings.active_shader_effects(), 0);
        assert_eq!(settings.post_process_preset, PostProcessPreset::Minimal);
        assert_eq!(settings.solari_rt.preset, 1);
        assert_eq!(settings.solari_rt.restir, 2);
        let mut quality = settings.solari_rt;
        quality.mark_custom();
        assert!(quality.uses_nearby_scene());
        quality.apply_preset(false, 2);
        assert!(!quality.uses_nearby_scene());
    }

    #[test]
    fn old_settings_keep_existing_render_quality_and_post_effects() {
        let settings: GameSettings =
            serde_json::from_str(r#"{"render_engine":"UltraPerformance"}"#).unwrap();
        assert!(!settings.lightweight_terrain);
        assert_eq!(settings.shadow_budget, ShadowBudget::Profile);
        assert_eq!(settings.post_process_preset, PostProcessPreset::Current);
        assert!(settings.post_process_preset.camera_aa());
        assert!(settings.post_process_preset.camera_cas());
    }

    #[test]
    fn render_tuning_cycles_in_both_directions() {
        assert_eq!(
            PostProcessPreset::Current.step(true),
            PostProcessPreset::NoAa
        );
        assert!(!PostProcessPreset::NoAa.camera_aa());
        assert!(PostProcessPreset::NoAa.camera_cas());
        assert_eq!(
            PostProcessPreset::Current.step(false),
            PostProcessPreset::Minimal
        );
        assert!(!PostProcessPreset::Minimal.camera_cas());

        assert_eq!(ShadowBudget::Profile.step(true), ShadowBudget::Compact);
        assert_eq!(ShadowBudget::Near.step(true), ShadowBudget::Profile);
        assert_eq!(ShadowBudget::Profile.step(false), ShadowBudget::Near);
        assert_eq!(ShadowBudget::Profile.layout(4096), (4096, 4, 110.0));
        assert_eq!(ShadowBudget::Compact.layout(4096), (2048, 3, 72.0));
        assert_eq!(ShadowBudget::Near.layout(4096), (1024, 2, 48.0));
    }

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
        assert_eq!(s.fsr_mode_enum(), FsrMode::NativeAa);
        assert!((s.fsr_mode_enum().scale() - 1.0).abs() < 1e-6);
        s.step_fsr_mode(true);
        assert_eq!(s.fsr_mode_enum(), FsrMode::UltraQuality);
        assert!((s.fsr_mode_enum().scale() - 0.77).abs() < 1e-6);
        // Pełny cykl presetów dociera do Ultra Performance (33%) i wraca do Off.
        for _ in 0..4 {
            s.step_fsr_mode(true);
        }
        assert_eq!(s.fsr_mode_enum(), FsrMode::UltraPerformance);
        assert!((s.fsr_mode_enum().scale() - 0.33).abs() < 1e-6);
        s.step_fsr_mode(true);
        assert_eq!(s.fsr_mode_enum(), FsrMode::Off);
        // Parsowanie Native AA z różnych aliasów
        assert_eq!(FsrMode::parse("native"), FsrMode::NativeAa);
        assert_eq!(FsrMode::parse("NativeAA"), FsrMode::NativeAa);
        assert_eq!(FsrMode::parse("naa"), FsrMode::NativeAa);
    }

    #[test]
    fn fsr_version_cycles_and_maps_providers() {
        let mut s = GameSettings::default();
        assert_eq!(s.fsr_version_enum(), FsrVersion::V2);
        assert_eq!(s.fsr_version_enum().ffx_provider(), Some("2.3.4"));
        s.step_fsr_version(true);
        assert_eq!(s.fsr_version_enum(), FsrVersion::V3);
        assert_eq!(s.fsr_version_enum().ffx_provider(), Some("3.1.6"));
        assert_eq!(s.fsr_version_enum().refine_taps(), 5);
        s.step_fsr_version(true);
        assert_eq!(s.fsr_version_enum(), FsrVersion::V4);
        assert_eq!(s.fsr_version_enum().ffx_provider(), Some("4.1.2"));
        assert_eq!(s.fsr_version_enum().refine_taps(), 9);
        s.step_fsr_version(true);
        assert_eq!(s.fsr_version_enum(), FsrVersion::V1);
        assert_eq!(s.fsr_version_enum().ffx_provider(), None);
        assert_eq!(s.fsr_version_enum().spatial_mode(), 0);
        // Zapis/odczyt: stare pliki bez pola i wpisy "fsr3" parsują się poprawnie.
        assert_eq!(FsrVersion::parse("fsr3"), FsrVersion::V3);
        assert_eq!(FsrVersion::parse("4"), FsrVersion::V4);
        assert_eq!(FsrVersion::parse(""), FsrVersion::V2);
    }

    #[test]
    fn engine_switches_preserve_explicit_upscaling_choice() {
        for mode in [FsrMode::Off, FsrMode::NativeAa, FsrMode::Quality] {
            let mut settings = GameSettings::default();
            settings.fsr_mode = mode.as_str().into();
            for _ in 0..8 {
                settings.step_render_engine(true);
                assert_eq!(settings.fsr_mode_enum(), mode);
            }
        }
    }

    #[test]
    fn motion_blur_engine_api_and_language_cycle() {
        let mut s = GameSettings::default();
        assert_eq!(s.motion_blur_mode(), MotionBlurMode::Off);
        s.step_motion_blur(true);
        assert_eq!(s.motion_blur_mode(), MotionBlurMode::Low);
        assert_eq!(s.fsr_mode_enum(), FsrMode::Off);
        s.step_render_engine(true);
        assert_eq!(s.render_engine_mode(), RenderEngineMode::UltraPerformance);
        s.step_render_engine(true);
        assert_eq!(s.render_engine_mode(), RenderEngineMode::Raytracing);
        // Entering RT must not silently enable upscaling.
        assert_eq!(s.fsr_mode_enum(), FsrMode::Off);
        // Pathtracing Overdrive is a preset within Solari RT.
        s.step_render_engine(true);
        assert_eq!(s.render_engine_mode(), RenderEngineMode::Raster);

        s.toggle_language();
        assert_eq!(s.ui_language(), UiLanguage::Pl);
        s.step_graphics_api(true);
        assert!(!s.graphics_api.is_empty());
    }

    #[test]
    fn audio_settings_and_gamma_cycle() {
        assert!((GameSettings::step_volume(1.0, true) - 0.0).abs() < 1e-5);
        assert!((GameSettings::step_volume(0.0, false) - 1.0).abs() < 1e-5);
        assert!((GameSettings::step_volume(0.7, true) - 0.8).abs() < 1e-5);

        let mut s = GameSettings::default();
        s.step_gamma(true);
        assert!((s.gamma - 1.2).abs() < 1e-5);
        s.step_ambient_light(true);
        assert!((s.ambient_light - 1.25).abs() < 1e-5);
        s.step_ambient_light(false);
        assert!((s.ambient_light - 1.0).abs() < 1e-5);
        let albums = vec!["VolumeAlpha".to_string(), "Nether".to_string()];
        s.step_music_album(&albums, true);
        assert_eq!(s.music_album, "VolumeAlpha");
        s.step_music_album(&albums, true);
        assert_eq!(s.music_album, "Nether");
        s.step_music_album(&albums, true);
        assert_eq!(s.music_album, "All");
    }

    #[test]
    fn anti_lag_mode_cycles_and_maps_vk_enum() {
        let mut s = GameSettings::default();
        assert_eq!(s.anti_lag_mode(), AntiLagMode::Driver);
        assert_eq!(s.anti_lag_mode().vk_mode(), 0);
        s.step_anti_lag(true);
        assert_eq!(s.anti_lag_mode(), AntiLagMode::On);
        assert_eq!(s.anti_lag_mode().vk_mode(), 1);
        s.step_anti_lag(true);
        assert_eq!(s.anti_lag_mode(), AntiLagMode::Off);
        assert_eq!(s.anti_lag_mode().vk_mode(), 2);
        s.step_anti_lag(true);
        assert_eq!(s.anti_lag_mode(), AntiLagMode::Driver);
    }
}

// fix: u8 overflow guard 2026-12-01 — GI_DISTANCE 255 verified
