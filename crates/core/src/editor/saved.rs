//! What the picture shows after File > Save: the pixels as the file holds
//! them, as jspaint's `update_from_saved_file` reads the saved file back.

use super::{Editor, Pixels};
use crate::Response;

impl Editor {
    /// File > Save wrote the picture and read `image` back from the file:
    /// where they differ (a format that keeps fewer colours, or no alpha),
    /// `image` replaces the picture as the undoable step `name`, so the
    /// picture shows what was saved. No step is added when they are equal.
    /// A floating selection or text box is put down first, as saving does.
    pub fn show_saved(&mut self, image: Pixels, name: &str) -> Response {
        let mut r = self.commit_pending();
        let (w, h) = (self.doc.width(), self.doc.height());
        if (image.width, image.height) == (w, h) && image.pixels == self.doc.pixels() {
            return self.finish(r);
        }
        let meta = self.snapshot();
        self.history.replace(&mut self.doc, image.width, image.height, image.pixels, name, meta);
        r.redraw_all = true;
        r.view_changed |= (image.width, image.height) != (w, h);
        self.finish(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::testing::Rig;

    #[test]
    fn differing_pixels_become_an_undoable_step() {
        let mut rig = Rig::new(4, 3);
        let before = rig.ed.doc().pixels().to_vec();
        let reduced = Pixels { width: 4, height: 3, pixels: vec![0xFF80_8080; 12] };
        let r = rig.ed.show_saved(reduced.clone(), "Save As GIF");
        assert!(r.redraw_all && !r.view_changed);
        assert_eq!(rig.ed.doc().pixels(), reduced.pixels.as_slice());
        assert_eq!(rig.ed.history().name(rig.ed.history().current()), "Save As GIF");
        let _ = rig.ed.undo();
        assert_eq!(rig.ed.doc().pixels(), before.as_slice());
    }

    #[test]
    fn equal_pixels_add_nothing() {
        let mut rig = Rig::new(4, 3);
        let node = rig.ed.history().current();
        let same = Pixels { width: 4, height: 3, pixels: rig.ed.doc().pixels().to_vec() };
        let r = rig.ed.show_saved(same, "Save As PNG");
        assert!(!r.redraw_all);
        assert_eq!(rig.ed.history().current(), node);
    }

    #[test]
    fn a_new_size_changes_the_view() {
        let mut rig = Rig::new(4, 3);
        let r = rig.ed.show_saved(Pixels { width: 2, height: 2, pixels: vec![0xFF00_0000; 4] }, "Save As ICO");
        assert!(r.view_changed);
        assert_eq!((rig.ed.doc().width(), rig.ed.doc().height()), (2, 2));
    }
}
