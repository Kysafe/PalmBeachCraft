use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, ShaderType};
use bevy::shader::ShaderRef;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};
use zip::ZipArchive;

pub type VoxelMaterial = ExtendedMaterial<StandardMaterial, VoxelShaderExtension>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderProfile {
    Low,
    Medium,
    High,
    Ultra,
}

impl ShaderProfile {
    pub fn from_str(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "low" | "potato" | "verylow" => Self::Low,
            "medium" => Self::Medium,
            "ultra" | "veryhigh" | "complementary" => Self::Ultra,
            _ => Self::High,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
            Self::Ultra => "Ultra",
        }
    }

    pub fn next(&self) -> Self {
        match self {
            Self::Low => Self::Medium,
            Self::Medium => Self::High,
            Self::High => Self::Ultra,
            Self::Ultra => Self::Low,
        }
    }

    /// Presets own shader switches; manually changing a switch or related
    /// tuning keeps this quality tier but marks the selection as Custom.
    pub fn apply_to(self, settings: &mut crate::settings::GameSettings) {
        use crate::settings::{GameSettings, PostProcessPreset, ShaderEffect as E, ShadowBudget};
        let base = GameSettings::default();
        settings.shader_profile = self.as_str().into();
        settings.shader_profile_custom = false;
        let disabled: &[E] = match self {
            Self::Low => &[E::Clouds, E::CloudHaze, E::Pbr, E::NormalMaps, E::IceNormals,
                E::AmbientOcclusion, E::WaterSsr, E::Caustics, E::WaterDisplacement,
                E::VolumetricFog, E::SunShafts, E::DepthOfField, E::LensFlare],
            Self::Medium => &[E::Clouds, E::CloudHaze, E::WaterSsr, E::VolumetricFog,
                E::SunShafts, E::DepthOfField],
            Self::High => &[E::DepthOfField],
            Self::Ultra => &[],
        };
        settings.shader_effects = E::ALL.iter().copied()
            .filter(|e| !disabled.contains(e)).fold(0, |mask, e| mask | e.bit());
        settings.post_process_preset = match self {
            Self::Low => PostProcessPreset::Minimal,
            Self::Medium => PostProcessPreset::NoAa,
            _ => PostProcessPreset::Current,
        };
        settings.shadow_budget = match self {
            Self::Low => ShadowBudget::Near,
            Self::Medium => ShadowBudget::Compact,
            _ => ShadowBudget::Profile,
        };
        settings.shadows_enabled = self != Self::Low;
        settings.bloom_enabled = self != Self::Low;
        settings.ambient_light = base.ambient_light;
        settings.cloud_voronoi = base.cloud_voronoi;
        settings.cloud_perlin = base.cloud_perlin;
        settings.cloud_density = base.cloud_density;
        settings.cloud_density_threshold = base.cloud_density_threshold;
        settings.caustics_threshold = base.caustics_threshold;
        settings.caustics_brightness = base.caustics_brightness;
        settings.caustics_speed = base.caustics_speed;
        settings.sunshafts_power = base.sunshafts_power;
        settings.sunshafts_samples = base.sunshafts_samples;
        settings.sunshafts_blur = base.sunshafts_blur;
    }

    /// Returns:
    /// (water_wave_strength, warmth, saturation, shadow_boost, bloom_intensity)
    pub fn params(&self) -> (f32, f32, f32, f32, f32) {
        match self {
            Self::Low => (0.12, 0.20, 1.02, 0.02, 0.04),
            Self::Medium => (0.22, 0.30, 1.05, 0.04, 0.07),
            Self::High => (0.30, 0.42, 1.08, 0.06, 0.09),
            Self::Ultra => (0.38, 0.52, 1.10, 0.08, 0.11),
        }
    }

    /// Extended parameters for the VoxelShaderUniform fields.
    /// Returns: (ao_strength, hemisphere_intensity, fog_density, profile_level)
    pub fn extended_params(&self) -> (f32, f32, f32, u32) {
        match self {
            Self::Low => (0.60, 0.12, 0.6, 0),
            Self::Medium => (0.75, 0.18, 0.8, 1),
            Self::High => (0.85, 0.24, 1.0, 2),
            Self::Ultra => (1.00, 0.30, 1.0, 3),
        }
    }

    pub fn use_ssao(&self) -> bool {
        matches!(self, Self::High | Self::Ultra)
    }

    pub fn use_volumetric_fog(&self) -> bool {
        matches!(self, Self::High | Self::Ultra)
    }

    pub fn use_dof(&self) -> bool {
        matches!(self, Self::Ultra)
    }

    pub fn shadow_map_size(&self) -> usize {
        match self {
            Self::Low => 1024,
            Self::Medium => 2048,
            Self::High => 2048,
            Self::Ultra => 4096,
        }
    }
}

