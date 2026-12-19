//! Headless checks of the gpui backend through real input events and a real
//! renderer (Metal on macOS, wgpu on Linux and Windows), in both palettes: hovering a
//! bar lifts it and draws its tooltip, clicking a legend entry hides that
//! series, the wheel zooms a chart with an axis, rotated labels are drawn,
//! every gallery demo paints, and the gallery window takes its palette.
//! Writes `build/snapshots/gpui-*.png`.
//!
//! Run with `cargo test -p charta-gpui-gallery`.

use std::path::PathBuf;
use std::sync::Arc;

use charta::backend::gpui::ChartView;
use charta::base::theme::{Color, resolve};
use charta::scene::{HitKind, Scene, Shape};
use charta::{BarChart, Chart, LineChart};
use charta_demos::{demos, line};
use charta_gpui_gallery::Gallery;
use gpui::{
    AppContext, Entity, HeadlessAppContext, KeyDownEvent, Keystroke, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, Point, ScrollDelta, ScrollEvent,
    ScrollSource, TouchPhase, WindowHandle, point, px, size,
};
use image::RgbaImage;

const SIZE: (f32, f32) = (720.0, 440.0);

struct Harness {
    cx: HeadlessAppContext,
    window: WindowHandle<ChartView>,
    view: Entity<ChartView>,
}

fn text_system() -> Arc<dyn gpui::PlatformTextSystem> {
    #[cfg(target_os = "macos")]
    return Arc::new(gpui_platform_apple::AppleTextSystem::new());
    #[cfg(target_os = "linux")]
    return Arc::new(gpui_renderer_wgpu::CosmicTextSystem::new("DejaVu Sans"));
    #[cfg(target_os = "windows")]
    return Arc::new(gpui_renderer_wgpu::CosmicTextSystem::new("Segoe UI"));
}

fn renderer() -> anyhow::Result<Option<Box<dyn gpui::PlatformHeadlessRenderer>>> {
    #[cfg(target_os = "macos")]
    return Ok(Some(Box::new(
        gpui_platform_macos::metal_renderer::MetalHeadlessRenderer::new()?,
    )));
    #[cfg(target_os = "linux")]
    return Ok(Some(Box::new(
        gpui_renderer_wgpu::WgpuHeadlessRenderer::new()?,
    )));
    #[cfg(target_os = "windows")]
    return Ok(Some(Box::new(d3d11::Headless::new()?)));
}

#[cfg(target_os = "windows")]
mod d3d11 {
    use std::sync::Arc;

    use gpui::{
        DevicePixels, PlatformAtlas, PlatformHeadlessRenderer, Scene, Size,
        WindowBackgroundAppearance,
    };
    use gpui_renderer_d3d11::{D3D11Renderer, D3D11Session, FontRenderingParams};
    use image::RgbaImage;
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WINDOW_EX_STYLE, WS_POPUP};
    use windows::core::w;

    pub struct Headless(D3D11Renderer);

    impl Headless {
        pub fn new() -> anyhow::Result<Self> {
            let window = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    w!("charta"),
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    None,
                    None,
                    None,
                    None,
                )?
            };
            let fonts = FontRenderingParams {
                gamma_ratios: gpui::get_gamma_correction_ratios(1.8),
                grayscale_enhanced_contrast: 1.0,
                subpixel_enhanced_contrast: 0.5,
                is_bgr: false,
            };
            Ok(Headless(
                D3D11Session::new(true)?.create_renderer(window, fonts)?,
            ))
        }
    }

    impl PlatformHeadlessRenderer for Headless {
        fn render_scene_to_image(
            &mut self,
            scene: &Scene,
            size: Size<DevicePixels>,
        ) -> anyhow::Result<RgbaImage> {
            self.0.resize(size);
            self.0
                .render_to_image(scene, WindowBackgroundAppearance::Opaque)
        }

        fn render_scene(&mut self, scene: &Scene, size: Size<DevicePixels>) -> anyhow::Result<()> {
            self.render_scene_to_image(scene, size).map(|_| ())
        }

        fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
            self.0.sprite_atlas()
        }
    }
}

