// ADR: Sam-ADR-013
//! The chat input's text and caret.

/// The text being typed and where the caret sits in it.
///
/// `caret` is a byte index that always lies on a character boundary.
#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    text: String,
    caret: usize,
}

impl Draft {
    /// Args:
    ///     text: The starting text; the caret is placed after it.
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let caret = text.len();
        Self { text, caret }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    /// Moves the caret to `index`, clamped to the text and snapped back to a boundary.
    pub fn set_caret(&mut self, index: usize) {
        let mut index = index.min(self.text.len());
        while !self.text.is_char_boundary(index) {
            index -= 1;
        }
        self.caret = index;
    }

    pub fn insert(&mut self, inserted: &str) {
        self.text.insert_str(self.caret, inserted);
        self.caret += inserted.len();
    }

    pub fn backspace(&mut self) {
        if let Some(previous) = self.text[..self.caret].chars().next_back() {
            let start = self.caret - previous.len_utf8();
            self.text.replace_range(start..self.caret, "");
            self.caret = start;
        }
    }

    pub fn delete_forward(&mut self) {
        if let Some(next) = self.text[self.caret..].chars().next() {
            self.text
                .replace_range(self.caret..self.caret + next.len_utf8(), "");
        }
    }

    pub fn move_left(&mut self) {
        if let Some(previous) = self.text[..self.caret].chars().next_back() {
            self.caret -= previous.len_utf8();
        }
    }

    pub fn move_right(&mut self) {
        if let Some(next) = self.text[self.caret..].chars().next() {
            self.caret += next.len_utf8();
        }
    }

    pub fn home(&mut self) {
        self.caret = self.line_start();
    }

    pub fn end(&mut self) {
        self.caret = self.line_end();
    }

    /// Moves to the same column on the previous line, or the start of the text on the first.
    pub fn up(&mut self) {
        let start = self.line_start();
        if start == 0 {
            self.caret = 0;
            return;
        }
        let column = self.text[start..self.caret].chars().count();
        let previous_start = self.text[..start - 1].rfind('\n').map_or(0, |i| i + 1);
        self.caret = self.column_in(previous_start, start - 1, column);
    }

    /// Moves to the same column on the next line, or the end of the text on the last.
    pub fn down(&mut self) {
        let end = self.line_end();
        if end == self.text.len() {
            self.caret = end;
            return;
        }
        let column = self.text[self.line_start()..self.caret].chars().count();
        let next_start = end + 1;
        let next_end = self.text[next_start..]
            .find('\n')
            .map_or(self.text.len(), |i| next_start + i);
        self.caret = self.column_in(next_start, next_end, column);
    }

    /// Replaces `range` (byte offsets, clamped and snapped to boundaries) with `replacement`
    /// and puts the caret after it.
    pub fn replace_range(&mut self, range: std::ops::Range<usize>, replacement: &str) {
        let snap = |index: usize| {
            let mut index = index.min(self.text.len());
            while !self.text.is_char_boundary(index) {
                index -= 1;
            }
            index
        };
        let (start, end) = (snap(range.start), snap(range.end).max(snap(range.start)));
        self.text.replace_range(start..end, replacement);
        self.caret = start + replacement.len();
    }

    /// Converts a UTF-16 offset (what macOS text input uses) to a byte offset, clamped to the text.
    pub fn utf16_to_utf8(&self, utf16: usize) -> usize {
        let mut seen = 0;
        for (offset, character) in self.text.char_indices() {
            if seen >= utf16 {
                return offset;
            }
            seen += character.len_utf16();
        }
        self.text.len()
    }

    /// Converts a byte offset to a UTF-16 offset.
    pub fn utf8_to_utf16(&self, utf8: usize) -> usize {
        self.text
            .char_indices()
            .take_while(|(offset, _)| *offset < utf8)
            .map(|(_, character)| character.len_utf16())
            .sum()
    }

    fn line_start(&self) -> usize {
        self.text[..self.caret].rfind('\n').map_or(0, |i| i + 1)
    }

    fn line_end(&self) -> usize {
        self.text[self.caret..]
            .find('\n')
            .map_or(self.text.len(), |i| self.caret + i)
    }

