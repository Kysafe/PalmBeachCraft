use bevy::audio::Volume;
use bevy::prelude::*;
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::world::Block;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SoundMaterial {
    Grass,
    Dirt,
    Sand,
    Snow,
    Stone,
    Wood,
    Ice,
    Cloth,
    Water,
}

impl SoundMaterial {
    pub fn from_block(block: Block) -> Self {
        match block {
            Block::GRASS
            | Block::LEAVES
            | Block::SPRUCE_LEAVES
            | Block::BIRCH_LEAVES
            | Block::ACACIA_LEAVES
            | Block::JUNGLE_LEAVES
            | Block::CHERRY_LEAVES
            | Block::DARK_OAK_LEAVES
            | Block::TALL_GRASS
            | Block::FLOWER_RED
            | Block::FLOWER_YELLOW
            | Block::BUSH
            | Block::FERN
            | Block::PINK_TULIP
            | Block::BLUE_ORCHID
            | Block::MOSS_BLOCK
            | Block::DEAD_BUSH => Self::Grass,
            Block::DIRT | Block::MUD | Block::PODZOL | Block::CLAY => Self::Dirt,
            Block::SAND | Block::RED_SAND => Self::Sand,
            Block::SNOW => Self::Snow,
            Block::LOG
            | Block::SPRUCE_LOG
            | Block::BIRCH_LOG
            | Block::ACACIA_LOG
            | Block::JUNGLE_LOG
            | Block::CHERRY_LOG
            | Block::DARK_OAK_LOG
            | Block::OAK_PLANKS
            | Block::CRAFTING_TABLE
            | Block::TORCH => Self::Wood,
            Block::CACTUS => Self::Cloth,
            Block::ICE | Block::PACKED_ICE | Block::BLUE_ICE => Self::Ice,
            b if b.is_water() => Self::Water,
            _ => Self::Stone,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cue {
    Dig(SoundMaterial),
    Break(SoundMaterial),
    Place(SoundMaterial),
    Step(SoundMaterial),
    Jump,
    Swim,
    Splash,
    LavaHiss,
    FallSmall,
    FallBig,
    Hurt,
    Pickup,
    LevelUp,
    XpOrb,
    UiClick,
    UiWoodClick,
    AmbientCave,
    AmbientWater,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioChannelKind {
    Music,
    Sfx,
    Ambient,
}

#[derive(Component, Clone, Copy, Debug)]
pub struct AudioChannel {
    pub kind: AudioChannelKind,
    pub base_gain: f32,
}

#[derive(Component)]
pub struct MusicTrackEntity;

#[derive(Component)]
pub(crate) struct RainLoopEntity;

#[derive(Clone, Debug)]
pub struct MusicTrackEntry {
    pub asset_path: String,
    pub title_ascii: String,
}

#[derive(Clone, Debug)]
pub struct MusicAlbum {
    pub name: String,
    pub tracks: Vec<MusicTrackEntry>,
}

#[derive(Resource, Default, Clone)]
pub struct MusicLibrary {
    pub albums: Vec<MusicAlbum>,
}

impl MusicLibrary {
    pub fn discover(music_root: impl AsRef<Path>) -> Self {
        let root = music_root.as_ref();
        let mut albums = Vec::new();
        let mut loose_tracks = Vec::new();

        if let Ok(entries) = fs::read_dir(root) {
            let mut subdirs = Vec::new();
            let mut root_files = Vec::new();
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    subdirs.push(path);
                } else if is_supported_audio_file(&path) {
                    root_files.push(path);
                }
            }
            subdirs.sort();
            root_files.sort();

            for dir in subdirs {
                let Some(album_name) = dir.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let tracks = collect_album_tracks(&dir, album_name);
                if !tracks.is_empty() {
                    albums.push(MusicAlbum {
                        name: album_name.to_string(),
                        tracks,
                    });
                }
            }

            for file in root_files {
                if let Some(file_name) = file.file_name().and_then(|n| n.to_str()) {
                    loose_tracks.push(MusicTrackEntry {
                        asset_path: format!("music/{file_name}"),
                        title_ascii: clean_track_title(file_name),
                    });
                }
            }
        }

        if !loose_tracks.is_empty() {
            albums.push(MusicAlbum {
                name: "Custom".to_string(),
                tracks: loose_tracks,
            });
        }

        Self { albums }
    }

    pub fn album_names(&self) -> Vec<String> {
        self.albums.iter().map(|a| a.name.clone()).collect()
    }

    pub fn tracks_for_album(&self, album: &str) -> Vec<MusicTrackEntry> {
        if album.eq_ignore_ascii_case("All") || album.trim().is_empty() {
            let mut all = Vec::new();
            for alb in &self.albums {
                all.extend(alb.tracks.iter().cloned());
            }
            return all;
        }
        if let Some(found) = self
            .albums
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(album))
        {
            return found.tracks.clone();
        }
        let mut fallback = Vec::new();
        for alb in &self.albums {
            fallback.extend(alb.tracks.iter().cloned());
        }
        fallback
    }
}

fn is_supported_audio_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mp3" | "ogg" | "wav" | "flac"
    )
}

