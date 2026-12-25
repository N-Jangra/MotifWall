"""Draws a local web page into one of motifd's wallpaper windows."""
import argparse
import mimetypes
import os

os.environ["GDK_BACKEND"] = "x11"  # the wallpaper window is an X11 window

import gi

gi.require_version("Gdk", "3.0")
gi.require_version("Gtk", "3.0")
gi.require_version("GdkX11", "3.0")
gi.require_version("WebKit2", "4.1")
from gi.repository import Gdk, GdkX11, Gio, GLib, Gtk, WebKit2

args = argparse.ArgumentParser()
args.add_argument("--wid", type=int, required=True)
args.add_argument("--fps", type=int, default=30)
args.add_argument("page")
args = args.parse_args()

page = os.path.realpath(args.page)
root = os.path.dirname(page)
parent = GdkX11.X11Window.foreign_new_for_display(Gdk.Display.get_default(), args.wid)
if parent is None:
    raise SystemExit("the wallpaper window is gone")


def size():
    return parent.get_width(), parent.get_height()


def serve(request):
    """Gives the page files from its own folder, and nothing else."""
    relative = GLib.Uri.parse(request.get_uri(), GLib.UriFlags.NONE).get_path().lstrip("/")
    path = os.path.realpath(os.path.join(root, relative))
    try:
        if not path.startswith(os.path.join(root, "")):
            raise OSError("outside the page's folder")
        with open(path, "rb") as file:
            data = file.read()
    except OSError as error:
        request.finish_error(GLib.Error(str(error)))
        return
    kind = {".js": "text/javascript", ".mjs": "text/javascript", ".wasm": "model/wasm",
            ".glb": "model/gltf-binary", ".gltf": "model/gltf+json"}.get(
        os.path.splitext(path)[1].lower()) or mimetypes.guess_type(path)[0] or "application/octet-stream"
    request.finish(Gio.MemoryInputStream.new_from_bytes(GLib.Bytes.new(data)), len(data), kind)


context = WebKit2.WebContext.new_ephemeral()
context.register_uri_scheme("wallpaper", serve)
security = context.get_security_manager()
security.register_uri_scheme_as_secure("wallpaper")
security.register_uri_scheme_as_cors_enabled("wallpaper")

# Holds animation to the chosen frame rate, and draws large screens at about
# 1920 pixels wide: a 4K canvas costs four times as much.
SCRIPT = """
(() => {
  const scale = Math.min(window.devicePixelRatio, 1920 / %d);
  Object.defineProperty(window, 'devicePixelRatio', {get: () => scale});
  const frame = window.requestAnimationFrame.bind(window), gap = 1000 / %d - 2;
  let waiting = new Map(), next = 0, last = 0, asked = false;
  const tick = now => {
    if (now - last < gap) return frame(tick);
    last = now; asked = false;
    const run = waiting; waiting = new Map();
    for (const call of run.values()) { try { call(now); } catch (e) { console.error(e); } }
  };
  window.requestAnimationFrame = call => {
    waiting.set(++next, call);
    if (!asked) { asked = true; frame(tick); }
    return next;
  };
  window.cancelAnimationFrame = id => waiting.delete(id);
})();
""" % (size()[0], max(args.fps, 1))
# A wallpaper cannot be clicked, so controls would only be in the way.
STYLE = """button, input, select, .top-bar, [class*=controls], [class*=toolbar], [class*=hint]
{ display: none !important } * { cursor: none !important }"""

content = WebKit2.UserContentManager()
content.add_script(WebKit2.UserScript(
    SCRIPT, WebKit2.UserContentInjectedFrames.ALL_FRAMES,
    WebKit2.UserScriptInjectionTime.START, None, None))
content.add_style_sheet(WebKit2.UserStyleSheet(
    STYLE, WebKit2.UserContentInjectedFrames.ALL_FRAMES, WebKit2.UserStyleLevel.USER, None, None))

view = WebKit2.WebView(web_context=context, user_content_manager=content)
view.set_is_muted(True)
view.set_background_color(Gdk.RGBA(0, 0, 0, 1))
view.get_settings().set_hardware_acceleration_policy(WebKit2.HardwareAccelerationPolicy.ALWAYS)
view.connect("web-process-terminated", lambda *_: os._exit(1))

plug = Gtk.Plug.new(args.wid)
plug.add(view)
shown = size()
plug.set_default_size(*shown)
plug.show_all()
plug.get_window().move_resize(0, 0, *shown)
# GTK leaves mapping to an XEmbed host, and this window is not one.
plug.get_window().show()


def watch():
    global shown
    if os.getppid() == 1:
        Gtk.main_quit()
    elif size() != shown:
        shown = size()
        plug.resize(*shown)
        plug.get_window().move_resize(0, 0, *shown)
    return True


GLib.timeout_add_seconds(2, watch)
plug.connect("destroy", Gtk.main_quit)
view.load_uri("wallpaper://page/" + GLib.Uri.escape_string(os.path.basename(page), None, False))
Gtk.main()