impl Harness {
    fn open(chart: Box<dyn Chart>, dark: bool) -> Self {
        let mut cx = HeadlessAppContext::with_platform(text_system(), Arc::new(()), renderer);
        let window = cx
            .open_window(size(px(SIZE.0), px(SIZE.1)), |_, cx| {
                cx.new(|_| ChartView::new(chart).dark(dark))
            })
            .unwrap();
        let view = cx
            .read_window(&window, |view, _| view)
            .expect("the window's view");
        let mut h = Harness { cx, window, view };
        h.draw();
        h
    }

    fn draw(&mut self) {
        self.cx.run_until_parked();
        self.cx
            .update_window(self.window.into(), |_, window, cx| {
                window.draw(cx).clear(cx)
            })
            .unwrap();
    }

    fn input(&mut self, event: PlatformInput) {
        self.cx
            .update_window(self.window.into(), |_, window, cx| {
                window.dispatch_event(event, cx);
            })
            .unwrap();
        self.draw();
    }

    fn hover(&mut self, at: (f64, f64)) {
        self.input(PlatformInput::MouseMove(MouseMoveEvent {
            position: pos(at),
            pressed_button: None,
            modifiers: Modifiers::default(),
        }));
    }

    fn button(&mut self, at: (f64, f64), down: bool, clicks: usize, shift: bool) {
        let modifiers = Modifiers {
            shift,
            ..Modifiers::default()
        };
        self.input(if down {
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: pos(at),
                modifiers,
                click_count: clicks,
                first_mouse: false,
            })
        } else {
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: pos(at),
                modifiers,
                click_count: clicks,
            })
        });
    }

    fn click(&mut self, at: (f64, f64)) {
        self.hover(at);
        self.button(at, true, 1, false);
        self.button(at, false, 1, false);
    }

    fn wheel(&mut self, at: (f64, f64), lines: f32) {
        self.hover(at);
        self.input(PlatformInput::Scroll(ScrollEvent {
            position: pos(at),
            delta: ScrollDelta::Lines(point(0.0, lines)),
            modifiers: Modifiers::default(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::default(),
        }));
    }

    fn scene(&self) -> Scene {
        self.cx
            .read_entity(&self.view, |v, _| v.scene().cloned())
            .expect("a laid-out scene")
    }

    fn hidden(&self) -> Vec<String> {
        self.cx.read_entity(&self.view, |v, _| v.hidden().to_vec())
    }

    fn image(&mut self) -> RgbaImage {
        self.cx.capture_screenshot(self.window.into()).unwrap()
    }
}

fn pos((x, y): (f64, f64)) -> Point<gpui::Pixels> {
    point(px(x as f32), px(y as f32))
}

fn snapshot(img: &RgbaImage, name: &str) {
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../build/snapshots");
    std::fs::create_dir_all(&out).unwrap();
    img.save(out.join(format!("gpui-{name}.png"))).unwrap();
}

fn mode(dark: bool) -> &'static str {
    if dark { "dark" } else { "light" }
}

/// The image's pixel at logical (x, y); the screenshot is at the window's
/// scale factor.
fn at(img: &RgbaImage, scale: f64, x: f64, y: f64) -> [u8; 3] {
    let p = img.get_pixel((x * scale) as u32, (y * scale) as u32);
    [p[0], p[1], p[2]]
}

fn scale(img: &RgbaImage) -> f64 {
    img.width() as f64 / SIZE.0 as f64
}

fn rgb(c: Color, dark: bool) -> [u8; 3] {
    let v = resolve(c, dark);
    [v.0, v.1, v.2]
}

fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(&x, y)| x.abs_diff(y) <= 3)
}

/// The center of the hit area of the first mark `pick` accepts.
fn aim(scene: &Scene, pick: impl Fn(&charta::scene::Mark) -> bool) -> (f64, f64) {
    let a = scene
        .marks
        .iter()
        .find(|m| pick(m))
        .and_then(|m| m.hit.as_ref()?.area)
        .expect("mark with a hit area");
    (a.x + a.w / 2.0, a.y + a.h / 2.0)
}

