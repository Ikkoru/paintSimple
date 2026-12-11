//! The logic of the self-drawn controls that is independent of windows:
//! a single-line text field's editing and a scroll bar's arithmetic.
//! `panel` draws them and feeds them input.

/// Which characters a [`TextField`] accepts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    Any,
    /// Digits only: a count, a percentage, a size.
    Digits,
    /// Digits with a leading minus: an angle.
    Signed,
    /// Digits and one decimal point: a length in inches or centimetres.
    Decimal,
    /// Digits, one decimal point and a leading minus: any angle.
    Number,
}

/// A single-line text field: its text, the caret and the other end of
/// the selection, as character indices.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextField {
    chars: Vec<char>,
    caret: usize,
    anchor: usize,
    pub filter: Filter,
    /// The most characters it holds; 0 for no limit.
    pub max_len: usize,
}

impl TextField {
    pub fn new(text: &str, filter: Filter, max_len: usize) -> Self {
        let mut f = Self { filter, max_len, ..Default::default() };
        f.set_text(text);
        f
    }

    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    pub fn len(&self) -> usize {
        self.chars.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    /// The selection as `start..end`; empty when nothing is selected.
    pub fn selection(&self) -> std::ops::Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    pub fn selected(&self) -> String {
        self.chars[self.selection()].iter().collect()
    }

    /// Replaces the text, with the caret at its end and nothing selected.
    pub fn set_text(&mut self, text: &str) {
        self.chars = text.chars().collect();
        if self.max_len > 0 {
            self.chars.truncate(self.max_len);
        }
        self.caret = self.chars.len();
        self.anchor = self.caret;
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.chars.len();
    }

    /// Moves the caret to `i`, extending the selection with `extend`.
    pub fn move_to(&mut self, i: usize, extend: bool) {
        self.caret = i.min(self.chars.len());
        if !extend {
            self.anchor = self.caret;
        }
    }

    /// One character left: with a selection and no `extend`, to its
    /// start, as Windows edit boxes do.
    pub fn left(&mut self, extend: bool, word: bool) {
        let sel = self.selection();
        if !extend && !sel.is_empty() && !word {
            self.move_to(sel.start, false);
            return;
        }
        let to = if word { self.word_start(self.caret) } else { self.caret.saturating_sub(1) };
        self.move_to(to, extend);
    }

    pub fn right(&mut self, extend: bool, word: bool) {
        let sel = self.selection();
        if !extend && !sel.is_empty() && !word {
            self.move_to(sel.end, false);
            return;
        }
        let to = if word { self.word_end(self.caret) } else { self.caret + 1 };
        self.move_to(to, extend);
    }

    fn word_start(&self, from: usize) -> usize {
        let mut i = from;
        while i > 0 && self.chars[i - 1].is_whitespace() {
            i -= 1;
        }
        while i > 0 && !self.chars[i - 1].is_whitespace() {
            i -= 1;
        }
        i
    }

    fn word_end(&self, from: usize) -> usize {
        let mut i = from;
        let n = self.chars.len();
        while i < n && !self.chars[i].is_whitespace() {
            i += 1;
        }
        while i < n && self.chars[i].is_whitespace() {
            i += 1;
        }
        i
    }

    /// Selects the word around `i` (a double-click).
    pub fn select_word(&mut self, i: usize) {
        let i = i.min(self.chars.len());
        let mut a = i;
        while a > 0 && !self.chars[a - 1].is_whitespace() {
            a -= 1;
        }
        let mut b = i;
        while b < self.chars.len() && !self.chars[b].is_whitespace() {
            b += 1;
        }
        self.anchor = a;
        self.caret = b;
    }

    fn accepts(&self, c: char, at: usize, rest: &[char]) -> bool {
        match self.filter {
            Filter::Any => !c.is_control(),
            Filter::Digits => c.is_ascii_digit(),
            Filter::Signed => c.is_ascii_digit() || (c == '-' && at == 0 && !rest.contains(&'-')),
            Filter::Decimal => c.is_ascii_digit() || (c == '.' && !rest.contains(&'.')),
            Filter::Number => {
                c.is_ascii_digit()
                    || (c == '.' && !rest.contains(&'.'))
                    || (c == '-' && at == 0 && !rest.contains(&'-'))
            }
        }
    }

    /// Types `s` over the selection, dropping what the filter refuses
    /// and what passes the length limit. Returns whether the text changed.
    pub fn insert(&mut self, s: &str) -> bool {
        let sel = self.selection();
        let mut rest: Vec<char> = self.chars.clone();
        rest.drain(sel.clone());
        let mut at = sel.start;
        let mut added = Vec::new();
        for c in s.chars() {
            if self.max_len > 0 && rest.len() + added.len() >= self.max_len {
                break;
            }
            let mut around = rest.clone();
            around.splice(at..at, added.iter().copied());
            if self.accepts(c, at + added.len(), &around) {
                added.push(c);
            }
        }
        if added.is_empty() && sel.is_empty() {
            return false;
        }
        rest.splice(at..at, added.iter().copied());
        at += added.len();
        let changed = rest != self.chars;
        self.chars = rest;
        self.caret = at;
        self.anchor = at;
        changed
    }

    /// Backspace: the selection, else the character before the caret.
    pub fn backspace(&mut self) -> bool {
        if self.selection().is_empty() {
            if self.caret == 0 {
                return false;
            }
            self.anchor = self.caret - 1;
        }
        self.insert("")
    }

    /// Delete: the selection, else the character after the caret.
    pub fn delete(&mut self) -> bool {
        if self.selection().is_empty() {
            if self.caret >= self.chars.len() {
                return false;
            }
            self.anchor = self.caret + 1;
        }
        self.insert("")
    }

    /// The character boundary nearest to `x`, given each boundary's x
    /// (`edges`, one more than there are characters).
    pub fn index_at(edges: &[i32], x: i32) -> usize {
        let mut best = 0;
        for (i, &e) in edges.iter().enumerate() {
            if (e - x).abs() < (edges[best] - x).abs() {
                best = i;
            }
        }
        best
    }
}

/// A vertical scroll bar's state: `pos` is the first line shown of
/// `total`, `page` lines show at once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollBar {
    pub pos: i32,
    pub page: i32,
    pub total: i32,
}

