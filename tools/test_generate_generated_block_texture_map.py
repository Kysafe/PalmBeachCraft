"""Small offline tests for the Java block texture-map generator."""
from __future__ import annotations

import json
import tempfile
import unittest
import zipfile
from pathlib import Path

from generate_generated_block_texture_map import (
    AssetSource,
    condition_matches,
    registry_defaults,
    rotate_face,
)


class TextureMapGeneratorTests(unittest.TestCase):
    def test_registry_defaults_decode_compound_state_offsets(self) -> None:
        block = {
            "name": "sample",
            "minStateId": 100,
            "defaultState": 105,
            "states": [
                {"name": "facing", "type": "enum", "num_values": 4,
                 "values": ["north", "east", "south", "west"]},
                {"name": "powered", "type": "bool", "num_values": 2},
            ],
        }
        self.assertEqual(
            registry_defaults(block), {"facing": "south", "powered": "false"}
        )

    def test_blockstate_quarter_turns_rotate_cardinal_faces(self) -> None:
        self.assertEqual(rotate_face("north", 0, 90), "east")
        self.assertEqual(rotate_face("east", 0, 90), "south")
        self.assertEqual(rotate_face("north", 0, 270), "west")
        self.assertEqual(rotate_face("up", 90, 0), "north")
        self.assertEqual(rotate_face("north", 0, 360), "north")

    def test_multipart_conditions_support_boolean_connectivity_properties(self) -> None:
        defaults = {"north": "false", "east": "side", "half": "lower"}
        self.assertTrue(condition_matches({"north": "false"}, defaults))
        self.assertTrue(condition_matches({"east": "side|up"}, defaults))
        self.assertTrue(
            condition_matches(
                {"OR": [{"north": "true"}, {"AND": [{"half": "lower"}, {"east": "side"}]}]},
                defaults,
            )
        )
        self.assertFalse(condition_matches({"north": "true"}, defaults))

    def test_model_inheritance_cache_is_not_mutated_by_children(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            models = root / "assets/minecraft/models/block"
            models.mkdir(parents=True)
            (models / "parent.json").write_text(
                json.dumps({"textures": {"side": "block/parent"}, "elements": []}),
                encoding="utf-8",
            )
            (models / "child.json").write_text(
                json.dumps(
                    {
                        "parent": "minecraft:block/parent",
                        "textures": {"side": "block/child"},
                    }
                ),
                encoding="utf-8",
            )
            source = AssetSource(root, None)
            self.assertEqual(source.read_model("minecraft:block/parent")[0]["side"], "block/parent")
            self.assertEqual(source.read_model("minecraft:block/child")[0]["side"], "block/child")
            self.assertEqual(source.read_model("minecraft:block/parent")[0]["side"], "block/parent")

    def test_cli_generates_default_faces_and_double_plant_halves(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            blockstates = root / "assets/minecraft/blockstates"
            models = root / "assets/minecraft/models/block"
            blockstates.mkdir(parents=True)
            models.mkdir(parents=True)

            (blockstates / "rotator.json").write_text(
                json.dumps({"variants": {"facing=east": {"model": "minecraft:block/orientable", "y": 90}}}),
                encoding="utf-8",
            )
            (blockstates / "sunflower.json").write_text(
                json.dumps(
                    {
                        "variants": {
                            "half=lower": {"model": "minecraft:block/sunflower_bottom"},
                            "half=upper": {"model": "minecraft:block/sunflower_top"},
                        }
                    }
                ),
                encoding="utf-8",
            )
            face_model = {
                "textures": {
                    "east": "block/east",
                    "west": "block/west",
                    "north": "block/north",
                    "south": "block/south",
                    "top": "block/top",
                    "bottom": "block/bottom",
                },
                "elements": [
                    {
                        "faces": {
                            "east": {"texture": "#east"},
                            "west": {"texture": "#west"},
                            "south": {"texture": "#south"},
                            "north": {"texture": "#north"},
                            "up": {"texture": "#top"},
                            "down": {"texture": "#bottom"},
                        }
                    }
                ],
            }
            (models / "orientable.json").write_text(json.dumps(face_model), encoding="utf-8")
            for half in ("bottom", "top"):
                (models / f"sunflower_{half}.json").write_text(
                    json.dumps(
                        {
                            "textures": {"sprite": f"block/sunflower_{half}"},
                            "elements": [
                                {"faces": {"north": {"texture": "#sprite"}}}
                            ],
                        }
                    ),
                    encoding="utf-8",
                )

            catalog = root / "catalog.rs"
            catalog.write_text(
                'item_id: "rotator"\nitem_id: "sunflower"\n', encoding="utf-8"
            )
            registry = root / "registry.json"
            registry.write_text(
                json.dumps(
                    [
                        {
                            "name": "rotator",
                            "minStateId": 0,
                            "defaultState": 1,
                            "states": [
                                {
                                    "name": "facing",
                                    "type": "enum",
                                    "num_values": 4,
                                    "values": ["north", "east", "south", "west"],
                                }
                            ],
                        },
                        {
                            "name": "sunflower",
                            "minStateId": 0,
                            "defaultState": 0,
                            "states": [
                                {
                                    "name": "half",
                                    "type": "enum",
                                    "num_values": 2,
                                    "values": ["lower", "upper"],
                                }
                            ],
                        },
                    ]
                ),
                encoding="utf-8",
            )
            output = root / "generated.rs"
            archive = root / "assets.zip"
            with zipfile.ZipFile(archive, "w") as zipped:
                for path in (root / "assets").rglob("*.json"):
                    zipped.write(path, path.relative_to(root).as_posix())

            from generate_generated_block_texture_map import main
            import sys
            from unittest.mock import patch

            args = [
                "generator",
                "--assets-zip", str(archive),
                "--registry", str(registry),
                "--catalog", str(catalog),
                "--output", str(output),
            ]
            with patch.object(sys, "argv", args):
                main()

            generated = output.read_text(encoding="utf-8")
            rotator_row = generated.split('item_id: "rotator"', 1)[1].split("    },", 1)[0]
            self.assertIn(
                'faces: ["block/north", "block/south", "block/top", "block/bottom", "block/east", "block/west"]',
                rotator_row,
            )
            sunflower_row = generated.split('item_id: "sunflower"', 1)[1].split("    },", 1)[0]
            self.assertIn('plant_top: "block/sunflower_top"', sunflower_row)
            self.assertIn('plant_bottom: "block/sunflower_bottom"', sunflower_row)


if __name__ == "__main__":
    unittest.main()
