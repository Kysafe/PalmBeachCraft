# PalmBeachCraft — PalmBeach Engine (Rust / Bevy)

An executable, modular voxel-sandbox game built on the **PalmBeach Engine** (**Bevy 0.20.1**). It includes 12 smoothly blended seeded biomes (`Plains`, `Oak Forest`, `Birch Forest`, `Desert`, `Snowy Taiga`, `Mountains`, `Savanna`, `Badlands`, `Jungle`, `Cherry Grove`, `Swamp`, `Ice Spikes`), greedy-meshed chunk geometry with cross-boundary culling and vertex AO, background multi-threaded chunk streaming around the player, axis-separated AABB collision with water swimming and shore-exit jumping, DDA block mining/placement with tool-tier progression, a 3x3 crafting grid and quick-craft recipes, two-channel sky + torch/flowing-lava blocklight with cross-chunk border propagation, chunk-delta world saving under `saves/`, custom PBR + BSL post-processing shaders, optional Solari hardware raytracing/pathtracing (`VOXEL_RT=1`), **PalmBeachFSR** temporal super-resolution upscaling, configurable resolution / fullscreen / FPS frame limiter (`60` FPS to `VSync` / `Unlimited`), mod manifest discovery, and synthesized PCM cue buffers.

> Scope note: this is a playable sandbox and engine foundation, **not a 1:1 Minecraft clone**. A dedicated authoritative server executable and TCP protocol support headless hosting, connecting from the Multiplayer menu, downloading server-generated chunks, and sharing block edits in nearby chunks. Player avatars, chat, authentication, and permissions are not implemented yet; the Multiplayer / Realms screens are still an early co-op prototype. Entities/mobs, full vanilla block/item parity, native execution of OptiFine/Iris GLSL packs (`resourcepacks/Shader.zip`), and OS audio-device playback (currently `AudioState` holds synthesized PCM buffers without a playback backend dependency) are not implemented.

## Build and run

```powershell
cargo run
```

### Dedicated server (headless)

The server process is authoritative for chunk generation and block edits. From the game's Multiplayer menu, **Host Game** launches the sidecar server and opens that world locally; **Join Server** connects to an IP address and port. Clients download server-generated chunks, upload edits, and poll nearby chunks for changes. Player avatars, chat, authentication, and permissions are not implemented yet, so this is an early co-op prototype rather than a complete multiplayer release.

Build the game and the dedicated server executable:

```powershell
cargo build --release --bin palmbeachcraft --bin pbc-server
```

This produces `target/release/palmbeachcraft.exe` and `target/release/pbc-server.exe` on Windows (without `.exe` on Linux/macOS). Keep both executables together: the game's **Host Game** button starts `pbc-server` beside the game. The default multiplayer port is **21370**. Start a server manually (listens on `127.0.0.1:21370` for local testing, creates or loads `saves/server-world`):

```powershell
./target/release/pbc-server.exe
```

Or use the game executable in server mode and choose a world ID, seed, and address:

```powershell
./target/release/palmbeachcraft.exe --server --world my-world --seed 12345 --bind 0.0.0.0:21370
```

Existing worlds keep their saved seed; passing a different `--seed` for an existing world is rejected. Ctrl+C stops the server. Block changes are persisted immediately.

Protocol v1 uses one UTF-8 JSON request and response per line over TCP. Supported operations are `{"op":"ping"}`, `{"op":"get_chunk","cx":0,"cz":0}`, and `{"op":"set_block","x":0,"y":64,"z":0,"block":1}`. Chunk responses contain the server-generated flat block-ID array plus its dimensions. Bind to `127.0.0.1` for local testing; use `0.0.0.0` only when remote clients should be able to connect, and configure firewall access accordingly. Protocol v1 has no authentication or permissions yet: do not expose it to the public internet; any connected client can edit blocks.

To run the unit tests:

```powershell
cargo test
```

The renderer defaults to the Vulkan backend (`VOXEL_WGPU_BACKEND`). Override the backend if Vulkan is unavailable: `$env:VOXEL_WGPU_BACKEND = "dx12"` or `$env:VOXEL_WGPU_BACKEND = "gl"`, then run `cargo run` in that same PowerShell session.

Directories `mods/`, `resourcepacks/`, and `saves/` are created/used relative to the working directory. Settings are persisted to `settings.json`. The bundled `resourcepacks/Faithful 64x - Release 15.zip` is selected by default as the resource-pack base; override it in settings with `selected_pack`. Faithful's unmodified license is included as `FAITHFUL-LICENSE.txt` and inside the pack. **Asset credit:** Faithful 64x — Faithful Resource Pack contributors, [faithfulpack.net](https://faithfulpack.net), Java release listed for 26.3. The Faithful license permits use and distribution with visible credit and the license/link included ([license](https://faithfulpack.net/license)).

### Controls
- **WASD**: Move | **Space**: Jump / Swim up / Creative ascend | **Shift**: Sprint / Creative descend
- **LMB**: Mine / break block | **RMB**: Place blocks or use buckets (or open crafting UI when clicking a Crafting Table)
- Right-click an empty bucket on a source block of water/lava to collect it; a filled bucket places a source, then flows and spreads. Water sources can replenish a 2×2 pool; flowing lava meeting water makes smooth stone, while flowing water makes cobblestone against flowing lava or obsidian against a lava source. Pouring lava hisses.
- **1–9 / Mouse Wheel**: Select hotbar slot
- **E**: Open/close inventory and 3x3 crafting grid
- **Esc**: Pause & Settings menu (Save World, Creative/Survival toggle, Render Distance, FOV, Day Speed, Shaders & Quality Profile, Mods)
- **Ctrl+S**: Quick-save world | **F3**: Debug overlay (FPS, coordinates, chunk, biome, mode, health/hunger)

