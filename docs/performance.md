# Performance

## Now

Measured in December 2026: RTX 3050 Laptop GPU, 8 CPU threads, `motifd` plus
`mpv`, resident memory (RSS), CPU as a share of **one** core, over a few seconds.

| Showing | Memory | CPU | Before |
|---|---|---|---|
| Original video, one 4K screen | about 300 MB | 3% | 460 MB |
| ASCII, two 4K screens, clips already saved | about 125 MB | 3% | 220-350 MB |

On NVIDIA, a video with no look or effect now plays through VDPAU (`mpv
--vo=vdpau`), with brightness and speed still applied. Choosing a filter that
needs the full renderer (contrast, saturation, gamma, hue, blur and the other
effects, a look, or smooth or sharp upscaling) restarts the player on the usual
output and its higher memory use. Banding removal is not applied through VDPAU.
Memory and low-power resource modes, and other cards, are unchanged.

ASCII that decodes a clip as it plays (not saved to disk) now runs `ffmpeg` with
two decoder threads: about 250 MB instead of 420 MB for a 4K clip.

## Earlier runs

These come from an earlier build, and their memory figures are higher than now.

Machine: RTX 3050 Laptop GPU, 8 CPU threads. Screens: 4096x2304 and 3840x2160. Clip: `summer-train-by-the-sea-moewalls-com.mp4` (2560x1440, 60 fps, 30 s) on both screens. One run of 20 s each, so expect a few points of variation. CPU is percent of **one** core. RAM counts shared libraries proportionally (PSS) and includes `ffmpeg` / `mpv`. With the wallpaper paused the card drew about 4.5 W.

| Setup | CPU | RAM | Video memory | GPU power |
|---|---|---|---|---|
| ASCII, 30 fps | 3% | 242 MB | 222 MB | 20.0 W |
| ASCII, 15 fps | 2% | 270 MB | 222 MB | 5.4 W |
| Original video, 30 fps | 10% | 715 MB | 730 MB | 21.0 W |
| Original video, 15 fps | 8% | 702 MB | 718 MB | 7.1 W |
| Screens off | 1% | 240 MB | 222 MB | 4.7 W |

The ASCII figures are with the clip already cached.

Since these runs, `motifd` starts its renderer only when it has something to draw. With original video on every screen, or the screens off, `motifd` itself fell from about 230-250 MB of RAM and 222 MB of video memory to about 70 MB and 1 MB (RTX 3050, measured with the same clip). After switching from ASCII back to video it stays near 95 MB. The original-video and screens-off rows above are higher than you should see now.

## Live filters

Original video on both screens, 30 fps, one 15 s run each.

| Filters | CPU | GPU power |
|---|---|---|
| None | 8% | 20.7 W |
| Saturation and contrast | 9% | 20.7 W |
| Cinematic, sharpen, vignette | 13% | 23.9 W |
| Blur | 10% | 24.4 W |
| Sharp upscaling | 11% | 41.7 W |

## How it stays light

- **ASCII:** the first pass through a clip decodes it and saves small frames to `~/.cache/motifwall/proxies/`. After that `ffmpeg` does not run. Up to 1 GB per clip and 3 GB in total; the oldest are deleted first. A longer clip is decoded as it plays.
- **Original video:** `mpv` decodes and draws on the graphics card; frames never pass through `motifd`. It uses more video memory than ASCII.
- **Off, paused and covered screens** stop decoding.

## What to choose

- **Least power:** 15 fps, or turn a screen off.
- **Least RAM:** ASCII.
- **Resource use:** the modes are listed in [usage](usage.md#resource-use). The figures above are for **Balanced**.

Stretching one video across screens does not use `mpv`, and is much heavier in original-video mode. A stretched picture is uploaded once and costs little after that.

## Run it yourself

```bash
make bench VIDEO=~/Videos/clip.mp4
bench/bench.py ~/Videos/clip.mp4 'normal=' 'rain=style --effect rain' 'ram=performance memory'
```

A running wallpaper is paused during the run and resumed afterwards.
