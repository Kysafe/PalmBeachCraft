//! Keep the user's request separate from the provider accepted by the SDK.
//! A working fallback must not cause context destruction on every frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderSelection {
    pub requested: u32,
    pub actual: u32,
}
impl ProviderSelection {
    pub fn new(requested: u32, actual: u32) -> Self { Self { requested, actual } }
    pub fn request_changed(self, requested: u32) -> bool { self.requested != requested }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn successful_fallback_stays_cached_across_frames() {
        let provider = ProviderSelection::new(4, 3);
        for _ in 0..1000 { assert!(!provider.request_changed(4)); }
        assert_eq!(provider.actual, 3);
        assert!(provider.request_changed(2));
        assert!(provider.request_changed(3));
    }
    #[test]
    fn exact_provider_only_changes_on_a_new_request() {
        let provider = ProviderSelection::new(3, 3);
        assert!(!provider.request_changed(3));
        assert!(provider.request_changed(4));
    }
}