/// What part of a scroll bar a point is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollPart {
    Up,
    Down,
    PageUp,
    PageDown,
    Thumb,
}

impl ScrollBar {
    pub fn max_pos(&self) -> i32 {
        (self.total - self.page).max(0)
    }

    pub fn set_pos(&mut self, pos: i32) {
        self.pos = pos.clamp(0, self.max_pos());
    }

    /// Scrolls the least so line `i` shows.
    pub fn show(&mut self, i: i32) {
        if i < self.pos {
            self.set_pos(i);
        } else if i >= self.pos + self.page {
            self.set_pos(i - self.page + 1);
        }
    }

    /// The thumb's top and length within a track `track` long, for arrow
    /// buttons `arrow` long at each end: `(top, len)` from the bar's top.
    pub fn thumb(&self, len: i32, arrow: i32) -> (i32, i32) {
        let track = (len - 2 * arrow).max(0);
        if self.total <= self.page || self.total <= 0 {
            return (arrow, track);
        }
        let min = arrow.min(track);
        let t = ((i64::from(track) * i64::from(self.page)) / i64::from(self.total)) as i32;
        let t = t.max(min).min(track);
        let room = track - t;
        let top = arrow + ((i64::from(room) * i64::from(self.pos)) / i64::from(self.max_pos().max(1))) as i32;
        (top, t)
    }

    /// The part at `y` from the bar's top.
    pub fn part(&self, y: i32, len: i32, arrow: i32) -> ScrollPart {
        let (top, t) = self.thumb(len, arrow);
        if y < arrow {
            ScrollPart::Up
        } else if y >= len - arrow {
            ScrollPart::Down
        } else if y < top {
            ScrollPart::PageUp
        } else if y >= top + t {
            ScrollPart::PageDown
        } else {
            ScrollPart::Thumb
        }
    }

    /// The position for the thumb dragged `dy` from where it was at
    /// position `from`.
    pub fn drag(&self, from: i32, dy: i32, len: i32, arrow: i32) -> i32 {
        let (_, t) = self.thumb(len, arrow);
        let room = (len - 2 * arrow - t).max(1);
        let start = (i64::from(room) * i64::from(from)) / i64::from(self.max_pos().max(1));
        let y = (start + i64::from(dy)).clamp(0, i64::from(room));
        let pos = (y * i64::from(self.max_pos()) + i64::from(room) / 2) / i64::from(room);
        pos as i32
    }

    pub fn apply(&mut self, part: ScrollPart) {
        match part {
            ScrollPart::Up => self.set_pos(self.pos - 1),
            ScrollPart::Down => self.set_pos(self.pos + 1),
            ScrollPart::PageUp => self.set_pos(self.pos - self.page.max(1)),
            ScrollPart::PageDown => self.set_pos(self.pos + self.page.max(1)),
            ScrollPart::Thumb => {}
        }
    }
}

/// The mnemonic of a label: the character after its `&`, lower-cased.
pub fn mnemonic(label: &str) -> Option<char> {
    let mut it = label.chars();
    while let Some(c) = it.next() {
        if c == '&' {
            return it.next().filter(|&c| c != '&').map(|c| c.to_ascii_lowercase());
        }
    }
    None
}

