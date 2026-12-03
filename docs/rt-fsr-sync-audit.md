# RT / FSR synchronization audit — 2026-12-02

## Status

Static source audit; **not a GPU capture or a measured RTX 4080 benchmark**.
User observations: GPU scope sum 3.3 ms / frame 19 ms versus 9.6 ms / frame 26 ms.
The differences (15.7 and 16.4 ms) suggest a serial component but do not identify
it. The HUD sum is neither a complete GPU frame timestamp nor paired CPU work.
No specific FPS gain or hardware fault has been established.

## Confirmed code defect: fallback provider recreated every frame

In `src/render_engine/ffx_vk.rs`, `create_view_context` first tries the requested
provider ID and may retry `FFX_UPSCALER_VERSION` if that fails. Previously it stored
`requested_version: used_version`. `sync_views` compared that field against the
original requested ID. Whenever fallback succeeds with a different ID:

1. A working fallback context is created.
2. Next ExtractSchedule sees a provider mismatch despite unchanged user settings.
3. It destroys that context and creates another.
4. Both destruction and creation call `wait_gpu_idle` (wgpu poll + Vulkan idle).
5. The two-frame prepass warmup/history resets again; the spatial fallback may
   remain visible rather than the desired stable temporal path.

This is a real route to repeated full queue drains, driver work, allocation and
lost overlap. Whether the user's machine enters it needs the requested/actual
provider and creation/wait logs. It is not evidence that FSR itself always adds a
fixed 16 ms, nor proof that an RTX 4080 encounters this particular fallback.

**Fix:** `ProviderSelection` stores requested and actual IDs separately. Only a
new user request invalidates the provider. A successful fallback is reused.

A second path existed when both context-creation attempts failed: no view was
cached, so every subsequent frame attempted initialization and waited again.
**Fix:** remember failed `(camera, render size, output size, requested provider)`
requests. Retry only on a changed request or after disabling/re-enabling FSR.
A failed request follows the existing spatial fallback path.

## FSR was auto-selected, not technically required by RT

`GameSettings::step_render_engine` enabled FSR Quality when entering RT with FSR
Off, and disabled it on exit. `VOXEL_RT` overrides also selected a preset. But
`render_engine::fsr_active_for` already supports RT with Off, and RT maintains its
own required depth/motion prepasses.

**Change:** renderer switching and `VOXEL_RT` no longer rewrite the upscaler choice.
Explicit Off/Native AA/Quality/etc. survive engine switches. Existing saved FSR
settings are not reset. UI no longer promises a performance improvement simply
from enabling FSR. FSR Off renders at native output resolution and can cost MORE
GPU time in RT; this is an A/B control, not a blanket performance prescription.

## Synchronization that remains intentionally

- `wait_gpu_idle`: creating/destroying contexts, startup prewarm, preset/input-size
  changes, runtime destruction. These protect in-flight SDK resources and were
  **not removed**. Stable frames should not repeatedly recreate contexts.
- `dispatch_upscale`: encodes raw SDK commands and inserts a command buffer through
  Bevy RenderContext. There is no explicit `wait_gpu_idle` on that stable dispatch
  path. The Vulkan compute-write→read barrier is GPU ordering, not a CPU sleep.
- The SDK runtime uses a mutex. Lock acquisition and SDK dispatch CPU time are now
  separately profiled. This does not expose hidden synchronization inside SDK DLLs.
- Numeric FPS cap uses `pace_frame_rate`; Unlimited/VSync return without that sleep.
  Presentation may still block due to VSync, queue backpressure, driver settings or
  compositor. Our schedule brackets do NOT isolate acquire/present individually.
- The pinned Bevy sources include PipelinedRenderingPlugin in native DefaultPlugins
  with `multi_threaded`, which the game enables. There is no evidence here of a
  missing pipelining plugin; enabled pipelining alone does not prove useful overlap.

Source references inspected at the pinned engine tag:
- https://github.com/bevyengine/bevy/blob/v0.20.1/crates/bevy_internal/src/default_plugins.rs
- https://github.com/bevyengine/bevy/blob/v0.20.1/crates/bevy_render/src/lib.rs
- https://github.com/bevyengine/bevy/blob/v0.20.1/crates/bevy_internal/Cargo.toml

## Measurement corrections / instrumentation

`timestamped_gpu_span_ms` still sums reported smoothed `render/*/elapsed_gpu`
scopes. Parent/child scopes can overlap, measurements are delayed, and raw SDK
commands do not have their own independently added GPU query in this integration.
Do **not** subtract this sum from frame time and call the difference CPU time.
The HUD now explicitly labels it `GPU span sum (not frame)`; historical benchmark
GPU values remain the same scope-sum metric, not newly corrected GPU frame times.

With `--profile-cpu` (or the launcher checkbox), the diagnostic file now includes:

