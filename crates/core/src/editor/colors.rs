//! The colour box: its swatches, the clicks that choose from them, Colors >
//! Edit Colors and Get Colors, and the palette of black-and-white mode
//! (Image > Attributes), whose swatches are dithered patterns.
//!
//! Ported from jspaint (MIT; see `THIRD-PARTY-NOTICES.md`): the default
//! palette (`src/color-data.js`), `make_monochrome_palette`
//! (`src/functions.js`), the swatch clicks of `src/$ColorBox.js`, and what
//! Edit Colors changes (`src/edit-colors.js`).

use super::transform::{self, Mono};
use super::{Button, ColorSlot, Colors, Editor, Response, select};
use crate::NodeId;
use crate::paint::{Pattern, Swatch};

/// jspaint's default palette (`color-data.js`), two rows of 14.
pub const DEFAULT_PALETTE: [u32; 28] = [
    0xFF000000, 0xFF808080, 0xFF800000, 0xFF808000, 0xFF008000, 0xFF008080, 0xFF000080, 0xFF800080, 0xFF808040,
    0xFF004040, 0xFF0080FF, 0xFF004080, 0xFF4000FF, 0xFF804000, //
    0xFFFFFFFF, 0xFFC0C0C0, 0xFFFF0000, 0xFFFFFF00, 0xFF00FF00, 0xFF00FFFF, 0xFF0000FF, 0xFFFF00FF, 0xFFFFFF80,
    0xFF00FF80, 0xFF80FFFF, 0xFF8080FF, 0xFFFF0080, 0xFFFF8040,
];

/// Swatches in a row of the colour box.
const ROW: usize = 14;

const BLACK: u32 = 0xFF00_0000;
const WHITE: u32 = 0xFFFF_FFFF;

#[derive(Debug)]
pub(crate) struct State {
    palette: Vec<Swatch>,
    /// The colour palette, kept while black-and-white mode shows its own.
    color_palette: Vec<Swatch>,
    monochrome: bool,
    /// The swatch Colors > Edit Colors changes: the one last clicked with
    /// the left button (jspaint's `$last_fg_color_button`).
    edited: usize,
    /// While the black-and-white threshold dialog is open: its step, once
    /// made, and the picture from before it.
    pub(crate) converting: Option<(NodeId, Vec<u32>)>,
}

impl Default for State {
    fn default() -> Self {
        let palette: Vec<Swatch> = DEFAULT_PALETTE.iter().map(|&c| Swatch::Color(c)).collect();
        Self { color_palette: palette.clone(), palette, monochrome: false, edited: 0, converting: None }
    }
}

/// jspaint's `make_monochrome_palette`: two rows of 14 dithers of `dark`
/// and `light`, the first row from all dark towards light, the second from
/// all light towards dark. The two that are one colour throughout, the
/// first of each row, are that colour.
pub fn monochrome_palette(dark: u32, light: u32) -> Vec<Swatch> {
    let n = (2 * ROW) as f64;
    let first = (0..ROW).map(|i| i as f64 / n);
    let second = (0..ROW).map(|i| 1.0 - i as f64 / n);
    first.chain(second).map(|l| solid_or(Pattern::dither(l, dark, light))).collect()
}

/// The pattern, or its colour when every cell has the same one.
fn solid_or(p: Pattern) -> Swatch {
    let c = p.at(0, 0);
    if (0..8).all(|y| (0..8).all(|x| p.at(x, y) == c)) { Swatch::Color(c) } else { Swatch::Pattern(p) }
}

/// The two colours of a black-and-white palette made for a picture of
/// exactly two colours, darker first; black and white for any other.
/// jspaint takes them in the order the picture first shows them, which
/// can make white the drawing colour.
fn base_colors(info: Option<&Mono>) -> (u32, u32) {
    let sum = |c: u32| (c >> 16 & 0xFF) + (c >> 8 & 0xFF) + (c & 0xFF);
    match info.map(|i| &i.colors[..]) {
        Some(&[a, b]) if sum(b) < sum(a) => (b, a),
        Some(&[a, b]) => (a, b),
        _ => (BLACK, WHITE),
    }
}

