import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import St from 'gi://St';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';

const isWallpaper = w => w.get_wm_class() === 'motifwall';
// How much of `area` the rectangles cover together, from 0 to 1.
const coveredShare = (area, rects) => {
    const inside = rects.map(r => ({
        left: Math.max(r.x, area.x), right: Math.min(r.x + r.width, area.x + area.width),
        top: Math.max(r.y, area.y), bottom: Math.min(r.y + r.height, area.y + area.height),
    })).filter(r => r.right > r.left && r.bottom > r.top);
    const edges = [...new Set(inside.flatMap(r => [r.left, r.right]))].sort((a, b) => a - b);
    let total = 0;
    // Between two neighbouring edges, add up the heights without counting twice.
    for (let i = 1; i < edges.length; i++) {
        const spans = inside.filter(r => r.left <= edges[i - 1] && r.right >= edges[i])
            .sort((a, b) => a.top - b.top);
        let reached = -Infinity, height = 0;
        for (const r of spans) {
            height += Math.max(0, r.bottom - Math.max(r.top, reached));
            reached = Math.max(reached, r.bottom);
        }
        total += height * (edges[i] - edges[i - 1]);
    }
    return total / (area.width * area.height);
};
// Windows hiding this much of a screen count as a maximized one.
const ENOUGH = 0.9;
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
        this._addMenu();
    }

    // Pause and skip from the top bar, without opening the window.
    _addMenu() {
        this._button = new PanelMenu.Button(0.0, 'MotifWall');
        this._button.add_child(new St.Icon({icon_name: 'preferences-desktop-wallpaper-symbolic',
            style_class: 'system-status-icon'}));
        for (const [name, ...command] of [['Pause or resume', 'motifwall', 'toggle'],
            ['Next wallpaper', 'motifwall', 'next'], ['Previous wallpaper', 'motifwall', 'prev'],
            ['Settings…', 'motifwall-open']]) {
            this._button.menu.addAction(name, () => {
                try {
                    Gio.Subprocess.new(command, Gio.SubprocessFlags.NONE).wait_async(null, null);
                } catch (e) {
                    console.error(`MotifWall: ${e.message}`);
                }
            });
        }
        Main.panel.addToStatusArea('motifwall', this._button);
    }

    disable() {
        this._button.destroy();
        this._button = null;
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
        const shown = new Map();
        for (const w of this._windows()) {
            if (isWallpaper(w) || w.minimized || w.get_window_type() !== Meta.WindowType.NORMAL ||
                !w.located_on_workspace(workspace))
                continue;
            const screen = order.indexOf(w.get_monitor());
            if (w.is_fullscreen())
                covered.set(screen, 'fullscreen');
            else if (isMaximized(w) && !covered.has(screen))
                covered.set(screen, 'maximized');
            // Desktop icon and dock windows stay off the taskbar; they hide nothing.
            if (!w.skip_taskbar)
                shown.set(w.get_monitor(), [...shown.get(w.get_monitor()) ?? [], w.get_frame_rect()]);
        }
        for (const [monitor, rects] of shown) {
            const screen = order.indexOf(monitor);
            // Without the panel and dock, which windows cannot cover.
            const area = workspace.get_work_area_for_monitor(monitor);
            if (!covered.has(screen) && coveredShare(area, rects) >= ENOUGH)
                covered.set(screen, 'maximized');
        }
        const report = [...covered].sort(([a], [b]) => a - b).map(([screen, state]) => `${screen} ${state}\n`).join('');
        if (report !== this._report) {
            GLib.file_set_contents(this._path, report);
            this._report = report;
        }
    }
}
