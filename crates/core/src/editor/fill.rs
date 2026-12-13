//! Fill With Color, Pick Color and the Magnifier: tools that act once per
//! click.

use super::{Button, Editor, Mark, MarkStyle, Pointer, Press, Response, ToolId, View};
use crate::Rect;
use crate::paint::{self, Swatch};

#[derive(Debug, Default)]
pub(crate) struct State {
    /// The colour under the pointer while Pick Color is pressed, which the
    /// options area shows; taken on release.
    pub picked: Option<u32>,
}

impl Editor {
    /// The colour Pick Color would take if released now, for the options
    /// area.
    pub fn picked_color(&self) -> Option<u32> {
        self.fill.picked
    }
}

pub(crate) fn down(ed: &mut Editor, view: &mut View, p: Pointer, button: Button, r: &mut Response) {
    match ed.tool {
        ToolId::Fill => {
            // jspaint fills on the press and makes a step even when nothing
            // changes (a fill with the colour already there).
            let swatch = ed.draw_swatch(button, p.mods);
            let blend = ed.options.blend;
            ed.begin();
            let (name, touched) = if p.mods.shift {
                let from = ed.doc.get(p.x, p.y).expect("the press is on the image");
                ("Replace Color", paint::replace(&mut ed.doc, from, swatch, blend))
            } else {
                ("Fill With Color", paint::flood(&mut ed.doc, p.x, p.y, swatch, blend))
            };
            ed.commit(name);
            r.touch(touched);
        }
        ToolId::PickColor => pick(ed, p, r),
        ToolId::Magnifier => magnify(ed, view, p, r),
        _ => {}
    }
}

pub(crate) fn drag(ed: &mut Editor, _view: &mut View, p: Pointer, _press: Press, r: &mut Response) {
    if ed.tool == ToolId::PickColor {
        pick(ed, p, r);
    }
}

pub(crate) fn up(ed: &mut Editor, _view: &mut View, p: Pointer, press: Press, r: &mut Response) {
    if ed.tool == ToolId::PickColor {
        pick(ed, p, r);
        let c = Swatch::Color(ed.fill.picked.take().expect("set by pick"));
        // jspaint's `pick_color_slot`: Ctrl picks the ternary colour.
        let colors = &mut ed.colors;
        if p.mods.ctrl {
            colors.ternary = Some(c);
        } else if press.button == Button::Left {
            colors.primary = c;
        } else {
            colors.secondary = c;
        }
        r.chrome = true;
    }
}

pub(crate) fn cancel(ed: &mut Editor, r: &mut Response) {
    if ed.fill.picked.take().is_some() {
        r.chrome = true;
    }
}

/// The colour under the pointer; white off the image, as jspaint takes.
fn pick(ed: &mut Editor, p: Pointer, r: &mut Response) {
    let mut c = [0xFFFF_FFFFu32];
    if ed.doc.bounds().intersect(&Rect::new(p.x, p.y, 1, 1)).w == 1 {
        ed.compose_row(p.y as u32, p.x as u32, &mut c);
    }
    if ed.fill.picked != Some(c[0]) {
        ed.fill.picked = Some(c[0]);
        r.chrome = true;
    }
}

/// The zoom a click with the magnifier goes to: from 100% to the
/// magnifier's zoom, from anything else back to 100%.
fn prospective(ed: &Editor, view: &View) -> u32 {
    if view.zoom_pct == 100 { ed.options.magnifier_zoom } else { 100 }
}

/// jspaint's magnifier `pointerdown`: zooms in centred on the click, or
/// out keeping the scroll's proportions.
fn magnify(ed: &mut Editor, view: &mut View, p: Pointer, r: &mut Response) {
    let new = prospective(ed, view);
    let old = view.zoom_pct;
    if new > old {
        view.zoom_pct = new;
        view.clamp_scroll();
        let (sx, sy) = view.image_to_screen(p.x, p.y);
        // The clicked pixel's centre to the middle of the view.
        let half = (new as i32 / 100).max(1) / 2;
        view.scroll_by(sx + half - view.viewport_w / 2, sy + half - view.viewport_h / 2);
    } else {
        let (ax, ay) = (view.viewport_w / 2, view.viewport_h / 2);
        view.zoom_at(new, ax, ay);
    }
    ed.view = *view;
    if view.zoom_pct != 100 {
        ed.options.magnifier_zoom = view.zoom_pct;
    }
    ed.tool_marks.clear();
    r.view_changed = true;
    r.redraw_all = true;
    r.chrome = true;
}

