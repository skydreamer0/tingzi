//! An opt-in QA identity; an installed build has none of these boundaries.
pub const ACTIVE: bool = cfg!(feature = "b2-preview");
pub const OFFLINE: &str = "B2 離線測試版不會連線或使用日用登入。";

#[cfg(feature = "b2-preview")]
pub const SHA: &str = env!("TINGZI_PREVIEW_SHA");
#[cfg(not(feature = "b2-preview"))]
pub const SHA: &str = "";

pub fn version() -> String {
    if ACTIVE {
        format!("{} B2 離線測試 · {}", env!("CARGO_PKG_VERSION"), &SHA[..12])
    } else {
        env!("CARGO_PKG_VERSION").into()
    }
}

pub fn title(base: &str) -> String {
    if ACTIVE { format!("{base} · B2 測試 · {}", &SHA[..12]) } else { base.into() }
}

#[cfg(test)]
mod tests {
    #[test]
    fn identity_matches_build_profile() {
        if super::ACTIVE {
            assert_eq!(super::SHA.len(), 40);
            assert!(super::version().contains(&super::SHA[..12]));
            assert_ne!(super::title("Tingzi"), "Tingzi");
        } else {
            assert_eq!(super::version(), env!("CARGO_PKG_VERSION"));
            assert_eq!(super::title("Tingzi"), "Tingzi");
        }
    }
}
