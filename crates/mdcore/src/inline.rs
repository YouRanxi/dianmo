//! Inline scanner.
//!
//! Produces byte-range spans for inline markdown so the renderer can split a
//! line into styled runs while keeping every source character present in the
//! DOM. Anything the scanner does not recognise stays a plain text run.

/// ASCII backtick, written as an escape so tooling round-trips cleanly.
pub const TICK: u8 = 0x60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpanKind {
    Marker,
    Code,
    Link,
    Url,
    WikiLink,
    Math,
    MathDisplay,
    Html,
    Emph,
    Strong,
    Del,
    Mark,
    Image,
    WikiImage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub kind: SpanKind,
}

fn run_len(b: &[u8], at: usize, ch: u8) -> usize {
    let mut n = 0;
    while at + n < b.len() && b[at + n] == ch {
        n += 1;
    }
    n
}

fn utf8_lead_len(byte: u8) -> usize {
    if byte < 0x80 {
        1
    } else if byte < 0xE0 {
        2
    } else if byte < 0xF0 {
        3
    } else {
        4
    }
}

fn find_run(b: &[u8], from: usize, ch: u8, want: usize) -> Option<usize> {
    let exact = ch == TICK || ch == b'$';
    let mut i = from;
    while i < b.len() {
        if b[i] == b'\\' && ch != TICK {
            if i + 1 >= b.len() {
                break;
            }
            i = (i + 1 + utf8_lead_len(b[i + 1])).min(b.len());
            continue;
        }
        if b[i] == ch {
            let n = run_len(b, i, ch);
            if if exact { n == want } else { n >= want } {
                return Some(i);
            }
            i += n;
        } else {
            i += 1;
        }
    }
    None
}

fn advance(s: &str, i: usize) -> usize {
    match s.get(i..).and_then(|r| r.chars().next()) {
        Some(c) => i + c.len_utf8(),
        None => s.len(),
    }
}

fn is_word_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// Returns (open_delim_start, close_delim_end) for the target part of a link.
fn find_link_target(s: &str, close_bracket: usize) -> Option<(usize, usize)> {
    let rest = &s[close_bracket + 1..];
    if rest.starts_with('(') {
        let mut depth = 0i32;
        for (off, c) in rest.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some((close_bracket + 1, close_bracket + 1 + off + 1));
                    }
                }
                _ => {}
            }
        }
    }
    if rest.starts_with('[') {
        if let Some(end) = rest.find(']') {
            return Some((close_bracket + 1, close_bracket + 1 + end + 1));
        }
    }
    None
}

fn scan_emphasis(s: &str, b: &[u8], i: usize, ch: u8, spans: &mut Vec<Span>) -> usize {
    let n = run_len(b, i, ch).min(3);
    if n == 0 {
        return i;
    }
    // Snake_case identifiers must not become emphasis.
    if ch == b'_' && i > 0 && is_word_byte(b[i - 1]) {
        return i + n;
    }
    match find_run(b, i + n, ch, n) {
        Some(c) if c > i + n => {
            if ch == b'_' && c + n < b.len() && is_word_byte(b[c + n]) {
                return i + n;
            }
            let kind = if n >= 2 { SpanKind::Strong } else { SpanKind::Emph };
            spans.push(Span { start: i, end: i + n, kind: SpanKind::Marker });
            spans.push(Span { start: i + n, end: c, kind });
            spans.push(Span { start: c, end: (c + n).min(s.len()), kind: SpanKind::Marker });
            c + n
        }
        _ => i + n,
    }
}

fn scan_bracket(s: &str, b: &[u8], i: usize, image: bool, spans: &mut Vec<Span>) -> usize {
    let open_len = if image { 2 } else { 1 };
    let mut depth = 0i32;
    let mut close = None;
    let mut j = i + open_len;
    while j < b.len() {
        match b[j] {
            b'\\' => {
                j = if j + 1 < b.len() { advance(s, j + 1) } else { b.len() };
                continue;
            }
            b'[' => depth += 1,
            b']' => {
                if depth == 0 {
                    close = Some(j);
                    break;
                }
                depth -= 1;
            }
            _ => {}
        }
        j = advance(s, j);
    }
    let close = match close {
        Some(c) => c,
        None => return i + open_len,
    };
    if let Some((open, end)) = find_link_target(s, close) {
        spans.push(Span { start: i, end: i + open_len, kind: SpanKind::Marker });
        spans.push(Span { start: i + open_len, end: close, kind: if image { SpanKind::Image } else { SpanKind::Link } });
        spans.push(Span { start: close, end: close + 1, kind: SpanKind::Marker });
        spans.push(Span { start: open, end: open + 1, kind: SpanKind::Marker });
        spans.push(Span { start: open + 1, end: end.saturating_sub(1), kind: SpanKind::Url });
        spans.push(Span { start: end.saturating_sub(1), end, kind: SpanKind::Marker });
        return end;
    }
    i + open_len
}