- `[ffx-context]`: requested/actual IDs, active provider, render/output sizes;
  failed requests record their retry suppression.
- `[ffx-wait]`: reason, wall-clock total and wgpu-poll portion for every explicit
  drain. Remaining time includes the Vulkan wait and small CPU overhead.
- CPU batches `ffx.sync_lock_wait`, `ffx.dispatch_lock_wait`, `ffx.sdk_dispatch_cpu`;
  existing `sync_ffx_contexts`, `sync_views`, `dispatch_upscale`, `pace_frame_rate`.
- `[sync-audit]` every 2 seconds: engine, FPS cap, upscaler mode/version/backend.
- `[gpu-scope]`: individual diagnostic paths and latest/smoothed values, to inspect
  scope coverage and nesting rather than trusting an undifferentiated sum.

Previously merely enabling CPU profiling installed render-set ordering brackets.
Those can change concurrency and contaminate this investigation. They now require
**`PBC_PROFILE_RENDER_BARRIERS=1`** in addition to CPU profiling. Default profiling
keeps existing function spans and the above low-frequency audit without introducing
new render-set barriers. File logging still has overhead; compare with profiling off.
Bracketed mode is a separate diagnostic run, not the performance baseline.

Optional Windows diagnostic switch: **`PBC_DISABLE_FFX=1`**, set before starting
the process, skips SDK initialization/prewarm/context/dispatch and uses spatial
fallback if FSR is enabled. It does not remove the separate Vulkan feature-init
plugin. It is not an equivalent-quality substitute or a recommended default.
Remove the environment variable and restart to restore the SDK path.

## Reproduction / A–B protocol

1. Rebuild the game; use the SAME saved world, stationary camera, resolution,
   RT quality, render distance, driver settings and window mode. Let chunk streaming,
   shader compilation and FSR startup prewarm finish (at least 30 seconds).
2. Set **Unlimited**, VSync off in-game; record any driver-level cap/VSync. Baseline
   once without profiling, then enable CPU profiling for short diagnostic runs.
3. RT + FSR **Off** versus RT + FSR **Native AA**: both target native internal size,
   but AA/postprocessing paths can differ. Record those differences.
4. RT + Quality, compare available FSR provider versions at identical scale. Record
   the ACTUAL provider, not just the requested menu version. A changed scene or
   resolution makes this a different workload.
5. Optionally restart with `PBC_DISABLE_FFX=1` at the same preset to isolate the SDK
   integration from the spatial path. Image reconstruction/AA differ; not a pure
   isolated GPU cost comparison.
6. Supply 20–30 seconds of `debug_reports/chunk-apply-*.log` from a stable segment,
   F3 frame time/preset/output dimensions and GPU/driver identity. Use the automatic
   profiler log, not only the launcher's truncated display buffer.
7. Expected after fix: creation/wait bursts on startup or deliberate setting
   changes, not continuous create/destroy waits with an unchanged request. Failed
   contexts should log suppression and not attempt initialization every frame.
8. If frame gaps persist without SDK drains, collect an actual CPU/GPU timeline
   (e.g. Nsight Systems / GPUView on the affected Windows machine) to distinguish
   swapchain acquire/present, renderer handoff, driver work and shader workload.
   CPU batches and smoothed GPU scopes cannot demonstrate cross-frame overlap alone.

## Validation / remaining work

Added provider-selection regression tests (fallback reused for 1000 unchanged
requests; new requests invalidate it), and settings tests that engine switches
preserve Off/Native AA/Quality. Rust syntax parsed; no compiler/toolchain, Windows
SDK runtime or GPU is available here, so Rust tests, full build, failed-request
integration and the RTX 4080 reproduction remain unexecuted. No GPU queue safety
barriers were relaxed and no FPS result is claimed.

## F3 provider identification follow-up

Both F3 displays and the settings footer now distinguish `selected FSR ...` from
`active ...`. The active label is published from successful command encoding,
not SDK initialization or jitter preparation. Spatial fallback is labeled even
when a temporal context exists. Switching versions displays `pending frame`
until the render world reports that selection, rather than reusing another
selection's label. A different SDK provider name is explicitly flagged; changing
the menu selection does not falsely rename a fallback provider to FSR 2 or 3.
This reports the last encoded path (not GPU completion) and does not change
provider availability, selection or performance. The label is shared across
views, as before; it describes the most recently reporting view.

Added pure label regression tests for selection changes and fallback identity.
Tree-sitter syntax and `git diff --check` passed; cargo tests and Windows visual
checks remain unexecuted because this workspace has no Rust toolchain.

## Crash hotfix: raw/wgpu encoder isolation

