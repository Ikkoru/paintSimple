//! The Text tool: a box dragged out on the image, typed into, and written
//! into the document when put down.
//!
//! Behaviour follows jspaint (MIT; see `THIRD-PARTY-NOTICES.md`): the drag
//! that makes a box and the click that makes none (`src/tools.js`, the
//! `selectBox` tools), the box's minimum size, its growing downwards as
//! the text fills it, and its moving and resizing
//! (`src/OnCanvasTextBox.js`, `src/Handles.js`), Esc putting it down
//! (`src/app.js`), and the two history steps that put it down
//! (`meld_textbox_into_canvas` in `src/functions.js`): a soft "Text" step
//! that remembers the open box, which undo and redo pass over, then
//! "Finish Text" with the pixels.
//!
//! Glyphs and their advances come from the app through [`TextRenderer`]
//! (GDI there). Lines are broken here from those advances, and the
//! renderer draws each character at the x the layout gave it, so the
//! caret, clicks and glyphs agree whatever the font does.
//!
//! Vertical text (jspaint's `writing-mode: vertical-rl`) is the same
//! layout turned a quarter clockwise: lines run down, and follow each
//! other from the box's right edge to its left. Layout, caret positions
//! and drawing all work along the line and across the lines, and only
//! [`TextBox::to_line`], [`turned`] and [`marks`] turn them.

use super::{
    Button, Cursor, Editor, Handle, HandleKind, Key, Layer, Mark, MarkStyle, Mods, Pointer, Press, Response, ToolId,
    View,
};
use crate::Rect;
use crate::paint::{self, Swatch};
use crate::render::handle_rects;

/// A font as the Fonts toolbar sets it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Font {
    pub family: String,
    /// Size in points; the renderer converts at 96 pixels per inch, the
    /// image's own resolution.
    pub size_pt: u32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    /// Lines run downwards, from right to left across the box: East Asian
    /// characters upright, the others turned a quarter clockwise.
    pub vertical: bool,
    /// Grayscale antialiasing; off, glyphs are aliased as in classic
    /// Paint. Never ClearType, whose colour fringes would be painted into
    /// the image.
    pub antialias: bool,
}

impl Default for Font {
    fn default() -> Self {
        Self {
            family: "Arial".into(),
            size_pt: 12,
            bold: false,
            italic: false,
            underline: false,
            vertical: false,
            antialias: false,
        }
    }
}

impl Font {
    /// The em in image pixels: the size in points at 96 pixels per inch,
    /// rounded as GDI's `MulDiv` rounds.
    pub fn size_px(&self) -> i32 {
        (self.size_pt.min(4096) as i32 * 96 + 36) / 72
    }
}

/// Text drawn by a [`TextRenderer`]: per-pixel coverage, 0 to 255, of a
/// `w` x `h` box, row after row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextImage {
    pub w: u32,
    pub h: u32,
    pub coverage: Vec<u8>,
}

/// One laid-out line for [`TextRenderer::render`].
#[derive(Clone, Copy, Debug)]
pub struct TextRun<'a> {
    pub text: &'a str,
    /// The top of the line, in pixels from the top of the image drawn.
    pub y: i32,
    /// Where each character of `text` starts, and after the last one
    /// where it ends: one entry more than `text` has characters.
    pub xs: &'a [i32],
}

/// Measures and draws text for the text tool; the app's implementation
/// uses GDI. All of it is in lines running right and following each other
/// downwards: for a vertical font the editor turns the image a quarter
/// clockwise, so the renderer draws the characters that stand upright in
/// vertical text lying on their backs, a quarter anticlockwise.
pub trait TextRenderer: Send {
    /// How far apart lines of `font` are, in pixels; also the caret's
    /// height.
    fn line_height(&mut self, font: &Font) -> i32;

    /// Clears `out` and fills it with where each character of `text`
    /// ends when the text is drawn from x = 0: one entry per character,
    /// in pixels.
    fn advances(&mut self, font: &Font, text: &str, out: &mut Vec<i32>);

    /// Draws `runs` in `font` into a `w` x `h` coverage image, each
    /// character starting at its entry in the run's `xs`.
    fn render(&mut self, font: &Font, runs: &[TextRun<'_>], w: u32, h: u32) -> TextImage;
}

/// How far outside the box, in screen pixels at a UI scale of 1, a press
/// still takes its frame to move it (jspaint's `.textbox::before`).
const FRAME_GRAB: i32 = 10;

/// How far past its square, in screen pixels at a UI scale of 1, a press
/// still takes a handle.
const HANDLE_GRAB: i32 = 3;

/// A line of the box's text as laid out: each character boundary, as a
/// byte offset into the text and as pixels along the line from its start.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Line {
    /// From the line's first character to past its last; a `'\n'` ending
    /// the line is not part of it.
    offs: Vec<usize>,
    xs: Vec<i32>,
    /// The line wraps onto the next one: no `'\n'` between them, so the
    /// offset at its end is also where the next one starts.
    soft: bool,
}

impl Line {
    fn start(&self) -> usize {
        self.offs[0]
    }

    fn end(&self) -> usize {
        *self.offs.last().expect("a line has at least one boundary")
    }
}

/// Whether `c` belongs to the East Asian scripts, their punctuation and
/// the full-width forms: such a character stands upright in vertical text
/// (Unicode's `Vertical_Orientation`) and a line may end beside it.
pub fn east_asian(c: char) -> bool {
    matches!(u32::from(c),
        0x1100..=0x11FF
        | 0x2E80..=0xA4CF
        | 0xA960..=0xA97F
        | 0xAC00..=0xD7FF
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF01..=0xFF60
        | 0xFFE0..=0xFFE7
        | 0x1F200..=0x1F2FF
        | 0x20000..=0x3FFFF)
}

/// Whether a line may end between `a` and `b`: after a space, and beside
/// an East Asian character, except before punctuation that closes and
/// after a bracket that opens.
fn may_break(a: char, b: char) -> bool {
    const CLOSING: &str = "、。，．：；！？）］｝」』】〕〉》〗〙〛・々ゝゞヽヾ!?,.:;)]}";
    const OPENING: &str = "（［｛「『【〔〈《〖〘〚([{";
    a == ' ' || ((east_asian(a) || east_asian(b)) && !CLOSING.contains(b) && !OPENING.contains(a))
}

/// Breaks `text` into lines no wider than `width`, as a textarea wraps:
/// at the last place that fits where [`may_break`] allows it, with the
/// spaces that follow hanging past the edge; inside a word only when the
/// word alone is wider than the box. Every paragraph makes at least one
/// line.
fn layout(renderer: &mut dyn TextRenderer, font: &Font, text: &str, width: i32, adv: &mut Vec<i32>) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut base = 0;
    for para in text.split('\n') {
        renderer.advances(font, para, adv);
        let chars: Vec<(usize, char)> = para.char_indices().collect();
        let n = chars.len();
        let last = adv.last().copied().unwrap_or(0);
        adv.resize(n, last);
        let x = |i: usize| if i == 0 { 0 } else { adv[i - 1] };
        let off = |i: usize| base + chars.get(i).map_or(para.len(), |c| c.0);
        let mut s = 0;
        loop {
            let x0 = x(s);
            let mut e = s;
            while e < n && x(e + 1) - x0 <= width {
                e += 1;
            }
            if e < n {
                if chars[e].1 == ' ' {
                    while e < n && chars[e].1 == ' ' {
                        e += 1;
                    }
                } else if let Some(k) = (s + 1..=e).rev().find(|&k| may_break(chars[k - 1].1, chars[k].1)) {
                    e = k;
                } else {
                    e = e.max(s + 1);
                }
            }
            lines.push(Line {
                offs: (s..=e).map(off).collect(),
                xs: (s..=e).map(|i| x(i) - x0).collect(),
                soft: e < n,
            });
            if e >= n {
                break;
            }
            s = e;
        }
        base += para.len() + 1;
    }
    lines
}

/// The open text box.
#[derive(Clone, Debug)]
struct TextBox {
    /// In image pixels; it may reach past the image, which keeps only
    /// what lies on it.
    rect: Rect,
    text: String,
    /// Byte offset of the caret in `text`.
    caret: usize,
    /// The caret shows at the end of a line that wraps, rather than at
    /// the start of the next line, where the same offset also is.
    at_line_end: bool,
    /// The x that Up and Down keep while they repeat.
    goal_x: Option<i32>,
    lines: Vec<Line>,
    line_h: i32,
}

impl TextBox {
    fn new(rect: Rect, text: String) -> Self {
        let caret = text.len();
        Self { rect, text, caret, at_line_end: false, goal_x: None, lines: Vec::new(), line_h: 1 }
    }

    /// The line the caret shows on.
    fn caret_line(&self) -> usize {
        let i = self.caret;
        self.lines
            .iter()
            .position(|l| i < l.end() || (i == l.end() && (!l.soft || self.at_line_end)))
            .unwrap_or(self.lines.len().saturating_sub(1))
    }

    /// The caret's place: along its line, and its line's top across the
    /// lines.
    fn caret_xy(&self) -> (i32, i32) {
        let k = self.caret_line();
        let x = self.lines.get(k).and_then(|l| l.offs.iter().position(|&o| o == self.caret).map(|j| l.xs[j]));
        (x.unwrap_or(0), k as i32 * self.line_h)
    }

