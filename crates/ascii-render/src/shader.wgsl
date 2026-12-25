// ============================================================================
// MotifWall — Sprint 1–5 GPU Fragment Shader (WGSL)
// Features:
//   - Zero-vertex-buffer fullscreen triangle
//   - Aspect-ratio Fill (cover), Fit (letterbox), and Stretch + Multi-Monitor Span
//   - 4-tap anti-aliased cell color & luminance sampling
//   - Optional 3x3 Sobel directional edge-aware ASCII (`|`, `-`, `/`, `\`)
//   - Sprint 4 GPU Transitions: Crossfade, Matrix Cascade Wipe, Glitch Scramble
//   - Sprint 5 Visuals: 5-tap Phosphor Bloom / Glow halo, 5 Color Modes, CRT scanlines
// ============================================================================

struct AsciiUniforms {
    // [screen_w, screen_h, media_w, media_h]
    resolution: vec4<f32>,
    // [prev_media_w, prev_media_h, transition_progress (0..1), transition_style (0=none,1=fade,2=matrix,3=glitch)]
    prev_resolution: vec4<f32>,
    // [cell_w_px, cell_h_px, ramp_count, total_glyphs]
    grid: vec4<f32>,
    // [time_sec, contrast, gamma, brightness]
    params0: vec4<f32>,
    // [color_mode, fit_mode, edge_threshold (<=0 disables), scanlines_on]
    params1: vec4<f32>,
    // [bloom_strength, effect, show_plain_video, 0.0]
    params2: vec4<f32>,
    // [bg_r, bg_g, bg_b, bg_tint_mix]
    bg_color: vec4<f32>,
    // [uv_offset_x, uv_offset_y, uv_scale_x, uv_scale_y] for multi-monitor Span mode
    uv_rect: vec4<f32>,
    // 4-stop Duotone color ramp (dark -> hot)
    col1: vec4<f32>,
    col2: vec4<f32>,
    col3: vec4<f32>,
    col4: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: AsciiUniforms;
@group(0) @binding(1) var media_tex: texture_2d<f32>;
@group(0) @binding(2) var media_samp: sampler;
@group(0) @binding(3) var atlas_tex: texture_2d<f32>;
@group(0) @binding(4) var atlas_samp: sampler;
@group(0) @binding(5) var prev_media_tex: texture_2d<f32>;
// Output of the cell pass: rgb colours, and the glyph number in fg.a.
@group(1) @binding(0) var cell_fg: texture_2d<f32>;
@group(1) @binding(1) var cell_bg: texture_2d<f32>;

struct CellOut {
    @location(0) fg: vec4<f32>,
    @location(1) bg: vec4<f32>,
};

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    var verts = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 3.0, -1.0),
        vec2<f32>(-1.0,  3.0)
    );
    let p = verts[vid];
    var out: VsOut;
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>((p.x + 1.0) * 0.5, (1.0 - p.y) * 0.5);
    return out;
}

fn luma(rgb: vec3<f32>) -> f32 {
    return dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn hash21(p: vec2<f32>) -> f32 {
    var q = fract(p * vec2<f32>(123.34, 456.21));
    q += dot(q, q + 45.32);
    return fract(q.x * q.y);
}

fn map_media_uv_for(screen_uv: vec2<f32>, media_w: f32, media_h: f32) -> vec2<f32> {
    let canvas_w = u.resolution.x / max(u.uv_rect.z, 0.0001);
    let canvas_h = u.resolution.y / max(u.uv_rect.w, 0.0001);
    let screen_aspect = canvas_w / max(canvas_h, 1.0);
    let media_aspect = media_w / max(media_h, 1.0);
    let fit_mode = i32(u.params1.y + 0.5);

    if (fit_mode == 2) {
        return screen_uv;
    }

    var scale = vec2<f32>(1.0, 1.0);
    if (fit_mode == 0) {
        if (screen_aspect > media_aspect) {
            scale.y = media_aspect / screen_aspect;
        } else {
            scale.x = screen_aspect / media_aspect;
        }
    } else {
        if (screen_aspect > media_aspect) {
            scale.x = screen_aspect / media_aspect;
        } else {
            scale.y = media_aspect / screen_aspect;
        }
    }
    return (screen_uv - 0.5) * scale + 0.5;
}

fn sample_curr(canvas_uv: vec2<f32>) -> vec3<f32> {
    let uv = map_media_uv_for(canvas_uv, u.resolution.z, u.resolution.w);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return vec3<f32>(0.0);
    }
    return textureSampleLevel(media_tex, media_samp, uv, 0.0).rgb;
}

