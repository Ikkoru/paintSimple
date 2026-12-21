//! PLAN.md's behaviour checklist, as replays through the editor's
//! public API: what the app does with mouse and keys, minus the window.
//!
//! Each test is one scenario: a row of jspaint-map section 2 (tools,
//! keys, mouse modifiers) or one of js216/mspaint's scenario topics
//! (startup, freehand, fill/pick, zoom, undo, keys, shapes, polygon/curve,
//! selection, free-form, text, canvas resize). Its doc comment names the
//! source. Pixel rules of the rasterisers and brushes have their own tests
//! (paint-core's unit tests, gdi-oracle, tools/jspaint-oracle); these check
//! that the tools use them as Paint does.

use std::time::Duration;

use paint_core::brush::{AIRBRUSH_TICK, Brush, Eraser, Shape};
use paint_core::editor::{
    Attributes, ColorSlot, Colors, FillStyle, FlipRotate, Font, Handle, HandleKind, Mark, MarkStyle, Options,
    Resampling, StretchSkew, Swatch, TextImage, TextRenderer, TextRun,
};
use paint_core::render::handle_rects;
use paint_core::{Button, Document, Editor, Key, Mask, Mods, Pointer, Rect, Response, ToolId, Turn, View};

const WHITE: u32 = 0xFFFF_FFFF;
const BLACK: u32 = 0xFF00_0000;
const RED: u32 = 0xFFFF_0000;
const GREEN: u32 = 0xFF00_FF00;
const BLUE: u32 = 0xFF00_00FF;

/// Text in cells 6 pixels wide and 12 tall, each character but a space a
/// solid block inside its cell's one-pixel margin.
struct CellText;

const CELL_W: i32 = 6;
const CELL_H: i32 = 12;

impl TextRenderer for CellText {
    fn line_height(&mut self, _font: &Font) -> i32 {
        CELL_H
    }

    fn advances(&mut self, _font: &Font, text: &str, out: &mut Vec<i32>) {
        out.clear();
        out.extend((1..=text.chars().count() as i32).map(|i| i * CELL_W));
    }

    fn render(&mut self, _font: &Font, runs: &[TextRun<'_>], w: u32, h: u32) -> TextImage {
        let mut coverage = vec![0u8; (w * h) as usize];
        for run in runs {
            for (i, c) in run.text.chars().enumerate() {
                if c == ' ' {
                    continue;
                }
                for y in (run.y + 1).max(0)..(run.y + CELL_H - 1).min(h as i32) {
                    for x in (run.xs[i] + 1).max(0)..(run.xs[i + 1] - 1).min(w as i32) {
                        coverage[(y * w as i32 + x) as usize] = 255;
                    }
                }
            }
        }
        TextImage { w, h, coverage }
    }
}

/// An editor on a white image, seen at 100% with no padding, so view and
/// image coordinates agree.
struct T {
    ed: Editor,
    view: View,
    t: Duration,
}

impl T {
    fn new(w: u32, h: u32) -> Self {
        let ed = Editor::new(Document::new(w, h, WHITE), Box::new(CellText));
        let mut view = View::new(w as i32, h as i32, 0);
        // Exactly the image: centred with no room to spare, it sits at the
        // view's top-left corner.
        view.set_viewport(w as i32, h as i32);
        Self { ed, view, t: Duration::ZERO }
    }

    fn p(&mut self, x: i32, y: i32, mods: Mods) -> Pointer {
        self.t += Duration::from_millis(16);
        Pointer::at(&self.view, x, y, mods, self.t)
    }

    fn down(&mut self, x: i32, y: i32, b: Button, m: Mods) -> Response {
        let p = self.p(x, y, m);
        self.ed.pointer_down(&mut self.view, p, b)
    }

    fn move_to(&mut self, x: i32, y: i32, m: Mods) -> Response {
        let p = self.p(x, y, m);
        self.ed.pointer_move(&mut self.view, p)
    }

    fn up(&mut self, x: i32, y: i32, b: Button, m: Mods) -> Response {
        let p = self.p(x, y, m);
        self.ed.pointer_up(&mut self.view, p, b)
    }

    /// Press at the first point, move through the rest, release there.
    fn drag_with(&mut self, pts: &[(i32, i32)], b: Button, m: Mods) {
        let _ = self.down(pts[0].0, pts[0].1, b, m);
        for &(x, y) in &pts[1..] {
            let _ = self.move_to(x, y, m);
        }
        let (x, y) = pts[pts.len() - 1];
        let _ = self.up(x, y, b, m);
    }

    fn drag(&mut self, pts: &[(i32, i32)]) {
        self.drag_with(pts, Button::Left, Mods::default());
    }

    fn key(&mut self, k: Key) -> Option<Response> {
        self.ed.key(&mut self.view, k, Mods::default())
    }

    fn tool(&mut self, t: ToolId) {
        let _ = self.ed.select_tool(t);
    }

    fn colors(&mut self, primary: u32, secondary: u32, ternary: Option<u32>) {
        let _ = self.ed.set_colors(Colors::solid(primary, secondary, ternary));
    }

    fn options(&mut self, f: impl FnOnce(&mut Options)) {
        let mut o = self.ed.options();
        f(&mut o);
        let _ = self.ed.set_options(o);
    }

    fn px(&self, x: i32, y: i32) -> u32 {
        self.ed.doc().get(x, y).expect("inside the image")
    }

    fn pixels(&self) -> Vec<u32> {
        self.ed.doc().pixels().to_vec()
    }

    /// The pixels that are not white, as a mask over the image.
    fn ink(&self) -> Mask {
        let d = self.ed.doc();
        let mut m = Mask::new(d.bounds());
        for y in 0..d.height() as i32 {
            for x in 0..d.width() as i32 {
                if d.get(x, y) != Some(WHITE) {
                    m.set(x, y);
                }
            }
        }
        m
    }

