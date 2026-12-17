//! Incremental block parsing.
//!
//! `block::parse_block_at` classifies one block from the lines it starts at, so a
//! parse can be resumed at any line and the tail of a resumed parse is the same
//! as the tail of a whole-document parse. That is the whole trick here:
//!
//! 1. diff the old and new text byte-wise to find the changed byte range;
//! 2. turn it into a line range `[a, b]`;
//! 3. reparse from the start of the block that contains line `a` (one block
//!    earlier: a block that ends just before the edit can still grow into it);
//! 4. stop as soon as a block boundary lands on a line that is *also* a block
//!    boundary in the old parse, past the change — everything from there on is
//!    byte-identical text, so the old blocks are still correct, only shifted.
//!
//! # Why a fence, a table, an HTML block or the front matter can never be cut in half
//!
//! The reparse starts on a block start and only ever resynchronises on a block
//! start, and `parse_block_at` reads nothing before the line it starts at. So a
//! multi-line block that straddles the edit is always reparsed from its own
//! first line to its own last line: its boundary is *extended to the block end*
//! by construction rather than by a per-kind special case. Concretely:
//!
//! * the start is `blocks[bi].start`, where `bi` is the last old block that ends
//!   before the first changed line — so the block that owns the edit, and the
//!   block before it (which may grow into the edit), are both reparsed whole;
//! * the end is either the end of the document, or a line that is a block start
//!   in *both* parses and whose bytes are inside the common suffix. A line in
//!   the middle of a fence therefore cannot be used as a resynchronisation
//!   point, because it is not a block start.
//!
//! `Patch::from_line` and `Patch::resume_old_line` expose those two boundaries
//! so tests can assert the invariant directly instead of only comparing output.
//!
//! The block vector is edited in place: blocks before the edit are kept, the
//! reparsed ones replace the old middle, and the tail is moved and shifted. On a
//! 64k-line document cloning the vectors instead cost more than the full parse
//! it was meant to avoid.
//!
//! # When it gives up (falls back to a full parse)
//!
//! Correctness is never traded for speed. `patch_in_place` returns `None`, and
//! the caller runs `block::parse_blocks`, in these situations:
//!
//! * the new text contains a carriage return — `Doc::replace` would normalise
//!   it to a newline and every byte offset computed here would be off by one;
//! * the old or the new text is empty;
//! * the block list or the line index handed in is empty, or does not start at 0
//!   (a caller that has not kept them in step with the text);
//! * `parse_block_at` fails to advance (defensive; it cannot happen with the
//!   current grammar);
//! * the only resynchronisation point found lies *before* the block the reparse
//!   started from, which would mean the splice is not contiguous.
//!
//! None of those are reachable from a normal edit; they are listed because the
//! fallback is the thing that makes the fast path safe to trust.

use crate::block::{self, Block};

/// Extra lines parsed past the change before a resynchronisation point is even
/// considered. One block of margin keeps a boundary that depends on its
/// neighbour (a table's last row, a fence's closing line) from being accepted
/// on the strength of a single line.
const LOOKAHEAD_LINES: usize = 2;

/// Geometry of one successful incremental parse.
///
/// The two line numbers are the guarantee this module makes: the reparse starts
/// on a block start and resumes on a block start, so no block is ever split.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Patch {
    /// How many blocks had to be reparsed.
    pub reparsed: usize,
    /// First line reparsed. Always the `start` of a block in the old parse.
    pub from_line: usize,
    /// One past the last line reparsed, in the new text.
    pub to_line: usize,
    /// When the tail was reused, the old line it resumes at. Always the `start`
    /// of a block in the old parse. `None` when the reparse ran to the end.
    pub resume_old_line: Option<usize>,
    /// How many old blocks the reparsed ones replaced.
    pub dropped: usize,
}

/// A successful incremental parse.
#[derive(Debug)]
pub struct Patched {
    /// The block structure of the new text.
    pub blocks: Vec<Block>,
    /// Where the reparse started and stopped; see `Patch`.
    pub info: Patch,
}

/// Byte offset of the first byte of every line (the line index of `text`).
pub fn line_starts(text: &str) -> Vec<usize> {
    let mut v = Vec::with_capacity(text.len() / 24 + 1);
    v.push(0);
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            v.push(i + 1);
        }
    }
    v
}