    /// The image pixels the caret covers: one wide and a line high, or
    /// lying down in vertical text. Spaces hanging past the edge leave it
    /// at the box's last column (vertical: its last row).
    fn caret_rect(&self, vertical: bool) -> Rect {
        let (f, (cx, cy)) = (self.rect, self.caret_xy());
        if vertical {
            Rect::new(f.right() - cy - self.line_h, f.y + cx.clamp(0, f.h - 1), self.line_h, 1)
        } else {
            Rect::new(f.x + cx.clamp(0, f.w - 1), f.y + cy, 1, self.line_h)
        }
    }

    /// Image point `p` as pixels along the lines from their start and
    /// across them from the first line's top.
    fn to_line(&self, p: Pointer, vertical: bool) -> (i32, i32) {
        match vertical {
            false => (p.x - self.rect.x, p.y - self.rect.y),
            true => (p.y - self.rect.y, self.rect.right() - 1 - p.x),
        }
    }

    /// The line at `y` pixels across the lines, clamped to the lines.
    fn line_at(&self, y: i32) -> usize {
        y.div_euclid(self.line_h).clamp(0, self.lines.len() as i32 - 1) as usize
    }

    /// The caret position on line `k` nearest `x2 / 2` pixels from its
    /// start (doubled, so a pixel's centre is exact); at the end of
    /// a line that wraps, the caret stays on that line.
    fn index_at(&self, k: usize, x2: i32) -> (usize, bool) {
        let l = &self.lines[k];
        let mut best = 0;
        for j in 1..l.xs.len() {
            if (2 * l.xs[j] - x2).abs() < (2 * l.xs[best] - x2).abs() {
                best = j;
            }
        }
        (l.offs[best], l.soft && best == l.offs.len() - 1)
    }

    fn set_caret(&mut self, (caret, at_line_end): (usize, bool)) {
        self.caret = caret;
        self.at_line_end = at_line_end;
    }

    /// Puts the caret at the character boundary nearest image point `p`.
    fn place_caret(&mut self, p: Pointer, vertical: bool) {
        if self.lines.is_empty() {
            return;
        }
        let (along, across) = self.to_line(p, vertical);
        let k = self.line_at(across);
        let at = self.index_at(k, 2 * along + 1);
        self.set_caret(at);
        self.goal_x = None;
    }
}

fn prev_char(t: &str, i: usize) -> usize {
    t[..i].char_indices().next_back().map_or(0, |(k, _)| k)
}

fn next_char(t: &str, i: usize) -> usize {
    t[i..].chars().next().map_or(i, |c| i + c.len_utf8())
}

/// Ctrl+Right: past the rest of the word and the spaces after it, stopping
/// at a line break.
fn word_right(t: &str, i: usize) -> usize {
    let mut spaces = false;
    for (k, c) in t[i..].char_indices() {
        match c {
            '\n' if k == 0 => return i + 1,
            '\n' => return i + k,
            ' ' => spaces = true,
            _ if spaces => return i + k,
            _ => {}
        }
    }
    t.len()
}

/// Ctrl+Left: back over spaces, then to the start of the word before them,
/// stopping at a line break.
fn word_left(t: &str, i: usize) -> usize {
    let mut word = false;
    for (k, c) in t[..i].char_indices().rev() {
        match c {
            '\n' if k + 1 == i => return k,
            '\n' => return k + 1,
            ' ' if word => return k + 1,
            ' ' => {}
            _ => word = true,
        }
    }
    0
}

/// `fg` drawn with coverage `c` over `bg`: source-over in straight alpha
/// (`paint::blend`). Full coverage writes `fg` as it is, as every tool
/// writes its colour, unless `blend` (Blend Transparency).
fn over(fg: u32, bg: u32, c: u8, blend: bool) -> u32 {
    match c {
        0 => bg,
        255 if !blend => fg,
        _ => {
            let sa = ((fg >> 24) * c as u32 + 127) / 255;
            paint::blend((fg & 0x00FF_FFFF) | sa << 24, bg)
        }
    }
}

/// A press on the box or the tool's drag in progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drag {
    /// Dragging out a new box from `start`; the rectangle shows once the
    /// pointer has moved.
    Create {
        start: (i32, i32),
        rect: Rect,
        moved: bool,
    },
    /// The frame, held `grab` from the box's top-left.
    Move {
        grab: (i32, i32),
        from: Rect,
    },
    Resize {
        handle: Handle,
        from: Rect,
    },
    /// Pressed in the text: the caret follows the pointer.
    Caret,
}

pub(crate) struct State {
    renderer: Box<dyn TextRenderer>,
    font: Font,
    open: Option<TextBox>,
    drag: Option<Drag>,
    /// The open box's glyphs at its size, kept while only its colours or
    /// place change.
    glyphs: TextImage,
    layer: Layer,
    /// The renderer's advances, reused between layouts.
    advances: Vec<i32>,
}

impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("State")
            .field("font", &self.font)
            .field("open", &self.open)
            .field("drag", &self.drag)
            .finish_non_exhaustive()
    }
}

impl State {
    pub(crate) fn new(renderer: Box<dyn TextRenderer>) -> Self {
        Self {
            renderer,
            font: Font::default(),
            open: None,
            drag: None,
            glyphs: TextImage::default(),
            layer: Layer::default(),
            advances: Vec::new(),
        }
    }

    /// The text box's contents as shown over the document.
    pub(crate) fn layer(&self) -> &Layer {
        &self.layer
    }
}

impl Editor {
    /// Whether a text box is open: keys such as Ctrl+A are its own then.
    pub fn has_text_box(&self) -> bool {
        self.text.open.is_some()
    }

    /// The open text box's caret and the box, in image pixels: where an
    /// input method composes.
    pub fn text_caret(&self) -> Option<(Rect, Rect)> {
        self.text.open.as_ref().map(|b| (b.caret_rect(self.text.font.vertical), b.rect))
    }

    /// The text tool's font, for the Fonts toolbar.
    pub fn font(&self) -> &Font {
        &self.text.font
    }

    /// Sets the text tool's font; an open box lays its text out again in
    /// it, growing as it needs.
    pub fn set_font(&mut self, font: Font) -> Response {
        let mut r = Response { chrome: true, ..Default::default() };
        if font != self.text.font {
            self.text.font = font;
            if self.text.open.is_some() {
                refresh(self, &mut r);
                r.status = true;
            }
        }
        self.finish(r)
    }
}

/// What an undo step remembers of the text box: the box itself where one
/// was open, with what jspaint restores along with it (font, colours,
/// Draw Opaque).
#[derive(Clone, Debug, Default)]
pub(crate) struct Snapshot {
    open: Option<Saved>,
}

#[derive(Clone, Debug)]
struct Saved {
    rect: Rect,
    text: String,
    font: Font,
    primary: Swatch,
    secondary: Swatch,
    opaque: bool,
}

/// Lays the open box's text out at its width and grows the box to fit:
/// at least three ems wide and as tall as its lines (jspaint's
/// `auto_size`; it never shrinks to the text). Vertical, its height is
/// what the lines run along, and it grows to the left.
fn fit(st: &mut State) {
    let State { renderer, font, open, advances, .. } = st;
    let Some(b) = open else { return };
    let along = if font.vertical { &mut b.rect.h } else { &mut b.rect.w };
    *along = (*along).max(3 * font.size_px()).max(1);
    b.line_h = renderer.line_height(font).max(1);
    b.lines = layout(renderer.as_mut(), font, &b.text, *along, advances);
    let across = b.lines.len() as i32 * b.line_h;
    if font.vertical {
        let grow = (across - b.rect.w).max(0);
        b.rect = Rect::new(b.rect.x - grow, b.rect.y, b.rect.w + grow, b.rect.h);
    } else {
        b.rect.h = b.rect.h.max(across);
    }
}

/// `img` turned a quarter clockwise: its left edge becomes the top.
fn turned(img: &TextImage) -> TextImage {
    let (w, h) = (img.h, img.w);
    let mut coverage = Vec::with_capacity(img.coverage.len());
    for y in 0..h {
        coverage.extend((0..w).map(|x| img.coverage[((w - 1 - x) * img.w + y) as usize]));
    }
    TextImage { w, h, coverage }
}

/// Draws the open box's glyphs at its size.
fn draw_glyphs(st: &mut State) {
    let State { renderer, font, open, glyphs, .. } = st;
    let Some(b) = open else {
        *glyphs = TextImage::default();
        return;
    };
    let runs: Vec<TextRun<'_>> = b
        .lines
        .iter()
        .enumerate()
        .map(|(k, l)| TextRun { text: &b.text[l.start()..l.end()], y: k as i32 * b.line_h, xs: &l.xs })
        .collect();
    let (w, h) = (b.rect.w as u32, b.rect.h as u32);
    let (along, across) = if font.vertical { (h, w) } else { (w, h) };
    let img = renderer.render(font, &runs, along, across);
    *glyphs = if img.w != along || img.h != across || img.coverage.len() != (w * h) as usize {
        TextImage { w, h, coverage: vec![0; (w * h) as usize] }
    } else if font.vertical {
        turned(&img)
    } else {
        img
    };
}

