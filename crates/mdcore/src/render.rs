//! View builder: turns a document into the line/run payload the front end paints.
//!
//! The output keeps every source character: markers are emitted as runs with the
//! md-marker class, which the stylesheet hides on inactive lines only. The editor
//! therefore never has to reconcile "displayed text" with "source text".

use serde::Serialize;

use crate::block::{self, line_roles, BlockKind, Role};
use crate::document::Doc;
use crate::inline::{self, SpanKind};
use crate::outline::{self, Heading};
use crate::stats::{self, Stats};

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Run {
    pub t: String,
    pub c: &'static str,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct LineView {
    pub n: usize,
    pub cls: String,
    pub runs: Vec<Run>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct BlockInfo {
    pub start: usize,
    pub end: usize,
    pub kind: &'static str,
    /// Fence language (first word of the info string), empty for other blocks.
    pub lang: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CellView {
    pub text: String,
    pub runs: Vec<Run>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TableInfo {
    pub start: usize,
    pub end: usize,
    pub align: Vec<crate::table::Align>,
    pub header: Vec<CellView>,
    pub rows: Vec<Vec<CellView>>,
    /// The raw model, kept for clients that prefer plain cells.
    pub table: crate::table::Table,
}

fn cell_view(text: &str) -> CellView {
    CellView { text: text.to_string(), runs: runs_for(text) }
}

/// A block the renderer paints as rich content (KaTeX / highlighted code) while
/// the caret is elsewhere. Editing always happens on the source lines.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RenderBlock {
    pub start: usize,
    pub end: usize,
    pub kind: &'static str,
    pub text: String,
    pub lang: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct View {
    pub lines: Vec<LineView>,
    pub outline: Vec<Heading>,
    pub stats: Stats,
    pub title: String,
    pub active: Option<usize>,
    /// Block ranges, so the UI can offer structured editing (tables) without
    /// duplicating the block parser in JavaScript.
    pub blocks: Vec<BlockInfo>,
    /// Parsed tables, so the UI can render (and edit) them without a JS parser.
    pub tables: Vec<TableInfo>,
    /// Fenced code and display math, rendered when the caret is not inside.
    pub render_blocks: Vec<RenderBlock>,
}

pub fn kind_name(kind: &BlockKind) -> &'static str {
    match kind {
        BlockKind::FrontMatter => "frontmatter",
        BlockKind::Heading(_) => "heading",
        BlockKind::Paragraph => "paragraph",
        BlockKind::Bullet => "bullet",
        BlockKind::Ordered => "ordered",
        BlockKind::Task { .. } => "task",
        BlockKind::Fence { .. } => "fence",
        BlockKind::Math => "math",
        BlockKind::Html => "html",
        BlockKind::Table => "table",
        BlockKind::Rule => "rule",
        BlockKind::Quote => "quote",
        BlockKind::FootnoteDef => "footnote",
        BlockKind::Toc => "toc",
        BlockKind::Blank => "blank",
    }
}

pub fn block_infos(blocks: &[crate::block::Block]) -> Vec<BlockInfo> {
    blocks
        .iter()
        .map(|b| BlockInfo {
            start: b.start,
            end: b.end,
            kind: kind_name(&b.kind),
            lang: match &b.kind {
                BlockKind::Fence { info, .. } => info.split_whitespace().next().unwrap_or("").to_string(),
                _ => String::new(),
            },
        })
        .collect()
}

fn class_of(kind: &SpanKind) -> &'static str {
    match kind {
        SpanKind::Marker => "md-marker",
        SpanKind::Code => "md-code",
        SpanKind::Link => "md-link",
        SpanKind::Url => "md-url",
        SpanKind::WikiLink => "md-wiki",
        SpanKind::Math => "md-math",
        SpanKind::MathDisplay => "md-math md-math-display",
        SpanKind::Html => "md-raw",
        SpanKind::Emph => "md-em",
        SpanKind::Strong => "md-strong",
        SpanKind::Del => "md-del",
        SpanKind::Mark => "md-mark",
        SpanKind::Image => "md-img",
        SpanKind::WikiImage => "md-img md-wiki-img",
    }
}

/// [^id] references, so the UI can paint them as superscript numbers.
fn footnote_spans(line: &str) -> Vec<(usize, usize, &'static str)> {
    let t = line.trim_start();
    if t.starts_with("[^") && t.contains("]:") {
        return Vec::new(); // a definition, handled by the block prefix
    }
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i + 2 < bytes.len() {
        if bytes[i] == b'[' && bytes[i + 1] == b'^' {
            if let Some(close) = line[i..].find(']') {
                let end = i + close + 1;
                out.push((i, end, "md-fn-ref"));
                i = end;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn block_class(kind: &BlockKind) -> String {
    match kind {
        BlockKind::FrontMatter => "md-meta".into(),
        BlockKind::Heading(l) => format!("md-heading md-h{}", l),
        BlockKind::Paragraph => "md-p".into(),
        BlockKind::Bullet => "md-li md-bullet".into(),
        BlockKind::Ordered => "md-li md-ordered".into(),
        BlockKind::Task { checked } => {
            if *checked {
                "md-li md-task md-done".into()
            } else {
                "md-li md-task".into()
            }
        }
        BlockKind::Fence { .. } => "md-fence".into(),
        BlockKind::Math => "md-math-block".into(),
        BlockKind::Html => "md-html".into(),
        BlockKind::Table => "md-table".into(),
        BlockKind::Rule => "md-hr".into(),
        BlockKind::Quote => "md-quote".into(),
        BlockKind::FootnoteDef => "md-fn".into(),
        BlockKind::Toc => "md-toc".into(),
        BlockKind::Blank => "md-blank".into(),
    }
}

/// Marker ranges for the structural prefix of a line.
fn prefix_ranges(block: &BlockKind, line: &str, role: Role) -> Vec<(usize, usize, &'static str)> {
    let mut v: Vec<(usize, usize, &'static str)> = Vec::new();
    // Byte offset of the first non-space character: tabs count as one byte here
    // (indent_width() counts columns, which must never be used for slicing).
    let indent = line.len() - line.trim_start().len();
    let t = &line[indent..];
    let at = |i: usize| -> usize {
        let mut i = i.min(line.len());
        while i < line.len() && !line.is_char_boundary(i) {
            i += 1;
        }
        i
    };

    match block {
        BlockKind::Heading(level) => {
            if indent > 0 {
                v.push((0, indent, "md-marker md-prefix"));
            }
            let mut end = indent;
            for _ in 0..*level {
                end += 1;
            }
            if line[at(end)..].starts_with(' ') || line[at(end)..].starts_with('\t') {
                end += 1;
            }
            if end > indent {
                v.push((indent, end, "md-marker md-prefix"));
            }
        }
        BlockKind::Bullet => {
            let mut end = indent + 1;
            if line[at(end)..].starts_with(' ') || line[at(end)..].starts_with('\t') {
                end += 1;
            }
            v.push((0, end, "md-marker md-prefix"));
        }
        BlockKind::Task { .. } => {
            let dash_end = if line[at(indent + 1)..].starts_with(' ') || line[at(indent + 1)..].starts_with('\t') {
                indent + 2
            } else {
                indent + 1
            };
            v.push((0, dash_end, "md-marker md-prefix"));
            let box_start = dash_end;
            let box_end = (box_start + 3).min(line.len());
            v.push((box_start, box_end, "md-checkbox"));
            if line[at(box_end)..].starts_with(' ') || line[at(box_end)..].starts_with('\t') {
                v.push((box_end, box_end + 1, "md-marker md-prefix"));
            }
        }
        BlockKind::Ordered => {
            let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
            let mut end = indent + digits;
            if line[at(end)..].starts_with('.') || line[at(end)..].starts_with(')') {
                end += 1;
            }
            if line[at(end)..].starts_with(' ') || line[at(end)..].starts_with('\t') {
                end += 1;
            }
            v.push((0, end, "md-marker md-prefix"));
        }
        BlockKind::Quote => {
            let mut i = indent;
            while i < line.len() {
                let s = &line[at(i)..];
                if s.starts_with('>') {
                    let mut end = i + 1;
                    while end < line.len() && (line[at(end)..].starts_with(' ') || line[at(end)..].starts_with('\t')) {
                        end += 1;
                    }
                    i = end;
                } else {
                    break;
                }
            }
            if i > 0 {
                v.push((0, i, "md-marker md-prefix"));
            }
            let rest = &line[at(i)..];
            if rest.starts_with("[!") {
                if let Some(close) = rest.find(']') {
                    let tag = &rest[2..close];
                    if !tag.is_empty() && tag.chars().all(|c| c.is_ascii_alphabetic()) {
                        v.push((i, i + close + 1, "md-callout-tag"));
                    }
                }
            }
        }
        BlockKind::FootnoteDef => {
            if let Some(i) = line.find("]:") {
                v.push((indent, (i + 2).min(line.len()), "md-fn-def"));
            }
        }
        BlockKind::Rule | BlockKind::Toc => v.push((0, line.len(), "md-marker md-prefix")),
        BlockKind::Fence { .. } => {
            if role == Role::Open || role == Role::Close {
                v.push((0, line.len(), "md-marker md-prefix"));
            }
        }
        BlockKind::Math => {
            let trimmed_end = line.trim_end().len();
            let start = line.len() - line.trim_start().len();
            if (role == Role::Open || role == Role::Single) && line[at(start)..].starts_with("$$") {
                v.push((start.min(trimmed_end), (start + 2).min(line.len()), "md-marker md-prefix"));
            }
            if (role == Role::Close || role == Role::Single) && line[..trimmed_end].ends_with("$$") {
                let end_start = trimmed_end.saturating_sub(2);
                if end_start >= start + 2 || role == Role::Close && !line[at(start)..].starts_with("$$") {
                    v.push((end_start, trimmed_end, "md-marker md-prefix"));
                } else if role == Role::Close && end_start == start {
                    v.push((end_start, trimmed_end, "md-marker md-prefix"));
                }
            }
        }
        _ => {}
    }
    v
}

/// Inline runs for a standalone text fragment (table cell, title, ...).
pub fn runs_for(text: &str) -> Vec<Run> {
    if text.is_empty() {
        return vec![Run { t: String::new(), c: "md-text" }];
    }
    let ranges: Vec<(usize, usize, &'static str)> = inline::scan_line(text)
        .into_iter()
        .map(|sp| (sp.start, sp.end, class_of(&sp.kind)))
        .collect();
    let mut out = Vec::new();
    push_runs(text, &ranges, &mut out);
    out
}

fn push_runs(line: &str, ranges: &[(usize, usize, &'static str)], out: &mut Vec<Run>) {
    let snap = |mut i: usize| -> usize {
        if i > line.len() { i = line.len(); }
        while i < line.len() && !line.is_char_boundary(i) { i += 1; }
        i
    };
    let mut cursor = 0usize;
    for (s, e, c) in ranges {
        let s = snap(*s);
        let e = snap(*e);
        if s < cursor || s >= e {
            continue;
        }
        if s > cursor {
            out.push(Run { t: line[cursor..s].to_string(), c: "md-text" });
        }
        out.push(Run { t: line[s..e].to_string(), c });
        cursor = e;
    }
    if cursor < line.len() {
        out.push(Run { t: line[cursor..].to_string(), c: "md-text" });
    }
    if out.is_empty() {
        out.push(Run { t: String::new(), c: "md-text" });
    }
}

/// Build the render payload for a document, given the focused line (if any).
pub fn build(doc: &Doc, active: Option<usize>) -> View {
    build_range(doc, active, 0, usize::MAX)
}

/// [`build`] with a block structure the caller already has (see `Engine::blocks`).
pub fn build_with_blocks(doc: &Doc, active: Option<usize>, blocks: &[crate::block::Block]) -> View {
    let lines = doc.lines();
    build_range_inner(doc, active, 0, usize::MAX, &lines, blocks)
}

/// Same as [`build`], but only the lines in `[from, to)` are rendered.
///
/// Rendering a line allocates its runs; on a million-character document that
/// is the whole cost of a keystroke, and only the window is ever sent.
pub fn build_range(doc: &Doc, active: Option<usize>, from: usize, to: usize) -> View {
    let lines = doc.lines();
    let blocks = block::parse_blocks(&lines);
    build_range_inner(doc, active, from, to, &lines, &blocks)
}

/// [`build_range`] with a block structure the caller already has.
pub fn build_range_with_blocks(
    doc: &Doc,
    active: Option<usize>,
    from: usize,
    to: usize,
    blocks: &[crate::block::Block],
) -> View {
    let lines = doc.lines();
    build_range_inner(doc, active, from, to, &lines, blocks)
}

fn build_range_inner(
    doc: &Doc,
    active: Option<usize>,
    from: usize,
    to: usize,
    lines: &[&str],
    blocks: &[crate::block::Block],
) -> View {
    let total = lines.len();
    let start = from.min(total);
    let end = to.min(total).max(start);
    let windowed = end < total || start > 0;
    let roles = line_roles(blocks, total);
    let mut out: Vec<LineView> = Vec::with_capacity(end - start);

    for n in start..end {
        let line = lines[n];
        let (bi, role) = roles[n];
        let block = if bi == usize::MAX { None } else { blocks.get(bi) };
        let kind = block.map(|b| b.kind.clone()).unwrap_or(BlockKind::Paragraph);
        let active_here = active == Some(n);
        let mut cls = block_class(&kind);
        if active_here {
            cls.push_str(" is-active");
        }

        // Raw / meta blocks collapse entirely when the caret is elsewhere.
        let block_hidden = match (&kind, block) {
            (BlockKind::Html, Some(b)) => !(b.start..=b.end).contains(&active.unwrap_or(usize::MAX)),
            (BlockKind::FrontMatter, Some(b)) => !(b.start..=b.end).contains(&active.unwrap_or(usize::MAX)),
            _ => false,
        };

        let mut ranges = prefix_ranges(&kind, line, role);
        let inline_safe = !matches!(
            kind,
            BlockKind::Fence { .. } | BlockKind::Math | BlockKind::Html | BlockKind::FrontMatter | BlockKind::Rule
        );
        if block_hidden {
            ranges = vec![(0, line.len(), "md-marker md-prefix")];
        } else if inline_safe && !line.is_empty() {
            // Inline scanning starts after the structural prefix so that list
            // checkboxes and heading hashes are not re-tokenised as link syntax.
            let start = ranges.iter().map(|(_, e, _)| *e).max().unwrap_or(0).min(line.len());
            let start = if line.is_char_boundary(start) { start } else { 0 };
            let inline_spans = inline::scan_line(&line[start..]);
            for sp in footnote_spans(line) {
                let inside_code_or_math = inline_spans.iter().any(|isp| {
                    matches!(isp.kind, SpanKind::Code | SpanKind::Math | SpanKind::MathDisplay | SpanKind::WikiImage)
                        && sp.0 >= isp.start + start
                        && sp.1 <= isp.end + start
                });
                if !inside_code_or_math {
                    ranges.push(sp);
                }
            }
            for sp in inline_spans {
                ranges.push((sp.start + start, sp.end + start, class_of(&sp.kind)));
            }
        }
        ranges.sort_by_key(|(s, e, _)| (*s, std::cmp::Reverse(*e)));
        let mut runs = Vec::new();
        if line.is_empty() {
            runs.push(Run { t: String::new(), c: "md-text" });
        } else {
            push_runs(line, &ranges, &mut runs);
        }
        out.push(LineView { n, cls, runs });
    }

    // the outline is a whole-document product; a window does not need it and
    // /api/meta serves it separately
    let outline = if windowed { Vec::new() } else { outline::build(blocks, lines) };
    let stats = stats::compute(doc);
    let title = blocks
        .iter()
        .find_map(|b| {
            if matches!(b.kind, BlockKind::Heading(1)) {
                let raw = lines.get(b.start).copied().unwrap_or("");
                let body = raw.trim_start().trim_start_matches('#');
                let cleaned = crate::inline::strip_markup(body.trim());
                if !cleaned.is_empty() {
                    return Some(cleaned);
                }
            }
            None
        })
        .unwrap_or_else(|| {
            // the tab title must not show raw markers from the first line
            crate::inline::strip_markup(doc.line(0)).chars().take(60).collect::<String>()
        });

    let mut tables = Vec::new();
    for b in blocks {
        if !matches!(b.kind, BlockKind::Table) {
            continue;
        }
        if b.start >= end || b.end < start {
            continue;
        }
        let end = b.end.min(lines.len().saturating_sub(1));
        let slice: Vec<&str> = lines[b.start..=end].to_vec();
        if let Some(t) = crate::table::parse(&slice) {
            tables.push(TableInfo {
                start: b.start,
                end: b.end,
                align: t.align.clone(),
                header: t.header.iter().map(|c| cell_view(c)).collect(),
                rows: t.rows.iter().map(|r| r.iter().map(|c| cell_view(c)).collect()).collect(),
                table: t,
            });
        }
    }

    let mut render_blocks = Vec::new();
    for b in blocks {
        if b.start >= end || b.end < start {
            continue;
        }
        let kind = match &b.kind {
            BlockKind::Fence { .. } => "fence",
            BlockKind::Math => "math",
            _ => continue,
        };
        if let Some(a) = active {
            if a >= b.start && a <= b.end {
                continue; // caret inside: keep the source editable
            }
        }
        let end = b.end.min(lines.len().saturating_sub(1));
        let text = if end == b.start && kind == "math" {
            let t = lines[b.start].trim();
            if t == "$$" {
                String::new()
            } else {
                t.strip_prefix("$$")
                    .and_then(|s| s.strip_suffix("$$"))
                    .unwrap_or(t)
                    .trim()
                    .to_string()
            }
        } else {
            let mut body: Vec<&str> = if end > b.start { lines[b.start + 1..=end].to_vec() } else { Vec::new() };
            // Drop a trailing closing fence / $ line.
            if let Some(last) = body.last_mut() {
                let t = last.trim();
                match &b.kind {
                    BlockKind::Fence { fence, len, .. } => {
                        let run = t.chars().take_while(|&c| c == *fence).count();
                        if run >= *len && t[run..].trim().is_empty() {
                            body.pop();
                        }
                    }
                    BlockKind::Math => {
                        if t.len() >= 2 && t.chars().all(|c| c == '$') {
                            body.pop();
                        } else if let Some(stripped) = last.trim_end().strip_suffix("$$") {
                            let s = stripped.trim_end();
                            if s.is_empty() {
                                body.pop();
                            } else {
                                *last = s;
                            }
                        }
                    }
                    _ => {}
                }
            }
            body.join("\n")
        };
        if text.trim().is_empty() {
            continue;
        }
        let lang = match &b.kind {
            BlockKind::Fence { info, .. } => info.split_whitespace().next().unwrap_or("").to_string(),
            _ => String::new(),
        };
        render_blocks.push(RenderBlock { start: b.start, end: b.end, kind, text, lang });
    }

    // filter before mapping: a big document has tens of thousands of blocks and
    // the window needs a handful
    let infos: Vec<BlockInfo> = if windowed {
        blocks
            .iter()
            .filter(|b| b.start < end && b.end >= start)
            .map(|b| BlockInfo {
                start: b.start,
                end: b.end,
                kind: kind_name(&b.kind),
                lang: match &b.kind {
                    BlockKind::Fence { info, .. } => {
                        info.split_whitespace().next().unwrap_or("").to_string()
                    }
                    _ => String::new(),
                },
            })
            .collect()
    } else {
        block_infos(blocks)
    };
    View { lines: out, outline, stats, title, active, blocks: infos, tables, render_blocks }
}

/// Source mode: every line shown verbatim, monospaced, with no marker hiding.
/// This backs the toolbar's </> toggle.
pub fn build_source(doc: &Doc, active: Option<usize>) -> View {
    let lines = doc.lines();
    let mut out: Vec<LineView> = Vec::with_capacity(lines.len());
    for (n, line) in lines.iter().enumerate() {
        let mut cls = String::from("md-src");
        if active == Some(n) {
            cls.push_str(" is-active");
        }
        out.push(LineView {
            n,
            cls,
            runs: vec![Run { t: line.to_string(), c: "md-text" }],
        });
    }
    let blocks = block::parse_blocks(&lines);
    let outline = outline::build(&blocks, &lines);
    let stats = stats::compute(doc);
    let title = outline
        .iter()
        .find(|h| h.level == 1)
        .map(|h| h.text.clone())
        .unwrap_or_else(|| doc.line(0).trim().chars().take(60).collect::<String>());
    View {
        lines: out,
        outline,
        stats,
        title,
        active,
        blocks: block_infos(&blocks),
        tables: Vec::new(),
        render_blocks: Vec::new(),
    }
}

#[cfg(test)]
mod source_tests {
    use super::*;

    #[test]
    fn source_view_is_verbatim() {
        let doc = Doc::new("# a\n\n- [x] b\n\n| x | y |\n|---|---|\n");
        let view = build_source(&doc, Some(0));
        let rebuilt: String = view
            .lines
            .iter()
            .map(|l| l.runs.iter().map(|r| r.t.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(rebuilt, doc.text());
        assert!(view.lines.iter().all(|l| l.cls.starts_with("md-src")));
        assert!(view.lines[2].runs[0].t.contains("[x]"));
    }

    #[test]
    fn cell_runs_expose_inline_markup() {
        let runs = runs_for("**粗** 和 `x`");
        let classes: Vec<&str> = runs.iter().map(|r| r.c).collect();
        assert!(classes.contains(&"md-strong"), "{:?}", classes);
        assert!(classes.contains(&"md-code"), "{:?}", classes);
        let rebuilt: String = runs.iter().map(|r| r.t.as_str()).collect();
        assert_eq!(rebuilt, "**粗** 和 `x`");
    }
}