    fn column_in(&self, start: usize, end: usize, column: usize) -> usize {
        self.text[start..end]
            .char_indices()
            .nth(column)
            .map_or(end, |(offset, _)| start + offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(text: &str) -> Draft {
        Draft::new(text)
    }

    #[test]
    fn insert_should_add_at_the_caret_and_advance_it() {
        let mut d = draft("hello");
        d.move_left();
        d.move_left();
        d.insert("XY");
        assert_eq!(d.text(), "helXYlo");
        assert_eq!(d.caret(), 5);
    }

    #[test]
    fn a_new_draft_should_put_the_caret_at_the_end() {
        assert_eq!(draft("abc").caret(), 3);
    }

    #[test]
    fn backspace_at_the_start_should_do_nothing() {
        let mut d = draft("a");
        d.home();
        d.backspace();
        assert_eq!(d.text(), "a");
        assert_eq!(d.caret(), 0);
    }

    #[test]
    fn delete_at_the_end_should_do_nothing() {
        let mut d = draft("a");
        d.delete_forward();
        assert_eq!(d.text(), "a");
    }

    #[test]
    fn delete_should_remove_the_character_after_the_caret() {
        let mut d = draft("abc");
        d.home();
        d.delete_forward();
        assert_eq!(d.text(), "bc");
        assert_eq!(d.caret(), 0);
    }

    #[test]
    fn backspace_should_remove_a_whole_multibyte_character() {
        let mut d = draft("aé😀");
        d.backspace();
        assert_eq!(d.text(), "aé");
        d.backspace();
        assert_eq!(d.text(), "a");
        assert_eq!(d.caret(), 1);
    }

    #[test]
    fn moving_should_stop_at_both_ends_and_never_split_a_character() {
        let mut d = draft("é😀");
        d.move_right();
        assert_eq!(d.caret(), d.text().len());
        d.move_left();
        assert_eq!(d.caret(), "é".len());
        d.move_left();
        d.move_left();
        assert_eq!(d.caret(), 0);
    }

    #[test]
    fn home_and_end_should_act_on_the_current_line() {
        let mut d = draft("one\ntwo\nthree");
        d.move_left();
        d.move_left();
        d.home();
        assert_eq!(d.caret(), "one\ntwo\n".len());
        d.end();
        assert_eq!(d.caret(), d.text().len());
        d.up();
        d.end();
        assert_eq!(d.caret(), "one\ntwo".len());
    }

    #[test]
    fn a_newline_should_move_the_caret_after_it() {
        let mut d = draft("ab");
        d.move_left();
        d.insert("\n");
        assert_eq!(d.text(), "a\nb");
        assert_eq!(d.caret(), 2);
    }

    #[test]
    fn up_and_down_should_keep_the_column_and_clamp_on_short_lines() {
        let mut d = draft("abcd\nx\nefgh");
        d.set_caret(3);
        d.down();
        assert_eq!(d.caret(), "abcd\nx".len());
        d.down();
        assert_eq!(d.caret(), "abcd\nx\ne".len());
        d.up();
        assert_eq!(d.caret(), "abcd\nx".len());
        d.up();
        assert_eq!(d.caret(), 1);
        d.up();
        assert_eq!(d.caret(), 0);
        d.down();
        d.down();
        d.down();
        assert_eq!(d.caret(), d.text().len());
    }

    #[test]
    fn replace_range_should_replace_and_put_the_caret_after_the_new_text() {
        let mut d = draft("hello world");
        d.replace_range(0..5, "bye");
        assert_eq!(d.text(), "bye world");
        assert_eq!(d.caret(), 3);
    }

    #[test]
    fn replace_range_should_clamp_an_out_of_bounds_range() {
        let mut d = draft("ab");
        d.replace_range(1..99, "Z");
        assert_eq!(d.text(), "aZ");
    }

    #[test]
    fn utf16_offsets_should_round_trip_multibyte_text() {
        let d = draft("a😀é");
        assert_eq!(d.utf8_to_utf16(0), 0);
        assert_eq!(d.utf8_to_utf16(1), 1);
        assert_eq!(d.utf8_to_utf16(5), 3);
        assert_eq!(d.utf8_to_utf16(d.text().len()), 4);
        assert_eq!(d.utf16_to_utf8(3), 5);
        assert_eq!(d.utf16_to_utf8(4), d.text().len());
        assert_eq!(d.utf16_to_utf8(99), d.text().len());
    }

    #[test]
    fn set_caret_should_clamp_and_snap_to_a_character_boundary() {
        let mut d = draft("é");
        d.set_caret(1);
        assert_eq!(d.caret(), 0);
        d.set_caret(99);
        assert_eq!(d.caret(), 2);
    }
}
