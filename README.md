# <img src="packaging/motifwall.svg" width="36" height="36" align="absmiddle" alt=""> MotifWall

A live wallpaper for Linux. It plays your videos, GIFs and pictures behind the desktop icons, as they are or as ASCII art, with its own setting for every screen.

## Screenshots

<table>
<tr><th width="50%">ASCII art</th><th width="50%">Original video</th></tr>
<tr>
<td width="50%"><img src="examples/wallpaper-ascii.webp" alt="ASCII art wallpaper" width="100%"></td>
<td width="50%"><img src="examples/wallpaper-original.webp" alt="Original video wallpaper" width="100%"></td>
</tr>
</table>

<table>
<tr><th width="50%">Library</th><th width="50%">Customize</th></tr>
<tr>
<td width="50%"><img src="examples/library.png" alt="Library page" width="100%"></td>
<td width="50%"><img src="examples/customize.png" alt="Customize page" width="100%"></td>
</tr>
</table>

<table>
<tr><th width="50%">Settings</th><th width="50%">Resources</th></tr>
<tr>
<td width="50%"><img src="examples/settings.png" alt="Settings page" width="100%"></td>
<td width="50%"><img src="examples/resources.png" alt="Resources page" width="100%"></td>
</tr>
</table>

More in [examples](examples/README.md).

## Features

- **Original video** with live filters: looks, colour, blur, vignette, film grain, upscaling, speed
- **ASCII art** with themes (Matrix rain, wave, glitch and more), colour schemes and character sets
- **Per screen:** a different wallpaper on each, any screen on or off, or one stretched across all
- **Playlist:** change wallpapers on a timer, with transitions on ASCII art and stretched screens
- **Light on resources:** pauses covered screens (GNOME), saves ASCII frames so clips are decoded once, can show a still frame, and draws on integrated graphics when there is one, or on the card you choose
- **Settings window** (GTK) with light and dark mode, favourites, and a command line
- **Top bar menu** (GNOME): pause, next, previous, settings
- **Settings backups** (off until you switch them on; the last five are kept), restored from the window or with `motifwall backup`

## Requirements

### System

Only one machine has been tested, so the minimum column is an estimate.

| | Minimum (estimate) | Tested |
|---|---|---|
| System | 64-bit Linux with X11, or GNOME on Wayland | Ubuntu 26.04, GNOME 50, Wayland |
| Processor | 2 cores, 4 threads | 8 threads |
| Memory | 4 GB, with about 1 GB free | |
| Graphics | Vulkan or OpenGL, with video decoding in hardware | NVIDIA RTX 3050 Laptop |
| Disk for the app | 15 MB, plus its packages | |
| Disk for the cache | up to 3 GB, only for ASCII art | |

The GNOME extension supports GNOME 45 to 50. It keeps the wallpaper below the desktop icons and pauses covered screens. How much MotifWall uses is in [performance](docs/performance.md).

### Packages needed to run it

The `.deb` installs these for you.

| Package | Used for |
|---|---|
| `mpv` | Playing original video and pictures |
| `ffmpeg` | ASCII art, thumbnails, stretching across screens |
| `fontconfig`, `fonts-dejavu-core` | ASCII characters |
| `libxcb1` | The wallpaper windows |
| GTK 4 | The settings window |
| `xdg-utils`, `procps` | Opening folders, finding running processes |
| `mesa-vulkan-drivers` (recommended) | Vulkan on Intel and AMD graphics |
| `fonts-noto-cjk` (recommended) | The Katakana character set |

NVIDIA cards need the NVIDIA driver.

## Install (Ubuntu / Debian)

**1. Install the build tools.** You need these only to build the package. Get Rust from [rustup.rs](https://rustup.rs), then:

```bash
sudo apt install build-essential libxcb1-dev libgtk-4-dev
```

**2. Build and install**, in the project folder:

```bash
make package
sudo apt install ./dist/motifwall_*.deb
```

Build on the system you will run it on: a package built on a newer release may not start on an older one.

**3. Log out and back in.** MotifWall then [starts at every login](docs/usage.md#starting-at-login).

**4. On GNOME, turn the extension on** (needed once):

```bash
gnome-extensions enable motifwall@local
```

**5. Open MotifWall** from the app menu.

For an `.rpm` on Fedora, or for Windows, see [other systems](docs/platforms.md).

### Update

Build the new package, then:

```bash
sudo apt install --reinstall ./dist/motifwall_*.deb
```

Log out and back in.

## Remove

```bash
gnome-extensions disable motifwall@local
pkill -x motifd; pkill -x motifwall-gui
sudo apt purge motifwall
```

To delete your settings and the cache too (your videos are not touched):

```bash
rm -rf ~/.config/motifwall ~/.cache/motifwall
rm -f ~/.config/autostart/motifwall-daemon.desktop
```

If you installed from source with `make install` or `make extension`, run `make uninstall`.

## How to use

The sidebar holds the pages, **Pause / Resume** and the light or dark theme. Above each page, pick one screen or **All screens** (screens that are on come first); what you change applies to that choice. The **Wallpaper** switch beside it turns that choice on or off.

| Page | What you do there |
|---|---|
| **Now showing** | See what is on each screen, go to **Previous** or **Next**, or jump to change or customize it |
| **Library** | **Choose folder…**, search, click a thumbnail to apply it, and star it for **Favourites only**. **Stretch across screens** shows one picture over all of them |
| **Customize** | **Original video** (looks, colour, effects, speed, fit) or **ASCII art** (theme, colour, characters). **Still picture** shows one frame. **Reset to defaults** undoes your changes |
| **Playlist** | Change wallpapers on a timer, shuffled or not, with day and night folders. Transitions show in ASCII art, not on original video |
| **Resources** | Processor, memory and graphics use, overall, per screen and per process |
| **Settings** | Resource use mode, frame rate, pausing behind windows, graphics card (integrated or dedicated), settings backups, clearing the cache and a test pattern |

The same things work from a terminal:

```bash
motifwall set ~/Videos/clip.mp4
motifwall style --render ascii
motifwall pause
motifwall --help
```

## Run from source

Needs the build tools and the packages above. Web-page wallpapers also need
`python3-gi` and `gir1.2-webkit2-4.1`:

```bash
sudo apt install python3-gi gir1.2-webkit2-4.1
```

```bash
make run    # terminal 1: the wallpaper daemon
make gui    # terminal 2: the settings window
```

`make help` lists every target.

## Documentation

| Read | When you want to |
|---|---|
| [Usage](docs/usage.md) | Learn each control, the terminal commands, starting at login, stretching, filters and the cache |
| [Troubleshooting](docs/troubleshooting.md) | Fix a problem. Find the symptom in the left column |
| [Performance](docs/performance.md) | See measured resource use and lower it |
| [Other systems](docs/platforms.md) | Install on Fedora, Debian or Windows |
| [How it works](docs/how-it-works.md) | Understand the parts, where files are kept, and security |
| [Examples](examples/README.md) | See pictures of the wallpaper and every page |

## Platform status

Developed and tested on Ubuntu with GNOME on Wayland (through XWayland). Fedora (`.rpm`), Debian and Windows (experimental, never run) are covered in [other systems](docs/platforms.md). The `wlr-layer-shell` backend (KDE, Hyprland) is untested and drives a single screen.
