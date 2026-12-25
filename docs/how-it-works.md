# How it works

```
browser ──HTTP──> motifwall web ──┐
terminal ───────> motifwall ──────┴─ JSON over 127.0.0.1:47821 ──> motifd ──> one window per screen
                                                                    │
                              GNOME extension ── covered screens ───┘
```

| Part | Role |
|---|---|
| `motifd` | Draws the ASCII art on the GPU (the renderer starts only when needed), saves settings |
| `mpv` | Plays original video straight into the wallpaper window |
| `motifwall` | Command line, and `motifwall web` for the control page |
| GNOME extension | Keeps the wallpaper below the icons; writes covered screens to `$XDG_RUNTIME_DIR/motifwall-covered` |
| `crates/ascii-core` | Settings and messages |
| `crates/ascii-media` | `ffmpeg` decoding and cached copies |
| `crates/ascii-platform` | Windows, screens, auto-pause |
| `crates/ascii-render` | Font atlas and shader |

## Which part draws

| Wallpaper | Drawn by |
|---|---|
| Original video or picture, per screen | `mpv` |
| Web page | WebKit, through a small helper |
| ASCII art | `motifd` |
| Anything stretched across screens | `motifd` |

The control page asks `zenity` for the folder window and `ffmpeg` for thumbnails. The app icon is `packaging/motifwall.svg`.

## Web pages

Any `.html` file in the chosen folder can be a wallpaper, including three.js
scenes. It is shown as it is (no ASCII art, filters or stretching), muted, with
buttons and other controls hidden, at your frame rate, and drawn about 1920
pixels wide on larger screens. It pauses when covered.

The page can read files in its own folder and below, not the rest of your disk.
It can use the network, so pages that load three.js from a website need it.

A web page usually costs more CPU than a video. Needs `python3-gi` and
`gir1.2-webkit2-4.1`.

## Files

- Settings: `~/.config/motifwall/config.toml` (JSON inside, despite the name)
- Playlist position: `~/.config/motifwall/playlist-state.json`. A restart continues with the same wallpaper, order and time left (to within a minute). Delete it to start over
- Saved ASCII frames: `~/.cache/motifwall/proxies/`
- Thumbnails: `~/.cache/motifwall/thumbs/`

## Memory and CPU

See [performance](performance.md).

## Security

The control page listens on this computer only and rejects requests from other websites. Neither port has a password, so other users logged in to the same computer can control the wallpaper.
