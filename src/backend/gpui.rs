//! gpui backend (feature `gpui`): paints a scene with gpui quads, paths and
//! shaped text, and drives hover, tooltips, legend toggles and zoom from
//! [`Scene::hit_test`], [`Scene::emphasis`] and [`super::gestures`].
//!
//! [`ChartView`] is a view: keep it in an entity and add that entity as a
//! child. It fills the space its parent gives it.
//!
//! ```no_run
//! use charta::BarChart;
//! use charta::backend::gpui::ChartView;
//! use gpui::{AppContext, Context, IntoElement, ParentElement, Render, Styled, Window, div};
//!
//! struct Dashboard {
//!     sales: gpui::Entity<ChartView>,
//! }
//!
//! impl Dashboard {
//!     fn new(cx: &mut Context<Self>) -> Self {
//!         let chart = BarChart::new([("A", 30.0), ("B", 80.0)]).title("Sales");
//!         Dashboard {
//!             sales: cx.new(|_| ChartView::new(Box::new(chart))),
//!         }
//!     }
//! }
//!
//! impl Render for Dashboard {
//!     fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
//!         div().size_full().child(self.sales.clone())
//!     }
//! }
//! ```
//!
//! A chart with a category axis ([`Chart::category_count`]) or a continuous
//! one ([`Chart::plot_scene`]) zooms: the wheel zooms around the pointer,
//! dragging pans, shift-dragging brushes a range (a box, on a chart that
//! zooms y too) to zoom to, and a double click shows everything again.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};

use ::gpui::{
    App, Background, BorderStyle, Bounds, Context, Corners, CursorStyle, DispatchPhase, Font,
    FontWeight, Hitbox, HitboxBehavior, Hsla, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PathBuilder, PathStyle, Pixels, Point, Render, ScrollDelta,
    ScrollEvent, SharedString, Styled, Subscription, TextAlign, TextRun, Window, WindowAppearance,
    WindowTextSystem, canvas, fill, point, px, quad, size, transparent_black,
};
use ::gpui::{FillOptions, FillRule, LineCap, LineJoin, StrokeOptions};
use fontdb::ID;
use ttf_parser::{Face, GlyphId, OutlineBuilder};

use super::gestures::{Change, Gestures};
use super::system_fonts::{Glyph, system};
use crate::Chart;
use crate::base::text::{TextMeasure, Weight};
use crate::base::theme::{Color, resolve};
use crate::scene::{Anchor, Baseline, Emphasis, Hit, HitKind, Mark, PathOp, Rect, Scene, Shape};

const LIFT: f32 = 0.12;
const DIM: f32 = 0.35;
const WHEEL_NOTCH: f32 = 50.0;
const TIP_SIZE: f32 = 12.0;
const TIP_LINE: f32 = 16.2;
const TIP_PAD: (f32, f32) = (8.0, 6.0);
const TIP_OFFSET: f32 = 12.0;
const TIP_RADIUS: f32 = 6.0;
const TIP_KEY: (f32, f32) = (12.0, 2.0);
const TIP_GAP: f32 = 6.0;

/// A chart as a gpui view, plus the interaction state it keeps: pointer,
/// series hidden through the legend, and zoom.
///
/// Hovering a mark lifts it and shows a tooltip; clicking a legend entry
/// hides or shows its series. The palette follows the window's appearance
/// unless [`ChartView::dark`] fixes it.
pub struct ChartView {
    chart: Box<dyn Chart>,
    dark: Option<bool>,
    scene: Option<Rc<Scene>>,
    error: Option<String>,
    size: (f64, f64),
    pointer: Option<(f64, f64)>,
    pressing: bool,
    hidden: Vec<String>,
    gestures: Gestures,
    stale: bool,
    appearance: Option<Subscription>,
}

impl ChartView {
    /// A view of `chart`, laid out when first drawn.
    ///
    /// ```no_run
    /// # fn open(cx: &mut gpui::App) {
    /// use charta::LineChart;
    /// use charta::backend::gpui::ChartView;
    /// use gpui::AppContext;
    ///
    /// let chart = LineChart::new(["Mon", "Tue", "Wed"]).series("Web", [120.0, 132.0, 101.0]);
    /// let view = cx.new(|_| ChartView::new(Box::new(chart)));
    /// # }
    /// ```
    pub fn new(chart: Box<dyn Chart>) -> Self {
        ChartView {
            chart,
            dark: None,
            scene: None,
            error: None,
            size: (0.0, 0.0),
            pointer: None,
            pressing: false,
            hidden: Vec::new(),
            gestures: Gestures::new(),
            stale: true,
            appearance: None,
        }
    }