fn hover_lifts_the_bar_and_draws_its_tooltip(dark: bool) {
    let mut h = Harness::open(
        Box::new(BarChart::new([("Apples", 42.0), ("Pears", 18.0)]).title("Fruit")),
        dark,
    );
    let scene = h.scene();
    let bar = scene
        .marks
        .iter()
        .find_map(|m| match (&m.shape, &m.hit) {
            (Shape::Rect { rect, .. }, Some(hit)) if hit.label == "Pears" => Some(*rect),
            _ => None,
        })
        .unwrap();
    let idle = h.image();
    let s = scale(&idle);
    let (bx, by) = (bar.x + bar.w / 2.0, bar.y + bar.h - 3.0);
    assert!(
        near(at(&idle, s, bx, by), rgb(Color::Series(0), dark)),
        "the bar is not painted in its series color ({})",
        mode(dark)
    );

    let pointer = (bx, bar.y + 4.0);
    h.hover(pointer);
    let hovered = h.image();
    assert!(
        !near(at(&hovered, s, bx, by), rgb(Color::Series(0), dark)),
        "the hovered bar is not lifted ({})",
        mode(dark)
    );
    let (tx, ty) = (pointer.0 + 12.0, pointer.1 + 12.0);
    let changed = (0..60)
        .flat_map(|dx| (0..40).map(move |dy| (tx + dx as f64, ty + dy as f64)))
        .filter(|&(x, y)| at(&idle, s, x, y) != at(&hovered, s, x, y))
        .count();
    assert!(
        changed > 50,
        "no tooltip drawn ({changed} pixels changed, {})",
        mode(dark)
    );
    snapshot(&hovered, &format!("bar-hover-{}", mode(dark)));
}

#[test]
fn hover_lifts_the_bar_and_draws_its_tooltip_light() {
    hover_lifts_the_bar_and_draws_its_tooltip(false);
}

#[test]
fn hover_lifts_the_bar_and_draws_its_tooltip_dark() {
    hover_lifts_the_bar_and_draws_its_tooltip(true);
}