impl Editor {
    /// The colour box's swatches, two rows of 14 unless Get Colors loaded
    /// another number.
    pub fn palette(&self) -> &[Swatch] {
        &self.colorbox.palette
    }

    /// The palette's colours, for Colors > Save Colors: a pattern gives the
    /// colour that stands for it ([`Swatch::color`]).
    pub fn palette_colors(&self) -> Vec<u32> {
        self.colorbox.palette.iter().map(Swatch::color).collect()
    }

    /// Colors > Get Colors: `palette` replaces the swatches shown. In
    /// black-and-white mode it shows until the mode is left, which brings
    /// back the colour palette from before the mode.
    pub fn set_palette(&mut self, palette: Vec<u32>) -> Response {
        let palette: Vec<Swatch> = palette.into_iter().map(Swatch::Color).collect();
        if !self.colorbox.monochrome {
            self.colorbox.color_palette = palette.clone();
        }
        self.colorbox.palette = palette;
        self.colorbox.edited = 0;
        Response { chrome: true, ..Default::default() }
    }

    /// A click on swatch `index` with `button`, Ctrl held or not: sets the
    /// primary colour (left), the secondary (right) or the ternary (Ctrl),
    /// as jspaint's colour box does, keeping the opacity that colour had
    /// ([`set_alpha`](Self::set_alpha)). A left click also makes it the
    /// swatch Edit Colors changes. Nothing for an index past the palette.
    pub fn pick_swatch(&mut self, index: usize, button: Button, ctrl: bool) -> Response {
        let Some(&s) = self.colorbox.palette.get(index) else { return Response::default() };
        if button == Button::Left {
            self.colorbox.edited = index;
        }
        let slot = match (ctrl, button) {
            (true, _) => ColorSlot::Ternary,
            (false, Button::Left) => ColorSlot::Primary,
            (false, Button::Right) => ColorSlot::Secondary,
        };
        let c = self.colors.with(slot, s.with_alpha(self.colors.get(slot).alpha()));
        self.set_colors(c)
    }

    /// An opacity slider of the colour box: the colour in `slot` keeps its
    /// colour bytes and takes alpha `alpha`, which every tool then writes
    /// as-is (`crate::paint`). Swatch clicks and Edit Colors keep it;
    /// Pick Color takes the picked pixel's.
    pub fn set_alpha(&mut self, slot: ColorSlot, alpha: u8) -> Response {
        let c = self.colors.with(slot, self.colors.get(slot).with_alpha(alpha));
        self.set_colors(c)
    }

    /// The swatch Colors > Edit Colors changes: the one last clicked with
    /// the left button, the first after the palette changed.
    pub fn edited_swatch(&self) -> usize {
        self.colorbox.edited
    }

    /// Edit Colors' OK: swatch `index` and the colour in `slot` become
    /// `color` (the menu's Edit Colors passes [`edited_swatch`] and the
    /// primary slot; a double click on a swatch passes that swatch and the
    /// slot the click sets). In black-and-white mode, changing the first
    /// swatch of a row changes that base colour: the palette's dithers are
    /// made again from it, a picture of the old two colours is recoloured
    /// (the undo step "Recolor"), and the colours go back to the two base
    /// colours.
    ///
    /// [`edited_swatch`]: Self::edited_swatch
    pub fn edit_color(&mut self, index: usize, slot: ColorSlot, color: u32) -> Response {
        if index >= self.colorbox.palette.len() {
            return Response::default();
        }
        if self.colorbox.monochrome && (index == 0 || index == ROW) && self.colorbox.palette.len() > ROW {
            return self.edit_base_color(index, color);
        }
        self.colorbox.palette[index] = Swatch::Color(color);
        if !self.colorbox.monochrome {
            self.colorbox.color_palette = self.colorbox.palette.clone();
        }
        let c = self.colors.with(slot, Swatch::Color(color).with_alpha(self.colors.get(slot).alpha()));
        self.set_colors(c)
    }

