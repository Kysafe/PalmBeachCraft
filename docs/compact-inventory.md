# Compact inventory and right-edge item/recipe dock

The main card is now 492 logical UI units wide rather than 47% of the viewport.
The avatar/equipment and 2x2 crafting/output share one top row. The 27 inventory
slots and 9 hotbar slots remain below it. Additional equipment wraps into two
columns, and quick recipes are hidden by default behind the Recipes/Receptury
button. No inventory slots or recipe actions were removed.

The item/recipe browser is positioned independently at the screen's right edge,
with a persistent `JEI >` / `< JEI` edge handle. Collapse removes the catalog from
layout and picking; reopening restores it with its search, filter and scroll
state intact. The card recentres in the available area when the dock is closed.
This is an immediate collapse, not a slide animation.

`src/inventory_layout.rs` computes dimensions in logical units, accounting for
UiScale. It reserves space beside the card on normal viewports; with a very narrow
window or large manual GUI scale the browser overlays instead of squeezing slots.
Close it to access the card underneath. The card supports vertical scrolling
when additional equipment/quick recipes exceed its height, and the catalog only
scrolls when the pointer is over its area. Extremely small widths can still need
a lower manual GUI scale; no entire-HUD scaling rule was changed here.

Code: `setup_ui`, `inventory_ui_interactions`, `layout_compact_inventory`,
`scroll_creative_catalog`, `sync_menu_visibility` in `src/ui_hud.rs`.

Validation: Rust syntax parsing and numerical layout checks performed. Added Rust
unit tests for common resolutions/UiScale and narrow overlays, but Cargo tests and
visual game smoke tests were not run (no Rust toolchain/game runtime here).

Windows/game checklist:
- Survival and Creative, Auto and manual GUI scales, 1568x636 / 1920x1080 / ultrawide.
- Open E: compact card, independent right dock, tab buttons remain clickable.
- Collapse/reopen JEI; check search/filter/scroll persistence and no invisible clicks.
- Crafting, quick recipes, additional equipment, held items and all 36 slots.
- Wheel over card vs catalog; no catalog scrolling while hidden.
- Resize with dock open and closed; verify the handle remains on-screen.