fn collect_album_tracks(dir: &Path, album_name: &str) -> Vec<MusicTrackEntry> {
    let mut files = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if is_supported_audio_file(&path) {
                files.push(path);
            }
        }
    }
    files.sort();
    files
        .into_iter()
        .filter_map(|p| {
            let fname = p.file_name()?.to_str()?;
            Some(MusicTrackEntry {
                asset_path: format!("music/{album_name}/{fname}"),
                title_ascii: clean_track_title(fname),
            })
        })
        .collect()
}

pub fn transliterate_ascii(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let mapped = match ch {
            'a'..='z' | 'A'..='Z' | '0'..='9' | ' ' | '-' | '_' | '.' | ',' | '\'' | '(' | ')' => {
                out.push(ch);
                continue;
            }
            'ą' | 'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'Ą' | 'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => 'A',
            'ć' | 'ç' => 'c',
            'Ć' | 'Ç' => 'C',
            'ę' | 'è' | 'é' | 'ê' | 'ë' => 'e',
            'Ę' | 'È' | 'É' | 'Ê' | 'Ë' => 'E',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'Ì' | 'Í' | 'Î' | 'Ï' => 'I',
            'ł' => 'l',
            'Ł' => 'L',
            'ń' | 'ñ' => 'n',
            'Ń' | 'Ñ' => 'N',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'ø' => 'o',
            'Ó' | 'Ò' | 'Ô' | 'Õ' | 'Ö' | 'Ø' => 'O',
            'ś' | 'š' => 's',
            'Ś' | 'Š' => 'S',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'Ù' | 'Ú' | 'Û' | 'Ü' => 'U',
            'ý' | 'ÿ' => 'y',
            'Ý' => 'Y',
            'ź' | 'ż' | 'ž' => 'z',
            'Ź' | 'Ż' | 'Ž' => 'Z',
            _ if ch.is_ascii_graphic() => ch,
            _ => ' ',
        };
        out.push(mapped);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clean_track_title(filename: &str) -> String {
    let stem = Path::new(filename)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(filename);
    let trimmed = stem.trim();
    let without_num = if let Some((prefix, rest)) = trimmed.split_once('.') {
        if !prefix.is_empty() && prefix.chars().all(|c| c.is_ascii_digit()) {
            rest.trim()
        } else {
            trimmed
        }
    } else if let Some((prefix, rest)) = trimmed.split_once('-') {
        if !prefix.trim().is_empty() && prefix.trim().chars().all(|c| c.is_ascii_digit()) {
            rest.trim()
        } else {
            trimmed
        }
    } else {
        trimmed
    };
    let clean = transliterate_ascii(without_num);
    if clean.is_empty() {
        "Track".to_string()
    } else {
        clean
    }
}

#[derive(Resource, Default, Clone)]
pub struct AudioBank {
    pub dig_grass: Vec<Handle<AudioSource>>,
    pub dig_gravel: Vec<Handle<AudioSource>>,
    pub dig_sand: Vec<Handle<AudioSource>>,
    pub dig_snow: Vec<Handle<AudioSource>>,
    pub dig_stone: Vec<Handle<AudioSource>>,
    pub dig_wood: Vec<Handle<AudioSource>>,
    pub dig_cloth: Vec<Handle<AudioSource>>,

    pub step_grass: Vec<Handle<AudioSource>>,
    pub step_gravel: Vec<Handle<AudioSource>>,
    pub step_sand: Vec<Handle<AudioSource>>,
    pub step_snow: Vec<Handle<AudioSource>>,
    pub step_stone: Vec<Handle<AudioSource>>,
    pub step_wood: Vec<Handle<AudioSource>>,
    pub step_cloth: Vec<Handle<AudioSource>>,

    pub glass: Vec<Handle<AudioSource>>,
    pub damage_hit: Vec<Handle<AudioSource>>,
    pub fall_small: Vec<Handle<AudioSource>>,
    pub fall_big: Vec<Handle<AudioSource>>,
    pub splash: Vec<Handle<AudioSource>>,
    pub lava_hiss: Vec<Handle<AudioSource>>,
    pub swim: Vec<Handle<AudioSource>>,
    pub water_ambient: Vec<Handle<AudioSource>>,
    pub cave_ambient: Vec<Handle<AudioSource>>,
    pub rain_ambient: Vec<Handle<AudioSource>>,
    pub ui_click: Vec<Handle<AudioSource>>,
    pub ui_wood_click: Vec<Handle<AudioSource>>,
    pub pop: Vec<Handle<AudioSource>>,
    pub levelup: Vec<Handle<AudioSource>>,
    pub orb: Vec<Handle<AudioSource>>,
}

impl AudioBank {
    pub fn load(asset_server: &AssetServer) -> Self {
        Self {
            dig_grass: load_numbered(asset_server, "sounds/dig/grass", 1..=4),
            dig_gravel: load_numbered(asset_server, "sounds/dig/gravel", 1..=4),
            dig_sand: load_numbered(asset_server, "sounds/dig/sand", 1..=4),
            dig_snow: load_numbered(asset_server, "sounds/dig/snow", 1..=4),
            dig_stone: load_numbered(asset_server, "sounds/dig/stone", 1..=4),
            dig_wood: load_numbered(asset_server, "sounds/dig/wood", 1..=4),
            dig_cloth: load_numbered(asset_server, "sounds/dig/cloth", 1..=4),

            step_grass: load_numbered(asset_server, "sounds/step/grass", 1..=6),
            step_gravel: load_numbered(asset_server, "sounds/step/gravel", 1..=4),
            step_sand: load_numbered(asset_server, "sounds/step/sand", 1..=5),
            step_snow: load_numbered(asset_server, "sounds/step/snow", 1..=4),
            step_stone: load_numbered(asset_server, "sounds/step/stone", 1..=6),
            step_wood: load_numbered(asset_server, "sounds/step/wood", 1..=6),
            step_cloth: load_numbered(asset_server, "sounds/step/cloth", 1..=4),

            glass: load_numbered(asset_server, "sounds/random/glass", 1..=3),
            damage_hit: load_numbered(asset_server, "sounds/damage/hit", 1..=3),
            fall_small: load_list(asset_server, &["sounds/damage/fallsmall.ogg"]),
            fall_big: load_list(asset_server, &["sounds/damage/fallbig.ogg"]),
            splash: load_list(
                asset_server,
                &[
                    "sounds/liquid/splash.ogg",
                    "sounds/liquid/splash2.ogg",
                    "sounds/random/splash.ogg",
                ],
            ),
            lava_hiss: load_list(asset_server, &["sounds/random/fizz.ogg"]),
            swim: load_numbered(asset_server, "sounds/liquid/swim", 1..=4),
            water_ambient: load_list(asset_server, &["sounds/liquid/water.ogg"]),
            cave_ambient: load_numbered(asset_server, "sounds/ambient/cave/cave", 1..=13),
            rain_ambient: load_numbered(
                asset_server,
                "sounds/ambient/weather/rain",
                1..=4,
            ),
            ui_click: load_list(asset_server, &["sounds/random/click.ogg"]),
            ui_wood_click: load_list(asset_server, &["sounds/random/wood_click.ogg"]),
            pop: load_list(asset_server, &["sounds/random/pop.ogg"]),
            levelup: load_list(asset_server, &["sounds/random/levelup.ogg"]),
            orb: load_list(asset_server, &["sounds/random/orb.ogg"]),
        }
    }

    fn pool_for(&self, cue: Cue) -> &[Handle<AudioSource>] {
        match cue {
            Cue::Dig(m) | Cue::Break(m) | Cue::Place(m) => match m {
                SoundMaterial::Grass => &self.dig_grass,
                SoundMaterial::Dirt => &self.dig_gravel,
                SoundMaterial::Sand => &self.dig_sand,
                SoundMaterial::Snow => &self.dig_snow,
                SoundMaterial::Stone => &self.dig_stone,
                SoundMaterial::Wood => &self.dig_wood,
                SoundMaterial::Cloth => &self.dig_cloth,
                SoundMaterial::Ice => {
                    if matches!(cue, Cue::Break(_)) {
                        &self.glass
                    } else {
                        &self.dig_stone
                    }
                }
                SoundMaterial::Water => &self.splash,
            },
            Cue::Step(m) => match m {
                SoundMaterial::Grass => &self.step_grass,
                SoundMaterial::Dirt => &self.step_gravel,
                SoundMaterial::Sand => &self.step_sand,
                SoundMaterial::Snow => &self.step_snow,
                SoundMaterial::Stone | SoundMaterial::Ice => &self.step_stone,
                SoundMaterial::Wood => &self.step_wood,
                SoundMaterial::Cloth => &self.step_cloth,
                SoundMaterial::Water => &self.swim,
            },
            Cue::Jump => &self.step_cloth,
            Cue::Swim => &self.swim,
            Cue::Splash => &self.splash,
            Cue::LavaHiss => &self.lava_hiss,
            Cue::FallSmall => &self.fall_small,
            Cue::FallBig => &self.fall_big,
            Cue::Hurt => &self.damage_hit,
            Cue::Pickup => &self.pop,
            Cue::LevelUp => &self.levelup,
            Cue::XpOrb => &self.orb,
            Cue::UiClick => &self.ui_click,
            Cue::UiWoodClick => &self.ui_wood_click,
            Cue::AmbientCave => &self.cave_ambient,
            Cue::AmbientWater => &self.water_ambient,
        }
    }
}

fn load_numbered(
    asset_server: &AssetServer,
    prefix: &str,
    range: std::ops::RangeInclusive<usize>,
) -> Vec<Handle<AudioSource>> {
    let mut out = Vec::new();
    for i in range {
        let rel = format!("{prefix}{i}.ogg");
        if Path::new("assets").join(&rel).is_file() {
            out.push(asset_server.load(rel));
        }
    }
    out
}

fn load_list(asset_server: &AssetServer, paths: &[&str]) -> Vec<Handle<AudioSource>> {
    let mut out = Vec::new();
    for &rel in paths {
        if Path::new("assets").join(rel).is_file() {
            out.push(asset_server.load(rel.to_string()));
        }
    }
    out
}

#[derive(Resource, Default)]
pub struct AudioState {
    pub muted: bool,
    pub events: Vec<Cue>,
    pub current_track_title: Option<String>,
    pub is_music_playing: bool,
    pub skip_requested: bool,
    pub album_override: Option<String>,
}

impl AudioState {
    pub fn play(&mut self, cue: Cue) {
        if !self.muted {
            self.events.push(cue);
        }
    }

    pub fn request_next_track(&mut self, album: Option<String>) {
        self.skip_requested = true;
        self.album_override = album;
    }

    pub fn clear_album_override(&mut self) {
        self.album_override = None;
    }
}

#[derive(Resource)]
pub struct MusicPlayerState {
    pub rng: u64,
    pub silence_remaining: f32,
    pub queue: Vec<MusicTrackEntry>,
    pub active_album: String,
    pub last_track_path: Option<String>,
    pub current_handle: Option<Handle<AudioSource>>,
    last_volume_key: (bool, u32, u32, u32, u32),
}

impl Default for MusicPlayerState {
    fn default() -> Self {
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15)
            | 1;
        Self {
            rng: seed,
            silence_remaining: 1.5,
            queue: Vec::new(),
            active_album: "All".to_string(),
            last_track_path: None,
            current_handle: None,
            last_volume_key: (false, u32::MAX, u32::MAX, u32::MAX, u32::MAX),
        }
    }
}

