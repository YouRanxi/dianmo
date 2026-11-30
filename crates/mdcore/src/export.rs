//! HTML export (standalone document) built on pulldown-cmark.

use pulldown_cmark::{html, CowStr, Event, Options, Parser, Tag};

pub struct ExportOptions {
    pub title: Option<String>,
    pub standalone: bool,
    pub extra_css: String,
    pub allow_raw_html: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        ExportOptions { title: None, standalone: true, extra_css: String::new(), allow_raw_html: false }
    }
}

fn cmark_options() -> Options {
    let mut o = Options::empty();
    o.insert(Options::ENABLE_TABLES);
    o.insert(Options::ENABLE_FOOTNOTES);
    o.insert(Options::ENABLE_STRIKETHROUGH);
    o.insert(Options::ENABLE_TASKLISTS);
    o.insert(Options::ENABLE_SMART_PUNCTUATION);
    o.insert(Options::ENABLE_HEADING_ATTRIBUTES);
    o
}

fn is_dangerous_url(url: &str) -> bool {
    let clean: String = url
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    clean.starts_with("javascript:") || clean.starts_with("vbscript:") || clean.starts_with("data:text/html")
}

pub fn fragment(markdown: &str) -> String {
    fragment_with(markdown, false)
}

pub fn fragment_with(markdown: &str, allow_raw_html: bool) -> String {
    let parser = Parser::new_ext(markdown, cmark_options()).map(|ev| match ev {
        Event::Html(raw) | Event::InlineHtml(raw) if !allow_raw_html => {
            Event::Text(CowStr::from(raw.into_string()))
        }
        Event::Start(Tag::Link { link_type, dest_url, title, id }) if is_dangerous_url(&dest_url) => {
            Event::Start(Tag::Link { link_type, dest_url: CowStr::from("#"), title, id })
        }
        Event::Start(Tag::Image { link_type, dest_url, title, id }) if is_dangerous_url(&dest_url) => {
            Event::Start(Tag::Image { link_type, dest_url: CowStr::from(""), title, id })
        }
        other => other,
    });
    let mut body = String::with_capacity(markdown.len() * 3 / 2);
    html::push_html(&mut body, parser);
    body
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Render a markdown string to HTML, optionally as a full document.
pub fn to_html(markdown: &str, opts: &ExportOptions) -> String {
    let body = fragment_with(markdown, opts.allow_raw_html);
    if !opts.standalone {
        return body;
    }
    let title = opts
        .title
        .clone()
        .or_else(|| {
            markdown
                .lines()
                .find(|l| l.trim_start().starts_with("# "))
                .map(|l| l.trim_start_matches("# ").trim().to_string())
        })
        .unwrap_or_else(|| "Document".to_string());
    let head = "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n<title>";
    let mid = "</title>\n<style>\n";
    let tail = "\n</style>\n</head>\n<body class=\"markdown-body\">\n<main>\n";
    let end = "</main>\n</body>\n</html>\n";
    let mut out = String::new();
    out.push_str(head);
    out.push_str(&escape_html(&title));
    out.push_str(mid);
    out.push_str(EXPORT_CSS);
    out.push_str(&opts.extra_css);
    out.push_str(tail);
    out.push_str(&body);
    out.push_str(end);
    out
}

/// Self-contained stylesheet: no network fonts, no third-party theme assets.
pub const EXPORT_CSS: &str = include_str!("theme.css");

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
}
