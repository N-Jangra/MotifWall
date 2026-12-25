# Usage

## Starting at login

The installed package starts `motifd` and `motifwall web` each time you log in. Nothing else to do. After installing, log out and back in once, then check:

```bash
pgrep -a motif                          # motifd and motifwall web
gnome-extensions info motifwall@local   # should say ACTIVE
```

If the extension is not ACTIVE, run `gnome-extensions enable motifwall@local`.

To stop it starting at login (your user only):

```bash
mkdir -p ~/.config/autostart
for f in motifwall-daemon motifwall-web; do
  printf '[Desktop Entry]\nType=Application\nName=%s\nHidden=true\n' $f > ~/.config/autostart/$f.desktop
done
```

To turn it back on:

```bash
rm ~/.config/autostart/motifwall-{daemon,web}.desktop
```

Running from source (`make run`, `make web`) or `make install` does not add it to login.

## Control page

Pages are listed on the left, with the wallpaper switch, **Pause** and **Light/Dark** below them. At the top of a page, pick **All screens** or one screen; changes apply to that choice. The theme follows your system until you pick one.

| Page | What it does |
|---|---|
| Now showing | What is on each screen, with **Previous**, **Next** and shortcuts to change or customize it |
| Library | Click a thumbnail to apply it; search; stretch across screens |
| Customize | Original video or ASCII art, then only that mode's options |
| Playlist | Change wallpapers on a timer, with transitions. **Never** leaves changing to **Next** and **Previous** (`--interval 0`) |
| Resources | Live CPU, RAM, GPU, video memory, decoding, encoding and frames per second, overall and per screen |
| Settings | Frame rate, pausing behind windows, decoding, clearing the cache, demo pattern |

**Choose folder…** opens the desktop's folder window (needs `zenity`). You can also type a path and press Enter, or go up and into subfolders.

The app menu entry opens the page in its own window if Chrome, Chromium, Brave or Edge is installed.

Readable text: **Detailed** characters at size 10 to 14.

## Stretching across screens

Turn on **Stretch one picture across screens** in Library, then click a wallpaper. It applies to all screens, whichever screen is picked.

- **Customize → Fit to screen** decides how it fits. **Fill** covers the screens and cuts off what does not fit: two screens side by side are very wide, so a 16:9 picture loses about half its height. **Fit** shows all of it, with black bars.
- Screens of different physical size or resolution may not line up exactly at the join.
- Pictures keep their full resolution (up to 8192 px wide). Videos are decoded at up to 1920 px, so they look softer, and live filters do not apply.

Clicking a wallpaper with the switch off returns to separate screens.

## Turning screens off

Pick a screen (or **All screens**) at the top, then use the **Wallpaper on …** switch beside it. An off screen shows the normal desktop wallpaper. From a terminal: `motifwall off --monitor HDMI-1`, `motifwall on`.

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

On the page: **Customize** (mode and animated theme, per screen) and **Settings → Resource use** (all screens).

```bash
motifwall style --render video          # the video or picture itself
motifwall style --render ascii
motifwall style --effect rain           # none, rain, wave, glitch, shimmer, scan
motifwall performance gpu-ram           # balanced, gpu-disk, gpu, cpu-ram, gpu-ram, all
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