impl MusicPlayerState {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x | 1;
        x
    }

    fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / 16_777_215.0
    }

    fn shuffle_tracks(&mut self, tracks: &mut [MusicTrackEntry]) {
        let n = tracks.len();
        if n <= 1 {
            return;
        }
        for i in (1..n).rev() {
            let j = (self.next_u64() as usize) % (i + 1);
            tracks.swap(i, j);
        }
        // Avoid repeating the immediately preceding track across deck reshuffles.
        if let Some(ref prev) = self.last_track_path {
            if tracks.last().map(|t| &t.asset_path) == Some(prev) {
                let swap_idx = (self.next_u64() as usize) % (n - 1);
                tracks.swap(n - 1, swap_idx);
            }
        }
    }

    fn draw_next_track(&mut self, library: &MusicLibrary, album: &str) -> Option<MusicTrackEntry> {
        if self.queue.is_empty() {
            let mut fresh = library.tracks_for_album(album);
            if fresh.is_empty() {
                return None;
            }
            self.shuffle_tracks(&mut fresh);
            self.queue = fresh;
        }
        self.queue.pop()
    }
}

#[derive(Resource)]
pub struct AmbientSoundState {
    pub cave_timer: f32,
    pub water_timer: f32,
    pub rng: u64,
}

impl Default for AmbientSoundState {
    fn default() -> Self {
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| (d.as_nanos() as u64) ^ 0xA5A5_5A5A_1234_5678)
            .unwrap_or(0x1234_5678_9ABC_DEF1)
            | 1;
        Self {
            cave_timer: 28.0,
            water_timer: 1.5,
            rng: seed,
        }
    }
}

