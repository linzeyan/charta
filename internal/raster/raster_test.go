package raster

import (
	"image"
	"image/color"
	"image/draw"
	"runtime"
	"slices"
	"testing"

	"golang.org/x/image/font/gofont/gobold"
	"golang.org/x/image/font/gofont/goregular"
	"golang.org/x/image/font/sfnt"

	"github.com/linzeyan/charta/base"
	"github.com/linzeyan/charta/scene"
)

func near(a color.NRGBA, b base.Rgba, tol int) bool {
	d := func(x, y uint8) bool { return max(int(x)-int(y), int(y)-int(x)) <= tol }
	return d(a.R, b.R) && d(a.G, b.G) && d(a.B, b.B)
}

func goFonts(t *testing.T) *Fonts {
	t.Helper()
	parse := func(b []byte) *sfnt.Font {
		f, err := sfnt.Parse(b)
		if err != nil {
			t.Fatal(err)
		}
		return f
	}
	return NewFonts(parse(goregular.TTF), parse(gobold.TTF), nil)
}

// TestTooltipRowsLeadWithTheValueOnlyWhenThereIsOne pins the shared
// tooltip rule: an empty value must not leave a blank first line, only
// series rows carry a key, and hidden series drop out of the rows.
func TestTooltipRowsLeadWithTheValueOnlyWhenThereIsOne(t *testing.T) {
	summary := &scene.Hit{Label: "a", Rows: []scene.TipRow{{Name: "median", Value: "2"}, {Name: "values", Value: "3"}}}
	got := tipRows(summary, nil)
	if len(got) != 3 || got[0].weak != "a" || got[0].strong != "" || got[1].key != base.NoColor || got[1].strong != "2" {
		t.Fatalf("summary rows %+v", got)
	}
	mark := &scene.Hit{Label: "Pears", Value: "18"}
	if got := tipRows(mark, nil); len(got) != 2 || got[0].strong != "18" || got[1].weak != "Pears" {
		t.Fatalf("mark rows %+v", got)
	}
	cross := &scene.Hit{Label: "Apr", Kind: scene.HitCrosshair, Rows: []scene.TipRow{{Color: base.Series(0), Name: "Web", Value: "1"}, {Color: base.Series(1), Name: "iOS", Value: "2"}}}
	if got := tipRows(cross, []string{"iOS"}); len(got) != 2 || got[1].key != base.Series(0) || got[1].weak != "Web" {
		t.Fatalf("crosshair rows %+v", got)
	}
}

// TestRectOutlinesAreDrawn: treemap cells and mind-map pills are outlined
// rects; an outline the rasterizer dropped would leave them unbounded.
func TestRectOutlinesAreDrawn(t *testing.T) {
	sc := &scene.Scene{Width: 40, Height: 40, Marks: []scene.Mark{{
		Shape:  scene.RectShape{Rect: scene.Rect{X: 10, Y: 10, W: 20, H: 20}},
		Stroke: &scene.Stroke{Color: base.Series(1), Width: 2},
	}}}
	img := Paint(sc, NewFonts(nil, nil, nil), -1, Pointer{}, nil, 40, 40, 1, false)
	edge := base.Resolve(base.Series(1), false)
	if got := color.NRGBAModel.Convert(img.RGBAAt(10, 20)).(color.NRGBA); !near(got, edge, 1) {
		t.Fatalf("left edge is %v, want the outline %v", got, edge)
	}
	if got := color.NRGBAModel.Convert(img.RGBAAt(20, 20)).(color.NRGBA); near(got, edge, 1) {
		t.Fatalf("an unfilled rect's interior is %v, the outline color", got)
	}
}

