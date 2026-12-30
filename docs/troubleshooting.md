# Troubleshooting

| Problem | Fix |
|---|---|
| Wallpaper covers the icons, or does not pause behind windows | `gnome-extensions info motifwall@local` should say ACTIVE. If it "doesn't exist", log out and back in |
| Nothing pauses when a window covers a screen | Settings shows a warning if the extension is not running. From source, run `make extension`, log out and back in, then `gnome-extensions enable motifwall@local`. A screen counts as covered when windows hide 90% of it, if **Maximized or covering windows count** is on |
| Nothing starts after login | Only the installed package starts by itself. Check `ls /etc/xdg/autostart/motifwall-*` and remove any override in `~/.config/autostart/` |
| Extension changes have no effect | GNOME on Wayland only reloads extensions after logging out |
| The window says the engine is not running | Start `motifd` |
| `motifd is already running` | Stop the other one first: `motifwall stop` |
| A file does not play | Run `motifd` in a terminal; `ffmpeg` errors appear there |
| Picture is unreadable or washed out | **Customize → Reset to defaults** |
| Settings changed by mistake | **Settings → Backups → Restore**, if backups were switched on there beforehand |
| Stretched wallpaper is cut off at the top and bottom | Expected with **Fill**; choose **Customize → Fit to screen → Fit** |
| The app menu shows an old icon | Log out and back in |
| "Wayland layer-shell unavailable" | Expected on GNOME |

## Coming from ASCIIWall

The app was renamed. The package replaces the old one. To keep your settings and saved frames, run this once before starting MotifWall:

```bash
mv ~/.config/asciiwall ~/.config/motifwall
mv ~/.cache/asciiwall ~/.cache/motifwall
```