    /// Draws with the dark (`true`) or light palette whatever the window's
    /// appearance.
    ///
    /// ```no_run
    /// use charta::BarChart;
    /// use charta::backend::gpui::ChartView;
    ///
    /// let view = ChartView::new(Box::new(BarChart::new([("A", 1.0)]))).dark(true);
    /// ```
    pub fn dark(mut self, dark: bool) -> Self {
        self.dark = Some(dark);
        self
    }

    /// Shows `chart` instead, keeping hidden series and the zoom where they
    /// still fit the new data. Call [`Context::notify`] after.
    ///
    /// ```no_run
    /// # fn update(view: &gpui::Entity<charta::backend::gpui::ChartView>, cx: &mut gpui::App) {
    /// use charta::BarChart;
    ///
    /// view.update(cx, |v, cx| {
    ///     v.set_chart(Box::new(BarChart::new([("A", 42.0)])));
    ///     cx.notify();
    /// });
    /// # }
    /// ```
    pub fn set_chart(&mut self, chart: Box<dyn Chart>) {
        self.chart = chart;
        self.stale = true;
    }

    /// Series hidden through the legend.
    pub fn hidden(&self) -> &[String] {
        &self.hidden
    }

    /// The scene on screen, as of the last frame; `None` before the first
    /// one or when the chart failed to lay out.
    pub fn scene(&self) -> Option<&Scene> {
        self.scene.as_deref()
    }

    fn lay_out(&mut self, w: f64, h: f64, measure: &dyn TextMeasure) {
        if !self.stale && self.size == (w, h) {
            return;
        }
        self.stale = false;
        self.size = (w, h);
        match self.gestures.lay_out(self.chart.as_ref(), w, h, measure) {
            Ok(s) => {
                self.scene = Some(Rc::new(s));
                self.error = None;
            }
            Err(e) => {
                self.scene = None;
                self.error = Some(e.to_string());
            }
        }
    }

    fn hovered(&self) -> Option<usize> {
        let (x, y) = self.pointer?;
        self.scene.as_ref()?.hit_test(x, y, &self.hidden)
    }

    fn on_legend(&self) -> Option<usize> {
        self.hovered().filter(|&i| {
            self.scene
                .as_ref()
                .and_then(|s| s.marks[i].hit.as_ref())
                .map(|h| h.kind)
                == Some(HitKind::Legend)
        })
    }

    fn gesture(&mut self, f: impl FnOnce(&mut Gestures, &Scene) -> Change) -> bool {
        let Some(scene) = self.scene.clone() else {
            return false;
        };
        let c = f(&mut self.gestures, &scene);
        self.changed(c)
    }

    fn changed(&mut self, c: Change) -> bool {
        self.stale |= c == Change::Zoom;
        c != Change::None
    }

    fn moved(&mut self, at: (f64, f64), inside: bool) -> bool {
        let before = self.hovered();
        self.pointer = (inside || self.pressing).then_some(at);
        let after = self.hovered();
        let legend = after.is_some() && after == self.on_legend();
        let hover = before != after || (after.is_some() && !legend);
        let drag = self.pressing && self.gesture(|g, s| g.moved(s, at));
        drag || hover
    }

    fn pressed(&mut self, at: (f64, f64), shift: bool, clicks: usize) -> bool {
        self.pointer = Some(at);
        let reset = clicks >= 2 && self.on_legend().is_none() && {
            let c = self.gestures.reset();
            self.changed(c)
        };
        self.gestures.pressed(at, shift);
        self.pressing = true;
        reset
    }

    fn released(&mut self, at: (f64, f64)) -> bool {
        if !std::mem::take(&mut self.pressing) {
            return false;
        }
        self.pointer = Some(at);
        let zoomed = self.gesture(|g, s| g.released(s, at));
        zoomed || (!self.gestures.dragged() && self.toggle())
    }

    fn toggle(&mut self) -> bool {
        let Some(s) = self
            .on_legend()
            .and_then(|i| self.scene.as_ref()?.marks[i].series.clone())
        else {
            return false;
        };
        match self.hidden.iter().position(|h| *h == s) {
            Some(k) => {
                self.hidden.remove(k);
            }
            None => self.hidden.push(s),
        }
        true
    }

    fn scrolled(&mut self, at: (f64, f64), notches: f64) -> bool {
        self.gesture(|g, s| g.wheel(s, at, notches))
    }

    fn frame(&mut self, bounds: Bounds<Pixels>, window: &mut Window) -> Frame {
        let measure = GpuiMeasure(window.text_system().clone());
        self.lay_out(
            f64::from(bounds.size.width),
            f64::from(bounds.size.height),
            &measure,
        );
        let hovered = self.hovered();
        Frame {
            hitbox: window.insert_hitbox(bounds, HitboxBehavior::Normal),
            brush: self.scene.as_ref().and_then(|s| self.gestures.brush(s)),
            scene: self.scene.clone(),
            error: self.error.clone(),
            hovered,
            legend: hovered.is_some() && hovered == self.on_legend(),
            pointer: self.pointer,
            hidden: self.hidden.clone(),
            zooms: self.gestures.zooms(),
            dark: self.dark.unwrap_or(matches!(
                window.appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            )),
        }
    }
}

