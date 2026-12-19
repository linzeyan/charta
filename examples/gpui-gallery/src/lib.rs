//! The gallery view, and the platform gpui runs on here, for the gallery app,
//! its examples and tests.

use std::rc::Rc;

use charta::Chart;
use charta::backend::gpui::ChartView;
use charta::base::theme::{Color, resolve};
use charta_demos::demos;
use gpui::{
    App, AppContext, Context, Entity, FocusHandle, Hsla, InteractiveElement, IntoElement,
    KeyBinding, ParentElement, Render, Rgba, ScrollStrategy, StatefulInteractiveElement, Styled,
    Subscription, UniformListScrollHandle, Window, WindowAppearance, actions, div, px,
    uniform_list,
};

/// This OS's gpui platform; `headless` opens no windows on screen.
pub fn platform(headless: bool) -> Rc<dyn gpui::Platform> {
    #[cfg(target_os = "macos")]
    return Rc::new(gpui_platform_macos::MacPlatform::new(headless));
    #[cfg(target_os = "linux")]
    return gpui_platform_linux::current_platform(headless);
    #[cfg(target_os = "windows")]
    return Rc::new(
        gpui_platform_windows::WindowsPlatform::new(headless).expect("a Windows platform"),
    );
}

/// A gpui application on this OS's platform.
pub fn application() -> gpui::Application {
    gpui::Application::with_platform(platform(false))
}

/// Opens the gallery in `window`, focused so the arrow keys pick charts. With
/// `dark` unset it follows the system's light or dark setting.
pub fn open(window: &mut Window, cx: &mut App, dark: Option<bool>) -> Entity<Gallery> {
    cx.bind_keys([
        KeyBinding::new("up", Previous, Some("Gallery")),
        KeyBinding::new("down", Next, Some("Gallery")),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("ctrl-q", Quit, None),
    ]);
    let gallery = cx.new(|cx| Gallery::new(window, cx, dark));
    let focus = gallery.read(cx).focus.clone();
    focus.focus(window, cx);
    gallery
}

actions!(gallery, [Previous, Next, Quit]);

const ROW: f32 = 28.0;

/// Every demo by name down the side, the picked one's chart beside them.
/// Up and down pick the previous and next chart.
pub struct Gallery {
    names: Vec<&'static str>,
    charts: Vec<Option<Box<dyn Chart>>>,
    views: Vec<Option<Entity<ChartView>>>,
    pick: usize,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    dark: Option<bool>,
    _appearance: Subscription,
}

impl Gallery {
    pub fn new(window: &mut Window, cx: &mut Context<Self>, dark: Option<bool>) -> Self {
        let (names, charts): (Vec<_>, Vec<_>) =
            demos().into_iter().map(|(n, c)| (n, Some(c))).unzip();
        Gallery {
            views: names.iter().map(|_| None).collect(),
            names,
            charts,
            pick: 0,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            dark,
            _appearance: cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
        }
    }

    fn view(&mut self, cx: &mut Context<Self>) -> Entity<ChartView> {
        let i = self.pick;
        if self.views[i].is_none() {
            let chart = self.charts[i].take().expect("a chart not yet shown");
            let view = match self.dark {
                Some(dark) => ChartView::new(chart).dark(dark),
                None => ChartView::new(chart),
            };
            self.views[i] = Some(cx.new(|_| view));
        }
        self.views[i].clone().expect("made above")
    }

    /// The demo shown, by its index in [`demos`].
    pub fn picked(&self) -> usize {
        self.pick
    }

    /// The view the picked demo is shown in, once drawn.
    pub fn shown(&self) -> Option<Entity<ChartView>> {
        self.views[self.pick].clone()
    }

    pub fn select(&mut self, i: usize, cx: &mut Context<Self>) {
        self.pick = i.min(self.names.len() - 1);
        self.scroll
            .scroll_to_item(self.pick, ScrollStrategy::Nearest);
        cx.notify();
    }
}

fn color(c: Color, dark: bool) -> Hsla {
    let v = resolve(c, dark);
    let unit = |x: u8| x as f32 / 255.0;
    Rgba {
        r: unit(v.0),
        g: unit(v.1),
        b: unit(v.2),
        a: unit(v.3),
    }
    .into()
}

impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = self.dark.unwrap_or_else(|| {
            matches!(
                window.appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            )
        });
        let chart = self.view(cx);
        let pick = self.pick;
        let names = self.names.clone();
        let list = uniform_list(
            "charts",
            names.len(),
            cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|i| {
                        let row = div()
                            .id(i)
                            .w_full()
                            .h(px(ROW))
                            .px_2()
                            .flex()
                            .items_center()
                            .rounded(px(6.0))
                            .text_size(px(13.0))
                            .child(names[i])
                            .on_click(cx.listener(move |g, _, _, cx| g.select(i, cx)));
                        let row = if i == pick {
                            row.bg(color(Color::Wash(0), dark))
                                .text_color(color(Color::TextPrimary, dark))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                        } else {
                            row.text_color(color(Color::TextSecondary, dark))
                                .hover(|s| s.bg(color(Color::Grid, dark)))
                        };
                        div().w_full().px_1().child(row)
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .py_1()
        .size_full();
        div()
            .key_context("Gallery")
            .track_focus(&self.focus)
            .on_action(cx.listener(|g, _: &Previous, _, cx| g.select(g.pick.saturating_sub(1), cx)))
            .on_action(cx.listener(|g, _: &Next, _, cx| g.select(g.pick + 1, cx)))
            .on_action(|_: &Quit, _, cx| cx.quit())
            .size_full()
            .flex()
            .bg(color(Color::Surface, dark))
            .child(
                div()
                    .w(px(208.0))
                    .h_full()
                    .flex_none()
                    .border_r_1()
                    .border_color(color(Color::Border, dark))
                    .child(list),
            )
            .child(div().flex_1().h_full().p_2().child(chart))
    }
}