fn legend_click_hides_the_series(dark: bool) {
    let mut h = Harness::open(Box::new(line()), dark);
    let scene = h.scene();
    let legend = |name: &str| {
        aim(&scene, |m| {
            m.series.as_deref() == Some(name)
                && m.hit.as_ref().is_some_and(|h| h.kind == HitKind::Legend)
        })
    };
    let ios_line = scene
        .marks
        .iter()
        .find_map(|m| match &m.shape {
            Shape::Polyline { points } if m.series.as_deref() == Some("iOS") => {
                let (a, b) = (points[0], points[1]);
                Some(((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0))
            }
            _ => None,
        })
        .unwrap();
    let before = h.image();
    let s = scale(&before);
    assert!(!near(
        at(&before, s, ios_line.0, ios_line.1),
        rgb(Color::Surface, dark)
    ));

    h.click(legend("iOS"));
    assert_eq!(h.hidden(), ["iOS"], "{}", mode(dark));
    h.hover((2.0, 2.0));
    let after = h.image();
    let px = at(&after, s, ios_line.0, ios_line.1);
    assert!(
        near(px, rgb(Color::Surface, dark)),
        "hidden line still painted: {px:?} ({})",
        mode(dark)
    );
    snapshot(&after, &format!("line-hidden-{}", mode(dark)));

    h.click(legend("iOS"));
    assert!(h.hidden().is_empty());
}

#[test]
fn legend_click_hides_the_series_light() {
    legend_click_hides_the_series(false);
}

#[test]
fn legend_click_hides_the_series_dark() {
    legend_click_hides_the_series(true);
}

#[test]
fn the_wheel_zooms_a_category_axis_and_a_double_click_resets_it() {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let chart = LineChart::new(MONTHS)
        .series("Visits", (1..=12).map(|i| i as f64 * 10.0))
        .series("Signups", (1..=12).map(|i| i as f64 * 4.0));
    let mut h = Harness::open(Box::new(chart), false);
    let columns = |h: &Harness| {
        h.scene()
            .marks
            .iter()
            .filter(|m| m.hit.as_ref().is_some_and(|h| h.kind == HitKind::Crosshair))
            .count()
    };
    assert_eq!(columns(&h), 12);
    let mid = (SIZE.0 as f64 / 2.0, SIZE.1 as f64 / 2.0);
    h.wheel(mid, 2.0);
    let zoomed = columns(&h);
    assert!(zoomed < 12, "{zoomed} columns after two notches in");

    // Dragging pans: the months shown change, their count does not.
    let first = |h: &Harness| {
        h.scene()
            .marks
            .iter()
            .find_map(|m| m.hit.as_ref().filter(|h| h.kind == HitKind::Crosshair))
            .map(|hit| hit.label.clone())
            .unwrap()
    };
    let before = first(&h);
    h.hover(mid);
    h.button(mid, true, 1, false);
    for k in 1..=10 {
        h.input(PlatformInput::MouseMove(MouseMoveEvent {
            position: pos((mid.0 - 20.0 * k as f64, mid.1)),
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        }));
    }
    h.button((mid.0 - 200.0, mid.1), false, 1, false);
    assert_ne!(first(&h), before, "the drag did not pan");
    assert_eq!(columns(&h), zoomed);
    snapshot(&h.image(), "zoomed");

    h.hover(mid);
    for clicks in [1, 2] {
        h.button(mid, true, clicks, false);
        h.button(mid, false, clicks, false);
    }
    assert_eq!(columns(&h), 12, "a double click did not reset the zoom");
}

#[test]
fn rotated_labels_are_drawn() {
    // Crowded category labels are set at -45°: filled from glyph outlines,
    // not shaped, so check they leave ink below-left of their end.
    let data: Vec<(String, f64)> = (0..30)
        .map(|i| (format!("Category {i}"), i as f64))
        .collect();
    let mut h = Harness::open(Box::new(BarChart::new(data)), false);
    let scene = h.scene();
    let (x, y) = scene
        .marks
        .iter()
        .find_map(|m| match &m.shape {
            Shape::Text { x, y, angle, .. } if *angle != 0.0 => Some((*x, *y)),
            _ => None,
        })
        .expect("a rotated label");
    let img = h.image();
    snapshot(&img, "rotated");
    let s = scale(&img);
    let surface = rgb(Color::Surface, false);
    let ink = (-30..=0)
        .flat_map(|dx| (0..=30).map(move |dy| (x + dx as f64, y + dy as f64)))
        .filter(|&(px, py)| px >= 0.0 && py < SIZE.1 as f64)
        .filter(|&(px, py)| !near(at(&img, s, px, py), surface))
        .count();
    assert!(
        ink > 10,
        "no ink below-left of the rotated label at ({x}, {y})"
    );
}

fn every_demo_renders(dark: bool) {
    for (name, chart) in demos() {
        let mut h = Harness::open(chart, dark);
        let img = h.image();
        let s = scale(&img);
        let surface = rgb(Color::Surface, dark);
        let painted = (0..SIZE.0 as u32)
            .step_by(4)
            .flat_map(|x| (0..SIZE.1 as u32).step_by(4).map(move |y| (x, y)))
            .filter(|&(x, y)| !near(at(&img, s, x as f64, y as f64), surface))
            .count();
        assert!(
            painted > 100,
            "{name} painted almost nothing ({})",
            mode(dark)
        );
        let slug = name.to_lowercase().replace(' ', "-");
        snapshot(&img, &format!("gallery-{slug}-{}", mode(dark)));
    }
}

#[test]
fn every_demo_renders_light() {
    every_demo_renders(false);
}

#[test]
fn every_demo_renders_dark() {
    every_demo_renders(true);
}

const WINDOW: (f32, f32) = (980.0, 600.0);

fn gallery(dark: Option<bool>) -> (HeadlessAppContext, WindowHandle<Gallery>) {
    let mut cx = HeadlessAppContext::with_platform(text_system(), Arc::new(()), renderer);
    let window = cx
        .open_window(size(px(WINDOW.0), px(WINDOW.1)), |window, cx| {
            charta_gpui_gallery::open(window, cx, dark)
        })
        .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))
        .unwrap();
    (cx, window)
}