impl Render for ChartView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.appearance.is_none() {
            self.appearance = Some(cx.observe_window_appearance(window, |_, _, cx| cx.notify()));
        }
        let (layout, paint) = (cx.entity(), cx.entity());
        canvas(
            move |bounds, window, cx| layout.update(cx, |v, _| v.frame(bounds, window)),
            move |bounds, frame, window, cx| frame.paint(&paint, bounds, window, cx),
        )
        .size_full()
    }
}

struct Frame {
    hitbox: Hitbox,
    scene: Option<Rc<Scene>>,
    error: Option<String>,
    hovered: Option<usize>,
    legend: bool,
    pointer: Option<(f64, f64)>,
    hidden: Vec<String>,
    brush: Option<Rect>,
    zooms: bool,
    dark: bool,
}

impl Frame {
    fn paint(
        self,
        view: &::gpui::Entity<ChartView>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let o = bounds.origin;
        let dark = self.dark;
        window.with_content_mask(Some(::gpui::ContentMask { bounds }), |window| {
            window.paint_quad(fill(bounds, color(Color::Surface, dark, Emphasis::Normal)));
            match &self.scene {
                Some(scene) => {
                    for (i, m) in scene.marks.iter().enumerate() {
                        let e = scene.emphasis(i, self.hovered, &self.hidden);
                        if e != Emphasis::Hidden {
                            mark(m, o, dark, e, window, cx);
                        }
                    }
                }
                None => {
                    let msg = self.error.as_deref().unwrap_or_default();
                    let c = color(Color::TextPrimary, dark, Emphasis::Normal);
                    let mid = bounds.center();
                    text(
                        msg,
                        TIP_SIZE,
                        Weight::Regular,
                        Anchor::Middle,
                        Baseline::Middle,
                        mid,
                        c,
                        window,
                        cx,
                    );
                }
            }
            if let Some(r) = self.brush {
                window.paint_quad(fill(
                    rect(r, o),
                    color(Color::Link(0), dark, Emphasis::Normal),
                ));
            }
            if let (Some(scene), Some(i), Some(at)) = (&self.scene, self.hovered, self.pointer)
                && let Some(hit) = &scene.marks[i].hit
                && hit.kind != HitKind::Legend
            {
                tooltip(hit, &self.hidden, at, bounds, dark, window, cx);
            }
        });
        if self.legend {
            window.set_cursor_style(CursorStyle::PointingHand, &self.hitbox);
        }
        self.listen(view, o, window);
    }

    fn listen(self, view: &::gpui::Entity<ChartView>, o: Point<Pixels>, window: &mut Window) {
        let local = move |p: Point<Pixels>| (f64::from(p.x - o.x), f64::from(p.y - o.y));
        let Frame { hitbox, zooms, .. } = self;
        window.on_mouse_event({
            let (view, hitbox) = (view.clone(), hitbox.clone());
            move |e: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble {
                    let inside = hitbox.is_hovered(window);
                    view.update(cx, |v, cx| {
                        if v.moved(local(e.position), inside) {
                            cx.notify();
                        }
                    });
                }
            }
        });
        window.on_mouse_event({
            let (view, hitbox) = (view.clone(), hitbox.clone());
            move |e: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble
                    && e.button == MouseButton::Left
                    && hitbox.is_hovered(window)
                {
                    view.update(cx, |v, cx| {
                        if v.pressed(local(e.position), e.modifiers.shift, e.click_count) {
                            cx.notify();
                        }
                    });
                }
            }
        });
        window.on_mouse_event({
            let view = view.clone();
            move |e: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                    view.update(cx, |v, cx| {
                        if v.released(local(e.position)) {
                            cx.notify();
                        }
                    });
                }
            }
        });
        if zooms {
            let view = view.clone();
            window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble && hitbox.is_hovered(window) {
                    let notches = match e.delta {
                        ScrollDelta::Lines(d) => d.y,
                        ScrollDelta::Pixels(d) => f32::from(d.y) / WHEEL_NOTCH,
                    };
                    view.update(cx, |v, cx| {
                        if v.scrolled(local(e.position), notches as f64) {
                            cx.notify();
                        }
                    });
                    cx.stop_propagation();
                }
            });
        }
    }
}

