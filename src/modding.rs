use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ModManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub enabled: bool,
    pub priority: i32,
}
impl Default for ModManifest {
    fn default() -> Self {
        Self {
            id: "unnamed".into(),
            name: "Unnamed mod".into(),
            version: "0.0.0".into(),
            author: "unknown".into(),
            enabled: true,
            priority: 0,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct BlockDef {
    pub id: String,
    pub hardness: f32,
    pub solid: bool,
    pub transparent: bool,
    pub light: u8,
    pub drop_item: String,
    pub texture: String,
}
impl Default for BlockDef {
    fn default() -> Self {
        Self {
            id: "mod:block".into(),
            hardness: 1.,
            solid: true,
            transparent: false,
            light: 0,
            drop_item: "mod:block".into(),
            texture: "block/stone".into(),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecipeDef {
    pub output: String,
    pub count: u32,
    pub pattern: Vec<Vec<Option<String>>>,
}
#[derive(Clone, Debug)]
pub struct DiscoveredMod {
    pub root: PathBuf,
    pub manifest: ModManifest,
    pub errors: Vec<String>,
}
#[derive(bevy::prelude::Resource, Default)]
pub struct ModManager {
    pub mods: Vec<DiscoveredMod>,
    pub blocks: BTreeMap<String, BlockDef>,
    pub recipes: Vec<RecipeDef>,
    pub issues: Vec<String>,
}
impl ModManager {
    pub fn discover(path: impl AsRef<Path>) -> Self {
        let root = path.as_ref();
        let mut out = Self::default();
        if let Err(e) = fs::create_dir_all(root) {
            out.issues
                .push(format!("cannot create {}: {e}", root.display()));
            return out;
        }
        let Ok(entries) = fs::read_dir(root) else {
            return out;
        };
        let mut dirs: Vec<_> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        for dir in dirs {
            let mf = dir.join("mod.toml");
            let parsed = fs::read_to_string(&mf)
                .map_err(|e| e.to_string())
                .and_then(|s| toml::from_str::<ModManifest>(&s).map_err(|e| e.to_string()));
            match parsed {
                Ok(m) => {
                    let mut errors = Vec::new();
                    if m.enabled {
                        load_json::<Vec<BlockDef>>(&dir.join("blocks.json"), &mut errors)
                            .into_iter()
                            .flatten()
                            .for_each(|b| {
                                out.blocks.insert(b.id.clone(), b);
                            });
                        load_json::<Vec<RecipeDef>>(&dir.join("recipes.json"), &mut errors)
                            .into_iter()
                            .flatten()
                            .for_each(|r| out.recipes.push(r));
                    }
                    out.mods.push(DiscoveredMod {
                        root: dir,
                        manifest: m,
                        errors,
                    });
                }
                Err(e) => {
                    out.issues
                        .push(format!("{}: invalid mod.toml: {e}", dir.display()));
                    out.mods.push(DiscoveredMod {
                        root: dir,
                        manifest: ModManifest::default(),
                        errors: vec![e],
                    });
                }
            }
        }
        out.mods.sort_by_key(|m| m.manifest.priority);
        out
    }
}
fn load_json<T: for<'de> Deserialize<'de>>(p: &Path, errs: &mut Vec<String>) -> Option<T> {
    if !p.exists() {
        return None;
    }
    match fs::read_to_string(p)
        .map_err(|e| e.to_string())
        .and_then(|s| serde_json::from_str(&s).map_err(|e| e.to_string()))
    {
        Ok(v) => Some(v),
        Err(e) => {
            errs.push(format!("{}: {e}", p.display()));
            None
        }
    }
}
