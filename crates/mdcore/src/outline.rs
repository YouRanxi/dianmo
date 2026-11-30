//! Outline extraction (headings) for the sidebar and the TOC.

use serde::Serialize;

use crate::block::{Block, BlockKind};
use crate::inline::strip_markup;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Heading {
    pub level: u8,
    pub text: String,
    pub line: usize,
}

pub fn build(blocks: &[Block], lines: &[&str]) -> Vec<Heading> {
    let mut out = Vec::new();
    for b in blocks {
        if let BlockKind::Heading(level) = b.kind {
            let raw = lines.get(b.start).copied().unwrap_or("");
            let body = raw.trim_start().trim_start_matches('#');
            let text = strip_markup(body.trim()).replace('|', "");
            if text.is_empty() {
                continue;
            }
            out.push(Heading { level, text, line: b.start });
        }
    }
    out
}

/// GitHub-style anchor slug for exported HTML.
pub fn slug(text: &str) -> String {
    let mut s = String::new();
    for c in text.chars() {
        if c.is_alphanumeric() {
            s.extend(c.to_lowercase());
        } else if c == ' ' || c == '-' || c == '_' {
            if !s.ends_with('-') {
                s.push('-');
            }
        }
    }
    s.trim_matches('-').to_string()
}