/// Measures with the fonts [`ChartView`] draws with, through gpui's text
/// system, so labels fit the glyphs on screen.
///
/// ```no_run
/// # fn measure(window: &gpui::Window) {
/// use charta::backend::gpui::GpuiMeasure;
/// use charta::base::text::{TextMeasure, Weight};
///
/// let m = GpuiMeasure(window.text_system().clone());
/// let w = m.width("Revenue", 12.0, Weight::Regular);
/// # }
/// ```
pub struct GpuiMeasure(pub Rc<WindowTextSystem>);

impl TextMeasure for GpuiMeasure {
    fn width(&self, text: &str, size: f64, weight: Weight) -> f64 {
        let run = run(text, weight, transparent_black());
        f64::from(
            self.0
                .layout_line(
                    SharedString::from(text.to_owned()),
                    px(size as f32),
                    &[run],
                    None,
                )
                .width,
        )
    }
}

fn family() -> SharedString {
    static FAMILY: OnceLock<SharedString> = OnceLock::new();
    FAMILY
        .get_or_init(|| {
            let fonts = system();
            fonts
                .primary(Weight::Regular)
                .and_then(|id| fonts.db.face(id))
                .and_then(|f| f.families.first())
                .map(|(name, _)| SharedString::from(name.clone()))
                .unwrap_or_else(|| ".SystemUIFont".into())
        })
        .clone()
}

fn font(weight: Weight) -> Font {
    Font {
        weight: match weight {
            Weight::Regular => FontWeight::NORMAL,
            Weight::Semibold => FontWeight::SEMIBOLD,
        },
        ..::gpui::font(family())
    }
}

