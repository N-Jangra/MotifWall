//! Builds the `mpv` user shader for the effects `mpv` has no option for.

use ascii_core::Filters;

/// `None` when no effect is on, so the video costs nothing extra.
pub fn source(f: &Filters) -> Option<String> {
    let amount = |v: u32| v as f32 / 100.0;
    let mut body = String::new();
    if f.pixelate > 0 {
        let block = 1.0 + f.pixelate as f32 / 100.0 * 23.0;
        body += &format!("    pos = (floor(pos / (HOOKED_pt * {block:.3})) + 0.5) * HOOKED_pt * {block:.3};\n");
    }
    body += "    vec4 color = HOOKED_tex(pos);\n";
    if f.sharpen > 0 {
        body += &format!(
            "    vec3 around = (HOOKED_tex(pos + vec2(HOOKED_pt.x, 0.0)).rgb + HOOKED_tex(pos - vec2(HOOKED_pt.x, 0.0)).rgb\n        + HOOKED_tex(pos + vec2(0.0, HOOKED_pt.y)).rgb + HOOKED_tex(pos - vec2(0.0, HOOKED_pt.y)).rgb) / 4.0;\n    color.rgb += (color.rgb - around) * {:.3};\n",
            amount(f.sharpen) * 2.0
        );
    }
    body += "    float grey = dot(color.rgb, vec3(0.2126, 0.7152, 0.0722));\n";
    body += match f.look.as_str() {
        "bw" => "    color.rgb = vec3(grey);\n",
        "sepia" => "    color.rgb = grey * vec3(1.15, 0.95, 0.72);\n",
        // Teal shadows, orange highlights.
        "cinematic" => "    color.rgb *= mix(vec3(0.82, 1.02, 1.14), vec3(1.14, 1.0, 0.84), smoothstep(0.1, 0.7, grey));\n",
        "vivid" => "    color.rgb = mix(vec3(grey), color.rgb, 1.45);\n    color.rgb = (color.rgb - 0.5) * 1.08 + 0.5;\n",
        "warm" => "    color.rgb *= vec3(1.12, 1.0, 0.85);\n",
        "cool" => "    color.rgb *= vec3(0.86, 0.99, 1.15);\n",
        // Glowing outlines on a dark picture.
        "neon" => "    float dx = length(HOOKED_tex(pos + vec2(HOOKED_pt.x, 0.0)).rgb - HOOKED_tex(pos - vec2(HOOKED_pt.x, 0.0)).rgb);\n    float dy = length(HOOKED_tex(pos + vec2(0.0, HOOKED_pt.y)).rgb - HOOKED_tex(pos - vec2(0.0, HOOKED_pt.y)).rgb);\n    vec3 hue = color.rgb / max(max(color.r, max(color.g, color.b)), 0.05);\n    color.rgb = color.rgb * 0.15 + hue * clamp(length(vec2(dx, dy)) * 3.0, 0.0, 1.0);\n",
        _ => "",
    };
    if f.grain > 0 {
        body += &format!(
            "    color.rgb += (fract(sin(dot(pos + random, vec2(12.9898, 78.233))) * 43758.5453) - 0.5) * {:.3};\n",
            amount(f.grain) * 0.25
        );
    }
    if f.vignette > 0 {
        body += &format!(
            "    color.rgb *= 1.0 - smoothstep(0.25, 0.75, length(HOOKED_pos - 0.5)) * {:.3};\n",
            amount(f.vignette)
        );
    }
    // Blur works on a shrunken copy that mpv scales back up, so a stronger
    // blur is cheaper, not dearer. Later effects run on the small copy too.
    let blur = (f.blur > 0).then(|| {
        let shrink = 1.0 + amount(f.blur) * 9.0;
        format!(
            "//!HOOK MAIN\n//!BIND HOOKED\n//!WIDTH HOOKED.w {shrink:.2} /\n//!HEIGHT HOOKED.h {shrink:.2} /\n//!DESC motifwall blur\n\nvec4 hook() {{\n    vec2 step = HOOKED_pt * {:.3};\n    return (HOOKED_tex(HOOKED_pos + step * vec2(-1.0, -1.0)) + HOOKED_tex(HOOKED_pos + step * vec2(1.0, -1.0))\n        + HOOKED_tex(HOOKED_pos + step * vec2(-1.0, 1.0)) + HOOKED_tex(HOOKED_pos + step * vec2(1.0, 1.0))) / 4.0;\n}}\n\n",
            shrink / 4.0
        )
    });
    let plain = f.pixelate == 0 && f.sharpen == 0 && f.grain == 0 && f.vignette == 0 && f.look == "none";
    let effects = (!plain).then(|| {
        format!(
            "//!HOOK MAIN\n//!BIND HOOKED\n//!DESC motifwall filters\n\nvec4 hook() {{\n    vec2 pos = HOOKED_pos;\n{body}    return color;\n}}\n"
        )
    });
    (blur.is_some() || effects.is_some()).then(|| blur.unwrap_or_default() + &effects.unwrap_or_default())
}