impl AmbientSoundState {
    fn next_f32(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x | 1;
        ((x >> 40) as f32) / 16_777_215.0
    }
}

#[inline]
fn perceptual_gain(slider: f32) -> f32 {
    let c = slider.clamp(0.0, 1.0);
    c * c
}

pub fn compute_channel_volume(
    settings: &crate::settings::GameSettings,
    channel: AudioChannel,
) -> f32 {
    if settings.muted {
        return 0.0;
    }
    let master = perceptual_gain(settings.master_volume);
    let cat = match channel.kind {
        AudioChannelKind::Music => perceptual_gain(settings.music_volume),
        AudioChannelKind::Sfx => perceptual_gain(settings.sfx_volume),
        AudioChannelKind::Ambient => perceptual_gain(settings.ambient_volume),
    };
    (master * cat * channel.base_gain).clamp(0.0, 1.5)
}

fn cue_channel_and_params(cue: Cue, rng_f: f32) -> (AudioChannelKind, f32, f32) {
    let jitter = 0.92 + rng_f * 0.16;
    match cue {
        Cue::Dig(m) => {
            let pitch = match m {
                SoundMaterial::Ice => 1.15 * jitter,
                _ => 0.85 + rng_f * 0.14,
            };
            (AudioChannelKind::Sfx, 0.36, pitch)
        }
        Cue::Break(m) => {
            let pitch = if m == SoundMaterial::Ice {
                0.96 + rng_f * 0.12
            } else {
                0.86 + rng_f * 0.14
            };
            (AudioChannelKind::Sfx, 0.80, pitch)
        }
        Cue::Place(m) => {
            let pitch = if m == SoundMaterial::Ice {
                1.12 * jitter
            } else {
                0.88 + rng_f * 0.14
            };
            (AudioChannelKind::Sfx, 0.78, pitch)
        }
        Cue::Step(m) => {
            let pitch = if m == SoundMaterial::Ice {
                1.14 * jitter
            } else {
                jitter
            };
            (AudioChannelKind::Sfx, 0.26, pitch)
        }
        Cue::Jump => (AudioChannelKind::Sfx, 0.20, 1.05 + rng_f * 0.10),
        Cue::Swim => (AudioChannelKind::Sfx, 0.34, 0.90 + rng_f * 0.20),
        Cue::Splash => (AudioChannelKind::Sfx, 0.62, 0.92 + rng_f * 0.16),
        Cue::LavaHiss => (AudioChannelKind::Sfx, 0.78, 0.92 + rng_f * 0.16),
        Cue::FallSmall => (AudioChannelKind::Sfx, 0.68, 0.96 + rng_f * 0.08),
        Cue::FallBig => (AudioChannelKind::Sfx, 0.82, 0.96 + rng_f * 0.08),
        Cue::Hurt => (AudioChannelKind::Sfx, 0.74, 0.92 + rng_f * 0.16),
        Cue::Pickup => (AudioChannelKind::Sfx, 0.42, 0.92 + rng_f * 0.28),
        Cue::LevelUp => (AudioChannelKind::Sfx, 0.65, 1.0),
        Cue::XpOrb => (AudioChannelKind::Sfx, 0.45, 0.82 + rng_f * 0.36),
        Cue::UiClick | Cue::UiWoodClick => (AudioChannelKind::Sfx, 0.55, 1.0),
        Cue::AmbientCave => (AudioChannelKind::Ambient, 0.68, 0.94 + rng_f * 0.12),
        Cue::AmbientWater => (AudioChannelKind::Ambient, 0.30, 0.96 + rng_f * 0.08),
    }
}

