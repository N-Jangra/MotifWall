//! Which graphics drivers to load.

/// Tells the Vulkan loader which drivers to load.
pub const DRIVERS: &str = "VK_LOADER_DRIVERS_SELECT";

/// The drivers for the graphics cards in this computer, or `None` if any card
/// is one we do not know.
pub fn vulkan_drivers() -> Option<String> {
    let cards = std::fs::read_dir("/sys/class/drm").ok()?;
    let vendors = cards
        .flatten()
        .filter_map(|c| std::fs::read_to_string(c.path().join("device/vendor")).ok());
    // The open NVIDIA driver is not wanted when NVIDIA's own is loaded.
    drivers_for(vendors, std::path::Path::new("/proc/driver/nvidia").exists())
}

fn drivers_for(vendors: impl Iterator<Item = String>, proprietary: bool) -> Option<String> {
    let mut names = std::collections::BTreeSet::new();
    for vendor in vendors {
        names.extend(match vendor.trim() {
            "0x10de" if proprietary => ["*nvidia*", "*nvidia*"],
            "0x10de" => ["*nvidia*", "*nouveau*"],
            "0x8086" => ["*intel*", "*intel*"],
            "0x1002" => ["*radeon*", "*amd*"],
            _ => return None,
        });
    }
    (!names.is_empty()).then(|| names.into_iter().collect::<Vec<_>>().join(","))
}

#[cfg(test)]
mod driver_tests {
    use super::drivers_for;

    fn of(vendors: &[&str]) -> Option<String> {
        drivers_for(vendors.iter().map(|v| v.to_string()), false)
    }

    #[test]
    fn only_drivers_for_the_cards_present_and_all_if_unsure() {
        assert_eq!(of(&["0x10de\n", "0x10de\n"]).as_deref(), Some("*nouveau*,*nvidia*"));
        assert_eq!(of(&["0x8086", "0x1002"]).as_deref(), Some("*amd*,*intel*,*radeon*"));
        assert_eq!(of(&["0x10de", "0x1af4"]), None);
        assert_eq!(of(&[]), None);
        let own = ["0x10de".to_string()].into_iter();
        assert_eq!(drivers_for(own, true).as_deref(), Some("*nvidia*"));
    }
}
