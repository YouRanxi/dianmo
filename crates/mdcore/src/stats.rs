//! Word / character statistics, CJK aware.

use serde::Serialize;

use crate::document::Doc;

#[derive(Debug, Clone, Serialize, PartialEq, Eq, Default)]
pub struct Stats {
    pub words: usize,
    pub chars: usize,
    pub cjk: usize,
    pub lines: usize,
    pub minutes: usize,
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF |
        0x3040..=0x30FF | 0xAC00..=0xD7AF)
}

pub fn compute(doc: &Doc) -> Stats {
    let text = doc.text();
    let mut words = 0usize;
    let mut cjk = 0usize;
    let mut in_word = false;
    for c in text.chars() {
        if is_cjk(c) {
            cjk += 1;
            words += 1;
            in_word = false;
        } else if c.is_whitespace() {
            in_word = false;
        } else if !in_word {
            in_word = true;
            words += 1;
        }
    }
    let chars = text.chars().count();
    let minutes = if words == 0 { 0 } else { ((words as f64) / 280.0).ceil() as usize };
    Stats { words, chars, cjk, lines: doc.line_count(), minutes }
}