    fn last_step(&self) -> &str {
        let h = self.ed.history();
        h.name(h.current())
    }
}

const CTRL: Mods = Mods { shift: false, ctrl: true, alt: false };
const SHIFT: Mods = Mods { shift: true, ctrl: false, alt: false };

/// js216 "startup"; jspaint's defaults (app-state.js): the Pencil, black
/// on white, no third colour, and the options' starting values.
#[test]
fn startup_state() {
    let t = T::new(10, 10);
    assert_eq!(t.ed.tool(), ToolId::Pencil);
    assert_eq!(t.ed.colors(), Colors::solid(BLACK, WHITE, None));
    let o = t.ed.options();
    assert_eq!((o.brush_shape, o.brush_size), (Shape::Circle, 4));
    assert_eq!((o.eraser_size, o.airbrush_size, o.pencil_size, o.stroke), (8, 9, 1, 1));
    assert_eq!((o.fill_style, o.draw_opaque, o.magnifier_zoom), (FillStyle::Outline, true, 400));
    assert!(!t.ed.history().can_undo() && !t.ed.history().can_redo());
    assert!(t.ink().is_empty());
}

/// js216 "freehand"; jspaint-map 2.2 Pencil, Brush, Airbrush,
/// Eraser/Color Eraser: each tool's stroke, one undo step each with
/// jspaint's name, all undone back to the blank image and redone to the
/// same pixels.
#[test]
fn freehand_tools_and_their_undo_steps() {
    let mut t = T::new(60, 40);
    t.colors(RED, BLUE, None);

    t.drag(&[(2, 2), (20, 8)]);
    assert_eq!(t.last_step(), "Pencil");
    assert_eq!(t.px(2, 2), RED);
    assert_eq!(t.px(20, 8), RED, "the end pixel too, as Paint's LineTo plus SetPixel");

    t.tool(ToolId::Brush);
    t.options(|o| (o.brush_shape, o.brush_size) = (Shape::Square, 5));
    let before = t.ink();
    t.drag(&[(10, 20), (30, 25)]);
    assert_eq!(t.last_step(), "Brush");
    let mut want = Mask::new(t.ed.doc().bounds());
    Brush::new(Shape::Square, 5).segment((10, 20), (30, 25), &mut want);
    let drawn: Vec<_> = t.ink().diff(&before);
    assert_eq!(drawn.len(), want.count(), "the brush covers exactly its segment");
    assert!(drawn.iter().all(|&(x, y)| want.get(x, y)));

    t.tool(ToolId::Airbrush);
    let _ = t.down(45, 10, Button::Left, Mods::default());
    let mut now = t.t;
    for _ in 0..100 {
        now += AIRBRUSH_TICK;
        let _ = t.ed.tick(now);
    }
    let _ = t.up(45, 10, Button::Left, Mods::default());
    assert_eq!(t.last_step(), "Airbrush");
    let dots: Vec<_> = (0..60i32)
        .flat_map(|x| (0..40i32).map(move |y| (x, y)))
        .filter(|&(x, y)| (x - 45).pow(2) + (y - 10).pow(2) <= 25 && t.px(x, y) == RED)
        .collect();
    assert!(dots.len() > 10, "the airbrush sprays around the pointer while held: {}", dots.len());

    t.tool(ToolId::Eraser);
    t.drag(&[(2, 2), (2, 2)]);
    assert_eq!(t.last_step(), "Eraser");
    let sq = Eraser::new(8).rect(2, 2);
    assert_eq!(t.px(2, 2), BLUE, "the eraser writes the background colour");
    assert_eq!(sq, Rect::new(-2, -2, 8, 8), "a square at ceil(x - size / 2)");

    // Undo everything, then redo everything.
    let done = t.pixels();
    while t.ed.history().can_undo() {
        let _ = t.ed.undo();
    }
    assert!(t.ink().is_empty(), "back to the blank image");
    while t.ed.history().can_redo() {
        let _ = t.ed.redo();
    }
    assert_eq!(t.pixels(), done);
}

/// jspaint-map 2.2 Eraser/Color Eraser and 2.4: the right button is the
/// Color Eraser, which turns only the foreground colour into the
/// background colour; in a transparent document the eraser writes
/// transparent pixels.
#[test]
fn color_eraser_and_transparent_erase() {
    let mut t = T::new(20, 20);
    t.colors(RED, WHITE, None);
    t.drag(&[(0, 5), (19, 5)]);
    t.colors(GREEN, WHITE, None);
    t.drag(&[(0, 6), (19, 6)]);
    t.tool(ToolId::Eraser);
    t.colors(GREEN, BLUE, None);
    t.drag_with(&[(10, 5), (10, 6)], Button::Right, Mods::default());
    assert_eq!(t.last_step(), "Color Eraser");
    assert_eq!(t.px(10, 6), BLUE, "green, the foreground, became the background");
    assert_eq!(t.px(10, 5), RED, "red stays");
    assert_eq!(t.px(10, 4), WHITE, "white stays");
    let _ = t.ed.set_transparent(true);
    t.drag(&[(15, 15)]);
    assert_eq!(t.px(15, 15), 0, "fully transparent");
}

/// jspaint-map 2.4: the right button draws in the background colour,
/// Ctrl in the third colour once one is set (else as without Ctrl), and
/// pressing the other button during a stroke cancels it.
#[test]
fn mouse_buttons_and_modifiers() {
    let mut t = T::new(20, 10);
    t.colors(RED, BLUE, None);
    t.drag_with(&[(1, 1)], Button::Right, Mods::default());
    assert_eq!(t.px(1, 1), BLUE);
    t.drag_with(&[(2, 1)], Button::Left, CTRL);
    assert_eq!(t.px(2, 1), RED, "no third colour yet");
    t.colors(RED, BLUE, Some(GREEN));
    t.drag_with(&[(3, 1)], Button::Left, CTRL);
    assert_eq!(t.px(3, 1), GREEN);
    t.drag_with(&[(4, 1)], Button::Right, CTRL);
    assert_eq!(t.px(4, 1), GREEN, "Ctrl overrides either button");

    let before = t.pixels();
    let steps = t.ed.history().node_count();
    let _ = t.down(1, 5, Button::Left, Mods::default());
    let _ = t.move_to(15, 5, Mods::default());
    assert_ne!(t.pixels(), before);
    let r = t.down(15, 5, Button::Right, Mods::default());
    assert_eq!(r.capture, Some(false), "the capture is released");
    assert_eq!(t.pixels(), before, "the stroke is gone");
    let _ = t.up(15, 5, Button::Right, Mods::default());
    let _ = t.up(15, 5, Button::Left, Mods::default());
    assert_eq!(t.pixels(), before, "neither release draws");
    assert_eq!(t.ed.history().node_count(), steps, "no step was made");
}

/// js216 "fill/pick"; jspaint-map 2.2 Fill With Color and Pick Color:
/// the fill is 4-connected and exact, Shift replaces the colour
/// everywhere, Pick Color takes left to foreground, right to background,
/// Ctrl to the third colour, white off the image, and hands back to the
/// tool before it.
#[test]
fn fill_and_pick_color() {
    let mut t = T::new(20, 20);
    // A diagonal wall from (0,10) to (10,0): 4-connected fill does not
    // pass between its diagonal steps.
    t.drag(&[(0, 10), (10, 0)]);
    t.tool(ToolId::Fill);
    t.colors(RED, WHITE, None);
    t.drag(&[(1, 1)]);
    assert_eq!(t.last_step(), "Fill With Color");
    assert_eq!(t.px(0, 0), RED);
    assert_eq!(t.px(19, 19), WHITE, "the wall holds");
    // Shift: every black pixel becomes green, nowhere else changes.
    t.colors(GREEN, WHITE, None);
    t.drag_with(&[(5, 5)], Button::Left, SHIFT);
    assert_eq!(t.last_step(), "Replace Color");
    assert_eq!(t.px(0, 10), GREEN);
    assert_eq!(t.px(10, 0), GREEN);
    assert_eq!(t.px(0, 0), RED);

    t.tool(ToolId::Brush);
    t.tool(ToolId::PickColor);
    t.drag(&[(0, 0)]);
    assert_eq!(t.ed.colors().primary, Swatch::Color(RED));
    assert_eq!(t.ed.tool(), ToolId::Brush, "back to the tool before");
    t.tool(ToolId::PickColor);
    t.drag_with(&[(0, 10)], Button::Right, Mods::default());
    assert_eq!(t.ed.colors().secondary, Swatch::Color(GREEN));
    t.tool(ToolId::PickColor);
    t.drag_with(&[(19, 19)], Button::Left, CTRL);
    assert_eq!(t.ed.colors().ternary, Some(Swatch::Color(WHITE)));
    // Off the image: a press there does not start Pick Color, but a drag
    // that leaves the image picks white.
    t.colors(RED, GREEN, None);
    let steps = t.ed.history().node_count();
    t.tool(ToolId::PickColor);
    let _ = t.down(0, 0, Button::Left, Mods::default());
    assert_eq!(t.ed.picked_color(), Some(RED));
    let _ = t.move_to(40, 40, Mods::default());
    assert_eq!(t.ed.picked_color(), Some(WHITE));
    let _ = t.up(40, 40, Button::Left, Mods::default());
    assert_eq!(t.ed.colors().primary, Swatch::Color(WHITE));
    assert_eq!(t.ed.history().node_count(), steps, "picking makes no step");
}

/// The workspace above and below the image is off it, as left and right
/// are: the pointer is an arrow there, Pick Color shows white, a press
/// draws nothing, and a line ending there draws only its part on the image.
#[test]
fn above_and_below_the_image_are_off_it() {
    use paint_core::editor::Cursor;
    // Clear of the canvas handles' grab areas.
    let off = [(15, -40), (15, 100), (-40, 15), (100, 15)];
    let mut t = T::new(60, 60);
    t.tool(ToolId::Pencil);
    let _ = t.move_to(5, 5, Mods::default());
    assert_eq!(t.ed.cursor(), Cursor::Pencil);
    for (x, y) in off {
        let _ = t.move_to(x, y, Mods::default());
        assert_eq!(t.ed.cursor(), Cursor::Arrow, "the pointer at ({x},{y})");
    }

    t.colors(RED, GREEN, None);
    t.tool(ToolId::PickColor);
    let _ = t.down(5, 5, Button::Left, Mods::default());
    for (x, y) in off {
        let _ = t.move_to(x, y, Mods::default());
        assert_eq!(t.ed.picked_color(), Some(WHITE), "Pick Color at ({x},{y})");
    }
    let _ = t.up(15, 100, Button::Left, Mods::default());

    let blank = t.pixels();
    let steps = t.ed.history().node_count();
    for tool in [ToolId::Pencil, ToolId::Brush, ToolId::Fill, ToolId::Airbrush] {
        t.tool(tool);
        for (x, y) in off {
            t.drag(&[(x, y)]);
        }
    }
    assert_eq!(t.pixels(), blank, "a press off the image draws nothing");
    assert_eq!(t.ed.history().node_count(), steps);

    t.tool(ToolId::Line);
    t.colors(BLACK, WHITE, None);
    t.drag(&[(25, 5), (25, -40)]);
    t.drag(&[(28, 55), (28, 100)]);
    assert_eq!(t.px(25, 0), BLACK);
    assert_eq!(t.px(28, 59), BLACK);
}

/// js216 "zoom"; jspaint-map 2.2 Magnifier: a click toggles between 100%
/// and the magnifier's zoom, zooming in centred on the click and showing
/// an inverted frame of what it would show; a zoom set elsewhere becomes
/// the one the magnifier returns to; the tool before comes back.
#[test]
fn magnifier_and_return_zoom() {
    let mut t = T::new(400, 300);
    t.view.set_viewport(200, 100);
    t.tool(ToolId::Eraser);
    t.tool(ToolId::Magnifier);
    let _ = t.move_to(200, 150, Mods::default());
    assert!(
        t.ed.marks()
            .iter()
            .any(|m| matches!(m, Mark::Outline { style: MarkStyle::Invert, rect } if rect.w == 50 && rect.h == 25)),
        "200 x 100 screen pixels at 400% show 50 x 25 image pixels"
    );
    t.drag(&[(200, 150)]);
    assert_eq!(t.view.zoom_pct, 400);
    let (sx, sy) = t.view.image_to_screen(200, 150);
    assert!((sx - 100).abs() <= 2 && (sy - 50).abs() <= 2, "the click is in the middle: ({sx},{sy})");
    assert_eq!(t.ed.tool(), ToolId::Eraser);

    t.tool(ToolId::Magnifier);
    let (sx, sy) = t.view.image_to_screen(200, 150);
    let p = t.p(sx, sy, Mods::default());
    let _ = t.ed.pointer_down(&mut t.view, p, Button::Left);
    let _ = t.ed.pointer_up(&mut t.view, p, Button::Left);
    assert_eq!(t.view.zoom_pct, 100);

    // Ctrl+wheel to 245% elsewhere: the magnifier then returns to it.
    t.view.zoom_at(245, 0, 0);
    let _ = t.ed.view_zoomed(&t.view);
    t.view.zoom_at(100, 0, 0);
    let _ = t.ed.view_zoomed(&t.view);
    t.tool(ToolId::Magnifier);
    t.drag(&[(10, 10)]);
    assert_eq!(t.view.zoom_pct, 245);
}

/// jspaint-map 2.3: + and - change the current tool's size within its
/// limits (pencil 1-50, brush, eraser, airbrush and stroke 1-500); keys
/// the editor does not use are left to the app.
#[test]
fn plus_and_minus_sizes() {
    let mut t = T::new(10, 10);
    assert!(t.key(Key::Minus).is_some());
    assert_eq!(t.ed.options().pencil_size, 1, "the pencil stops at 1");
    for _ in 0..60 {
        let _ = t.key(Key::Plus);
    }
    assert_eq!(t.ed.options().pencil_size, 50);
    t.tool(ToolId::Eraser);
    let _ = t.key(Key::Plus);
    assert_eq!(t.ed.options().eraser_size, 9);
    t.tool(ToolId::Line);
    let _ = t.key(Key::Plus);
    assert_eq!(t.ed.options().stroke, 2);
    t.tool(ToolId::Fill);
    assert!(t.key(Key::Plus).is_none(), "Fill has no size");
    assert!(t.key(Key::Home).is_none());
}

/// jspaint-map 2.3: Esc cancels the stroke in progress.
#[test]
fn escape_cancels_a_stroke() {
    let mut t = T::new(20, 10);
    let _ = t.down(1, 1, Button::Left, Mods::default());
    let _ = t.move_to(15, 8, Mods::default());
    assert!(!t.ink().is_empty());
    let r = t.key(Key::Escape).expect("used");
    assert_eq!(r.capture, Some(false));
    assert!(t.ink().is_empty());
    let _ = t.up(15, 8, Button::Left, Mods::default());
    assert!(t.ink().is_empty());
    assert!(!t.ed.history().can_undo());
}

impl T {
    /// The image as shown, layers included.
    fn shown(&self, x: i32, y: i32) -> u32 {
        let mut v = [0u32];
        self.ed.compose_row(y as u32, x as u32, &mut v);
        v[0]
    }