    /// jspaint's base-colour edit in black-and-white mode.
    fn edit_base_color(&mut self, index: usize, color: u32) -> Response {
        let pal = &self.colorbox.palette;
        let old = pal[index].color();
        let other = pal[ROW - index].color();
        let mut r = Response::default();
        let main = transform::monochrome_info(self.doc.pixels(), None);
        let sel = select::monochrome_info(self);
        let matches = match (&main, &sel) {
            (Some(m), Some(Some(s))) => s.colors.iter().all(|c| m.colors.contains(c)),
            (Some(_), Some(None)) => false,
            (Some(_), None) => true,
            (None, _) => false,
        };
        if let (Some(main), true) = (main, matches) {
            r.merge(self.cancel_press());
            self.begin();
            let mut px = self.doc.pixels().to_vec();
            replace_exact(&mut px, recolor_source(old, &main.colors), color);
            self.overwrite(&px);
            select::recolor(self, &|colors: &[u32]| recolor_source(old, colors), color, &mut r);
            self.commit("Recolor");
            self.picture_changed(&mut r);
        }
        let palette = if index == 0 { monochrome_palette(color, other) } else { monochrome_palette(other, color) };
        self.colorbox.palette = palette;
        self.colorbox.edited = 0;
        r.merge(self.reset_colors());
        r
    }

    /// The primary and secondary colours become the palette's base colours
    /// (the first swatch of each row), the ternary unset, as jspaint does
    /// when the palette changes mode.
    pub(crate) fn reset_colors(&mut self) -> Response {
        let (first, second) = self.base_swatches();
        self.set_colors(Colors { primary: first, secondary: second, ternary: None })
    }

    /// The first swatch and the first of the second row, or the second
    /// swatch for a palette of one row (jspaint's `palette[14] ||
    /// palette[1]`).
    fn base_swatches(&self) -> (Swatch, Swatch) {
        let pal = &self.colorbox.palette;
        let first = pal.first().copied().unwrap_or(Swatch::Color(BLACK));
        let second = pal.get(ROW).or(pal.get(1)).copied().unwrap_or(Swatch::Color(WHITE));
        (first, second)
    }

    /// [`base_swatches`](Self::base_swatches) as colours, which a
    /// black-and-white inversion of one colour fills with.
    pub(crate) fn base_colors(&self) -> (u32, u32) {
        let (a, b) = self.base_swatches();
        (a.color(), b.color())
    }

    /// Black-and-white mode: the palette is dithers of two colours, Invert
    /// Colors swaps the two colours of a two-colour picture, and Image >
    /// Attributes offers to convert a picture of more colours.
    pub fn is_monochrome(&self) -> bool {
        self.colorbox.monochrome
    }

    /// Switches black-and-white mode, as Image > Attributes' Colors choice
    /// does in jspaint: the palette becomes dithers of the picture's two
    /// colours (black and white unless it has exactly two), or the colour
    /// palette again, and the colours its base colours. The picture is not
    /// changed; see [`needs_monochrome_conversion`].
    ///
    /// [`needs_monochrome_conversion`]: Self::needs_monochrome_conversion
    pub(crate) fn set_monochrome(&mut self, on: bool) -> Response {
        if on == self.colorbox.monochrome {
            return Response::default();
        }
        self.colorbox.monochrome = on;
        self.colorbox.palette = if on {
            let info = transform::monochrome_info(self.doc.pixels(), None);
            let (dark, light) = base_colors(info.as_ref());
            monochrome_palette(dark, light)
        } else {
            self.colorbox.color_palette.clone()
        };
        self.colorbox.edited = 0;
        self.reset_colors()
    }

    /// In black-and-white mode, whether the picture has more than two
    /// colours (among its pixels of alpha above 1), so that Image >
    /// Attributes goes on to its threshold dialog, which previews with
    /// [`make_monochrome`](Self::make_monochrome).
    pub fn needs_monochrome_conversion(&self) -> bool {
        self.colorbox.monochrome && transform::monochrome_info(self.doc.pixels(), None).is_none()
    }

