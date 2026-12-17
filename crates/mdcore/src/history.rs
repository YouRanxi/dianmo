//! Undo / redo history.
//!
//! State-based snapshots stored in a bounded VecDeque with a total byte budget.
//!
//! There is deliberately no coalescing here: each `record` is one undo step, so
//! the caller decides the granularity (the editor sends one request per burst of
//! typing, which is what keeps the 200-entry cap from being eaten by keystrokes).

use std::collections::VecDeque;

const DEFAULT_MAX_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug)]
pub struct History {
    undo: VecDeque<String>,
    redo: Vec<String>,
    cap: usize,
    used_bytes: usize,
    max_bytes: usize,
}

impl Default for History {
    fn default() -> Self {
        History::new(200)
    }
}

impl History {
    pub fn new(cap: usize) -> Self {
        History {
            undo: VecDeque::new(),
            redo: Vec::new(),
            cap: cap.max(1),
            used_bytes: 0,
            max_bytes: DEFAULT_MAX_BYTES,
        }
    }

    pub fn record(&mut self, previous: &str) {
        if self.undo.back().map(|s| s.as_str()) == Some(previous) {
            self.redo.clear();
            return;
        }
        self.used_bytes += previous.len();
        self.undo.push_back(previous.to_string());
        while self.undo.len() > self.cap || (self.undo.len() > 1 && self.used_bytes > self.max_bytes) {
            if let Some(evicted) = self.undo.pop_front() {
                self.used_bytes = self.used_bytes.saturating_sub(evicted.len());
            }
        }
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self, current: &str) -> Option<String> {
        let prev = self.undo.pop_back()?;
        self.used_bytes = self.used_bytes.saturating_sub(prev.len());
        self.redo.push(current.to_string());
        Some(prev)
    }

    pub fn redo(&mut self, current: &str) -> Option<String> {
        let next = self.redo.pop()?;
        self.used_bytes += current.len();
        self.undo.push_back(current.to_string());
        Some(next)
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.used_bytes = 0;
    }

    pub fn depth(&self) -> (usize, usize) {
        (self.undo.len(), self.redo.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_redo_roundtrip() {
        let mut h = History::new(10);
        let mut cur = "a".to_string();
        h.record(&cur);
        cur = "ab".to_string();
        let back = h.undo(&cur).unwrap();
        assert_eq!(back, "a");
        let fwd = h.redo(&back).unwrap();
        assert_eq!(fwd, "ab");
    }

    #[test]
    fn cap_is_enforced() {
        let mut h = History::new(2);
        for i in 0..5 {
            h.record(&format!("{}", i));
        }
        assert_eq!(h.depth().0, 2);
    }
}