    fn click(&mut self, x: i32, y: i32) {
        self.drag(&[(x, y)]);
    }

    fn steps(&self) -> usize {
        self.ed.history().node_count()
    }
}

/// js216 "shapes"; jspaint-map 2.2 Rectangle, Ellipse, Line and PLAN's
/// Paint pens: a shape shows while dragged and is written on release;
/// the outline stays inside the dragged box; the right button swaps the
/// outline and fill colours; Shift makes a circle and snaps a line.
#[test]
fn shapes_preview_commit_colours_and_shift() {
    let mut t = T::new(60, 40);
    t.tool(ToolId::Rectangle);
    let _ = t.down(2, 2, Button::Left, Mods::default());
    let _ = t.move_to(10, 8, Mods::default());
    assert!(t.ink().is_empty(), "the document is untouched while dragging");
    assert_eq!(t.shown(2, 2), BLACK, "but the rectangle shows");
    let _ = t.up(10, 8, Button::Left, Mods::default());
    assert_eq!(t.last_step(), "Rectangle");
    assert_eq!((t.px(2, 2), t.px(9, 7)), (BLACK, BLACK), "corners of the box");
    assert_eq!(t.px(10, 8), WHITE, "GDI's box ends before the pointer");
    assert_eq!(t.px(5, 5), WHITE, "outline only");

    t.colors(RED, BLUE, None);
    t.options(|o| o.fill_style = FillStyle::OutlineFill);
    t.drag_with(&[(20, 2), (30, 10)], Button::Right, Mods::default());
    assert_eq!(t.px(20, 2), BLUE, "the right button outlines in the background colour");
    assert_eq!(t.px(25, 6), RED, "and fills with the foreground colour");

    t.tool(ToolId::Ellipse);
    t.options(|o| o.fill_style = FillStyle::Fill);
    let before = t.ink();
    t.drag_with(&[(2, 20), (12, 26)], Button::Left, SHIFT);
    let mut new = Mask::new(t.ed.doc().bounds());
    for (x, y) in t.ink().diff(&before) {
        new.set(x, y);
    }
    let e = new.extent();
    assert_eq!((e.x, e.y, e.w, e.h), (2, 20, 6, 6), "a circle on the shorter side");

    t.tool(ToolId::Line);
    t.drag_with(&[(40, 20), (50, 22)], Button::Left, SHIFT);
    assert_eq!(t.px(50, 20), RED, "snapped to the horizontal, end pixel included");
    assert_eq!(t.px(50, 22), WHITE);

    // The other button cancels a shape being dragged.
    let steps = t.steps();
    let _ = t.down(40, 30, Button::Left, Mods::default());
    let _ = t.move_to(55, 35, Mods::default());
    let _ = t.down(55, 35, Button::Right, Mods::default());
    assert_eq!(t.shown(48, 32), t.px(48, 32), "no preview left");
    let _ = t.up(55, 35, Button::Left, Mods::default());
    assert_eq!(t.steps(), steps);
}

/// js216 "polygon/curve"; jspaint-map 2.2 Polygon and Curve: the polygon
/// takes a side per press and closes on a double click; Esc abandons it;
/// the curve is a line, then up to two bends, and is written after the
/// second bend or when another tool is chosen.
#[test]
fn polygon_and_curve() {
    let mut t = T::new(60, 60);
    t.tool(ToolId::Polygon);
    t.drag(&[(5, 5), (15, 5)]);
    t.click(15, 15);
    let steps = t.steps();
    t.click(5, 15);
    assert_eq!(t.steps(), steps, "not closed yet");
    let _ = t.down(5, 15, Button::Left, Mods::default());
    let _ = t.up(5, 15, Button::Left, Mods::default());
    assert_eq!(t.last_step(), "Polygon");
    assert_eq!(t.px(5, 10), BLACK, "the closing side");
    assert_eq!(t.px(10, 10), WHITE);

    let steps = t.steps();
    t.drag(&[(30, 30), (40, 30)]);
    t.click(40, 40);
    assert_eq!(t.shown(35, 30), BLACK, "the open polygon shows");
    assert!(t.key(Key::Escape).is_some());
    assert_eq!(t.shown(35, 30), WHITE, "Esc abandons it");
    assert_eq!(t.steps(), steps);

    t.tool(ToolId::Curve);
    t.drag(&[(5, 40), (25, 40)]);
    assert_eq!(t.steps(), steps, "a curve waits for its bends");
    t.click(15, 30);
    t.click(15, 50);
    assert_eq!(t.last_step(), "Curve");
    assert_eq!(t.px(5, 40), BLACK);
    assert_eq!(t.px(15, 40), BLACK, "the S-bend crosses its chord at the middle");

    let steps = t.steps();
    t.drag(&[(30, 50), (50, 50)]);
    t.tool(ToolId::Pencil);
    assert_eq!(t.steps(), steps + 1, "choosing another tool writes the curve");
    assert_eq!(t.px(40, 50), BLACK);
}

impl T {
    /// Whether a selection's or text box's handles show.
    fn box_open(&self) -> bool {
        self.ed.marks().iter().any(|m| matches!(m, Mark::Handles { kind: HandleKind::Selection, .. }))
    }