/// Builds the box's layer from its glyphs in the primary colour: over the
/// secondary colour with Draw Opaque, over the image under the box
/// without it. A patterned colour is taken pixel by pixel, in image
/// coordinates, as jspaint's text fills with the pattern. With Blend
/// Transparency a fully covered pixel blends too, as the glyphs' edges
/// always do, and Draw Opaque's box is laid over the image.
fn compose(ed: &mut Editor, r: &mut Response) {
    let layer = match &ed.text.open {
        None => Layer::default(),
        Some(b) => {
            let g = &ed.text.glyphs;
            let fg = ed.colors.primary;
            let blend = ed.options.blend;
            let mut l = Layer::new(b.rect);
            for y in 0..b.rect.h.min(g.h as i32) {
                for x in 0..b.rect.w.min(g.w as i32) {
                    let c = g.coverage[(y * g.w as i32 + x) as usize];
                    let (ix, iy) = (b.rect.x + x, b.rect.y + y);
                    let fg = fg.at(ix, iy);
                    let under = ed.doc.get(ix, iy);
                    if ed.options.draw_opaque {
                        let px = over(fg, ed.colors.secondary.at(ix, iy), c, blend);
                        l.put(ix, iy, if blend { under.map_or(px, |u| paint::blend(px, u)) } else { px });
                    } else if c > 0
                        && let Some(under) = under
                    {
                        l.put(ix, iy, over(fg, under, c, blend));
                    }
                }
            }
            l
        }
    };
    let old = std::mem::replace(&mut ed.text.layer, layer);
    ed.touch(old.rect(), r);
    let new = ed.text.layer.rect();
    ed.touch(new, r);
}

/// Lays out, draws and shows the open box after its text, width or font
/// changed.
fn refresh(ed: &mut Editor, r: &mut Response) {
    fit(&mut ed.text);
    draw_glyphs(&mut ed.text);
    compose(ed, r);
}

fn open(ed: &mut Editor, rect: Rect, text: String, r: &mut Response) {
    ed.text.open = Some(TextBox::new(rect, text));
    refresh(ed, r);
    r.status = true;
}

/// Closes the box without writing it.
fn discard(ed: &mut Editor, r: &mut Response) {
    ed.text.open = None;
    ed.text.glyphs = TextImage::default();
    compose(ed, r);
    if ed.tool == ToolId::Text {
        ed.hover_cursor = None;
    }
    r.status = true;
}

/// File > New and Open: the box and any drag go without writing anything.
pub(crate) fn reset(ed: &mut Editor, r: &mut Response) {
    ed.text.drag = None;
    if ed.text.open.is_some() {
        discard(ed, r);
    }
}

/// Whether a box is open with text typed in it, which no step holds yet.
pub(crate) fn has_text(ed: &Editor) -> bool {
    ed.text.open.as_ref().is_some_and(|b| !b.text.is_empty())
}

/// Changes the open box's text with `f`, then lays it out again.
fn edit(ed: &mut Editor, r: &mut Response, f: impl FnOnce(&mut TextBox)) {
    let Some(b) = ed.text.open.as_mut() else { return };
    f(b);
    b.at_line_end = false;
    b.goal_x = None;
    refresh(ed, r);
    r.status = true;
}

/// Moves the caret. Vertical, the arrows keep pointing where the caret
/// goes: Down is the next character and Left the next line.
fn move_caret(b: &mut TextBox, key: Key, ctrl: bool, vertical: bool) {
    if b.lines.is_empty() {
        return;
    }
    let key = match key {
        Key::Down if vertical => Key::Right,
        Key::Up if vertical => Key::Left,
        Key::Left if vertical => Key::Down,
        Key::Right if vertical => Key::Up,
        k => k,
    };
    let k = b.caret_line();
    if !matches!(key, Key::Up | Key::Down) {
        b.goal_x = None;
    }
    let at = match (key, ctrl) {
        (Key::Left, false) => (prev_char(&b.text, b.caret), false),
        (Key::Left, true) => (word_left(&b.text, b.caret), false),
        (Key::Right, false) => (next_char(&b.text, b.caret), false),
        (Key::Right, true) => (word_right(&b.text, b.caret), false),
        (Key::Home, false) => (b.lines[k].start(), false),
        (Key::Home, true) => (0, false),
        (Key::End, false) => (b.lines[k].end(), b.lines[k].soft),
        (Key::End, true) => (b.text.len(), false),
        (Key::Up | Key::Down, _) => {
            let goal = *b.goal_x.get_or_insert(b.caret_xy().0);
            // Past the first or last line the caret goes to the text's
            // start or end, as a browser's textarea does.
            match key {
                Key::Up if k == 0 => (0, false),
                Key::Up => b.index_at(k - 1, 2 * goal),
                _ if k + 1 >= b.lines.len() => (b.text.len(), false),
                _ => b.index_at(k + 1, 2 * goal),
            }
        }
        _ => return,
    };
    b.set_caret(at);
}

/// The box a drag from `a` to `b` makes: both corners' pixels included,
/// clipped to the image (jspaint's `selectBox` tools).
fn drag_rect(ed: &Editor, a: (i32, i32), b: (i32, i32)) -> Rect {
    let (w, h) = (ed.doc.width() as i32, ed.doc.height() as i32);
    let x0 = a.0.min(b.0).max(0);
    let y0 = a.1.min(b.1).max(0);
    let x1 = (a.0.max(b.0) + 1).min(w);
    let y1 = (a.1.max(b.1) + 1).min(h);
    Rect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
}

/// The rectangle `handle` dragged by `d` image pixels asks for: its edges
/// move with the pointer and the opposite edges stay (jspaint's
/// `Handles`), and it is at least a pixel each way. jspaint puts the edge
/// at the pointer; moving it by the pointer's travel instead keeps it
/// from jumping by where in the handle the press landed.
fn resized(from: Rect, handle: Handle, d: (i32, i32)) -> Rect {
    let (gx, gy) = handle.grid();
    let (x, w) = match gx {
        0 => (from.x + d.0, from.w - d.0),
        2 => (from.x, from.w + d.0),
        _ => (from.x, from.w),
    };
    let (y, h) = match gy {
        0 => (from.y + d.1, from.h - d.1),
        2 => (from.y, from.h + d.1),
        _ => (from.y, from.h),
    };
    Rect::new(x, y, w.max(1), h.max(1))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Text,
    Handle(Handle),
    Frame,
}

fn contains(r: Rect, x: i32, y: i32) -> bool {
    x >= r.x && y >= r.y && x < r.right() && y < r.bottom()
}

fn grow(r: Rect, d: i32) -> Rect {
    Rect::new(r.x - d, r.y - d, r.w + 2 * d, r.h + 2 * d)
}

/// What of the open box is under the pointer, tested at screen resolution
/// so a handle is taken where it shows. The text wins over the handles'
/// grab areas, which reach into the box.
fn hit(ed: &Editor, view: &View, p: Pointer) -> Option<Hit> {
    let b = ed.text.open.as_ref()?;
    let s = view.ui_scale.max(1);
    let sr = view.image_rect_on_screen(b.rect);
    if contains(sr, p.sx, p.sy) {
        return Some(Hit::Text);
    }
    for (h, hr) in handle_rects(b.rect, HandleKind::Selection, view) {
        if contains(grow(hr, HANDLE_GRAB * s), p.sx, p.sy) {
            return Some(Hit::Handle(h));
        }
    }
    contains(grow(sr, FRAME_GRAB * s), p.sx, p.sy).then_some(Hit::Frame)
}

fn cursor_for(h: Hit) -> Cursor {
    match h {
        Hit::Text => Cursor::IBeam,
        Hit::Frame => Cursor::Move,
        Hit::Handle(Handle::TopLeft | Handle::BottomRight) => Cursor::SizeNWSE,
        Hit::Handle(Handle::TopRight | Handle::BottomLeft) => Cursor::SizeNESW,
        Hit::Handle(Handle::Top | Handle::Bottom) => Cursor::SizeNS,
        Hit::Handle(Handle::Left | Handle::Right) => Cursor::SizeWE,
    }
}

/// A press with the Text tool on the image, off the box: puts the box
/// down and starts dragging out a new one (jspaint's `pointerdown` of the
/// `selectBox` tools).
pub(crate) fn down(ed: &mut Editor, _view: &mut View, p: Pointer, _button: Button, r: &mut Response) {
    r.merge(finish(ed));
    let rect = drag_rect(ed, p.pos(), p.pos());
    ed.text.drag = Some(Drag::Create { start: p.pos(), rect, moved: false });
}

pub(crate) fn drag(ed: &mut Editor, _view: &mut View, p: Pointer, press: Press, r: &mut Response) {
    match ed.text.drag {
        Some(Drag::Create { start, .. }) => {
            let rect = drag_rect(ed, start, super::shapes::box_corner(start, p));
            ed.text.drag = Some(Drag::Create { start, rect, moved: true });
        }
        Some(Drag::Move { grab, .. }) => {
            let (iw, ih) = (ed.doc.width() as i32, ed.doc.height() as i32);
            if let Some(b) = ed.text.open.as_mut() {
                // jspaint keeps at least the box's edge touching the image.
                b.rect.x = (p.x - grab.0).clamp(-b.rect.w, iw);
                b.rect.y = (p.y - grab.1).clamp(-b.rect.h, ih);
            }
            compose(ed, r);
        }
        Some(Drag::Resize { handle, from }) => {
            if let Some(b) = ed.text.open.as_mut() {
                b.rect = resized(from, handle, (p.x - press.start.x, p.y - press.start.y));
                b.goal_x = None;
            }
            fit(&mut ed.text);
            if let Some(b) = ed.text.open.as_mut() {
                // Grown to its minimum, the box keeps the edge opposite
                // the handle where it was rather than moving.
                let (gx, gy) = handle.grid();
                match gx {
                    0 => b.rect.x = b.rect.x.min(from.right() - b.rect.w),
                    2 => b.rect.x = from.x,
                    // Vertical text grown by more lines keeps its right
                    // edge, as while typing.
                    _ => {}
                }
                if gy == 0 {
                    b.rect.y = b.rect.y.min(from.bottom() - b.rect.h);
                }
            }
            draw_glyphs(&mut ed.text);
            compose(ed, r);
        }
        Some(Drag::Caret) => {
            let vertical = ed.text.font.vertical;
            if let Some(b) = ed.text.open.as_mut() {
                b.place_caret(p, vertical);
            }
        }
        None => {}
    }
}

