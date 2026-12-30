# Other systems

| System | State |
|---|---|
| Ubuntu, GNOME | Developed and tested here |
| Debian 13, GNOME | Should work; not tested |
| Fedora, GNOME | `.rpm` package; not tested on Fedora |
| Windows 10 and 11 | **Experimental.** Compiles; has never been run |

## Fedora

Build on the Fedora release you will run it on. A package built on another system may need a newer C library.

Enable [RPM Fusion](https://rpmfusion.org) for full video codec support, install Rust with [rustup](https://rustup.rs), then:

```bash
sudo dnf install gcc make rpm-build libxcb-devel gtk4-devel mpv
make rpm
sudo dnf install ./dist/motifwall-*.rpm
```

Log out and back in, then `gnome-extensions enable motifwall@local`.

## Debian

```bash
sudo apt install build-essential libxcb1-dev libgtk-4-dev
make package
sudo apt install ./dist/motifwall_*.deb
```

## Windows (experimental)

1. Install [Rust](https://rustup.rs) with the Visual Studio C++ build tools.
2. Install `ffmpeg` and `mpv`, and make sure both are on `PATH`.
3. In PowerShell, in the project folder:

```powershell
powershell -ExecutionPolicy Bypass -File packaging\windows\build.ps1
powershell -ExecutionPolicy Bypass -File dist\motifwall-windows\install.ps1
```

There is no settings window on Windows: change things with `motifwall.exe` in a terminal (`motifwall --help`).

This installs to `%LOCALAPPDATA%\Programs\MotifWall`, adds a Start menu entry and starts the engine at sign-in. Remove it with `uninstall.ps1` in that folder. Settings are in `%APPDATA%\motifwall`.

Known limits:

- Never run on Windows: expect bugs, especially in placing the window behind the icons.
- If Explorer restarts, `motifd` exits; open MotifWall again from the Start menu.
- The engine listens on `127.0.0.1:47821` with no password (`MOTIFWALL_PORT` changes the port), so other users of the computer can control the wallpaper.
- There is no app icon in the Start menu yet.
