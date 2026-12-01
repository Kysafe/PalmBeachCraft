use super::chunk::{GENERATED_BLOCKS, GENERATED_BLOCK_START_ID, TRAPDOOR_OPEN_START};

/// Fixed atlas slot for the appended lava block's still texture.
pub const LAVA_TEXTURE_SLOT: usize = 59;

/// Number of fixed atlas slots used by original blocks, decorations, and lava.
pub const LEGACY_TEXTURE_COUNT: usize = LAVA_TEXTURE_SLOT + 1;

/// Model-derived vanilla texture paths for the canonical default block state.
/// `faces` uses east, west, up, down, south, north order. Double-height plants
/// additionally use separate upper/lower sprites for their two crossed sections.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GeneratedBlockTexturePaths {
    pub item_id: &'static str,
    pub faces: [&'static str; 6],
    pub plant_top: &'static str,
    pub plant_bottom: &'static str,
}

/// Pack-specific texture-slot mapping shared by the atlas builder and chunk mesher.
/// Generated block IDs stay fixed; only their visual face slots can vary by pack.
#[derive(Clone, Debug)]
pub struct BlockTextureLayout {
    generated_face_slots: Vec<[u16; 6]>,
    enchanting_table_book_slot: u16,
    water_flow_slot: u16,
    lava_flow_slot: u16,
}

impl BlockTextureLayout {
    pub fn new(
        generated_face_slots: Vec<[u16; 6]>,
        enchanting_table_book_slot: u16,
        water_flow_slot: u16,
        lava_flow_slot: u16,
    ) -> Self {
        Self {
            generated_face_slots,
            enchanting_table_book_slot,
            water_flow_slot,
            lava_flow_slot,
        }
    }

    pub fn generated_face_slot(&self, index: usize, face: usize) -> Option<usize> {
        self.generated_face_slots
            .get(index)
            .and_then(|slots| slots.get(face))
            .map(|slot| *slot as usize)
    }

    pub fn enchanting_table_book_slot(&self) -> usize {
        self.enchanting_table_book_slot as usize
    }

    pub fn water_flow_slot(&self) -> usize {
        self.water_flow_slot as usize
    }

    pub fn lava_flow_slot(&self) -> usize {
        self.lava_flow_slot as usize
    }
}

impl Default for BlockTextureLayout {
    fn default() -> Self {
        let generated_face_slots = (0..GENERATED_BLOCKS.len())
            .map(|index| {
                let slot = (LEGACY_TEXTURE_COUNT + index) as u16;
                [slot; 6]
            })
            .collect();
        let book_slot = (LEGACY_TEXTURE_COUNT + GENERATED_BLOCKS.len()) as u16;
        Self::new(
            generated_face_slots,
            book_slot,
            book_slot + 1,
            book_slot + 2,
        )
    }
}

/// Converts a persisted generated block ID to its append-only catalog index.
/// Open trapdoor variants (the [`TRAPDOOR_OPEN_START`] range) map to their
/// closed trapdoor's catalog index: they share its textures and flags.
pub fn generated_block_index(block_id: u16) -> Option<usize> {
    let raw = if block_id >= TRAPDOOR_OPEN_START {
        block_id - TRAPDOOR_OPEN_START
    } else {
        block_id.checked_sub(GENERATED_BLOCK_START_ID)?
    };
    let index = raw as usize;
    (index < GENERATED_BLOCKS.len()).then_some(index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::{GENERATED_BLOCKS, GENERATED_BLOCK_TEXTURE_PATHS};

    #[test]
    fn vanilla_texture_paths_follow_the_persisted_catalog_order() {
        assert_eq!(GENERATED_BLOCK_TEXTURE_PATHS.len(), GENERATED_BLOCKS.len());
        for (block, textures) in GENERATED_BLOCKS.iter().zip(GENERATED_BLOCK_TEXTURE_PATHS) {
            assert_eq!(block.item_id, textures.item_id);
            for path in textures
                .faces
                .iter()
                .chain([&textures.plant_top, &textures.plant_bottom])
            {
                assert!(
                    path.is_empty() || path.starts_with("block/") || path.starts_with("entity/"),
                    "unexpected model texture path for {}: {path}",
                    block.item_id
                );
            }
        }
    }

    #[test]
    fn important_default_models_keep_their_face_and_plant_variants() {
        let textures = |item_id: &str| {
            GENERATED_BLOCK_TEXTURE_PATHS
                .iter()
                .find(|entry| entry.item_id == item_id)
                .unwrap_or_else(|| panic!("missing generated texture mapping for {item_id}"))
        };

        assert_eq!(textures("acacia_button").faces, ["block/acacia_planks"; 6]);
        assert_eq!(
            textures("stripped_acacia_log").faces[2..4],
            ["block/stripped_acacia_log_top"; 2]
        );
        assert_eq!(
            textures("enchanting_table").faces,
            [
                "block/enchanting_table_side",
                "block/enchanting_table_side",
                "block/enchanting_table_top",
                "block/enchanting_table_bottom",
                "block/enchanting_table_side",
                "block/enchanting_table_side",
            ]
        );
        assert_eq!(textures("sunflower").plant_top, "block/sunflower_top");
        assert_eq!(textures("sunflower").plant_bottom, "block/sunflower_bottom");
    }
}