/// The same line index, derived from the pieces of `text.split('\n')` instead of
/// from a second scan of the text: the pieces and their separators reconstruct
/// the text exactly, so `starts[i]` is the byte offset of piece `i`.
fn starts_from_split(pieces: &[&str]) -> Vec<usize> {
    let mut v = Vec::with_capacity(pieces.len());
    let mut at = 0usize;
    for piece in pieces {
        v.push(at);
        at += piece.len() + 1; // the piece, plus the newline that ended it
    }
    v
}

/// Index of the line that contains `off` (the same rule as `Doc::line_of_offset`).
fn line_of(starts: &[usize], off: usize) -> usize {
    match starts.binary_search(&off) {
        Ok(i) => i,
        Err(i) => i.saturating_sub(1),
    }
}

/// Length of the longest common prefix, comparing eight bytes at a time.
fn common_prefix(a: &[u8], b: &[u8], max: usize) -> usize {
    let mut i = 0usize;
    let chunks = max / 8;
    while i < chunks {
        let x = u64::from_ne_bytes(a[i * 8..i * 8 + 8].try_into().unwrap());
        let y = u64::from_ne_bytes(b[i * 8..i * 8 + 8].try_into().unwrap());
        if x != y {
            break;
        }
        i += 1;
    }
    let mut p = i * 8;
    while p < max && a[p] == b[p] {
        p += 1;
    }
    p
}

/// Length of the longest common suffix, comparing eight bytes at a time.
fn common_suffix(a: &[u8], b: &[u8], max: usize) -> usize {
    let mut i = 0usize;
    let chunks = max / 8;
    while i < chunks {
        let ae = a.len() - i * 8;
        let be = b.len() - i * 8;
        let x = u64::from_ne_bytes(a[ae - 8..ae].try_into().unwrap());
        let y = u64::from_ne_bytes(b[be - 8..be].try_into().unwrap());
        if x != y {
            break;
        }
        i += 1;
    }
    let mut s = i * 8;
    while s < max && a[a.len() - 1 - s] == b[b.len() - 1 - s] {
        s += 1;
    }
    s
}

/// Clone-and-patch, for callers that only have a borrowed block list.
///
/// The engine uses [`patch_in_place`] so the block vector is reused.
pub fn patch(old_text: &str, old_starts: &[usize], old_blocks: &[Block], new_text: &str) -> Option<Patched> {
    let mut blocks = old_blocks.to_vec();
    let info = patch_in_place(old_text, old_starts, &mut blocks, new_text)?;
    Some(Patched { blocks, info })
}

