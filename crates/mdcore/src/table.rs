//! Markdown table model: parse, normalise, edit, serialise.
//!
//! The editor keeps a table as rows of plain cell text plus a per-column
//! alignment, and serialises back to GitHub-flavoured pipe syntax with padded
//! columns so the source stays readable (and diff-friendly) after every edit.
//! Cell text is *not* re-parsed: inline markup survives the round trip verbatim.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Align {
    None,
    Left,
    Center,
    Right,
}

impl Default for Align {
    fn default() -> Self {
        Align::None
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Table {
    pub align: Vec<Align>,
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

/// Split one pipe row, honouring escaped pipes (\\|) and optional outer pipes.
pub fn split_row(line: &str) -> Vec<String> {
    let t = line.trim();
    let mut cells: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut chars = t.chars().peekable();
    let mut last_was_sep = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let mut bs = 1usize;
                while matches!(chars.peek(), Some('\\')) {
                    chars.next();
                    bs += 1;
                }
                if matches!(chars.peek(), Some('|')) {
                    for _ in 0..(bs / 2) {
                        cur.push('\\');
                    }
                    if bs % 2 == 1 {
                        chars.next();
                        cur.push('|');
                        last_was_sep = false;
                    } else {
                        last_was_sep = false;
                    }
                    continue;
                }
                for _ in 0..bs {
                    cur.push('\\');
                }
                last_was_sep = false;
            }
            '|' => {
                cells.push(std::mem::take(&mut cur));
                last_was_sep = true;
            }
            _ => {
                cur.push(c);
                last_was_sep = false;
            }
        }
    }
    cells.push(cur);
    if t.starts_with('|') && !cells.is_empty() {
        cells.remove(0);
    }
    if last_was_sep && !cells.is_empty() {
        cells.pop();
    }
    cells.into_iter().map(|c| c.trim().to_string()).collect()
}