fn sample_prev(canvas_uv: vec2<f32>) -> vec3<f32> {
    let uv = map_media_uv_for(canvas_uv, max(u.prev_resolution.x, 1.0), max(u.prev_resolution.y, 1.0));
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return vec3<f32>(0.0);
    }
    return textureSampleLevel(prev_media_tex, media_samp, uv, 0.0).rgb;
}

fn sample_blended(canvas_uv: vec2<f32>, mix_factor: f32) -> vec3<f32> {
    if (mix_factor >= 0.999) {
        return sample_curr(canvas_uv);
    }
    if (mix_factor <= 0.001) {
        return sample_prev(canvas_uv);
    }
    return mix(sample_prev(canvas_uv), sample_curr(canvas_uv), mix_factor);
}

fn ramp4(t_in: f32) -> vec3<f32> {
    let t = clamp(t_in, 0.0, 1.0);
    if (t < 0.35) {
        return mix(u.col1.rgb, u.col2.rgb, t / 0.35);
    }
    if (t < 0.72) {
        return mix(u.col2.rgb, u.col3.rgb, (t - 0.35) / 0.37);
    }
    return mix(u.col3.rgb, u.col4.rgb, (t - 0.72) / 0.28);
}

// Mode numbers match `ColorMode` in ascii-core.
fn grade_color(avg_rgb: vec3<f32>, lum: f32, brightness: f32, color_mode: i32) -> vec3<f32> {
    if (color_mode == 1) {
        return ramp4(lum);
    } else if (color_mode == 2) {
        return vec3<f32>(0.04, 0.05, 0.07);
    } else if (color_mode == 3) {
        return mix(vec3<f32>(0.36, 0.14, 0.01), vec3<f32>(1.0, 0.84, 0.38), lum);
    } else if (color_mode == 4) {
        return mix(vec3<f32>(0.02, 0.32, 0.12), vec3<f32>(0.55, 1.0, 0.65), lum);
    }
    // True colour: keep the hue and lift dark cells, since glyphs cover only
    // part of each cell. The character already conveys the darkness.
    let peak = max(max(avg_rgb.r, avg_rgb.g), max(avg_rgb.b, 0.0001));
    let lifted = avg_rgb / peak * pow(peak, 0.35);
    return clamp(lifted * brightness, vec3<f32>(0.0), vec3<f32>(1.0));
}

