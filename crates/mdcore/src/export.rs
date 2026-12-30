//! HTML export (standalone document) built on pulldown-cmark.

use pulldown_cmark::{html, CowStr, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

pub struct ExportOptions {
    pub title: Option<String>,
    pub standalone: bool,
    pub extra_css: String,
    pub allow_raw_html: bool,
    pub katex_css: Option<String>,
    pub katex_js: Option<String>,
}

impl Default for ExportOptions {
    fn default() -> Self {
        ExportOptions {
            title: None,
            standalone: true,
            extra_css: String::new(),
            allow_raw_html: false,
            katex_css: None,
            katex_js: None,
        }
    }
}

#[derive(Debug, Clone)]
struct MathSlot {
    block: bool,
    display: bool,
    tex: String,
}

const MATH_CSS: &str = "\n.pdf-math-block, .md-math-display { display: block; margin: 0.9em 0; padding: 0.25em 0; text-align: center; overflow-x: auto; overflow-y: hidden; break-inside: avoid; page-break-inside: avoid; }\n.md-math-inline .katex { font-size: 1.05em; line-height: 1; }\n.pdf-math-block .katex-display, .md-math-display .katex-display { margin: 0; padding: 0.15em 0; overflow-x: auto; overflow-y: hidden; }\n@media print { .pdf-math-block, .md-math-display, .pdf-math-block .katex-display, .md-math-display .katex-display { overflow: visible !important; } }\n";

const KATEX_RENDER_JS: &str = r#"if (window.katex) {
  var maths = document.querySelectorAll("[data-math-display], [data-math-inline]");
  for (var mi = 0; mi < maths.length; mi++) {
    var mn = maths[mi];
    var raw = (mn.textContent || "").trim();
    var disp = mn.hasAttribute("data-math-display");
    try {
      mn.innerHTML = window.katex.renderToString(raw, { displayMode: disp, throwOnError: false, strict: false });
    } catch (e) {}
  }
}"#;

fn count_prev_backslashes(bytes: &[u8], idx: usize) -> usize {
    let mut k = idx;
    let mut n = 0;
    while k > 0 && bytes[k - 1] == b'\\' {
        k -= 1;
        n += 1;
    }
    n
}

fn find_backtick_run(bytes: &[u8], mut i: usize, len: usize) -> Option<usize> {
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let mut j = i;
            while j < bytes.len() && bytes[j] == b'`' {
                j += 1;
            }
            if j - i == len {
                return Some(i);
            }
            i = j;
        } else {
            i += 1;
        }
    }
    None
}

fn split_bq_prefix(line: &str) -> (&str, usize, &str) {
    let b = line.as_bytes();
    let mut pos = 0;
    let mut depth = 0;
    loop {
        let mut p = pos;
        let mut spaces = 0;
        while p < b.len() && matches!(b[p], b' ' | b'\t') {
            spaces += if b[p] == b'\t' { 4 } else { 1 };
            p += 1;
        }
        if spaces < 4 && p < b.len() && b[p] == b'>' {
            p += 1;
            if p < b.len() && b[p] == b' ' {
                p += 1;
            }
            pos = p;
            depth += 1;
        } else {
            break;
        }
    }
    (&line[..pos], depth, &line[pos..])
}

fn leading_ws_cols(s: &str) -> usize {
    let mut cols = 0;
    for b in s.bytes() {
        match b {
            b' ' => cols += 1,
            b'\t' => cols += 4 - (cols % 4),
            _ => break,
        }
    }
    cols
}

fn find_unescaped_dollar_run(bytes: &[u8], mut i: usize, len: usize) -> Option<usize> {
    while i < bytes.len() {
        if bytes[i] == b'`' && count_prev_backslashes(bytes, i) % 2 == 0 {
            let mut j = i;
            while j < bytes.len() && bytes[j] == b'`' {
                j += 1;
            }
            let run = j - i;
            if let Some(close) = find_backtick_run(bytes, j, run) {
                i = close + run;
            } else {
                i = j;
            }
            continue;
        }
        if bytes[i] == b'$' {
            let bs = count_prev_backslashes(bytes, i);
            let mut j = i;
            while j < bytes.len() && bytes[j] == b'$' {
                j += 1;
            }
            if bs % 2 == 0 && (j - i) == len {
                return Some(i);
            }
            i = j;
        } else {
            i += 1;
        }
    }
    None
}

fn ends_with_unescaped_double_dollar(s: &str) -> bool {
    let t = s.trim_end();
    if !t.ends_with("$$") {
        return false;
    }
    let before = t.len() - 2;
    if before > 0 && t.as_bytes()[before - 1] == b'$' {
        return false;
    }
    count_prev_backslashes(t.as_bytes(), before) % 2 == 0
}

fn strip_bq_depth(mut s: &str, depth: usize) -> &str {
    for _ in 0..depth {
        let b = s.as_bytes();
        let mut p = 0;
        while p < b.len() && matches!(b[p], b' ' | b'\t') {
            p += 1;
        }
        if p < b.len() && b[p] == b'>' {
            p += 1;
            if p < b.len() && b[p] == b' ' {
                p += 1;
            }
            s = &s[p..];
        } else {
            break;
        }
    }
    s
}

fn parse_fence_open(after_bq: &str) -> Option<(char, usize)> {
    if leading_ws_cols(after_bq) >= 4 {
        return None;
    }
    let trim = after_bq.trim_start();
    let fc = trim.chars().next()?;
    if fc != '`' && fc != '~' {
        return None;
    }
    let len = trim.chars().take_while(|&c| c == fc).count();
    if len < 3 {
        return None;
    }
    if fc == '`' && trim[len..].contains('`') {
        return None;
    }
    Some((fc, len))
}

fn find_unescaped_latex_close(bytes: &[u8], mut i: usize, close_ch: u8) -> Option<usize> {
    while i + 1 < bytes.len() {
        if bytes[i] == b'`' && count_prev_backslashes(bytes, i) % 2 == 0 {
            let mut j = i;
            while j < bytes.len() && bytes[j] == b'`' {
                j += 1;
            }
            let run = j - i;
            if let Some(close) = find_backtick_run(bytes, j, run) {
                i = close + run;
            } else {
                i = j;
            }
            continue;
        }
        if bytes[i] == b'\\' && bytes[i + 1] == close_ch && count_prev_backslashes(bytes, i) % 2 == 0
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn ends_with_unescaped_bracket_close(s: &str) -> bool {
    let t = s.trim_end();
    if !t.ends_with(r"\]") {
        return false;
    }
    let before = t.len() - 2;
    count_prev_backslashes(t.as_bytes(), before) % 2 == 0
}

fn protect_inline_math(line: &str, prefix: &str, slots: &mut Vec<MathSlot>) -> String {
    if !line.contains('$') && !line.contains(r"\(") && !line.contains(r"\[") {
        return line.to_string();
    }
    let b = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'`' => {
                let mut j = i;
                while j < b.len() && b[j] == b'`' {
                    j += 1;
                }
                let run = j - i;
                if let Some(close) = find_backtick_run(b, j, run) {
                    out.push_str(&line[i..close + run]);
                    i = close + run;
                } else {
                    out.push_str(&line[i..j]);
                    i = j;
                }
            }
            b'\\' => {
                let mut j = i;
                while j < b.len() && b[j] == b'\\' {
                    j += 1;
                }
                let bs_run = j - i;
                if bs_run % 2 == 1 && j < b.len() && (b[j] == b'(' || b[j] == b'[') {
                    let is_disp = b[j] == b'[';
                    let close_ch = if is_disp { b']' } else { b')' };
                    if let Some(close) = find_unescaped_latex_close(b, j + 1, close_ch) {
                        if close > j + 1 {
                            if bs_run > 1 {
                                out.push_str(&line[i..j - 1]);
                            }
                            let idx = slots.len();
                            slots.push(MathSlot {
                                block: false,
                                display: is_disp,
                                tex: line[j + 1..close].to_string(),
                            });
                            let tag = if is_disp { 'D' } else { 'I' };
                            out.push_str(&format!("{}{}{}END", prefix, tag, idx));
                            i = close + 2;
                            continue;
                        }
                    }
                }
                out.push_str(&line[i..j]);
                i = j;
                if i < b.len() && (b[i] == b'$' || b[i] == b'`') && bs_run % 2 == 1 {
                    out.push(b[i] as char);
                    i += 1;
                }
            }
            b'$' => {
                let mut j = i;
                while j < b.len() && b[j] == b'$' {
                    j += 1;
                }
                let run = j - i;
                if run == 2 {
                    if let Some(close) = find_unescaped_dollar_run(b, j, 2) {
                        if close > j {
                            let idx = slots.len();
                            slots.push(MathSlot {
                                block: false,
                                display: true,
                                tex: line[j..close].to_string(),
                            });
                            out.push_str(&format!("{}D{}END", prefix, idx));
                            i = close + 2;
                            continue;
                        }
                    }
                } else if run == 1 {
                    if let Some(close) = find_unescaped_dollar_run(b, j, 1) {
                        if close > j {
                            let idx = slots.len();
                            slots.push(MathSlot {
                                block: false,
                                display: false,
                                tex: line[j..close].to_string(),
                            });
                            out.push_str(&format!("{}I{}END", prefix, idx));
                            i = close + 1;
                            continue;
                        }
                    }
                }
                out.push_str(&line[i..j]);
                i = j;
            }
            _ => {
                let start = i;
                i += 1;
                while i < b.len() && !matches!(b[i], b'`' | b'\\' | b'$') {
                    i += 1;
                }
                out.push_str(&line[start..i]);
            }
        }
    }
    out
}