pub(crate) fn up(ed: &mut Editor, view: &mut View, p: Pointer, press: Press, r: &mut Response) {
    drag(ed, view, p, press, r);
    if let Some(Drag::Create { start, .. }) = ed.text.drag.take() {
        // A click makes no box: jspaint wants more than one pixel each
        // way.
        let rect = drag_rect(ed, start, super::shapes::box_corner(start, p));
        if rect.w > 1 && rect.h > 1 {
            open(ed, rect, String::new(), r);
        }
    }
    ed.hover_cursor = hit(ed, view, p).map(cursor_for);
}

pub(crate) fn cancel(ed: &mut Editor, r: &mut Response) {
    if let Some(Drag::Move { from, .. } | Drag::Resize { from, .. }) = ed.text.drag.take() {
        if let Some(b) = ed.text.open.as_mut() {
            b.rect = from;
        }
        refresh(ed, r);
    }
}

/// The pointer shape over the box: the I-beam over the text, the move
/// cross over the frame, a resize arrow over a handle.
pub(crate) fn hover(ed: &mut Editor, p: Option<Pointer>, r: &mut Response) {
    ed.clear_preview(r);
    ed.tool_marks.clear();
    let view = ed.view;
    ed.hover_cursor = p.and_then(|p| hit(ed, &view, p)).map(cursor_for);
}

/// A press on the text box's text, frame or handles with the Text tool:
/// places the caret, or starts moving or resizing the box, and returns
/// true. The right button does nothing there. With any other tool the box
/// is not taken, so Pick Color picks from it.
pub(crate) fn grab(ed: &mut Editor, view: &mut View, p: Pointer, button: Button, r: &mut Response) -> bool {
    if ed.tool != ToolId::Text {
        return false;
    }
    let Some(h) = hit(ed, view, p) else { return false };
    ed.hover_cursor = Some(cursor_for(h));
    if button != Button::Left {
        return true;
    }
    let vertical = ed.text.font.vertical;
    let Some(b) = ed.text.open.as_mut() else { return false };
    ed.text.drag = Some(match h {
        Hit::Text => {
            b.place_caret(p, vertical);
            Drag::Caret
        }
        Hit::Handle(handle) => Drag::Resize { handle, from: b.rect },
        Hit::Frame => Drag::Move { grab: (p.x - b.rect.x, p.y - b.rect.y), from: b.rect },
    });
    ed.press = Some(Press { button, start: p, last: p });
    r.capture = Some(true);
    true
}

/// Writes the text box into the document and closes it. A box with text
/// makes two steps, as jspaint's `meld_textbox_into_canvas`: a soft
/// "Text" step holding the open box and the image without it, which undo
/// and redo pass over and which reopens the box when gone to, then
/// "Finish Text" with the pixels. An empty box makes none.
pub(crate) fn finish(ed: &mut Editor) -> Response {
    let mut r = Response::default();
    let has_text = match &ed.text.open {
        None => return r,
        Some(b) => !b.text.is_empty(),
    };
    if has_text {
        ed.begin();
        ed.commit(ToolId::Text.name());
        let soft = ed.history.current();
        ed.history.set_soft(soft, true);
        let layer = std::mem::take(&mut ed.text.layer);
        ed.text.open = None;
        ed.begin();
        for (y, x0, px) in layer.runs() {
            if let Some((a, out)) = ed.doc.span_mut(y, x0, x0 + px.len() as i32) {
                let skip = (a - x0) as usize;
                let n = out.len();
                out.copy_from_slice(&px[skip..skip + n]);
            }
        }
        ed.commit("Finish Text");
        ed.touch(layer.rect(), &mut r);
    }
    discard(ed, &mut r);
    r
}

/// The colours or Draw Opaque changed: the box shows them.
pub(crate) fn options_changed(ed: &mut Editor) -> Response {
    let mut r = Response::default();
    if ed.text.open.is_some() {
        compose(ed, &mut r);
    }
    r
}

/// The tool is about to change to `to`: the box is put down, except for
/// Pick Color and the Magnifier, which hand back to the Text tool. Back
/// with the Text tool, the box takes up a colour picked meanwhile.
pub(crate) fn tool_changing(ed: &mut Editor, to: ToolId) -> Response {
    if ed.tool == ToolId::Text {
        ed.hover_cursor = None;
    }
    let mut r = Response::default();
    if to.returns_after_use() {
        return r;
    }
    if to == ToolId::Text {
        if ed.text.open.is_some() {
            compose(ed, &mut r);
        }
        return r;
    }
    finish(ed)
}

/// Keys for the text box while one is open; returns whether it used one.
/// Every key the editor knows is the box's then: Esc puts it down (as in
/// jspaint), and `+` and `-` are taken without acting so that the
/// characters they type arrive through [`input`].
pub(crate) fn key(ed: &mut Editor, _view: &mut View, key: Key, mods: Mods, r: &mut Response) -> bool {
    if ed.text.open.is_none() || (key == Key::Escape && ed.press.is_some()) {
        return false;
    }
    match key {
        Key::Escape => r.merge(finish(ed)),
        Key::Plus | Key::Minus => {}
        Key::Enter => edit(ed, r, |b| {
            b.text.insert(b.caret, '\n');
            b.caret += 1;
        }),
        Key::Backspace => edit(ed, r, |b| {
            let p = prev_char(&b.text, b.caret);
            b.text.replace_range(p..b.caret, "");
            b.caret = p;
        }),
        Key::Delete => edit(ed, r, |b| {
            let n = next_char(&b.text, b.caret);
            b.text.replace_range(b.caret..n, "");
        }),
        Key::Left | Key::Right | Key::Up | Key::Down | Key::Home | Key::End => {
            if let Some(b) = ed.text.open.as_mut() {
                move_caret(b, key, mods.ctrl, ed.text.font.vertical);
            }
        }
    }
    true
}

/// Typed text, inserted at the caret of an open box. Line breaks arrive
/// as Enter; any in `s` count as one, other control characters are
/// dropped.
pub(crate) fn input(ed: &mut Editor, s: &str, r: &mut Response) {
    if ed.text.open.is_none() {
        return;
    }
    let s: String = s
        .replace("\r\n", "\n")
        .chars()
        .map(|c| if c == '\r' { '\n' } else { c })
        .filter(|&c| c == '\n' || !c.is_control())
        .collect();
    if s.is_empty() {
        return;
    }
    edit(ed, r, |b| {
        b.text.insert_str(b.caret, &s);
        b.caret += s.len();
    });
}

/// The rectangle being dragged out; the open box's frame, one image pixel
/// outside it so it covers none of the text, its handles and its caret.
pub(crate) fn marks(ed: &Editor, out: &mut Vec<Mark>) {
    if let Some(Drag::Create { rect, moved: true, .. }) = ed.text.drag
        && !rect.is_empty()
    {
        out.push(Mark::Outline { rect, style: MarkStyle::Dashed });
    }
    let Some(b) = &ed.text.open else { return };
    let f = b.rect;
    out.push(Mark::Outline { rect: Rect::new(f.x - 1, f.y - 1, f.w + 2, f.h + 2), style: MarkStyle::Dashed });
    out.push(Mark::Handles { rect: f, kind: HandleKind::Selection });
    let c = b.caret_rect(ed.text.font.vertical);
    let points = if ed.text.font.vertical {
        vec![(c.right() - 1, c.y), (c.x, c.y)]
    } else {
        vec![(c.x, c.y), (c.x, c.bottom() - 1)]
    };
    out.push(Mark::Path { points, closed: false, style: MarkStyle::Invert });
}

pub(crate) fn snapshot(ed: &Editor) -> Snapshot {
    Snapshot {
        open: ed.text.open.as_ref().map(|b| Saved {
            rect: b.rect,
            text: b.text.clone(),
            font: ed.text.font.clone(),
            primary: ed.colors.primary,
            secondary: ed.colors.secondary,
            opaque: ed.options.draw_opaque,
        }),
    }
}

/// Undo, redo or a move through the history arrived at a step. A step
/// that held an open box reopens it with the Text tool, its font, colours
/// and Draw Opaque, as jspaint's `go_to_history_node` does; any other
/// closes a box still open without writing it (undo and redo put it down
/// first).
pub(crate) fn restore(ed: &mut Editor, s: &Snapshot) -> Response {
    let mut r = Response::default();
    ed.text.drag = None;
    if ed.text.open.is_some() {
        discard(ed, &mut r);
    }
    if let Some(sv) = &s.open {
        ed.text.font = sv.font.clone();
        ed.colors.primary = sv.primary;
        ed.colors.secondary = sv.secondary;
        ed.options.draw_opaque = sv.opaque;
        if ed.tool != ToolId::Text {
            ed.tool = ToolId::Text;
            ed.status.clear();
        }
        open(ed, sv.rect, sv.text.clone(), &mut r);
        r.chrome = true;
    }
    r
}

