# Troubleshooting

| Problem | Fix |
|---|---|
| Wallpaper covers the icons, or does not pause behind windows | `gnome-extensions info motifwall@local` should say ACTIVE. If it "doesn't exist", log out and back in |
| Nothing pauses when a window covers a screen | Settings shows a warning if the extension is not running. From source, run `make extension`, log out and back in, then `gnome-extensions enable motifwall@local`. Only maximized and fullscreen windows count |
| Nothing starts after login | Only the installed package starts by itself. Check `ls /etc/xdg/autostart/motifwall-*` and remove any override in `~/.config/autostart/` |
| Extension changes have no effect | GNOME on Wayland only reloads extensions after logging out |
| Page says the daemon is not reachable | Start `motifd` |
| `motifd` cannot bind the address | It is already running: `motifwall stop` |
| A file does not play | Run `motifd` in a terminal; `ffmpeg` errors appear there |
| Picture is unreadable or washed out | **Customize → Reset to defaults** |
| **Choose folder…** says no chooser found | `sudo apt install zenity`, or type the path and press Enter |
| Stretched wallpaper is cut off at the top and bottom | Expected with **Fill**; choose **Customize → Fit to screen → Fit** |
| Page shows the old name or icon | Stop the old `web` process (Ctrl+C or `pkill -f 'wall web'`), start it again and reload. For the app menu icon, log out and back in |
| "Wayland layer-shell unavailable" | Expected on GNOME |

## Coming from ASCIIWall

The app was renamed. The package replaces the old one. To keep your settings and saved frames, run this once before starting MotifWall:

```bash
mv ~/.config/asciiwall ~/.config/motifwall
mv ~/.cache/asciiwall ~/.cache/motifwall
```