pub fn update_audio_and_music(
    time: Res<Time>,
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    settings: Res<crate::RuntimeSettings>,
    session: Res<crate::GameSession>,
    weather: Res<crate::weather::WeatherState>,
    library: Res<MusicLibrary>,
    bank: Res<AudioBank>,
    mut audio: ResMut<AudioState>,
    mut player_state: ResMut<MusicPlayerState>,
    music_entities: Query<Entity, With<MusicTrackEntity>>,
    rain_entities: Query<Entity, With<RainLoopEntity>>,
    mut sinks: Query<(&mut AudioSink, &AudioChannel, Option<&RainLoopEntity>)>,
) {
    let cfg = &settings.0;
    if audio.muted != cfg.muted {
        audio.muted = cfg.muted;
    }

    // 1. Flush queued SFX and ambient cues (deduplicated per frame, capped to avoid bursts).
    if !audio.events.is_empty() {
        let queued: Vec<Cue> = audio.events.drain(..).collect();
        let mut spawned = 0usize;
        let mut seen = Vec::with_capacity(queued.len().min(8));
        for cue in queued {
            if seen.contains(&cue) {
                continue;
            }
            seen.push(cue);
            if spawned >= 6 {
                break;
            }
            let pool = bank.pool_for(cue);
            if pool.is_empty() {
                continue;
            }
            let pick_idx = (player_state.next_u64() as usize) % pool.len();
            let handle = pool[pick_idx].clone();
            let pitch_rng = player_state.next_f32();
            let (kind, base_gain, speed) = cue_channel_and_params(cue, pitch_rng);
            let channel = AudioChannel { kind, base_gain };
            let vol = compute_channel_volume(cfg, channel);
            if vol <= 0.0005 {
                continue;
            }
            commands.spawn((
                AudioPlayer::new(handle),
                PlaybackSettings::DESPAWN
                    .with_volume(Volume::Linear(vol))
                    .with_speed(speed),
                channel,
            ));
            spawned += 1;
        }
    }

    // 2. Album music player with shuffled non-repeating playlist & Minecraft-style silent gaps.
    let chosen_album = audio
        .album_override
        .as_deref()
        .unwrap_or(&cfg.music_album)
        .to_string();
    let music_allowed = matches!(
        session.screen,
        crate::AppScreen::MainMenu | crate::AppScreen::Playing
    ) && cfg.music_enabled
        && !cfg.muted
        && cfg.master_volume > 0.001
        && cfg.music_volume > 0.001;

    if !music_allowed {
        for entity in &music_entities {
            commands.entity(entity).despawn();
        }
        player_state.current_handle = None;
        audio.current_track_title = None;
        audio.is_music_playing = false;
        audio.skip_requested = false;
        player_state.silence_remaining = player_state.silence_remaining.min(2.0);
    } else {
        let did_despawn_music = audio.skip_requested
            || !player_state
                .active_album
                .eq_ignore_ascii_case(&chosen_album);
        if did_despawn_music {
            for entity in &music_entities {
                commands.entity(entity).despawn();
            }
            player_state.current_handle = None;
            player_state.queue.clear();
            player_state.active_album = chosen_album.clone();
            audio.current_track_title = None;
            audio.is_music_playing = false;
            player_state.silence_remaining = if audio.skip_requested { 0.0 } else { 0.8 };
            audio.skip_requested = false;
        }

        if !music_entities.is_empty() && !did_despawn_music {
            audio.is_music_playing = true;
        } else {
            if audio.is_music_playing {
                audio.is_music_playing = false;
                audio.current_track_title = None;
                player_state.current_handle = None;
                let (min_gap, span) = match session.screen {
                    crate::AppScreen::Playing => (40.0, 75.0),
                    _ => (12.0, 16.0),
                };
                let r = player_state.next_f32();
                player_state.silence_remaining = min_gap + r * span;
            }

            player_state.silence_remaining -= time.delta_secs();
            if player_state.silence_remaining <= 0.0 {
                if let Some(track) = player_state.draw_next_track(&library, &chosen_album) {
                    let handle: Handle<AudioSource> = asset_server.load(&track.asset_path);
                    let channel = AudioChannel {
                        kind: AudioChannelKind::Music,
                        base_gain: 0.55,
                    };
                    let vol = compute_channel_volume(cfg, channel);
                    player_state.current_handle = Some(handle.clone());
                    player_state.last_track_path = Some(track.asset_path);
                    audio.current_track_title = Some(track.title_ascii);
                    audio.is_music_playing = true;
                    commands.spawn((
                        MusicTrackEntity,
                        AudioPlayer::new(handle),
                        PlaybackSettings::DESPAWN.with_volume(Volume::Linear(vol)),
                        channel,
                    ));
                } else {
                    player_state.silence_remaining = 10.0;
                }
            }
        }
    }

    // 3. Rain ambience loops only while rain is active (or fading out). Pick one
    // of the existing weather recordings for each storm and fade it with intensity.
    let rain_audio_active = session.screen == crate::AppScreen::Playing
        && (weather.is_raining || weather.intensity > 0.01);
    if !rain_audio_active {
        for entity in &rain_entities {
            commands.entity(entity).despawn();
        }
    } else if rain_entities.is_empty() && !bank.rain_ambient.is_empty() {
        let pick_idx = (player_state.next_u64() as usize) % bank.rain_ambient.len();
        let handle = bank.rain_ambient[pick_idx].clone();
        let channel = AudioChannel {
            kind: AudioChannelKind::Ambient,
            base_gain: 0.48,
        };
        let volume = compute_channel_volume(cfg, channel) * weather.intensity.clamp(0.0, 1.0);
        commands.spawn((
            RainLoopEntity,
            AudioPlayer::new(handle),
            PlaybackSettings::LOOP.with_volume(Volume::Linear(volume)),
            channel,
        ));
    }

    // 4. Live volume synchronization across active AudioSinks.
    let vol_key = (
        cfg.muted,
        (cfg.master_volume * 1000.0).round() as u32,
        (cfg.music_volume * 1000.0).round() as u32,
        (cfg.sfx_volume * 1000.0).round() as u32,
        (cfg.ambient_volume * 1000.0).round() as u32,
    );
    let volume_changed = vol_key != player_state.last_volume_key;
    if volume_changed {
        player_state.last_volume_key = vol_key;
    }
    for (mut sink, channel, rain_loop) in &mut sinks {
        if volume_changed || sink.is_added() || rain_loop.is_some() {
            let rain_gain = if rain_loop.is_some() {
                weather.intensity.clamp(0.0, 1.0)
            } else {
                1.0
            };
            let target = compute_channel_volume(cfg, *channel) * rain_gain;
            sink.set_volume(Volume::Linear(target));
        }
    }
}

