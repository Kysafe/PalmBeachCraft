# CPU streaming changes and validation

## Scope

- Block edits (mining, placement, doors and buckets) now invalidate mesh revisions
  and enqueue keys. They no longer build/upload meshes in the input system.
  Repeated edits coalesce before the existing streamer snapshots voxel data.
  The existing generation/revision checks discard stale worker results.
- The streamer runs after input edits. Voxel state/collision updates remain
  immediate; visual mesh updates are asynchronous and can lag under load.
- Automatic worker count uses available logical CPUs minus two, bounded to 1–32.
  Manual settings are also bounded by available CPUs. Settings apply on restart.
  On 8 logical CPUs auto selects 6 chunk workers, leaving headroom for the game
  and rendering. This does not guarantee simultaneous use of all 8 CPUs.
- Generation dispatch scales with workers instead of a fixed four jobs per frame.
  Queue capacity includes completed results waiting for upload. Generation and
  rebuild queues each have their own limit (at least twice the worker count).
- Main-thread upload limits and the existing 2.2 ms streaming budget are retained;
  generation dispatch checks the budget between jobs. This is a soft budget:
  indivisible uploads, lighting, and urgent rebuilds may exceed it.

- Result integration now takes at most twice the worker count per frame (up to
  64 results), rather than draining the entire channel in one Update. Pending
  bookkeeping remains intact until each result is consumed. This limits bursts
  by count, not by a hard duration.
- A generation job checks the world generation again after loading/generating
  voxel data, avoiding meshing if a world switch made its result obsolete.
- Solari opaque geometry is expanded/tangent-generated once and cloned for the
  second consumer, instead of doing the full conversion twice. Buffer storage
  remains duplicated; this is not a GPU memory optimization.
- Z-border snapshots copy contiguous X rows in bulk. X-border snapshots retain
  their strided gather. Snapshot shape and neighbor/light semantics are unchanged.

No nested per-chunk thread pool was added. Lighting propagation, physics, mesh
uploads, synchronous eviction saves and some startup paths still run on the game
thread. More workers cannot eliminate those bottlenecks or a GPU bottleneck.

## Checks in the sandbox

All four dependency-free `src/streaming_policy.rs` tests pass using:

```sh
rustc --edition=2021 --test src/streaming_policy.rs -o /tmp/pbc-policy-tests
/tmp/pbc-policy-tests
```

Full `cargo check --locked --offline` is blocked by missing registry packages
(first error: `bincode`). A temporary external vendor covers most, not all, locked
dependencies. No dependency versions or Cargo.lock were changed to accommodate it.
The new ChunkEntityMap regression test requires the full build and has not run.
The border-slice regression test also passed in an isolated rustc harness using
production BorderSlice methods and test body with minimal voxel fixtures
(16 × 384 × 16). This validates row layout/copying, not Bevy integration.
The Solari equality regression test was added but has not run without the full
dependency set. Rustfmt successfully parsed main.rs and world/mesh.rs; existing
formatting differences were not applied across those files. `git diff --check`
passes. There are no measured FPS/frame-time improvements for this patch yet.

## Required runtime comparison

Build base and changed versions in release mode on the same machine. Disable
VSync/FPS caps for diagnosis, use identical world copies, seed, resolution,
render distance and graphics settings, and restart after changing worker count.
For each scenario repeat at least three 60-second samples after warmup:

1. Stand still in a fully loaded world (checks idle overhead; low utilization is
   correct when there is no useful background work).
2. Travel a fixed route into new terrain, crossing chunk boundaries continuously.
3. Repeatedly place/mine blocks at chunk edges and corners; toggle doors and use
   water/lava buckets. Verify neighbor faces/light and the final state after
   rapid edits while an older rebuild is in flight.
4. Teleport, unload/reload chunks, and change worlds while workers are busy.
   Check that stale geometry never appears in a new world.

Compare 1, 2, 4, 6, 8 and auto workers (where supported). Record median, p95,
p99 and maximum frame time, per-thread CPU usage, GPU time, and F3/F4 pending/
ready counts. Queues should drain after travel stops, not grow indefinitely.
An isolated 1 ms increase in p99 is more important than a small mean FPS gain.
Test Raster first at low resolution to isolate CPU work, then repeat with RT.
The first stage of the built-in benchmark (the tunnel) pauses streaming and
alone cannot validate this change. The second stage now enables streaming. Do not infer CPU scaling solely from CPU utilization percentages.


## Two-stage built-in benchmark

The benchmark now automatically runs the original graphics showcase (unchanged
scene, route, 5-second warm-up and 60-second measurement), saves its report,
then clears the temporary scene/cache and runs a CPU/streaming flight. Stage two
has its own stationary 5-second warm-up, followed by a 60-second straight flight
at 64 blocks/second: X=4096, Y=256, Z=4096 to Z=256, looking forward/downward.
It uses the same fixed seed, constant daytime and the user's graphics settings.
Streaming uses normal gameplay budgets, not the enlarged pause-menu budgets,
while input remains blocked so the route is deterministic. This is a streaming
stress test with GPU rendering active, not an isolated CPU microbenchmark.

Reports end in `-gpu.txt` and `-cpu-streaming.txt`, with independent samples.
The second report includes sampled pending/ready/resident chunk counts, worker
count and frame-time p95 in addition to the existing p99/CPU/GPU statistics.
Escape writes the current partial report and returns to the menu; aborting the
first stage does not start the second. The first report remains available if
stage two is interrupted. Neither stage opens or saves a player world.

Five pure route/statistics/report-label tests passed in an isolated rustc harness
using the actual functions/test bodies. A Bevy-state streaming gate regression
was added but full build/test execution remains blocked by missing registry
packages. Runtime checks still needed: automatic transition, no tunnel entities
in stage two, fresh chunks appearing along the route, Esc during both warm-ups
and measurements, and starting a second complete run from the menu.
