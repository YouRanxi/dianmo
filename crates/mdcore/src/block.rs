//! Line-oriented block classification.
//!
//! A document is modelled as a sequence of "end blocks" (md-p, md-heading,
//! md-fences, md-math-block and friends) rather than a deep tree, which is what
//! makes instant rendering and incremental editing cheap. This module builds
//! that shape: a flat vector of blocks with inclusive line ranges.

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

#[derive(Debug, Clone, PartialEq, Eq)]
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
    if c == TICK && t[len..].contains(TICK) {
        return None;
    }
    let info = t[len..].trim().to_string();
    Some((c, len, info))
}

pub fn is_rule(line: &str) -> bool {
    let t = line.trim();
    let c = match t.chars().next() {
        Some(ch) if ch == '-' || ch == '*' || ch == '_' => ch,
        _ => return false,
    };
    t.chars().all(|x| x == c || x == ' ') && t.chars().filter(|&x| x == c).count() >= 3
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
    if rest.len() < 3 || !matches!(rest.as_bytes().get(3), None | Some(b' ' | b'\t')) {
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
    if t.starts_with("<!--") {
        return true;
    }
    let Some(close) = t[1..].find('>') else {
        return false;
    };
    let inside = &t[1..1 + close];
    let after = inside.strip_prefix('/').unwrap_or(inside);
    let mut bytes = after.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !first.is_ascii_alphabetic() {
        return false;
    }
    let name_len = 1 + after[1..]
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
        .count();
    let name = &after[..name_len];
    if ["http", "https", "mailto", "ftp"].iter().any(|s| name.eq_ignore_ascii_case(s)) {
        return false;
    }
    let rest = &after[name_len..];
    if rest.is_empty() {
        return true;
    }
    if inside.starts_with('/') {
        return rest.trim().is_empty();
    }
    if rest.starts_with('@') {
        return false;
    }
    let first_rest = rest.as_bytes()[0];
    if matches!(first_rest, b' ' | b'\t') {
        return true;
    }
    first_rest == b'/' && rest[1..].trim().is_empty()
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
    let n = lines.len();
    let mut out: Vec<Block> = Vec::new();
    let mut i = 0usize;
    while i < n {
        let (b, next) = parse_block_at(lines, i);
        out.push(b);
        i = next.max(i + 1);
    }
    out
}

/// Classify the single block that starts at line `i`, and return it with the
/// index of the line that follows it.
///
/// This is the whole of `parse_blocks`'s grammar, factored out so a parse can be
/// resumed at any line: the classification only ever reads `lines[i..]`, and the
/// lookahead it does (a fence's closing line, a table's rows) never reaches past
/// the block it returns. A block therefore depends on the line it starts at and
/// on nothing before it — which is what makes the incremental reparse in
/// `incremental` sound.
pub fn parse_block_at(lines: &[&str], i: usize) -> (Block, usize) {
    let n = lines.len();
    let line = lines[i];
    let trim = line.trim();
    let indent = indent_width(line);

    // YAML front matter only when it opens on line 0.
    if i == 0 && trim == "---" {
        if let Some(close) = (1..n).find(|&j| {
            let t = lines[j].trim();
            t == "---" || t == "..."
        }) {
            return (Block { kind: BlockKind::FrontMatter, start: 0, end: close, indent: 0 }, close + 1);
        }
    }

    if trim.is_empty() {
        return (Block::newb(BlockKind::Blank, i, indent), i + 1);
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
        return (Block { kind: BlockKind::Fence { info, fence: fc, len: flen }, start: i, end, indent }, end + 1);
    }

    if trim == "$$" || (trim.starts_with("$$") && trim.ends_with("$$") && trim.len() >= 4) {
        if trim != "$$" && !trim[2..trim.len() - 2].contains("$$") {
            return (Block::newb(BlockKind::Math, i, indent), i + 1);
        }
        if trim != "$$" && trim[2..trim.len() - 2].contains("$$") {
            // Multiple inline display formulas on one line (e.g. `$$a$$ + $$b$$`) belong to inline math.
        } else {
            let mut j = i + 1;
            let mut end = n.saturating_sub(1).max(i);
            while j < n {
                if lines[j].trim_end().ends_with("$$") {
                    end = j;
                    break;
                }
                j += 1;
            }
            return (Block { kind: BlockKind::Math, start: i, end, indent }, end + 1);
        }
    }

    if is_rule(line) {
        return (Block::newb(BlockKind::Rule, i, indent), i + 1);
    }

    if let Some(level) = heading_level(line) {
        return (Block::newb(BlockKind::Heading(level), i, indent), i + 1);
    }

    if trim.starts_with('>') {
        return (Block::newb(BlockKind::Quote, i, indent), i + 1);
    }

    if let Some(checked) = task_marker(line) {
        return (Block::newb(BlockKind::Task { checked }, i, indent), i + 1);
    }

    if ordered_marker(line) {
        return (Block::newb(BlockKind::Ordered, i, indent), i + 1);
    }

    if bullet_marker(line) {
        return (Block::newb(BlockKind::Bullet, i, indent), i + 1);
    }

    if is_toc(line) {
        return (Block::newb(BlockKind::Toc, i, indent), i + 1);
    }

    if is_footnote_def(line) {
        return (Block::newb(BlockKind::FootnoteDef, i, indent), i + 1);
    }

    // Table: header row followed by a delimiter row.
    if trim.contains('|') && i + 1 < n && table_delimiter(lines[i + 1]) && lines[i + 1].contains('|') {
        let mut j = i + 1;
        while j + 1 < n && !lines[j + 1].trim().is_empty() && lines[j + 1].trim().contains('|') {
            j += 1;
        }
        return (Block { kind: BlockKind::Table, start: i, end: j, indent }, j + 1);
    }

    if looks_like_html(line) {
        let mut j = i;
        while j + 1 < n && !lines[j + 1].trim().is_empty() {
            j += 1;
        }
        return (Block { kind: BlockKind::Html, start: i, end: j, indent }, j + 1);
    }

    (Block::newb(BlockKind::Paragraph, i, indent), i + 1)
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
