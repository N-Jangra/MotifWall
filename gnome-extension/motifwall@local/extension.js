import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const isWallpaper = w => w.get_wm_class() === 'motifwall';
const isMaximized = w => w.is_maximized ? w.is_maximized()
    : w.get_maximized() === Meta.MaximizeFlags.BOTH;

export default class MotifWallExtension extends Extension {
    enable() {
        this._idle = 0;
        this._report = null;
        this._path = `${GLib.get_user_runtime_dir()}/motifwall-covered`;
        this._restacked = global.display.connect('restacked', () => this._queue());
        this._timer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 500, () => {
            this._reportCovered();
            this._lower();
            return GLib.SOURCE_CONTINUE;
        });
        this._queue();
    }

    disable() {
        global.display.disconnect(this._restacked);
        GLib.source_remove(this._timer);
        if (this._idle)
            GLib.source_remove(this._idle);
        this._idle = 0;
        GLib.unlink(this._path);
    }

    // Restacking from inside the signal handler is not safe, so defer it.
    _queue() {
        this._idle ||= GLib.idle_add(GLib.PRIORITY_DEFAULT, () => {
            this._idle = 0;
            this._lower();
            return GLib.SOURCE_REMOVE;
        });
    }

    _windows() {
        return global.get_window_actors().map(a => a.meta_window);
    }

    _lower() {
        // Not the window actors: the desktop icons extension hides its window
        // from that list, so a wallpaper above the icons would go unnoticed.
        const windows = global.display.sort_windows_by_stacking(
            global.display.list_all_windows?.() ?? this._windows());
        const count = windows.filter(isWallpaper).length;
        // Only act when something is below a wallpaper, to avoid a restack loop.
        if (windows.slice(0, count).every(isWallpaper))
            return;
        windows.filter(isWallpaper).forEach(w => w.lower());
    }

    // Tells the daemon which screens are hidden behind a window.
    _reportCovered() {
        const workspace = global.workspace_manager.get_active_workspace();
        // Screens numbered left to right, then top to bottom, like the daemon does.
        const order = [...Array(global.display.get_n_monitors()).keys()]
            .map(i => [i, global.display.get_monitor_geometry(i)])
            .sort(([, a], [, b]) => a.x - b.x || a.y - b.y)
            .map(([i]) => i);
        const covered = new Map();
        for (const w of this._windows()) {
            if (isWallpaper(w) || w.minimized || w.get_window_type() !== Meta.WindowType.NORMAL ||
                !w.located_on_workspace(workspace))
                continue;
            const screen = order.indexOf(w.get_monitor());
            if (w.is_fullscreen())
                covered.set(screen, 'fullscreen');
            else if (isMaximized(w) && !covered.has(screen))
                covered.set(screen, 'maximized');
        }
        const report = [...covered].map(([screen, state]) => `${screen} ${state}\n`).join('');
        if (report !== this._report) {
            GLib.file_set_contents(this._path, report);
            this._report = report;
        }
    }
}
