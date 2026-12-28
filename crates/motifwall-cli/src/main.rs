//! `motifwall` — Sprint 3–5 Fast CLI Controller for `motifd`


use anyhow::{anyhow, Result};
use ascii_core::{
    BatteryPolicy, ColorMode, FitMode, IpcClient, IpcRequest, IpcResponse, LayoutMode,
    MediaSourceSpec, PauseRule, RampPreset, StylePatch, TransitionStyle, STYLE_PRESET_NAMES,
};
use std::path::PathBuf;

fn print_help() {
    println!(
        "motifwall v0.5 — CLI Controller for the MotifWall Headless Daemon (`motifd`)\n\n\
         COMMANDS:\n  \
         status                        Show daemon status, smart-pause, battery, playlist, proxy & monitors\n  \
         monitors                      List connected monitors & their active wallpapers\n  \
         set [OPTS] <FILE|demo>        Set wallpaper (video, GIF, image, or `demo`)\n      \
             --monitor <NAME>          Assign to one monitor (switches to independent mode)\n      \
             --clone | --span          Share or span across all monitors\n      \
             --transition <STYLE>      none|crossfade|matrix|glitch|wipe|iris|dissolve|blinds\n  \
         next [--monitor <NAME>]       Advance playlist with GPU transition\n  \
         prev [--monitor <NAME>]       Previous playlist wallpaper with GPU transition\n  \
         performance <MODE>            balanced | gpu-disk | gpu | cpu-ram | gpu-ram | all\n  \
         gpu <CHOICE>                  auto | integrated | dedicated\n  \
         preset <NAME> [--monitor <N>] Apply curated Sprint 5 preset:\n      \
             {}\n  \
         playlist [OPTS]               Configure Sprint 4 automatic wallpaper changer\n      \
             --monitor <NAME>          Configure per-monitor playlist\n      \
             --enable <on|off>         Enable/disable timed rotation\n      \
             --folder <DIR>            Add folder to watch for videos/GIFs/images\n      \
             --clear-folders           Remove watched folders\n      \
             --remove-folder <DIR>     Stop watching one folder\n      \
             --day-night <on|off>      Use different wallpapers by day and night\n      \
             --day <FILE|DIR|none>     What to show by day\n      \
             --night <FILE|DIR|none>   What to show by night\n      \
             --day-start <0..23>       Hour the day begins (local time, default 7)\n      \
             --night-start <0..23>     Hour the night begins (default 19)\n      \
             --interval <SECS>         Seconds between automatic changes (0 = never)\n      \
             --shuffle <on|off>        Shuffle playback order\n      \
             --transition <STYLE>      none|crossfade|matrix|glitch|wipe|iris|dissolve|blinds\n      \
             --duration <SECS>         GPU transition duration (e.g. 1.5)\n  \
         smart-pause [OPTS]            Configure Sprint 4 occlusion & battery auto-pause\n      \
             --rule <MODE>             disabled | per-monitor | pause-all\n      \
             --battery <MODE>          keep | pause | low-fps:15\n      \
             --maximized <on|off>      Also pause on maximized windows\n  \
         stats                         Frames per second and decoder per screen\n  \
         proxy <status|clear>          Inspect or clear Sprint 5 Smart 480p Proxy Cache\n  \
         layout <independent|clone|span>  Switch multi-monitor layout mode\n  \
         filter reset | --<NAME> <VALUE> Live filters for original video:\n                                       brightness contrast saturation gamma hue (-100..100)\n                                       sharpen blur vignette grain pixelate (0..100)\n                                       speed (25..200), deband (on|off),\n                                       upscaler (fast|smooth|sharp),\n                                       look (none|bw|sepia|cinematic|vivid|warm|cool|neon)\n  \
         on | off [--monitor <NAME>]   Turn the wallpaper on or off\n  \
         pause | resume | toggle [--monitor <NAME>]\n  \
         style [OPTS]                  Update live GPU ASCII shader settings\n      \
             --monitor <NAME>          Apply only to one monitor\n      \
             --cell <4..48>            Character cell width in pixels\n      \
             --ramp <NAME|custom:...>  standard | detailed | minimal | blocks | braille | katakana | binary | dots | symbols | letters | numbers\n      \
             --color <MODE>            true | matrix | amber | duotone | inverted\n      \
             --palette <0..5>          Duotone palette index\n      \
             --fit <MODE>              fill | fit | stretch\n      \
             --edges <on|off>          Toggle 3x3 Sobel edge-aware ASCII\n      \
             --bloom <0.0..1.2>        Phosphor bloom halo strength\n      \
             --scanlines <on|off>      Toggle CRT scanlines\n      \
             --contrast <0.4..2.5>     Luminance contrast\n      \
             --brightness <0.2..2.2>   Brightness gain\n      \
             --render <ascii|video>    ASCII art, or the video itself\n      \
             --effect <NAME>           none|rain|wave|glitch|shimmer|scan\n      \
             --fps <10..60>            Target video FPS cap\n      \
             --font <FILE|default>     Font for ASCII art\n  \
         reload | save | stop          Hot-reload, save config.toml, or stop `motifd`\n  \
         backup [on|off|now|list|restore N]  Automatic backups (off at first) and earlier copies\n",
        STYLE_PRESET_NAMES.join(" | ")
    );
}

