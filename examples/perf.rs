//! Times every step from a chart's JSON to its outputs, for one large spec;
//! the same steps and output lines as the Go command internal/cmd/perf.
//!
//! Usage: cargo run --release --example perf --features serde,geo-world,png -- <spec.json>

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use charta::backend::{html, raster};
use charta::base::text::InterMetrics;
use charta::scene::{Emphasis, HitKind, Scene, Shape};
use charta::zoom::{View, Window};
use charta::{Chart, ChartSpec, Format, Options};

struct Counting;
static BYTES: AtomicU64 = AtomicU64::new(0);
static COUNT: AtomicU64 = AtomicU64::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        BYTES.fetch_add(l.size() as u64, Relaxed);
        COUNT.fetch_add(1, Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, size: usize) -> *mut u8 {
        BYTES.fetch_add(size as u64, Relaxed);
        COUNT.fetch_add(1, Relaxed);
        unsafe { System.realloc(p, l, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

type Outcome<T> = Result<(usize, T), String>;

/// Runs `f` until 300 ms or 5 runs have passed and reports the median, and the
/// first run, which found no cache filled.
fn step<T>(spec: &str, name: &str, mut f: impl FnMut() -> Outcome<T>) -> Option<T> {
    let (bytes, count, start) = (BYTES.load(Relaxed), COUNT.load(Relaxed), Instant::now());
    let mut took = Vec::new();
    let mut last = None;
    while took.is_empty() || took.len() < 5 && start.elapsed().as_millis() < 300 {
        let t = Instant::now();
        let out = f();
        took.push(t.elapsed().as_secs_f64() * 1000.0);
        match out {
            Ok(v) => last = Some(v),
            Err(e) => {
                println!(r#"{{"lang":"rust","spec":"{spec}","step":"{name}","error":{e:?}}}"#);
                return None;
            }
        }
    }
    let runs = took.len() as u64;
    let mb = (BYTES.load(Relaxed) - bytes) as f64 / runs as f64 / 1e6;
    let allocs = (COUNT.load(Relaxed) - count) / runs;
    let first = took[0];
    took.sort_by(f64::total_cmp);
    let (size, value) = last?;
    println!(
        r#"{{"lang":"rust","spec":"{spec}","step":"{name}","ms":{:.2},"first":{first:.2},"alloc_mb":{mb:.2},"allocs":{allocs},"size":{size}}}"#,
        took[took.len() / 2],
    );
    Some(value)
}

/// What a native backend does for one repaint with the pointer at (x, y),
/// apart from drawing.
fn frame(s: &Scene, x: f64, y: f64) -> usize {
    let hovered = s.hit_test(x, y, &[]);
    (0..s.marks.len())
        .filter(|&i| s.emphasis(i, hovered, &[]) == Emphasis::Dim)
        .count()
}

fn main() {
    let path = std::env::args().nth(1).expect("usage: perf <spec.json>");
    let spec = std::path::Path::new(&path).file_stem().unwrap();
    let spec = spec.to_str().unwrap();
    let text = std::fs::read_to_string(&path).expect("read the spec");
    let v: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    let (w, h) = (v["width"].as_f64().unwrap(), v["height"].as_f64().unwrap());
    let chart = v["chart"].to_string();
    drop((v, text));

    let decode = || match serde_json::from_str::<ChartSpec>(&chart) {
        Ok(c) => Ok((chart.len(), c)),
        Err(e) => Err(e.to_string()),
    };
    let Some(c) = step(spec, "decode", decode) else {
        return;
    };
    let lay_out = || match c.scene(w, h, &InterMetrics) {
        Ok(s) => Ok((s.marks.len(), s)),
        Err(e) => Err(e.to_string()),
    };
    let Some(s) = step(spec, "scene", lay_out) else {
        return;
    };
    step(spec, "hover", || {
        let at = |i: usize| (i as f64 + 0.5) / 20.0;
        let y = |i: usize| h * (0.3 + 0.4 * (i % 7) as f64 / 7.0);
        Ok(((0..20).map(|i| frame(&s, w * at(i), y(i))).sum(), ()))
    });
    step(spec, "legend", || {
        let entry = s.marks.iter().find_map(|m| {
            let hit = m.hit.as_ref().filter(|hit| hit.kind == HitKind::Legend)?;
            match m.shape {
                Shape::Rect { rect, .. } => Some(rect),
                _ => hit.area,
            }
        });
        Ok((
            entry.map_or(usize::MAX, |r| frame(&s, r.x + 1.0, r.y + 1.0)),
            (),
        ))
    });
    if let Some(n) = c.category_count() {
        step(spec, "zoom", || {
            let (mut win, mut marks) = (Window::full(n), 0);
            for _ in 0..10 {
                win = win.wheel((win.end - win.start) as f64 / 2.0, 1.0);
                let c = c.window(win.start..win.end).ok_or("no window")?;
                let s = c.scene(w, h, &InterMetrics).map_err(|e| e.to_string())?;
                marks = s.marks.len();
            }
            Ok((marks, ()))
        });
    } else if let Ok((_, Some(full))) = c.plot_scene(w, h, &InterMetrics) {
        step(spec, "zoom", || {
            let (mut view, mut plot, mut marks) = (View::full(&full), full, 0);
            for _ in 0..10 {
                view = view.wheel(&plot, (w / 2.0, h / 2.0), 1.0);
                let (x, y) = view.ranges();
                let c = c.view(x, y).ok_or("no view")?;
                let (s, p) = c
                    .plot_scene(w, h, &InterMetrics)
                    .map_err(|e| e.to_string())?;
                (plot, marks) = (p.ok_or("no plot")?, s.marks.len());
            }
            Ok((marks, ()))
        });
    }
    for (name, format) in [("html", Format::Html), ("svg", Format::Svg)] {
        step(spec, name, || {
            let opts = Options {
                format,
                ..Options::default()
            };
            Ok((html::render(&s, &opts).len(), ()))
        });
    }
    step(spec, "png", || {
        let png = raster::render_png(&c, w, h, 2.0, false).map_err(|e| e.to_string())?;
        Ok((png.len(), ()))
    });
    step(spec, "dump", || Ok((s.dump().len(), ())));
    if let Ok(status) = std::fs::read_to_string("/proc/self/status")
        && let Some(line) = status.lines().find(|l| l.starts_with("VmHWM:"))
    {
        let kb: u64 = line.split_whitespace().nth(1).unwrap().parse().unwrap();
        println!(
            r#"{{"lang":"rust","spec":"{spec}","step":"peak","mb":{}}}"#,
            kb / 1024
        );
    }
}
