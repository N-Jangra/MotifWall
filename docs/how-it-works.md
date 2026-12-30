# How it works

```
window ──────────> motifwall-gui ──┐
terminal ───────> motifwall ──────┴─ JSON over a private socket ──> motifd ──> one window per screen
                                                                    │
                              GNOME extension ── covered screens ───┘
```

| Part | Role |
|---|---|
| `motifd` | Draws the ASCII art on the GPU (integrated graphics if present; the **Graphics card** setting or `MOTIFWALL_GPU=discrete` overrides), starts the renderer only when needed, saves settings |
| `mpv` | Plays original video straight into the wallpaper window |
| `motifwall` | Command line |
| `motifwall-gui` | The settings window (GTK) |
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

The settings window asks `ffmpeg` for thumbnails, and does everything else through the `motifwall` command. The app icon is `packaging/motifwall.svg`.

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
- Settings backups: `~/.config/motifwall/backups/` (off by default, last five kept)
- Favourites, theme and last folder of the window: `~/.config/motifwall/favourites`, `gui-theme`, `gui-folder`
- Playlist position: `~/.config/motifwall/playlist-state.json`. A restart continues with the same wallpaper, order and time left (to within a minute). Delete it to start over
- Saved ASCII frames: `~/.cache/motifwall/proxies/`
- Thumbnails: `~/.cache/motifwall/thumbs/`

## Memory and CPU

See [performance](performance.md).

## Security

On Linux the engine is reached through `$XDG_RUNTIME_DIR/motifwall.sock`, which only your user can open. It does not listen on the network. `MOTIFWALL_SOCKET` puts the socket elsewhere. Windows uses a local port instead, see [other systems](platforms.md).