fn is_delimiter(line: &str) -> bool {
    let t = line.trim();
    if !t.contains('|') || !t.contains('-') {
        return false;
    }
    t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

fn parse_align(cell: &str) -> Align {
    let t = cell.trim();
    let left = t.starts_with(':');
    let right = t.ends_with(':');
    match (left, right) {
        (true, true) => Align::Center,
        (true, false) => Align::Left,
        (false, true) => Align::Right,
        (false, false) => Align::None,
    }
}

/// Parse a table block. Returns None when the lines are not a table.
pub fn parse(lines: &[&str]) -> Option<Table> {
    if lines.len() < 2 || !is_delimiter(lines[1]) {
        return None;
    }
    let header = split_row(lines[0]);
    if header.is_empty() {
        return None;
    }
    let align: Vec<Align> = split_row(lines[1]).iter().map(|c| parse_align(c)).collect();
    let mut align = align;
    let mut rows: Vec<Vec<String>> = Vec::new();
    for line in &lines[2..] {
        if line.trim().is_empty() {
            break;
        }
        rows.push(split_row(line));
    }
    let cols = header.len().max(align.len()).max(rows.iter().map(|r| r.len()).max().unwrap_or(0));
    align.resize(cols, Align::None);
    let mut header = header;
    header.resize(cols, String::new());
    for r in rows.iter_mut() {
        r.resize(cols, String::new());
    }
    Some(Table { align, header, rows })
}

/// Display width: CJK and fullwidth forms count as two columns.
pub fn width(s: &str) -> usize {
    s.chars()
        .map(|c| {
            let u = c as u32;
            let wide = matches!(u,
                0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 |
                0xF900..=0xFAFF | 0xFE30..=0xFE6F | 0xFF00..=0xFF60 |
                0xFFE0..=0xFFE6 | 0x1F300..=0x1FAFF);
            if wide { 2 } else { 1 }
        })
        .sum()
}

fn escape(cell: &str) -> String {
    let cleaned = cell.replace('\r', " ").replace('\n', " ");
    let mut out = String::with_capacity(cleaned.len());
    let chars: Vec<char> = cleaned.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' {
            let mut j = i;
            while j < chars.len() && chars[j] == '\\' {
                j += 1;
            }
            let bs = j - i;
            if j < chars.len() && chars[j] == '|' {
                for _ in 0..(bs * 2 + 1) {
                    out.push('\\');
                }
                out.push('|');
                i = j + 1;
            } else {
                for _ in 0..bs {
                    out.push('\\');
                }
                i = j;
            }
        } else if chars[i] == '|' {
            out.push_str("\\|");
            i += 1;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

impl Table {
    pub fn cols(&self) -> usize {
        self.header.len().max(self.rows.iter().map(|r| r.len()).max().unwrap_or(0)).max(self.align.len())
    }

    pub fn normalize(&mut self) {
        let cols = self.cols().max(1);
        self.header.resize(cols, String::new());
        self.align.resize(cols, Align::None);
        for r in self.rows.iter_mut() {
            r.resize(cols, String::new());
        }
    }

    pub fn cell(&self, row: usize, col: usize) -> &str {
        if row == 0 {
            self.header.get(col).map(|s| s.as_str()).unwrap_or("")
        } else {
            self.rows
                .get(row - 1)
                .and_then(|r| r.get(col))
                .map(|s| s.as_str())
                .unwrap_or("")
        }
    }

    pub fn set_cell(&mut self, row: usize, col: usize, value: &str) {
        self.normalize();
        if col >= self.cols() {
            return;
        }
        let clean = value.replace('\r', " ").replace('\n', " ");
        let trimmed = clean.trim().to_string();
        if row == 0 {
            self.header[col] = trimmed;
        } else if let Some(r) = self.rows.get_mut(row - 1) {
            r[col] = trimmed;
        }
    }

    pub fn insert_row(&mut self, at: usize) {
        self.normalize();
        let cols = self.cols();
        let at = at.min(self.rows.len());
        self.rows.insert(at, vec![String::new(); cols]);
    }

    pub fn delete_row(&mut self, at: usize) {
        if at < self.rows.len() {
            self.rows.remove(at);
        }
    }

    pub fn insert_col(&mut self, at: usize) {
        self.normalize();
        let at = at.min(self.cols());
        self.header.insert(at, String::new());
        self.align.insert(at, Align::None);
        for r in self.rows.iter_mut() {
            r.insert(at, String::new());
        }
    }

    pub fn delete_col(&mut self, at: usize) {
        self.normalize();
        if self.cols() <= 1 || at >= self.cols() {
            return;
        }
        self.header.remove(at);
        self.align.remove(at);
        for r in self.rows.iter_mut() {
            r.remove(at);
        }
    }

    pub fn set_align(&mut self, col: usize, a: Align) {
        self.normalize();
        if let Some(slot) = self.align.get_mut(col) {
            *slot = a;
        }
    }

    pub fn set_align_all(&mut self, a: Align) {
        self.normalize();
        for slot in self.align.iter_mut() {
            *slot = a;
        }
    }

    /// Serialise back to padded pipe rows (header, delimiter, body).
    ///
    /// Padding is computed on the *escaped* cell text so that a cell containing
    /// a pipe still lines up visually after the backslash is added.
    pub fn to_lines(&self) -> Vec<String> {
        let mut t = self.clone();
        t.normalize();
        let cols = t.cols();

        let header: Vec<String> = t.header.iter().map(|c| escape(c)).collect();
        let rows: Vec<Vec<String>> = t
            .rows
            .iter()
            .map(|r| r.iter().map(|c| escape(c)).collect())
            .collect();

        let mut widths = vec![3usize; cols];
        for (i, cell) in header.iter().enumerate() {
            widths[i] = widths[i].max(width(cell));
        }
        for row in &rows {
            for (i, cell) in row.iter().enumerate() {
                if i < cols {
                    widths[i] = widths[i].max(width(cell));
                }
            }
        }

        let render_cell = |cell: &str, a: Align, target: usize| -> String {
            let extra = target.saturating_sub(width(cell));
            match a {
                Align::Right => format!("{}{}", " ".repeat(extra), cell),
                Align::Center => {
                    let left = extra / 2;
                    let right = extra - left;
                    format!("{}{}{}", " ".repeat(left), cell, " ".repeat(right))
                }
                _ => format!("{}{}", cell, " ".repeat(extra)),
            }
        };

        let mut out = Vec::with_capacity(rows.len() + 2);

        let mut head = String::from("|");
        for i in 0..cols {
            head.push(' ');
            head.push_str(&render_cell(&header[i], t.align[i], widths[i]));
            head.push_str(" |");
        }
        out.push(head);

        let mut delim = String::from("|");
        for i in 0..cols {
            let w = widths[i].max(3);
            let dashes = match t.align[i] {
                Align::None => "-".repeat(w),
                Align::Left => format!(":{}", "-".repeat(w - 1)),
                Align::Right => format!("{}:", "-".repeat(w - 1)),
                Align::Center => format!(":{}:", "-".repeat(w.saturating_sub(2).max(1))),
            };
            delim.push(' ');
            delim.push_str(&dashes);
            delim.push_str(" |");
        }
        out.push(delim);

        for row in &rows {
            let mut line = String::from("|");
            for i in 0..cols {
                line.push(' ');
                line.push_str(&render_cell(&row[i], t.align[i], widths[i]));
                line.push_str(" |");
            }
            out.push(line);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &[&str] = &[
        "| 模块 | 职责 |",
        "|---|---|",
        "| block | 行级块分类 |",
        "| render | 视图载荷 |",
    ];

    #[test]
    fn parse_basic_table() {
        let t = parse(SRC).expect("table");
        assert_eq!(t.header, vec!["模块", "职责"]);
        assert_eq!(t.rows.len(), 2);
        assert_eq!(t.rows[1][1], "视图载荷");
    }

    #[test]
    fn parse_rejects_paragraphs() {
        assert!(parse(&["hello", "world"]).is_none());
    }

    #[test]
    fn roundtrip_preserves_cells() {
        let t = parse(SRC).unwrap();
        let lines = t.to_lines();
        let back = parse(&lines.iter().map(|s| s.as_str()).collect::<Vec<_>>()).unwrap();
        assert_eq!(back.header, t.header);
        assert_eq!(back.rows, t.rows);
    }

    #[test]
    fn alignment_row_roundtrips() {
        let src = ["| a | b | c |", "|:--|:-:|--:|", "| 1 | 2 | 3 |"];
        let t = parse(&src).unwrap();
        assert_eq!(t.align, vec![Align::Left, Align::Center, Align::Right]);
        let out = t.to_lines();
        assert!(out[1].contains(':'));
        let back = parse(&out.iter().map(|s| s.as_str()).collect::<Vec<_>>()).unwrap();
        assert_eq!(back.align, t.align);
    }

    #[test]
    fn columns_are_padded_to_same_display_width() {
        let t = parse(&["| a | bbbbbb |", "|---|---|", "| 中文中文 | x |"]).unwrap();
        let lines = t.to_lines();
        let widths: Vec<usize> = lines.iter().map(|l| width(l)).collect();
        assert!(widths.windows(2).all(|w| w[0] == w[1]), "{:?}", widths);
    }

    #[test]
    fn escaped_pipe_survives() {
        let t = parse(&["| a | b |", "|---|---|", "| x\\|y | z |"]).unwrap();
        assert_eq!(t.rows[0][0], "x|y");
        let out = t.to_lines();
        assert!(out[2].contains("x\\|y"));
        let back = parse(&out.iter().map(|s| s.as_str()).collect::<Vec<_>>()).unwrap();
        assert_eq!(back.rows[0][0], "x|y");
    }

    #[test]
    fn row_and_column_ops() {
        let mut t = parse(SRC).unwrap();
        t.insert_row(1);
        assert_eq!(t.rows.len(), 3);
        assert_eq!(t.rows[1], vec!["", ""]);
        t.delete_row(1);
        assert_eq!(t.rows.len(), 2);
        t.insert_col(2);
        assert_eq!(t.cols(), 3);
        t.set_cell(0, 2, "备注");
        assert_eq!(t.header[2], "备注");
        t.delete_col(2);
        assert_eq!(t.cols(), 2);
    }

    #[test]
    fn last_column_cannot_be_removed() {
        let mut t = parse(&["| only |", "|---|", "| x |"]).unwrap();
        t.delete_col(0);
        assert_eq!(t.cols(), 1);
    }

    #[test]
    fn merge_markers_roundtrip_as_text() {
        let src = ["| a | b |", "|---|---|", "| x | < |", "| ^ | y |"];
        let t = parse(&src).unwrap();
        assert_eq!(t.rows[0][1], "<");
        assert_eq!(t.rows[1][0], "^");
        let out = t.to_lines();
        let back = parse(&out.iter().map(|s| s.as_str()).collect::<Vec<_>>()).unwrap();
        assert_eq!(back.rows, t.rows);
    }

    #[test]
    fn cjk_width_is_two() {
        assert_eq!(width("中"), 2);
        assert_eq!(width("a"), 1);
        assert_eq!(width("中文a"), 5);
    }
}