pub(crate) fn protect_math_for_docx(markdown: &str) -> (String, String, Vec<(bool, bool, String)>) {
    let (protected, prefix, slots) = protect_math(markdown);
    let flat = slots
        .into_iter()
        .map(|s| (s.block, s.display, s.tex))
        .collect();
    (protected, prefix, flat)
}

fn protect_math(markdown: &str) -> (String, String, Vec<MathSlot>) {
    let mut prefix = String::from("MDRSMATHTOK");
    while markdown.contains(&prefix) {
        prefix.push('X');
    }
    let lines: Vec<&str> = markdown.lines().collect();
    let mut out_lines: Vec<String> = Vec::with_capacity(lines.len());
    let mut slots: Vec<MathSlot> = Vec::new();
    let mut fence: Option<(usize, char, usize)> = None;
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let (bq_lead, bq_depth, after_bq) = split_bq_prefix(line);
        if let Some((f_bq, fc, flen)) = fence {
            out_lines.push(line.to_string());
            let sub = strip_bq_depth(line, f_bq);
            if leading_ws_cols(sub) < 4 {
                let ts = sub.trim_start();
                let run = ts.chars().take_while(|&c| c == fc).count();
                if run >= flen && ts[run..].trim().is_empty() {
                    fence = None;
                }
            }
            i += 1;
            continue;
        }
        if let Some((fc, flen)) = parse_fence_open(after_bq) {
            fence = Some((bq_depth, fc, flen));
            out_lines.push(line.to_string());
            i += 1;
            continue;
        }

        let ws_len = after_bq.bytes().take_while(|&c| c == b' ' || c == b'\t').count();
        let leading_ws = &after_bq[..ws_len];
        let rest_trim = after_bq[ws_len..].trim_end();
        if rest_trim.starts_with(r"\[") {
            let after_open = &rest_trim[2..];
            let next_after = |end_line: usize| -> bool {
                lines
                    .get(end_line + 1)
                    .map(|nl| {
                        let t = nl.trim_start();
                        t.starts_with("---") || t.starts_with("===")
                    })
                    .unwrap_or(false)
            };
            if rest_trim.len() >= 4
                && ends_with_unescaped_bracket_close(rest_trim)
                && find_unescaped_latex_close(after_open.as_bytes(), 0, b']')
                    == Some(after_open.len() - 2)
            {
                let inner = &rest_trim[2..rest_trim.len() - 2];
                let idx = slots.len();
                slots.push(MathSlot {
                    block: true,
                    display: true,
                    tex: inner.to_string(),
                });
                out_lines.push(format!("{}{}{}B{}END", bq_lead, leading_ws, prefix, idx));
                if bq_depth == 0 && next_after(i) {
                    out_lines.push(String::new());
                }
                i += 1;
                continue;
            }
            if rest_trim == r"\[" || find_unescaped_latex_close(after_open.as_bytes(), 0, b']').is_none() {
                let mut body_parts: Vec<String> = Vec::new();
                if !after_open.trim().is_empty() {
                    body_parts.push(after_open.to_string());
                }
                let mut j = i + 1;
                let mut closed = None;
                while j < lines.len() {
                    let sub = strip_bq_depth(lines[j], bq_depth);
                    if ends_with_unescaped_bracket_close(sub) {
                        let sub_trim = sub.trim_end();
                        let before = sub_trim[..sub_trim.len() - 2].trim_end();
                        if !before.is_empty() {
                            body_parts.push(before.to_string());
                        }
                        closed = Some(j);
                        break;
                    }
                    body_parts.push(sub.to_string());
                    j += 1;
                }
                if let Some(end_idx) = closed {
                    let idx = slots.len();
                    slots.push(MathSlot {
                        block: true,
                        display: true,
                        tex: body_parts.join("\n"),
                    });
                    out_lines.push(format!("{}{}{}B{}END", bq_lead, leading_ws, prefix, idx));
                    if bq_depth == 0 && next_after(end_idx) {
                        out_lines.push(String::new());
                    }
                    i = end_idx + 1;
                    continue;
                }
            }
        }

        if rest_trim.starts_with("$$") && rest_trim.as_bytes().get(2) != Some(&b'$') {
            let after_open = &rest_trim[2..];
            let next_after = |end_line: usize| -> bool {
                lines
                    .get(end_line + 1)
                    .map(|nl| {
                        let t = nl.trim_start();
                        t.starts_with("---") || t.starts_with("===")
                    })
                    .unwrap_or(false)
            };
            if rest_trim.len() >= 4
                && ends_with_unescaped_double_dollar(rest_trim)
                && find_unescaped_dollar_run(after_open.as_bytes(), 0, 2)
                    == Some(after_open.len() - 2)
            {
                let inner = &rest_trim[2..rest_trim.len() - 2];
                let idx = slots.len();
                slots.push(MathSlot {
                    block: true,
                    display: true,
                    tex: inner.to_string(),
                });
                out_lines.push(format!("{}{}{}B{}END", bq_lead, leading_ws, prefix, idx));
                if bq_depth == 0 && next_after(i) {
                    out_lines.push(String::new());
                }
                i += 1;
                continue;
            }
            if rest_trim == "$$" || find_unescaped_dollar_run(after_open.as_bytes(), 0, 2).is_none()
            {
                let mut body_parts: Vec<String> = Vec::new();
                if !after_open.trim().is_empty() {
                    body_parts.push(after_open.to_string());
                }
                let mut j = i + 1;
                let mut closed = None;
                while j < lines.len() {
                    let sub = strip_bq_depth(lines[j], bq_depth);
                    if ends_with_unescaped_double_dollar(sub) {
                        let sub_trim = sub.trim_end();
                        let before = sub_trim[..sub_trim.len() - 2].trim_end();
                        if !before.is_empty() {
                            body_parts.push(before.to_string());
                        }
                        closed = Some(j);
                        break;
                    }
                    body_parts.push(sub.to_string());
                    j += 1;
                }
                if let Some(end_idx) = closed {
                    let idx = slots.len();
                    slots.push(MathSlot {
                        block: true,
                        display: true,
                        tex: body_parts.join("\n"),
                    });
                    out_lines.push(format!("{}{}{}B{}END", bq_lead, leading_ws, prefix, idx));
                    if bq_depth == 0 && next_after(end_idx) {
                        out_lines.push(String::new());
                    }
                    i = end_idx + 1;
                    continue;
                }
            }
        }

        out_lines.push(protect_inline_math(line, &prefix, &mut slots));
        i += 1;
    }

    let mut protected = out_lines.join("\n");
    if markdown.ends_with('\n') {
        protected.push('\n');
    }
    (protected, prefix, slots)
}

fn find_next_math_token(text: &str, prefix: &str) -> Option<(usize, usize, usize)> {
    let mut search_from = 0;
    while let Some(rel) = text[search_from..].find(prefix) {
        let start = search_from + rel;
        let after_prefix = start + prefix.len();
        let bytes = text.as_bytes();
        if let Some(&kind) = bytes.get(after_prefix) {
            if matches!(kind, b'B' | b'D' | b'I') {
                let mut digit_end = after_prefix + 1;
                while digit_end < bytes.len() && bytes[digit_end].is_ascii_digit() {
                    digit_end += 1;
                }
                if digit_end > after_prefix + 1 && text[digit_end..].starts_with("END") {
                    if let Ok(idx) = text[after_prefix + 1..digit_end].parse::<usize>() {
                        return Some((start, digit_end + 3, idx));
                    }
                }
            }
        }
        search_from = after_prefix;
    }
    None
}

fn restore_math_raw(text: &str, prefix: &str, slots: &[MathSlot]) -> String {
    if slots.is_empty() || !text.contains(prefix) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    while let Some((start, end, idx)) = find_next_math_token(&text[pos..], prefix) {
        out.push_str(&text[pos..pos + start]);
        if let Some(slot) = slots.get(idx) {
            if slot.block || slot.display {
                out.push_str("$$");
                out.push_str(&slot.tex);
                out.push_str("$$");
            } else {
                out.push('$');
                out.push_str(&slot.tex);
                out.push('$');
            }
        } else {
            out.push_str(&text[pos + start..pos + end]);
        }
        pos += end;
    }
    out.push_str(&text[pos..]);
    out
}

fn restore_math_html_inline(text: &str, prefix: &str, slots: &[MathSlot]) -> String {
    if slots.is_empty() || !text.contains(prefix) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    while let Some((start, end, idx)) = find_next_math_token(&text[pos..], prefix) {
        out.push_str(&text[pos..pos + start]);
        if let Some(slot) = slots.get(idx) {
            let escaped = escape_html(slot.tex.trim());
            if slot.block || slot.display {
                out.push_str("<span class=\"md-math-display\" data-math-display=\"1\">");
                out.push_str(&escaped);
                out.push_str("</span>");
            } else {
                out.push_str("<span class=\"md-math-inline\" data-math-inline=\"1\">");
                out.push_str(&escaped);
                out.push_str("</span>");
            }
        } else {
            out.push_str(&text[pos + start..pos + end]);
        }
        pos += end;
    }
    out.push_str(&text[pos..]);
    out
}

