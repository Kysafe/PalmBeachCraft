use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct ItemStack {
    pub id: String,
    pub count: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Recipe {
    pub pattern: Vec<Vec<Option<String>>>,
    pub output: ItemStack,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Inventory {
    pub slots: Vec<Option<ItemStack>>,
    pub hotbar: usize,
}

impl Default for Inventory {
    fn default() -> Self {
        let mut inv = Self {
            slots: vec![None; 36],
            hotbar: 0,
        };
        // Give the player a small starter kit so UI items & crafting are immediately visible and testable.
        inv.insert("wooden_pickaxe", 1);
        inv.insert("oak_log", 4);
        inv.insert("dirt", 8);
        inv.insert("cobblestone", 8);
        inv.insert("torch", 8);
        inv
    }
}

impl Inventory {
    pub fn selected_item(&self) -> Option<&ItemStack> {
        self.slots.get(self.hotbar).and_then(Option::as_ref)
    }

    pub fn take_one_selected(&mut self) -> Option<String> {
        let slot = self.slots.get_mut(self.hotbar)?;
        let stack = slot.as_mut()?;
        let id = stack.id.clone();
        if stack.count <= 1 {
            *slot = None;
        } else {
            stack.count -= 1;
        }
        Some(id)
    }

    pub fn insert(&mut self, id: &str, count: u16) -> u16 {
        let mut remain = count;
        for slot in self.slots.iter_mut().flatten() {
            if slot.id == id && slot.count < 64 {
                let n = (64 - slot.count).min(remain);
                slot.count += n;
                remain -= n;
                if remain == 0 {
                    return 0;
                }
            }
        }
        for slot in &mut self.slots {
            if slot.is_none() {
                let n = remain.min(64);
                *slot = Some(ItemStack {
                    id: id.into(),
                    count: n,
                });
                remain -= n;
                if remain == 0 {
                    return 0;
                }
            }
        }
        remain
    }

    pub fn count_item(&self, id: &str) -> u16 {
        self.slots
            .iter()
            .flatten()
            .filter(|s| s.id == id)
            .map(|s| s.count)
            .sum()
    }

    pub fn remove_item(&mut self, id: &str, mut count: u16) -> bool {
        if self.count_item(id) < count {
            return false;
        }
        for slot in &mut self.slots {
            if count == 0 {
                break;
            }
            if let Some(stack) = slot {
                if stack.id == id {
                    let take = stack.count.min(count);
                    stack.count -= take;
                    count -= take;
                    if stack.count == 0 {
                        *slot = None;
                    }
                }
            }
        }
        true
    }

    pub fn can_craft_from_inventory(&self, recipe: &Recipe) -> bool {
        let mut needed: HashMap<&str, u16> = HashMap::new();
        for row in &recipe.pattern {
            for item in row.iter().flatten() {
                *needed.entry(item.as_str()).or_insert(0) += 1;
            }
        }
        needed
            .into_iter()
            .all(|(id, req)| self.count_item(id) >= req)
    }

    pub fn craft_from_inventory(&mut self, recipe: &Recipe) -> bool {
        if !self.can_craft_from_inventory(recipe) {
            return false;
        }
        for row in &recipe.pattern {
            for item in row.iter().flatten() {
                self.remove_item(item, 1);
            }
        }
        self.insert(&recipe.output.id, recipe.output.count);
        true
    }

    pub fn craft_grid(
        &mut self,
        grid: &mut [Option<ItemStack>],
        grid_size: usize,
        recipe: &Recipe,
    ) -> bool {
        if !recipe_matches_grid(grid, grid_size, &recipe.pattern) {
            return false;
        }
        for slot in grid.iter_mut() {
            if let Some(stack) = slot {
                if stack.count <= 1 {
                    *slot = None;
                } else {
                    stack.count -= 1;
                }
            }
        }
        self.insert(&recipe.output.id, recipe.output.count) == 0
    }
}

pub fn basic_recipes() -> Vec<Recipe> {
    let s = |id: &str| Some(id.to_string());
    vec![
        Recipe {
            pattern: vec![vec![s("oak_log")]],
            output: ItemStack {
                id: "oak_planks".into(),
                count: 4,
            },
        },
        Recipe {
            pattern: vec![vec![s("spruce_log")]],
            output: ItemStack {
                id: "oak_planks".into(),
                count: 4,
            },
        },
        Recipe {
            pattern: vec![vec![s("birch_log")]],
            output: ItemStack {
                id: "oak_planks".into(),
                count: 4,
            },
        },
        Recipe {
            pattern: vec![vec![s("acacia_log")]],
            output: ItemStack {
                id: "oak_planks".into(),
                count: 4,
            },
        },
        Recipe {
            pattern: vec![vec![s("jungle_log")]],
            output: ItemStack {
                id: "oak_planks".into(),
                count: 4,
            },
        },
        Recipe {
            pattern: vec![vec![s("cherry_log")]],
            output: ItemStack {
                id: "oak_planks".into(),
                count: 4,
            },
        },
        Recipe {
            pattern: vec![vec![s("dark_oak_log")]],
            output: ItemStack {
                id: "oak_planks".into(),
                count: 4,
            },
        },
        Recipe {
            pattern: vec![vec![s("oak_planks")], vec![s("oak_planks")]],
            output: ItemStack {
                id: "stick".into(),
                count: 4,
            },
        },
        Recipe {
            pattern: vec![
                vec![s("oak_planks"), s("oak_planks")],
                vec![s("oak_planks"), s("oak_planks")],
            ],
            output: ItemStack {
                id: "crafting_table".into(),
                count: 1,
            },
        },
        Recipe {
            pattern: vec![vec![s("coal")], vec![s("stick")]],
            output: ItemStack {
                id: "torch".into(),
                count: 4,
            },
        },
        Recipe {
            pattern: vec![
                vec![s("sand"), s("sand")],
                vec![s("sand"), s("sand")],
            ],
            output: ItemStack {
                id: "sandstone".into(),
                count: 1,
            },
        },
        Recipe {
            pattern: vec![
                vec![s("oak_planks"), s("oak_planks"), s("oak_planks")],
                vec![None, s("stick"), None],
                vec![None, s("stick"), None],
            ],
            output: ItemStack {
                id: "wooden_pickaxe".into(),
                count: 1,
            },
        },
        Recipe {
            pattern: vec![
                vec![s("cobblestone"), s("cobblestone"), s("cobblestone")],
                vec![None, s("stick"), None],
                vec![None, s("stick"), None],
            ],
            output: ItemStack {
                id: "stone_pickaxe".into(),
                count: 1,
            },
        },
        Recipe {
            pattern: vec![
                vec![s("oak_planks"), s("oak_planks")],
                vec![s("oak_planks"), s("stick")],
                vec![None, s("stick")],
            ],
            output: ItemStack {
                id: "wooden_axe".into(),
                count: 1,
            },
        },
        Recipe {
            pattern: vec![
                vec![s("oak_planks")],
                vec![s("stick")],
                vec![s("stick")],
            ],
            output: ItemStack {
                id: "wooden_shovel".into(),
                count: 1,
            },
        },
        Recipe {
            pattern: vec![vec![s("raw_iron")], vec![s("coal")]],
            output: ItemStack {
                id: "iron_ingot".into(),
                count: 1,
            },
        },
        Recipe {
            pattern: vec![
                vec![s("iron_ingot"), s("iron_ingot"), s("iron_ingot")],
                vec![None, s("stick"), None],
                vec![None, s("stick"), None],
            ],
            output: ItemStack {
                id: "iron_pickaxe".into(),
                count: 1,
            },
        },
        Recipe {
            pattern: vec![
                vec![s("diamond"), s("diamond"), s("diamond")],
                vec![None, s("stick"), None],
                vec![None, s("stick"), None],
            ],
            output: ItemStack {
                id: "diamond_pickaxe".into(),
                count: 1,
            },
        },
        Recipe {
            pattern: vec![
                vec![s("cobblestone"), s("cobblestone")],
                vec![s("cobblestone"), s("stick")],
                vec![None, s("stick")],
            ],
            output: ItemStack {
                id: "stone_axe".into(),
                count: 1,
            },
        },
        Recipe {
            pattern: vec![
                vec![s("iron_ingot"), s("iron_ingot")],
                vec![s("iron_ingot"), s("stick")],
                vec![None, s("stick")],
            ],
            output: ItemStack {
                id: "iron_axe".into(),
                count: 1,
            },
        },
        Recipe {
            pattern: vec![
                vec![s("diamond"), s("diamond")],
                vec![s("diamond"), s("stick")],
                vec![None, s("stick")],
            ],
            output: ItemStack {
                id: "diamond_axe".into(),
                count: 1,
            },
        },
        Recipe {
            pattern: vec![
                vec![s("cobblestone")],
                vec![s("stick")],
                vec![s("stick")],
            ],
            output: ItemStack {
                id: "stone_shovel".into(),
                count: 1,
            },
        },
        Recipe {
            pattern: vec![
                vec![s("iron_ingot")],
                vec![s("stick")],
                vec![s("stick")],
            ],
            output: ItemStack {
                id: "iron_shovel".into(),
                count: 1,
            },
        },
        Recipe {
            pattern: vec![
                vec![s("diamond")],
                vec![s("stick")],
                vec![s("stick")],
            ],
            output: ItemStack {
                id: "diamond_shovel".into(),
                count: 1,
            },
        },
        Recipe {
            pattern: vec![
                vec![s("oak_planks")],
                vec![s("oak_planks")],
                vec![s("stick")],
            ],
            output: ItemStack {
                id: "wooden_sword".into(),
                count: 1,
            },
        },
        Recipe {
            pattern: vec![
                vec![s("cobblestone")],
                vec![s("cobblestone")],
                vec![s("stick")],
            ],
            output: ItemStack {
                id: "stone_sword".into(),
                count: 1,
            },
        },
        Recipe {
            pattern: vec![
                vec![s("iron_ingot")],
                vec![s("iron_ingot")],
                vec![s("stick")],
            ],
            output: ItemStack {
                id: "iron_sword".into(),
                count: 1,
            },
        },
        Recipe {
            pattern: vec![
                vec![s("diamond")],
                vec![s("diamond")],
                vec![s("stick")],
            ],
            output: ItemStack {
                id: "diamond_sword".into(),
                count: 1,
            },
        },
    ]
}

pub fn match_grid(
    grid: &[Option<ItemStack>],
    grid_size: usize,
    recipes: &[Recipe],
) -> Option<usize> {
    recipes
        .iter()
        .position(|recipe| recipe_matches_grid(grid, grid_size, &recipe.pattern))
}

pub fn recipe_matches_grid(
    grid: &[Option<ItemStack>],
    grid_size: usize,
    pattern: &[Vec<Option<String>>],
) -> bool {
    if grid.len() < grid_size * grid_size || pattern.is_empty() {
        return false;
    }
    let pat_h = pattern.len();
    let pat_w = pattern.iter().map(Vec::len).max().unwrap_or(0);
    if pat_w == 0 || pat_w > grid_size || pat_h > grid_size {
        return false;
    }

    // Find bounding box of non-empty items in the crafting grid.
    let mut min_x = grid_size;
    let mut max_x = 0;
    let mut min_y = grid_size;
    let mut max_y = 0;
    let mut any = false;
    for y in 0..grid_size {
        for x in 0..grid_size {
            if grid[y * grid_size + x].is_some() {
                any = true;
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    if !any {
        return false;
    }

    let box_w = max_x - min_x + 1;
    let box_h = max_y - min_y + 1;
    if box_w != pat_w || box_h != pat_h {
        return false;
    }

    for y in 0..pat_h {
        for x in 0..pat_w {
            let expected = pattern[y].get(x).and_then(Option::as_ref);
            let actual = grid[(min_y + y) * grid_size + (min_x + x)]
                .as_ref()
                .map(|i| &i.id);
            if expected != actual {
                return false;
            }
        }
    }
    true
}

pub fn is_tool(id: &str) -> bool {
    id.ends_with("_sword")
        || id.ends_with("_pickaxe")
        || id.ends_with("_axe")
        || id.ends_with("_shovel")
}

pub fn all_creative_items() -> &'static [&'static str] {
    &[
        "grass_block",
        "dirt",
        "stone",
        "cobblestone",
        "sand",
        "sandstone",
        "red_sand",
        "terracotta",
        "red_terracotta",
        "orange_terracotta",
        "mud",
        "clay",
        "podzol",
        "moss_block",
        "snow",
        "ice",
        "packed_ice",
        "blue_ice",
        "oak_log",
        "oak_leaves",
        "spruce_log",
        "spruce_leaves",
        "birch_log",
        "birch_leaves",
        "acacia_log",
        "acacia_leaves",
        "jungle_log",
        "jungle_leaves",
        "cherry_log",
        "cherry_leaves",
        "dark_oak_log",
        "dark_oak_leaves",
        "cactus",
        "coal_ore",
        "iron_ore",
        "diamond_ore",
        "oak_planks",
        "crafting_table",
        "torch",
        "tall_grass",
        "fern",
        "bush",
        "dead_bush",
        "flower_red",
        "flower_yellow",
        "pink_tulip",
        "blue_orchid",
        "pebbles",
        "small_rock",
        "stick",
        "coal",
        "raw_iron",
        "iron_ingot",
        "diamond",
        "wooden_sword",
        "stone_sword",
        "iron_sword",
        "diamond_sword",
        "wooden_pickaxe",
        "stone_pickaxe",
        "iron_pickaxe",
        "diamond_pickaxe",
        "wooden_axe",
        "stone_axe",
        "iron_axe",
        "diamond_axe",
        "wooden_shovel",
        "stone_shovel",
        "iron_shovel",
        "diamond_shovel",
    ]
}

pub fn display_name(id: &str) -> &str {
    match id {
        "grass_block" => "Grass Block",
        "dirt" => "Dirt",
        "stone" => "Stone",
        "cobblestone" => "Cobblestone",
        "sand" => "Sand",
        "sandstone" => "Sandstone",
        "snow" => "Snow",
        "ice" => "Ice",
        "oak_log" => "Oak Log",
        "spruce_log" => "Spruce Log",
        "birch_log" => "Birch Log",
        "oak_leaves" => "Oak Leaves",
        "spruce_leaves" => "Spruce Leaves",
        "birch_leaves" => "Birch Leaves",
        "cactus" => "Cactus",
        "coal_ore" => "Coal Ore",
        "iron_ore" => "Iron Ore",
        "diamond_ore" => "Diamond Ore",
        "oak_planks" => "Oak Planks",
        "crafting_table" => "Crafting Table",
        "torch" => "Torch",
        "stick" => "Stick",
        "coal" => "Coal",
        "raw_iron" => "Raw Iron",
        "iron_ingot" => "Iron Ingot",
        "diamond" => "Diamond",
        "wooden_sword" => "Wooden Sword",
        "stone_sword" => "Stone Sword",
        "iron_sword" => "Iron Sword",
        "diamond_sword" => "Diamond Sword",
        "wooden_pickaxe" => "Wooden Pickaxe",
        "stone_pickaxe" => "Stone Pickaxe",
        "iron_pickaxe" => "Iron Pickaxe",
        "diamond_pickaxe" => "Diamond Pickaxe",
        "wooden_axe" => "Wooden Axe",
        "stone_axe" => "Stone Axe",
        "iron_axe" => "Iron Axe",
        "diamond_axe" => "Diamond Axe",
        "wooden_shovel" => "Wooden Shovel",
        "stone_shovel" => "Stone Shovel",
        "iron_shovel" => "Iron Shovel",
        "diamond_shovel" => "Diamond Shovel",
        "tall_grass" => "Tall Grass",
        "flower_red" => "Poppy",
        "flower_yellow" => "Dandelion",
        "bush" => "Bush",
        "red_sand" => "Red Sand",
        "terracotta" => "Terracotta",
        "red_terracotta" => "Red Terracotta",
        "orange_terracotta" => "Orange Terracotta",
        "acacia_log" => "Acacia Log",
        "acacia_leaves" => "Acacia Leaves",
        "jungle_log" => "Jungle Log",
        "jungle_leaves" => "Jungle Leaves",
        "cherry_log" => "Cherry Log",
        "cherry_leaves" => "Cherry Leaves",
        "dark_oak_log" => "Dark Oak Log",
        "dark_oak_leaves" => "Dark Oak Leaves",
        "mud" => "Mud",
        "clay" => "Clay",
        "packed_ice" => "Packed Ice",
        "blue_ice" => "Blue Ice",
        "podzol" => "Podzol",
        "moss_block" => "Moss Block",
        "fern" => "Fern",
        "pink_tulip" => "Pink Tulip",
        "blue_orchid" => "Blue Orchid",
        "dead_bush" => "Dead Bush",
        other => other.rsplit(':').next().unwrap_or(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_basic_crafting_and_grid() {
        let mut inv = Inventory::default();
        let recipes = basic_recipes();
        // Craft planks from starter oak_log
        assert!(inv.craft_from_inventory(&recipes[0]));
        assert!(inv.count_item("oak_planks") >= 4);

        // Test 3x3 grid matching with offset (top-right corner)
        let mut grid = vec![None; 9];
        grid[2] = Some(ItemStack {
            id: "oak_log".into(),
            count: 1,
        });
        assert_eq!(match_grid(&grid, 3, &recipes), Some(0));
        assert!(inv.craft_grid(&mut grid, 3, &recipes[0]));
        assert!(grid[2].is_none());
    }
}