/// Scan one line of markdown for inline spans.
pub fn scan_line(s: &str) -> Vec<Span> {
    let b = s.as_bytes();
    let mut spans: Vec<Span> = Vec::new();
    let mut i = 0usize;
    while i < b.len() {
        match b[i] {
            b'\\' if i + 1 < b.len() && b[i + 1].is_ascii_punctuation() => {
                spans.push(Span { start: i, end: i + 1, kind: SpanKind::Marker });
                i += 2;
            }
            TICK => {
                let n = run_len(b, i, TICK);
                match find_run(b, i + n, TICK, n) {
                    Some(c) => {
                        spans.push(Span { start: i, end: i + n, kind: SpanKind::Marker });
                        spans.push(Span { start: i + n, end: c, kind: SpanKind::Code });
                        spans.push(Span { start: c, end: (c + n).min(s.len()), kind: SpanKind::Marker });
                        i = c + n;
                    }
                    None => i += n,
                }
            }
            b'$' => {
                let n = run_len(b, i, b'$');
                if n == 2 {
                    match find_run(b, i + 2, b'$', 2) {
                        Some(c) if c > i + 2 => {
                            spans.push(Span { start: i, end: i + 2, kind: SpanKind::Marker });
                            spans.push(Span { start: i + 2, end: c, kind: SpanKind::MathDisplay });
                            spans.push(Span { start: c, end: (c + 2).min(s.len()), kind: SpanKind::Marker });
                            i = (c + 2).min(s.len());
                        }
                        _ => i += 2,
                    }
                    continue;
                }
                if n > 2 {
                    i += n;
                    continue;
                }
                match find_run(b, i + 1, b'$', 1) {
                    Some(c) if c > i + 1 => {
                        spans.push(Span { start: i, end: i + 1, kind: SpanKind::Marker });
                        spans.push(Span { start: i + 1, end: c, kind: SpanKind::Math });
                        spans.push(Span { start: c, end: c + 1, kind: SpanKind::Marker });
                        i = c + 1;
                    }
                    _ => i += 1,
                }
            }
            b'!' if s[i..].starts_with("![[") => {
                if let Some(rel) = s[i + 3..].find("]]") {
                    if rel > 0 && !s[i + 3..i + 3 + rel].contains('\n') {
                        let close = i + 3 + rel;
                        spans.push(Span { start: i, end: i + 3, kind: SpanKind::Marker });
                        spans.push(Span { start: i + 3, end: close, kind: SpanKind::WikiImage });
                        spans.push(Span { start: close, end: close + 2, kind: SpanKind::Marker });
                        i = close + 2;
                        continue;
                    }
                }
                i = scan_bracket(s, b, i, true, &mut spans);
            }
            b'!' if i + 1 < b.len() && b[i + 1] == b'[' => {
                i = scan_bracket(s, b, i, true, &mut spans);
            }
            b'[' if i + 1 < b.len() && b[i + 1] == b'[' => {
                if let Some(rel) = s[i + 2..].find("]]") {
                    if rel > 0 && !s[i + 2..i + 2 + rel].contains('\n') {
                        let close = i + 2 + rel;
                        spans.push(Span { start: i, end: i + 2, kind: SpanKind::Marker });
                        spans.push(Span { start: i + 2, end: close, kind: SpanKind::WikiLink });
                        spans.push(Span { start: close, end: close + 2, kind: SpanKind::Marker });
                        i = close + 2;
                        continue;
                    }
                }
                i = scan_bracket(s, b, i, false, &mut spans);
            }
            b'[' => {
                i = scan_bracket(s, b, i, false, &mut spans);
            }
            b'*' | b'_' => {
                i = scan_emphasis(s, b, i, b[i], &mut spans);
            }
            b'~' if i + 1 < b.len() && b[i + 1] == b'~' => {
                match find_run(b, i + 2, b'~', 2) {
                    Some(c) => {
                        spans.push(Span { start: i, end: i + 2, kind: SpanKind::Marker });
                        spans.push(Span { start: i + 2, end: c, kind: SpanKind::Del });
                        spans.push(Span { start: c, end: (c + 2).min(s.len()), kind: SpanKind::Marker });
                        i = c + 2;
                    }
                    None => i += 2,
                }
            }
            b'=' if i + 1 < b.len() && b[i + 1] == b'=' => {
                match find_run(b, i + 2, b'=', 2) {
                    Some(c) => {
                        spans.push(Span { start: i, end: i + 2, kind: SpanKind::Marker });
                        spans.push(Span { start: i + 2, end: c, kind: SpanKind::Mark });
                        spans.push(Span { start: c, end: (c + 2).min(s.len()), kind: SpanKind::Marker });
                        i = c + 2;
                    }
                    None => i += 2,
                }
            }
            b'<' => {
                if let Some(rel) = s[i..].find('>') {
                    let end = i + rel + 1;
                    let body = &s[i + 1..i + rel];
                    let body_lower = body.to_ascii_lowercase();
                    if body_lower.starts_with("http://")
                        || body_lower.starts_with("https://")
                        || body_lower.starts_with("mailto:")
                    {
                        spans.push(Span { start: i, end, kind: SpanKind::Url });
                        i = end;
                    } else if is_valid_inline_html(body) {
                        spans.push(Span { start: i, end, kind: SpanKind::Html });
                        i = end;
                    } else {
                        i = advance(s, i);
                    }
                } else {
                    i = advance(s, i);
                }
            }
            _ => i = advance(s, i),
        }
    }
    normalize(s, spans)
}