fn match_single_block_token(text: &str, prefix: &str, slots: &[MathSlot]) -> Option<usize> {
    let trim = text.trim();
    let (start, end, idx) = find_next_math_token(trim, prefix)?;
    if start == 0 && end == trim.len() && slots.get(idx).map(|s| s.block).unwrap_or(false) {
        Some(idx)
    } else {
        None
    }
}

fn restore_math_events<'a>(
    events: Vec<Event<'a>>,
    prefix: &str,
    slots: &[MathSlot],
) -> Vec<Event<'a>> {
    if slots.is_empty() {
        return events;
    }
    let mut out = Vec::with_capacity(events.len());
    let mut in_image: usize = 0;
    let mut in_code_block = false;
    let mut idx = 0;
    while idx < events.len() {
        if !in_code_block && in_image == 0 {
            if let Some(Event::Start(Tag::Paragraph)) = events.get(idx) {
                if let (Some(Event::Text(t)), Some(Event::End(TagEnd::Paragraph))) =
                    (events.get(idx + 1), events.get(idx + 2))
                {
                    if let Some(slot_idx) = match_single_block_token(t, prefix, slots) {
                        let escaped = escape_html(slots[slot_idx].tex.trim());
                        out.push(Event::Html(CowStr::from(format!(
                            "<div class=\"pdf-math-block md-math-display\" data-math-display=\"1\">{}</div>\n",
                            escaped
                        ))));
                        idx += 3;
                        continue;
                    }
                }
            }
        }

        let ev = events[idx].clone();
        idx += 1;
        match ev {
            Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
                in_image += 1;
                let dest = restore_math_raw(&dest_url, prefix, slots);
                let title_restored = restore_math_raw(&title, prefix, slots);
                out.push(Event::Start(Tag::Image {
                    link_type,
                    dest_url: CowStr::from(dest),
                    title: CowStr::from(title_restored),
                    id,
                }));
            }
            Event::End(TagEnd::Image) => {
                in_image = in_image.saturating_sub(1);
                out.push(Event::End(TagEnd::Image));
            }
            Event::Start(Tag::Link { link_type, dest_url, title, id }) => {
                let dest = restore_math_raw(&dest_url, prefix, slots);
                let title_restored = restore_math_raw(&title, prefix, slots);
                out.push(Event::Start(Tag::Link {
                    link_type,
                    dest_url: CowStr::from(dest),
                    title: CowStr::from(title_restored),
                    id,
                }));
            }
            Event::Start(Tag::CodeBlock(_)) => {
                in_code_block = true;
                out.push(ev);
            }
            Event::End(TagEnd::CodeBlock) => {
                in_code_block = false;
                out.push(ev);
            }
            Event::Code(c) => {
                out.push(Event::Code(CowStr::from(restore_math_raw(&c, prefix, slots))));
            }
            Event::Text(t) => {
                if !t.contains(prefix) {
                    out.push(Event::Text(t));
                    continue;
                }
                if in_code_block || in_image > 0 {
                    out.push(Event::Text(CowStr::from(restore_math_raw(&t, prefix, slots))));
                    continue;
                }
                let s = t.as_ref();
                let mut pos = 0;
                while let Some((start, end, slot_idx)) = find_next_math_token(&s[pos..], prefix) {
                    if start > 0 {
                        out.push(Event::Text(CowStr::from(s[pos..pos + start].to_string())));
                    }
                    if let Some(slot) = slots.get(slot_idx) {
                        let escaped = escape_html(slot.tex.trim());
                        let html_frag = if slot.block || slot.display {
                            format!("<span class=\"md-math-display\" data-math-display=\"1\">{}</span>", escaped)
                        } else {
                            format!("<span class=\"md-math-inline\" data-math-inline=\"1\">{}</span>", escaped)
                        };
                        out.push(Event::Html(CowStr::from(html_frag)));
                    } else {
                        out.push(Event::Text(CowStr::from(s[pos + start..pos + end].to_string())));
                    }
                    pos += end;
                }
                if pos < s.len() {
                    out.push(Event::Text(CowStr::from(s[pos..].to_string())));
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn protect_pdf_wiki_images(markdown: &str) -> (String, String, Vec<(String, Option<String>)>) {
    let mut wprefix = String::from("MDRSWIKITOK");
    while markdown.contains(&wprefix) {
        wprefix.push('X');
    }
    let lines: Vec<&str> = markdown.lines().collect();
    let mut out_lines: Vec<String> = Vec::with_capacity(lines.len());
    let mut slots: Vec<(String, Option<String>)> = Vec::new();
    let mut fence: Option<(usize, char, usize)> = None;

    for line in &lines {
        let (_bq_lead, bq_depth, after_bq) = split_bq_prefix(line);
        if let Some((f_bq, fc, flen)) = fence {
            out_lines.push((*line).to_string());
            let sub = strip_bq_depth(line, f_bq);
            if leading_ws_cols(sub) < 4 {
                let ts = sub.trim_start();
                let run = ts.chars().take_while(|&c| c == fc).count();
                if run >= flen && ts[run..].trim().is_empty() {
                    fence = None;
                }
            }
            continue;
        }
        if let Some((fc, flen)) = parse_fence_open(after_bq) {
            fence = Some((bq_depth, fc, flen));
            out_lines.push((*line).to_string());
            continue;
        }
        if leading_ws_cols(after_bq) >= 4 || !line.contains("![[") {
            out_lines.push((*line).to_string());
            continue;
        }
        let b = line.as_bytes();
        let mut out = String::with_capacity(line.len());
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'`' && count_prev_backslashes(b, i) % 2 == 0 {
                let mut j = i;
                while j < b.len() && b[j] == b'`' {
                    j += 1;
                }
                let run = j - i;
                if let Some(close) = find_backtick_run(b, j, run) {
                    out.push_str(&line[i..close + run]);
                    i = close + run;
                    continue;
                }
            }
            if line[i..].starts_with("![[") && count_prev_backslashes(b, i) % 2 == 0 {
                if let Some(rel) = line[i + 3..].find("]]") {
                    if rel > 0 && !line[i + 3..i + 3 + rel].contains('\n') {
                        let raw_spec = line[i + 3..i + 3 + rel].trim();
                        let (target, meta) = match raw_spec.split_once('|') {
                            Some((t, m)) => (t.trim(), Some(m.trim().to_string())),
                            None => (raw_spec, None),
                        };
                        let idx = slots.len();
                        slots.push((target.to_string(), meta));
                        out.push_str(&format!("{}{}END", wprefix, idx));
                        i += 3 + rel + 2;
                        continue;
                    }
                }
            }
            let ch_len = utf8_char_len(b[i]);
            let end = (i + ch_len).min(b.len());
            out.push_str(&line[i..end]);
            i = end;
        }
        out_lines.push(out);
    }

    let mut protected = out_lines.join("\n");
    if markdown.ends_with('\n') {
        protected.push('\n');
    }
    (protected, wprefix, slots)
}

fn utf8_char_len(lead: u8) -> usize {
    if lead < 0x80 {
        1
    } else if lead < 0xE0 {
        2
    } else if lead < 0xF0 {
        3
    } else {
        4
    }
}

fn restore_wiki_images_html(
    mut html: String,
    wprefix: &str,
    slots: &[(String, Option<String>)],
) -> String {
    if slots.is_empty() || !html.contains(wprefix) {
        return html;
    }
    for (idx, (target, meta)) in slots.iter().enumerate() {
        let tok = format!("{}{}END", wprefix, idx);
        if !html.contains(&tok) {
            continue;
        }
        let rewritten = rewrite_pdf_image_url(target);
        let meta_s = meta.as_deref().unwrap_or("");
        let is_width = !meta_s.is_empty()
            && meta_s
                .strip_suffix("px")
                .unwrap_or(meta_s)
                .chars()
                .all(|c| c.is_ascii_digit());
        let alt = if !meta_s.is_empty() && !is_width {
            meta_s
        } else {
            target.as_str()
        };
        let style_attr = if is_width {
            let digits = meta_s.strip_suffix("px").unwrap_or(meta_s);
            format!(" style=\"width:{}px;max-width:100%\"", digits)
        } else {
            String::new()
        };
        let img = if rewritten.is_empty() {
            format!("<img src=\"\" alt=\"{}\" />", escape_html(alt))
        } else {
            format!(
                "<img src=\"{}\" alt=\"{}\"{} />",
                escape_html(&rewritten),
                escape_html(alt),
                style_attr
            )
        };
        html = html.replace(&tok, &img);
    }
    html
}

fn restore_math_plain(text: &str, prefix: &str, slots: &[MathSlot]) -> String {
    if slots.is_empty() || !text.contains(prefix) {
        return text.to_string();
    }
    let mut out = text.to_string();
    for (idx, slot) in slots.iter().enumerate() {
        let kind = if slot.block {
            'B'
        } else if slot.display {
            'D'
        } else {
            'I'
        };
        let tok = format!("{}{}{}END", prefix, kind, idx);
        if out.contains(&tok) {
            out = out.replace(&tok, slot.tex.trim());
        }
    }
    out
}

fn enhance_callouts_html(mut html: String) -> String {
    const KINDS: [(&str, &str); 5] = [
        ("note", "NOTE"),
        ("tip", "TIP"),
        ("important", "IMPORTANT"),
        ("warning", "WARNING"),
        ("caution", "CAUTION"),
    ];
    for (cls, label) in KINDS {
        let mut cursor = 0;
        let mut out = String::with_capacity(html.len());
        let bytes = html.as_bytes();
        let needle = b"<blockquote>\n<p>[!";
        while let Some(rel) = html[cursor..].find("<blockquote>\n<p>[!") {
            let start = cursor + rel;
            let after_marker = start + needle.len();
            if let Some(close_rel) = html[after_marker..].find(']') {
                let tag_raw = &html[after_marker..after_marker + close_rel];
                if tag_raw.eq_ignore_ascii_case(label) {
                    let after_close = after_marker + close_rel + 1;
                    let valid_boundary = after_close >= bytes.len()
                        || matches!(bytes[after_close], b' ' | b'\t' | b'\n' | b'\r' | b'<');
                    if valid_boundary {
                        out.push_str(&html[cursor..start]);
                        out.push_str(&format!(
                            "<blockquote class=\"md-callout md-callout-{}\">\n<p><span class=\"md-callout-title\">{}</span>",
                            cls, label
                        ));
                        let mut skip = after_close;
                        if html[skip..].starts_with("<br />\n") {
                            skip += "<br />\n".len();
                            out.push_str("<br />\n");
                        } else if html[skip..].starts_with('\n') {
                            skip += 1;
                            out.push_str("<br />\n");
                        } else if html[skip..].starts_with(' ') {
                            skip += 1;
                        }
                        cursor = skip;
                        continue;
                    }
                }
            }
            out.push_str(&html[cursor..after_marker]);
            cursor = after_marker;
        }
        out.push_str(&html[cursor..]);
        html = out;
    }
    html
}

fn wrap_tables_html(html: String) -> String {
    if !html.contains("<table>") {
        return html;
    }
    html.replace("<table>", "<div class=\"table-wrap\"><table>")
        .replace("</table>", "</table></div>")
}

fn cmark_options() -> Options {
    let mut o = Options::empty();
    o.insert(Options::ENABLE_TABLES);
    o.insert(Options::ENABLE_FOOTNOTES);
    o.insert(Options::ENABLE_STRIKETHROUGH);
    o.insert(Options::ENABLE_TASKLISTS);
    o.insert(Options::ENABLE_SMART_PUNCTUATION);
    o
}

fn is_safe_data_image(clean_lower: &str) -> bool {
    const SAFE_DATA_PREFIXES: [&str; 7] = [
        "data:image/png;",
        "data:image/jpeg;",
        "data:image/jpg;",
        "data:image/gif;",
        "data:image/webp;",
        "data:image/bmp;",
        "data:image/x-icon;",
    ];
    SAFE_DATA_PREFIXES.iter().any(|p| clean_lower.starts_with(p))
}

fn has_ascii_scheme(clean_lower: &str) -> bool {
    let prefix = clean_lower.split(['/', '?', '#']).next().unwrap_or("");
    let Some((scheme, _)) = prefix.split_once(':') else {
        return false;
    };
    let mut bytes = scheme.bytes();
    matches!(bytes.next(), Some(b'a'..=b'z'))
        && bytes.all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'+' | b'-' | b'.'))
}

