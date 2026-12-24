// Command perf times every step from a chart's JSON to its outputs, for one
// large spec: decode, layout, hit testing and emphasis while the pointer
// moves, zoom steps, HTML, SVG and PNG. It prints one JSON object per step as
// it goes, so a step that hangs is the one missing. The Rust example perf
// prints the same steps.
//
// Usage: perf <spec.json> (a conformance fixture: {"width", "height", "chart"})
package main

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"runtime"
	"slices"
	"strings"
	"time"

	"github.com/linzeyan/charta"
	"github.com/linzeyan/charta/base"
	_ "github.com/linzeyan/charta/geo/world"
	"github.com/linzeyan/charta/html"
	"github.com/linzeyan/charta/png"
	"github.com/linzeyan/charta/scene"
	"github.com/linzeyan/charta/zoom"
)

var spec string

// step runs f until 300 ms or 5 runs have passed and reports the median, and
// the first run, which found no cache filled.
func step(name string, f func() (int, error)) bool {
	var took []float64
	var before, after runtime.MemStats
	size := 0
	runtime.ReadMemStats(&before)
	start := time.Now()
	for len(took) == 0 || len(took) < 5 && time.Since(start) < 300*time.Millisecond {
		t := time.Now()
		n, err := f()
		if err != nil {
			fmt.Printf("{\"lang\":\"go\",\"spec\":%q,\"step\":%q,\"error\":%q}\n", spec, name, err)
			return false
		}
		took, size = append(took, float64(time.Since(t).Microseconds())/1000), n
	}
	runtime.ReadMemStats(&after)
	first := took[0]
	slices.Sort(took)
	runs := uint64(len(took))
	fmt.Printf("{\"lang\":\"go\",\"spec\":%q,\"step\":%q,\"ms\":%.2f,\"first\":%.2f,\"alloc_mb\":%.2f,\"allocs\":%d,\"size\":%d}\n",
		spec, name, took[len(took)/2], first, float64(after.TotalAlloc-before.TotalAlloc)/float64(runs)/1e6, (after.Mallocs-before.Mallocs)/runs, size)
	return true
}

// frame is what a native backend does for one repaint with the pointer at
// (x, y), apart from drawing.
func frame(s *scene.Scene, x, y float64) int {
	hovered, ok := s.HitTest(x, y, nil)
	if !ok {
		hovered = -1
	}
	dim := 0
	for i := range s.Marks {
		if s.Emphasis(i, hovered, nil) == scene.Dim {
			dim++
		}
	}
	return dim
}

func main() {
	if len(os.Args) != 2 {
		fmt.Fprintln(os.Stderr, "usage: perf <spec.json>")
		os.Exit(2)
	}
	spec = strings.TrimSuffix(filepath.Base(os.Args[1]), ".json")
	data, err := os.ReadFile(os.Args[1])
	if err != nil {
		panic(err)
	}
	var fx struct {
		Width, Height float64
		Chart         json.RawMessage
	}
	if err := json.Unmarshal(data, &fx); err != nil {
		panic(err)
	}
	var c charta.Chart
	if !step("decode", func() (int, error) { c, err = charta.DecodeSpec(fx.Chart); return len(fx.Chart), err }) {
		return
	}
	m := base.InterMetrics{}
	var s *scene.Scene
	if !step("scene", func() (n int, err error) {
		if s, err = c.Scene(fx.Width, fx.Height, m); err == nil {
			n = len(s.Marks)
		}
		return n, err
	}) {
		return
	}
	step("hover", func() (int, error) {
		dim := 0
		for i := range 20 {
			dim += frame(s, fx.Width*(float64(i)+0.5)/20, fx.Height*(0.3+0.4*float64(i%7)/7))
		}
		return dim, nil
	})
	step("legend", func() (int, error) {
		for _, k := range s.Marks {
			if k.Hit != nil && k.Hit.Kind == scene.HitLegend {
				if r, ok := k.Shape.(scene.RectShape); ok {
					return frame(s, r.Rect.X+1, r.Rect.Y+1), nil
				}
				if k.Hit.Area != nil {
					return frame(s, k.Hit.Area.X+1, k.Hit.Area.Y+1), nil
				}
			}
		}
		return -1, nil
	})
	switch z := c.(type) {
	case charta.Zoomable:
		step("zoom", func() (int, error) {
			w := zoom.Full(z.CategoryCount())
			n := 0
			for range 10 {
				w = w.Wheel(float64(w.End-w.Start)/2, 1)
				s, err := z.Window(w.Start, w.End).Scene(fx.Width, fx.Height, m)
				if err != nil {
					return 0, err
				}
				n = len(s.Marks)
			}
			return n, nil
		})
	case charta.Viewable:
		step("zoom", func() (int, error) {
			_, plot, err := z.PlotScene(fx.Width, fx.Height, m)
			if err != nil {
				return 0, err
			}
			v, n := zoom.FullView(plot), 0
			for range 10 {
				v = v.Wheel(plot, fx.Width/2, fx.Height/2, 1)
				x, y := v.Ranges()
				var s *scene.Scene
				if s, plot, err = z.View(x, y).PlotScene(fx.Width, fx.Height, m); err != nil {
					return 0, err
				}
				n = len(s.Marks)
			}
			return n, nil
		})
	}
	step("html", func() (int, error) { return len(html.Render(s, base.ThemeAuto, html.FormatHTML)), nil })
	step("svg", func() (int, error) { return len(html.Render(s, base.ThemeAuto, html.FormatSVG)), nil })
	step("png", func() (int, error) {
		b, err := png.Render(c, png.Options{Width: fx.Width, Height: fx.Height, Scale: 2})
		return len(b), err
	})
	step("dump", func() (int, error) { return len(s.Dump()), nil })
	if status, err := os.ReadFile("/proc/self/status"); err == nil {
		for line := range strings.Lines(string(status)) {
			if kb, ok := strings.CutPrefix(line, "VmHWM:"); ok {
				n := 0
				_, _ = fmt.Sscan(kb, &n)
				fmt.Printf("{\"lang\":\"go\",\"spec\":%q,\"step\":\"peak\",\"mb\":%d}\n", spec, n/1024)
			}
		}
	}
}
