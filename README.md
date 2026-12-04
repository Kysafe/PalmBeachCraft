# PalmBeachCraft

Explore **29 procedurally generated biomes**, build freely in Creative, or mine and craft your way through Survival. PalmBeachCraft is a voxel sandbox powered by the **PalmBeach Engine**, built with Rust and Bevy 0.20.1.

[Project website](https://kysafe.github.io/PalmBeachCraft/) · [Build and run](#build-and-run) · [Project license](LICENSE)

## Game features

| Feature | What you get |
| --- | --- |
| **29 biomes** | Explore seeded worlds with snowy taiga, alpine meadows, cherry groves, sand dunes, volcanic wastelands, deep oceans, and more. Discover caves, rivers, and structures such as cottages and ruined towers. |
| **Hardware ray tracing and path tracing** | Optional Bevy Solari lighting modes on supported GPUs and graphics backends. Raster rendering is available without hardware ray tracing. |
| **AMD FSR upscaling** | PalmBeachFSR offers quality and performance presets. Supported Windows + Vulkan setups can use AMD FidelityFX temporal upscaling (including FSR 3.1.6 and 4.1.2, depending on GPU support); other configurations can use spatial EASU/RCAS upscaling. |
| **Creative and Survival** | Fly and build in Creative, or manage health and hunger while mining, gathering, and crafting in Survival. Use buckets to move flowing water and lava. |
| **1,661 Creative items** | Browse the Creative inventory and build with **1,132 placeable block items**. Try the `debug` seed for a showcase of every placeable block type. |
| **Custom visuals** | Adjust graphics presets, render distance, field of view, and frame-rate limits. Use resource packs to change textures and Photo Mode to capture builds. |
| **World saves and early co-op** | Reopen locally saved worlds or host a world with the dedicated server. Connected players can share block edits. |
| **Data-driven mods** | Discover local mod manifests and load custom block and recipe definitions. |

> PalmBeachCraft is a playable sandbox, not a 1:1 Minecraft clone. Multiplayer is an early prototype: it has no synced player avatars, chat, authentication, or permissions. Full vanilla gameplay parity and native OptiFine/Iris GLSL shader pack support are outside the current scope.

## Build and run

```powershell
cargo run
```

To run the unit tests:

```powershell
cargo test
```

The renderer uses Vulkan by default. To override the saved graphics backend for a launch, set `$env:VOXEL_WGPU_BACKEND = "dx12"` or `$env:VOXEL_WGPU_BACKEND = "gl"`, then run `cargo run` in that same PowerShell session.

For development, run from the repository root. On Windows, resources are installed into the versioned AppData folder on launch (see Portable release below). Local worlds are stored in `saves/`; game options are saved in `settings.json`. Use Video Settings to select the rendering mode and upscaling preset.

### Controls
- **WASD**: Move | **Space**: Jump / Swim up / Creative ascend | **Shift**: Sprint / Creative descend
- **LMB**: Mine / break block | **RMB**: Place blocks or use buckets (or open crafting UI when clicking a Crafting Table)
- Right-click an empty bucket on a source block of water/lava to collect it; a filled bucket places a source, then flows and spreads. Water sources can replenish a 2×2 pool; flowing lava meeting water makes smooth stone, while flowing water makes cobblestone against flowing lava or obsidian against a lava source. Pouring lava hisses.
- **1–9 / Mouse Wheel**: Select hotbar slot
- **E**: Open/close inventory and 3x3 crafting grid
- **Esc**: Pause & Settings menu (Save World, Creative/Survival toggle, Render Distance, FOV, Day Speed, Shaders & Quality Profile, Mods)
- **Ctrl+S**: Quick-save world | **F3**: Debug overlay (FPS, coordinates, chunk, biome, mode, health/hunger)

## Dedicated server (headless)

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

## Resource packs

Faithful 64x is the bundled default. To use a different pack, put it in `resourcepacks/` and change `selected_pack` in `settings.json`.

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

## Graphics tuning and A/B tests

In **Video Settings → Quality and Performance**, you can mix these independent options. Existing saves and settings default to the old quality choices.

| Option | Choices and trade-offs |
| --- | --- |
| **Terrain** | With the **Raster** engine, switch **PBR → Lite** to keep atlas textures, cutouts, baked AO, daylight and torch light without Forward+ shading on voxel meshes. The terrain, water and glass will look flatter. Compatibility Mode always uses Lite; Solari always uses PBR. |
| **Post FX** | **Current** respects your saved camera AA and CAS; **No AA** skips camera AA; **Minimal** also skips camera CAS. BSL tonemapping and FSR remain available. Temporal FSR already replaces the camera AA/CAS passes, so these settings can produce identical results with it. |
| **Shadow LOD** | **Profile** preserves the original cascades. **72 m** uses three cascades, caps shadow maps at 2048 px, and uses hardware 2×2 filtering. **48 m** uses two cascades and caps maps at 1024 px. Both reduce distant raster shadows and have no effect on a run with shadows off. |

For a Raster baseline, use **PBR / Current**, FSR off and **Unlimited**. Run the same benchmark with **Lite**, then again with **Post FX: Minimal**, changing one option at a time. For a broader matrix, the two terrain paths, three Post FX levels and six FSR quality levels give 36 selectable combinations (some are equivalent when the upscaler already skips camera passes). Compare shadow LOD separately in **Raster** with shadows on. Use the actual window output resolution in the report, not the separately listed monitor mode; compare average and p99 frame times. The showcase is a static stress test, so repeat promising comparisons in a normal world with chunk streaming.

Hold **F3** to open the Performance Monitor (tap F3 to dismiss it). It shows the last 240 wall-clock frame times at most, the completed game `Update` schedule, and individual recent Bevy render CPU/GPU scopes. These scopes are not additive and do not measure presentation wait. During benchmark warm-up and the timed run, the monitor opens automatically on the left while test progress and the Escape hint appear on the right. The live monitor also reports worker count and chunk job backlog. Chunk workers generate, mesh, and prepare render-ready geometry; Bevy asset/ECS insertion and border lighting still run on the game thread. The tunnel benchmark pauses chunk streaming, so measure these changes in a regular world while moving across chunk boundaries.

**Graphics menu.** Display settings include brightness and GUI scale sliders. Advanced effects are grouped into Shaders and Post FX, Clouds, Ray Tracing, and Water. Shader presets change the managed effect switches and tuning; editing those settings shows **Custom** while preserving the base quality tier. RT and PT each remember their own direct-light samples, samples at each bounce, and maximum bounces. OpenGL uses **Compatibility Mode** (formerly Ultra Performance). On Windows and Linux, if the primary backends have no adapter at launch, the game attempts OpenGL. A compatible OpenGL driver is still required; this is not a software renderer.

**Fresh settings.** Raster starts with Lite terrain, basic lighting and minimal post-processing. Enable the shader pack and its effects for a richer Raster look. Solari starts on Lite, which includes nearby chunks in the ray-traced scene up to about 64 metres, with a one-chunk retention margin as you move. Distant terrain is still drawn at the configured render distance. It can receive ray-traced lighting, but geometry outside the RT scene does not cast RT shadows or appear in RT reflections. Balance and Pathtracing Overdrive use the full loaded RT scene. Solari requires the ray-tracing features exposed by the GPU driver and selected graphics backend.

**Terrain detail distance.** In **Video Settings → Quality and Performance**, **Render distance** sets the overall chunk radius and **Full detail** sets the inner radius. For example, a render distance of 14 and full detail of 6 let farther chunks use simpler meshing: they omit small decorations while keeping the same smooth corner lighting and ambient occlusion as nearby chunks. Blocks, fluid geometry, collision and saved world data remain unchanged. Set the full-detail slider to its leftmost position to disable the feature. Terrain LOD is disabled in Solari modes and the fixed benchmark scene; compare a repeatable route in a normal world. In the Performance Monitor, press **F4** to show or hide host usage by logical CPU, including during the benchmark.

**Chunk loading on pause.** Press **Esc** in a regular world to let the streamer use a larger per-frame budget and work in all directions, with nearby chunks first. In single-player, recently unloaded chunks have a bounded RAM cache (up to 96 chunks, roughly 37 MiB of voxel data). A cache hit skips terrain generation and disk delta reads; lighting and meshes are refreshed for the current neighbours. The F3 **CHUNK JOBS** line reports cache occupancy and hits. A miss still uses the seed and saved block deltas, and multiplayer fetches remain server-authoritative.

## Mods

Each `mods/<id>/mod.toml` can declare `id`, `name`, `version`, `author`, `enabled`, and `priority`. Optional `blocks.json` is a JSON array of definitions with `id`, `hardness`, `solid`, `transparent`, `light`, `drop_item`, and `texture`; optional `recipes.json` is a JSON array of recipe records. Invalid files are recorded as diagnostics, not fatal errors.

## License and third-party credits

**PalmBeachCraft's original code and project assets** are covered by the [PalmBeachCraft Noncommercial License](LICENSE). You can play, study, modify, host, and share them for noncommercial purposes, with attribution and the license preserved. Commercial use requires separate written permission. This is a source-available license, not an open-source license or a public-domain dedication; the [project website](https://kysafe.github.io/PalmBeachCraft/) is its official home, not a transfer of rights.

Third-party material is not covered by the PalmBeachCraft license:

- **Faithful 64x — Release 15 (Java 26.3)** by the Faithful Resource Pack contributors ([faithfulpack.net](https://faithfulpack.net)) is the default texture pack. The bundled Creative icon archive also contains textures derived from it. See the [unmodified Faithful license](licenses/FAITHFUL-LICENSE.txt) or the [official terms](https://faithfulpack.net/license) for permissions, attribution requirements, and restrictions.
- **AMD FidelityFX** components use the [bundled AMD license](vendor/amd_fidelityfx/LICENSE.txt).
- **VT323** uses the [SIL Open Font License](assets/fonts/OFL-VT323.txt).
- **Other third-party assets**, including C418’s *Minecraft – Volume Alpha* tracks and cover art, are not relicensed here. Check their applicable terms and obtain permission where required before reusing or redistributing them.

### Portable release (assets included)

`cargo build` builds executables; it does **not** bundle the complete asset tree
or your selected local texture packs. On Windows, from the repository root:

```powershell
cargo build --release --bin palmbeachcraft --bin pbc-server
python tools/package_portable.py --include-local-content
```

Copy the **entire** `dist/PalmBeachCraft/` folder to the destination computer,
not just the EXE. The script includes `assets/` (shaders, textures, fonts, sounds,
music, etc.), both executables, Windows FidelityFX DLLs and licenses.
`--include-local-content` also copies local resource packs, mods, inactive shader
packs and `settings.json`; omit it for a clean configuration. Saves and logs
are never copied. Absolute paths in local settings may need adjusting.
The output must be a new folder: use `--output dist/PalmBeachCraft-new` for a
subsequent package. Custom Cargo target directories use `--binary-dir <path>`.
Third-party content retains its original licensing; do not redistribute bundled
music/packs without the required permission.

On Windows the game installs resources into
`%APPDATA%\PalmbeachCraft\<version-without-dots>\` before starting Bevy.
The version comes from Cargo.toml: `0.1` → `01`, `0.11` → `011`, and the current
`0.1.0` → `010`. A version marker prevents accidentally mixing distinct versions
whose names become identical after removing dots (for example 0.11 and 0.1.1).

The initial source is the complete package beside the executable, the working
directory, or a development checkout above target/. Built-in assets are checked
by content and updated from that source; this adds disk reads at startup, not
in the frame loop. Local packs/mods/settings are copied only when missing, never
overwritten. Existing saves are not migrated automatically; copy the desired
worlds manually into the version's saves/ folder while the game is closed.
Subsequent launches can use already installed assets even without a source tree.
The first launch still needs the package: assets are not embedded in the EXE.

Settings, saves, screenshots, benchmark results and diagnostic logs now belong
to that versioned AppData folder. The launcher also installs both EXEs and AMD
DLLs there; direct EXE startup only installs resources. `PBC_DATA_DIR` is an explicit developer override that bypasses
installation and uses the supplied complete data root directly. Non-Windows
systems retain the previous package/working-directory resolution. The standalone
server retains its working-directory behavior; a server launched by the game
inherits the selected data directory.

### Automatic CPU/chunk diagnostic logs

No PowerShell redirection is necessary:

```powershell
.\dist\PalmBeachCraft\palmbeachcraft.exe --profile-cpu
```

Or double-click `Profile-CPU.cmd` in a Windows portable package. The existing
`PBC_CPU_PROFILE=1` environment variable also works. At startup the app creates
`%APPDATA%\PalmbeachCraft\010\debug_reports\chunk-apply-<timestamp>-<pid>.log`
for the current Windows version (or `debug_reports/` in an overridden/non-Windows data root)
and prints its absolute path. If that folder is not writable, it tries the OS
temporary directory under `PalmBeachCraft-debug`. Logs contain CPU/schedule,
chunk-apply and FSR audit diagnostics, **not all Bevy/application output**.
The selected AppData or overridden data folder must be writable.
Normal runs without profiling do not create these files.

### Local version launcher (Windows)

The portable package now includes **Launcher.cmd**: a small Windows Forms
launcher with a version selector (currently 0.1), local package folder selection,
**ZAINSTALUJ → GRAJ**, **Napraw**, installation progress, CPU profiling, and
buttons for version data/logs. Start it after creating
the package with the commands above. No Python is needed to run the packaged
launcher; Python is only used by the packaging tool. Installation verifies SHA256
and sizes from the package manifest, preserves existing settings/packs/saves,
and runs the installed EXE with the version directory as its working directory.
The launcher is copied to `%APPDATA%\PalmbeachCraft\Launcher` and a Menu Start
shortcut is created. Once installed, the original package is not required to play
(keep a copy if you want to repair). Older packages must be rebuilt to include
the new checksummed manifest. Hashes detect corruption, not publisher authenticity.

The version catalog is `versions.json`, separate from the UI. It supports local
folders now; future server/GitHub downloading requires a new source provider,
not a hardcoded UI rewrite. Details and Windows smoke-test checklist:
[`launcher/README.md`](launcher/README.md).

### Test launcher: GitHub resources and local/Drive executables

Run `launcher/Launcher.cmd` after building both release EXEs; Python packaging
is no longer required for this mode. Both **0.1** and **latest** currently fetch
resources and vendor DLLs from GitHub `main`. They install separately into `010`
and `latest`; Play works offline, while **Aktualizuj** explicitly fetches again.
Executables default to local `target/release`; a direct HTTPS ZIP with SHA256
can be configured for Google Drive releases. No release URL is configured yet.
See [setup and limitations](launcher/docs/github-sources.md). This supersedes
the local-only launcher instructions above. Windows runtime testing is pending.

### Native Rust launcher (new primary UI)

Build independently with `cargo build --release --manifest-path launcher/Cargo.toml`.
Run `launcher/target/release/pbc-launcher.exe` (Windows) or `pbc-launcher` (Linux),
not Launcher.cmd. Local/Cloud installation, CPU profiling, a local player display
name, and a toggleable game stdout/stderr panel are implemented in this crate.
The UI embeds the game's title logo and uses earth/grass/pink colors. Windows
launches without a console. Native builds/platform smoke tests are pending.
The packager includes the native executable when it has already been built.
See [native launcher instructions and limits](launcher/README.md). Legacy PowerShell
scripts remain available but do not implement these new native UI controls.

### Mapa lokalizacji plików (dla rozwoju i diagnostyki)

Zobacz [`docs/file-locations.md`](docs/file-locations.md): źródła zasobów,
katalogi instalacji i danych użytkownika, pliki launchera, różnice klient/serwer
oraz checklistę aktualizacji pakowania po dodaniu nowych plików.

### Windows: build everything and install the launcher

Run `Build-All.bat` from the repository (double-click, or `Build-All.bat --no-pause`
for automation). It builds the game/server and then the independent native launcher,
stopping on the first error. On Windows the native launcher installs its own EXE
into `%APPDATA%/PalmbeachCraft/Launcher` on first start, creates a Desktop shortcut
and relaunches the installed copy. After successful installation, its downloaded
EXE is no longer needed. See `launcher/README.md` for upgrade/catalog handling
and bootstrap limitations; Windows runtime verification remains pending.

### RT/FSR synchronization audit

See [`docs/rt-fsr-sync-audit.md`](docs/rt-fsr-sync-audit.md) for the corrected FSR
provider-fallback lifecycle, independent RT/upscaler selection and A/B procedure.
CPU profiling now logs explicit GPU-drain reasons and individual GPU diagnostic
scopes. Render-set profiling barriers require the separate opt-in environment
variable `PBC_PROFILE_RENDER_BARRIERS=1`; ordinary profiling leaves them disabled.