The SDK GPU timestamp instrumentation introduced in `5ff0f9a` is WITHDRAWN.
A user switching FSR 1 to FSR 3 hit wgpu 30's panic: "Mixing the wgpu encoding
API with the raw encoding API is not permitted". Bevy's time_span writes through
wgpu into the same encoder subsequently accessed through as_hal_mut for SDK
Vulkan commands. Ending the span is also an invalid mixing of encoding APIs.
The unclosed diagnostic scope and swapchain destruction panic followed during
unwinding; do not treat the latter as an independently established driver bug.

The hotfix removes these timestamps and their sample collector. Benchmark reports
explicitly say SDK GPU timing is N/A, not zero. FFX command encoders remain raw-only;
wgpu resource transitions stay on RenderContext's separate encoder. Failed SDK
buffers are again discarded instead of submitting partially recorded commands.
The provider override ABI fix and existing CPU/wait diagnostics remain in place.
Future GPU timing needs a separately validated raw Vulkan query lifecycle or
separate wgpu-only timestamp command buffers; do not reintroduce wgpu writes into
the SDK encoder. No FPS or GPU measurement claim is made by this hotfix.

Validation: `python3 tests/check_ffx_encoder_isolation.py`, Rust syntax parsing,
and diff whitespace checks passed. The source regression guard rejects wgpu
encoder methods/helpers in the raw SDK block and requires success-only submission.
No cargo build or Windows GPU run was possible here. Runtime smoke test: cycle
FSR 1 -> 3 -> 4 -> Off repeatedly, then run both benchmark stages and exit normally.

## Provider ABI correction and SDK GPU measurement (historical; timing withdrawn above)

Follow-up audit against AMD's public headers found a concrete API integration bug:
`ffxCreateContextDescUpscaleVersion.version` is the **32-bit API compatibility
version** (4.1.2 packed as `0x01001002`), not the provider ID returned by
`ffxQueryDescGetVersions`. The old code truncated those opaque 64-bit IDs and
placed them in that API-version field. Retrying the API constant then selected
the default provider, explaining why menu choices did not reliably select it.

The creation chain now includes `ffxOverrideVersion` (descriptor type 5) with the
untruncated 64-bit provider ID; the separate API version remains fixed. Query the
created context and verify its actual ID before accepting it. Provider display
names are matched on complete numeric version tokens, including prefixed names.
Missing versions and failed/incorrect overrides use the labeled spatial fallback,
not a silently substituted temporal provider. Context failure suppression remains;
zero (unresolved request sentinel) never reaches the SDK or drains the GPU. Clear
camera jitter when there is no usable temporal context. DLLs must actually expose
the requested version: this patch cannot manufacture an absent FSR 2/3 provider.

This supersedes the earlier default-provider fallback policy in this document.
Existing provider-cache tests describe the identity helper; runtime selection now
requires an exact verified provider ID.

Header references (AMD SDK main inspected 2026-12-02):
- https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/blob/main/Kits/FidelityFX/api/include/ffx_api.h
  (`ffxOverrideVersion`, `ffxQueryDescGetVersions`, `ffxQueryGetProviderVersion`)
- https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/blob/main/Kits/FidelityFX/upscalers/include/ffx_upscale.h
  (`ffxCreateContextDescUpscaleVersion`, API version 4.1.2)

For the measured ~13 ms temporal/spatial difference, no speculative GPU safety
barriers were removed. Correct provider selection prevents accidentally running
the default provider when a different available provider was chosen, but does
not prove a speedup. Added `ffx_sdk_upscale` GPU timestamps inside the dedicated
SDK command buffer, enclosing dispatch commands and its output memory barrier.
Bevy resolves these asynchronously; no new GPU-idle wait or blocking readback.
On an SDK error the buffer is still submitted with paired timestamp writes and
any partially encoded commands, followed by the existing spatial fallback.
Successful dispatch, rather than attempting dispatch, now clears pending history
reset. Existing CPU dispatch/lock spans and explicit wait logs remain available.

Benchmark reports add SDK-scope average/p99/peak and delivered sample count,
using fresh, deduplicated asynchronous diagnostic measurements. N/A means no
samples, not zero SDK cost; timestamps depend on adapter/diagnostic support and
query budget. They are not frame-paired CPU measurements. The historical GPU
scope sum may now include this new scope and must NOT be compared blindly with
older sums. Benchmark scenes/routes and durations are unchanged.

Validation: Rust files parsed with tree-sitter, diff whitespace checked. Added
resolver regression test preserving IDs above 32 bits and rejecting partial or
unavailable version matches. No Rust compiler or Windows GPU runtime is available;
compilation, tests, driver ABI behavior and performance remain to be verified.
Recommended first check: FSR 3 Balanced logs must either identify the real 3.1.6
provider or explicitly report spatial fallback; never silently identify 4.1.2 as
successful FSR 3. Then compare SDK GPU scope with frame times and ffx-wait logs.
