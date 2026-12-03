//! Keep the user's request separate from the provider accepted by the SDK.
//! A working fallback must not cause context destruction on every frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderSelection {
    pub requested: u64,
    pub actual: u64,
}
impl ProviderSelection {
    pub fn new(requested: u64, actual: u64) -> Self { Self { requested, actual } }
    pub fn request_changed(self, requested: u64) -> bool { self.requested != requested }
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

/// SDK provider IDs are opaque 64-bit values, not packed API versions.
/// Match a complete version token, including SDK display names such as "FSR 3.1.6".
pub fn resolve_provider(versions: &[(u64, String)], wanted: &str) -> Option<u64> {
    versions.iter().find(|(_, name)| {
        name.split(|c: char| !c.is_ascii_digit() && c != '.')
            .any(|token| token == wanted)
    }).map(|(id, _)| *id)
}

#[cfg(test)]
mod resolver_tests {
    use super::*;
    #[test]
    fn opaque_ids_and_display_names_are_preserved() {
        let versions = vec![(0x1234_5678_abcdef01, "AMD FSR 3.1.6 (VK)".into()),
                            (9, "4.1.2".into())];
        assert_eq!(resolve_provider(&versions, "3.1.6"), Some(0x1234_5678_abcdef01));
        assert_eq!(resolve_provider(&versions, "4.1.2"), Some(9));
        assert_eq!(resolve_provider(&versions, "2.3.4"), None);
        assert_eq!(resolve_provider(&versions, "3.1"), None);
    }
}