// Runs once per character cell: everything except the letter shapes.
@fragment
fn fs_cells(in: VsOut) -> CellOut {
    let cell_px = max(u.grid.xy, vec2<f32>(4.0, 6.0));
    let cell_idx = floor(in.pos.xy);
    let cell_center_uv = (cell_idx + 0.5) * cell_px / u.resolution.xy;
    let canvas_uv = u.uv_rect.xy + cell_center_uv * u.uv_rect.zw;

    // Sprint 4 GPU Transition Calculation (0=None, 1=Crossfade, 2=MatrixCascade, 3=GlitchScramble)
    let tr_prog = clamp(u.prev_resolution.z, 0.0, 1.0);
    let tr_style = i32(u.prev_resolution.w + 0.5);
    var cell_mix = 1.0;
    var transition_flash = 0.0;
    var scramble_glyph = 0.0;

    if (tr_style > 0 && tr_prog < 0.999) {
        if (tr_style == 1) {
            // Smooth Crossfade
            cell_mix = smoothstep(0.0, 1.0, tr_prog);
        } else if (tr_style == 2) {
            // Matrix Cascade Wipe: staggered vertical columns rain down replacing old -> new
            let col_delay = hash21(vec2<f32>(cell_idx.x, 19.7)) * 0.42;
            let wave_y = (tr_prog * 1.55 - col_delay);
            let dist_from_head = wave_y - cell_center_uv.y;
            cell_mix = smoothstep(-0.04, 0.06, dist_from_head);
            transition_flash = exp(-abs(dist_from_head) * 28.0) * smoothstep(0.0, 0.08, tr_prog) * (1.0 - smoothstep(0.88, 1.0, tr_prog));
            scramble_glyph = transition_flash;
        } else if (tr_style >= 4) {
            // Each effect gives every cell a moment (0..1) at which it switches.
            var when = 0.0;
            if (tr_style == 4) {
                when = cell_center_uv.x;
            } else if (tr_style == 5) {
                let aspect = vec2<f32>(u.resolution.x / max(u.resolution.y, 1.0), 1.0);
                when = length((cell_center_uv - 0.5) * aspect) / length(0.5 * aspect);
            } else if (tr_style == 6) {
                when = hash21(cell_idx * 0.73 + 11.3);
            } else {
                when = fract(cell_center_uv.y * 8.0);
            }
            cell_mix = smoothstep(when - 0.06, when + 0.06, tr_prog * 1.12 - 0.06);
        } else {
            // Glitch Scramble Dissolve
            let cell_h = hash21(cell_idx + floor(u.params0.x * 12.0));
            let cell_thresh = hash21(cell_idx * 0.73 + 11.3);
            cell_mix = smoothstep(cell_thresh - 0.14, cell_thresh + 0.14, tr_prog);
            let mid_peak = sin(tr_prog * 3.14159);
            scramble_glyph = mid_peak * step(0.45, cell_h);
            transition_flash = scramble_glyph * 0.55;
        }
    }

    let media_uv = map_media_uv_for(canvas_uv, u.resolution.z, u.resolution.w);
    if (cell_mix > 0.99 && (media_uv.x < 0.0 || media_uv.x > 1.0 || media_uv.y < 0.0 || media_uv.y > 1.0)) {
        return CellOut(vec4<f32>(u.bg_color.rgb, 0.0), vec4<f32>(u.bg_color.rgb, 1.0));
    }

    // 4-tap box filter over the cell
    let step_uv = (cell_px / u.resolution.xy) * u.uv_rect.zw * 0.28;
    let c0 = sample_blended(canvas_uv + vec2<f32>(-step_uv.x, -step_uv.y), cell_mix);
    let c1 = sample_blended(canvas_uv + vec2<f32>( step_uv.x, -step_uv.y), cell_mix);
    let c2 = sample_blended(canvas_uv + vec2<f32>(-step_uv.x,  step_uv.y), cell_mix);
    let c3 = sample_blended(canvas_uv + vec2<f32>( step_uv.x,  step_uv.y), cell_mix);
    let avg_rgb = (c0 + c1 + c2 + c3) * 0.25;

    let contrast = u.params0.y;
    let gamma = max(u.params0.z, 0.1);
    let brightness = u.params0.w;
    // Perceptual brightness, so dark footage still uses the whole ramp.
    var lum = pow(luma(avg_rgb), 1.0 / 2.2);
    lum = clamp((lum - 0.5) * contrast + 0.5, 0.0, 1.0);
    lum = clamp(pow(lum, gamma) * brightness, 0.0, 1.0);

    let color_mode = i32(u.params1.x + 0.5);
    let ramp_count = max(u.grid.z, 2.0);
    let total_glyphs = max(u.grid.w, ramp_count + 4.0);

    var glyph_lum = lum;
    if (color_mode == 2) {
        glyph_lum = 1.0 - lum;
    }
    var glyph_idx = floor(clamp(glyph_lum, 0.0, 0.9999) * ramp_count);

    // Optional 3x3 Sobel directional edge detector (`|`, `-`, `/`, `\`)
    let edge_thresh = u.params1.z;
    var edge_boost = 0.0;
    if (edge_thresh > 0.001 && scramble_glyph < 0.35) {
        let d = (cell_px / u.resolution.xy) * u.uv_rect.zw;
        let tl = luma(sample_blended(canvas_uv + vec2<f32>(-d.x, -d.y), cell_mix));
        let tm = luma(sample_blended(canvas_uv + vec2<f32>( 0.0, -d.y), cell_mix));
        let tr = luma(sample_blended(canvas_uv + vec2<f32>( d.x, -d.y), cell_mix));
        let ml = luma(sample_blended(canvas_uv + vec2<f32>(-d.x,  0.0), cell_mix));
        let mr = luma(sample_blended(canvas_uv + vec2<f32>( d.x,  0.0), cell_mix));
        let bl = luma(sample_blended(canvas_uv + vec2<f32>(-d.x,  d.y), cell_mix));
        let bm = luma(sample_blended(canvas_uv + vec2<f32>( 0.0,  d.y), cell_mix));
        let br = luma(sample_blended(canvas_uv + vec2<f32>( d.x,  d.y), cell_mix));

        let gx = (-tl - 2.0 * ml - bl) + (tr + 2.0 * mr + br);
        let gy = (-tl - 2.0 * tm - tr) + (bl + 2.0 * bm + br);
        let mag = length(vec2<f32>(gx, gy)) * 0.25;

        if (mag > edge_thresh) {
            let angle = atan2(gy, gx);
            let abs_a = abs(angle);
            var edge_slot = 0.0;
            if (abs_a < 0.3927 || abs_a > 2.7489) {
                edge_slot = 0.0;
            } else if (abs_a > 1.1781 && abs_a < 1.9635) {
                edge_slot = 1.0;
            } else if (angle > 0.0 && angle < 1.5708 || angle < -1.5708) {
                edge_slot = 2.0;
            } else {
                edge_slot = 3.0;
            }
            glyph_idx = ramp_count + edge_slot;
            edge_boost = clamp((mag - edge_thresh) * 1.4, 0.0, 0.35);
        }
    }

    // During Matrix Cascade / Glitch transition wave, scramble active edge glyphs dynamically
    if (scramble_glyph > 0.25) {
        let rand_g = hash21(cell_idx + floor(u.params0.x * 18.0));
        glyph_idx = floor(clamp(0.25 + rand_g * 0.74, 0.0, 0.999) * ramp_count);
    }

    var fg_col = grade_color(avg_rgb, lum, brightness, color_mode) * (1.0 + edge_boost);
    // Kept near black so the characters stand out.
    var bg_col = mix(u.bg_color.rgb * 0.3, avg_rgb * 0.28, u.bg_color.a);
    if (color_mode == 2) {
        bg_col = vec3<f32>(0.93, 0.94, 0.96);
    }

    // Sprint 5 Single-Pass Phosphor Bloom / Glow Halo (5-tap neighbor energy bleed)
    let bloom_strength = u.params2.x;
    var bloom_glow = vec3<f32>(0.0);
    if (bloom_strength > 0.01 && color_mode != 2) {
        let bd = (cell_px / u.resolution.xy) * u.uv_rect.zw * 1.15;
        let nb0 = sample_blended(canvas_uv + vec2<f32>( bd.x,  0.0), cell_mix);
        let nb1 = sample_blended(canvas_uv + vec2<f32>(-bd.x,  0.0), cell_mix);
        let nb2 = sample_blended(canvas_uv + vec2<f32>( 0.0,  bd.y), cell_mix);
        let nb3 = sample_blended(canvas_uv + vec2<f32>( 0.0, -bd.y), cell_mix);
        let nb_avg = (avg_rgb * 2.0 + nb0 + nb1 + nb2 + nb3) / 6.0;
        let nb_lum = clamp(luma(nb_avg) * brightness, 0.0, 1.0);
        let hi_mask = smoothstep(0.32, 0.95, nb_lum);
        let halo_col = grade_color(nb_avg, nb_lum, brightness, color_mode);
        bloom_glow = halo_col * hi_mask * bloom_strength * 0.42;
    }

    // Animated themes, applied per cell so they cost almost nothing.
    let effect = i32(u.params2.y + 0.5);
    let time = u.params0.x;
    let rows = u.resolution.y / cell_px.y;
    var light = 1.0;
    var glow = vec3<f32>(0.0);
    if (effect == 1) {
        // Matrix rain: one falling drop per column, with a fading tail.
        let speed = 0.25 + 0.55 * hash21(vec2<f32>(cell_idx.x, 3.1));
        let phase = hash21(vec2<f32>(cell_idx.x, 7.7)) * 2.0;
        let head = fract(time * speed * 0.5 + phase) * 1.6 * rows;
        let behind = head - cell_idx.y;
        let tail = select(0.0, exp(-behind / (rows * 0.18)), behind >= 0.0);
        light = 0.22 + 1.1 * tail;
        if (behind >= 0.0 && behind < 1.0) {
            glow = vec3<f32>(0.45, 0.9, 0.55);
        }
        if (tail > 0.55) {
            glyph_idx = floor((0.3 + 0.69 * hash21(cell_idx + floor(time * 9.0))) * ramp_count);
        }
    } else if (effect == 2) {
        // Wave: a slow ripple spreading from the centre.
        let aspect = vec2<f32>(u.resolution.x / max(u.resolution.y, 1.0), 1.0);
        let dist = length((cell_center_uv - 0.5) * aspect);
        light = 0.85 + 0.45 * sin(dist * 18.0 - time * 3.0);
    } else if (effect == 3) {
        // Glitch: now and then some rows scramble.
        let tick = floor(time * 8.0);
        if (hash21(vec2<f32>(cell_idx.y, tick)) > 0.96) {
            glyph_idx = floor(hash21(cell_idx + tick) * ramp_count);
            light = 1.5;
        }
    } else if (effect == 4) {
        // Shimmer: individual characters flicker to their neighbours.
        let tick = floor(time * 6.0 + hash21(cell_idx) * 6.0);
        let r = hash21(cell_idx + tick);
        if (r > 0.88 && glyph_idx < ramp_count) {
            glyph_idx = clamp(glyph_idx + select(-1.0, 1.0, r > 0.94), 0.0, ramp_count - 1.0);
            light = 1.25;
        }
    } else if (effect == 5) {
        // Scan: a bright bar travelling down the screen.
        let bar = fract(time * 0.18) * 1.3 - 0.15;
        light = 0.8 + 0.9 * exp(-abs(cell_center_uv.y - bar) * 22.0);
    }

    var fg_out = fg_col * light + glow + bloom_glow;
    var bg_out = bg_col + bloom_glow;

    // Bright phosphor flash along the Matrix Cascade / Glitch transition front
    if (transition_flash > 0.01) {
        let flash_col = select(u.col4.rgb, vec3<f32>(0.68, 1.0, 0.78), tr_style == 2);
        fg_out += flash_col * transition_flash * 1.2;
        bg_out += flash_col * transition_flash * 0.35;
    }

    return CellOut(vec4<f32>(fg_out, glyph_idx), vec4<f32>(bg_out, 1.0));
}

