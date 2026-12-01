//! In-document search: literal, whole-word and regular expression modes.

use regex::{Regex, RegexBuilder};
use serde::Serialize;

#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { case_sensitive: false, whole_word: false, regex: false }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Hit {
    pub line: usize,
    pub col: usize,
    pub len: usize,
    pub preview: String,
    pub before: String,
    pub matched: String,
    pub after: String,
}

fn build(q: &str, o: &Options) -> Result<Regex, String> {
    let mut pat = if o.regex { q.to_string() } else { regex::escape(q) };
    if o.whole_word {
        // Wrapping a user pattern in a non-capturing group keeps group numbers
        // intact, so "whole word + regex" behaves like the switch says instead
        // of being silently ignored.
        pat = if o.regex {
            format!("\\b(?:{})\\b", pat)
        } else {
            format!("\\b{}\\b", pat)
        };
    }
    RegexBuilder::new(&pat)
        .case_insensitive(!o.case_sensitive)
        .multi_line(true)
        .dot_matches_new_line(false)
        .build()
        .map_err(|e| format!("invalid pattern: {}", e))
}

pub fn search(text: &str, q: &str, o: &Options, limit: usize) -> Result<Vec<Hit>, String> {
    let limit = if limit == 0 { 500 } else { limit };
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let re = build(q, o)?;
    let mut hits = Vec::new();
    for (li, line) in text.split('\n').enumerate() {
        if hits.len() >= limit {
            break;
        }
        for m in re.find_iter(line) {
            if hits.len() >= limit {
                break;
            }
            let col = line[..m.start()].encode_utf16().count();
            let matched = m.as_str();
            let len = matched.encode_utf16().count();
            let (before, after) = window(line, m.start(), m.end(), 60);
            let preview = format!("{}{}{}", before, matched, after);
            hits.push(Hit {
                line: li,
                col,
                len,
                preview: preview.replace('\t', " "),
                before: before.to_string(),
                matched: matched.to_string(),
                after: after.to_string(),
            });
        }
    }
    Ok(hits)
}

fn window(line: &str, start: usize, end: usize, ctx: usize) -> (&str, &str) {
    let mut s = start.saturating_sub(ctx);
    while s < start && !line.is_char_boundary(s) {
        s += 1;
    }
    let mut e = (end + ctx).min(line.len());
    while e > end && !line.is_char_boundary(e) {
        e -= 1;
    }
    (&line[s..start], &line[end..e])
}

pub fn replace_all(text: &str, q: &str, with: &str, o: &Options) -> Result<(String, usize), String> {
    if q.is_empty() {
        return Ok((text.to_string(), 0));
    }
    let re = build(q, o)?;
    let mut count = 0usize;
    let out = if o.regex {
        re.replace_all(text, |caps: &regex::Captures| {
            count += 1;
            let mut rep = String::new();
            caps.expand(with, &mut rep);
            rep
        })
        .into_owned()
    } else {
        // Literal search: the replacement is plain text. Expanding it would eat
        // any "$1" or "${name}" the user actually typed, and a literal query has
        // no groups to expand in the first place.
        re.replace_all(text, |_: &regex::Captures| {
            count += 1;
            with.to_string()
        })
        .into_owned()
    };
    Ok((out, count))
}
