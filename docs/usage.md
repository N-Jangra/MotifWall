# Usage

## Starting at login

The installed package starts `motifd` each time you log in. Open **MotifWall** from the app menu for the settings window. Nothing else to do. After installing, log out and back in once, then check:

```bash
pgrep -a motif                          # motifd
gnome-extensions info motifwall@local   # should say ACTIVE
```

If the extension is not ACTIVE, run `gnome-extensions enable motifwall@local`.

To stop it starting at login (your user only):

```bash
mkdir -p ~/.config/autostart
printf '[Desktop Entry]\nType=Application\nName=motifwall-daemon\nHidden=true\n' > ~/.config/autostart/motifwall-daemon.desktop
```

To turn it back on:

```bash
rm ~/.config/autostart/motifwall-daemon.desktop
```

Running from source (`make run`, `make gui`) or `make install` does not add it to login.

## The settings window

Pages are listed on the left, with **Pause / Resume** and **Light/Dark** below them. At the top, pick one screen or **All screens** (screens that are on come first); changes apply to that choice, and the **Wallpaper** switch turns it on or off. The theme follows your system until you pick one.

| Page | What it does |
|---|---|
| Now showing | What is on each screen, with **Previous**, **Next** and shortcuts to change or customize it |
| Library | Click a thumbnail to apply it; search; stretch across screens; star files and show **Favourites only** |
| Customize | Original video or ASCII art, then only that mode's options; **Still picture** and fit |
| Playlist | Change wallpapers on a timer, with transitions. **Never** leaves changing to **Next** and **Previous** (`--interval 0`) |
| Resources | Live CPU, RAM, GPU, video memory, decoding, encoding and frames per second, overall and per screen |
| Settings | Resource use, graphics card, frame rate, pausing behind windows, backups, clearing the cache, demo pattern |

**Choose folder…** opens the desktop's folder window. You can also type a path and press Enter, or go up and into subfolders.

Readable text: **Detailed** characters at size 10 to 14.

## Stretching across screens

Turn on **Stretch across screens** in Library, then click a wallpaper. It applies to all screens, whichever screen is picked.

- **Customize → Fit to screen** decides how it fits. **Fill** covers the screens and cuts off what does not fit: two screens side by side are very wide, so a 16:9 picture loses about half its height. **Fit** shows all of it, with black bars.
- Screens of different physical size or resolution may not line up exactly at the join.
- Pictures keep their full resolution (up to 8192 px wide). Videos are decoded at up to 1920 px, so they look softer, and live filters do not apply.

Clicking a wallpaper with the switch off returns to separate screens.

## Turning screens off

Pick a screen (or **All screens**) at the top, then use the **Wallpaper** switch beside it. An off screen shows the normal desktop wallpaper. From a terminal: `motifwall off --monitor HDMI-1`, `motifwall on`.

## Command line

`motifwall --help` lists everything. Screen names come from `motifwall status`.

```bash
motifwall set ~/Videos/clip.mp4 --monitor HDMI-1
motifwall set ~/Videos/wide.mp4 --span
motifwall toggle --monitor eDP-1
motifwall style --color auto --ramp detailed --cell 12
motifwall playlist --transition iris --duration 2
motifwall playlist --folder ~/Videos --interval 600 --enable on
motifwall playlist --day-night on --day ~/Videos/day --night ~/Videos/night
motifwall playlist --remove-folder ~/Videos
motifwall style --font /usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf
motifwall smart-pause --rule per-monitor --maximized on
motifwall stats           # frames per second and decoder per screen
motifwall proxy status    # cached copies
motifwall proxy clear
motifwall stop
```

Effects: `matrix`, `crossfade`, `glitch`, `wipe`, `iris`, `dissolve`, `blinds`, `none`.

## Cache

MotifWall saves thumbnails and decoded ASCII frames in `~/.cache/motifwall` (frames take up to 3 GB). **Settings → Clear cache** deletes both; they are made again when needed. Your settings and your videos are not touched. From a terminal, `motifwall proxy clear` deletes the frames.

## Video or ASCII, themes and resources

In the window: **Customize** (mode and animated theme, per screen) and **Settings → Resource use** (all screens).

```bash
motifwall style --render video          # the video or picture itself
motifwall style --render ascii
motifwall style --effect rain           # none, rain, wave, glitch, shimmer, scan
motifwall performance gpu-ram           # balanced, gpu-disk, gpu, cpu-ram, gpu-ram, all
motifwall gpu dedicated                # auto, integrated, dedicated
```

Pictures work like videos; animated themes also move on them. See [performance](performance.md).

### Resource use

The graphics card always draws the picture. The mode chooses who decodes the video and what is kept.

| Mode | Decodes | Keeps |
|---|---|---|
| Balanced | CPU once for ASCII, GPU for original video | ASCII frames on disk |
| GPU + disk | GPU once for ASCII, GPU for original video | ASCII frames on disk |
| GPU only | GPU, as it plays | nothing |
| CPU + RAM | CPU | video in RAM |
| GPU + RAM | GPU | video in RAM |
| CPU + GPU + RAM | GPU, with frames copied to the CPU | video in RAM |

For ASCII art, the last two behave the same.

With an NVIDIA card, **Balanced**, **GPU + disk** and **GPU only** play original
video through VDPAU, which takes less memory. A filter other than brightness or
speed switches that screen to `mpv`'s usual output; so does smooth or sharp
upscaling. Banding removal is not applied through VDPAU. See
[performance](performance.md).

## Live filters

**Customize → Original video**, per screen. They apply to **Original video** mode, take effect while the video plays, and never change the file.

- **Look:** black and white, sepia, cinematic, vivid, warm, cool, neon edges
- **Picture:** brightness, contrast, saturation, gamma, hue
- **Effects:** sharpen, blur, vignette, film grain, pixelate
- **Quality and motion:** upscaling (fast, smooth, sharp), banding removal, speed

```bash
motifwall filter --look cinematic --sharpen 40
motifwall filter --saturation -100 --monitor eDP-1
motifwall filter reset
```

Filters do not work on one video stretched across screens.

## Supported files

Video: `mp4`, `webm`, `mkv`, `mov`, `avi`, `m4v`, `wmv`, `flv`, `mpg`, `mpeg`, `ts`, `gif`.
Pictures: `png`, `jpg`, `jpeg`, `webp`, `bmp`. Web pages: `html`, `htm`
(shown on each screen, not stretched).

A playlist takes the files directly in its folders, not in subfolders.

## Backups, stills and pausing

- Automatic backups are off at first. Switch them on under **Settings → Backups**, or with `motifwall backup on`. A copy of the old settings is then kept when they change, at most one every five minutes, and the last five are kept, in `~/.config/motifwall/backups`. The same page restores one or makes one now; from a terminal, `motifwall backup list`, `motifwall backup now` and `motifwall backup restore NAME`.
- **Customize → Still picture** (`motifwall style --still on`) shows one frame of a video and decodes nothing.
- Half a minute after every screen is paused or off, the engine frees its saved frames from memory; resuming reads them again.
- On GNOME, a screen counts as covered when windows hide 90% of it. The top bar menu pauses and skips wallpapers.
- With integrated graphics present the wallpaper is drawn there. To use the other card, choose it under Settings › Graphics card, run `motifwall gpu dedicated`, or set `MOTIFWALL_GPU=discrete`.
