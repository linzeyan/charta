//! Every chart charta can draw, as gpui views. Run with `make run-gpui`.

use gpui::{App, Bounds, TaskExt, WindowBounds, WindowOptions, px, size};

fn main() {
    charta_gpui_gallery::application().run(|cx: &mut App| {
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let bounds = Bounds::centered(None, size(px(980.0), px(600.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| charta_gpui_gallery::open(window, cx, None),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