fn parse_bool_flag(raw: &str) -> Result<bool> {
    match raw.to_ascii_lowercase().as_str() {
        "on" | "true" | "1" | "yes" => Ok(true),
        "off" | "false" | "0" | "no" => Ok(false),
        other => Err(anyhow!("Expected on|off, got '{other}'")),
    }
}

fn resolve_path_string(raw: &str) -> Result<String> {
    let path = PathBuf::from(raw);
    let abs = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()?.join(path)
    };
    let final_path = std::fs::canonicalize(&abs).unwrap_or(abs);
    Ok(final_path.to_string_lossy().to_string())
}

/// A path for day or night, checked; `none` means empty.
fn period_source(raw: &str) -> Result<String> {
    if raw == "none" || raw.is_empty() {
        return Ok(String::new());
    }
    let path = resolve_path_string(raw)?;
    if !std::path::Path::new(&path).exists() {
        return Err(anyhow!("Not found: {path}"));
    }
    Ok(path)
}

fn parse_hour(raw: &str) -> Result<u8> {
    raw.parse().ok().filter(|h| *h < 24).ok_or_else(|| anyhow!("Expected an hour from 0 to 23, got '{raw}'"))
}

fn resolve_media_spec(raw: &str) -> Result<MediaSourceSpec> {
    if raw.eq_ignore_ascii_case("demo") || raw.eq_ignore_ascii_case("procedural") {
        return Ok(MediaSourceSpec::Procedural);
    }
    Ok(MediaSourceSpec::File(resolve_path_string(raw)?))
}

fn parse_optional_monitor(args: &mut impl Iterator<Item = String>) -> Result<Option<String>> {
    let mut monitor = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--monitor" | "-m" => {
                monitor = Some(
                    args.next()
                        .ok_or_else(|| anyhow!("--monitor requires a monitor name"))?,
                );
            }
            other => return Err(anyhow!("Unexpected argument '{other}'")),
        }
    }
    Ok(monitor)
}

fn parse_step_args(
    args: &mut impl Iterator<Item = String>,
) -> Result<(Option<String>, Option<TransitionStyle>)> {
    let mut monitor = None;
    let mut transition = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--monitor" | "-m" => {
                monitor = Some(
                    args.next()
                        .ok_or_else(|| anyhow!("--monitor requires a name"))?,
                );
            }
            "--transition" | "-t" => {
                let v = args
                    .next()
                    .ok_or_else(|| anyhow!("--transition requires none|crossfade|matrix|glitch|wipe|iris|dissolve|blinds"))?;
                transition = Some(
                    TransitionStyle::parse(&v)
                        .ok_or_else(|| anyhow!("Unknown transition '{v}'"))?,
                );
            }
            other => return Err(anyhow!("Unexpected argument '{other}'")),
        }
    }
    Ok((monitor, transition))
}