    /// The centre of a canvas handle's square on screen.
    fn canvas_handle(&self, which: Handle) -> (i32, i32) {
        let (_, r) = handle_rects(self.ed.doc().bounds(), HandleKind::Canvas, &self.view)
            .into_iter()
            .find(|&(h, _)| h == which)
            .expect("all eight");
        (r.x + r.w / 2, r.y + r.h / 2)
    }

    fn size(&self) -> (u32, u32) {
        (self.ed.doc().width(), self.ed.doc().height())
    }
}

/// js216 "text"; jspaint-map 2.2 Text: a click opens no box, a drag
/// does; typed text shows over the image without touching the document;
/// Enter starts a line and Backspace takes a character back; a press
/// outside puts the box down in jspaint's two steps, which undo and redo
/// take as one.
#[test]
fn text_box_typing_and_putting_down() {
    let mut t = T::new(120, 60);
    t.tool(ToolId::Text);
    t.click(10, 10);
    assert!(!t.box_open(), "a click opens no box");
    t.drag(&[(10, 10), (100, 40)]);
    assert!(t.box_open());

    let _ = t.ed.text_input("ab");
    let _ = t.key(Key::Enter);
    let _ = t.ed.text_input("cd");
    let _ = t.key(Key::Backspace);
    // Cells start at the box's corner: the first glyph covers 11..14 x
    // 11..20, the second line starts a cell lower.
    assert_eq!((t.shown(13, 16), t.shown(19, 16)), (BLACK, BLACK), "a and b");
    assert_eq!(t.shown(13, 16 + CELL_H), BLACK, "c on the second line");
    assert_eq!(t.shown(19, 16 + CELL_H), WHITE, "Backspace took d back");
    assert!(t.ink().is_empty(), "the document is untouched while the box is open");

    t.click(110, 55);
    assert!(!t.box_open());
    assert_eq!(t.last_step(), "Finish Text");
    let written = t.pixels();
    assert_eq!((t.px(13, 16), t.px(19, 16), t.px(13, 16 + CELL_H)), (BLACK, BLACK, BLACK));
    assert!(t.ink().extent().w <= 2 * CELL_W, "nothing outside the glyphs");

    let _ = t.ed.undo();
    assert!(t.ink().is_empty(), "undo takes the text away");
    assert!(!t.ed.history().can_undo(), "and the soft step with it");
    let _ = t.ed.redo();
    assert_eq!(t.pixels(), written, "redo brings it back written");
    assert!(!t.box_open());
}

/// js216 "canvas resize"; PLAN's eight handles: dragging one shows the
/// new size as an outline and in the status bar and changes nothing
/// until the release; growing fills with the background colour; the
/// left and top handles move the content; Esc cancels; each resize is
/// one undo step.
#[test]
fn canvas_handles_resize() {
    let mut t = T::new(40, 30);
    t.colors(RED, GREEN, None);
    t.click(5, 5);
    let dot = t.pixels();

    let (x, y) = t.canvas_handle(Handle::BottomRight);
    let _ = t.down(x, y, Button::Left, Mods::default());
    let _ = t.move_to(x + 20, y + 10, Mods::default());
    assert_eq!(t.size(), (40, 30), "nothing changes while dragging");
    assert_eq!(t.ed.status_size(), Some((60, 40)));
    assert!(t.ed.marks().iter().any(|m| matches!(m, Mark::DottedOutline { .. })));
    let _ = t.up(x + 20, y + 10, Button::Left, Mods::default());
    assert_eq!(t.size(), (60, 40));
    assert_eq!(t.last_step(), "Resize Canvas");
    assert_eq!((t.px(55, 35), t.px(5, 35), t.px(55, 5)), (GREEN, GREEN, GREEN), "the background colour");
    assert_eq!((t.px(5, 5), t.px(39, 29)), (RED, WHITE), "the old pixels stay");

    let _ = t.ed.undo();
    assert_eq!((t.size(), t.pixels()), ((40, 30), dot));
    let _ = t.ed.redo();
    assert_eq!(t.size(), (60, 40));

    // The left handle crops the left side and moves the content with it.
    let (x, y) = t.canvas_handle(Handle::Left);
    t.drag(&[(x, y), (x + 3, y)]);
    assert_eq!(t.size(), (57, 40));
    assert_eq!((t.px(2, 5), t.px(1, 5)), (RED, WHITE));

    // A click on a handle, and Esc during a drag, change nothing.
    let steps = t.steps();
    let (x, y) = t.canvas_handle(Handle::Bottom);
    t.click(x, y);
    let _ = t.down(x, y, Button::Left, Mods::default());
    let _ = t.move_to(x, y + 25, Mods::default());
    assert!(t.key(Key::Escape).is_some());
    let _ = t.up(x, y + 25, Button::Left, Mods::default());
    assert_eq!((t.size(), t.steps()), ((57, 40), steps));
}

/// js216 "selection"; jspaint-map 2.2 Select and 2.4 Ctrl: a drag lifts
/// the rectangle and leaves the background colour; a drag inside moves
/// it, with Ctrl leaving a copy; an arrow nudges it; a press outside puts
/// it down; Delete clears it; Ctrl+Select crops.
#[test]
fn rectangle_selection() {
    let mut t = T::new(60, 40);
    t.colors(RED, GREEN, None);
    t.tool(ToolId::Rectangle);
    t.options(|o| o.fill_style = FillStyle::Fill);
    t.drag(&[(10, 10), (14, 14)]);
    assert_eq!((t.px(10, 10), t.px(13, 13), t.px(14, 14)), (RED, RED, WHITE), "a 4x4 block");

    t.tool(ToolId::Select);
    t.drag(&[(9, 9), (15, 15)]);
    assert!(t.ed.has_selection());
    assert!(t.box_open(), "its handles show");
    assert_eq!((t.px(10, 10), t.shown(10, 10)), (GREEN, RED), "lifted, the hole in the background colour");

    t.drag(&[(12, 12), (32, 22)]);
    assert_eq!((t.shown(30, 20), t.shown(10, 10)), (RED, GREEN), "moved by (20, 10)");
    t.drag_with(&[(32, 22), (42, 22)], Button::Left, CTRL);
    assert_eq!(t.px(30, 20), RED, "Ctrl left a copy in the image");
    assert_eq!(t.shown(40, 20), RED);
    assert!(t.key(Key::Right).is_some());
    assert_eq!((t.shown(41, 20), t.shown(44, 20)), (RED, RED), "nudged a pixel right");

    t.click(55, 35);
    assert!(!t.ed.has_selection());
    assert_eq!(t.last_step(), "Deselect");
    assert_eq!((t.px(41, 20), t.px(44, 23), t.px(40, 20)), (RED, RED, WHITE), "put down where it floated");

    t.drag(&[(40, 19), (46, 25)]);
    assert!(t.key(Key::Delete).is_some());
    assert!(!t.ed.has_selection());
    assert_eq!(t.last_step(), "Clear Selection");
    assert_eq!(t.px(42, 21), GREEN, "Delete leaves the hole");

    t.drag_with(&[(5, 5), (25, 15)], Button::Left, CTRL);
    assert_eq!(t.size(), (21, 11), "both corner pixels in, as jspaint's select_box");
    assert_eq!(t.last_step(), "Crop");
}

/// js216 "free-form"; jspaint-map 2.2 Free-Form Select: the trail shows
/// inverted while dragged; on release the pixels whose centres the closed
/// trail encloses float, and the rest of its bounding box stays.
#[test]
fn free_form_selection() {
    let mut t = T::new(40, 40);
    t.colors(RED, GREEN, None);
    t.tool(ToolId::Fill);
    t.click(1, 1);
    t.tool(ToolId::FreeFormSelect);
    let _ = t.down(5, 5, Button::Left, Mods::default());
    let _ = t.move_to(25, 5, Mods::default());
    assert!(t.ed.marks().iter().any(|m| matches!(m, Mark::Path { style: MarkStyle::Invert, .. })), "the trail shows");
    let _ = t.move_to(5, 25, Mods::default());
    let _ = t.up(5, 25, Button::Left, Mods::default());
    assert!(t.ed.has_selection());
    assert_eq!(t.px(8, 8), GREEN, "inside the triangle: lifted");
    assert_eq!(t.px(22, 22), RED, "inside its box but outside the triangle: stays");

    t.drag(&[(8, 8), (18, 18)]);
    assert_eq!((t.shown(8, 8), t.shown(18, 18)), (GREEN, RED), "moved by (10, 10)");
    t.tool(ToolId::Pencil);
    assert!(!t.ed.has_selection(), "another tool puts it down");
    assert_eq!(t.px(18, 18), RED);
}

// ---- The Image, Edit and Colors menus and File > New, Open and Save.

impl T {
    /// An editor on `doc`, as `new` sets one up.
    fn on(doc: Document) -> Self {
        let mut t = T::new(doc.width(), doc.height());
        t.ed = Editor::new(doc, Box::new(CellText));
        t
    }

