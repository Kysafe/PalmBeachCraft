#!/usr/bin/env python3
"""Build the checked-in, offline Creative catalog icon bundle from Faithful textures.

Requires ImageMagick's `identify` and `convert` commands. The script reads the current
catalog IDs from src/inventory_crafting.rs and the local Faithful ZIP; it never downloads
or otherwise accesses a network resource.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DEFAULT_PACK = ROOT / "resourcepacks" / "Faithful 64x - Release 15.zip"
DEFAULT_OUTPUT = ROOT / "assets" / "creative_item_icons.zip"
TEXTURE_PREFIX = "assets/minecraft/textures/"
ICON_PREFIX = "item_icons/"
ICON_SIZE = 64

# These use a texture component or face rather than a texture named after the item.
# Items with a normal item/<id>.png or block/<id>.png need no entry here.
TEXTURE_OVERRIDES = {
    "clock": "item/clock_00",
    "compass": "item/compass_00",
    "recovery_compass": "item/recovery_compass_00",
    "light": "item/light_00",
    "crossbow": "item/crossbow_standby",
    "tipped_arrow": "item/tipped_arrow_base",
    "redstone_torch": "item/custom/redstone_torch",
    "grass_block": "block/grass_block_side",
    "flower_red": "block/poppy",
    "flower_yellow": "block/dandelion",
    "pebbles": "block/cobblestone",
    "small_rock": "block/stone",
    "chest": "entity/chest/normal",
    "trapped_chest": "entity/chest/trapped",
    "ender_chest": "entity/chest/ender",
    "creeper_head": "entity/creeper/creeper",
    "skeleton_skull": "entity/skeleton/skeleton",
    "wither_skeleton_skull": "entity/skeleton/wither_skeleton",
    "zombie_head": "entity/zombie/zombie",
    "dragon_head": "entity/enderdragon/dragon",
    "piglin_head": "entity/piglin/piglin",
    "player_head": "entity/player/wide/steve",
    "enchanted_golden_apple": "item/golden_apple",
    "suspicious_sand": "block/suspicious_sand_0",
    "suspicious_gravel": "block/suspicious_gravel_0",
    "ancient_debris": "block/ancient_debris_side",
    "barrel": "block/barrel_side",
    "bee_nest": "block/bee_nest_front",
    "beehive": "block/beehive_front",
    "decorated_pot": "entity/decorated_pot/decorated_pot_base",
    "azalea": "block/azalea_plant",
    "flowering_azalea": "block/flowering_azalea_side",
    "tall_grass": "block/short_grass",
    "large_fern": "block/large_fern_top",
    "cactus": "block/cactus_side",
    "hay_block": "block/hay_block_side",
    "target": "block/target_side",
    "dried_ghast": "block/dried_ghast_hydration_0_top",
    "debug_stick": "item/stick",
    "chiseled_bookshelf": "block/chiseled_bookshelf_side",
    "dried_kelp_block": "block/dried_kelp_side",
    "snow_block": "block/snow",
    "magma_block": "block/magma",
    "basalt": "block/basalt_side",
    "big_dripleaf": "block/big_dripleaf_top",
    "blast_furnace": "block/blast_furnace_front_on",
    "bone_block": "block/bone_block_side",
    "calibrated_sculk_sensor": "block/calibrated_sculk_sensor_input_side",
    "cartography_table": "block/cartography_table_side1",
    "chain_command_block": "block/chain_command_block_side",
    "chipped_anvil": "block/chipped_anvil_top",
    "command_block": "block/command_block_side",
    "composter": "block/composter_side",
    "crafter": "block/crafter_top_crafting",
    "crafting_table": "block/crafting_table_top",
    "damaged_anvil": "block/damaged_anvil_top",
    "daylight_detector": "block/daylight_detector_top",
    "dirt_path": "block/dirt_path_top",
    "dispenser": "block/dispenser_front",
    "dropper": "block/dropper_front",
    "enchanting_table": "block/enchanting_table_top",
    "end_portal_frame": "block/end_portal_frame_top",
    "fletching_table": "block/fletching_table_front",
    "furnace": "block/furnace_front",
    "glass_pane": "block/glass_pane_top",
    "grindstone": "block/grindstone_side",
    "heavy_weighted_pressure_plate": "block/iron_block",
    "light_weighted_pressure_plate": "block/gold_block",
    "honey_block": "block/honey_block_side",
    "jigsaw": "block/jigsaw_side",
    "jukebox": "block/jukebox_side",
    "lectern": "block/lectern_sides",
    "lilac": "block/lilac_top",
    "lodestone": "block/lodestone_side",
    "loom": "block/loom_side",
    "mangrove_roots": "block/mangrove_roots_side",
    "melon": "block/melon_side",
    "muddy_mangrove_roots": "block/muddy_mangrove_roots_side",
    "mycelium": "block/mycelium_side",
    "observer": "block/observer_front",
    "ochre_froglight": "block/ochre_froglight_side",
    "pearlescent_froglight": "block/pearlescent_froglight_side",
    "peony": "block/peony_top",
    "petrified_oak_slab": "block/oak_planks",
    "piston": "block/piston_side",
    "podzol": "block/podzol_side",
    "polished_basalt": "block/polished_basalt_side",
    "pumpkin": "block/pumpkin_side",
    "purpur_pillar": "block/purpur_pillar_side",
    "quartz_block": "block/quartz_block_side",
    "quartz_pillar": "block/quartz_pillar_side",
    "reinforced_deepslate": "block/reinforced_deepslate_side",
    "repeating_command_block": "block/repeating_command_block_side",
    "respawn_anchor": "block/respawn_anchor_side0",
    "rose_bush": "block/rose_bush_top",
    "scaffolding": "block/scaffolding_side",
    "sculk_catalyst": "block/sculk_catalyst_side",
    "sculk_sensor": "block/sculk_sensor_side",
    "sculk_shrieker": "block/sculk_shrieker_side",
    "shelf_mushroom": "block/shelf_mushroom_stage0",
    "shield": "entity/shield/base",
    "small_dripleaf": "block/small_dripleaf_top",
    "smithing_table": "block/smithing_table_top",
    "smoker": "block/smoker_front",
    "smooth_quartz_slab": "block/quartz_block_side",
    "smooth_quartz_stairs": "block/quartz_block_side",
    "smooth_red_sandstone_slab": "block/red_sandstone",
    "smooth_red_sandstone_stairs": "block/red_sandstone",
    "smooth_sandstone_slab": "block/sandstone",
    "smooth_sandstone_stairs": "block/sandstone",
    "sticky_piston": "block/piston_top_sticky",
    "stonecutter": "block/stonecutter_saw",
    "sunflower": "block/sunflower_front",
    "test_block": "block/test_block_start",
    "tnt": "block/tnt_side",
    "trial_spawner": "block/trial_spawner_side_inactive",
    "vault": "block/vault_side_off",
    "verdant_froglight": "block/verdant_froglight_side",
    "waxed_cut_copper_slab": "block/cut_copper",
    "waxed_cut_copper_stairs": "block/cut_copper",
    "waxed_exposed_cut_copper_slab": "block/exposed_cut_copper",
    "waxed_exposed_cut_copper_stairs": "block/exposed_cut_copper",
    "waxed_weathered_cut_copper_slab": "block/weathered_cut_copper",
    "waxed_weathered_cut_copper_stairs": "block/weathered_cut_copper",
    "waxed_oxidized_cut_copper_slab": "block/oxidized_cut_copper",
    "waxed_oxidized_cut_copper_stairs": "block/oxidized_cut_copper",
}

SHAPE_SUFFIXES = (
    "_fence_gate",
    "_pressure_plate",
    "_stained_glass_pane",
    "_glass_pane",
    "_concrete_stairs",
    "_concrete_slab",
    "_wool_stairs",
    "_wool_slab",
    "_slab",
    "_stairs",
    "_wall",
    "_button",
    "_fence",
    "_carpet",
)

PLURAL_TEXTURES = {
    "brick": "bricks",
    "deepslate_brick": "deepslate_bricks",
    "end_stone_brick": "end_stone_bricks",
    "nether_brick": "nether_bricks",
    "mud_brick": "mud_bricks",
    "stone_brick": "stone_bricks",
    "red_nether_brick": "red_nether_bricks",
    "deepslate_tile": "deepslate_tiles",
    "cinnabar_brick": "cinnabar_bricks",
    "sulfur_brick": "sulfur_bricks",
    "resin_brick": "resin_bricks",
}


def catalog_ids() -> list[str]:
    source = (ROOT / "src" / "inventory_crafting.rs").read_text(encoding="utf-8")
    start = source.index("pub fn all_creative_items()")
    end = source.index("\npub fn display_name", start)
    values = re.findall(r'^\s+"([a-z0-9_]+)",\s*$', source[start:end], re.MULTILINE)
    if not values or len(values) != len(set(values)):
        raise RuntimeError("Creative catalog is empty or contains duplicate IDs")
    return values


def add(candidates: list[str], path: str) -> None:
    if path not in candidates:
        candidates.append(path)


def texture_candidates(item_id: str) -> list[str]:
    candidates: list[str] = []
    if item_id in TEXTURE_OVERRIDES:
        add(candidates, TEXTURE_OVERRIDES[item_id])
    add(candidates, f"item/{item_id}")
    add(candidates, f"block/{item_id}")

    if item_id.endswith("_banner"):
        add(candidates, f"map/decorations/{item_id}")
        add(candidates, "entity/banner/banner_base")
    if item_id.endswith("_bed"):
        color = item_id[:-4]
        add(candidates, f"block/{color}_bed_foot_east")
        add(candidates, f"block/{color}_bed_head_east")
        add(candidates, "block/straw_bed")

    for suffix in SHAPE_SUFFIXES:
        if not item_id.endswith(suffix):
            continue
        base = item_id[: -len(suffix)]
        for material_suffix in (
            "",
            "_planks",
            "_wool",
            "_concrete",
            "_concrete_powder",
            "_terracotta",
            "_stained_glass",
            "_bricks",
            "_brick",
            "_block",
            "_log",
            "_stem",
        ):
            add(candidates, f"block/{base}{material_suffix}")
        if base.endswith("_brick"):
            add(candidates, f"block/{base}s")

    if item_id.endswith("_wood"):
        base = item_id[:-5]
        for texture in (f"{base}_log", f"{base}_log_top", f"{base}_planks"):
            add(candidates, f"block/{texture}")
    if item_id.endswith("_hyphae"):
        base = item_id[:-7]
        for texture in (f"{base}_stem", f"{base}_stem_top"):
            add(candidates, f"block/{texture}")

    if item_id.endswith(("_slab", "_stairs", "_wall")):
        base = item_id.rsplit("_", 1)[0]
        add(candidates, f"block/{base}")
        if base.endswith("_brick"):
            add(candidates, f"block/{base}s")

    if item_id.startswith("waxed_"):
        unwaxed = item_id[len("waxed_") :]
        for texture in (unwaxed, f"{unwaxed}_side", f"{unwaxed}_top", f"{unwaxed}_front"):
            add(candidates, f"block/{texture}")
            add(candidates, f"item/{texture}")

    name = item_id[6:] if item_id.startswith("waxed_") else item_id
    for stem, plural in PLURAL_TEXTURES.items():
        if name == stem or name.startswith(stem + "_"):
            add(candidates, f"block/{plural}")

    if name.startswith("smooth_"):
        base = name[len("smooth_") :]
        for texture in (base, f"{base}_side", f"{base}_top"):
            add(candidates, f"block/{texture}")
        if base == "quartz":
            add(candidates, "block/quartz_block_side")

    if item_id.endswith("_carpet"):
        add(candidates, f"block/{item_id[:-7]}_wool")
    if item_id.endswith("_stained_glass_pane"):
        color = item_id[: -len("_stained_glass_pane")]
        add(candidates, f"block/{color}_stained_glass")
        add(candidates, "block/glass_pane_top")
    if item_id.endswith(("_wool_slab", "_wool_stairs")):
        add(candidates, f"block/{item_id.rsplit('_', 2)[0]}_wool")
    if item_id.endswith(("_concrete_slab", "_concrete_stairs")):
        add(candidates, f"block/{item_id.rsplit('_', 2)[0]}_concrete")

    if item_id.endswith("_golem_statue"):
        metal = item_id.removesuffix("_golem_statue").removeprefix("waxed_")
        texture = {
            "copper": "copper_golem",
            "exposed_copper": "copper_golem_exposed",
            "weathered_copper": "copper_golem_weathered",
            "oxidized_copper": "copper_golem_oxidized",
        }.get(metal)
        if texture:
            add(candidates, f"entity/copper_golem/{texture}")
    if item_id.endswith("_chest") and "copper" in item_id:
        metal = item_id.removesuffix("_chest").removeprefix("waxed_")
        texture = {
            "copper": "copper",
            "exposed_copper": "copper_exposed",
            "weathered_copper": "copper_weathered",
            "oxidized_copper": "copper_oxidized",
        }.get(metal)
        if texture:
            add(candidates, f"entity/chest/{texture}")

    if item_id.startswith("infested_"):
        add(candidates, f"block/{item_id[len('infested_') :]}")
    return candidates


def run_imagemagick(command: list[str], data: bytes) -> bytes:
    result = subprocess.run(command, input=data, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if result.returncode:
        raise RuntimeError(result.stderr.decode("utf-8", errors="replace").strip())
    return result.stdout


def square_icon(texture_png: bytes, identify: str, convert: str, dimension_cache: dict[bytes, tuple[int, int]]) -> bytes:
    if texture_png not in dimension_cache:
        dimensions = run_imagemagick([identify, "-format", "%w %h", "-"], texture_png)
        width, height = map(int, dimensions.split())
        dimension_cache[texture_png] = (width, height)
    width, height = dimension_cache[texture_png]

    command = [convert, "-", "-strip", "-filter", "point"]
    if width > 0 and height > width and height % width == 0:
        command.extend(["-crop", f"{width}x{width}+0+0", "+repage"])
    command.extend(
        [
            "-resize",
            f"{ICON_SIZE}x{ICON_SIZE}",
            "-background",
            "none",
            "-gravity",
            "center",
            "-extent",
            f"{ICON_SIZE}x{ICON_SIZE}",
            "-depth",
            "8",
            "PNG32:-",
        ]
    )
    return run_imagemagick(command, texture_png)


def generate(pack_path: Path, output_path: Path) -> None:
    identify = shutil.which("identify")
    convert = shutil.which("convert")
    if not identify or not convert:
        raise RuntimeError("ImageMagick is required (both `identify` and `convert` must be on PATH)")

    ids = catalog_ids()
    output_path.parent.mkdir(parents=True, exist_ok=True)
    icon_sources: dict[str, str] = {}
    texture_cache: dict[str, bytes] = {}
    dimension_cache: dict[bytes, tuple[int, int]] = {}

    with zipfile.ZipFile(pack_path) as pack:
        available = {
            name[len(TEXTURE_PREFIX) : -4]
            for name in pack.namelist()
            if name.startswith(TEXTURE_PREFIX) and name.endswith(".png")
        }
        resolved: dict[str, bytes] = {}
        missing: list[str] = []
        for item_id in ids:
            candidates = texture_candidates(item_id)
            source = next((path for path in candidates if path in available), None)
            if source is None:
                missing.append(item_id)
                continue
            archive_path = f"{TEXTURE_PREFIX}{source}.png"
            if source not in texture_cache:
                texture_cache[source] = pack.read(archive_path)
            resolved[item_id] = texture_cache[source]
            icon_sources[item_id] = archive_path

        if missing:
            raise RuntimeError(
                "No local Faithful texture could be assigned to these catalog IDs: "
                + ", ".join(missing)
            )

        manifest = {
            "minecraft_version": "Java 26.3",
            "icon_size": ICON_SIZE,
            "item_count": len(ids),
            "source_pack": pack_path.name,
            "source_pack_sha256": hashlib.sha256(pack_path.read_bytes()).hexdigest(),
            "source_textures": icon_sources,
        }
        with zipfile.ZipFile(output_path, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as icons:
            for item_id in ids:
                png = square_icon(resolved[item_id], identify, convert, dimension_cache)
                icons.writestr(f"{ICON_PREFIX}{item_id}.png", png)
            icons.writestr(
                "manifest.json",
                json.dumps(manifest, indent=2, sort_keys=True).encode("utf-8") + b"\n",
            )

    print(f"Wrote {len(ids)} local 64x64 item icons to {output_path}")
    print(f"Resolved sources: {len(texture_cache)} distinct Faithful textures; no runtime downloads.")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pack", type=Path, default=DEFAULT_PACK, help="local Faithful resource-pack ZIP")
    parser.add_argument("--output", type=Path, default=DEFAULT_OUTPUT, help="output icon archive")
    args = parser.parse_args()
    if not args.pack.is_file():
        parser.error(f"resource pack ZIP does not exist: {args.pack}")
    try:
        generate(args.pack, args.output)
    except (OSError, RuntimeError, zipfile.BadZipFile) as error:
        print(f"icon generation failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