fn is_safe_url(url: &str, allow_mailto: bool, allow_data_image: bool) -> bool {
    let clean: String = url
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    if clean.is_empty() || clean.starts_with("//") {
        return false;
    }
    if clean.starts_with("http://") || clean.starts_with("https://") {
        return true;
    }
    if allow_mailto && (clean.starts_with("mailto:") || clean.starts_with("tel:")) {
        return true;
    }
    if allow_data_image && is_safe_data_image(&clean) {
        return true;
    }
    !has_ascii_scheme(&clean)
}

pub fn fragment(markdown: &str) -> String {
    fragment_with(markdown, false)
}

pub fn fragment_with(markdown: &str, allow_raw_html: bool) -> String {
    let (protected, prefix, slots) = protect_math(markdown);
    let raw_events: Vec<Event> = Parser::new_ext(&protected, cmark_options())
        .map(|ev| match ev {
            Event::Html(raw) | Event::InlineHtml(raw) if !allow_raw_html => {
                Event::Text(CowStr::from(raw.into_string()))
            }
            Event::Start(Tag::Link { link_type, dest_url, title, id }) if !is_safe_url(&dest_url, true, false) => {
                Event::Start(Tag::Link { link_type, dest_url: CowStr::from("#"), title, id })
            }
            Event::Start(Tag::Image { link_type, dest_url, title, id }) if !is_safe_url(&dest_url, false, true) => {
                Event::Start(Tag::Image { link_type, dest_url: CowStr::from(""), title, id })
            }
            other => other,
        })
        .collect();
    let restored = restore_math_events(raw_events, &prefix, &slots);
    let mut body = String::with_capacity(markdown.len() * 3 / 2);
    html::push_html(&mut body, restored.into_iter());
    body
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Render a markdown string to HTML, optionally as a full document.
pub fn to_html(markdown: &str, opts: &ExportOptions) -> String {
    let (protected, prefix, slots) = protect_math(markdown);
    let mut first_h1: Option<String> = None;
    let mut in_h1 = false;
    let mut h1_buf = String::new();
    let raw_events: Vec<Event> = Parser::new_ext(&protected, cmark_options())
        .map(|ev| match ev {
            Event::Html(raw) | Event::InlineHtml(raw) if !opts.allow_raw_html => {
                let s = raw.into_string();
                if in_h1 {
                    h1_buf.push_str(&s);
                }
                Event::Text(CowStr::from(s))
            }
            Event::Start(Tag::Heading { level: HeadingLevel::H1, .. }) => {
                if first_h1.is_none() {
                    in_h1 = true;
                    h1_buf.clear();
                }
                ev
            }
            Event::End(TagEnd::Heading(HeadingLevel::H1)) => {
                if in_h1 {
                    in_h1 = false;
                    let clean = h1_buf.trim().to_string();
                    if !clean.is_empty() {
                        first_h1 = Some(clean);
                    }
                }
                ev
            }
            Event::Text(ref t) => {
                if in_h1 {
                    h1_buf.push_str(t);
                }
                ev
            }
            Event::Code(ref c) => {
                if in_h1 {
                    h1_buf.push_str(c);
                }
                ev
            }
            Event::SoftBreak | Event::HardBreak => {
                if in_h1 {
                    h1_buf.push(' ');
                }
                ev
            }
            Event::Start(Tag::Link { link_type, dest_url, title, id }) if !is_safe_url(&dest_url, true, false) => {
                Event::Start(Tag::Link { link_type, dest_url: CowStr::from("#"), title, id })
            }
            Event::Start(Tag::Image { link_type, dest_url, title, id }) if !is_safe_url(&dest_url, false, true) => {
                Event::Start(Tag::Image { link_type, dest_url: CowStr::from(""), title, id })
            }
            other => other,
        })
        .collect();
    let restored = restore_math_events(raw_events, &prefix, &slots);
    let mut body = String::with_capacity(markdown.len() * 3 / 2);
    html::push_html(&mut body, restored.into_iter());
    if !opts.standalone {
        return body;
    }
    let body = wrap_tables_html(enhance_callouts_html(body));
    let has_math = !slots.is_empty();
    let title_raw = opts
        .title
        .clone()
        .or(first_h1)
        .unwrap_or_else(|| "Document".to_string());
    let title = restore_math_plain(&title_raw, &prefix, &slots);
    let head = "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n<title>";
    let mid = "</title>\n<style>\n";
    let tail = "\n</style>\n</head>\n<body class=\"markdown-body\">\n<main>\n";
    let mut out = String::new();
    out.push_str(head);
    out.push_str(&escape_html(&title));
    out.push_str(mid);
    out.push_str(EXPORT_CSS);
    if has_math {
        out.push_str(MATH_CSS);
        if let Some(kcss) = opts.katex_css.as_deref() {
            out.push('\n');
            out.push_str(kcss);
        }
    }
    out.push_str(&opts.extra_css);
    out.push_str(tail);
    out.push_str(&body);
    out.push_str("</main>\n");
    if has_math {
        if let Some(kjs) = opts.katex_js.as_deref() {
            out.push_str("<script>\n");
            out.push_str(&kjs.replace("</script", "<\\/script"));
            out.push_str("\n</script>\n<script>\n");
            out.push_str(KATEX_RENDER_JS);
            out.push_str("\n</script>\n");
        }
    }
    out.push_str("</body>\n</html>\n");
    out
}

/// Self-contained stylesheet: no network fonts, no third-party theme assets.
pub const EXPORT_CSS: &str = include_str!("theme.css");

/// Options for Better-Export-PDF style direct PDF HTML rendering.
#[derive(Debug, Clone)]
pub struct PdfHtmlOptions {
    pub title: Option<String>,
    pub page_size: String,
    pub landscape: bool,
    pub margin_mm: u32,
    pub margin_top_mm: u32,
    pub margin_right_mm: u32,
    pub margin_bottom_mm: u32,
    pub margin_left_mm: u32,
    pub scale: f32,
    pub show_title: bool,
    pub include_toc: bool,
    pub header_footer: bool,
    pub allow_raw_html: bool,
    pub preview: bool,
    pub vendor_prefix: String,
    pub date_text: Option<String>,
}

impl Default for PdfHtmlOptions {
    fn default() -> Self {
        PdfHtmlOptions {
            title: None,
            page_size: "A4".to_string(),
            landscape: false,
            margin_mm: 22,
            margin_top_mm: 22,
            margin_right_mm: 22,
            margin_bottom_mm: 22,
            margin_left_mm: 22,
            scale: 1.0,
            show_title: true,
            include_toc: false,
            header_footer: true,
            allow_raw_html: false,
            preview: false,
            vendor_prefix: "/vendor".to_string(),
            date_text: None,
        }
    }
}

fn page_dims_mm(page_size: &str, landscape: bool) -> (f32, f32) {
    let (w, h) = match page_size {
        "Letter" => (216.0, 279.0),
        "Legal" => (216.0, 356.0),
        "A5" => (148.0, 210.0),
        "A3" => (297.0, 420.0),
        _ => (210.0, 297.0),
    };
    if landscape { (h, w) } else { (w, h) }
}

fn heading_num(lvl: HeadingLevel) -> u8 {
    match lvl {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn sanitize_page_size(s: &str) -> &'static str {
    match s.trim().to_ascii_uppercase().as_str() {
        "LETTER" => "Letter",
        "LEGAL" => "Legal",
        "A5" => "A5",
        "A3" => "A3",
        _ => "A4",
    }
}

fn escape_css_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '<' => out.push_str("\\3c "),
            '>' => out.push_str("\\3e "),
            '/' => out.push_str("\\2f "),
            '\r' | '\n' => out.push(' '),
            _ => out.push(ch),
        }
    }
    out
}