fn is_valid_inline_html(body: &str) -> bool {
    if body.contains('<') || body.contains('\n') {
        return false;
    }
    if let Some(rest) = body.strip_prefix("!--") {
        return rest.ends_with("--");
    }
    let after = body.strip_prefix('/').unwrap_or(body);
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
    let rest = &after[name_len..];
    if body.starts_with('/') {
        return rest.trim().is_empty();
    }
    if rest.is_empty() {
        return true;
    }
    if rest.starts_with('@') {
        return false;
    }
    let b0 = rest.as_bytes()[0];
    matches!(b0, b' ' | b'\t') || (b0 == b'/' && rest[1..].trim().is_empty())
}

fn normalize(s: &str, mut spans: Vec<Span>) -> Vec<Span> {
    spans.retain(|sp| sp.start < sp.end && sp.end <= s.len());
    for sp in spans.iter_mut() {
        while sp.start > 0 && !s.is_char_boundary(sp.start) {
            sp.start -= 1;
        }
        while sp.end < s.len() && !s.is_char_boundary(sp.end) {
            sp.end += 1;
        }
    }
    spans.retain(|sp| sp.start < sp.end);
    spans.sort_by_key(|sp| (sp.start, std::cmp::Reverse(sp.end)));
    let mut out: Vec<Span> = Vec::with_capacity(spans.len());
    let mut cursor = 0usize;
    for sp in spans {
        if sp.start < cursor {
            continue;
        }
        cursor = sp.end;
        out.push(sp);
    }
    out
}

/// Strip block-level prefixes (heading hashes, quote carets, list markers).
fn strip_block_prefix(s: &str) -> &str {
    let mut t = s.trim_start();
    loop {
        if t.starts_with('>') {
            t = t[1..].trim_start();
            continue;
        }
        let hashes = t.chars().take_while(|&c| c == '#').count();
        if hashes > 0 && hashes <= 6 && t[hashes..].starts_with(' ') {
            t = t[hashes..].trim_start();
            continue;
        }
        if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")).or_else(|| t.strip_prefix("+ ")) {
            t = rest.trim_start();
            continue;
        }
        let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 {
            let rest = &t[digits..];
            if let Some(r) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
                t = r.trim_start();
                continue;
            }
        }
        return t;
    }
}