fn run(text: &str, weight: Weight, color: Hsla) -> TextRun {
    TextRun {
        len: text.len(),
        font: font(weight),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

fn color(c: Color, dark: bool, e: Emphasis) -> Hsla {
    let v = resolve(c, dark);
    let unit = |x: u8| x as f32 / 255.0;
    let lift = |x: u8| unit(x) + (1.0 - unit(x)) * LIFT;
    let ((r, g, b), mut a) = match e {
        Emphasis::Lift => ((lift(v.0), lift(v.1), lift(v.2)), unit(v.3)),
        _ => ((unit(v.0), unit(v.1), unit(v.2)), unit(v.3)),
    };
    if e == Emphasis::Dim {
        a *= DIM;
    }
    ::gpui::Rgba { r, g, b, a }.into()
}

fn at(o: Point<Pixels>, x: f64, y: f64) -> Point<Pixels> {
    point(o.x + px(x as f32), o.y + px(y as f32))
}

fn rect(r: Rect, o: Point<Pixels>) -> Bounds<Pixels> {
    Bounds::new(at(o, r.x, r.y), size(px(r.w as f32), px(r.h as f32)))
}

fn filled() -> PathBuilder {
    PathBuilder::fill().with_style(PathStyle::Fill(FillOptions {
        fill_rule: FillRule::NonZero,
    }))
}

fn stroked(width: f64, line_cap: LineCap, line_join: LineJoin) -> PathBuilder {
    PathBuilder::fill().with_style(PathStyle::Stroke(StrokeOptions {
        line_width: width as f32,
        line_cap,
        line_join,
        ..StrokeOptions::default()
    }))
}

fn paint_path(b: PathBuilder, c: Hsla, window: &mut Window) {
    if let Ok(path) = b.build() {
        window.paint_path(path, c);
    }
}

fn mark(m: &Mark, o: Point<Pixels>, dark: bool, e: Emphasis, window: &mut Window, cx: &mut App) {
    let fill_c = m.fill.map(|c| color(c, dark, e));
    let stroke = m.stroke.map(|s| (color(s.color, dark, e), s.width));
    let trace = |ops: &mut dyn FnMut(&mut PathBuilder), cap, join, window: &mut Window| {
        if let Some((c, w)) = stroke {
            let mut b = stroked(w, cap, join);
            ops(&mut b);
            paint_path(b, c, window);
        }
    };
    match &m.shape {
        Shape::Rect { rect: r, radius } => {
            let b = rect(*r, o);
            let corners = |grow: f32| {
                let c = |v: f64| {
                    if v > 0.0 {
                        px(v as f32 + grow)
                    } else {
                        px(0.0)
                    }
                };
                Corners {
                    top_left: c(radius.tl),
                    top_right: c(radius.tr),
                    bottom_right: c(radius.br),
                    bottom_left: c(radius.bl),
                }
            };
            if let Some(c) = fill_c {
                let radii = corners(0.0).clamp_radii_for_quad_size(b.size);
                window.paint_quad(quad(
                    b,
                    radii,
                    c,
                    px(0.0),
                    transparent_black(),
                    BorderStyle::Solid,
                ));
            }
            if let Some((c, w)) = stroke {
                let half = w as f32 / 2.0;
                let outer = b.dilate(px(half));
                let radii = corners(half).clamp_radii_for_quad_size(outer.size);
                window.paint_quad(quad(
                    outer,
                    radii,
                    Background::from(transparent_black()),
                    px(w as f32),
                    c,
                    BorderStyle::Solid,
                ));
            }
        }
        Shape::Line { x1, y1, x2, y2 } => trace(
            &mut |b| {
                b.move_to(at(o, *x1, *y1));
                b.line_to(at(o, *x2, *y2));
            },
            LineCap::Butt,
            LineJoin::Miter,
            window,
        ),
        Shape::Polyline { points } => trace(
            &mut |b| {
                for (k, &(x, y)) in points.iter().enumerate() {
                    if k == 0 {
                        b.move_to(at(o, x, y));
                    } else {
                        b.line_to(at(o, x, y));
                    }
                }
            },
            LineCap::Round,
            LineJoin::Round,
            window,
        ),
        Shape::Area { points } => {
            if let (Some(c), Some(&(x0, t0, _))) = (fill_c, points.first()) {
                let mut b = filled();
                b.move_to(at(o, x0, t0));
                for &(x, t, _) in &points[1..] {
                    b.line_to(at(o, x, t));
                }
                for &(x, _, bottom) in points.iter().rev() {
                    b.line_to(at(o, x, bottom));
                }
                b.close();
                paint_path(b, c, window);
            }
        }
        Shape::Path { ops } => {
            let trace_ops = |b: &mut PathBuilder| {
                for op in ops {
                    match *op {
                        PathOp::Move(x, y) => b.move_to(at(o, x, y)),
                        PathOp::Line(x, y) => b.line_to(at(o, x, y)),
                        PathOp::Cubic(x1, y1, x2, y2, x, y) => {
                            b.cubic_bezier_to(at(o, x, y), at(o, x1, y1), at(o, x2, y2))
                        }
                        PathOp::Close => b.close(),
                    }
                }
            };
            if let Some(c) = fill_c {
                let mut b = filled();
                trace_ops(&mut b);
                paint_path(b, c, window);
            }
            trace(
                &mut |b| trace_ops(b),
                LineCap::Round,
                LineJoin::Round,
                window,
            );
        }
        Shape::Circle { cx: x, cy: y, r } => {
            let disc = |r: f32| {
                Bounds::new(
                    at(o, *x, *y) - point(px(r), px(r)),
                    size(px(2.0 * r), px(2.0 * r)),
                )
            };
            let r = *r as f32;
            if let Some(c) = fill_c {
                window.paint_quad(quad(
                    disc(r),
                    px(r),
                    c,
                    px(0.0),
                    transparent_black(),
                    BorderStyle::Solid,
                ));
            }
            if let Some((c, w)) = stroke {
                let outer = r + w as f32 / 2.0;
                window.paint_quad(quad(
                    disc(outer),
                    px(outer),
                    Background::from(transparent_black()),
                    px(w as f32),
                    c,
                    BorderStyle::Solid,
                ));
            }
        }
        Shape::Text {
            x,
            y,
            text: t,
            size,
            weight,
            anchor,
            baseline,
            angle,
        } => {
            let c = color(m.fill.unwrap_or(Color::TextPrimary), dark, e);
            let p = at(o, *x, *y);
            if *angle == 0.0 {
                text(
                    t,
                    *size as f32,
                    *weight,
                    *anchor,
                    *baseline,
                    p,
                    c,
                    window,
                    cx,
                );
            } else {
                rotated(t, *size, *weight, *anchor, *baseline, *angle, p, c, window);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn text(
    t: &str,
    size: f32,
    weight: Weight,
    anchor: Anchor,
    baseline: Baseline,
    p: Point<Pixels>,
    c: Hsla,
    window: &mut Window,
    cx: &mut App,
) -> Pixels {
    let ts = window.text_system().clone();
    let r = run(t, weight, c);
    let cap = ts.cap_height(ts.resolve_font(&r.font), px(size));
    let line = ts.shape_line(SharedString::from(t.to_owned()), px(size), &[r], None);
    let dx = match anchor {
        Anchor::Start => px(0.0),
        Anchor::Middle => -line.width / 2.0,
        Anchor::End => -line.width,
    };
    let dy = match baseline {
        Baseline::Top => cap,
        Baseline::Middle => cap / 2.0,
        Baseline::Bottom => px(0.0),
    };
    let origin = point(p.x + dx, p.y + dy - line.ascent);
    let _ = line.paint(
        origin,
        line.ascent + line.descent,
        TextAlign::Left,
        None,
        window,
        cx,
    );
    line.width
}

#[allow(clippy::too_many_arguments)]
fn rotated(
    t: &str,
    size: f64,
    weight: Weight,
    anchor: Anchor,
    baseline: Baseline,
    angle: f64,
    p: Point<Pixels>,
    c: Hsla,
    window: &mut Window,
) {
    let fonts = system();
    let mut pen = 0.0;
    let mut glyphs = Vec::new();
    for ch in t.chars() {
        match fonts.glyph(ch, weight) {
            Some(g) => {
                glyphs.push((g, pen));
                pen += g.advance * size;
            }
            None => pen += size * 0.6,
        }
    }
    let dx = match anchor {
        Anchor::Start => 0.0,
        Anchor::Middle => -pen / 2.0,
        Anchor::End => -pen,
    };
    let cap = fonts.cap * size;
    let dy = match baseline {
        Baseline::Top => cap,
        Baseline::Middle => cap / 2.0,
        Baseline::Bottom => 0.0,
    };
    let (sin, cos) = angle.to_radians().sin_cos();
    let mut b = filled();
    for (g, pen) in glyphs {
        let place = |(ex, ey): (f32, f32)| {
            let (x, y) = (dx + pen + ex as f64 * size, dy + ey as f64 * size);
            point(
                p.x + px((x * cos - y * sin) as f32),
                p.y + px((x * sin + y * cos) as f32),
            )
        };
        for seg in outline(g).iter() {
            match *seg {
                Seg::Move(a) => b.move_to(place(a)),
                Seg::Line(a) => b.line_to(place(a)),
                Seg::Quad(c1, a) => b.curve_to(place(a), place(c1)),
                Seg::Cubic(c1, c2, a) => b.cubic_bezier_to(place(a), place(c1), place(c2)),
                Seg::Close => b.close(),
            }
        }
    }
    paint_path(b, c, window);
}

#[derive(Clone, Copy)]
enum Seg {
    Move((f32, f32)),
    Line((f32, f32)),
    Quad((f32, f32), (f32, f32)),
    Cubic((f32, f32), (f32, f32), (f32, f32)),
    Close,
}

struct Segs {
    segs: Vec<Seg>,
    em: f32,
}

impl Segs {
    fn pt(&self, x: f32, y: f32) -> (f32, f32) {
        (x / self.em, -y / self.em)
    }
}

impl OutlineBuilder for Segs {
    fn move_to(&mut self, x: f32, y: f32) {
        self.segs.push(Seg::Move(self.pt(x, y)));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.segs.push(Seg::Line(self.pt(x, y)));
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.segs.push(Seg::Quad(self.pt(x1, y1), self.pt(x, y)));
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let s = Seg::Cubic(self.pt(x1, y1), self.pt(x2, y2), self.pt(x, y));
        self.segs.push(s);
    }
    fn close(&mut self) {
        self.segs.push(Seg::Close);
    }
}

type Outlines = HashMap<(ID, u16), Arc<[Seg]>>;

fn outline(g: Glyph) -> Arc<[Seg]> {
    static OUTLINES: Mutex<Option<Outlines>> = Mutex::new(None);
    let key = (g.face, g.id);
    if let Some(s) = OUTLINES.lock().unwrap().get_or_insert_default().get(&key) {
        return s.clone();
    }
    let segs: Arc<[Seg]> = system()
        .db
        .with_face_data(g.face, |data, i| {
            let f = Face::parse(data, i).ok()?;
            let mut b = Segs {
                segs: Vec::new(),
                em: f.units_per_em() as f32,
            };
            f.outline_glyph(GlyphId(g.id), &mut b)?;
            Some(b.segs)
        })
        .flatten()
        .unwrap_or_default()
        .into();
    OUTLINES
        .lock()
        .unwrap()
        .get_or_insert_default()
        .insert(key, segs.clone());
    segs
}

fn tooltip(
    hit: &Hit,
    hidden: &[String],
    at: (f64, f64),
    bounds: Bounds<Pixels>,
    dark: bool,
    window: &mut Window,
    cx: &mut App,
) {
    enum Line {
        Text(String, Weight, Color),
        Row(Option<Color>, String, String),
    }
    let ink = |c: Color| color(c, dark, Emphasis::Normal);
    let mut lines = Vec::new();
    if !hit.value.is_empty() {
        lines.push(Line::Text(
            hit.value.clone(),
            Weight::Semibold,
            Color::TextPrimary,
        ));
    }
    lines.push(Line::Text(
        hit.label.clone(),
        Weight::Regular,
        Color::TextSecondary,
    ));
    lines.extend(
        hit.rows
            .iter()
            .filter(|r| !hidden.contains(&r.name))
            .map(|r| Line::Row(r.color, r.value.clone(), r.name.clone())),
    );
    let ts = window.text_system().clone();
    let width = |t: &str, w: Weight| GpuiMeasure(ts.clone()).width(t, TIP_SIZE as f64, w) as f32;
    let key_w = |c: &Option<Color>| c.map_or(0.0, |_| TIP_KEY.0 + TIP_GAP);
    let w = lines
        .iter()
        .map(|l| match l {
            Line::Text(t, wt, _) => width(t, *wt),
            Line::Row(c, v, n) => {
                key_w(c) + width(v, Weight::Semibold) + TIP_GAP + width(n, Weight::Regular)
            }
        })
        .fold(0.0, f32::max);
    let (bw, bh) = (
        w + 2.0 * TIP_PAD.0,
        lines.len() as f32 * TIP_LINE + 2.0 * TIP_PAD.1,
    );
    let (cw, ch) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let (px_, py_) = (at.0 as f32, at.1 as f32);
    let mut x = px_ + TIP_OFFSET;
    if x + bw > cw {
        x = px_ - TIP_OFFSET - bw;
    }
    let mut y = py_ + TIP_OFFSET;
    if y + bh > ch {
        y = py_ - TIP_OFFSET - bh;
    }
    let o = bounds.origin;
    let corner = point(o.x + px(x.max(0.0)), o.y + px(y.max(0.0)));
    window.paint_quad(quad(
        Bounds::new(corner, size(px(bw), px(bh))),
        px(TIP_RADIUS),
        ink(Color::Surface),
        px(1.0),
        ink(Color::Border),
        BorderStyle::Solid,
    ));
    for (k, line) in lines.iter().enumerate() {
        let mid = corner.y + px(TIP_PAD.1 + (k as f32 + 0.5) * TIP_LINE);
        let left = corner.x + px(TIP_PAD.0);
        match line {
            Line::Text(t, wt, c) => {
                text(
                    t,
                    TIP_SIZE,
                    *wt,
                    Anchor::Start,
                    Baseline::Middle,
                    point(left, mid),
                    ink(*c),
                    window,
                    cx,
                );
            }
            Line::Row(c, value, name) => {
                if let Some(c) = c {
                    let key = Bounds::new(
                        point(left, mid - px(TIP_KEY.1 / 2.0)),
                        size(px(TIP_KEY.0), px(TIP_KEY.1)),
                    );
                    window.paint_quad(quad(
                        key,
                        px(TIP_KEY.1 / 2.0),
                        ink(*c),
                        px(0.0),
                        transparent_black(),
                        BorderStyle::Solid,
                    ));
                }
                let vx = left + px(key_w(c));
                let tp = ink(Color::TextPrimary);
                let vw = text(
                    value,
                    TIP_SIZE,
                    Weight::Semibold,
                    Anchor::Start,
                    Baseline::Middle,
                    point(vx, mid),
                    tp,
                    window,
                    cx,
                );
                let ts_ = ink(Color::TextSecondary);
                text(
                    name,
                    TIP_SIZE,
                    Weight::Regular,
                    Anchor::Start,
                    Baseline::Middle,
                    point(vx + vw + px(TIP_GAP), mid),
                    ts_,
                    window,
                    cx,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::gestures::Zoom;
    use crate::base::text::InterMetrics;
    use crate::zoom::{self, View, Window};
    use crate::{LineChart, Point, ScatterChart};

    const W: f64 = 640.0;
    const H: f64 = 400.0;
    const MID: (f64, f64) = (320.0, 200.0);

    fn months() -> LineChart {
        LineChart::new([
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ])
        .series("Visits", (1..=12).map(|i| i as f64 * 10.0))
        .series("Signups", (1..=12).map(|i| i as f64 * 4.0))
    }

    fn open(chart: impl Chart + 'static) -> ChartView {
        let mut v = ChartView::new(Box::new(chart));
        v.lay_out(W, H, &InterMetrics);
        v
    }

    fn frame(v: &mut ChartView) {
        v.lay_out(W, H, &InterMetrics);
    }

    fn window(v: &ChartView) -> Window {
        match v.gestures.zoom {
            Zoom::Categories(w) => w,
            z => panic!("{z:?}"),
        }
    }

    fn legend(v: &ChartView) -> (f64, f64) {
        let a = v
            .scene()
            .unwrap()
            .marks
            .iter()
            .find_map(|m| m.hit.as_ref().filter(|h| h.kind == HitKind::Legend)?.area)
            .unwrap();
        (a.x + a.w / 2.0, a.y + a.h / 2.0)
    }

    fn drag(v: &mut ChartView, from: (f64, f64), to: (f64, f64), shift: bool) {
        v.moved(from, true);
        v.pressed(from, shift, 1);
        for k in 1..=10 {
            let t = k as f64 / 10.0;
            v.moved(
                (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t),
                true,
            );
            frame(v);
        }
        v.released(to);
        frame(v);
    }

    fn double_click(v: &mut ChartView, at: (f64, f64)) -> bool {
        let mut changed = false;
        for clicks in [1, 2] {
            changed |= v.pressed(at, false, clicks);
            changed |= v.released(at);
        }
        frame(v);
        changed
    }

    #[test]
    fn a_category_axis_zooms_pans_brushes_and_resets() {
        let mut v = open(months());
        let col = zoom::column_at(v.scene().unwrap(), MID.0).unwrap();

        // Half a notch is not a step yet; the second half is.
        assert!(!v.scrolled(MID, 0.5));
        assert!(v.scrolled(MID, 0.5));
        assert_eq!(window(&v), Window::full(12).wheel(col, 1.0));
        frame(&mut v);
        let zoomed = window(&v);

        let cw = zoom::column_width(v.scene().unwrap()).unwrap();
        drag(&mut v, MID, (MID.0 - cw - 4.0, MID.1), false);
        assert_eq!(window(&v), zoomed.pan(1));

        assert!(double_click(&mut v, MID));
        assert!(window(&v).is_full());

        let scene = v.scene().unwrap().clone();
        let x = |col: f64| zoom::column_x(&scene, col).unwrap();
        drag(&mut v, (x(2.9), MID.1), (x(6.5), MID.1), true);
        assert_eq!(window(&v), Window::full(12).brush(2, 6));
        assert!(v.gestures.brush(v.scene().unwrap()).is_none());
    }

    #[test]
    fn a_legend_click_toggles_and_a_drag_onto_it_does_not() {
        let mut v = open(months());
        v.scrolled(MID, 3.0);
        frame(&mut v);
        let kept = window(&v);
        let at = legend(&v);

        drag(&mut v, (at.0, at.1 + 40.0), at, false);
        assert!(
            v.hidden().is_empty(),
            "a drag ending on the legend toggled it"
        );

        // A double click there toggles twice and leaves the zoom.
        assert!(double_click(&mut v, at));
        assert!(v.hidden().is_empty());
        assert_eq!(window(&v), kept);

        v.pressed(at, false, 1);
        v.moved((at.0 + 3.0, at.1), true);
        assert!(v.released((at.0 + 3.0, at.1)));
        assert_eq!(
            v.hidden().len(),
            1,
            "a click that jitters a little is a click"
        );
    }

    #[test]
    fn hover_asks_for_a_frame_only_when_it_changes_what_is_drawn() {
        let mut v = open(months());
        let at = legend(&v);
        assert!(v.moved(at, true), "entering the legend entry");
        assert!(!v.moved((at.0 + 1.0, at.1), true), "moving within it");
        // A tooltip follows the pointer, so every move over a mark redraws.
        assert!(v.moved(MID, true));
        assert!(v.moved((MID.0 + 1.0, MID.1), true));
        assert!(v.moved(MID, false), "leaving the chart clears the hover");
        assert!(v.pointer.is_none());
        assert!(!v.moved(MID, false));
    }

    #[test]
    fn a_scatterplot_zooms_both_axes_and_new_data_starts_over() {
        let points = |n: i32| (0..n).map(|i| Point::new(i as f64, ((i * 37) % 100) as f64));
        let mut v = open(ScatterChart::new().series("Trials", points(60).collect()));
        let Zoom::Range { full, .. } = v.gestures.zoom else {
            panic!("{:?}", v.gestures.zoom)
        };
        let p = (
            full.rect.x + full.rect.w / 3.0,
            full.rect.y + full.rect.h / 3.0,
        );
        assert!(v.scrolled(p, 1.0));
        frame(&mut v);
        let Zoom::Range { view, .. } = v.gestures.zoom else {
            panic!()
        };
        assert_eq!(view, View::full(&full).wheel(&full, p, 1.0));

        // A point far outside the old view: shown only if the view starts
        // over.
        let mut more: Vec<Point> = points(60).collect();
        more.push(Point::new(500.0, 500.0));
        v.set_chart(Box::new(ScatterChart::new().series("Trials", more)));
        frame(&mut v);
        let shown = v
            .scene()
            .unwrap()
            .marks
            .iter()
            .any(|m| m.hit.as_ref().is_some_and(|h| h.value == "500, 500"));
        assert!(shown, "the new point is not shown");
    }

    #[test]
    fn a_chart_that_fails_to_lay_out_reports_why() {
        let mut v = open(LineChart::new(["a"]).series("s", [1.0, 2.0]));
        assert!(v.scene().is_none());
        assert!(v.error.as_deref().is_some_and(|e| !e.is_empty()));
        v.set_chart(Box::new(months()));
        frame(&mut v);
        assert!(v.scene().is_some() && v.error.is_none());
    }
}