/// Reparse only the blocks an edit touched, in place.
///
/// `old_text`/`old_starts`/`blocks` describe the document as it was; on success
/// `blocks` is the block structure of `new_text` and equal to a full
/// `block::parse_blocks`, and the geometry of the reparse is returned. `None`
/// means nothing was changed and the caller must parse from scratch; `blocks` is
/// left untouched in that case.
pub fn patch_in_place(
    old_text: &str,
    old_starts: &[usize],
    blocks: &mut Vec<Block>,
    new_text: &str,
) -> Option<Patch> {
    // A carriage return is turned into a newline by Doc::replace, which would
    // shift every byte offset computed below. Rare enough to hand back to the
    // full parser. `old_text` is already normalised (it comes from Doc::text).
    if new_text.contains('\r') {
        return None;
    }
    let ob = old_text.as_bytes();
    let nb = new_text.as_bytes();
    let (old_len, new_len) = (ob.len(), nb.len());
    if old_len == 0 || new_len == 0 || blocks.is_empty() || old_starts.is_empty() || old_starts[0] != 0 {
        return None;
    }

    // ----- the changed byte range: common prefix p, common suffix s -----
    let max = old_len.min(new_len);
    let mut p = common_prefix(ob, nb, max);
    // A byte-wise diff can land inside a multi-byte character; step back to a
    // boundary both sides share. (Replacing one CJK character or one emoji by
    // another that shares its leading bytes is exactly this case.)
    while p > 0 && !(old_text.is_char_boundary(p) && new_text.is_char_boundary(p)) {
        p -= 1;
    }
    let mut s = common_suffix(ob, nb, max - p);
    while s > 0 && !(old_text.is_char_boundary(old_len - s) && new_text.is_char_boundary(new_len - s)) {
        s -= 1;
    }

    let new_lines_vec: Vec<&str> = new_text.split('\n').collect();
    let new_lines = new_lines_vec.len();
    // Byte offset of every line in the new text, derived from the slices above
    // rather than by scanning the text a second time (this runs on every
    // keystroke of a million-character document).
    let new_starts = starts_from_split(&new_lines_vec);
    debug_assert_eq!(new_starts.len(), new_lines);
    debug_assert!(new_starts.last().copied().unwrap_or(0) <= new_len);

    let old_lines = old_starts.len();
    // First changed line. The prefix up to `p` is identical, so this is the same
    // line index in both texts.
    let a = line_of(old_starts, p.min(old_len));
    // Byte offset of the first byte that is certainly untouched.
    let tail_byte = new_len - s;
    let delta = new_lines as isize - old_lines as isize;
    let shift = new_len as isize - old_len as isize;

    // ----- reparse from the start of the block that contains line a -----
    //
    // One block earlier, because a block that *ends* just before the edit can
    // still grow into it: inserting a table row after a table's last row makes
    // the table one line longer, and the table starts before line a. A block
    // that stopped before line a stopped because of a line at or after its end,
    // and only the block ending at a-1 can have been stopped by a changed line.
    let mut bi = blocks.partition_point(|b| b.end < a);
    if bi > 0 {
        bi -= 1;
    }
    if !blocks.is_empty()
        && blocks[0].start == 0
        && !matches!(blocks[0].kind, crate::block::BlockKind::FrontMatter)
        && new_lines_vec.first().map(|l| l.trim() == "---").unwrap_or(false)
    {
        bi = 0;
    }
    let s_line = blocks.get(bi)?.start;
    if s_line > new_lines {
        return None;
    }

    // A resync is only considered a couple of lines past the change: resync also
    // demands that the line starts inside the common suffix, which already rules
    // out anything the edit could have touched.
    let resync_from = a.saturating_add(LOOKAHEAD_LINES);
    let mut parsed: Vec<Block> = Vec::new();
    let mut i = s_line;
    let mut splice_at: Option<usize> = None;
    while i < new_lines {
        if i >= resync_from {
            if let Some(j) = resync(blocks, old_starts, &new_starts, i, delta, shift, tail_byte, old_lines) {
                if j < bi {
                    return None;
                }
                splice_at = Some(j);
                break;
            }
        }
        let (b, next) = block::parse_block_at(&new_lines_vec, i);
        if next <= i {
            return None;
        }
        parsed.push(b);
        i = next;
    }

    // ----- apply, in place: nothing is cloned, the tail is only shifted -----
    let reparsed = parsed.len();
    let to_line = i;
    match splice_at {
        Some(j) => {
            let Some(resume_old_line) = usize::try_from(i as isize - delta).ok() else {
                return None;
            };
            let dropped = j - bi;
            blocks.splice(bi..j, parsed);
            // The tail used to start at `resume_old_line`, which is `i` in the new
            // text, so every shifted line number stays non-negative.
            for b in &mut blocks[bi + reparsed..] {
                b.start = (b.start as isize + delta) as usize;
                b.end = (b.end as isize + delta) as usize;
            }
            Some(Patch { reparsed, from_line: s_line, to_line, resume_old_line: Some(resume_old_line), dropped })
        }
        None => {
            let dropped = blocks.len() - bi;
            blocks.truncate(bi);
            blocks.extend(parsed);
            Some(Patch { reparsed, from_line: s_line, to_line, resume_old_line: None, dropped })
        }
    }
}

