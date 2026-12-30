//! Which graphics drivers to load.

use std::sync::atomic::{AtomicU8, Ordering};

/// Tells the Vulkan loader which drivers to load.
pub const DRIVERS: &str = "VK_LOADER_DRIVERS_SELECT";

/// Set to `discrete` to draw the wallpaper on the NVIDIA card of a computer
/// that also has integrated graphics.
pub const GPU_CHOICE: &str = "MOTIFWALL_GPU";

/// Which graphics card to draw with, on a computer that has two.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GpuChoice {
    /// Integrated graphics if there is any.
    #[default]
    Auto,
    Integrated,
    Dedicated,
}

impl GpuChoice {
    pub fn label(self) -> &'static str {
        match self { Self::Auto => "auto", Self::Integrated => "integrated", Self::Dedicated => "dedicated" }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "integrated" | "igpu" => Some(Self::Integrated),
            "dedicated" | "discrete" | "dgpu" => Some(Self::Dedicated),
            _ => None,
        }
    }
}

static CHOSEN: AtomicU8 = AtomicU8::new(0);

/// Takes up the saved choice.
pub fn set_gpu_choice(choice: GpuChoice) {
    CHOSEN.store(choice as u8, Ordering::Relaxed);
}

/// The saved choice as last taken up.
pub fn saved_gpu_choice() -> GpuChoice {
    match CHOSEN.load(Ordering::Relaxed) {
        1 => GpuChoice::Integrated,
        2 => GpuChoice::Dedicated,
        _ => GpuChoice::Auto,
    }
}

/// The saved choice, or for `Auto` what the environment asks for.
pub fn gpu_choice() -> GpuChoice {
    match saved_gpu_choice() {
        GpuChoice::Auto if std::env::var(GPU_CHOICE).is_ok_and(|v| v == "discrete") => GpuChoice::Dedicated,
        choice => choice,
    }
}

/// The names of the integrated and the dedicated card, where there is one.
pub fn cards() -> (Option<&'static str>, Option<&'static str>) {
    let vendors: Vec<String> = std::fs::read_dir("/sys/class/drm")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|c| std::fs::read_to_string(c.path().join("device/vendor")).ok())
        .map(|v| v.trim().to_string())
        .collect();
    cards_of(&vendors)
}

fn cards_of(vendors: &[String]) -> (Option<&'static str>, Option<&'static str>) {
    let has = |id: &str| vendors.iter().any(|v| v == id);
    let (nvidia, amd, intel) = (has("0x10de"), has("0x1002"), has("0x8086"));
    // Beside an Intel card an AMD one is the dedicated card, else it is the
    // integrated one.
    let dedicated = if nvidia { Some("NVIDIA") } else { (amd && intel).then_some("AMD") };
    let integrated = if intel { Some("Intel") } else { amd.then_some("AMD") };
    (integrated, dedicated)
}

/// Whether there are two cards to choose between.
pub fn hybrid() -> bool {
    matches!(cards(), (Some(_), Some(_)))
}

/// What another program needs in its environment to draw on the dedicated card.
pub fn offload_env() -> &'static [(&'static str, &'static str)] {
    if gpu_choice() != GpuChoice::Dedicated || !hybrid() {
        &[]
    } else if std::path::Path::new("/proc/driver/nvidia").exists() {
        &[("__NV_PRIME_RENDER_OFFLOAD", "1"), ("__VK_LAYER_NV_optimus", "NVIDIA_only"), ("__GLX_VENDOR_LIBRARY_NAME", "nvidia")]
    } else {
        &[("DRI_PRIME", "1")]
    }
}

/// The drivers for a video player, which by default may use any card.
pub fn player_drivers() -> Option<String> {
    let all = vulkan_drivers()?;
    Some(if gpu_choice() == GpuChoice::Integrated { without_nvidia(&all) } else { all })
}

/// The drivers to draw the wallpaper with. Beside integrated graphics, the
/// NVIDIA driver is left unloaded, which saves its memory and lets the card
/// sleep.
pub fn wallpaper_drivers() -> Option<String> {
    let all = vulkan_drivers()?;
    let discrete = gpu_choice() == GpuChoice::Dedicated;
    Some(if discrete { all } else { without_nvidia(&all) })
}

/// The same list without NVIDIA's, if that leaves another card's.
fn without_nvidia(names: &str) -> String {
    let other: Vec<&str> = names.split(',').filter(|n| !matches!(*n, "*nvidia*" | "*nouveau*")).collect();
    if other.is_empty() { names.to_string() } else { other.join(",") }
}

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
    use super::{cards_of, drivers_for, without_nvidia};

    fn of(vendors: &[&str]) -> Option<String> {
        drivers_for(vendors.iter().map(|v| v.to_string()), false)
    }

    #[test]
    fn integrated_graphics_is_preferred_to_nvidia() {
        assert_eq!(without_nvidia("*intel*,*nvidia*"), "*intel*");
        assert_eq!(without_nvidia("*amd*,*nouveau*,*nvidia*,*radeon*"), "*amd*,*radeon*");
        assert_eq!(without_nvidia("*nvidia*"), "*nvidia*");
    }

    #[test]
    fn cards_are_told_apart() {
        let of = |v: &[&str]| cards_of(&v.iter().map(|v| v.to_string()).collect::<Vec<_>>());
        assert_eq!(of(&["0x8086", "0x10de"]), (Some("Intel"), Some("NVIDIA")));
        assert_eq!(of(&["0x1002", "0x10de"]), (Some("AMD"), Some("NVIDIA")));
        assert_eq!(of(&["0x8086", "0x1002"]), (Some("Intel"), Some("AMD")));
        assert_eq!(of(&["0x10de"]), (None, Some("NVIDIA")));
        assert_eq!(of(&["0x1002"]), (Some("AMD"), None));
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