// Runs once per screen pixel, so it does as little as possible.
@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    var color: vec3<f32>;
    if (u.params2.z > 0.5) {
        // Plain video wallpaper.
        let canvas_uv = u.uv_rect.xy + in.uv * u.uv_rect.zw;
        let mixed = select(1.0, clamp(u.prev_resolution.z, 0.0, 1.0), u.prev_resolution.w > 0.5);
        color = sample_blended(canvas_uv, mixed);
    } else {
        let screen_px = in.uv * u.resolution.xy;
        let cell_px = max(u.grid.xy, vec2<f32>(4.0, 6.0));
        let cell = vec2<i32>(floor(screen_px / cell_px));
        let local = clamp(fract(screen_px / cell_px), vec2<f32>(0.01), vec2<f32>(0.99));
        let fg = textureLoad(cell_fg, cell, 0);
        let bg = textureLoad(cell_bg, cell, 0).rgb;
        let total_glyphs = max(u.grid.w, 1.0);
        let atlas_uv = vec2<f32>((floor(fg.a + 0.5) + local.x) / total_glyphs, local.y);
        let coverage = textureSampleLevel(atlas_tex, atlas_samp, atlas_uv, 0.0).r;
        color = mix(bg, fg.rgb, smoothstep(0.14, 0.72, coverage));
        if (u.params1.w > 0.5) {
            color *= 0.86 + 0.14 * sin(screen_px.y * 1.65);
        }
        color *= 1.0 - smoothstep(0.45, 0.92, length(in.uv - 0.5)) * 0.24;
    }
    return vec4<f32>(clamp(color, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
