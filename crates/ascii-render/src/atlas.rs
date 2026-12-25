//! Compact generated glyph atlas for ASCII, Braille, and Katakana ramps.

use anyhow::Result;
use fontdue::{Font, FontSettings};
use std::fs;
use std::path::Path;
#[cfg(not(windows))]
use std::process::Command;

const FONT_PX: f32 = 17.0;
const BASELINE: i32 = 15;
/// Strokes for outlines, after the ramp, in the order `shader.wgsl` picks them.
const EDGES: &str = "|-/\\";

fn load_font(path: &Path) -> Option<Font> {
    Font::from_bytes(fs::read(path).ok()?, FontSettings::default()).ok()
}

/// A stock Windows font that has the characters in `pattern`.
#[cfg(windows)]
fn system_font(pattern: &str) -> Option<Font> {
    let wanted = pattern.rsplit_once('=').and_then(|(_, hex)| u32::from_str_radix(hex, 16).ok());
    let dir = std::env::var_os("WINDIR").map_or_else(|| r"C:\Windows".into(), std::path::PathBuf::from);
    ["consola.ttf", "seguisym.ttf", "msgothic.ttc", "cour.ttf"]
        .iter()
        .filter_map(|file| load_font(&dir.join("Fonts").join(file)))
        .find(|font| match wanted.and_then(char::from_u32) {
            Some(c) => font.lookup_glyph_index(c) != 0,
            None => true,
        })
}

/// Asks fontconfig for the file matching `pattern`.
#[cfg(not(windows))]
fn system_font(pattern: &str) -> Option<Font> {
    let found = Command::new("fc-match")
        .args(["-f", "%{file}", pattern])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    found
        .and_then(|p| load_font(Path::new(&p)))
        .or_else(|| load_font(Path::new("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf")))
}

/// The smallest font that has `ch`. A font is held whole, every character of
/// it, so the one fontconfig likes best for Japanese costs 300 MB where a
/// small one costs 30.
#[cfg(not(windows))]
fn smallest_font_with(ch: char) -> Option<Font> {
    let out = Command::new("fc-list")
        .arg(format!(":charset={:x}", ch as u32))
        .args(["--format", "%{file}\n"])
        .output()
        .ok()?;
    let mut files: Vec<(u64, String)> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|file| Some((fs::metadata(file).ok()?.len(), file.to_string())))
        .collect();
    files.sort();
    files
        .iter()
        .filter_map(|(_, file)| load_font(Path::new(file)))
        .find(|font| font.lookup_glyph_index(ch) != 0)
}

#[cfg(windows)]
fn smallest_font_with(_: char) -> Option<Font> {
    None
}

pub struct FontAtlas {
    pub width: u32,
    pub height: u32,
    pub ramp_count: u32,
    pub total_glyphs: u32,
    pub pixels: Vec<u8>,
}

impl FontAtlas {
    pub fn build(ramp: &str, font_path: Option<&Path>) -> Result<Self> {
        let ramp_count = ramp.chars().count();
        let chars: Vec<char> = ramp.chars().chain(EDGES.chars()).collect();
        let cell_w = 12u32;
        let cell_h = 20u32;
        let width = cell_w * chars.len().max(1) as u32;
        let height = cell_h;
        let mut pixels = vec![0u8; (width * height) as usize];
        let primary = font_path
            .and_then(load_font)
            .or_else(|| system_font("monospace"));
        // Fonts for characters the main one lacks, such as Katakana.
        let mut fallbacks: Vec<Font> = Vec::new();

        for (idx, ch) in chars.iter().copied().enumerate() {
            let x0 = idx as u32 * cell_w;
            let has = |f: &Font| f.lookup_glyph_index(ch) != 0;
            if !primary.as_ref().is_some_and(has) && !fallbacks.iter().any(has) {
                fallbacks.extend(
                    smallest_font_with(ch).or_else(|| system_font(&format!("monospace:charset={:x}", ch as u32))),
                );
            }
            let Some(font) = primary.iter().chain(&fallbacks).find(|f| has(f)) else {
                draw_fallback(&mut pixels, width, cell_w, cell_h, x0, ch, idx, chars.len());
                continue;
            };
            let (metrics, bitmap) = font.rasterize(ch, FONT_PX);
            // Place on a shared baseline so '.', '-' and '"' keep their height.
            let left = (cell_w as i32 - metrics.width as i32) / 2;
            let top = BASELINE - metrics.height as i32 - metrics.ymin;
            for y in 0..metrics.height {
                for x in 0..metrics.width {
                    let (dx, dy) = (left + x as i32, top + y as i32);
                    if (0..cell_w as i32).contains(&dx) && (0..cell_h as i32).contains(&dy) {
                        let at = dy as u32 * width + x0 + dx as u32;
                        pixels[at as usize] = bitmap[y * metrics.width + x];
                    }
                }
            }
        }

        // The fonts are finished with, but what they held stays with the program
        // until it is handed back.
        drop((primary, fallbacks));
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        // SAFETY: only returns free memory to the system.
        unsafe {
            libc::malloc_trim(0);
        }
        Ok(Self { width, height, ramp_count: ramp_count as u32, total_glyphs: chars.len() as u32, pixels })
    }
}

fn draw_fallback(pixels: &mut [u8], atlas_w: u32, cell_w: u32, cell_h: u32, x0: u32, ch: char, idx: usize, count: usize) {
    let density = if count > 1 { idx as f32 / (count - 1) as f32 } else { 0.8 };
    for y in 0..cell_h {
        for x in 0..cell_w {
            let nx = (x as f32 + 0.5) / cell_w as f32 * 2.0 - 1.0;
            let ny = (y as f32 + 0.5) / cell_h as f32 * 2.0 - 1.0;
            let ink = if ch == ' ' { 0.0 } else if ch == '|' { (nx.abs() < 0.18) as u8 as f32 } else if ch == '-' { (ny.abs() < 0.14) as u8 as f32 } else { ((nx * nx + ny * ny * 0.65).sqrt() < 0.12 + density * 0.82) as u8 as f32 };
            pixels[(y * atlas_w + x0 + x) as usize] = (ink * 255.0) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_strokes_follow_the_ramp() {
        let atlas = FontAtlas::build(" 01", None).unwrap();
        assert_eq!((atlas.ramp_count, atlas.total_glyphs), (3, 7));
        assert_eq!(atlas.width, 7 * 12);
        for i in 3..7 {
            let inked = (0..atlas.height)
                .any(|y| (0..12).any(|x| atlas.pixels[(y * atlas.width + i * 12 + x) as usize] > 64));
            assert!(inked, "edge glyph {i} is blank");
        }
    }

    #[test]
    fn draws_real_characters() {
        let atlas = FontAtlas::build(" .-#@", None).unwrap();
        // Rows with ink for one glyph.
        let rows = |i: u32| -> Vec<u32> {
            (0..atlas.height)
                .filter(|y| (0..12).any(|x| atlas.pixels[(y * atlas.width + i * 12 + x) as usize] > 64))
                .collect()
        };
        assert!(rows(0).is_empty());
        assert!(rows(1)[0] > rows(2)[0], "'.' sits below '-'");
        assert!(rows(3).len() > rows(2).len());
    }
}