pub fn update_ambient_sounds(
    time: Res<Time>,
    session: Res<crate::GameSession>,
    menu: Res<crate::MenuState>,
    world: Res<crate::WorldState>,
    mut audio: ResMut<AudioState>,
    mut ambient: ResMut<AmbientSoundState>,
    player_query: Query<&Transform, With<crate::player::Player>>,
) {
    if session.screen != crate::AppScreen::Playing || menu.open || menu.options_open {
        return;
    }
    let Some(tf) = player_query.iter().next() else {
        return;
    };
    let dt = time.delta_secs();
    let px = tf.translation.x.floor() as i32;
    let py = tf.translation.y.floor() as i32;
    let pz = tf.translation.z.floor() as i32;

    // Periodic cave ambience when deep underground or enclosed without skylight.
    ambient.cave_timer -= dt;
    if ambient.cave_timer <= 0.0 {
        let sky_head = world.0.sky_light_at(px, py + 1, pz);
        let in_cave = sky_head <= 4 && py < 56;
        if in_cave {
            audio.play(Cue::AmbientCave);
            ambient.cave_timer = 38.0 + ambient.next_f32() * 52.0;
        } else {
            ambient.cave_timer = 10.0 + ambient.next_f32() * 12.0;
        }
    }

    // Subtle water ambience when swimming or standing near open water.
    ambient.water_timer -= dt;
    if ambient.water_timer <= 0.0 {
        let feet_water = world.0.block_at_world(px, py, pz).is_water();
        let head_water = world.0.block_at_world(px, py + 1, pz).is_water();
        let near_water = feet_water
            || head_water
            || world.0.block_at_world(px + 2, py, pz).is_water()
            || world.0.block_at_world(px - 2, py, pz).is_water()
            || world.0.block_at_world(px, py, pz + 2).is_water()
            || world.0.block_at_world(px, py, pz - 2).is_water();
        if near_water {
            audio.play(Cue::AmbientWater);
            ambient.water_timer = 4.2 + ambient.next_f32() * 3.0;
        } else {
            ambient.water_timer = 2.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transliteration_produces_printable_ascii() {
        assert_eq!(clean_track_title("09. Oxygène.mp3"), "Oxygene");
        assert_eq!(clean_track_title("10. Équinoxe.mp3"), "Equinoxe");
        assert_eq!(clean_track_title("01. Key.mp3"), "Key");
        assert!(transliterate_ascii("Żółć ąćęłńóśźż").is_ascii());
    }
}