/// A number as a field shows it: whole numbers without a point, others
/// to two decimals with trailing zeros dropped.
pub fn format_number(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        return format!("{}", v.round() as i64);
    }
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_replaces_the_selection() {
        let mut f = TextField::new("100", Filter::Digits, 0);
        f.select_all();
        assert!(f.insert("25"));
        assert_eq!(f.text(), "25");
        assert_eq!(f.caret(), 2);
        assert!(f.selection().is_empty());
    }

    #[test]
    fn digits_refuse_letters_and_signs() {
        let mut f = TextField::new("", Filter::Digits, 0);
        assert!(!f.insert("x"));
        assert!(f.insert("1a2-3"));
        assert_eq!(f.text(), "123");
    }

    #[test]
    fn signed_takes_one_leading_minus() {
        let mut f = TextField::new("", Filter::Signed, 0);
        f.insert("-4-5");
        assert_eq!(f.text(), "-45");
        f.move_to(1, false);
        f.insert("-");
        assert_eq!(f.text(), "-45");
        f.move_to(0, false);
        f.insert("-");
        assert_eq!(f.text(), "-45", "a second minus is refused");
    }

    #[test]
    fn decimal_takes_one_point() {
        let mut f = TextField::new("", Filter::Decimal, 0);
        f.insert("1.5.2");
        assert_eq!(f.text(), "1.52");
        let mut f = TextField::new("", Filter::Number, 0);
        f.insert("-12.5-.3");
        assert_eq!(f.text(), "-12.53");
    }

    #[test]
    fn length_limit() {
        let mut f = TextField::new("", Filter::Digits, 4);
        f.insert("123456");
        assert_eq!(f.text(), "1234");
        f.select_all();
        f.insert("9");
        assert_eq!(f.text(), "9");
    }

    #[test]
    fn backspace_and_delete() {
        let mut f = TextField::new("abcd", Filter::Any, 0);
        f.move_to(2, false);
        assert!(f.backspace());
        assert_eq!(f.text(), "acd");
        assert!(f.delete());
        assert_eq!(f.text(), "ad");
        f.move_to(0, false);
        assert!(!f.backspace());
        f.move_to(2, false);
        assert!(!f.delete());
        f.select_all();
        assert!(f.delete());
        assert!(f.is_empty());
    }

    #[test]
    fn arrows_collapse_then_move_and_extend() {
        let mut f = TextField::new("hello world", Filter::Any, 0);
        f.move_to(2, false);
        f.move_to(5, true);
        assert_eq!(f.selected(), "llo");
        f.left(false, false);
        assert_eq!((f.caret(), f.selection().is_empty()), (2, true));
        f.right(true, false);
        f.right(true, false);
        assert_eq!(f.selected(), "ll");
        f.right(false, false);
        assert_eq!(f.caret(), 4);
        f.move_to(0, false);
        f.right(false, true);
        assert_eq!(f.caret(), 6, "a word and the space after it");
        f.left(false, true);
        assert_eq!(f.caret(), 0);
        f.select_word(8);
        assert_eq!(f.selected(), "world");
    }

    #[test]
    fn index_at_picks_the_nearest_boundary() {
        let edges = [0, 6, 12, 20];
        assert_eq!(TextField::index_at(&edges, -5), 0);
        assert_eq!(TextField::index_at(&edges, 2), 0);
        assert_eq!(TextField::index_at(&edges, 4), 1);
        assert_eq!(TextField::index_at(&edges, 17), 3);
        assert_eq!(TextField::index_at(&edges, 99), 3);
    }

    #[test]
    fn scroll_bar_thumb_and_parts() {
        let mut b = ScrollBar { pos: 0, page: 10, total: 100 };
        // A 216-pixel bar with 16-pixel arrows: a 184-pixel track.
        assert_eq!(b.thumb(216, 16), (16, 18));
        assert_eq!(b.part(5, 216, 16), ScrollPart::Up);
        assert_eq!(b.part(20, 216, 16), ScrollPart::Thumb);
        assert_eq!(b.part(100, 216, 16), ScrollPart::PageDown);
        assert_eq!(b.part(210, 216, 16), ScrollPart::Down);
        b.set_pos(90);
        assert_eq!(b.thumb(216, 16), (16 + 166, 18), "at the end the thumb touches the down arrow");
        assert_eq!(b.part(20, 216, 16), ScrollPart::PageUp);
        b.apply(ScrollPart::PageDown);
        assert_eq!(b.pos, 90, "clamped");
        b.apply(ScrollPart::PageUp);
        assert_eq!(b.pos, 80);
        // Dragging the thumb the whole track reaches the end.
        assert_eq!(b.drag(0, 1000, 216, 16), 90);
        assert_eq!(b.drag(90, -1000, 216, 16), 0);
        b.show(5);
        assert_eq!(b.pos, 5);
        b.show(30);
        assert_eq!(b.pos, 21);
    }

    #[test]
    fn small_content_needs_no_scrolling() {
        let b = ScrollBar { pos: 0, page: 10, total: 4 };
        assert_eq!(b.max_pos(), 0);
        assert_eq!(b.thumb(100, 16), (16, 68));
    }

    #[test]
    fn numbers_as_fields_show_them() {
        assert_eq!(format_number(683.0), "683");
        assert_eq!(format_number(9.486_111), "9.49");
        assert_eq!(format_number(2.5), "2.5");
        assert_eq!(format_number(-90.0), "-90");
    }

    #[test]
    fn mnemonics() {
        assert_eq!(mnemonic("&Flip horizontal"), Some('f'));
        assert_eq!(mnemonic("Flip &vertical"), Some('v'));
        assert_eq!(mnemonic("No mnemonic"), None);
        assert_eq!(mnemonic("A && B"), None);
    }
}
