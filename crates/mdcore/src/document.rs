//! Document storage: text, line index, and the invariants the editor relies on.

/// A markdown document held as normalized text (LF line endings) plus a line index.
///
/// The editor's core invariant is that the rendered DOM contains exactly the
/// source characters of every line (hidden markers stay text nodes), so a DOM
/// read-back is a lossless model update. That is why the line index is the
/// primary structure here instead of a token tree.
#[derive(Debug, Clone, Default)]
pub struct Doc {
    text: String,
    line_starts: Vec<usize>,
    crlf: bool,
}

impl Doc {
    pub fn new(raw: &str) -> Self {
        let crlf = raw.contains("\r\n");
        let text = raw.replace("\r\n", "\n").replace('\r', "\n");
        let mut d = Doc { text, line_starts: Vec::new(), crlf };
        d.reindex();
        d
    }

    fn reindex(&mut self) {
        self.line_starts.clear();
        self.line_starts.push(0);
        for (i, b) in self.text.bytes().enumerate() {
            if b == b'\n' {
                self.line_starts.push(i + 1);
            }
        }
    }

    pub fn replace(&mut self, raw: &str) {
        let crlf = raw.contains("\r\n") || self.crlf;
        if raw.contains('\r') {
            self.text = raw.replace("\r\n", "\n").replace('\r', "\n");
        } else {
            // The common case (the editor always posts LF text): two full
            // `replace` passes allocated a fresh copy of a million-character
            // document on every keystroke for nothing.
            self.text.clear();
            self.text.push_str(raw);
        }
        self.crlf = crlf;
        self.reindex();
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn uses_crlf(&self) -> bool {
        self.crlf
    }

    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    pub fn line(&self, i: usize) -> &str {
        let start = match self.line_starts.get(i) {
            Some(s) => *s,
            None => return "",
        };
        let end = match self.line_starts.get(i + 1) {
            Some(next) => next.saturating_sub(1),
            None => self.text.len(),
        };
        &self.text[start..end]
    }

    pub fn lines(&self) -> Vec<&str> {
        (0..self.line_count()).map(|i| self.line(i)).collect()
    }

    pub fn line_offset(&self, i: usize) -> usize {
        *self.line_starts.get(i).unwrap_or(&self.text.len())
    }

    /// Byte offset of every line start, for callers that diff two documents.
    pub fn line_starts(&self) -> &[usize] {
        &self.line_starts
    }

    pub fn line_of_offset(&self, offset: usize) -> usize {
        match self.line_starts.binary_search(&offset) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        }
    }

    pub fn to_disk_string(&self) -> String {
        if self.crlf {
            self.text.replace('\n', "\r\n")
        } else {
            self.text.clone()
        }
    }

    pub fn char_len(&self) -> usize {
        self.text.chars().count()
    }
}