fn build_request(mut args: impl Iterator<Item = String>) -> Result<IpcRequest> {
    let Some(cmd) = args.next() else {
        print_help();
        std::process::exit(0);
    };

    match cmd.as_str() {
        "-h" | "--help" | "help" => {
            print_help();
            std::process::exit(0);
        }
        "status" => Ok(IpcRequest::GetStatus),
        "monitors" => Ok(IpcRequest::ListMonitors),
        "reload" => Ok(IpcRequest::ReloadConfig),
        "save" => Ok(IpcRequest::SaveConfig),
        "stop" | "quit" => Ok(IpcRequest::Shutdown),
        "pause" => Ok(IpcRequest::SetPaused {
            monitor: parse_optional_monitor(&mut args)?,
            paused: true,
        }),
        "resume" | "play" => Ok(IpcRequest::SetPaused {
            monitor: parse_optional_monitor(&mut args)?,
            paused: false,
        }),
        "toggle" => Ok(IpcRequest::TogglePaused {
            monitor: parse_optional_monitor(&mut args)?,
        }),
        "next" => {
            let (monitor, transition) = parse_step_args(&mut args)?;
            Ok(IpcRequest::NextWallpaper {
                monitor,
                transition,
            })
        }
        "prev" | "previous" => {
            let (monitor, transition) = parse_step_args(&mut args)?;
            Ok(IpcRequest::PrevWallpaper {
                monitor,
                transition,
            })
        }
        "performance" => {
            let v = args.next().ok_or_else(|| anyhow!("performance needs balanced|gpu-disk|gpu|cpu-ram|gpu-ram|all"))?;
            Ok(IpcRequest::SetPerformance {
                mode: ascii_core::Performance::parse(&v)
                    .ok_or_else(|| anyhow!("performance needs balanced|gpu-disk|gpu|cpu-ram|gpu-ram|all"))?,
            })
        }
        "gpu" => {
            let usage = "gpu needs auto|integrated|dedicated";
            let v = args.next().ok_or_else(|| anyhow!(usage))?;
            Ok(IpcRequest::SetGpu {
                gpu: ascii_core::drivers::GpuChoice::parse(&v).ok_or_else(|| anyhow!(usage))?,
            })
        }
        "backup" => match args.next().as_deref() {
            Some(v @ ("on" | "off")) => Ok(IpcRequest::SetBackups { on: v == "on" }),
            _ => Err(anyhow!("usage: motifwall backup [on | off | now | list | restore NAME]")),
        },
        "on" | "off" => Ok(IpcRequest::PatchStyle {
            monitor: parse_optional_monitor(&mut args)?,
            patch: StylePatch { enabled: Some(cmd == "on"), ..StylePatch::default() },
        }),
        "filter" => {
            let mut monitor = None;
            let mut patch = StylePatch::default();
            let mut check = ascii_core::Filters::default();
            while let Some(arg) = args.next() {
                if arg == "--monitor" || arg == "-m" {
                    monitor = Some(args.next().ok_or_else(|| anyhow!("--monitor requires a name"))?);
                    continue;
                }
                let (name, value) = if arg == "reset" {
                    (arg, String::new())
                } else {
                    let name = arg.strip_prefix("--").ok_or_else(|| anyhow!("unexpected '{arg}'"))?;
                    let value = args.next().ok_or_else(|| anyhow!("{arg} needs a value"))?;
                    (name.to_string(), value)
                };
                check.set(&name, &value).map_err(|e| anyhow!(e))?;
                patch.filters.push((name, value));
            }
            Ok(IpcRequest::PatchStyle { monitor, patch })
        }
        "preset" => {
            let mut preset = None;
            let mut monitor = None;
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--monitor" | "-m" => {
                        monitor = Some(
                            args.next()
                                .ok_or_else(|| anyhow!("--monitor requires a name"))?,
                        );
                    }
                    other if other.starts_with('-') => {
                        return Err(anyhow!("Unknown option '{other}' for `preset`"));
                    }
                    val => preset = Some(val.to_string()),
                }
            }
            let name = preset.ok_or_else(|| {
                anyhow!(
                    "`preset` requires a name: {}",
                    STYLE_PRESET_NAMES.join(" | ")
                )
            })?;
            Ok(IpcRequest::ApplyPreset {
                monitor,
                preset: name,
            })
        }
        "playlist" => {
            let mut monitor = None;
            let mut enabled = None;
            let mut add_folder = None;
            let mut clear_folders = false;
            let mut interval_secs = None;
            let mut shuffle = None;
            let mut transition = None;
            let mut transition_secs = None;
            let mut remove_folder = None;
            let mut day_night = None;
            let mut day_start_hour = None;
            let mut night_start_hour = None;
            let mut day_source = None;
            let mut night_source = None;

            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--monitor" | "-m" => {
                        monitor = Some(
                            args.next()
                                .ok_or_else(|| anyhow!("--monitor requires a name"))?,
                        );
                    }
                    "--enable" => {
                        let v = args.next().ok_or_else(|| anyhow!("--enable needs on|off"))?;
                        enabled = Some(parse_bool_flag(&v)?);
                    }
                    "--folder" => {
                        let v = args.next().ok_or_else(|| anyhow!("--folder needs a path"))?;
                        add_folder = Some(resolve_path_string(&v)?);
                    }
                    "--clear-folders" => clear_folders = true,
                    "--remove-folder" => {
                        let v = args.next().ok_or_else(|| anyhow!("--remove-folder needs a path"))?;
                        remove_folder = Some(resolve_path_string(&v)?);
                    }
                    "--day-night" => {
                        let v = args.next().ok_or_else(|| anyhow!("--day-night needs on|off"))?;
                        day_night = Some(parse_bool_flag(&v)?);
                    }
                    "--day" => {
                        let v = args.next().ok_or_else(|| anyhow!("--day needs a path or none"))?;
                        day_source = Some(period_source(&v)?);
                    }
                    "--night" => {
                        let v = args.next().ok_or_else(|| anyhow!("--night needs a path or none"))?;
                        night_source = Some(period_source(&v)?);
                    }
                    "--day-start" => {
                        let v = args.next().ok_or_else(|| anyhow!("--day-start needs an hour"))?;
                        day_start_hour = Some(parse_hour(&v)?);
                    }
                    "--night-start" => {
                        let v = args.next().ok_or_else(|| anyhow!("--night-start needs an hour"))?;
                        night_start_hour = Some(parse_hour(&v)?);
                    }
                    "--interval" => {
                        let v = args.next().ok_or_else(|| anyhow!("--interval needs seconds"))?;
                        interval_secs = Some(v.parse::<u64>()?);
                    }
                    "--shuffle" => {
                        let v = args.next().ok_or_else(|| anyhow!("--shuffle needs on|off"))?;
                        shuffle = Some(parse_bool_flag(&v)?);
                    }
                    "--transition" => {
                        let v = args.next().ok_or_else(|| anyhow!("--transition needs a style"))?;
                        transition = Some(
                            TransitionStyle::parse(&v)
                                .ok_or_else(|| anyhow!("Unknown transition '{v}'"))?,
                        );
                    }
                    "--duration" => {
                        let v = args.next().ok_or_else(|| anyhow!("--duration needs seconds"))?;
                        transition_secs = Some(v.parse::<f32>()?);
                    }
                    other => return Err(anyhow!("Unknown option '{other}' for `playlist`")),
                }
            }
            Ok(IpcRequest::ConfigurePlaylist {
                monitor,
                enabled,
                add_folder,
                clear_folders,
                interval_secs,
                shuffle,
                transition,
                transition_secs,
                remove_folder,
                day_night,
                day_start_hour,
                night_start_hour,
                day_source,
                night_source,
            })
        }
        "smart-pause" => {
            let mut rule = None;
            let mut battery = None;
            let mut pause_on_maximized = None;
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--rule" => {
                        let v = args.next().ok_or_else(|| anyhow!("--rule needs a value"))?;
                        rule = Some(
                            PauseRule::parse(&v)
                                .ok_or_else(|| anyhow!("Unknown pause rule '{v}'"))?,
                        );
                    }
                    "--battery" => {
                        let v = args.next().ok_or_else(|| anyhow!("--battery needs a value"))?;
                        battery = Some(
                            BatteryPolicy::parse(&v)
                                .ok_or_else(|| anyhow!("Unknown battery policy '{v}'"))?,
                        );
                    }
                    "--maximized" => {
                        let v = args.next().ok_or_else(|| anyhow!("--maximized needs on|off"))?;
                        pause_on_maximized = Some(parse_bool_flag(&v)?);
                    }
                    other => return Err(anyhow!("Unknown option '{other}' for `smart-pause`")),
                }
            }
            Ok(IpcRequest::ConfigureSmartPause {
                rule,
                battery,
                pause_on_maximized,
            })
        }
        "stats" => Ok(IpcRequest::Stats),
        "proxy" => {
            let sub = args.next().unwrap_or_else(|| "status".to_string());
            match sub.to_ascii_lowercase().as_str() {
                "status" => Ok(IpcRequest::ProxyStatus),
                "clear" => Ok(IpcRequest::ClearProxyCache),
                other => Err(anyhow!("Unknown proxy subcommand '{other}'. Use status|clear.")),
            }
        }
        "layout" => {
            let raw = args
                .next()
                .ok_or_else(|| anyhow!("layout requires independent | clone | span"))?;
            let layout = LayoutMode::parse(&raw)
                .ok_or_else(|| anyhow!("Unknown layout '{raw}'. Use independent|clone|span."))?;
            Ok(IpcRequest::SetLayout { layout })
        }
        "set" => {
            let mut monitor = None;
            let mut layout = None;
            let mut transition = None;
            let mut media_arg = None;

            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--monitor" | "-m" => {
                        monitor = Some(
                            args.next()
                                .ok_or_else(|| anyhow!("--monitor requires a name"))?,
                        );
                    }
                    "--clone" => layout = Some(LayoutMode::Clone),
                    "--span" => layout = Some(LayoutMode::Span),
                    "--independent" => layout = Some(LayoutMode::Independent),
                    "--transition" | "-t" => {
                        let v = args.next().ok_or_else(|| anyhow!("--transition needs a style"))?;
                        transition = Some(
                            TransitionStyle::parse(&v)
                                .ok_or_else(|| anyhow!("Unknown transition '{v}'"))?,
                        );
                    }
                    other if other.starts_with('-') => {
                        return Err(anyhow!("Unknown option '{other}' for `set`"));
                    }
                    val => media_arg = Some(val.to_string()),
                }
            }
            let raw_media = media_arg
                .ok_or_else(|| anyhow!("`set` requires a media file path or `demo`"))?;
            let source = resolve_media_spec(&raw_media)?;
            Ok(IpcRequest::SetMedia {
                monitor,
                layout,
                source,
                transition,
            })
        }
        "style" => {
            let mut monitor = None;
            let mut patch = StylePatch::default();
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--monitor" | "-m" => {
                        monitor = Some(
                            args.next()
                                .ok_or_else(|| anyhow!("--monitor requires a name"))?,
                        );
                    }
                    "--cell" => {
                        let v = args.next().ok_or_else(|| anyhow!("--cell needs a number"))?;
                        patch.cell_width_px = Some(v.parse::<f32>()?);
                    }
                    "--ramp" => {
                        let v = args.next().ok_or_else(|| anyhow!("--ramp needs a value"))?;
                        patch.ramp = Some(RampPreset::parse(&v));
                    }
                    "--color" => {
                        let v = args.next().ok_or_else(|| anyhow!("--color needs a mode"))?;
                        patch.color_mode = Some(
                            ColorMode::parse(&v)
                                .ok_or_else(|| anyhow!("Unknown color mode '{v}'"))?,
                        );
                    }
                    "--palette" => {
                        let v = args.next().ok_or_else(|| anyhow!("--palette needs 0..5"))?;
                        patch.palette_index = Some(v.parse::<usize>()?);
                    }
                    "--fit" => {
                        let v = args.next().ok_or_else(|| anyhow!("--fit needs fill|fit|stretch"))?;
                        patch.fit_mode = Some(
                            FitMode::parse(&v).ok_or_else(|| anyhow!("Unknown fit mode '{v}'"))?,
                        );
                    }
                    "--edges" => {
                        let v = args.next().ok_or_else(|| anyhow!("--edges needs on|off"))?;
                        patch.edge_aware = Some(parse_bool_flag(&v)?);
                    }
                    "--bloom" => {
                        let v = args.next().ok_or_else(|| anyhow!("--bloom needs 0.0..1.2"))?;
                        patch.bloom_strength = Some(v.parse::<f32>()?);
                    }
                    "--scanlines" => {
                        let v = args.next().ok_or_else(|| anyhow!("--scanlines needs on|off"))?;
                        patch.scanlines = Some(parse_bool_flag(&v)?);
                    }
                    "--contrast" => {
                        let v = args.next().ok_or_else(|| anyhow!("--contrast needs a float"))?;
                        patch.contrast = Some(v.parse::<f32>()?);
                    }
                    "--brightness" => {
                        let v = args.next().ok_or_else(|| anyhow!("--brightness needs a float"))?;
                        patch.brightness = Some(v.parse::<f32>()?);
                    }
                    "--fps" => {
                        let v = args.next().ok_or_else(|| anyhow!("--fps needs 10..60"))?;
                        patch.fps_cap = Some(v.parse::<u32>()?);
                    }
                    "--effect" => {
                        let v = args.next().ok_or_else(|| anyhow!("--effect needs a name"))?;
                        patch.effect = Some(
                            ascii_core::Effect::parse(&v)
                                .ok_or_else(|| anyhow!("Unknown effect '{v}'"))?,
                        );
                    }
                    "--font" => {
                        let v = args.next().ok_or_else(|| anyhow!("--font needs a file or default"))?;
                        patch.font_path = Some(match v.as_str() {
                            "default" | "" => String::new(),
                            file => {
                                let path = resolve_path_string(file)?;
                                if !std::path::Path::new(&path).is_file() {
                                    return Err(anyhow!("Font file not found: {path}"));
                                }
                                path
                            }
                        });
                    }
                    "--still" => {
                        let v = args.next().ok_or_else(|| anyhow!("--still needs on|off"))?;
                        patch.still = Some(parse_bool_flag(&v)?);
                    }
                    "--render" => {
                        let v = args.next().ok_or_else(|| anyhow!("--render needs ascii|video"))?;
                        patch.plain_video = Some(match v.as_str() {
                            "ascii" => false,
                            "video" => true,
                            _ => return Err(anyhow!("--render needs ascii|video")),
                        });
                    }
                    other => return Err(anyhow!("Unknown option '{other}' for `style`")),
                }
            }
            Ok(IpcRequest::PatchStyle { monitor, patch })
        }
        other => Err(anyhow!("Unknown command '{other}'. Run `motifwall --help`.")),
    }
}

