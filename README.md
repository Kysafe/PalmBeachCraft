# Voxel Foundry (Rust / Bevy)

An executable, modular voxel-sandbox engineering slice built with Bevy 0.15. It includes smoothly interpolated seeded terrain with a drier spawn region, correctly positioned chunk meshes with cross-boundary face culling, background chunk generation/meshing around the player, chunk-radius eviction, axis-separated AABB collision and simple swim buoyancy, ambient/directional lighting, biome-tinted Faithful grass/leaves/water textures, keyboard-driven inventory/settings/mod panels, mod manifest discovery, inventory/recipe primitives, two-channel lighting helpers, chunk-delta persistence helpers, DDA raycasting helpers, and synthesized PCM cue data.

> Scope note: this is a playable prototype and systems foundation, **not a faithful 1:1 Minecraft clone**. Networking, full vanilla block/item catalog, block mining/placement and item pickup, a fully interactive crafting UI, actual audio-device playback, edited-chunk persistence hookup, and polished menu interactions are not implemented. Chunk generation and meshing are streamed on worker threads around the player; collision works within loaded chunks. The renderer packs selected resource-pack textures into a nearest-filtered atlas and assigns mesh UVs; transparency currently uses an alpha mask rather than separate opaque/cutout/translucent render pipelines.

## Build and run

```powershell
cargo run
```

The renderer defaults to the Vulkan backend to avoid a reported D3D12 swapchain/resource-state validation issue on some Windows drivers. Override the backend if Vulkan is unavailable: `$env:VOXEL_WGPU_BACKEND = "dx12"` or `$env:VOXEL_WGPU_BACKEND = "gl"`, then run `cargo run` in that same PowerShell session. Update the GPU driver if D3D12 continues to report `INVALID_SUBRESOURCE_STATE`.

Directories `mods/`, `resourcepacks/`, and `saves/` are created/used relative to the working directory. Settings are persisted to `settings.json`. The bundled `resourcepacks/Faithful 64x - Release 15.zip` is selected by default as the resource-pack base; override it in settings with `selected_pack`. Faithful's unmodified license is included as `FAITHFUL-LICENSE.txt` and inside the pack. **Asset credit:** Faithful 64x — Faithful Resource Pack contributors, [faithfulpack.net](https://faithfulpack.net), Java release listed for 26.3. The Faithful license permits use and distribution with visible credit and the license/link included ([license](https://faithfulpack.net/license)). Controls: **E** opens the inventory grid; **Esc** opens settings; **M** switches to Mods & Tweaks, **1–9** toggles a discovered mod, **O** opens `mods/`, **L** reloads its registry, and **P** opens `resourcepacks/`. In settings, **C** toggles creative/flight, **R** adjusts chunk radius, **=/-** adjusts the saved FOV value, and **T** toggles mute; **F3** shows debug stats.

## Resource packs

The loader accepts an unpacked Java resource pack directory or `.zip`, selected via `selected_pack` in `settings.json`, under `resourcepacks/`. Startup now decodes the Faithful block textures and builds a 3x3 nearest-filtered GPU atlas; chunk meshes carry matching UVs for grass, dirt, stone, oak log/leaves, and the first water animation frame. It also searches `assets/minecraft/textures/{block,item}/...png` and legacy plural `blocks/` / `items/` fallbacks, decodes PNG/JPEG, reports missing files, and uses a checker placeholder. Alpha inspection separates opaque, cutout (binary alpha), and translucent (partial alpha). Packs without a version field are warned about. The 26.3 release reference lists Java resource pack format **97.1**; the loader warns if declared `min_format` / `max_format` exclude it. Modern metadata uses both fields, e.g. `"min_format": [97, 1]`, `"max_format": 97`. Standard Java texture paths are `assets/minecraft/textures/block/` and `.../item/`; pack roots may be folders or ZIPs. Format and layout references: [26.3 release notes](https://minecraft.wiki/w/Java_Edition_26.3), [pack-format history](https://minecraft.wiki/w/Resource_pack_version), [Java pack layout guide](https://texturepackmaker.com/guides/make-a-texture-pack/). The project recognizes alpha-bearing textures as opaque, binary-alpha cutout, or partial-alpha translucent, but does not yet assign separate GPU render pipelines.

Minimal directory layout:

```text
resourcepacks/MyPack/pack.mcmeta
resourcepacks/MyPack/assets/minecraft/textures/block/stone.png
resourcepacks/MyPack/assets/minecraft/textures/item/stick.png
```

Example metadata for the target version (check the official release metadata when Mojang updates version rules):

```json
{"pack":{"description":"For Java 26.3","min_format":[97,1],"max_format":97}}
```

## Mods

Each `mods/<id>/mod.toml` can declare `id`, `name`, `version`, `author`, `enabled`, and `priority`. Optional `blocks.json` is a JSON array of definitions with `id`, `hardness`, `solid`, `transparent`, `light`, `drop_item`, and `texture`; optional `recipes.json` is a JSON array of recipe records. Invalid files are recorded as diagnostics, not fatal errors. Mod block definitions currently populate the registry; renderer and gameplay integration of custom block IDs is not yet complete.