// TestFontsMeasureWhatTheyDraw: the scene is laid out with Width and the
// painter places glyphs with the same advances; a semibold face that fell
// back to regular, or glyphs left as gaps, would show here.
func TestFontsMeasureWhatTheyDraw(t *testing.T) {
	f := goFonts(t)
	if i, w := f.Width("i", 12, base.Regular), f.Width("W", 12, base.Regular); w < 1.5*i {
		t.Fatalf("i=%v W=%v: not a proportional font", i, w)
	}
	if r, b := f.Width("Revenue", 12, base.Regular), f.Width("Revenue", 12, base.Semibold); b <= r {
		t.Fatalf("semibold %v is not wider than regular %v", b, r)
	}
	if got := f.Width("ab", 24, base.Regular); got != 2*f.Width("ab", 12, base.Regular) {
		t.Fatalf("width does not scale with size: %v", got)
	}
	gaps := NewFonts(nil, nil, nil)
	if got := gaps.Width("abc", 10, base.Regular); got != 18 {
		t.Fatalf("three missing glyphs at 10px are %v wide, want 3 gaps of 6", got)
	}
	if f.capHeight == base.CapHeight || f.capHeight <= 0.5 || f.capHeight >= 1 {
		t.Fatalf("cap height %v did not come from the face", f.capHeight)
	}
}

// TestBlendMatchesSourceOver: the painter mixes pixels itself, so every
// coverage of every kind of color must come out as the standard library's
// source-over does, within the one step the two round apart, and pixels the
// shape does not touch must stay as they were.
func TestBlendMatchesSourceOver(t *testing.T) {
	mask := image.NewAlpha(image.Rect(0, 0, 300, 1))
	for i := range 256 {
		mask.Pix[20+i] = uint8(i)
	}
	for _, col := range []color.NRGBA{{200, 30, 90, 255}, {200, 30, 90, 120}, {255, 255, 255, 1}, {0, 0, 0, 255}} {
		for _, under := range []color.RGBA{{0, 0, 0, 0}, {255, 255, 255, 255}, {40, 90, 10, 128}} {
			want, got := image.NewRGBA(mask.Rect), image.NewRGBA(mask.Rect)
			draw.Draw(want, want.Rect, image.NewUniform(under), image.Point{}, draw.Src)
			copy(got.Pix, want.Pix)
			before := slices.Clone(got.Pix)
			draw.DrawMask(want, want.Rect, image.NewUniform(col), image.Point{}, mask, image.Point{}, draw.Over)
			blend(got.Pix, mask.Pix, col)
			for i := range got.Pix {
				if d := int(got.Pix[i]) - int(want.Pix[i]); d < -1 || d > 1 {
					t.Fatalf("%v over %v at coverage %d: channel %d is %d, want %d", col, under, mask.Pix[i/4], i%4, got.Pix[i], want.Pix[i])
				}
				if mask.Pix[i/4] == 0 && got.Pix[i] != before[i] {
					t.Fatalf("an uncovered pixel changed")
				}
			}
		}
	}
}

// TestALongLineIsPaintedWithoutStoringItsOutline: a smooth stream of 100,000
// points once held two gigabytes of outline while one PNG was drawn, enough to
// kill a small server. Every point draws a join, so a stored outline is
// hundreds of bytes a point.
func TestALongLineIsPaintedWithoutStoringItsOutline(t *testing.T) {
	pts := make([]scene.Point, 100000)
	for i := range pts {
		pts[i] = scene.Point{X: float64(i) / 1000, Y: 50 + float64(i%7)}
	}
	sc := &scene.Scene{Width: 100, Height: 100, Marks: []scene.Mark{{
		Shape:  scene.PolylineShape{Points: pts},
		Stroke: &scene.Stroke{Color: base.Series(0), Width: 2},
	}}}
	var before, after runtime.MemStats
	runtime.ReadMemStats(&before)
	Paint(sc, NewFonts(nil, nil, nil), -1, Pointer{}, nil, 100, 100, 1, false)
	runtime.ReadMemStats(&after)
	if mb := float64(after.TotalAlloc-before.TotalAlloc) / 1e6; mb > 10 {
		t.Fatalf("painting allocated %.0f MB", mb)
	}
}