fn encode_query_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn rewrite_pdf_image_url(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() || !is_safe_url(trimmed, false, true) {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("data:")
        || lower.starts_with("/api/asset")
    {
        return trimmed.to_string();
    }
    format!("/api/asset?path={}", encode_query_component(trimmed))
}

/// Render markdown to a print-grade light-paper HTML document ready for
/// headless Chromium `--print-to-pdf` or Android `PdfDocument` rendering.
pub fn to_pdf_html(markdown: &str, opts: &PdfHtmlOptions) -> String {
    let (math_protected, prefix, slots) = protect_math(markdown);
    let (protected, wprefix, wiki_slots) = protect_pdf_wiki_images(&math_protected);
    let mut headings: Vec<(u8, String, String)> = Vec::new();
    let mut in_heading: Option<(u8, String, String)> = None;
    let mut heading_seq: usize = 0;

    let mut events: Vec<Event> = Vec::new();
    for ev in Parser::new_ext(&protected, cmark_options()) {
        match ev {
            Event::Html(raw) | Event::InlineHtml(raw) if !opts.allow_raw_html => {
                let s = raw.into_string();
                if let Some((_, ref mut txt, _)) = in_heading {
                    txt.push_str(&s);
                }
                events.push(Event::Text(CowStr::from(s)));
            }
            Event::Start(Tag::Heading { level, classes, attrs, .. }) => {
                let id = format!("pdf-h-{}", heading_seq);
                heading_seq += 1;
                in_heading = Some((heading_num(level), String::new(), id.clone()));
                events.push(Event::Start(Tag::Heading {
                    level,
                    id: Some(CowStr::from(id)),
                    classes,
                    attrs,
                }));
            }
            Event::End(TagEnd::Heading(level)) => {
                if let Some((lvl, txt, id)) = in_heading.take() {
                    let clean = txt.trim().to_string();
                    if !clean.is_empty() {
                        headings.push((lvl, clean, id));
                    }
                }
                events.push(Event::End(TagEnd::Heading(level)));
            }
            Event::Text(t) => {
                if let Some((_, ref mut txt, _)) = in_heading {
                    txt.push_str(&t);
                }
                events.push(Event::Text(t));
            }
            Event::Code(c) => {
                if let Some((_, ref mut txt, _)) = in_heading {
                    txt.push_str(&c);
                }
                events.push(Event::Code(c));
            }
            Event::SoftBreak | Event::HardBreak => {
                if let Some((_, ref mut txt, _)) = in_heading {
                    txt.push(' ');
                }
                events.push(ev);
            }
            Event::Start(Tag::Link { link_type, dest_url, title, id }) if !is_safe_url(&dest_url, true, false) => {
                events.push(Event::Start(Tag::Link { link_type, dest_url: CowStr::from("#"), title, id }));
            }
            Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
                let rewritten = rewrite_pdf_image_url(&dest_url);
                events.push(Event::Start(Tag::Image {
                    link_type,
                    dest_url: CowStr::from(rewritten),
                    title,
                    id,
                }));
            }
            other => events.push(other),
        }
    }

    let restored = restore_math_events(events, &prefix, &slots);
    let mut raw_body = String::with_capacity(markdown.len() * 3 / 2);
    html::push_html(&mut raw_body, restored.into_iter());
    let body = enhance_callouts_html(restore_wiki_images_html(raw_body, &wprefix, &wiki_slots));

    let doc_title_raw = opts
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .or_else(|| {
            headings
                .iter()
                .find(|(lvl, _, _)| *lvl == 1)
                .map(|(_, text, _)| text.clone())
        })
        .unwrap_or_else(|| "Document".to_string());
    let doc_title = restore_math_plain(&doc_title_raw, &prefix, &slots);

    let page_size = sanitize_page_size(&opts.page_size);
    let orientation = if opts.landscape { "landscape" } else { "portrait" };
    let mt = if opts.header_footer {
        opts.margin_top_mm.clamp(10, 45)
    } else {
        opts.margin_top_mm.min(45)
    };
    let mr = opts.margin_right_mm.min(45);
    let mb = if opts.header_footer {
        opts.margin_bottom_mm.clamp(10, 45)
    } else {
        opts.margin_bottom_mm.min(45)
    };
    let ml = opts.margin_left_mm.min(45);
    let scale = opts.scale.clamp(0.6, 1.5);
    let base_pt = 10.5_f32 * scale;
    let vendor = opts.vendor_prefix.trim_end_matches('/');
    let (page_w_mm, page_h_mm) = page_dims_mm(page_size, opts.landscape);
    let max_img_h_mm = (page_h_mm - (mt as f32) - (mb as f32) - 8.0).max(40.0);
    let pad_t = (mt as f32 / page_w_mm) * 100.0;
    let pad_r = (mr as f32 / page_w_mm) * 100.0;
    let pad_b = (mb as f32 / page_w_mm) * 100.0;
    let pad_l = (ml as f32 / page_w_mm) * 100.0;
    let font_vw = (base_pt * 0.352778 / page_w_mm) * 100.0;

    let mut toc_html = String::new();
    if opts.include_toc && !headings.is_empty() {
        let min_lvl = headings.iter().map(|(l, _, _)| *l).min().unwrap_or(1);
        toc_html.push_str("<nav class=\"pdf-toc\"><div class=\"pdf-toc-title\">目录</div><ul>");
        for (lvl, text, id) in &headings {
            let indent = lvl.saturating_sub(min_lvl).min(4);
            let toc_label = restore_math_html_inline(&escape_html(text), &prefix, &slots);
            toc_html.push_str(&format!(
                "<li class=\"toc-d{}\"><a href=\"#{}\">{}</a></li>",
                indent,
                escape_html(id),
                toc_label
            ));
        }
        toc_html.push_str("</ul></nav>");
    }

    let mut header_html = String::new();
    if opts.show_title {
        let title_html = restore_math_html_inline(&escape_html(&doc_title_raw), &prefix, &slots);
        header_html.push_str("<header class=\"pdf-doc-header\"><h1 class=\"pdf-doc-title\">");
        header_html.push_str(&title_html);
        header_html.push_str("</h1>");
        if let Some(date) = opts.date_text.as_deref().filter(|d| !d.trim().is_empty()) {
            header_html.push_str("<div class=\"pdf-doc-meta\">");
            header_html.push_str(&escape_html(date.trim()));
            header_html.push_str("</div>");
        }
        header_html.push_str("</header>");
    }

    let running_css = if opts.header_footer {
        format!(
            "@top-left {{ content: \"{}\"; font-family: -apple-system, \"Segoe UI\", \"PingFang SC\", \"Microsoft YaHei\", sans-serif; font-size: 8.5pt; color: #7a828e; }}\n  @bottom-center {{ content: counter(page) \" / \" counter(pages); font-family: -apple-system, \"Segoe UI\", \"PingFang SC\", \"Microsoft YaHei\", sans-serif; font-size: 8.5pt; color: #7a828e; }}",
            escape_css_string(&doc_title)
        )
    } else {
        String::new()
    };

    let css = format!(
        r#"@page {{
  size: {page_size} {orientation};
  margin: {mt}mm {mr}mm {mb}mm {ml}mm;
  {running_css}
}}
@page :first {{
  @top-left {{ content: none; }}
}}
* {{ box-sizing: border-box; }}
html, body {{
  margin: 0;
  padding: 0;
  background: #ffffff;
  color: #1f2328;
  font-family: -apple-system, "Segoe UI", "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei", sans-serif;
  font-size: {base_pt:.2}pt;
  line-height: 1.72;
  -webkit-print-color-adjust: exact;
  print-color-adjust: exact;
}}
body.is-preview {{
  padding: {pad_t:.2}% {pad_r:.2}% {pad_b:.2}% {pad_l:.2}%;
  min-height: 100vh;
  display: flex;
  flex-direction: column;
  font-size: clamp(8.5px, {font_vw:.3}vw, 15px);
}}
.pdf-preview-run-head, .pdf-preview-run-foot {{
  font-size: 0.78em;
  color: #7a828e;
}}
.pdf-preview-run-head {{
  margin-bottom: 10px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}}
