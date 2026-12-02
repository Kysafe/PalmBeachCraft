# Sparse empty Skyblock regions

The local Skyblock streamer replaces confirmed all-air, fully skylit, unlit-by-
blocks chunks with coordinate-only entries in `VoxelWorld::known_empty`. F3
`Loaded` is the number of resident dense chunks, while `Empty markers` reports
these small metadata entries separately. This is not merely a HUD filter.

- Results are compacted only **after** generation / saved-delta loading.
- Empty worker results skip meshing. Sparse results skip fluid activation, border
  lighting and mesh application; they hold no block or light arrays in the world.
- Dispatch recognizes both dense and sparse coordinates: a stationary player
  does not regenerate an already observed void chunk each frame.
- Sparse entries are evicted outside the same retained radius, and cleared when
  switching/resetting worlds. They are not put in the dense chunk cache.
- Reads return air with sky light 15. Writing air is a no-op. A real edit or fluid
  write materializes the chunk and an observed-empty neighbour halo. Edits mark
  the dense chunk dirty and use the existing world-save path.
- A one-chunk dense halo around content is intentional: current meshing and light
  propagation expect dense neighbours. Existing light/shadow data prevents
  compaction. These support chunks are still included in Loaded.
- Empty geometry is a valid state; streamer bookkeeping is not reset every frame
  simply because there are no opaque mesh entities.

## Scope / limitations

This first step applies only to **local Skyblock**, not multiplayer mirrors or
normal terrain. It does not change server authority or fabricate unloaded areas.
At first visit generation/save loading still creates a transient dense result;
compaction occurs on integration. This is not yet a zero-allocation generator or
a sparse storage rewrite for all world types. Live edits removing the last block
are not immediately compacted: dirty saves and lighting must settle safely first;
reloading the saved empty result can compact it. Do not simply drop dirty chunks.

Tests added for sparse reads/no-op writes, materialization with neighbour halo,
retaining edited/lit results, multiplayer opt-out, and fluids in a formerly sparse
region. Rust syntax was parsed, but Cargo tests / game runtime were not executable
in the current environment (no Rust toolchain). No FPS improvement is claimed.

Manual test: open Skyblock, let streaming settle; Loaded should reflect content
and its halo, rather than the entire view-distance disk. Move away and return;
place blocks/torches outside the original island, flow water into newly observed
areas, save/reload, and verify edits, edge faces and lighting. Verify the same
flow after switching worlds and changing render distance. Capture RAM and frame
profiles before/after under identical settings to quantify the result.