/// The magnifier's inverted frame around what a click would show, while
/// that would zoom in.
fn magnifier_frame(ed: &Editor, p: Pointer) -> Option<Rect> {
    let view = &ed.view;
    let new = prospective(ed, view);
    if new <= view.zoom_pct {
        return None;
    }
    let (iw, ih) = (ed.doc.width() as i32, ed.doc.height() as i32);
    // The view's size in image pixels at the new zoom.
    let w = ((view.viewport_w as i64 * 100) / new as i64) as i32;
    let h = ((view.viewport_h as i64 * 100) / new as i64) as i32;
    // jspaint: centred on the pointer, moved into the image without
    // shrinking, then clipped to it.
    let mut x0 = (p.x - w / 2).max(0).min(iw - w);
    let mut y0 = (p.y - h / 2).max(0).min(ih - h);
    let x1 = (x0 + w).min(iw);
    let y1 = (y0 + h).min(ih);
    x0 = x0.max(0);
    y0 = y0.max(0);
    let rect = Rect::new(x0, y0, x1 - x0, y1 - y0);
    (!rect.is_empty()).then_some(rect)
}

pub(crate) fn hover(ed: &mut Editor, p: Option<Pointer>, r: &mut Response) {
    ed.clear_preview(r);
    ed.tool_marks.clear();
    if let (Some(p), ToolId::Magnifier) = (p, ed.tool)
        && let Some(rect) = magnifier_frame(ed, p)
    {
        ed.tool_marks.push(Mark::Outline { rect, style: MarkStyle::Invert });
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::Rig;
    use super::super::*;

    #[test]
    fn fill_and_replace() {
        let mut t = Rig::new(10, 10);
        // A vertical wall splits the image.
        t.drag(&[(5, 0), (5, 9)], Button::Left);
        let _ = t.ed.select_tool(ToolId::Fill);
        let _ = t.ed.set_colors(Colors::solid(0xFFFF_0000, 0xFF00_FF00, None));
        t.drag(&[(1, 1)], Button::Left);
        assert_eq!(t.px(0, 9), 0xFFFF_0000);
        assert_eq!(t.px(6, 0), 0xFFFF_FFFF, "the wall stops it");
        assert_eq!(t.ed.history().name(t.ed.history().current()), "Fill With Color");
        // Shift: every pixel of the clicked colour, both sides of the wall.
        let shift = Mods { shift: true, ..Default::default() };
        let _ = t.down_with(5, 5, Button::Right, shift);
        let _ = t.up(5, 5, Button::Right);
        assert_eq!(t.ed.history().name(t.ed.history().current()), "Replace Color");
        assert_eq!(t.px(5, 0), 0xFF00_FF00, "the black wall is now green");
        let _ = t.ed.undo();
        assert_eq!(t.px(5, 0), 0xFF00_0000);
    }

    #[test]
    fn pick_color_takes_the_colour_and_returns() {
        let mut t = Rig::new(10, 10);
        let _ = t.ed.set_colors(Colors::solid(0xFF12_3456, 0xFFFF_FFFF, None));
        t.drag(&[(3, 3)], Button::Left);
        let _ = t.ed.set_colors(Colors::solid(0xFF00_0000, 0xFFFF_FFFF, None));
        let _ = t.ed.select_tool(ToolId::PickColor);
        let _ = t.down(0, 0, Button::Right);
        assert_eq!(t.ed.picked_color(), Some(0xFFFF_FFFF));
        let _ = t.move_to(3, 3);
        assert_eq!(t.ed.picked_color(), Some(0xFF12_3456), "follows the drag");
        let _ = t.up(3, 3, Button::Right);
        assert_eq!(t.ed.colors().secondary, Swatch::Color(0xFF12_3456));
        assert_eq!(t.ed.colors().primary, Swatch::Color(0xFF00_0000));
        assert_eq!(t.ed.tool(), ToolId::Pencil, "back to the tool before");
        assert!(!t.ed.history().can_redo());
    }

    #[test]
    fn magnifier_toggles_and_centres() {
        let mut t = Rig::new(200, 100);
        t.view.set_viewport(100, 60);
        let _ = t.ed.select_tool(ToolId::Brush);
        let _ = t.ed.select_tool(ToolId::Magnifier);
        let _ = t.move_to(150, 50);
        let frame = t.ed.marks().iter().find_map(|m| match m {
            Mark::Outline { rect, style: MarkStyle::Invert } => Some(*rect),
            _ => None,
        });
        // 100 x 60 screen pixels at 400% show 25 x 15 image pixels.
        assert_eq!(frame, Some(Rect::new(150 - 12, 50 - 7, 25, 15)));
        let r = t.down(150, 50, Button::Left);
        assert!(r.view_changed);
        assert_eq!(t.view.zoom_pct, 400);
        // The clicked pixel is in the middle of the view.
        let (sx, sy) = t.view.image_to_screen(150, 50);
        assert!((sx - 50).abs() <= 2 && (sy - 30).abs() <= 2, "({sx},{sy})");
        let _ = t.up(150, 50, Button::Left);
        assert_eq!(t.ed.tool(), ToolId::Brush);
        // From 400% the magnifier goes back to 100%.
        let _ = t.ed.select_tool(ToolId::Magnifier);
        let p = t.view.image_to_screen(150, 50);
        t.drag(&[p], Button::Left);
        assert_eq!(t.view.zoom_pct, 100);
    }
}