.pdf-preview-run-foot {{
  margin-top: auto;
  padding-top: 14px;
  text-align: center;
}}
@media print {{
  body.is-preview {{ padding: 0; display: block; font-size: {base_pt:.2}pt; }}
  .pdf-preview-run-head, .pdf-preview-run-foot {{ display: none; }}
}}
main.pdf-sheet {{
  max-width: 100%;
  width: 100%;
  margin: 0 auto;
}}
.pdf-doc-header {{
  margin: 0 0 18pt;
  padding-bottom: 10pt;
  border-bottom: 1.5pt solid #d8dee6;
}}
.pdf-doc-title {{
  margin: 0;
  font-size: 20pt;
  font-weight: 700;
  line-height: 1.28;
  color: #111827;
  letter-spacing: -0.01em;
}}
.pdf-doc-meta {{
  margin-top: 5pt;
  font-size: 9pt;
  color: #6b7280;
}}
.pdf-toc {{
  margin: 0 0 18pt;
  padding: 12pt 14pt;
  background: #f8fafc;
  border: 1pt solid #e2e8f0;
  border-radius: 6pt;
}}
.pdf-toc-title {{
  font-size: 10pt;
  font-weight: 650;
  color: #334155;
  margin-bottom: 6pt;
}}
.pdf-toc ul {{
  list-style: none;
  margin: 0;
  padding: 0;
}}
.pdf-toc li {{
  margin: 2.5pt 0;
  font-size: 9.5pt;
  line-height: 1.45;
}}
.pdf-toc li.toc-d1 {{ padding-left: 12pt; }}
.pdf-toc li.toc-d2 {{ padding-left: 24pt; color: #475569; }}
.pdf-toc li.toc-d3 {{ padding-left: 36pt; color: #64748b; }}
.pdf-toc li.toc-d4 {{ padding-left: 48pt; color: #64748b; }}
.pdf-toc a {{
  color: #1f2328;
  text-decoration: none;
}}
.pdf-toc a:hover {{ color: #2f6feb; }}
h1, h2, h3, h4, h5, h6 {{
  line-height: 1.32;
  margin: 1.45em 0 0.5em;
  font-weight: 650;
  color: #111827;
  break-after: avoid;
  page-break-after: avoid;
}}
h1 {{ font-size: 1.85em; margin-top: 1.2em; }}
h2 {{ font-size: 1.42em; border-bottom: 0.75pt solid #e5e7eb; padding-bottom: 0.22em; }}
h3 {{ font-size: 1.18em; }}
h4 {{ font-size: 1.05em; }}
h5, h6 {{ font-size: 0.98em; color: #4b5563; }}
p {{ margin: 0 0 0.75em; orphans: 3; widows: 3; }}
ul, ol {{ margin: 0 0 0.8em; padding-left: 1.6em; }}
li {{ margin: 0.2em 0; }}
a {{ color: #2f6feb; text-decoration: none; }}
code {{
  font-family: "JetBrains Mono", "Cascadia Code", Consolas, "Courier New", monospace;
  font-size: 0.88em;
  background: #f3f5f8;
  padding: 0.12em 0.35em;
  border-radius: 3pt;
  color: #1f2328;
  overflow-wrap: anywhere;
  word-break: break-word;
}}
pre {{
  background: #f6f8fa;
  border: 0.75pt solid #e5e7eb;
  padding: 10pt 12pt;
  border-radius: 6pt;
  overflow-x: auto;
  white-space: pre-wrap;
  word-break: break-word;
  margin: 0.9em 0;
}}
pre code {{ background: none; padding: 0; border-radius: 0; font-size: 0.86em; line-height: 1.55; overflow-wrap: break-word; }}
blockquote {{
  margin: 0.9em 0;
  padding: 4pt 12pt;
  color: #4b5563;
  border-left: 2.5pt solid #cbd5e1;
  background: #f8fafc;
  border-radius: 0 4pt 4pt 0;
}}
blockquote > :first-child {{ margin-top: 0; }}
blockquote p:last-child {{ margin-bottom: 0; }}
blockquote.md-callout {{
  padding: 6pt 12pt;
  color: #1f2328;
  border-left-width: 3pt;
}}
.md-callout-title {{
  display: inline-block;
  font-size: 0.82em;
  font-weight: 700;
  letter-spacing: 0.03em;
  padding: 1pt 6pt;
  border-radius: 3pt;
  margin-right: 5pt;
}}
blockquote.md-callout-note {{ border-left-color: #2f6feb; background: #eff6ff; }}
blockquote.md-callout-note .md-callout-title {{ background: #dbeafe; color: #1d4ed8; }}
blockquote.md-callout-tip {{ border-left-color: #1a7f37; background: #f0fdf4; }}
blockquote.md-callout-tip .md-callout-title {{ background: #dcfce7; color: #15803d; }}
blockquote.md-callout-important {{ border-left-color: #8250df; background: #f5f3ff; }}
blockquote.md-callout-important .md-callout-title {{ background: #ede9fe; color: #6d28d9; }}
blockquote.md-callout-warning {{ border-left-color: #bf8700; background: #fffbeb; }}
blockquote.md-callout-warning .md-callout-title {{ background: #fef3c7; color: #92400e; }}
blockquote.md-callout-caution {{ border-left-color: #cf222e; background: #fef2f2; }}
blockquote.md-callout-caution .md-callout-title {{ background: #fee2e2; color: #b91c1c; }}
table {{
  border-collapse: collapse;
  width: 100%;
  table-layout: fixed;
  margin: 1em 0;
  font-size: 0.92em;
}}
thead {{ display: table-header-group; }}
tr {{ break-inside: avoid; page-break-inside: avoid; }}
th, td {{
  border: 0.75pt solid #d8dee6;
  padding: 6pt 9pt;
  text-align: left;
  vertical-align: top;
  overflow-wrap: anywhere;
  word-break: break-word;
}}
th {{ background: #f3f6fa; font-weight: 600; color: #111827; }}
hr {{ border: 0; border-top: 0.75pt solid #e2e8f0; margin: 1.6em 0; }}
img {{ max-width: 100%; max-height: {max_img_h_mm:.1}mm; width: auto; height: auto; object-fit: contain; border-radius: 4pt; break-inside: avoid; page-break-inside: avoid; }}
del {{ color: #6b7280; }}
mark {{ background: #fef08a; color: #1f2328; padding: 0 2pt; border-radius: 2pt; }}
li:has(> input[type=checkbox]) {{ list-style: none; margin-left: -1.35em; }}
input[type=checkbox] {{ margin-right: 0.45em; accent-color: #2f6feb; vertical-align: middle; }}
.footnote-definition {{
  display: flex;
  align-items: baseline;
  gap: 5pt;
  margin-top: 5pt;
  padding-top: 4pt;
  border-top: 0.6pt solid #e2e8f0;
  font-size: 0.86em;
  color: #4b5563;
}}
.footnote-definition + .footnote-definition {{ border-top: 0; padding-top: 0; }}
.footnote-definition-label {{ flex: 0 0 auto; font-weight: 600; color: #2f6feb; }}
.footnote-definition p {{ margin: 0; }}
.pdf-math-block, .md-math-display {{ display: block; margin: 0.85em 0; padding: 0.25em 0; text-align: center; overflow-x: auto; overflow-y: hidden; break-inside: avoid; page-break-inside: avoid; }}
.pdf-mermaid {{ display: flex; justify-content: center; margin: 1em 0; padding: 8pt; background: #ffffff; border: 0.75pt solid #e5e7eb; border-radius: 6pt; break-inside: avoid; page-break-inside: avoid; overflow: hidden; }}
.pdf-mermaid svg {{ max-width: 100%; height: auto; }}
.md-math-inline .katex {{ font-size: 1.05em; line-height: 1; }}
.pdf-math-block .katex-display, .md-math-display .katex-display {{ margin: 0; padding: 0.15em 0; overflow-x: auto; overflow-y: hidden; }}
@media print {{
  .pdf-math-block, .md-math-display, .pdf-math-block .katex-display, .md-math-display .katex-display {{ overflow: visible !important; }}
}}
.hljs-keyword, .hljs-selector-tag {{ color: #cf222e; font-weight: 600; }}
.hljs-string, .hljs-attr {{ color: #0a3069; }}
.hljs-comment, .hljs-quote {{ color: #6e7781; font-style: italic; }}
.hljs-number, .hljs-literal {{ color: #0550ae; }}
.hljs-title, .hljs-section {{ color: #8250df; }}
"#
    );

    let has_mermaid = body.contains("language-mermaid");
    let mermaid_script_tag = if has_mermaid {
        format!("<script src=\"{}/mermaid.min.js\"></script>\n", escape_html(vendor))
    } else {
        String::new()
    };

    let enhance_script = format!(
        r#"<script>
(function () {{
  var pendingAsync = false;
  function finishReady() {{ window.__pdfReady = true; }}
  try {{
    var mermaidCodes = Array.prototype.slice.call(document.querySelectorAll("pre > code.language-mermaid"));
    if (window.hljs) {{
      var codes = document.querySelectorAll("pre code");
      for (var i = 0; i < codes.length; i++) {{
        if (codes[i].classList && codes[i].classList.contains("language-mermaid")) continue;
        try {{ window.hljs.highlightElement(codes[i]); }} catch (e) {{}}
      }}
    }}
    var wikiScope = document.querySelector(".pdf-sheet") || document.body;
    if (wikiScope) {{
      var wWalker = document.createTreeWalker(wikiScope, NodeFilter.SHOW_TEXT, null);
      var wNodes = [];
      while (wWalker.nextNode()) {{
        var wt = wWalker.currentNode;
        if (wt.parentElement && wt.parentElement.closest("code, pre, .katex, [data-math-display], [data-math-inline]")) continue;
        if (wt.nodeValue && wt.nodeValue.indexOf("![[") >= 0) wNodes.push(wt);
      }}
      for (var wi = 0; wi < wNodes.length; wi++) {{
        var wtn = wNodes[wi];
        var wval = wtn.nodeValue;
        var wre = /!\[\[([^\]\n]+?)\]\]/g;
        if (!wre.test(wval)) continue;
        wre.lastIndex = 0;
        var wfrag = document.createDocumentFragment();
        var wlast = 0, wm;
        while ((wm = wre.exec(wval)) !== null) {{
          if (wm.index > wlast) wfrag.appendChild(document.createTextNode(wval.slice(wlast, wm.index)));
          var rawSpec = wm[1].trim();
          var pipeIdx = rawSpec.indexOf("|");
          var targetPath = (pipeIdx >= 0 ? rawSpec.slice(0, pipeIdx) : rawSpec).trim();
          var metaText = pipeIdx >= 0 ? rawSpec.slice(pipeIdx + 1).trim() : "";
          var img = document.createElement("img");
          img.src = /^(https?:\/\/|data:image\/)/i.test(targetPath)
            ? targetPath
            : "/api/asset?path=" + encodeURIComponent(targetPath);
          img.alt = (metaText && !/^\d+(?:px)?$/i.test(metaText)) ? metaText : targetPath;
          if (/^\d+(?:px)?$/i.test(metaText)) {{
            img.style.width = parseInt(metaText, 10) + "px";
            img.style.maxWidth = "100%";
          }}
          wfrag.appendChild(img);
          wlast = wre.lastIndex;
        }}
        if (wlast < wval.length) wfrag.appendChild(document.createTextNode(wval.slice(wlast)));
        wtn.parentNode.replaceChild(wfrag, wtn);
      }}
    }}
    {katex_render}
    var dispMaths = document.querySelectorAll(".katex-display > .katex");
    for (var di = 0; di < dispMaths.length; di++) {{
      var km = dispMaths[di];
      var box = km.parentElement;
      if (box && box.clientWidth > 0 && km.scrollWidth > box.clientWidth) {{
        var ratio = Math.max(0.5, (box.clientWidth - 4) / km.scrollWidth);
        km.style.fontSize = (ratio * 100).toFixed(1) + "%";
      }}
    }}
    if (mermaidCodes.length && window.mermaid) {{
      pendingAsync = true;
      window.mermaid.initialize({{ startOnLoad: false, securityLevel: "strict", theme: "default" }});
      var tasks = mermaidCodes.map(function (codeEl, idx) {{
        var pre = codeEl.parentElement;
        var src = (codeEl.textContent || "").trim();
        var holder = document.createElement("div");
        holder.className = "pdf-mermaid";
        if (pre && pre.parentNode) pre.parentNode.replaceChild(holder, pre);
        return window.mermaid.render("pdf-mmd-" + idx + "-" + Date.now(), src).then(function (res) {{
          holder.innerHTML = (res && res.svg) ? res.svg : "";
        }}).catch(function () {{
          holder.textContent = src;
        }});
      }});
      Promise.all(tasks).then(finishReady, finishReady);
    }}
  }} finally {{
    if (!pendingAsync) finishReady();
  }}
}})();
</script>"#,
        katex_render = KATEX_RENDER_JS
    );

    let body_cls = if opts.preview { " class=\"is-preview\"" } else { "" };
    let preview_head = if opts.preview && opts.header_footer {
        format!("<div class=\"pdf-preview-run-head\">{}</div>", escape_html(&doc_title))
    } else {
        String::new()
    };
    let preview_foot = if opts.preview && opts.header_footer {
        "<div class=\"pdf-preview-run-foot\">1 / 1</div>"
    } else {
        ""
    };

    format!(
        "<!doctype html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n<title>{}</title>\n<link rel=\"stylesheet\" href=\"{}/katex.min.css\">\n<style>\n{}\n</style>\n</head>\n<body{}>\n{}<main class=\"pdf-sheet\">\n{}{}{}\n</main>\n{}\n<script src=\"{}/katex.min.js\"></script>\n<script src=\"{}/hljs.min.js\"></script>\n{}{}\n</body>\n</html>\n",
        escape_html(&doc_title),
        escape_html(vendor),
        css,
        body_cls,
        preview_head,
        header_html,
        toc_html,
        body,
        preview_foot,
        escape_html(vendor),
        escape_html(vendor),
        mermaid_script_tag,
        enhance_script
    )
}

/// Options for long-image PNG HTML rendering (headless Chromium or Android WebView).
#[derive(Debug, Clone)]
pub struct PngHtmlOptions {
    pub title: Option<String>,
    pub width_px: u32,
    pub dark: bool,
    pub show_title: bool,
    pub scale: f32,
    pub allow_raw_html: bool,
    pub vendor_prefix: String,
    pub date_text: Option<String>,
}

impl Default for PngHtmlOptions {
    fn default() -> Self {
        PngHtmlOptions {
            title: None,
            width_px: 860,
            dark: false,
            show_title: true,
            scale: 1.0,
            allow_raw_html: false,
            vendor_prefix: "/vendor".to_string(),
            date_text: None,
        }
    }
}

/// Render markdown as a crisp card-styled HTML document tailored for full-height PNG capture.
pub fn to_png_html(markdown: &str, opts: &PngHtmlOptions) -> String {
    let pdf_opts = PdfHtmlOptions {
        title: opts.title.clone(),
        page_size: "A4".to_string(),
        landscape: false,
        margin_mm: 0,
        margin_top_mm: 0,
        margin_right_mm: 0,
        margin_bottom_mm: 0,
        margin_left_mm: 0,
        scale: opts.scale.clamp(0.75, 1.5),
        show_title: opts.show_title,
        include_toc: false,
        header_footer: false,
        allow_raw_html: opts.allow_raw_html,
        preview: false,
        vendor_prefix: opts.vendor_prefix.clone(),
        date_text: opts.date_text.clone(),
    };
    let mut html = to_pdf_html(markdown, &pdf_opts);
    let w = opts.width_px.clamp(360, 1400);
    let (outer_pad, card_pad) = if w <= 620 {
        ("14px", "22px 22px 18px")
    } else {
        ("24px", "36px 40px 28px")
    };
    let dark_css = if opts.dark {
        r#"
html, body { background: #161a20 !important; color: #e2e8f0 !important; }
main.pdf-sheet { background: #1d222a; border-color: #2e3643; box-shadow: none; }
.pdf-doc-header { border-bottom-color: #2e3643; }
.pdf-doc-title, h1, h2, h3, h4, h5, h6 { color: #f8fafc !important; }
h2 { border-bottom-color: #2e3643 !important; }
a { color: #60a5fa !important; }
code { background: #262d38 !important; color: #e2e8f0 !important; }
pre { background: #14181f !important; border-color: #2e3643 !important; }
blockquote { background: #232934 !important; border-left-color: #475569 !important; color: #cbd5e1 !important; }
th { background: #252c37 !important; color: #f1f5f9 !important; }
th, td { border-color: #334155 !important; }
hr { border-top-color: #2e3643 !important; }
.pdf-mermaid { background: #14181f !important; border-color: #2e3643 !important; }
.png-brand-foot { color: #64748b; border-top-color: #2a323f; }
"#
    } else {
        r#"
html, body { background: #f4f5f7 !important; color: #1f2328 !important; }
main.pdf-sheet { background: #ffffff; border-color: #e5e7eb; }
.png-brand-foot { color: #94a3b8; border-top-color: #eef0f3; }
"#
    };
    let png_css = format!(
        r#"<style id="mdrs-png-override">
html {{
  width: {w}px;
  max-width: 100%;
  margin: 0;
  padding: 0;
  overflow: hidden;
}}
body {{
  width: 100%;
  margin: 0;
  padding: {outer_pad};
  overflow: hidden;
  font-size: {fs:.2}px !important;
  line-height: 1.75;
}}
main.pdf-sheet {{
  width: 100%;
  max-width: 100%;
  margin: 0;
  padding: {card_pad};
  border: 1px solid #e5e7eb;
  border-radius: 14px;
  overflow-wrap: break-word;
}}
img {{ max-height: none !important; }}
pre {{ white-space: pre-wrap; word-break: break-word; overflow: visible !important; }}
table {{ table-layout: auto; width: 100%; }}
.png-brand-foot {{
  margin-top: 24px;
  padding-top: 12px;
  border-top: 1px solid #eef0f3;
  font-size: 12px;
  text-align: right;
  letter-spacing: 0.02em;
}}
{dark_css}
</style>"#,
        w = w,
        outer_pad = outer_pad,
        card_pad = card_pad,
        fs = 15.5_f32 * opts.scale.clamp(0.75, 1.5),
        dark_css = dark_css
    );
    let png_footer = "<footer class=\"png-brand-foot\">由 点墨 导出</footer>\n</main>";
    let height_probe = r#"<script>
(function () {
  function reportHeight() {
    var h = Math.max(200, Math.ceil(Math.max(
      document.documentElement ? document.documentElement.scrollHeight : 0,
      document.body ? document.body.scrollHeight : 0
    )));
    document.title = "MDRS_PNG_H:" + h;
  }
  var tries = 0;
  function poll() {
    tries++;
    var ready = !!window.__pdfReady;
    var imgs = document.images || [];
    for (var i = 0; ready && i < imgs.length; i++) {
      if (!imgs[i].complete) ready = false;
    }
    if (ready || tries >= 40) {
      reportHeight();
    } else {
      setTimeout(poll, 80);
    }
  }
  setTimeout(poll, 40);
})();
</script>"#;
    if opts.dark {
        html = html.replace("theme: \"default\"", "theme: \"dark\"");
    }
    html = html.replace("</head>", &format!("{}\n</head>", png_css));
    html = html.replace("</main>", png_footer);
    html = html.replace("</body>", &format!("{}\n</body>", height_probe));
    html
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragment_renders_tables_and_strike() {
        let html = fragment("| a | b |\n|---|---|\n| 1 | 2 |\n\n~~x~~");
        assert!(html.contains("<table>"));
        assert!(html.contains("<del>"));
    }

    #[test]
    fn standalone_document_is_self_contained() {
        let html = to_html("# Hello\n\ntext", &ExportOptions::default());
        assert!(html.starts_with("<!doctype html>"));
        assert!(html.contains("<h1>Hello</h1>"));
        assert!(!html.contains("http://"));
        assert!(!html.contains("https://"));
    }

    #[test]
    fn pdf_html_renders_toc_page_rules_and_escapes_dangerous_markup() {
        let md = "# Title One\n\n## Sub Two\n\n![pic](<assets/img 1.png>)\n\n[bad](javascript:alert(1))\n\n<script>alert(1)</script>";
        let opts = PdfHtmlOptions {
            title: Some("My \"Doc\" \\ Test".to_string()),
            page_size: "Letter".to_string(),
            landscape: true,
            margin_mm: 12,
            margin_top_mm: 15,
            margin_right_mm: 12,
            margin_bottom_mm: 18,
            margin_left_mm: 20,
            scale: 1.15,
            show_title: true,
            include_toc: true,
            header_footer: true,
            allow_raw_html: false,
            preview: true,
            vendor_prefix: "/vendor".to_string(),
            date_text: Some("2026-12-02".to_string()),
        };
        let html = to_pdf_html(md, &opts);
        assert!(html.contains("size: Letter landscape;"));
        assert!(html.contains("margin: 15mm 12mm 18mm 20mm;"));
        assert!(html.contains("<body class=\"is-preview\">"));
        assert!(html.contains("pdf-preview-run-foot"));
        assert!(html.contains("<nav class=\"pdf-toc\">"));
        assert!(html.contains("<h1 id=\"pdf-h-0\">Title One</h1>"));
        assert!(html.contains("<a href=\"#pdf-h-1\">Sub Two</a>"));
        assert!(html.contains("/api/asset?path=assets%2Fimg%201.png"));
        assert!(!html.contains("javascript:alert(1)"));
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(html.contains("2026-12-02"));
    }

    #[test]
    fn rejects_unsafe_urls_heading_attrs_and_css_breakout() {
        let html = fragment("# Hi {#custom onclick=alert(1)}\n\n[v](vbscript:msgbox(1))\n\n![s](data:image/svg+xml,<svg/>)\n\n![p](data:image/png;base64,AAAA)");
        assert!(html.contains("<h1>Hi {#custom onclick=alert(1)}</h1>"));
        assert!(!html.contains("<h1 id="));
        assert!(!html.contains("vbscript:"));
        assert!(!html.contains("data:image/svg+xml"));
        assert!(html.contains("data:image/png;base64,AAAA"));

        let opts = PdfHtmlOptions {
            title: Some("</style><script>alert(1)</script>".to_string()),
            ..PdfHtmlOptions::default()
        };
        let pdf = to_pdf_html("# Ok", &opts);
        assert!(pdf.contains("\\3c \\2f style\\3e \\3c script\\3e "));
        assert!(!pdf.contains("content: \"</style>"));
    }

    #[test]
    fn protects_inline_and_block_latex_from_markdown_mangling() {
        let md = concat!(
            "# $\\alpha_1$ Heading\n\n",
            "设向量 $\\mathbf{x}_1, \\mathbf{y}_2 \\in \\mathbf{R}^n$ 且价格 \\$100。\n\n",
            "- 添加参数：$$\\min_\\theta \\frac{1}{N}\\sum_{i=1}^N \\mathcal{L}(y_i,f_\\theta(x_i))+\\lambda\\Omega(\\theta)$$\n\n",
            "$$\n\\begin{aligned}\na_1 &= b_1 \\\\\nc_2 &= \\{ d_2 \\}\n\\end{aligned}\n$$\n\n",
            "`$not_math_1$`\n\n",
            "```\n$not_math_2$\n```\n"
        );
        let frag = fragment(md);
        assert!(!frag.contains("<em>1"));
        assert!(!frag.contains("<em>2"));
        assert!(!frag.contains("MDRSMATHTOK"));
        assert!(frag.contains("<span class=\"md-math-inline\" data-math-inline=\"1\">\\mathbf{x}_1, \\mathbf{y}_2 \\in \\mathbf{R}^n</span>"));
        assert!(frag.contains("<span class=\"md-math-display\" data-math-display=\"1\">\\min_\\theta \\frac{1}{N}\\sum_{i=1}^N \\mathcal{L}(y_i,f_\\theta(x_i))+\\lambda\\Omega(\\theta)</span>"));
        assert!(frag.contains("<div class=\"pdf-math-block md-math-display\" data-math-display=\"1\">\\begin{aligned}\na_1 &amp;= b_1 \\\\\nc_2 &amp;= \\{ d_2 \\}\n\\end{aligned}</div>"));
        assert!(frag.contains("<code>$not_math_1$</code>"));
        assert!(frag.contains("<code>$not_math_2$\n</code>"));
        assert!(frag.contains("$100"));

        let pdf = to_pdf_html(md, &PdfHtmlOptions { include_toc: true, ..PdfHtmlOptions::default() });
        assert!(!pdf.contains("MDRSMATHTOK"));
        assert!(pdf.contains("<title>\\alpha_1 Heading</title>"));
        assert!(pdf.contains("<span class=\"md-math-inline\" data-math-inline=\"1\">\\alpha_1</span>"));
        assert!(pdf.contains("document.querySelectorAll(\"[data-math-display], [data-math-inline]\")"));
    }

    #[test]
    fn standalone_html_embeds_katex_only_when_math_present() {
        let with_katex = ExportOptions {
            katex_css: Some("/*katex-css*/".to_string()),
            katex_js: Some("window.katex={};".to_string()),
            ..ExportOptions::default()
        };
        let plain_html = to_html("# Plain\n\nNo formulas here.", &with_katex);
        assert!(!plain_html.contains("/*katex-css*/"));
        assert!(!plain_html.contains("window.katex={};"));

        let math_html = to_html("# $\\beta_0$\n\nValue $x_1^2 + y_2^2$.", &with_katex);
        assert!(math_html.contains("/*katex-css*/"));
        assert!(math_html.contains("window.katex={};"));
        assert!(math_html.contains("<title>\\beta_0</title>"));
        assert!(math_html.contains("data-math-inline=\"1\">x_1^2 + y_2^2</span>"));
        assert!(!math_html.contains("MDRSMATHTOK"));
    }

    #[test]
    fn math_protection_handles_attributes_code_setext_and_wiki_images() {
        let md = concat!(
            "```python\n# not the title\n```\n\n",
            "# Real Title\n\n",
            "![Plot of $f(x)$](plot.png) and [q](https://e.com/?a=$1&b=$2)\n\n",
            "> ```bash\n> echo \"$A $B\"\n> ```\n\n",
            "    $IND_A $IND_B\n\n",
            "Price $5, code `$x$`, total $10.\n\n",
            "$$\nx = 1\n$$\n---\n\n",
            "$$$ literal triple\n\n",
            "![[fig--1_note.png|300]]\n"
        );
        let html = to_html(md, &ExportOptions::default());
        assert!(html.contains("<title>Real Title</title>"), "{}", html);
        assert!(html.contains("<img src=\"plot.png\" alt=\"Plot of $f(x)$\""), "{}", html);
        assert!(html.contains("href=\"https://e.com/?a=$1&amp;b=$2\""), "{}", html);
        assert!(!html.contains("<code><span"), "{}", html);
        assert!(html.contains("<hr />"), "{}", html);
        assert!(!html.contains("<h2>"), "{}", html);
        assert!(html.contains("$$$ literal triple"), "{}", html);

        let pdf = to_pdf_html(md, &PdfHtmlOptions::default());
        assert!(pdf.contains("src=\"/api/asset?path=fig--1_note.png\""), "{}", pdf);
        assert!(pdf.contains("style=\"width:300px;max-width:100%\""), "{}", pdf);
    }

    #[test]
    fn protects_latex_paren_and_bracket_delimiters() {
        let md = "哈密顿算子 \\(\\hat{H}\\) 与公式：\n\n\\[\n\\hat{H}\\psi = E\\psi\n\\]\n\n行内代码 `\\(x\\)` 不变。\n";
        let html = to_html(md, &ExportOptions::default());
        assert!(html.contains("data-math-inline=\"1\">\\hat{H}</span>"), "{}", html);
        assert!(html.contains("data-math-display=\"1\">\\hat{H}\\psi = E\\psi</div>"), "{}", html);
        assert!(html.contains("<code>\\(x\\)</code>"), "{}", html);
    }
}