#[cfg(test)]
#[test]
fn voxel_normal_maps_do_not_change_the_shadow_bias_normal() {
    let shader = include_str!("../assets/shaders/voxel_shader.wesl");
    assert!(!shader.contains("pbr_input.world_normal ="));
    assert!(shader.contains("pbr_input.N = bumped;"));
}

#[cfg(test)]
#[test]
fn selecting_a_shader_preset_restores_managed_tuning_and_clears_custom() {
    use crate::settings::{GameSettings, ShaderEffect, ShadowBudget};
    let mut settings = GameSettings { shader_profile_custom: true, cloud_density: 200, ..Default::default() };
    ShaderProfile::Low.apply_to(&mut settings);
    assert!(!settings.shader_profile_custom);
    assert_eq!(settings.shader_profile, "Low");
    assert_eq!(settings.cloud_density, GameSettings::default().cloud_density);
    assert_eq!(settings.shadow_budget, ShadowBudget::Near);
    assert_eq!(settings.shader_effects & ShaderEffect::Clouds.bit(), 0);
    ShaderProfile::High.apply_to(&mut settings);
    assert_ne!(settings.shader_effects & ShaderEffect::Clouds.bit(), 0);
}

#[derive(Resource, Debug, Clone)]
pub struct ShaderPackState {
    pub available_packs: Vec<String>,
    pub selected_pack: Option<String>,
    pub pack_title: String,
    pub detected_profiles: Vec<String>,
    pub enabled: bool,
    pub profile: ShaderProfile,
}

impl ShaderPackState {
    pub fn discover(base: &Path, enabled: bool, profile_str: &str) -> Self {
        let mut available_packs = Vec::new();
        if let Ok(entries) = fs::read_dir(base) {
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if is_shader_pack(&path) {
                    available_packs.push(name);
                }
            }
        }
        available_packs.sort();

        let selected_pack = available_packs
            .iter()
            .find(|n| n.eq_ignore_ascii_case("Shader.zip"))
            .cloned()
            .or_else(|| available_packs.first().cloned());

        let (pack_title, detected_profiles) = selected_pack
            .as_ref()
            .map(|name| inspect_shader_pack(&base.join(name)))
            .unwrap_or_else(|| ("Built-in WGSL Shader".to_string(), Vec::new()));

        Self {
            available_packs,
            selected_pack,
            pack_title,
            detected_profiles,
            enabled,
            profile: ShaderProfile::from_str(profile_str),
        }
    }
}