    /// The picture and its size, to compare across undo and redo.
    fn state(&self) -> (u32, u32, Vec<u32>) {
        (self.ed.doc().width(), self.ed.doc().height(), self.pixels())
    }

    /// The floating selection's rectangle.
    fn floating(&self) -> Option<Rect> {
        self.ed.selection_layer().map(|l| l.rect())
    }

    fn soft(&self) -> bool {
        let h = self.ed.history();
        h.is_soft(h.current())
    }
}

/// A distinct opaque colour for each pixel, none of them white or one of
/// the named colours: `0xFF80YYXX`.
fn numbered(w: u32, h: u32) -> Document {
    let mut d = Document::new(w, h, 0);
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            d.put(x, y, 0xFF80_0000 | (y as u32) << 8 | x as u32);
        }
    }
    d
}

/// `numbered`'s colour at `(x, y)`.
fn nb(x: i32, y: i32) -> u32 {
    0xFF80_0000 | (y as u32) << 8 | x as u32
}

/// jspaint-map 2.1 Image > Flip/Rotate on the whole picture: flips and
/// exact quarter turns, each one step with jspaint's name that undo and
/// redo take back and forth to the same bytes and size; a whole turn does
/// nothing; another angle grows the picture to the turned corners, the
/// rest in the background colour.
#[test]
fn flip_and_rotate_the_picture() {
    let mut t = T::on(numbered(5, 3));
    t.colors(BLACK, GREEN, None);
    let start = t.state();

    let _ = t.ed.flip_rotate(FlipRotate::FlipHorizontal);
    assert_eq!(t.last_step(), "Flip horizontal");
    assert_eq!((t.px(0, 1), t.px(4, 1)), (nb(4, 1), nb(0, 1)));
    let flipped = t.state();
    let _ = t.ed.undo();
    assert_eq!(t.state(), start);
    let _ = t.ed.redo();
    assert_eq!(t.state(), flipped);
    let _ = t.ed.undo();

    let _ = t.ed.flip_rotate(FlipRotate::FlipVertical);
    assert_eq!(t.last_step(), "Flip vertical");
    assert_eq!((t.px(2, 0), t.px(2, 2)), (nb(2, 2), nb(2, 0)));
    let _ = t.ed.undo();

    let r = t.ed.flip_rotate(FlipRotate::Rotate(Turn::Cw90));
    assert!(r.view_changed && r.redraw_all, "the size changed");
    assert_eq!(t.last_step(), "Rotate by angle 90 Degrees");
    assert_eq!(t.size(), (3, 5));
    assert_eq!((t.px(2, 0), t.px(0, 4)), (nb(0, 0), nb(4, 2)), "the top-left corner goes to the top right");
    let turned = t.state();
    let _ = t.ed.undo();
    assert_eq!(t.state(), start);
    let _ = t.ed.redo();
    assert_eq!(t.state(), turned);
    let _ = t.ed.flip_rotate(FlipRotate::Rotate(Turn::Ccw90));
    assert_eq!(t.last_step(), "Rotate by angle -90 Degrees");
    assert_eq!(t.state(), start);

    // The dialog's angles: a whole number of quarter turns is exact.
    let _ = t.ed.flip_rotate(FlipRotate::RotateDegrees(180.0));
    assert_eq!(t.last_step(), "Rotate by angle 180 Degrees");
    assert_eq!((t.px(0, 0), t.px(4, 2)), (nb(4, 2), nb(0, 0)));
    let _ = t.ed.flip_rotate(FlipRotate::RotateDegrees(-270.0));
    assert_eq!(t.size(), (3, 5));
    assert_eq!(t.px(2, 0), nb(4, 2), "-270 is a clockwise quarter turn");
    let steps = t.steps();
    let _ = t.ed.flip_rotate(FlipRotate::RotateDegrees(720.0));
    let _ = t.ed.flip_rotate(FlipRotate::RotateDegrees(f64::NAN));
    assert_eq!(t.steps(), steps, "a whole turn, or no number, makes no step");

    // Any other angle: 4 x 2 turned 45 degrees spans 4.24 x 4.24.
    let mut t = T::on(numbered(4, 2));
    t.colors(BLACK, GREEN, None);
    let start = t.state();
    assert_eq!(t.ed.flip_rotate_size(FlipRotate::RotateDegrees(45.0)), Some((4, 4)));
    let _ = t.ed.flip_rotate(FlipRotate::RotateDegrees(45.0));
    assert_eq!(t.last_step(), "Rotate by angle 45 Degrees");
    assert_eq!(t.size(), (4, 4));
    assert_eq!((t.px(0, 0), t.px(3, 0), t.px(0, 3)), (GREEN, GREEN, GREEN), "the corners in the background colour");
    assert_eq!((t.px(2, 1), t.px(1, 2)), (nb(1, 0), nb(1, 1)));
    let turned = t.state();
    let _ = t.ed.undo();
    assert_eq!(t.state(), start);
    let _ = t.ed.redo();
    assert_eq!(t.state(), turned);

    // In a transparent document the corners are transparent.
    let mut t = T::on(numbered(4, 2));
    let _ = t.ed.set_transparent(true);
    let _ = t.ed.flip_rotate(FlipRotate::RotateDegrees(45.0));
    assert_eq!(t.px(0, 0), 0);
}

/// jspaint-map 2.1: with a selection, Flip/Rotate turns the selection
/// alone, about its centre, as a soft step "... (Selection)" that keeps it
/// floating; undo passes over it with the selection, redo brings both
/// back. Corners a rotation adds take the background colour, or stay out
/// of the selection in a transparent document.
#[test]
fn flip_and_rotate_the_selection() {
    let mut t = T::on(numbered(30, 20));
    t.colors(BLACK, GREEN, None);
    let start = t.state();
    t.tool(ToolId::Select);
    t.drag(&[(10, 10), (13, 11)]);
    assert_eq!(t.floating(), Some(Rect::new(10, 10, 4, 2)));
    let lifted = t.state();

    let _ = t.ed.flip_rotate(FlipRotate::Rotate(Turn::Cw90));
    assert_eq!(t.last_step(), "Rotate by angle 90 Degrees (Selection)");
    assert!(t.soft());
    assert_eq!(t.state(), lifted, "the picture under it is not touched");
    // jspaint's replace_source_canvas: ~~(x + w/2 - new_w/2).
    assert_eq!(t.floating(), Some(Rect::new(11, 9, 2, 4)));
    assert_eq!((t.shown(12, 9), t.shown(11, 12)), (nb(10, 10), nb(13, 11)));

    let _ = t.ed.flip_rotate(FlipRotate::FlipHorizontal);
    assert_eq!(t.last_step(), "Flip horizontal (Selection)");
    assert_eq!(t.shown(11, 9), nb(10, 10));

    let _ = t.ed.undo();
    assert!(!t.ed.has_selection(), "undo passes over the soft steps to before Select");
    assert_eq!(t.state(), start);
    let _ = t.ed.redo();
    assert_eq!(t.floating(), Some(Rect::new(11, 9, 2, 4)));
    assert_eq!(t.shown(11, 9), nb(10, 10), "redo brings the flipped selection back");

    let _ = t.key(Key::Enter);
    assert_eq!(t.last_step(), "Deselect");
    assert_eq!((t.px(10, 10), t.px(11, 9), t.px(12, 12)), (GREEN, nb(10, 10), nb(13, 11)));

    // 45 degrees: the selection grows, its new corners in the background
    // colour, which drawn opaque cover the picture.
    t.drag(&[(5, 5), (8, 6)]);
    let _ = t.ed.flip_rotate(FlipRotate::RotateDegrees(45.0));
    assert_eq!(t.floating(), Some(Rect::new(5, 4, 4, 4)));
    let f = t.floating().unwrap();
    assert_eq!(t.shown(f.x, f.y), GREEN);

    // In a transparent document they are not part of it.
    let mut t = T::on(numbered(30, 20));
    let _ = t.ed.set_transparent(true);
    t.tool(ToolId::Select);
    t.drag(&[(10, 10), (13, 11)]);
    let _ = t.ed.flip_rotate(FlipRotate::RotateDegrees(45.0));
    let f = t.floating().unwrap();
    assert_eq!(t.shown(f.x, f.y), t.px(f.x, f.y), "the picture shows through the corner");
    assert_eq!(t.ed.copy_selection().unwrap().pixels[0], 0, "and Copy gives it transparent");
}

