#!/usr/bin/env python3
"""Generate per-face texture paths from Java blockstates and block models.

Example (using the 26.3 vanilla assets snapshot):
  python3 tools/generate_generated_block_texture_map.py \
    --assets-zip /tmp/mcmeta-26.3.zip \
    --registry /tmp/minecraft-26.3-blocks.json

The committed output records the exact source revision in its header. This tool
uses only Python's standard library so the generated mapping can be reproduced
without adding build-time dependencies. It reduces each block's default-state
model to one dominant texture per axis for the game's simplified voxel meshes;
it does not reproduce arbitrary model geometry, element rotations, uvlock, or
runtime/random block-state variation.
"""
from __future__ import annotations

import argparse
import json
import re
import zipfile
from collections import Counter
from pathlib import Path
from typing import Any

SOURCE_REVISION = "misode/mcmeta@79962f2b091fb6213b425b277a8725d737f3def8"
FACE_ORDER = ("east", "west", "up", "down", "south", "north")
# Heads/skulls are block entities: their block models carry no elements, so the
# generic pipeline cannot resolve any faces. Map them to the full creature skin
# texture instead of falling back to the item icon.
HEAD_SKINS = {
    "creeper_head": "entity/creeper/creeper",
    "dragon_head": "entity/enderdragon/dragon",
    "piglin_head": "entity/piglin/piglin",
    "player_head": "entity/steve/steve",
    "skeleton_skull": "entity/skeleton/skeleton",
    "wither_skeleton_skull": "entity/skeleton/wither_skeleton",
    "zombie_head": "entity/zombie/zombie",
}
FACE_NORMALS = {
    "east": (1, 0, 0),
    "west": (-1, 0, 0),
    "up": (0, 1, 0),
    "down": (0, -1, 0),
    "south": (0, 0, 1),
    "north": (0, 0, -1),
}
NORMAL_FACES = {normal: face for face, normal in FACE_NORMALS.items()}
TWO_BLOCK_PLANTS = {
    "large_fern",
    "lilac",
    "peony",
    "rose_bush",
    "sunflower",
    "pitcher_plant",
    "tall_grass",
    "tall_dry_grass",
}


class AssetSource:
    def __init__(self, root: Path | None, archive_path: Path | None) -> None:
        self.root = root
        self.archive = zipfile.ZipFile(archive_path) if archive_path else None
        self.cache: dict[str, Any] = {}
        self.prefix = ""
        if self.archive:
            asset_paths = [
                name for name in self.archive.namelist()
                if "assets/minecraft/" in name
            ]
            if asset_paths and not asset_paths[0].startswith("assets/minecraft/"):
                self.prefix = asset_paths[0].split("assets/minecraft/", 1)[0]

    def read_json(self, relative_path: str) -> Any | None:
        if relative_path not in self.cache:
            try:
                if self.archive:
                    data = self.archive.read(self.prefix + relative_path)
                else:
                    assert self.root is not None
                    data = (self.root / relative_path).read_bytes()
                self.cache[relative_path] = json.loads(data)
            except (OSError, KeyError, json.JSONDecodeError):
                self.cache[relative_path] = None
        return self.cache[relative_path]

    def read_model(self, model_name: str, stack: tuple[str, ...] = ()) -> tuple[dict[str, Any], list[Any]] | None:
        model_name = model_name.removeprefix("minecraft:")
        path = f"assets/minecraft/models/{model_name}.json"
        if path in stack:
            return None
        cache_key = f"model:{path}"
        cached = self.cache.get(cache_key)
        if cached is not None:
            textures, elements = cached
            return dict(textures), list(elements)

        model = self.read_json(path)
        if not isinstance(model, dict):
            return None

        textures: dict[str, Any] = {}
        elements: list[Any] = []
        parent = model.get("parent")
        if isinstance(parent, str):
            resolved_parent = self.read_model(parent, stack + (path,))
            if resolved_parent:
                parent_textures, parent_elements = resolved_parent
                textures.update(parent_textures)
                elements = list(parent_elements)
        if isinstance(model.get("elements"), list):
            elements = model["elements"]
        if isinstance(model.get("textures"), dict):
            textures.update(model["textures"])

        self.cache[cache_key] = (dict(textures), list(elements))
        return textures, elements


def read_catalog_ids(path: Path) -> list[str]:
    return re.findall(r'item_id: "([^"]+)"', path.read_text(encoding="utf-8"))