    /// File > New and Open in black-and-white mode keep the mode for a
    /// picture of at most two colours and leave it for any other.
    pub(crate) fn monochrome_for_new_document(&mut self) -> Response {
        if self.colorbox.monochrome && transform::monochrome_info(self.doc.pixels(), None).is_none() {
            return self.set_monochrome(false);
        }
        self.reset_colors_for_new_document()
    }

    /// jspaint's `reset_selected_colors` on File > New and Open: the
    /// default colours ([`Editor::default_colors`]), no ternary colour; in
    /// black-and-white mode, the palette's base colours.
    fn reset_colors_for_new_document(&mut self) -> Response {
        if self.colorbox.monochrome { self.reset_colors() } else { self.set_colors(self.default_colors()) }
    }
}

/// The colour a black-and-white recolour replaces, jspaint's rule: the old
/// base colour, unless the picture has two colours and that is neither,
/// then the nearer of the two by the sum of channel differences.
fn recolor_source(old: u32, present: &[u32]) -> u32 {
    let dist =
        |c: u32| (0..4).map(|i| ((c >> (8 * i) & 0xFF) as i32 - (old >> (8 * i) & 0xFF) as i32).abs()).sum::<i32>();
    match *present {
        [a, b] if a != old && b != old => {
            if dist(a) < dist(b) {
                a
            } else {
                b
            }
        }
        _ => old,
    }
}