fn the_gallery_is_drawn_in_its_palette(dark: bool) {
    let (mut cx, window) = gallery(Some(dark));
    let img = cx.capture_screenshot(window.into()).unwrap();
    snapshot(&img, &format!("window-{}", mode(dark)));
    let s = img.width() as f64 / WINDOW.0 as f64;
    let surface = rgb(Color::Surface, dark);
    let on_surface = |c: Color| {
        let v = resolve(c, dark);
        let a = v.3 as f64 / 255.0;
        let mix = |f: u8, b: u8| (f as f64 * a + b as f64 * (1.0 - a)).round() as u8;
        [
            mix(v.0, surface[0]),
            mix(v.1, surface[1]),
            mix(v.2, surface[2]),
        ]
    };
    let pill = on_surface(Color::Wash(0));
    let expect = |what: &str, (x, y): (f64, f64), want: [u8; 3]| {
        let got = at(&img, s, x, y);
        assert!(
            near(got, want),
            "{what} at ({x}, {y}) is {got:?}, not {want:?} ({})",
            mode(dark)
        );
    };
    expect("the sidebar", (2.0, 300.0), surface);
    expect("the picked row", (200.0, 18.0), pill);
    expect("the divider", (207.5, 300.0), on_surface(Color::Border));
    expect("the chart pane", (WINDOW.0 as f64 - 3.0, 300.0), surface);
    expect("the chart", (230.0, 20.0), surface);
    let ink = (12..120)
        .flat_map(|x| (8..28).map(move |y| (x as f64, y as f64)))
        .filter(|&(x, y)| !near(at(&img, s, x, y), pill))
        .count();
    assert!(
        ink > 20,
        "the picked row's name is not drawn ({})",
        mode(dark)
    );
}

#[test]
fn the_gallery_is_drawn_in_its_palette_light() {
    the_gallery_is_drawn_in_its_palette(false);
}

#[test]
fn the_gallery_is_drawn_in_its_palette_dark() {
    the_gallery_is_drawn_in_its_palette(true);
}

#[test]
fn the_gallery_picks_charts_by_arrow_key_and_click() {
    let (mut cx, window) = gallery(None);
    let draw = |cx: &mut HeadlessAppContext| {
        cx.run_until_parked();
        cx.update_window(window.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
    };
    let input = |cx: &mut HeadlessAppContext, e: PlatformInput| {
        cx.update_window(window.into(), |_, w, cx| {
            w.dispatch_event(e, cx);
        })
        .unwrap();
        draw(cx);
    };
    let gallery = cx.read_window(&window, |g, _| g).unwrap();
    let picked = |cx: &HeadlessAppContext| cx.read_entity(&gallery, |g, _| g.picked());
    assert_eq!(picked(&cx), 0);

    let key = |k| {
        PlatformInput::KeyDown(KeyDownEvent {
            keystroke: Keystroke::parse(k).unwrap(),
            is_held: false,
            prefer_character_input: false,
        })
    };
    input(&mut cx, key("down"));
    input(&mut cx, key("down"));
    assert_eq!(picked(&cx), 2, "the down arrow did not pick the next chart");
    input(&mut cx, key("up"));
    assert_eq!(picked(&cx), 1);

    // The fourth row, 28 px each below a 4 px inset.
    let row = (40.0, 4.0 + 3.5 * 28.0);
    for (down, e) in [
        (
            true,
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: pos(row),
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }),
        ),
        (
            false,
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: pos(row),
                modifiers: Modifiers::default(),
                click_count: 1,
            }),
        ),
    ] {
        if down {
            input(
                &mut cx,
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: pos(row),
                    pressed_button: None,
                    modifiers: Modifiers::default(),
                }),
            );
        }
        input(&mut cx, e);
    }
    assert_eq!(picked(&cx), 3, "clicking the fourth row did not pick it");
    let shown = cx
        .read_entity(&gallery, |g, _| g.shown())
        .expect("the picked chart's view");
    let name = demos()[3].0;
    let title_drawn = cx.read_entity(&shown, |v, _| v.scene().is_some());
    assert!(title_drawn, "{name} was not laid out");
    snapshot(&cx.capture_screenshot(window.into()).unwrap(), "window");
}