/// The size of the box being dragged out or open, for the status bar.
pub(crate) fn status_size(ed: &Editor) -> Option<(i32, i32)> {
    if let Some(Drag::Create { rect, .. }) = ed.text.drag {
        return Some((rect.w, rect.h));
    }
    ed.text.open.as_ref().map(|b| (b.rect.w, b.rect.h))
}

/// A renderer for tests: every character a cell half the font's size in
/// points wide and the size tall, so layouts are easy to work out.
#[cfg(test)]
pub(crate) struct CellText;

#[cfg(test)]
impl CellText {
    pub(crate) fn cell(font: &Font) -> (i32, i32) {
        ((font.size_pt as i32 / 2).max(1), (font.size_pt as i32).max(1))
    }
}

#[cfg(test)]
impl TextRenderer for CellText {
    fn line_height(&mut self, font: &Font) -> i32 {
        Self::cell(font).1
    }

    fn advances(&mut self, font: &Font, text: &str, out: &mut Vec<i32>) {
        let w = Self::cell(font).0;
        out.clear();
        out.extend((1..=text.chars().count() as i32).map(|i| i * w));
    }

    /// Every character but a space covers its cell inside a margin of one
    /// pixel; antialiased, the edge of that block is half covered.
    fn render(&mut self, font: &Font, runs: &[TextRun<'_>], w: u32, h: u32) -> TextImage {
        let mut coverage = vec![0u8; (w * h) as usize];
        let ch = Self::cell(font).1;
        for run in runs {
            for (i, c) in run.text.chars().enumerate() {
                if c == ' ' {
                    continue;
                }
                let (x0, x1, y0, y1) = (run.xs[i] + 1, run.xs[i + 1] - 1, run.y + 1, run.y + ch - 1);
                for y in y0.max(0)..y1.min(h as i32) {
                    for x in x0.max(0)..x1.min(w as i32) {
                        let edge = x == x0 || x == x1 - 1 || y == y0 || y == y1 - 1;
                        coverage[(y * w as i32 + x) as usize] = if font.antialias && edge { 128 } else { 255 };
                    }
                }
            }
        }
        TextImage { w, h, coverage }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::Rig;
    use super::super::{Colors, Options};
    use super::*;

    const BLACK: u32 = 0xFF00_0000;
    const WHITE: u32 = 0xFFFF_FFFF;
    const RED: u32 = 0xFFFF_0000;
    const BLUE: u32 = 0xFF00_00FF;
    /// CellText's cell at the default 12 points.
    const CW: i32 = 6;
    const LH: i32 = 12;

    fn rig() -> Rig {
        let mut t = Rig::new(200, 120);
        let _ = t.ed.select_tool(ToolId::Text);
        t
    }

    fn tb(t: &Rig) -> &TextBox {
        t.ed.text.open.as_ref().expect("a box is open")
    }

    fn key(t: &mut Rig, k: Key) -> Option<Response> {
        t.ed.key(&mut t.view, k, Mods::default())
    }

    fn ctrl_key(t: &mut Rig, k: Key) -> Option<Response> {
        t.ed.key(&mut t.view, k, Mods { ctrl: true, ..Default::default() })
    }

    fn typed(t: &mut Rig, s: &str) {
        let _ = t.ed.text_input(s);
    }

    /// The marks but the canvas's handles, which always show when no box
    /// is open or being made.
    fn box_marks(t: &Rig) -> Vec<Mark> {
        t.ed.marks().iter().filter(|m| !matches!(m, Mark::Handles { kind: HandleKind::Canvas, .. })).cloned().collect()
    }

    /// The caret's top, in image pixels, from its mark.
    fn caret(t: &Rig) -> (i32, i32) {
        t.ed.marks()
            .iter()
            .find_map(|m| match m {
                Mark::Path { points, style: MarkStyle::Invert, .. } => Some(points[0]),
                _ => None,
            })
            .expect("the caret shows")
    }

    /// The caret relative to the box, in cells and lines.
    fn caret_cell(t: &Rig) -> (i32, i32) {
        let (x, y) = caret(t);
        let r = tb(t).rect;
        ((x - r.x) / CW, (y - r.y) / LH)
    }

    /// The centre of the cell at column `col` of line `line` of a box at
    /// `origin`, as shown.
    fn cell_at(t: &Rig, origin: (i32, i32), col: i32, line: i32) -> u32 {
        t.shown(origin.0 + col * CW + 3, origin.1 + line * LH + 6)
    }

    fn inked(t: &Rig, col: i32, line: i32) -> bool {
        let r = tb(t).rect;
        cell_at(t, (r.x, r.y), col, line) == t.ed.colors().primary.color()
    }

    fn lines(t: &Rig) -> Vec<String> {
        let b = tb(t);
        b.lines.iter().map(|l| b.text[l.start()..l.end()].to_string()).collect()
    }

    fn current_name(t: &Rig) -> String {
        t.ed.history().name(t.ed.history().current()).to_string()
    }

    #[test]
    fn a_click_makes_no_box_and_a_drag_makes_one() {
        let mut t = rig();
        t.drag(&[(10, 10)], Button::Left);
        assert!(t.ed.text.open.is_none(), "a click makes no box");
        assert!(box_marks(&t).is_empty());

        let shift = Mods { shift: true, ..Default::default() };
        let _ = t.down_with(100, 80, Button::Left, shift);
        let _ = t.move_with(10, 10, shift);
        let _ = t.up_with(10, 10, Button::Left, shift);
        assert_eq!(tb(&t).rect, Rect::new(30, 10, 71, 71), "Shift: a square, the shorter side winning");
        let _ = t.ed.commit_pending();

        let r = t.down(80, 40, Button::Left);
        assert_eq!(r.capture, Some(true));
        assert!(t.ed.marks().is_empty(), "nothing shows before the pointer moves");
        let _ = t.move_to(10, 10);
        let rect = Rect::new(10, 10, 71, 31);
        assert_eq!(t.ed.marks(), &[Mark::Outline { rect, style: MarkStyle::Dashed }], "dragged up and left");
        assert_eq!(t.ed.status_size(), Some((71, 31)));
        let r = t.up(10, 10, Button::Left);
        assert_eq!(r.capture, Some(false));
        assert_eq!(tb(&t).rect, rect);
        let frame = Rect::new(9, 9, 73, 33);
        assert!(t.ed.marks().contains(&Mark::Outline { rect: frame, style: MarkStyle::Dashed }), "frame outside");
        assert!(t.ed.marks().contains(&Mark::Handles { rect, kind: HandleKind::Selection }));
        assert_eq!(caret(&t), (10, 10));
        assert_eq!(t.ed.text_caret(), Some((Rect::new(10, 10, 1, LH), tb(&t).rect)), "for the input method");
        assert_eq!(t.ed.status_size(), Some((71, 31)));
        assert_eq!(t.shown(10, 10), WHITE, "an empty opaque box shows its background");
        assert!(!t.ed.history().can_undo(), "opening a box is no step");
    }

    #[test]
    fn a_small_box_grows_to_three_ems_by_a_line_and_stays_on_the_image() {
        let mut t = rig();
        t.drag(&[(10, 10), (14, 12)], Button::Left);
        // 12 pt is 16 pixels to the em.
        assert_eq!(tb(&t).rect, Rect::new(10, 10, 48, LH));
        // A drag past the image's edge is clipped to it.
        let _ = t.ed.commit_pending();
        t.drag(&[(150, 100), (400, 300)], Button::Left);
        assert_eq!(tb(&t).rect, Rect::new(150, 100, 50, 20));
    }

    #[test]
    fn typing_inserts_at_the_caret_and_shows_over_the_image() {
        let mut t = rig();
        t.drag(&[(10, 10), (100, 40)], Button::Left);
        typed(&mut t, "ab");
        let _ = key(&mut t, Key::Left);
        typed(&mut t, "X");
        assert_eq!(tb(&t).text, "aXb");
        assert_eq!(caret_cell(&t), (2, 0));
        assert!(inked(&t, 0, 0) && inked(&t, 1, 0) && inked(&t, 2, 0) && !inked(&t, 3, 0));
        assert!(t.ink().is_empty(), "nothing is written while the box is open");
        assert!(!t.ed.history().can_undo());
        // Control characters other than line breaks are dropped.
        typed(&mut t, "\u{7}\r\n");
        assert_eq!(tb(&t).text, "aX\nb");
    }

    #[test]
    fn caret_keys() {
        let mut t = rig();
        // 48 pixels: eight cells to a line.
        t.drag(&[(10, 10), (57, 21)], Button::Left);
        typed(&mut t, "abc\nlonger text");
        assert_eq!(lines(&t), ["abc", "longer ", "text"]);
        assert_eq!(caret_cell(&t), (4, 2));
        let _ = key(&mut t, Key::Up);
        assert_eq!(caret_cell(&t), (4, 1));
        let _ = key(&mut t, Key::Up);
        assert_eq!(caret_cell(&t), (3, 0), "the end of a shorter line");
        let _ = key(&mut t, Key::Down);
        assert_eq!(caret_cell(&t), (4, 1), "Up and Down keep the column they started from");
        let _ = key(&mut t, Key::End);
        assert_eq!(caret_cell(&t), (7, 1), "End stays on a wrapping line, after its space");
        let _ = key(&mut t, Key::Right);
        assert_eq!(caret_cell(&t), (1, 2));
        let _ = key(&mut t, Key::Home);
        assert_eq!(caret_cell(&t), (0, 2));
        let _ = key(&mut t, Key::Left);
        assert_eq!(caret_cell(&t), (6, 1), "back over the space");
        let _ = key(&mut t, Key::Home);
        let _ = key(&mut t, Key::Left);
        assert_eq!(caret_cell(&t), (3, 0), "over the line break");
        let _ = ctrl_key(&mut t, Key::End);
        assert_eq!(tb(&t).caret, tb(&t).text.len());
        let _ = key(&mut t, Key::Down);
        assert_eq!(caret_cell(&t), (4, 2), "Down on the last line goes to the end");
        let _ = ctrl_key(&mut t, Key::Home);
        assert_eq!(caret_cell(&t), (0, 0));
        let _ = key(&mut t, Key::Right);
        let _ = key(&mut t, Key::Up);
        assert_eq!(caret_cell(&t), (0, 0), "Up on the first line goes to the start");
        let _ = ctrl_key(&mut t, Key::Right);
        assert_eq!(tb(&t).caret, 3, "a word ends at a line break");
        let _ = ctrl_key(&mut t, Key::Right);
        assert_eq!(tb(&t).caret, 4, "past the break");
        let _ = ctrl_key(&mut t, Key::Right);
        assert_eq!(tb(&t).caret, 11, "the next word, past the space");
        let _ = ctrl_key(&mut t, Key::Left);
        assert_eq!(tb(&t).caret, 4);
        let _ = ctrl_key(&mut t, Key::Left);
        assert_eq!(tb(&t).caret, 3);
    }

    #[test]
    fn a_click_or_drag_in_the_text_places_the_caret() {
        let mut t = rig();
        t.drag(&[(10, 10), (100, 40)], Button::Left);
        typed(&mut t, "abcd\nef");
        // Pixel 10 + 8 is nearer the boundary at 6 than 12.
        t.drag(&[(18, 12)], Button::Left);
        assert_eq!(caret_cell(&t), (1, 0));
        t.drag(&[(19, 12)], Button::Left);
        assert_eq!(caret_cell(&t), (2, 0));
        // Past the end of the second line, then dragged up.
        let _ = t.down(90, 25, Button::Left);
        assert_eq!(caret_cell(&t), (2, 1));
        let _ = t.move_to(11, 12);
        assert_eq!(caret_cell(&t), (0, 0));
        let _ = t.up(11, 12, Button::Left);
        assert!(t.ed.text.open.is_some(), "the box stays open");
        assert_eq!(tb(&t).text, "abcd\nef");
    }

    #[test]
    fn backspace_delete_and_enter() {
        let mut t = rig();
        t.drag(&[(10, 10), (100, 40)], Button::Left);
        typed(&mut t, "abc");
        let _ = key(&mut t, Key::Left);
        let _ = key(&mut t, Key::Backspace);
        assert_eq!(tb(&t).text, "ac");
        assert_eq!(caret_cell(&t), (1, 0));
        let _ = key(&mut t, Key::Delete);
        assert_eq!(tb(&t).text, "a");
        let _ = key(&mut t, Key::Delete);
        assert_eq!(tb(&t).text, "a", "nothing after the caret");
        let _ = key(&mut t, Key::Enter);
        typed(&mut t, "é");
        assert_eq!(tb(&t).text, "a\né");
        assert_eq!(caret_cell(&t), (1, 1));
        assert!(inked(&t, 0, 1));
        let _ = key(&mut t, Key::Backspace);
        let _ = key(&mut t, Key::Backspace);
        assert_eq!(tb(&t).text, "a", "Backspace takes a whole character, then the line break");
        let _ = ctrl_key(&mut t, Key::Home);
        let _ = key(&mut t, Key::Backspace);
        assert_eq!(tb(&t).text, "a", "nothing before the caret");
        assert!(!inked(&t, 0, 1));
    }

    #[test]
    fn lines_wrap_at_the_box_width() {
        let mut t = rig();
        // 60 pixels: ten cells.
        t.drag(&[(10, 10), (69, 60)], Button::Left);
        typed(&mut t, "hello world again");
        assert_eq!(lines(&t), ["hello ", "world ", "again"]);
        assert!(inked(&t, 0, 1) && !inked(&t, 5, 0) && inked(&t, 4, 2));
        // A word that fits the line exactly joins it, and the space after
        // it hangs past the edge rather than starting a line.
        let _ = key(&mut t, Key::Home);
        let _ = key(&mut t, Key::Up);
        typed(&mut t, "abcd");
        assert_eq!(lines(&t), ["hello ", "abcdworld ", "again"]);
        typed(&mut t, " ");
        assert_eq!(lines(&t), ["hello abcd ", "world ", "again"]);
        assert_eq!(caret_cell(&t), (0, 1));
        let _ = key(&mut t, Key::Up);
        let _ = key(&mut t, Key::End);
        assert_eq!(caret(&t), (10 + 59, 10), "after the hanging space, kept in the box");
        // A word wider than the box breaks inside it.
        let _ = ctrl_key(&mut t, Key::End);
        typed(&mut t, "\nabcdefghijklmn");
        assert_eq!(lines(&t)[3..], ["abcdefghij", "klmn"]);
    }

    #[test]
    fn east_asian_text_wraps_between_characters() {
        let mut t = rig();
        // Eight cells to a line.
        t.drag(&[(10, 10), (57, 21)], Button::Left);
        typed(&mut t, "Paint 縦書きのテスト");
        assert_eq!(lines(&t), ["Paint 縦書", "きのテスト"]);
        // Closing punctuation stays with what it closes, an opening
        // bracket with what it opens, and Latin words whole.
        let _ = t.ed.commit_pending();
        t.drag(&[(10, 10), (57, 21)], Button::Left);
        typed(&mut t, "一二三四五六七八。一二三四五「六七wordword");
        assert_eq!(lines(&t), ["一二三四五六七", "八。一二三四五", "「六七", "wordword"]);
    }

    #[test]
    fn the_box_grows_downwards_as_the_text_fills_it() {
        let mut t = rig();
        t.drag(&[(10, 30), (69, 41)], Button::Left);
        assert_eq!(tb(&t).rect, Rect::new(10, 30, 60, LH));
        typed(&mut t, "aaaaaaaaaa bbbb");
        assert_eq!(tb(&t).rect, Rect::new(10, 30, 60, 2 * LH));
        assert_eq!(t.ed.status_size(), Some((60, 2 * LH)));
        assert!(inked(&t, 0, 1));
        // It stays that tall when the text gets shorter again.
        for _ in 0..5 {
            let _ = key(&mut t, Key::Backspace);
        }
        assert_eq!(tb(&t).rect.h, 2 * LH);
    }

    /// A box with vertical text: 36 pixels wide, three lines, and 48 high,
    /// eight cells to a line.
    fn vertical_rig() -> Rig {
        let mut t = rig();
        let font = Font { vertical: true, ..t.ed.font().clone() };
        let _ = t.ed.set_font(font);
        t.drag(&[(100, 10), (135, 57)], Button::Left);
        assert_eq!(tb(&t).rect, Rect::new(100, 10, 36, 48));
        t
    }

    /// As `inked`, in vertical text: lines from the right edge leftwards.
    fn inked_down(t: &Rig, col: i32, line: i32) -> bool {
        let r = tb(t).rect;
        t.shown(r.right() - 1 - line * LH - 6, r.y + col * CW + 3) == BLACK
    }

    /// As `caret_cell`, in vertical text.
    fn caret_down(t: &Rig) -> (i32, i32) {
        let ((x, y), r) = (caret(t), tb(t).rect);
        ((y - r.y) / CW, (r.right() - 1 - x) / LH)
    }

    #[test]
    fn vertical_text_runs_down_and_its_lines_leftwards() {
        let mut t = vertical_rig();
        assert_eq!(caret(&t), (135, 10), "an empty box's caret is at the top right");
        typed(&mut t, "ab cdefgh");
        assert_eq!(lines(&t), ["ab ", "cdefgh"]);
        assert!(inked_down(&t, 0, 0) && inked_down(&t, 1, 0) && !inked_down(&t, 2, 0) && !inked_down(&t, 3, 0));
        assert!(inked_down(&t, 0, 1) && inked_down(&t, 5, 1) && !inked_down(&t, 6, 1) && !inked_down(&t, 0, 2));
        assert_eq!(caret_down(&t), (6, 1));
        // The caret lies across its line.
        let path = box_marks(&t).into_iter().find_map(|m| match m {
            Mark::Path { points, .. } => Some(points),
            _ => None,
        });
        assert_eq!(path, Some(vec![(123, 46), (112, 46)]));
        assert_eq!(t.ed.text_caret(), Some((Rect::new(112, 46, 12, 1), tb(&t).rect)), "for the input method");
        // A fourth and fifth line widen the box to the left.
        typed(&mut t, "\n\n\nx");
        assert_eq!(tb(&t).rect, Rect::new(76, 10, 60, 48));
        assert!(inked_down(&t, 0, 4));
        let _ = t.ed.commit_pending();
        assert_eq!(t.ed.doc().get(129, 13), Some(BLACK), "written where it showed");
        assert_eq!(t.ed.doc().get(81, 13), Some(BLACK));
    }

    #[test]
    fn vertical_text_takes_keys_and_clicks_where_they_point() {
        let mut t = vertical_rig();
        typed(&mut t, "abcd\nef");
        assert_eq!(caret_down(&t), (2, 1));
        let _ = key(&mut t, Key::Up);
        assert_eq!(caret_down(&t), (1, 1), "Up: the character before");
        let _ = key(&mut t, Key::Right);
        assert_eq!(caret_down(&t), (1, 0), "Right: the line before");
        let _ = key(&mut t, Key::Down);
        assert_eq!(caret_down(&t), (2, 0), "Down: the next character");
        let _ = key(&mut t, Key::End);
        assert_eq!(caret_down(&t), (4, 0));
        let _ = key(&mut t, Key::Left);
        assert_eq!(caret_down(&t), (2, 1), "Left: the next line, at its end");
        let _ = ctrl_key(&mut t, Key::Up);
        assert_eq!(caret_down(&t), (0, 1), "Ctrl+Up: the word's start");
        // The second line is 12 to 23 pixels from the right edge; pixel 9
        // down is nearer the boundary at 12 than 6.
        t.drag(&[(120, 19)], Button::Left);
        assert_eq!(caret_down(&t), (2, 1));
        t.drag(&[(130, 12)], Button::Left);
        assert_eq!(caret_down(&t), (0, 0));
    }

    #[test]
    fn a_vertical_box_resizes_from_the_opposite_edge() {
        let mut t = vertical_rig();
        typed(&mut t, "a\nb\nc");
        // The right handle pulled in past the lines: the left edge stays.
        t.drag(&[(138, 34), (110, 34)], Button::Left);
        assert_eq!(tb(&t).rect, Rect::new(100, 10, 36, 48));
        // The left one: the right edge does.
        t.drag(&[(97, 34), (130, 34)], Button::Left);
        assert_eq!(tb(&t).rect, Rect::new(100, 10, 36, 48));
        // The bottom one: never shorter than three ems.
        t.drag(&[(118, 60), (118, 20)], Button::Left);
        assert_eq!(tb(&t).rect, Rect::new(100, 10, 36, 48));
        // The right one outwards widens it.
        t.drag(&[(138, 34), (148, 34)], Button::Left);
        assert_eq!(tb(&t).rect, Rect::new(100, 10, 46, 48));
    }

    #[test]
    fn turning_an_open_box_vertical_lays_it_out_again_and_the_history_keeps_it() {
        let mut t = rig();
        t.drag(&[(100, 10), (147, 57)], Button::Left);
        typed(&mut t, "abc\nd");
        assert!(inked(&t, 2, 0) && inked(&t, 0, 1));
        let font = Font { vertical: true, ..t.ed.font().clone() };
        let _ = t.ed.set_font(font);
        assert!(inked_down(&t, 2, 0) && inked_down(&t, 0, 1));
        let _ = t.ed.commit_pending();
        let font = Font { vertical: false, ..t.ed.font().clone() };
        let _ = t.ed.set_font(font);
        let soft = t.ed.history().parent(t.ed.history().current()).expect("the soft Text step");
        let _ = t.ed.go_to(soft);
        assert!(t.ed.font().vertical, "the reopened box's font");
        assert!(inked_down(&t, 2, 0) && inked_down(&t, 0, 1));
    }

    #[test]
    fn the_frame_moves_the_box_and_the_handles_resize_it() {
        let mut t = rig();
        t.drag(&[(20, 20), (79, 43)], Button::Left);
        typed(&mut t, "ab");
        let _ = t.move_to(40, 30);
        assert_eq!(t.ed.cursor(), Cursor::IBeam);
        let _ = t.move_to(30, 15);
        assert_eq!(t.ed.cursor(), Cursor::Move, "the frame, between two handles");
        let _ = t.move_to(81, 45);
        assert_eq!(t.ed.cursor(), Cursor::SizeNWSE);
        let _ = t.move_to(16, 31);
        assert_eq!(t.ed.cursor(), Cursor::SizeWE);
        let _ = t.move_to(30, 5);
        assert_eq!(t.ed.cursor(), Cursor::Cross, "beyond the frame");

        // Move by the frame.
        t.drag(&[(30, 15), (40, 25)], Button::Left);
        assert_eq!(tb(&t).rect, Rect::new(30, 30, 60, 24));
        assert_eq!(cell_at(&t, (30, 30), 0, 0), BLACK);
        assert_eq!(cell_at(&t, (20, 20), 0, 0), WHITE, "the old place shows the image again");
        assert_eq!(tb(&t).text, "ab");

        // Resize by the bottom-right handle: its edges move as far as the
        // pointer, wherever in the handle it was pressed.
        t.drag(&[(91, 55), (111, 71)], Button::Left);
        assert_eq!(tb(&t).rect, Rect::new(30, 30, 80, 40));
        // The left handle dragged past the right edge: the box keeps its
        // minimum width and its right edge.
        t.drag(&[(27, 49), (150, 49)], Button::Left);
        assert_eq!(tb(&t).rect, Rect::new(62, 30, 48, 40));
        assert!(inked(&t, 0, 0));

        // The other button cancels a move.
        let _ = t.down(70, 25, Button::Left);
        let _ = t.move_to(100, 90);
        assert_eq!(tb(&t).rect.x, 92);
        let _ = t.down(100, 90, Button::Right);
        assert_eq!(tb(&t).rect, Rect::new(62, 30, 48, 40));
        let _ = t.up(100, 90, Button::Left);
        assert_eq!(tb(&t).rect, Rect::new(62, 30, 48, 40));
        assert!(t.ink().is_empty());
    }

    #[test]
    fn narrowing_the_box_wraps_its_text_again_and_grows_it() {
        let mut t = rig();
        t.drag(&[(10, 10), (109, 21)], Button::Left);
        typed(&mut t, "aaaa bbbb cccc");
        assert_eq!(lines(&t).len(), 1);
        // The right handle, 40 pixels to the left.
        t.drag(&[(111, 15), (71, 15)], Button::Left);
        assert_eq!(lines(&t), ["aaaa bbbb ", "cccc"]);
        assert_eq!(tb(&t).rect, Rect::new(10, 10, 60, 2 * LH));
    }

    #[test]
    fn opaque_fills_with_the_secondary_colour_and_transparent_shows_the_image() {
        let mut t = Rig::new(200, 120);
        let _ = t.ed.set_colors(Colors::solid(RED, WHITE, None));
        // A red line under where the text will be.
        t.drag(&[(0, 12), (199, 12)], Button::Left);
        let _ = t.ed.set_colors(Colors::solid(BLACK, 0xFF00_FF00, None));
        let _ = t.ed.select_tool(ToolId::Text);
        t.drag(&[(10, 10), (100, 40)], Button::Left);
        typed(&mut t, "a");
        assert_eq!(t.shown(12, 12), BLACK, "the glyph");
        assert_eq!(t.shown(20, 12), 0xFF00_FF00, "Draw Opaque: the secondary colour over the image");
        let o = Options { draw_opaque: false, ..t.ed.options() };
        let _ = t.ed.set_options(o);
        assert_eq!(t.shown(20, 12), RED, "transparent: the image shows");
        assert_eq!(t.shown(20, 30), WHITE);
        assert_eq!(t.shown(12, 12), BLACK);
        let _ = t.ed.set_colors(Colors::solid(BLUE, 0xFF00_FF00, None));
        assert_eq!(t.shown(12, 12), BLUE, "the text takes the new primary colour");
        let _ = t.ed.commit_pending();
        assert_eq!(t.px(12, 12), BLUE);
        assert_eq!(t.px(20, 12), RED, "the background was not written");
        assert_eq!(t.px(20, 30), WHITE);
    }

    #[test]
    fn antialiased_edges_blend_with_what_is_under_them() {
        let mut t = rig();
        let font = Font { antialias: true, ..t.ed.font().clone() };
        let _ = t.ed.set_font(font);
        t.drag(&[(10, 10), (100, 40)], Button::Left);
        typed(&mut t, "a");
        // The ink block's edge (x 11) is half covered, its inside full.
        let half = over(BLACK, WHITE, 128, false);
        assert_eq!(half, 0xFF7F_7F7F);
        assert_eq!(t.shown(11, 15), half);
        assert_eq!(t.shown(12, 15), BLACK);
        // Over a transparent pixel a half-covered edge is the colour at
        // half alpha.
        assert_eq!(over(BLACK, 0, 128, false), 0x8000_0000);
        assert_eq!(over(0xFF20_4060, 0xFF60_4020, 128, false), 0xFF40_4040);
    }

    #[test]
    fn blend_transparency_lays_the_text_and_its_box_over_the_image() {
        let mut t = rig();
        let o = Options { blend: true, ..t.ed.options() };
        let _ = t.ed.set_options(o);
        let _ = t.ed.set_colors(Colors::solid(0x8000_0000, 0x8000_00FF, None));
        t.drag(&[(10, 10), (100, 40)], Button::Left);
        typed(&mut t, "a");
        let half_blue = paint::blend(0x8000_00FF, WHITE);
        assert_eq!(t.shown(20, 30), half_blue, "Draw Opaque's box, half blue over white");
        assert_eq!(t.shown(12, 15), paint::blend(paint::blend(0x8000_0000, 0x8000_00FF), WHITE), "a glyph on the box");
        let o = Options { draw_opaque: false, ..t.ed.options() };
        let _ = t.ed.set_options(o);
        assert_eq!(t.shown(12, 15), 0xFF7F_7F7F, "a full glyph pixel, half black over white");
        assert_eq!(t.shown(20, 30), WHITE);
        let _ = t.ed.commit_pending();
        assert_eq!(t.px(12, 15), 0xFF7F_7F7F, "written as shown");
    }

    /// Opens a box with "ab" in it and puts it down by `route`.
    fn put_down_by(route: &str) -> Rig {
        let mut t = rig();
        t.drag(&[(10, 10), (100, 40)], Button::Left);
        typed(&mut t, "ab");
        match route {
            "press on the image" => t.drag(&[(150, 100)], Button::Left),
            "press off the image" => t.drag(&[(230, 150)], Button::Left),
            "another tool" => {
                let _ = t.ed.select_tool(ToolId::Pencil);
            }
            "Esc" => assert!(key(&mut t, Key::Escape).is_some()),
            "commit_pending" => {
                let _ = t.ed.commit_pending();
            }
            _ => unreachable!(),
        }
        t
    }

    #[test]
    fn every_way_of_putting_the_box_down_writes_it_in_two_steps() {
        for route in ["press on the image", "press off the image", "another tool", "Esc", "commit_pending"] {
            let t = put_down_by(route);
            assert!(t.ed.text.open.is_none(), "{route}");
            assert!(t.ed.text.layer().is_empty(), "{route}");
            assert!(box_marks(&t).is_empty(), "{route}");
            assert_eq!(t.px(13, 16), BLACK, "{route}: the first glyph");
            assert_eq!(t.px(19, 16), BLACK, "{route}: the second glyph");
            assert_eq!(t.px(25, 16), WHITE, "{route}");
            assert_eq!(t.px(99, 39), WHITE, "{route}: the opaque background, white");
            let h = t.ed.history();
            let fin = h.current();
            assert_eq!(h.name(fin), "Finish Text", "{route}");
            let soft = h.parent(fin).unwrap();
            assert_eq!(h.name(soft), "Text", "{route}");
            assert!(h.is_soft(soft) && !h.is_soft(fin), "{route}");
            assert_eq!(h.parent(soft), Some(h.root()), "{route}");
        }
    }

    #[test]
    fn a_drag_on_the_image_puts_the_box_down_and_starts_another() {
        let mut t = put_down_by("press on the image");
        t.drag(&[(120, 60), (180, 90)], Button::Left);
        assert_eq!(tb(&t).rect, Rect::new(120, 60, 61, 31));
        assert_eq!(tb(&t).text, "");
        assert_eq!(current_name(&t), "Finish Text");
    }

    #[test]
    fn an_empty_box_leaves_no_step() {
        let mut t = rig();
        t.drag(&[(10, 10), (100, 40)], Button::Left);
        typed(&mut t, "a");
        let _ = key(&mut t, Key::Backspace);
        let _ = key(&mut t, Key::Escape);
        assert!(t.ed.text.open.is_none());
        assert!(!t.ed.history().can_undo());
        assert!(t.ink().is_empty());
    }

    #[test]
    fn undo_takes_the_text_away_and_redo_brings_it_back_written() {
        let mut t = rig();
        t.drag(&[(10, 10), (100, 40)], Button::Left);
        typed(&mut t, "ab");
        // Undo with the box open puts it down first, then undoes past the
        // soft step to before the box.
        let _ = t.ed.undo();
        assert!(t.ed.text.open.is_none());
        assert!(t.ink().is_empty());
        assert_eq!(t.ed.history().current(), t.ed.history().root());
        let _ = t.ed.redo();
        assert!(t.ed.text.open.is_none(), "redo passes over the soft step too");
        assert_eq!(current_name(&t), "Finish Text");
        assert_eq!(t.px(13, 16), BLACK);
    }

    #[test]
    fn going_to_the_soft_step_reopens_the_box_as_it_was() {
        let mut t = rig();
        let font = Font { size_pt: 14, ..t.ed.font().clone() };
        let _ = t.ed.set_font(font.clone());
        let _ = t.ed.set_colors(Colors::solid(BLUE, RED, None));
        t.drag(&[(10, 10), (100, 40)], Button::Left);
        typed(&mut t, "ab");
        let rect = tb(&t).rect;
        let _ = t.ed.commit_pending();
        let fin = t.ed.history().current();
        let soft = t.ed.history().parent(fin).unwrap();
        let _ = t.ed.select_tool(ToolId::Brush);
        let _ = t.ed.set_colors(Colors::solid(BLACK, WHITE, None));
        let _ = t.ed.set_font(Font::default());
        let o = Options { draw_opaque: false, ..t.ed.options() };
        let _ = t.ed.set_options(o);

        // What the History window will do.
        let m = t.ed.history.go_to(&mut t.ed.doc, soft).unwrap();
        let _ = t.ed.after_move(m);
        assert_eq!(t.ed.tool(), ToolId::Text);
        assert_eq!(t.ed.font(), &font);
        assert_eq!(t.ed.colors().primary, Swatch::Color(BLUE));
        assert_eq!(t.ed.colors().secondary, Swatch::Color(RED));
        assert!(t.ed.options().draw_opaque);
        assert_eq!(tb(&t).text, "ab");
        assert_eq!(tb(&t).rect, rect);
        assert!(t.ink().is_empty(), "the soft step's image is the one without the text");
        assert_eq!(t.shown(13, 16), BLUE, "the box shows it");
        assert_eq!(t.shown(30, 30), RED);

        // Going back to the end drops the reopened box unwritten.
        let m = t.ed.history.go_to(&mut t.ed.doc, fin).unwrap();
        let _ = t.ed.after_move(m);
        assert!(t.ed.text.open.is_none());
        assert_eq!(t.px(13, 16), BLUE);
    }

    #[test]
    fn plus_and_minus_pass_through_to_the_typed_characters() {
        let mut t = rig();
        assert!(key(&mut t, Key::Plus).is_none(), "no box: the Text tool has no size to change");
        assert!(key(&mut t, Key::Left).is_none(), "no box: the keys are not the text tool's");
        assert!(key(&mut t, Key::Escape).is_none());
        t.drag(&[(10, 10), (100, 40)], Button::Left);
        let before = t.ed.options();
        assert!(key(&mut t, Key::Plus).is_some());
        assert!(key(&mut t, Key::Minus).is_some());
        assert_eq!(t.ed.options(), before);
        assert_eq!(tb(&t).text, "");
        typed(&mut t, "+-");
        assert_eq!(tb(&t).text, "+-");
    }

    #[test]
    fn typing_with_no_box_does_nothing() {
        let mut t = rig();
        typed(&mut t, "abc");
        assert!(t.ed.text.open.is_none());
        assert!(t.ink().is_empty());
    }

    #[test]
    fn pick_color_keeps_the_box_and_hands_back_its_colour() {
        let mut t = Rig::new(200, 120);
        let _ = t.ed.set_colors(Colors::solid(RED, WHITE, None));
        t.drag(&[(150, 100)], Button::Left);
        let _ = t.ed.set_colors(Colors::solid(BLACK, WHITE, None));
        let _ = t.ed.select_tool(ToolId::Text);
        t.drag(&[(10, 10), (100, 40)], Button::Left);
        typed(&mut t, "a");
        let _ = t.ed.select_tool(ToolId::PickColor);
        assert!(t.ed.text.open.is_some());
        t.drag(&[(150, 100)], Button::Left);
        assert_eq!(t.ed.tool(), ToolId::Text);
        assert_eq!(tb(&t).text, "a");
        assert_eq!(t.shown(12, 12), RED, "the glyph takes the picked colour");
        typed(&mut t, "b");
        assert_eq!(tb(&t).text, "ab");
    }

    #[test]
    fn a_new_font_lays_the_text_out_again() {
        let mut t = rig();
        t.drag(&[(10, 10), (69, 21)], Button::Left);
        typed(&mut t, "abcd efgh");
        assert_eq!(lines(&t), ["abcd efgh"]);
        let big = Font { size_pt: 24, ..t.ed.font().clone() };
        let r = t.ed.set_font(big);
        assert!(r.chrome);
        // 24 pt: cells of 12 x 24 and an em of 32, so three ems are 96.
        assert_eq!(tb(&t).rect, Rect::new(10, 10, 96, 48));
        assert_eq!(lines(&t), ["abcd ", "efgh"]);
        assert_eq!(caret(&t), (10 + 4 * 12, 10 + 24));
    }

    #[test]
    fn other_tools_do_not_take_the_box() {
        let mut t = rig();
        t.drag(&[(10, 10), (100, 40)], Button::Left);
        typed(&mut t, "ab");
        let _ = t.ed.select_tool(ToolId::Magnifier);
        let p = t.ptr(30, 5, Mods::default());
        let mut view = t.view;
        let mut r = Response::default();
        assert!(!grab(&mut t.ed, &mut view, p, Button::Left, &mut r), "the frame is the text tool's");
        assert!(t.ed.text.open.is_some());
    }
}