/// Index of the old block that starts at line `i - delta`, when that line is a
/// block boundary in both parses and the text behind it is the common suffix.
#[allow(clippy::too_many_arguments)]
fn resync(
    old_blocks: &[Block],
    old_starts: &[usize],
    new_starts: &[usize],
    i: usize,
    delta: isize,
    shift: isize,
    tail_byte: usize,
    old_lines: usize,
) -> Option<usize> {
    let i_old = i as isize - delta;
    // Line 0 is the only line whose block depends on something outside the line
    // itself (the front matter), so a resync there is never trusted.
    if i_old < 1 {
        return None;
    }
    let i_old = i_old as usize;
    if i_old >= old_lines {
        return None;
    }
    // The line has to be a block start in the old parse too, otherwise the old
    // block that covers it would be cut in half by the splice.
    let j = old_blocks.partition_point(|b| b.start < i_old);
    if old_blocks.get(j).map(|b| b.start) != Some(i_old) {
        return None;
    }
    // ... and the bytes behind it have to be the common suffix, line-aligned.
    let off = new_starts[i];
    if off < tail_byte {
        return None;
    }
    if off as isize - shift != old_starts[i_old] as isize {
        return None;
    }
    Some(j)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full(text: &str) -> Vec<Block> {
        block::parse_blocks(&text.split('\n').collect::<Vec<_>>())
    }

    /// Run the incremental parse and, when it accepts the edit, demand that it
    /// agree with a full parse. Returning false means it fell back, which is
    /// always allowed but never required for the cases below.
    fn check(old_text: &str, new_text: &str) -> bool {
        let starts = line_starts(old_text);
        let blocks = full(old_text);
        match patch(old_text, &starts, &blocks, new_text) {
            Some(got) => {
                assert_eq!(got.blocks, full(new_text), "patch disagreed for {:?} -> {:?}", old_text, new_text);
                true
            }
            None => false,
        }
    }

    #[test]
    fn typing_in_a_paragraph_keeps_the_rest() {
        let old = "intro\n\nfirst para\n\nsecond para\n\n- item\n";
        assert!(check(old, "intro\n\nfirst paraX\n\nsecond para\n\n- item\n"));
        assert!(check(old, "intro\n\nfirst para\n\nsecond para\n\n- item\nmore\n"));
        assert!(check(old, "intro\n\nfirst para\n\nsecond para\n"));
    }

    #[test]
    fn an_edit_inside_a_fence_is_reparsed_as_a_whole_block() {
        let t = "\u{60}\u{60}\u{60}";
        let old = format!("a\n\n{t}rust\nfn main() {{}}\n{t}\n\nb\n");
        assert!(check(&old, &old.replace("fn main() {}", "fn main() { let x = 1; }")));
        // opening a fence swallows the rest of the document
        let swallowed = format!("a\n\n{t}\nfn main() {{}}\n{t}\n\nb\n");
        assert!(check(&old, &swallowed));
        // closing it again gives the lines back
        assert!(check(&swallowed, &format!("{swallowed}c\n")));
    }

    #[test]
    fn a_row_added_below_a_table_extends_the_table() {
        // the block that grows starts *before* the changed line
        let old = "---\ntitle: t\n---\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\ntail\n";
        assert!(check(old, "---\ntitle: t\n---\n\n| a | b |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n\ntail\n"));
        assert!(check(old, "---\ntitle: t\n---\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\ntail!\n"));
        assert!(check(old, "---\ntitle: u\n---\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\ntail\n"));
    }

    #[test]
    fn an_html_block_can_grow_into_the_edited_line() {
        let old = "<div>\nhtml\n</div>\n\ntail\n";
        assert!(check(old, "<div>\nhtml\n</div>\n\nmore html\ntail\n"));
        assert!(check(old, "<div>\nhtml changed\n</div>\n\ntail\n"));
    }

    #[test]
    fn the_patch_geometry_lands_on_block_starts() {
        let old = "a\n\nb\n\nc\n\nd\n";
        let new = "a\n\nb changed\n\nc\n\nd\n";
        let starts = line_starts(old);
        let blocks = full(old);
        let got = patch(old, &starts, &blocks, new).expect("incremental path");
        assert_eq!(got.blocks, full(new));
        assert!(blocks.iter().any(|b| b.start == got.info.from_line));
        let resume = got.info.resume_old_line.expect("the tail should have been reused");
        assert!(blocks.iter().any(|b| b.start == resume));
        assert!(got.info.from_line <= 2 && got.info.to_line >= 3);
    }

    #[test]
    fn a_byte_diff_inside_a_multibyte_character_is_walked_back() {
        // Two CJK characters and two emoji that share their leading bytes, so a
        // byte-wise prefix lands in the middle of a character.
        assert!(check("中文\n", "串文\n"));
        assert!(check("中文\n", "中支\n"));
        assert!(check("🚀\n", "🚁\n"));
    }
}