/// jspaint-map 2.1 Image > Stretch/Skew: percentages stretch by nearest
/// neighbour; skews slant the picture, which grows to the slanted corners,
/// the rest in the background colour; jspaint's names "Stretch", "Skew"
/// and "Stretch and Skew"; undo and redo to the same bytes and size; a
/// selection stretches about its centre.
#[test]
fn stretch_and_skew() {
    let mut t = T::on(numbered(4, 3));
    t.colors(BLACK, GREEN, None);
    let start = t.state();
    let s = |stretch_x, stretch_y, skew_x, skew_y| StretchSkew {
        stretch_x,
        stretch_y,
        skew_x,
        skew_y,
        ..StretchSkew::default()
    };

    assert_eq!(t.ed.stretch_skew_size(s(200, 100, 0, 0)), Some((8, 3)));
    let _ = t.ed.stretch_skew(s(200, 100, 0, 0));
    assert_eq!(t.last_step(), "Stretch");
    assert_eq!(t.size(), (8, 3));
    assert_eq!((0..8).map(|x| t.px(x, 1)).collect::<Vec<_>>(), (0..8).map(|x| nb(x / 2, 1)).collect::<Vec<_>>());
    let stretched = t.state();
    let _ = t.ed.undo();
    assert_eq!(t.state(), start);
    let _ = t.ed.redo();
    assert_eq!(t.state(), stretched);
    let _ = t.ed.undo();

    // 50% of 3 rows is 1.5, which a canvas truncates to 1. Each pixel's
    // centre maps back onto a corner between source pixels and takes the
    // pixel before it in each direction, as jspaint's do.
    let _ = t.ed.stretch_skew(s(50, 50, 0, 0));
    assert_eq!(t.size(), (2, 1));
    assert_eq!((t.px(0, 0), t.px(1, 0)), (nb(0, 0), nb(2, 0)));
    let _ = t.ed.undo();

    let _ = t.ed.stretch_skew(s(100, 100, 45, 0));
    assert_eq!(t.last_step(), "Skew");
    assert_eq!(t.size(), (7, 3), "4 + 3 tan 45 wide");
    // Row y slants right by its centre's height, y + 1/2, which puts each
    // centre on an edge between source pixels: it takes the one before.
    assert_eq!((t.px(0, 0), t.px(1, 0), t.px(5, 0), t.px(2, 2)), (GREEN, nb(0, 0), GREEN, GREEN));
    assert_eq!(t.px(3, 2), nb(0, 2));
    let _ = t.ed.undo();
    let _ = t.ed.stretch_skew(s(200, 100, 0, -20));
    assert_eq!(t.last_step(), "Stretch and Skew");
    let _ = t.ed.undo();
    assert_eq!(t.state(), start);

    let steps = t.steps();
    let _ = t.ed.stretch_skew(StretchSkew::default());
    assert_eq!(t.ed.stretch_skew_size(s(100, 100, 90, 0)), None, "a right-angle skew has no size");
    let _ = t.ed.stretch_skew(s(100, 100, 90, 0));
    assert_eq!(t.steps(), steps, "neither makes a step");

    // The selection stretches about its centre and floats on.
    let mut t = T::on(numbered(30, 20));
    t.tool(ToolId::Select);
    t.drag(&[(10, 10), (13, 11)]);
    let _ = t.ed.stretch_skew(s(200, 300, 0, 0));
    assert_eq!(t.last_step(), "Stretch (Selection)");
    assert!(t.soft());
    assert_eq!(t.floating(), Some(Rect::new(8, 8, 8, 6)));
    assert_eq!((t.shown(8, 8), t.shown(15, 13)), (nb(10, 10), nb(13, 11)));
}

/// PLAN's resampling choice: a smooth method averages what nearest
/// neighbour skips, on the picture and on a selection, undoes and redoes
/// exactly, makes no step at 100%, and gives way to nearest neighbour in
/// black-and-white mode.
#[test]
fn stretch_with_a_smooth_method() {
    let half = |method| StretchSkew { stretch_x: 50, stretch_y: 50, method, ..StretchSkew::default() };
    let stripes = || {
        let mut doc = Document::new(8, 8, WHITE);
        for i in 0..64 {
            if i % 2 == 1 {
                doc.put(i % 8, i / 8, BLACK);
            }
        }
        T::on(doc)
    };
    const GREY: u32 = 0xFF80_8080;
    let mut t = stripes();
    let start = t.state();
    let _ = t.ed.stretch_skew(half(Resampling::Box));
    assert_eq!((t.last_step(), t.state()), ("Stretch", (4, 4, vec![GREY; 16])));
    let _ = t.ed.undo();
    assert_eq!(t.state(), start);
    let _ = t.ed.redo();
    assert_eq!(t.state(), (4, 4, vec![GREY; 16]));
    let steps = t.steps();
    let _ = t.ed.stretch_skew(StretchSkew { method: Resampling::Mitchell, ..StretchSkew::default() });
    assert_eq!(t.steps(), steps, "100% by any method changes nothing");

    let mut t = stripes();
    t.tool(ToolId::Select);
    t.drag(&[(2, 2), (5, 5)]);
    let _ = t.ed.stretch_skew(half(Resampling::Box));
    assert_eq!((t.last_step(), t.floating()), ("Stretch (Selection)", Some(Rect::new(3, 3, 2, 2))));
    assert_eq!((t.shown(3, 3), t.shown(4, 4), t.shown(1, 0)), (GREY, GREY, BLACK));

    let mut t = stripes();
    let _ = t.ed.set_attributes(Attributes { monochrome: true, ..t.ed.attributes() });
    let _ = t.ed.stretch_skew(half(Resampling::Box));
    assert!(t.pixels().iter().all(|&p| p == WHITE || p == BLACK));
}

/// jspaint-map 2.1 Image > Invert Colors: red, green and blue inverted,
/// alpha kept, transparent pixels left as they are; on a selection, the
/// selection alone as a soft step.
#[test]
fn invert_colors() {
    let mut doc = numbered(6, 4);
    doc.put(0, 0, 0x8012_3456);
    doc.put(1, 0, 0);
    let mut t = T::on(doc);
    let start = t.state();
    let _ = t.ed.invert_colors();
    assert_eq!(t.last_step(), "Invert Colors");
    assert_eq!((t.px(0, 0), t.px(1, 0), t.px(2, 0)), (0x80ED_CBA9, 0, nb(2, 0) ^ 0x00FF_FFFF));
    let inverted = t.state();
    let _ = t.ed.undo();
    assert_eq!(t.state(), start);
    let _ = t.ed.redo();
    assert_eq!(t.state(), inverted);
    let _ = t.ed.undo();

    t.tool(ToolId::Select);
    t.drag(&[(2, 1), (3, 2)]);
    let lifted = t.state();
    let _ = t.ed.invert_colors();
    assert_eq!(t.last_step(), "Invert Colors (Selection)");
    assert!(t.soft());
    assert_eq!(t.state(), lifted);
    assert_eq!((t.shown(2, 1), t.shown(4, 1)), (nb(2, 1) ^ 0x00FF_FFFF, nb(4, 1)));
}