def registry_defaults(block: dict[str, Any]) -> dict[str, str]:
    """Decode a block's exact default property values from its state-ID range."""
    states = block.get("states", [])
    offset = int(block.get("defaultState", block.get("minStateId", 0))) - int(
        block.get("minStateId", 0)
    )
    values: dict[str, str] = {}
    for index, state in enumerate(states):
        count = int(state.get("num_values", 1))
        stride = 1
        for later in states[index + 1 :]:
            stride *= int(later.get("num_values", 1))
        value_index = (offset // stride) % count
        if state.get("type") == "bool":
            possible_values = ("true", "false")
        elif state.get("values"):
            possible_values = tuple(str(value).lower() for value in state["values"])
        else:
            possible_values = tuple(str(value) for value in range(count))
        if value_index >= len(possible_values):
            raise ValueError(f"bad default state encoding for {block.get('name')}")
        values[str(state["name"])] = possible_values[value_index]
    return values


def parse_variant_key(key: str) -> dict[str, str]:
    result: dict[str, str] = {}
    for pair in key.split(","):
        if "=" in pair:
            name, value = pair.split("=", 1)
            result[name] = value
    return result


def selected_variant(
    variants: dict[str, Any], defaults: dict[str, str], forced: dict[str, str] | None = None
) -> list[dict[str, Any]]:
    forced = forced or {}
    matches: list[tuple[int, int, Any]] = []
    for order, (key, value) in enumerate(variants.items()):
        properties = parse_variant_key(key)
        if any(properties.get(name) != expected for name, expected in forced.items()):
            continue
        effective_defaults = dict(defaults)
        effective_defaults.update(forced)
        if any(
            name in effective_defaults and effective_defaults[name] != value
            for name, value in properties.items()
        ):
            continue
        if any(name not in properties for name in forced):
            continue
        matches.append((len(properties), -order, value))

    if not matches:
        return []
    value = max(matches, key=lambda entry: (entry[0], entry[1]))[2]
    if isinstance(value, list):
        return [entry for entry in value if isinstance(entry, dict)]
    return [value] if isinstance(value, dict) else []


def condition_matches(condition: Any, defaults: dict[str, str]) -> bool:
    if not isinstance(condition, dict):
        return False
    if "OR" in condition:
        return any(condition_matches(child, defaults) for child in condition["OR"])
    if "AND" in condition:
        return all(condition_matches(child, defaults) for child in condition["AND"])
    for name, expected in condition.items():
        actual = defaults.get(name)
        if actual is None and name in {"north", "south", "east", "west", "up", "down"}:
            actual = "false"
        if actual is None or actual not in str(expected).lower().split("|"):
            return False
    return True


def model_entries(
    state: dict[str, Any], defaults: dict[str, str], forced: dict[str, str] | None = None
) -> list[dict[str, Any]]:
    entries: list[dict[str, Any]] = []
    variants = state.get("variants")
    if isinstance(variants, dict):
        entries.extend(selected_variant(variants, defaults, forced))

    multipart = state.get("multipart")
    if isinstance(multipart, list):
        for part in multipart:
            if not isinstance(part, dict):
                continue
            if "when" not in part or condition_matches(part["when"], defaults):
                apply = part.get("apply", [])
                entries.extend(apply if isinstance(apply, list) else [apply])
    return [entry for entry in entries if isinstance(entry, dict)]


def resolve_texture(value: Any, textures: dict[str, Any]) -> str | None:
    seen: set[str] = set()
    while isinstance(value, str) and value.startswith("#") and value[1:] not in seen:
        key = value[1:]
        seen.add(key)
        value = textures.get(key)
    if isinstance(value, dict):
        value = value.get("sprite") or value.get("texture")
    if not isinstance(value, str):
        return None
    if ":" in value:
        namespace, value = value.split(":", 1)
        if namespace != "minecraft":
            return None
    value = value.strip("/")
    return value if value.startswith(("block/", "entity/")) else None


def rotate_face(face: str, x_rotation: int, y_rotation: int) -> str:
    vector = list(FACE_NORMALS.get(face, (0, 0, 0)))
    for _ in range((x_rotation // 90) % 4):
        x, y, z = vector
        vector = [x, z, -y]
    for _ in range((y_rotation // 90) % 4):
        x, y, z = vector
        # Minecraft's positive Y model rotation turns north toward east.
        vector = [-z, y, x]
    return NORMAL_FACES.get(tuple(vector), face)


def face_texture_counts(
    source: AssetSource, entries: list[dict[str, Any]]
) -> dict[str, Counter[str]]:
    counts = {face: Counter() for face in FACE_ORDER}
    for entry in entries:
        model_name = entry.get("model")
        if not isinstance(model_name, str):
            continue
        model = source.read_model(model_name)
        if not model:
            raise ValueError(f"missing model referenced by blockstate: {model_name}")
        textures, elements = model
        for element in elements:
            if not isinstance(element, dict):
                continue
            faces = element.get("faces", {})
            if not isinstance(faces, dict):
                continue
            for face, data in faces.items():
                if not isinstance(data, dict):
                    continue
                texture_path = resolve_texture(data.get("texture"), textures)
                if texture_path and face in counts:
                    world_face = rotate_face(face, int(entry.get("x", 0)), int(entry.get("y", 0)))
                    counts[world_face][texture_path] += 1
    return counts


def most_common_face_textures(counts: dict[str, Counter[str]]) -> list[str]:
    return [counts[face].most_common(1)[0][0] if counts[face] else "" for face in FACE_ORDER]


def most_common_model_texture(counts: dict[str, Counter[str]]) -> str:
    totals: Counter[str] = Counter()
    for face_counts in counts.values():
        totals.update(face_counts)
    return totals.most_common(1)[0][0] if totals else ""


def rust_string(value: str) -> str:
    return json.dumps(value, ensure_ascii=True)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    assets_group = parser.add_mutually_exclusive_group(required=True)
    assets_group.add_argument("--assets-root", type=Path, help="directory containing assets/minecraft")
    assets_group.add_argument("--assets-zip", type=Path, help="mcmeta-style zip of the vanilla assets tree")
    parser.add_argument("--registry", required=True, type=Path, help="Java block registry JSON")
    parser.add_argument(
        "--catalog", type=Path, default=Path("src/world/generated_block_catalog.rs")
    )
    parser.add_argument(
        "--output", type=Path, default=Path("src/world/generated_texture_map.rs")
    )
    args = parser.parse_args()

    source = AssetSource(args.assets_root, args.assets_zip)
    registry_rows = json.loads(args.registry.read_text(encoding="utf-8"))
    registry = {entry["name"]: entry for entry in registry_rows}
    item_ids = read_catalog_ids(args.catalog)
    output_rows: list[tuple[str, list[str], str, str]] = []
    missing_registry: list[str] = []
    missing_state: list[str] = []
    missing_default_variant: list[str] = []

    for item_id in item_ids:
        if item_id in HEAD_SKINS:
            skin = HEAD_SKINS[item_id]
            output_rows.append((item_id, [skin] * 6, "", ""))
            continue
        block = registry.get(item_id)
        if block is None:
            missing_registry.append(item_id)
            defaults: dict[str, str] = {}
        else:
            defaults = registry_defaults(block)
        state = source.read_json(f"assets/minecraft/blockstates/{item_id}.json")
        if not isinstance(state, dict):
            missing_state.append(item_id)
            output_rows.append((item_id, [""] * 6, "", ""))
            continue

        entries = model_entries(state, defaults)
        if not entries:
            missing_default_variant.append(item_id)
            output_rows.append((item_id, [""] * 6, "", ""))
            continue
        faces = most_common_face_textures(face_texture_counts(source, entries))

        plant_top = plant_bottom = ""
        if item_id in TWO_BLOCK_PLANTS:
            lower_entries = model_entries(state, defaults, {"half": "lower"})
            if not lower_entries:
                lower_entries = model_entries(state, defaults, {"half": "bottom"})
            upper_entries = model_entries(state, defaults, {"half": "upper"})
            if not upper_entries:
                upper_entries = model_entries(state, defaults, {"half": "top"})
            if lower_entries:
                plant_bottom = most_common_model_texture(face_texture_counts(source, lower_entries))
            if upper_entries:
                plant_top = most_common_model_texture(face_texture_counts(source, upper_entries))

        output_rows.append((item_id, faces, plant_top, plant_bottom))

    if missing_registry or missing_state or missing_default_variant:
        raise SystemExit(
            "incomplete Java 26.3 texture map: "
            f"registry={missing_registry[:8]}, blockstates={missing_state[:8]}, "
            f"default variants={missing_default_variant[:8]}"
        )

    lines = [
        f"// Generated from Mojang Java 26.3 blockstates/models ({SOURCE_REVISION}).",
        "// Row order matches GENERATED_BLOCKS; face order is east, west, up, down, south, north.",
        "// Each axis uses the most common face texture in the selected default-state model.",
        "// This map does not encode model geometry, element rotation, uvlock, or runtime state.",
        "// Empty paths fall back to the block-specific base texture/icon slot.",
        "use super::visuals::GeneratedBlockTexturePaths;",
        "",
        "pub const GENERATED_BLOCK_TEXTURE_PATHS: &[GeneratedBlockTexturePaths] = &[",
    ]
    for item_id, faces, plant_top, plant_bottom in output_rows:
        face_values = ", ".join(rust_string(path) for path in faces)
        lines.extend(
            [
                "    GeneratedBlockTexturePaths {",
                f"        item_id: {rust_string(item_id)},",
                f"        faces: [{face_values}],",
                f"        plant_top: {rust_string(plant_top)},",
                f"        plant_bottom: {rust_string(plant_bottom)},",
                "    },",
            ]
        )
    lines.append("];\n")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text("\n".join(lines), encoding="utf-8")
    print(
        f"wrote {args.output}: {len(output_rows)} blocks; "
        f"{sum(bool(any(path for path in row[1])) for row in output_rows)} have model face textures"
    )


if __name__ == "__main__":
    main()
