# Idle UI CPU work reduction

## Implemented

- Compact inventory layout still checks the handful of responsive container nodes,
  but only writes width/right/max-height/display when their value differs. Helpers
  accept `&mut Mut<Node>`, not `&mut Node` or `&mut Val`, so comparison does not
  trigger Bevy change detection. Resize, UI scaling, dock collapse, recipe toggle
  and Creative/Survival changes continue to be evaluated every frame.
- XP width follows the same compare-before-write rule.
- Option labels, impacts and settings status/footer text are not computed while
  both the legacy options menu and modern McUi panels are closed. Modern panels
  are explicitly included: gating only on MenuState.options_open breaks their
  OptionValue labels. Opening a panel computes its current values immediately.
- Game/server release builds use thin LTO and one codegen unit. Dev settings and
  the standalone launcher's Cargo profile are unchanged. Expect longer release
  build/link times; no measured runtime gain is promised.
- `PBC_RENDER_DIAGNOSTICS=0`, set before launch, omits RenderDiagnosticsPlugin for
  an A/B run. Default is unchanged (enabled). CPU/RAM/mesh allocator/VRAM telemetry
  stays available. F3 cannot hot-enable GPU scopes in an opted-out process; restart
  without the variable. Benchmark reports explicitly record this diagnostic mode.

## Scope deliberately not changed

The 1661-item catalog is still instantiated (buttons and available icons). These
changes avoid forcing its layout dirty unnecessarily; they do not eliminate all
Bevy tree traversal. Virtualization/lazy construction requires a separate change
covering scrolling, category filtering, search, icon updates, hover and click item
identity. Likewise diagnostics are not dynamically unloaded when F3 closes.
Neither improvement is claimed here. Benchmark scene, route and duration unchanged.

## Validation and A/B procedure

Added Rust regressions for unchanged Node/XP setters and compact-layout idle/resize
behavior. Tree-sitter syntax and TOML parsing plus diff whitespace checks run in
this workspace; no Rust compiler or Windows graphical runtime is available, so
cargo tests and visual validation remain pending.

Compare the same stationary camera with inventory, options and F3 closed, after
warm-up, Unlimited and identical rendering settings. Record frame times and p99,
not just average FPS. For UI inspection, check resize, UI scale, inventory dock
collapse/reopen, Creative/Survival recipe controls, XP progression and opening both
modern and legacy settings panels. Verify option labels are not stuck at "...".

CPU profiling includes `layout_compact_inventory` and `refresh_hud`. Full
`schedule.PostUpdate` brackets require both CPU profiling and
`PBC_PROFILE_RENDER_BARRIERS=1`; they perturb scheduling, so use them only as a
separate diagnostic comparison with the same flags on both builds. Test render
query overhead separately with PBC_RENDER_DIAGNOSTICS=0; do not mix that comparison
with the UI baseline or treat absent GPU measurements as zero GPU time.
