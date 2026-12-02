//! Local display name supplied by the launcher. Not a multiplayer identity/token.
/// Keep this validation in sync with the native launcher's username field.
pub fn valid_name(name: &str) -> bool {
    (3..=16).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub fn display_name() -> String {
    std::env::var("PBC_PLAYER_NAME")
        .ok()
        .filter(|name| valid_name(name))
        .unwrap_or_else(|| "Player".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_only_safe_display_names() {
        assert!(valid_name("Kuba_90"));
        for name in ["", "ab", "two words", "ąćę", "line\nbreak", "12345678901234567"] {
            assert!(!valid_name(name));
        }
    }
}