/// Strip markdown markers, producing display text (used for outline and titles).
pub fn strip_markup(s: &str) -> String {
    let s = strip_block_prefix(s);
    let spans = scan_line(s);
    let mut out = String::with_capacity(s.len());
    let mut cursor = 0usize;
    for sp in &spans {
        if sp.start > cursor {
            out.push_str(&s[cursor..sp.start]);
        }
        let skip = matches!(sp.kind, SpanKind::Marker | SpanKind::Html)
            || (sp.kind == SpanKind::Url && !s[sp.start..].starts_with('<'));
        if !skip {
            out.push_str(&s[sp.start..sp.end]);
        }
        cursor = sp.end;
    }
    if cursor < s.len() {
        out.push_str(&s[cursor..]);
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(s: &str) -> Vec<(String, SpanKind)> {
        scan_line(s)
            .into_iter()
            .map(|sp| (s[sp.start..sp.end].to_string(), sp.kind))
            .collect()
    }

    #[test]
    fn code_span_splits_into_marker_and_code() {
        let k = kinds("a \u{60}x\u{60} b");
        assert_eq!(k[0].0, "\u{60}");
        assert_eq!(k[0].1, SpanKind::Marker);
        assert_eq!(k[1], ("x".to_string(), SpanKind::Code));
    }

    #[test]
    fn link_keeps_text_and_url() {
        let k = kinds("[hi](http://e)");
        assert!(k.iter().any(|(t, kind)| t == "hi" && *kind == SpanKind::Link));
        assert!(k.iter().any(|(t, kind)| t == "http://e" && *kind == SpanKind::Url));
    }

    #[test]
    fn snake_case_is_not_emphasis() {
        let k = kinds("let my_var_name = 1");
        assert!(k.is_empty(), "{:?}", k);
    }

    #[test]
    fn bold_and_strike() {
        let k = kinds("**b** and ~~d~~");
        assert!(k.iter().any(|(t, kind)| t == "b" && *kind == SpanKind::Strong));
        assert!(k.iter().any(|(t, kind)| t == "d" && *kind == SpanKind::Del));
    }

    #[test]
    fn strip_removes_markers() {
        assert_eq!(strip_markup("## Hello **world**"), "Hello world");
    }

    #[test]
    fn inline_display_math_preserves_latex_backslashes() {
        let line = "- 添加参数：$$\\min_\\theta \\frac{1}{N}\\sum_{i=1}^N \\mathcal{L}(y_i,f_\\theta(x_i))+\\lambda\\Omega(\\theta)$$";
        let k = kinds(line);
        assert!(
            k.iter().any(|(t, kind)| {
                *kind == SpanKind::MathDisplay && t.starts_with("\\min_\\theta") && t.contains("\\lambda\\Omega")
            }),
            "{:?}",
            k
        );
    }

    #[test]
    fn backslash_escape_only_hides_backslash_on_punctuation() {
        let k_punct = kinds("\\*star\\*");
        assert_eq!(k_punct[0], ("\\".to_string(), SpanKind::Marker));
        assert_eq!(k_punct[1], ("\\".to_string(), SpanKind::Marker));

        let k_alpha = kinds("\\min and C:\\path");
        assert!(k_alpha.is_empty(), "{:?}", k_alpha);
    }

    #[test]
    fn wiki_image_embed_splits_markers_and_target() {
        let k = kinds("图：![[Pasted image 20251214200211.png]]");
        assert_eq!(k[0], ("![[".to_string(), SpanKind::Marker));
        assert_eq!(k[1], ("Pasted image 20251214200211.png".to_string(), SpanKind::WikiImage));
        assert_eq!(k[2], ("]]".to_string(), SpanKind::Marker));

        let k2 = kinds("![[pic.png|360]]");
        assert!(k2.iter().any(|(t, kind)| t == "pic.png|360" && *kind == SpanKind::WikiImage), "{:?}", k2);
    }

    #[test]
    fn trailing_or_unicode_backslash_does_not_panic() {
        let _ = scan_line("[中文\\");
        let _ = scan_line("[\\中文](url)");
        let _ = scan_line("*\\中文*");
        let _ = scan_line("$$\\中文$$");
    }
}