/// `motifwall backup [now | list | restore NAME]`, which works without `motifd`.
fn backup(args: &[String]) -> Result<()> {
    use ascii_core::backup;
    let file = ascii_core::DaemonConfig::default_path();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] | ["now"] => {
            let made = backup::save(&file, std::time::Duration::ZERO)?;
            println!("{}", if made { "Settings backed up" } else { "Already backed up" });
        }
        ["list"] => {
            for b in backup::list(&file) {
                let minutes = std::time::UNIX_EPOCH.elapsed()?.as_secs().saturating_sub(b.taken) / 60;
                println!("{}  {minutes} min ago", b.name);
            }
        }
        ["restore", name] => {
            backup::restore(&file, name)?;
            // A daemon that is not running reads the file when it starts.
            let _ = IpcClient::send(&IpcRequest::ReloadConfig);
            println!("Settings restored");
        }
        _ => return Err(anyhow!("usage: motifwall backup [now | list | restore NAME]")),
    }
    Ok(())
}

fn run() -> Result<()> {
    let args = std::env::args().skip(1).peekable();
    // `backup on` and `off` change a setting, which `motifd` holds.
    let mut ahead = std::env::args().skip(1);
    if ahead.next().is_some_and(|a| a == "backup") && !ahead.next().is_some_and(|a| a == "on" || a == "off") {
        return backup(&args.skip(1).collect::<Vec<_>>());
    }
    let req = build_request(args)?;
    let resp = IpcClient::send(&req)?;
    match resp {
        IpcResponse::Ok { message } => {
            println!("OK: {message}");
        }
        IpcResponse::Stats(st) => {
            for m in st.monitors {
                println!("{}: {} {:.1} fps {} {}x{} {}", m.id, m.drawn_by, m.fps, m.codec, m.width, m.height, m.decoder);
            }
        }
        IpcResponse::Proxy(pr) => {
            println!("Proxy Cache    : {}", if pr.enabled { "ENABLED" } else { "DISABLED" });
            println!("Cache Dir      : {}", pr.cache_dir);
            println!(
                "Cached Files   : {} ({:.2} MB)",
                pr.cached_files,
                pr.total_bytes as f64 / (1024.0 * 1024.0)
            );
            println!("Active Jobs    : {}", pr.active_jobs);
        }
        IpcResponse::Status(st) => {
            println!("Backend        : {}", st.backend);
            println!("Layout         : {}", st.layout.label());
            println!(
                "Power / Guard  : {} | rule={} | battery={}",
                if st.on_battery { "ON BATTERY" } else { "AC POWER" },
                st.smart_pause_rule,
                st.battery_policy
            );
            println!(
                "Playlist       : {} ({} items, transition={})",
                if st.playlist_enabled { "ENABLED" } else { "disabled" },
                st.playlist_items,
                st.playlist_transition
            );
            println!(
                "Frame cache    : {} ({} clips, {:.1} MB)",
                if st.proxy.enabled { "ON" } else { "OFF" },
                st.proxy.cached_files,
                st.proxy.total_bytes as f64 / (1024.0 * 1024.0)
            );
            println!("Shared Decoders: {}", st.active_decoders);
            println!("Config         : {}", st.config_path);
            println!("Monitors ({}):", st.monitors.len());
            for m in st.monitors {
                let state = if !m.settings.enabled {
                    "OFF".to_string()
                } else if m.paused {
                    "PAUSED (0% GPU)".to_string()
                } else if m.auto_paused {
                    format!(
                        "AUTO-PAUSED: {} (0% GPU)",
                        m.auto_pause_reason.unwrap_or_else(|| "occluded".into())
                    )
                } else if m.is_static {
                    "STATIC (0% GPU idle)".to_string()
                } else {
                    "LIVE".to_string()
                };
                println!(
                    "  - {} [{}x{} @ ({},{})]{} | {} | {} | {}px {} {} Bloom:{:.0}%",
                    m.id,
                    m.width,
                    m.height,
                    m.x,
                    m.y,
                    if m.is_primary { " *" } else { "" },
                    state,
                    m.source,
                    m.cell_width_px as u32,
                    m.ramp,
                    m.color_mode,
                    m.bloom_strength * 100.0
                );
            }
        }
        IpcResponse::Error { message } => {
            return Err(anyhow!("{message}"));
        }
    }
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("Error: {e:#}");
        std::process::exit(1);
    }
}