/// jspaint-map 2.1 Image > Clear Image: a floating selection is put down
/// first ("Deselect"), then the whole picture takes the background colour,
/// or transparency in a transparent document, as "Clear Image".
#[test]
fn clear_image() {
    let mut t = T::on(numbered(10, 8));
    t.colors(BLACK, GREEN, None);
    let start = t.state();
    t.tool(ToolId::Select);
    t.drag(&[(1, 1), (3, 3)]);
    t.drag(&[(2, 2), (6, 4)]);
    let _ = t.ed.clear_image();
    assert_eq!(t.last_step(), "Clear Image");
    assert!(!t.ed.has_selection());
    assert!(t.pixels().iter().all(|&p| p == GREEN));
    let _ = t.ed.undo();
    assert_eq!(t.history_names(), ["New", "Select", "Move Selection", "Deselect"]);
    assert_eq!(t.px(5, 3), nb(1, 1), "the selection was put down where it floated");
    let _ = t.ed.undo();
    assert_eq!(t.state(), start);

    let _ = t.ed.set_transparent(true);
    let _ = t.ed.clear_image();
    assert!(t.pixels().iter().all(|&p| p == 0));
}

impl T {
    /// The names of the steps from the root to the current one.
    fn history_names(&self) -> Vec<String> {
        let h = self.ed.history();
        let mut out = Vec::new();
        let mut at = Some(h.current());
        while let Some(id) = at {
            out.push(h.name(id).to_string());
            at = h.parent(id);
        }
        out.reverse();
        out
    }
}

/// jspaint-map 2.1 Image > Attributes: a new size crops or extends the
/// picture at the right and bottom in the background colour ("Resize
/// Canvas"), undone to the same bytes; Transparent and Opaque; turning
/// Opaque with translucent pixels draws them over the background colour
/// ("Make Opaque").
#[test]
fn attributes_size_and_transparency() {
    let mut t = T::on(numbered(6, 4));
    t.colors(BLACK, GREEN, None);
    let start = t.state();
    let a = t.ed.attributes();
    assert_eq!((a.width, a.height, a.monochrome, a.transparent), (6, 4, false, false));

    let r = t.ed.set_attributes(Attributes { width: 8, height: 3, ..a });
    assert!(r.view_changed);
    assert_eq!(t.last_step(), "Resize Canvas");
    assert_eq!(t.size(), (8, 3));
    assert_eq!((t.px(5, 2), t.px(6, 0), t.px(7, 2)), (nb(5, 2), GREEN, GREEN));
    let _ = t.ed.undo();
    assert_eq!(t.state(), start);
    let steps = t.steps();
    let _ = t.ed.set_attributes(a);
    assert_eq!(t.steps(), steps, "the same attributes change nothing");

    let _ = t.ed.set_attributes(Attributes { transparent: true, width: 7, ..a });
    assert!(t.ed.is_transparent() && t.ed.attributes().transparent);
    assert_eq!(t.px(6, 0), 0, "a transparent document grows transparent");
    let _ = t.ed.set_attributes(Attributes { transparent: false, width: 7, ..a });
    assert_eq!(t.last_step(), "Make Opaque");
    assert_eq!(t.px(6, 0), GREEN, "transparent pixels take the background colour");
    assert_eq!(t.px(0, 0), nb(0, 0));
}

/// jspaint-map 2.1 Image > Attributes, Black and white: the palette turns
/// to dithers of black and white (of the picture's two colours when it
/// has exactly two), the colours to the palette's first of each row; a
/// picture of more colours goes through the threshold dialog, whose
/// "Make Monochrome" step a moving slider updates in place and Cancel
/// undoes. Invert Colors swaps the two colours.
#[test]
fn black_and_white_mode() {
    let mut t = T::on(numbered(6, 4));
    t.colors(RED, BLUE, Some(GREEN));
    let start = t.state();
    let a = t.ed.attributes();
    let r = t.ed.set_attributes(Attributes { monochrome: true, ..a });
    assert!(r.chrome);
    assert!(t.ed.is_monochrome() && t.ed.attributes().monochrome);
    assert_eq!(t.ed.colors(), Colors::solid(BLACK, WHITE, None));
    assert_eq!(t.ed.palette().len(), 28);
    assert!(matches!(t.ed.palette()[1], Swatch::Pattern(_)), "the dithers");
    assert!(t.ed.needs_monochrome_conversion());
    assert_eq!(t.state(), start, "the picture waits for the dialog");

    let _ = t.ed.make_monochrome(0.5);
    assert_eq!(t.last_step(), "Make Monochrome");
    assert!(t.pixels().iter().all(|&p| p == BLACK || p == WHITE));
    let steps = t.steps();
    let _ = t.ed.make_monochrome(0.0);
    assert_eq!(t.steps(), steps, "the slider updates the same step");
    assert!(t.pixels().iter().all(|&p| p == WHITE), "every mean is above 0");
    let _ = t.ed.end_make_monochrome(false);
    assert_eq!(t.state(), start, "Cancel undoes it");

    let _ = t.ed.make_monochrome(0.5);
    let _ = t.ed.end_make_monochrome(true);
    let two = t.state();
    assert!(!t.ed.needs_monochrome_conversion());
    let _ = t.ed.invert_colors();
    let swapped: Vec<u32> = two.2.iter().map(|&p| if p == BLACK { WHITE } else { BLACK }).collect();
    assert_eq!(t.pixels(), swapped, "black and white swap");

    // Leaving the mode brings the colour palette back.
    let _ = t.ed.set_attributes(Attributes { monochrome: false, ..t.ed.attributes() });
    assert_eq!(t.ed.palette_colors(), paint_core::editor::DEFAULT_PALETTE.to_vec());
    let _ = t.ed.invert_colors();
    assert_eq!(t.pixels(), two.2, "inverting is plain again");
}

/// jspaint-map 2.4 Edit > Copy and Cut: Copy gives the selection as shown;
/// Cut gives the same and removes the selection as the step "Cut", its
/// hole left; undo puts the picture back.
#[test]
fn copy_and_cut() {
    let mut t = T::on(numbered(12, 8));
    t.colors(BLACK, GREEN, None);
    let start = t.state();
    assert_eq!(t.ed.copy_selection(), None);
    t.tool(ToolId::Select);
    t.drag(&[(2, 1), (4, 2)]);
    let copy = t.ed.copy_selection().unwrap();
    assert_eq!((copy.width, copy.height), (3, 2));
    assert_eq!(copy.pixels, vec![nb(2, 1), nb(3, 1), nb(4, 1), nb(2, 2), nb(3, 2), nb(4, 2)]);
    let (cut, _) = t.ed.cut();
    assert_eq!(cut, Some(copy));
    assert_eq!(t.last_step(), "Cut");
    assert!(!t.ed.has_selection());
    assert_eq!(t.px(3, 1), GREEN, "the hole stays");
    let _ = t.ed.undo();
    assert_eq!(t.state(), start);

    // Drawn transparent, the background colour copies as transparent.
    let mut t = T::new(6, 6);
    t.colors(BLACK, WHITE, None);
    t.options(|o| o.draw_opaque = false);
    t.tool(ToolId::Select);
    t.drag(&[(0, 0), (1, 1)]);
    assert_eq!(t.ed.copy_selection().unwrap().pixels, vec![0; 4]);
}

/// jspaint-map 2.6 the colour box: a left click chooses the primary
/// colour and the swatch Edit Colors changes, a right click the
/// secondary, Ctrl the ternary; Edit Colors' OK changes that swatch and
/// colour; Get Colors replaces the palette.
#[test]
fn palette_and_edit_colors() {
    let mut t = T::new(10, 10);
    let pal = paint_core::editor::DEFAULT_PALETTE;
    let r = t.ed.pick_swatch(16, Button::Left, false);
    assert!(r.chrome);
    assert_eq!(t.ed.colors().primary, Swatch::Color(pal[16]));
    assert_eq!(t.ed.edited_swatch(), 16);
    let _ = t.ed.pick_swatch(3, Button::Right, false);
    assert_eq!(t.ed.colors().secondary, Swatch::Color(pal[3]));
    assert_eq!(t.ed.edited_swatch(), 16, "a right click does not choose the swatch to edit");
    let _ = t.ed.pick_swatch(5, Button::Left, true);
    assert_eq!(t.ed.colors().ternary, Some(Swatch::Color(pal[5])));
    assert_eq!(t.ed.colors().primary, Swatch::Color(pal[16]));
    assert_eq!(t.ed.edited_swatch(), 5, "Ctrl with the left button chooses it, as in jspaint");

    let _ = t.ed.edit_color(t.ed.edited_swatch(), ColorSlot::Primary, 0xFF12_3456);
    assert_eq!(t.ed.palette()[5], Swatch::Color(0xFF12_3456));
    assert_eq!(t.ed.colors().primary, Swatch::Color(0xFF12_3456));
    t.click(3, 3);
    assert_eq!(t.px(3, 3), 0xFF12_3456, "the pencil draws with it");

    let r = t.ed.set_palette(vec![RED, GREEN, BLUE]);
    assert!(r.chrome);
    assert_eq!(t.ed.palette_colors(), vec![RED, GREEN, BLUE]);
    assert_eq!(t.ed.edited_swatch(), 0);
    let steps = t.steps();
    let _ = t.ed.pick_swatch(3, Button::Left, false);
    assert_eq!(t.steps(), steps);
    assert_eq!(t.ed.edited_swatch(), 0, "past the palette, nothing");
}