/// Replaces every pixel exactly `from` with `to`. jspaint's
/// `replace_color_globally` allows each channel to be 1 off, for a
/// browser's fingerprinting noise, which pixels here never carry.
fn replace_exact(px: &mut [u32], from: u32, to: u32) {
    for p in px.iter_mut().filter(|p| **p == from) {
        *p = to;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_monochrome_palette_runs_dark_to_light_and_back() {
        let p = monochrome_palette(BLACK, WHITE);
        assert_eq!(p.len(), 28);
        assert_eq!((p[0], p[ROW]), (Swatch::Color(BLACK), Swatch::Color(WHITE)));
        let light =
            |s: &Swatch| (0..8).flat_map(|y| (0..8).map(move |x| (x, y))).filter(|&(x, y)| s.at(x, y) == WHITE).count();
        // Lightness i/28 lights the cells whose threshold k/64 is below it.
        for i in 1..ROW {
            assert!(matches!(p[i], Swatch::Pattern(_)), "{i}");
            assert_eq!(light(&p[i]), (i * 64).div_ceil(28), "{i}");
            assert_eq!(light(&p[ROW + i]), 64 - (i * 64) / 28, "{}", ROW + i);
        }
    }

    /// The opacity sliders set a colour's alpha only; swatch clicks and
    /// Edit Colors keep it; the pencil writes the translucent colour
    /// as-is over an opaque pixel.
    #[test]
    fn opacity_is_kept_and_written_as_is() {
        use super::super::ToolId;
        use super::super::testing::Rig;
        let mut t = Rig::new(10, 10);
        let _ = t.ed.set_alpha(ColorSlot::Primary, 0x80);
        let _ = t.ed.set_alpha(ColorSlot::Secondary, 0);
        assert_eq!(t.ed.colors().primary, Swatch::Color(0x8000_0000));
        assert_eq!(t.ed.colors().secondary, Swatch::Color(0x00FF_FFFF));
        let _ = t.ed.pick_swatch(16, Button::Left, false);
        assert_eq!(t.ed.colors().primary, Swatch::Color(0x80FF_0000), "red, still half opaque");
        let _ = t.ed.pick_swatch(16, Button::Right, false);
        assert_eq!(t.ed.colors().secondary, Swatch::Color(0x00FF_0000), "red, still transparent");
        let _ = t.ed.edit_color(16, ColorSlot::Primary, 0xFF00_FF00);
        assert_eq!(t.ed.colors().primary, Swatch::Color(0x8000_FF00));
        assert_eq!(t.ed.palette()[16], Swatch::Color(0xFF00_FF00), "the swatch itself stays opaque");
        let _ = t.ed.select_tool(ToolId::Pencil);
        t.drag(&[(3, 3)], Button::Left);
        assert_eq!(t.px(3, 3), 0x8000_FF00, "written, not blended over the white");
        // A pattern's two colours both take the alpha.
        let p = Swatch::Pattern(crate::paint::Pattern::new(0xAA, BLACK, WHITE)).with_alpha(0x40);
        assert_eq!((p.at(0, 0), p.at(1, 0)), (0x4000_0000, 0x40FF_FFFF));
    }

    #[test]
    fn blend_transparency_lays_each_tool_over_the_picture_once() {
        use super::super::testing::Rig;
        use super::super::{Options, ToolId};
        const HALF_GREY: u32 = 0xFF7F_7F7F;
        let mut t = Rig::new(40, 30);
        let o = Options { blend: true, ..t.ed.options() };
        let _ = t.ed.set_options(o);
        let _ = t.ed.set_alpha(ColorSlot::Primary, 0x80);
        // The brush's stamps overlap along the stroke: each pixel still
        // blends once.
        let _ = t.ed.select_tool(ToolId::Brush);
        t.drag(&[(4, 4), (6, 4), (9, 5), (20, 5)], Button::Left);
        let ink = t.ink();
        assert!(ink.len() > 40, "the stroke covers {} pixels", ink.len());
        assert!(ink.iter().all(|&(x, y)| t.px(x, y) == HALF_GREY), "every pixel blended once");
        // A second stroke is a new layer of paint.
        t.drag(&[(10, 5)], Button::Left);
        assert_eq!(t.px(10, 5), 0xFF3F_3F3F, "over the first stroke");
        let _ = t.ed.select_tool(ToolId::Pencil);
        t.drag(&[(2, 20), (12, 20)], Button::Left);
        assert_eq!((t.px(2, 20), t.px(12, 20)), (HALF_GREY, HALF_GREY));
        let _ = t.ed.select_tool(ToolId::Rectangle);
        t.drag(&[(25, 15), (35, 25)], Button::Left);
        assert_eq!(t.px(25, 15), HALF_GREY, "the shape's outline");
        assert_eq!(t.px(30, 20), WHITE, "an outline only");
        let _ = t.ed.select_tool(ToolId::Fill);
        t.drag(&[(30, 20)], Button::Left);
        assert_eq!(t.px(30, 20), HALF_GREY, "the fill");
        assert_eq!(t.px(25, 15), HALF_GREY, "not the outline around it");
        // Off again, the colour is written as-is.
        let o = Options { blend: false, ..t.ed.options() };
        let _ = t.ed.set_options(o);
        let _ = t.ed.select_tool(ToolId::Pencil);
        t.drag(&[(2, 27)], Button::Left);
        assert_eq!(t.px(2, 27), 0x8000_0000);
    }

    #[test]
    fn base_colours_put_the_darker_first() {
        let info = |c: Vec<u32>| Mono { colors: c, transparency: false };
        assert_eq!(base_colors(Some(&info(vec![WHITE, 0xFF00_0080]))), (0xFF00_0080, WHITE));
        assert_eq!(base_colors(Some(&info(vec![BLACK, WHITE]))), (BLACK, WHITE));
        assert_eq!(base_colors(Some(&info(vec![0xFF12_3456]))), (BLACK, WHITE));
        assert_eq!(base_colors(None), (BLACK, WHITE));
    }

    #[test]
    fn recolouring_takes_the_nearer_present_colour() {
        assert_eq!(recolor_source(BLACK, &[BLACK, WHITE]), BLACK);
        assert_eq!(recolor_source(0xFF10_1010, &[BLACK, WHITE]), BLACK);
        assert_eq!(recolor_source(0xFFF0_F0F0, &[BLACK, WHITE]), WHITE);
        assert_eq!(recolor_source(0xFFF0_F0F0, &[BLACK]), 0xFFF0_F0F0);
    }
}
