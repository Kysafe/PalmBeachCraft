use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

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
        settings
    }

    pub fn save(&self, p: impl AsRef<Path>) -> Result<(), String> {
        let data = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        fs::write(p, data).map_err(|e| e.to_string())
    }
}
