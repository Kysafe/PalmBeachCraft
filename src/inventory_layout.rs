//! Inventory sizes in logical UI units (window size / UiScale).
#[derive(Debug, Clone, Copy)]
pub struct InventoryLayout {
    pub dock_width: f32,
    pub card_width: f32,
    pub card_left: f32,
    pub card_max_height: f32,
}

pub fn inventory_layout(width: f32, height: f32) -> InventoryLayout {
    let width = width.max(1.0);
    let card_width = 492.0_f32.min((width - 24.0).max(1.0));
    let card_left = (width - card_width) * 0.5;
    let preferred_dock = (width * 0.35).clamp(260.0, 620.0);
    // Leave room for the toggle. Below a usable dock width, keep the card
    // centered and let the collapsible dock overlay it.
    let dock_space = card_left - 50.0;
    let dock_width = preferred_dock
        .min(dock_space.max(220.0))
        .min((width - 50.0).max(1.0));
    InventoryLayout {
        dock_width,
        card_width,
        card_left,
        card_max_height: (height - 128.0).max(80.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dock_and_compact_card_do_not_overlap_on_normal_viewports() {
        for (w, h, scale) in [
            (1568.0, 636.0, 0.85),
            (1920.0, 1080.0, 1.5),
            (3440.0, 1440.0, 2.0),
        ] {
            let width = w / scale;
            let a = inventory_layout(width, h / scale);
            assert_eq!(a.card_width, 492.0);
            assert_eq!(a.card_left + a.card_width * 0.5, width * 0.5);
            assert!(a.card_left + a.card_width <= width - a.dock_width - 50.0);
            assert!(a.card_max_height < h / scale);
        }
    }
    #[test]
    fn narrow_viewport_uses_overlay_instead_of_shrinking_slots() {
        let a = inventory_layout(640.0, 480.0);
        assert_eq!(a.card_left + a.card_width * 0.5, 320.0);
        assert_eq!(a.card_width, 492.0);
        assert!(a.dock_width + 50.0 <= 640.0);
    }
}
