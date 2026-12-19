//! One interactive chart in a gpui window: hover for tooltips, click legend
//! entries to hide a series, and zoom by wheel, drag, shift-drag and double
//! click. It follows the system's light or dark appearance.
//!
//! The view keeps its hover, hidden series and zoom itself: make it once, in
//! an entity, and add that entity as a child.
//!
//! Usage: cargo run -p charta-gpui-gallery --example minimal

use charta::LineChart;
use charta::backend::gpui::ChartView;
use gpui::{App, AppContext, Bounds, TaskExt, WindowBounds, WindowOptions, px, size};

fn main() {
    charta_gpui_gallery::application().run(|cx: &mut App| {
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let bounds = Bounds::centered(None, size(px(720.0), px(440.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| {
                let chart = LineChart::new(["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"])
                    .title("Weekly active users (k)")
                    .series("Web", [120.0, 132.0, 101.0, 134.0, 90.0, 230.0, 210.0])
                    .series("iOS", [220.0, 182.0, 191.0, 234.0, 290.0, 330.0, 310.0]);
                cx.new(|_| ChartView::new(Box::new(chart)))
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
