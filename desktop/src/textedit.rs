//! 单元格里的小编辑框：文字、光标、选区。
#[derive(Default, Clone)]
pub struct TextEdit {
    pub text: String,
    pub caret: usize,
    pub anchor: usize,
}
impl TextEdit {
    pub fn new(text: String) -> Self {
        let n = text.len();
        TextEdit { text, caret: n, anchor: n }
    }
    pub fn range(&self) -> std::ops::Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }
    pub fn insert(&mut self, s: &str) {
        let r = self.range();
        self.text.replace_range(r.clone(), s);
        self.caret = r.start + s.len();
        self.anchor = self.caret;
    }
    fn prev(&self) -> usize {
        self.text[..self.caret].char_indices().next_back().map_or(0, |c| c.0)
    }
    fn next(&self) -> usize {
        self.text[self.caret..].chars().next().map_or(self.caret, |c| self.caret + c.len_utf8())
    }
    pub fn delete(&mut self, back: bool) {
        if self.range().is_empty() {
            self.anchor = if back { self.prev() } else { self.next() };
        }
        self.insert("");
    }
    pub fn go(&mut self, to: usize, extend: bool) {
        self.caret = to.min(self.text.len());
        if !extend { self.anchor = self.caret; }
    }
    pub fn step(&mut self, right: bool, extend: bool) {
        let r = self.range();
        let to = match (r.is_empty() || extend, right) {
            (true, true) => self.next(),
            (true, false) => self.prev(),
            (false, true) => r.end,
            (false, false) => r.start,
        };
        self.go(to, extend);
    }
}