fn is_shader_pack(path: &Path) -> bool {
    if path.is_dir() {
        return path.join("shaders").is_dir();
    }
    if path.extension().and_then(|e| e.to_str()) == Some("zip") {
        if let Ok(file) = fs::File::open(path) {
            if let Ok(mut zip) = ZipArchive::new(file) {
                for i in 0..zip.len() {
                    if let Ok(entry) = zip.by_index(i) {
                        if entry.name().starts_with("shaders/") {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

fn inspect_shader_pack(path: &Path) -> (String, Vec<String>) {
    let mut title = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "ShaderPack".to_string());
    let mut profiles = Vec::new();

    let read_entry = |rel: &str| -> Option<String> {
        if path.is_dir() {
            fs::read_to_string(path.join(rel)).ok()
        } else {
            let file = fs::File::open(path).ok()?;
            let mut zip = ZipArchive::new(file).ok()?;
            let mut entry = zip.by_name(rel).ok()?;
            let mut s = String::new();
            entry.read_to_string(&mut s).ok()?;
            Some(s)
        }
    };

    if let Some(install) = read_entry("HOW TO INSTALL.txt") {
        if install.contains("complementary-reimagined") {
            title = "Complementary Reimagined (Shader.zip)".to_string();
        }
    }
    if let Some(lang) = read_entry("shaders/lang/en_US.lang") {
        for line in lang.lines() {
            if let Some(rest) = line.strip_prefix("profile.") {
                if let Some((key, _)) = rest.split_once('=') {
                    if !key.contains('.') && !profiles.contains(&key.to_string()) {
                        profiles.push(key.to_string());
                    }
                }
            }
        }
    }
    (title, profiles)
}

/// Shader uniform – field order and types must match voxel_common.wesl.
#[derive(Clone, Copy, Debug, ShaderType, Reflect)]
pub struct VoxelShaderUniform {
    pub caustics_threshold: f32,
    pub enabled: u32,
    pub is_water: u32,
    pub sun_factor: f32,
    // --- water ---
    pub water_wave_strength: f32,
    // --- color grading ---
    pub warmth: f32,
    pub saturation: f32,
    pub shadow_boost: f32,
    // --- AO & GI ---
    pub ao_strength: f32,
    pub hemisphere_intensity: f32,
    // --- caustics ---
    pub caustics_speed: f32,
    // --- quality ---
    pub profile_level: u32,
    // --- ambient light and rendering controls ---
    pub ambient_light: f32,
    pub freeze_geometry: f32,
    pub effects: u32,
    pub caustics_brightness: f32,
    pub lightweight: u32,
    // --- Overdrive puddles ---
    pub overdrive_wetness: f32,
    pub rain_intensity: f32,
    pub rt_colored_glass: u32,
    // --- Solari RT ---
    /// 1 when the Solari raytracing renderer is active.
    pub rt_mode: u32,
    /// Current lightning flash 0..1 for RT water/glass reflections.
    pub lightning: f32,
}

impl Default for VoxelShaderUniform {
    fn default() -> Self {
        Self {
            caustics_threshold: 0.40,
            enabled: 1,
            is_water: 0,
            sun_factor: 1.0,
            water_wave_strength: 0.32,
            warmth: 1.15,
            saturation: 1.18,
            shadow_boost: 0.12,
            ao_strength: 0.85,
            hemisphere_intensity: 0.24,
            caustics_speed: 2.0,
            profile_level: 2,
            ambient_light: 1.0,
            freeze_geometry: 0.0,
            effects: u32::MAX,
            caustics_brightness: 0.48,
            lightweight: 0,
            overdrive_wetness: 0.0,
            rain_intensity: 0.0,
            rt_colored_glass: 0,
            rt_mode: 0,
            lightning: 0.0,
        }
    }
}

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub struct VoxelShaderExtension {
    #[uniform(100)]
    pub settings: VoxelShaderUniform,
    #[texture(101)]
    #[sampler(102)]
    pub normal_height_atlas: Option<Handle<Image>>,
    #[texture(103)]
    #[sampler(104)]
    pub orm_atlas: Option<Handle<Image>>,
    #[texture(105)]
    pub animation_metadata_atlas: Option<Handle<Image>>,
    #[texture(106)]
    #[sampler(107)]
    pub specular_atlas: Option<Handle<Image>>,
    #[texture(108)]
    #[sampler(109)]
    pub water_normal: Option<Handle<Image>>,
}

impl MaterialExtension for VoxelShaderExtension {
    fn vertex_shader() -> ShaderRef {
        "shaders/voxel_vertex.wesl".into()
    }

    fn fragment_shader() -> ShaderRef {
        "shaders/voxel_shader.wesl".into()
    }

    fn prepass_vertex_shader() -> ShaderRef {
        "shaders/voxel_prepass.wesl".into()
    }

    fn prepass_fragment_shader() -> ShaderRef {
        "shaders/voxel_prepass.wesl".into()
    }

    fn specialize(
        _pipeline: &bevy::pbr::MaterialExtensionPipeline,
        descriptor: &mut bevy::render::render_resource::RenderPipelineDescriptor,
        _layout: &bevy::mesh::MeshVertexBufferLayoutRef,
        _key: bevy::pbr::MaterialExtensionKey<Self>,
    ) -> Result<(), bevy::render::render_resource::SpecializedMeshPipelineError> {
        descriptor.primitive.cull_mode = Some(bevy::render::render_resource::Face::Back);
        Ok(())
    }
}

pub fn shader_pack_dir(settings_pack: Option<&str>) -> PathBuf {
    settings_pack
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("resourcepacks"))
}
