//! Line-oriented block classification.
//!
//! A document is modeled as a sequence of "end blocks" (the shipped renderer
//! carries md-end-block, md-p, md-heading, md-fences, md-math-block and friends)
//! rather than a deep tree, which is what makes instant rendering and
//! incremental editing cheap. This module reproduces that shape: a flat vector
//! of blocks with inclusive line ranges.

/// The ASCII backtick, written as an escape so tooling round-trips cleanly.
pub const TICK: char = '\u{60}';

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockKind {
    FrontMatter,
    Heading(u8),
    Paragraph,
    Bullet,
    Ordered,
    Task { checked: bool },
    Fence { info: String, fence: char, len: usize },
    Math,
    Html,
    Table,
    Rule,
    Quote,
    FootnoteDef,
    Toc,
    Blank,
}

#[derive(Debug, Clone)]
pub struct Block {
    pub kind: BlockKind,
    /// Inclusive 0-based line range.
    pub start: usize,
    pub end: usize,
    pub indent: usize,
}

impl Block {
    fn newb(kind: BlockKind, line: usize, indent: usize) -> Self {
        Block { kind, start: line, end: line, indent }
    }
}

pub fn indent_width(line: &str) -> usize {
    let mut w = 0;
    for c in line.chars() {
        match c {
            ' ' => w += 1,
            '\t' => w += 4,
            _ => break,
        }
    }
    w
}

pub fn is_fence_open(line: &str) -> Option<(char, usize, String)> {
    let t = line.trim_start();
    let c = t.chars().next()?;
    if c != TICK && c != '~' {
        return None;
    }
    let len = t.chars().take_while(|&x| x == c).count();
    if len < 3 {
        return None;
    }
    let info = t[len..].trim().to_string();
    Some((c, len, info))
}

pub fn is_rule(line: &str) -> bool {
    let t = line.trim();
    if t.len() < 3 {
        return false;
    }
    let c = t.chars().next().unwrap_or(' ');
    if c != '-' && c != '*' && c != '_' {
        return false;
    }
    t.chars().all(|x| x == c || x == ' ')
}

pub fn heading_level(line: &str) -> Option<u8> {
    let t = line.trim_start();
    let n = t.chars().take_while(|&c| c == '#').count();
    if n == 0 || n > 6 {
        return None;
    }
    let rest = &t[n..];
    if rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t') {
        Some(n as u8)
    } else {
        None
    }
}

pub fn task_marker(line: &str) -> Option<bool> {
    let t = line.trim_start();
    let rest = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")).or_else(|| t.strip_prefix("+ "))?;
    if rest.len() < 3 {
        return None;
    }
    let head: String = rest.chars().take(3).collect();
    if head.eq_ignore_ascii_case("[ ]") {
        Some(false)
    } else if head.eq_ignore_ascii_case("[x]") {
        Some(true)
    } else {
        None
    }
}

pub fn ordered_marker(line: &str) -> bool {
    let t = line.trim_start();
    let digits: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || digits.len() > 9 {
        return false;
    }
    let rest = &t[digits.len()..];
    rest.starts_with(". ") || rest.starts_with(") ")
}

fn bullet_marker(line: &str) -> bool {
    let t = line.trim_start();
    (t.starts_with("- ") || t.starts_with("* ") || t.starts_with("+ ")) && !is_rule(t)
}