/// jspaint's Edit Colors in black-and-white mode: changing a base colour
/// (the first swatch of a row) makes the dithers again from it, recolours
/// a picture of the two old colours ("Recolor"), and resets the colours.
#[test]
fn black_and_white_base_colours() {
    let mut t = T::new(6, 6);
    t.click(1, 1);
    let start = t.state();
    let _ = t.ed.set_attributes(Attributes { monochrome: true, ..t.ed.attributes() });
    assert!(!t.ed.needs_monochrome_conversion(), "black and white already");
    let _ = t.ed.edit_color(14, ColorSlot::Primary, 0xFFFF_FF80);
    assert_eq!(t.last_step(), "Recolor");
    assert_eq!((t.px(1, 1), t.px(2, 2)), (BLACK, 0xFFFF_FF80));
    assert_eq!(t.ed.palette()[14], Swatch::Color(0xFFFF_FF80));
    assert_eq!(t.ed.colors(), Colors::solid(BLACK, 0xFFFF_FF80, None));
    assert!(matches!(t.ed.palette()[20], Swatch::Pattern(p) if p.at(0, 0) == 0xFFFF_FF80 || p.at(0, 0) == BLACK));
    let _ = t.ed.undo();
    assert_eq!(t.state(), start);
}

/// File > New and Open, Save: the new picture replaces the old with a
/// fresh history whose start is the saved state; whatever was pending goes
/// unwritten; any step away from the saved state, not one back to it,
/// marks the picture modified.
#[test]
fn new_open_and_the_saved_state() {
    let mut t = T::new(20, 10);
    assert!(!t.ed.is_modified());
    t.click(2, 2);
    assert!(t.ed.is_modified());
    let _ = t.ed.undo();
    assert!(!t.ed.is_modified(), "back at the saved state");
    t.click(3, 3);
    t.ed.mark_saved();
    assert!(!t.ed.is_modified());
    t.click(4, 4);
    let _ = t.ed.undo();
    assert!(!t.ed.is_modified());
    let _ = t.ed.undo();
    assert!(t.ed.is_modified(), "before the save");
    let _ = t.ed.redo();

    t.tool(ToolId::Text);
    t.drag(&[(5, 1), (15, 8)]);
    let _ = t.ed.text_input("a");
    assert!(t.ed.is_modified(), "typed text no step holds yet");

    t.colors(RED, GREEN, Some(BLUE));
    let r = t.ed.replace_document(numbered(7, 5), true);
    assert!(r.view_changed && r.redraw_all && r.chrome);
    assert_eq!(t.state(), (7, 5, numbered(7, 5).pixels().to_vec()), "the text box went unwritten");
    assert!(!t.ed.history().can_undo() && !t.ed.history().can_redo());
    assert_eq!(t.last_step(), "New");
    assert!(!t.ed.is_modified());
    assert!(t.ed.is_transparent());
    assert_eq!(t.ed.colors(), Colors::solid(BLACK, WHITE, None));
    assert!(!t.box_open(), "the text box is gone");

    t.tool(ToolId::Select);
    t.drag(&[(1, 1), (3, 3)]);
    let _ = t.ed.replace_document(numbered(4, 4), false);
    assert!(!t.ed.has_selection(), "the selection went unwritten");
    assert_eq!(t.pixels(), numbered(4, 4).pixels());
}

/// jspaint's own Flip/Rotate and Stretch/Skew, read back from its canvas
/// in Chromium by tools/jspaint-oracle (block 3) on numbered pictures
/// with a green background colour: the same size, and the same pixel
/// wherever jspaint's is a source pixel or the background. Chromium
/// antialiases the edges of a turned or skewed image, which the data marks
/// `**`; this editor keeps them hard, so there it gives a source pixel or
/// the background, never a blend.
///
/// Chromium draws the canvas on the GPU, which samples a texture at
/// coordinates rounded to a fraction of a texel and, beside an antialiased
/// edge, away from the pixel's centre: where a turned pixel's centre lies
/// within that rounding of an edge between source pixels, or the pixel
/// borders the image's edge, jspaint can show the neighbouring source
/// pixel. Such a neighbour is let through, a few in a thousand at most;
/// any other difference fails.
#[test]
fn transforms_match_jspaint() {
    let token = |p: u32| {
        if p == GREEN || p == 0 {
            "--".to_string()
        } else {
            assert_eq!(p & 0xFFFF_0000, 0xFF80_0000, "a source pixel: {p:08X}");
            let d = |v: u32| char::from_digit(v, 36).unwrap();
            format!("{}{}", d(p & 0xFF), d(p >> 8 & 0xFF))
        }
    };
    let (mut compared, mut edges, mut wrong, mut near) = (0, 0, Vec::new(), Vec::new());
    let source = |t: &str| {
        let d = |c: char| c.to_digit(36).map(|v| v as i32);
        let mut c = t.chars();
        d(c.next().unwrap()).zip(d(c.next().unwrap()))
    };
    for line in include_str!("jspaint_transforms.txt").lines() {
        let f: Vec<&str> = line.split(' ').collect();
        let (w, h): (u32, u32) = (f[1].parse().unwrap(), f[2].parse().unwrap());
        let mut t = T::on(numbered(w, h));
        t.colors(BLACK, GREEN, None);
        let n = |i: usize| f[i].parse::<i32>().unwrap();
        let rest = match f[0] {
            "flip_horizontal" => {
                let _ = t.ed.flip_rotate(FlipRotate::FlipHorizontal);
                3
            }
            "flip_vertical" => {
                let _ = t.ed.flip_rotate(FlipRotate::FlipVertical);
                3
            }
            "rotate" | "rotate_transparent" => {
                let _ = t.ed.set_transparent(f[0] == "rotate_transparent");
                let _ = t.ed.flip_rotate(FlipRotate::RotateDegrees(f64::from(n(3))));
                4
            }
            "stretch" => {
                let s = StretchSkew {
                    stretch_x: n(3) as u32,
                    stretch_y: n(4) as u32,
                    skew_x: n(5),
                    skew_y: n(6),
                    ..StretchSkew::default()
                };
                let _ = t.ed.stretch_skew(s);
                7
            }
            other => panic!("unknown case {other}"),
        };
        let case = f[..rest].join(" ");
        let (size, want) = (f[rest], f[rest + 1]);
        assert_eq!(format!("{}x{}", t.size().0, t.size().1), size, "{case}");
        let ours = t.pixels();
        assert_eq!(want.len(), 2 * ours.len(), "{case}");
        for (i, (&p, want)) in ours.iter().zip(want.as_bytes().chunks(2)).enumerate() {
            let (got, want) = (token(p), std::str::from_utf8(want).unwrap());
            if want == "**" {
                edges += 1;
            } else {
                compared += 1;
                if got != want {
                    let line =
                        format!("{case} ({}, {}): {got}, jspaint {want}", i as u32 % t.size().0, i as u32 / t.size().0);
                    match source(&got).zip(source(want)) {
                        Some(((gx, gy), (wx, wy))) if (gx - wx).abs() <= 1 && (gy - wy).abs() <= 1 => near.push(line),
                        _ => wrong.push(line),
                    }
                }
            }
        }
    }
    let report = format!("{}\nneighbours:\n{}", wrong.join("\n"), near.join("\n"));
    assert!(wrong.is_empty(), "{} of {compared} pixels differ:\n{report}", wrong.len());
    assert!(near.len() * 200 <= compared, "{} of {compared} pixels show a neighbour:\n{report}", near.len());
    assert!(compared > 4 * edges, "{compared} pixels compared, {edges} antialiased edge pixels skipped");
}