## Resource packs

The loader accepts an unpacked Java resource pack directory or `.zip`, selected via `selected_pack` in `settings.json`, under `resourcepacks/`. Startup decodes block and item textures and builds a **42x42** nearest-filtered block atlas (64px tiles) plus companion tangent-space normal/height and ORM (AO, roughness, metallic) atlases. The generated Java 26.3 block catalog uses a checked-in face-texture map produced from Mojang blockstates/models; it selects each block's registry default state, applies blockstate quarter-turns, assigns the most common model texture to each axis used by the simplified voxel mesh, and preserves the distinct upper/lower sprites of double-height plants. The map is not a full model renderer: element rotations, `uvlock`, random/runtime block states, and exact vanilla geometry are not represented. Missing pack-specific model textures fall back to that block's base texture/icon. Animated `.png.mcmeta` sequences are packed into spare atlas cells with per-frame durations, shared timing for the main and shadow/cutout passes, and optional interpolation in the main pass. The generator is reproducible with `python3 tools/generate_generated_block_texture_map.py --assets-zip <mcmeta-26.3-assets.zip> --registry <minecraft-26.3-blocks.json>`; the checked-in map records the Java 26.3 asset revision. The loader searches `assets/minecraft/textures/{block,item}/...png` and legacy plural `blocks/` / `items/` fallbacks, decodes PNG/JPEG, reports missing files, and uses synthesized fallback tiles when needed. Alpha inspection separates opaque, cutout, and translucent textures (`VoxelMaterial` handles opaque/cutout terrain, translucent animated water, and animated opaque lava).

The Creative catalog contains **1,661 unique inventory IDs**: all **1,657 non-air item IDs** in the Java 26.3 registry, plus four legacy PalmBeachCraft IDs (`flower_red`, `flower_yellow`, `pebbles`, and `small_rock`). The registry names were cross-checked against independent 26.3 data snapshots ([Flei/Firn, generated from the server JAR](https://github.com/Flei-123/Firn/blob/b21ab2f44609948c7471dc085542e1a367ac81f4/tools/mcgen/data_extra/pc/26.3/items.json) and [a Prismarine-compatible 26.3 snapshot](https://github.com/DuGueDark/minecraft-data/blob/0dac6b8de419195abd4ee95b8c1606ea6d1f73b3/data/pc/26.3/items.json)); the 26.1 data list is not used as a substitute. Placeable IDs are intersected with the [Java 26.3 block registry](https://github.com/Flei-123/Firn/blob/main/tools/mcgen/data_extra/pc/26.3/blocks.json). Every catalog ID has a bundled 64×64 icon in `assets/creative_item_icons.zip`, derived from the included Faithful 64x Release 15 textures. The icon archive is compiled into the app and serves as the offline fallback; the selected local resource pack can override item/block textures when available. No runtime download is required. Animated clock/compass frames, map artwork, overlays, and model-state textures are grouped under one item rather than shown as duplicates. The catalog scrolls with the mouse wheel. **1,128 Creative IDs match Java 26.3 block definitions**, and four legacy PalmBeachCraft decorations remain supported, for **1,132 placeable block items** total. Of the 533 IDs without a same-named Java block entry, four are existing PalmBeachCraft decorations; the other 529 remain inventory-only. Colliding blocks use voxel-cell collision and a cube or simple existing special mesh; non-colliding entries use simplified decoration geometry. Exact vanilla models, block states, and other item behaviors remain outside the current game scope. Rebuild the icon archive with `python3 tools/generate_creative_item_icons.py` (requires ImageMagick `identify` and `convert`).

### Debug block showcase seed

In **Generate New World**, enter `debug` (or `pbc-debug`) as the seed to generate the showcase world. Its numeric seed is `0x5042434445425547` (`5783258831995950407`). It creates an infinite flat stone floor and places all **1,132 placeable block types** in a regular 32-column grid around the spawn area, with the player facing the display. The layout is generated deterministically in every chunk, so it remains intact when the world is reopened or streamed.

Minimal directory layout:

```text
resourcepacks/MyPack/pack.mcmeta
resourcepacks/MyPack/assets/minecraft/textures/block/stone.png
resourcepacks/MyPack/assets/minecraft/textures/item/stick.png
```

Example metadata for the target version:

```json
{"pack":{"description":"For Java 26.3","min_format":[97,1],"max_format":97}}
```

## Shaders & lighting

- Built-in Bevy WESL/WGSL shaders live in `assets/shaders/` (`voxel_shader.wesl`, `voxel_vertex.wesl`, `sky_shader.wesl`, `bsl_post.wesl`).
- `ShaderProfile` (`Low`, `Medium`, `High`, `Ultra`) controls bloom, shadow map resolution (`1024`–`4096`), Gaussian shadow filtering, PBR normal/ORM sampling, volumetric fog, and depth-of-field.
- Two-channel voxel light (sunlight + blocklight from torches and placed lava blocks) propagates across loaded chunks on initial load, chunk streaming, and block edits.

## Mods

Each `mods/<id>/mod.toml` can declare `id`, `name`, `version`, `author`, `enabled`, and `priority`. Optional `blocks.json` is a JSON array of definitions with `id`, `hardness`, `solid`, `transparent`, `light`, `drop_item`, and `texture`; optional `recipes.json` is a JSON array of recipe records. Invalid files are recorded as diagnostics, not fatal errors.