/// True when the line is a table delimiter row such as |---|:--:|.
fn table_delimiter(line: &str) -> bool {
    let t = line.trim();
    if !t.contains('|') || !t.contains('-') {
        return false;
    }
    t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

fn looks_like_html(line: &str) -> bool {
    let t = line.trim_start();
    if !t.starts_with('<') {
        return false;
    }
    let mut it = t[1..].chars();
    match it.next() {
        Some('/') => it.next().map(|c| c.is_ascii_alphabetic()).unwrap_or(false),
        Some(c) if c.is_ascii_alphabetic() => {
            let name: String = std::iter::once(c)
                .chain(it.take_while(|c| c.is_ascii_alphanumeric() || *c == '-'))
                .collect();
            !name.is_empty() && !["http", "https", "mailto", "ftp"].contains(&name.as_str())
        }
        _ => false,
    }
}

pub fn is_footnote_def(line: &str) -> bool {
    let t = line.trim_start();
    if !t.starts_with("[^") {
        return false;
    }
    match t.find("]:") {
        Some(i) => i > 2 && !t[2..i].contains(']'),
        None => false,
    }
}

pub fn is_toc(line: &str) -> bool {
    line.trim().eq_ignore_ascii_case("[toc]")
}

/// Parse the whole document into blocks.
pub fn parse_blocks(lines: &[&str]) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let n = lines.len();
    let mut i = 0usize;

    // YAML front matter only when it opens on line 0.
    if n > 0 && lines[0].trim() == "---" {
        if let Some(close) = (1..n).find(|&j| {
            let t = lines[j].trim();
            t == "---" || t == "..."
        }) {
            out.push(Block { kind: BlockKind::FrontMatter, start: 0, end: close, indent: 0 });
            i = close + 1;
        }
    }

    while i < n {
        let line = lines[i];
        let trim = line.trim();
        let indent = indent_width(line);

        if trim.is_empty() {
            out.push(Block::newb(BlockKind::Blank, i, indent));
            i += 1;
            continue;
        }

        if let Some((fc, flen, info)) = is_fence_open(line) {
            let mut j = i + 1;
            let mut closed = None;
            while j < n {
                let t = lines[j].trim_start();
                let run = t.chars().take_while(|&c| c == fc).count();
                if run >= flen && t[run..].trim().is_empty() {
                    closed = Some(j);
                    break;
                }
                j += 1;
            }
            let end = closed.unwrap_or_else(|| n.saturating_sub(1).max(i));
            out.push(Block { kind: BlockKind::Fence { info, fence: fc, len: flen }, start: i, end, indent });
            i = end + 1;
            continue;
        }

        if trim == "$$" || (trim.starts_with("$$") && trim.ends_with("$$") && trim.len() >= 4) {
            if trim != "$$" {
                out.push(Block::newb(BlockKind::Math, i, indent));
                i += 1;
                continue;
            }
            let mut j = i + 1;
            let mut end = n.saturating_sub(1).max(i);
            while j < n {
                if lines[j].trim_end().ends_with("$$") {
                    end = j;
                    break;
                }
                j += 1;
            }
            out.push(Block { kind: BlockKind::Math, start: i, end, indent });
            i = end + 1;
            continue;
        }

        if is_rule(line) {
            out.push(Block::newb(BlockKind::Rule, i, indent));
            i += 1;
            continue;
        }

        if let Some(level) = heading_level(line) {
            out.push(Block::newb(BlockKind::Heading(level), i, indent));
            i += 1;
            continue;
        }

        if trim.starts_with('>') {
            out.push(Block::newb(BlockKind::Quote, i, indent));
            i += 1;
            continue;
        }

        if let Some(checked) = task_marker(line) {
            out.push(Block::newb(BlockKind::Task { checked }, i, indent));
            i += 1;
            continue;
        }

        if ordered_marker(line) {
            out.push(Block::newb(BlockKind::Ordered, i, indent));
            i += 1;
            continue;
        }

        if bullet_marker(line) {
            out.push(Block::newb(BlockKind::Bullet, i, indent));
            i += 1;
            continue;
        }

        if is_toc(line) {
            out.push(Block::newb(BlockKind::Toc, i, indent));
            i += 1;
            continue;
        }

        if is_footnote_def(line) {
            out.push(Block::newb(BlockKind::FootnoteDef, i, indent));
            i += 1;
            continue;
        }

        // Table: header row followed by a delimiter row.
        if trim.contains('|') && i + 1 < n && table_delimiter(lines[i + 1]) && lines[i + 1].contains('|') {
            let mut j = i + 1;
            while j + 1 < n && !lines[j + 1].trim().is_empty() && lines[j + 1].trim().contains('|') {
                j += 1;
            }
            out.push(Block { kind: BlockKind::Table, start: i, end: j, indent });
            i = j + 1;
            continue;
        }

        if looks_like_html(line) {
            let mut j = i;
            while j + 1 < n && !lines[j + 1].trim().is_empty() {
                j += 1;
            }
            out.push(Block { kind: BlockKind::Html, start: i, end: j, indent });
            i = j + 1;
            continue;
        }

        out.push(Block::newb(BlockKind::Paragraph, i, indent));
        i += 1;
    }

    out
}

/// Per-line role inside its block, used by the renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Single,
    Open,
    Body,
    Close,
}

/// Map every line to its block index and role.
pub fn line_roles(blocks: &[Block], line_count: usize) -> Vec<(usize, Role)> {
    let mut map = vec![(usize::MAX, Role::Single); line_count];
    for (bi, b) in blocks.iter().enumerate() {
        if b.start > b.end {
            continue;
        }
        let multi = b.end > b.start;
        for l in b.start..=b.end.min(line_count.saturating_sub(1)) {
            let role = if !multi {
                Role::Single
            } else if l == b.start {
                Role::Open
            } else if l == b.end {
                Role::Close
            } else {
                Role::Body
            };
            map[l] = (bi, role);
        }
    }
    map
}
