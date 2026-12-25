//! Live picture filters for original-video wallpapers.

use serde::{Deserialize, Serialize};

pub const LOOKS: &[&str] = &["none", "bw", "sepia", "cinematic", "vivid", "warm", "cool", "neon"];
pub const UPSCALERS: &[&str] = &["fast", "smooth", "sharp"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Filters {
    /// Picture controls, -100..100 with 0 unchanged.
    pub brightness: i32,
    pub contrast: i32,
    pub saturation: i32,
    pub gamma: i32,
    pub hue: i32,
    /// Effect strengths, 0..100.
    pub sharpen: u32,
    pub blur: u32,
    pub vignette: u32,
    pub grain: u32,
    pub pixelate: u32,
    pub look: String,
    /// How frames are enlarged to the screen.
    pub upscaler: String,
    pub deband: bool,
    /// Playback speed in percent.
    pub speed: u32,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            brightness: 0,
            contrast: 0,
            saturation: 0,
            gamma: 0,
            hue: 0,
            sharpen: 0,
            blur: 0,
            vignette: 0,
            grain: 0,
            pixelate: 0,
            look: "none".into(),
            upscaler: "fast".into(),
            deband: false,
            speed: 100,
        }
    }
}

impl Filters {
    /// Sets one filter by name. `reset` restores every default.
    pub fn set(&mut self, name: &str, value: &str) -> Result<(), String> {
        let bad = || format!("bad value '{value}' for filter '{name}'");
        let number = || value.parse::<i32>().map_err(|_| bad());
        let signed = || number().map(|v| v.clamp(-100, 100));
        let strength = || number().map(|v| v.clamp(0, 100) as u32);
        let one_of = |list: &[&str]| list.contains(&value).then(|| value.to_string()).ok_or_else(bad);
        match name {
            "reset" => *self = Self::default(),
            "brightness" => self.brightness = signed()?,
            "contrast" => self.contrast = signed()?,
            "saturation" => self.saturation = signed()?,
            "gamma" => self.gamma = signed()?,
            "hue" => self.hue = signed()?,
            "sharpen" => self.sharpen = strength()?,
            "blur" => self.blur = strength()?,
            "vignette" => self.vignette = strength()?,
            "grain" => self.grain = strength()?,
            "pixelate" => self.pixelate = strength()?,
            "speed" => self.speed = number()?.clamp(25, 200) as u32,
            "look" => self.look = one_of(LOOKS)?,
            "upscaler" => self.upscaler = one_of(UPSCALERS)?,
            "deband" => self.deband = one_of(&["on", "off"])? == "on",
            _ => return Err(format!("unknown filter '{name}'")),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_checked_and_reset() {
        let mut f = Filters::default();
        f.set("brightness", "500").unwrap();
        f.set("look", "bw").unwrap();
        assert_eq!((f.brightness, f.look.as_str()), (100, "bw"));
        assert!(f.set("look", "nope").is_err() && f.set("sharpness", "1").is_err());
        f.set("reset", "").unwrap();
        assert_eq!(f, Filters::default());
    }
}
