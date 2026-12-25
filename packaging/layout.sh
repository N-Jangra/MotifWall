# Sourced by the package builders: copies the app from $bin into $root.
install -Dm755 "$bin/motifd" "$root/usr/bin/motifd"
install -Dm755 "$bin/motifwall" "$root/usr/bin/motifwall"
install -Dm755 packaging/motifwall-open "$root/usr/bin/motifwall-open"
for f in gnome-extension/motifwall@local/*; do
    install -Dm644 "$f" "$root/usr/share/gnome-shell/extensions/motifwall@local/${f##*/}"
done

entry() { # file, name, command, extra line
    mkdir -p "$(dirname "$1")"
    printf '[Desktop Entry]\nType=Application\nName=%s\nExec=%s\n%s\n' "$2" "$3" "$4" > "$1"
}
entry "$root/usr/share/applications/motifwall.desktop" MotifWall motifwall-open 'Categories=Utility;
Icon=motifwall
StartupWMClass=chrome-127.0.0.1__motifwall-Default'
# Other browsers give the window their own prefix.
for browser in brave msedge; do
    entry "$root/usr/share/applications/$browser-127.0.0.1__motifwall-Default.desktop" MotifWall motifwall-open 'NoDisplay=true
Icon=motifwall'
done
install -Dm644 packaging/motifwall.svg "$root/usr/share/icons/hicolor/scalable/apps/motifwall.svg"
entry "$root/etc/xdg/autostart/motifwall-daemon.desktop" "MotifWall wallpaper" motifd 'NoDisplay=true'
entry "$root/etc/xdg/autostart/motifwall-web.desktop" "MotifWall control page" "motifwall web" 'NoDisplay=true'
