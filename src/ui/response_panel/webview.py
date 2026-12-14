"""Private GTK main loop for one preview. Only viewport-sized frames cross the pipe."""
import json
import signal
import struct
import sys

try:
    import gi
    gi.require_version("Gtk", "3.0")
    gi.require_version("WebKit2", "4.1")
    gi.require_foreign("cairo")
    from gi.repository import GLib, Gtk, WebKit2 as WebKit
except (ImportError, ValueError):
    sys.exit(1)  # Optional runtime missing. Rust provides the local fallback.


def policy(view, decision, kind):
    global initial
    if kind == WebKit.PolicyDecisionType.RESPONSE:
        return False
    if initial and kind == WebKit.PolicyDecisionType.NAVIGATION_ACTION:
        initial = False
        return False
    decision.ignore()
    return True


def snapshot(view, result):
    surface = view.get_snapshot_finish(result)
    width, height = surface.get_width(), surface.get_height()
    if surface.get_stride() != width * 4:
        sys.exit(1)
    # Cairo's opaque ARGB32 is BGRA in memory on x86_64 and arm64.
    sys.stdout.buffer.write(struct.pack("<4I", width, height, *natural_size))
    sys.stdout.buffer.write(surface.get_data())
    sys.stdout.buffer.flush()
    signal.alarm(0)
    GLib.io_add_watch(sys.stdin, GLib.PRIORITY_DEFAULT, GLib.IO_IN | GLib.IO_HUP, update)


def evaluated(view, result):
    global natural_size
    value = view.evaluate_javascript_finish(result)
    if base is None:
        natural_size = json.loads(value.to_string())
        if not all(natural_size):
            Gtk.main_quit()
            return
    view.get_snapshot(WebKit.SnapshotRegion.VISIBLE, WebKit.SnapshotOptions.NONE, None, snapshot)


def paint():
    # Page scripts are stripped during parsing and blocked by CSP. Only
    # native input and our image wrapper are used in this isolated world.
    if base is None:
        script = "JSON.stringify([document.images[0].naturalWidth,document.images[0].naturalHeight])"
    else:
        script = f"window.scrollBy({{left:{dx},top:{dy},behavior:'instant'}})"
    view.evaluate_javascript(script, -1, "intesomnia", None, None, evaluated)
    return False


def loaded(view, event):
    if event == WebKit.LoadEvent.FINISHED:
        paint()


def update(*_):
    global dx, dy, html
    line = sys.stdin.buffer.readline()
    if not line:
        Gtk.main_quit()
        return False
    signal.alarm(15)
    width, height, dark, dx, dy = json.loads(line)
    Gtk.Settings.get_default().set_property("gtk-application-prefer-dark-theme", dark)
    if initial:
        window.set_default_size(width, height)
        window.show_all()
        view.load_html(html, base)
        del html
    elif (width, height) != window.get_size():
        # Wait for the new allocation before capturing, even on a busy display.
        def resized(widget, bounds):
            if (bounds.width, bounds.height) == (width, height):
                widget.disconnect(handler)
                GLib.idle_add(paint)

        handler = view.connect("size-allocate", resized)
        window.set_default_size(width, height)
        view.set_size_request(width, height)
    else:
        paint()
    return False


if not Gtk.init_check()[0] or not hasattr(WebKit.WebView, "evaluate_javascript"):
    sys.exit(1)

signal.signal(signal.SIGPIPE, signal.SIG_DFL)
initial = True
natural_size = (0, 0)
base, length = json.loads(sys.stdin.buffer.readline())
html = sys.stdin.buffer.read(length).decode()
window = Gtk.OffscreenWindow()
view = WebKit.WebView.new_with_context(WebKit.WebContext.new_ephemeral())
settings = view.get_settings()
settings.set_enable_javascript_markup(False)
settings.set_hardware_acceleration_policy(WebKit.HardwareAccelerationPolicy.NEVER)
view.connect("decide-policy", policy)
view.connect("load-changed", loaded)
view.connect("load-failed", lambda *_: Gtk.main_quit() or True)
view.connect("web-process-terminated", lambda *_: Gtk.main_quit())
window.add(view)
update()
Gtk.main()
