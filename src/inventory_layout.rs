//! Inventory sizes in logical UI units (window size / UiScale).
#[derive(Debug, Clone, Copy)]
pub struct InventoryLayout {
    pub dock_width: f32,
    pub reserved_right: f32,
    pub card_width: f32,
    pub card_left: f32,
    pub card_max_height: f32,
}

pub fn inventory_layout(width: f32, height: f32, collapsed: bool) -> InventoryLayout {
    let width = width.max(1.0);
    let dock_width = (width * 0.35).clamp(260.0, 620.0).min((width - 48.0).max(1.0));
    let card_width = 492.0_f32.min((width - 24.0).max(1.0));
    // On narrow/manual-large UI settings use an overlay drawer. Closing it
    // restores the whole inventory workspace rather than squeezing its slots.
    let reserved_right = if !collapsed && width >= card_width + dock_width + 60.0 {
        dock_width + 48.0
    } else { 0.0 };
    InventoryLayout {
        dock_width,
        reserved_right,
        card_width,
        card_left: ((width - reserved_right - card_width) * 0.5).max(0.0),
        card_max_height: (height - 112.0).max(80.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dock_and_compact_card_do_not_overlap_on_normal_viewports() {
        for (w,h,scale) in [(1568.0,636.0,0.85),(1920.0,1080.0,1.5),(3440.0,1440.0,2.0)] {
            let width=w/scale;
            let a=inventory_layout(width,h/scale,false);
            assert_eq!(a.card_width,492.0);
            assert!(a.card_left+a.card_width < width-a.dock_width-8.0);
            assert!(a.card_max_height < h/scale);
            let closed=inventory_layout(width,h/scale,true);
            assert_eq!(closed.reserved_right,0.0);
            assert!(closed.card_left>a.card_left);
        }
    }
    #[test]
    fn narrow_viewport_uses_overlay_instead_of_shrinking_slots() {
        let a=inventory_layout(640.0,480.0,false);
        assert_eq!(a.reserved_right,0.0);
        assert_eq!(a.card_width,492.0);
        assert!(a.dock_width+48.0<=640.0);
    }
}
