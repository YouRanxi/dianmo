//! Incremental block parsing has to be invisible.
//!
//! After any edit the cached block structure must be *identical* to a full
//! `parse_blocks` of the same text: same count, and the same
//! `start`/`end`/`kind` for every block. These tests hammer that with randomised
//! edits over documents that contain every block kind, and then check that the
//! fast path was actually taken — and that it kept its promise never to cut a
//! block in half.

use mdcore::block::{self, Block};
use mdcore::incremental;
use mdcore::Engine;

/// xorshift64*: deterministic, so a failure is reproducible from the seed.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed | 1)
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }
    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        let i = self.below(xs.len());
        &xs[i]
    }
}

/// Three backticks, written as an escape so this file contains no backtick.
const F: &str = "\u{60}\u{60}\u{60}";

/// Everything that can start a block, including the ones that swallow the lines
/// after them (an unclosed fence, an unclosed math block, a table row run).
const SNIPPETS: &[&str] = &[
    "",
    "   ",
    "普通段落 with 中文 🚀",
    "Some **bold** and \u{60}code\u{60} and a [link](https://example.com).",
    "# Heading",
    "## 二级标题",
    "###### h6",
    "- bullet",
    "* star bullet",
    "+ plus bullet",
    "1. ordered",
    "12) paren ordered",
    "- [ ] todo",
    "- [x] done",
    "> quote",
    "> > nested quote",
    "> [!NOTE]",
    "\u{60}\u{60}\u{60}rust",
    "\u{60}\u{60}\u{60}",
    "~~~",
    "~~~~py",
    "$$",
    "$$ x^2 $$",
    "x + y = 1",
    "| a | b |",
    "|---|---|",
    "| 1 | 2 |",
    "| 3 | 4 |",
    "a | b",
    "---|---",
    "<div>html</div>",
    "<p>para</p>",
    "---",
    "***",
    "[toc]",
    "[^1]: note",
    "[^2]:",
    "    indented",
    "\tTabbed",
    "plain text with | pipe",
];

/// Characters that make the byte-wise diff land inside a multi-byte sequence
/// when they are swapped for a neighbour: 中/串 share their first two bytes,
/// 文/支 and 🚀/🚁 share all but the last.
const LOOKALIKES: &[(char, char)] = &[('中', '串'), ('文', '支'), ('🚀', '🚁'), ('a', 'b')];

const CORPUS_FULL: &str = "\
---
title: 增量解析
tags: [test]
---

# 一级标题

普通段落，包含 **粗体**、\u{60}行内代码\u{60} 和一个 [链接](https://example.com)。

## 二级标题

- 列表项
- [x] 已完成
- [ ] 未完成

1. 有序一
2. 有序二

> 引用一行
> > 嵌套引用

\u{60}\u{60}\u{60}rust
fn main() {
    println!(\"hi\");
}
\u{60}\u{60}\u{60}

| 列一 | 列二 |
|---|---|
| 1 | 2 |
| 3 | 4 |

<div class=\"x\">
html block
</div>

$$
x^2 + y^2
$$

---

[toc]

[^1]: 脚注定义

结尾段落。
";

/// Fences are the block kind that swallows the most: blank lines inside them are
/// content, not separators, and an unclosed fence runs to the end of the file.
const CORPUS_FENCE: &str = "\
# Fences

\u{60}\u{60}\u{60}rust
fn a() {}

fn b() {}
\u{60}\u{60}\u{60}

middle paragraph

~~~text
tilde fence

with a blank line inside
~~~

after the tildes

\u{60}\u{60}\u{60}js
let x = 1;

\u{60}\u{60}\u{60}
";

const CORPUS_TABLE: &str = "\
# Tables

| 列一 | 列二 | 列三 |
|:--|:-:|--:|
| 1 | 2 | 3 |
| 4 | 5 | 6 |

between the tables

| a | b |
|---|---|
| x | y |

tail
";

const CORPUS_HTML: &str = "\
<div class=\"a\">
  <span>one</span>

  <span>two</span>
</div>

plain paragraph

<table>
  <tr><td>1</td></tr>
</table>

tail
";

const CORPUS_PLAIN: &str = "\
Just a note with no front matter.

# A heading

Some text, then a list:

- one
- two
  - nested
- three

1. first
2) second

> a quote
> continues

Ending paragraph.
";

/// CJK and emoji: the byte-wise diff has to survive landing inside a multi-byte
/// character, and the line index has to survive surrogate pairs.
const CORPUS_CJK: &str = "\
# 中文与 emoji

段落里有中文，也有 emoji：🚀🚁🛰️ 和组合字符 é。

- 列表项 🚀
- [x] 已完成 ✅

> 引用里也有中文和 🚀

| 中文列 | emoji 列 |
|---|---|
| 中 | 🚀 |

结尾。
";

fn corpora() -> Vec<(&'static str, String)> {
    vec![
        ("full", CORPUS_FULL.to_string()),
        ("fence", CORPUS_FENCE.to_string()),
        ("table", CORPUS_TABLE.to_string()),
        ("html", CORPUS_HTML.to_string()),
        ("plain", CORPUS_PLAIN.to_string()),
        ("cjk", CORPUS_CJK.to_string()),
    ]
}

/// One random edit, expressed as a whole new document (the editor posts the
/// whole text, so that is the shape the engine actually sees).
fn edit(rng: &mut Rng, text: &str) -> String {
    let mut lines: Vec<String> = text.split('\n').map(|s| s.to_string()).collect();
    let n = lines.len();
    match rng.below(18) {
        0 => {
            // insert a line anywhere, including the very start and very end
            let i = rng.below(n + 1);
            lines.insert(i, rng.pick(SNIPPETS).to_string());
        }
        1 => {
            // delete a line
            if n > 1 {
                let i = rng.below(n);
                lines.remove(i);
            }
        }
        2 => {
            // replace a line
            let i = rng.below(n);
            lines[i] = rng.pick(SNIPPETS).to_string();
        }
        3 => {
            // prefix a line: turns a paragraph into a heading / list / fence ...
            let i = rng.below(n);
            let p = rng.pick(SNIPPETS).to_string();
            lines[i] = format!("{}{}", p, lines[i]);
        }
        4 => {
            // suffix a line
            let i = rng.below(n);
            let s = rng.pick(SNIPPETS).to_string();
            lines[i].push_str(&s);
        }
        5 => {
            // type one character inside a line, on a character boundary
            let i = rng.below(n);
            let chars: Vec<char> = lines[i].chars().collect();
            let at = rng.below(chars.len() + 1);
            let ch = *rng.pick(&[
                'x', '#', '|', block::TICK, '$', ' ', '-', '>', '中', '🚀', '\t', '~', '<', '文',
            ]);
            let mut next: String = chars[..at].iter().collect();
            next.push(ch);
            next.extend(chars[at..].iter());
            lines[i] = next;
        }
        6 => {
            // duplicate a line somewhere else
            let i = rng.below(n);
            let l = lines[i].clone();
            let at = rng.below(n + 1);
            lines.insert(at, l);
        }
        7 => {
            // replace a run of lines
            if n > 2 {
                let a = rng.below(n);
                let b = (a + rng.below(4)).min(n - 1);
                let rep: Vec<String> = (0..rng.below(3)).map(|_| rng.pick(SNIPPETS).to_string()).collect();
                lines.splice(a..=b, rep);
            }
        }
        8 => {
            // cut the document short (an edit at the very end)
            let keep = rng.below(n + 1).max(1);
            lines.truncate(keep);
        }
        9 => {
            // blank a line
            let i = rng.below(n);
            lines[i].clear();
        }
        10 => {
            // join two lines (removes a newline, so the line count changes)
            if n > 1 {
                let i = rng.below(n - 1);
                let tail = lines.remove(i + 1);
                lines[i].push_str(&tail);
            }
        }
        11 => {
            // add a line at the very end
            lines.push(rng.pick(SNIPPETS).to_string());
        }
        12 => {
            // add a line at the very start (moves the front matter, or creates it)
            lines.insert(0, rng.pick(SNIPPETS).to_string());
        }
        13 => {
            // delete the very first line
            if n > 1 {
                lines.remove(0);
            }
        }
        14 => {
            // delete the very last line
            if n > 1 {
                lines.pop();
            }
        }
        15 => {
            // swap a character for one that shares its leading bytes, so the
            // byte-wise diff lands inside a multi-byte character
            let i = rng.below(n);
            let chars: Vec<char> = lines[i].chars().collect();
            let mut hit = None;
            for (k, c) in chars.iter().enumerate() {
                if let Some((_, to)) = LOOKALIKES.iter().find(|(from, _)| from == c) {
                    hit = Some((k, *to));
                    break;
                }
            }
            if let Some((k, to)) = hit {
                let mut next: String = chars[..k].iter().collect();
                next.push(to);
                next.extend(chars[k + 1..].iter());
                lines[i] = next;
            }
        }
        16 => {
            // split a line in two at a character boundary
            let i = rng.below(n);
            let chars: Vec<char> = lines[i].chars().collect();
            let at = rng.below(chars.len() + 1);
            let head: String = chars[..at].iter().collect();
            let tail: String = chars[at..].iter().collect();
            lines[i] = head;
            lines.insert(i + 1, tail);
        }
        _ => {
            // replace the whole document with a couple of snippets
            let rep: Vec<String> = (0..rng.below(4) + 1).map(|_| rng.pick(SNIPPETS).to_string()).collect();
            lines = rep;
        }
    }
    lines.join("\n")
}

fn full_parse(text: &str) -> Vec<Block> {
    block::parse_blocks(&text.split('\n').collect::<Vec<_>>())
}

fn kind_label(k: &block::BlockKind) -> String {
    format!("{:?}", k)
}

/// The comparison the task asks for, spelled out: block count first, then
/// start/end and kind of every block.
fn assert_same(got: &[Block], want: &[Block], ctx: &str) {
    assert_eq!(got.len(), want.len(), "{}: block count {} != {}", ctx, got.len(), want.len());
    for (i, (g, w)) in got.iter().zip(want.iter()).enumerate() {
        assert_eq!(
            (g.start, g.end),
            (w.start, w.end),
            "{}: block {} covers {}..={} but should cover {}..={} (kinds {} / {})",
            ctx,
            i,
            g.start,
            g.end,
            w.start,
            w.end,
            kind_label(&g.kind),
            kind_label(&w.kind)
        );
        assert_eq!(
            kind_label(&g.kind),
            kind_label(&w.kind),
            "{}: block {} at {}..={} has the wrong kind",
            ctx,
            i,
            g.start,
            g.end
        );
        assert_eq!(g.indent, w.indent, "{}: block {} at {}..={} has the wrong indent", ctx, i, g.start, g.end);
    }
}

/// The promise the module makes about *where* it reparsed: both boundaries land
/// on a block start, so no block can have been cut in half.
fn assert_boundaries_on_block_starts(old_blocks: &[Block], info: &incremental::Patch, ctx: &str) {
    assert!(
        old_blocks.iter().any(|b| b.start == info.from_line),
        "{}: the reparse started at line {}, which is not a block start in the old parse",
        ctx,
        info.from_line
    );
    if let Some(old_line) = info.resume_old_line {
        assert!(
            old_blocks.iter().any(|b| b.start == old_line),
            "{}: the tail was reused from old line {}, which is not a block start",
            ctx,
            old_line
        );
        let dropped = old_blocks
            .iter()
            .filter(|b| b.start >= info.from_line && b.start < old_line)
            .count();
        assert_eq!(
            dropped, info.dropped,
            "{}: dropped {} blocks but {} start in {}..{}",
            ctx, info.dropped, dropped, info.from_line, old_line
        );
    }
}

// ---------------------------------------------------------------------------
// the randomised comparison
// ---------------------------------------------------------------------------

/// 6 documents x 120 edits = 720 random edits, every one of which must agree
/// with a full parse and must have used the fast path.
#[test]
fn random_edits_never_disagree_with_a_full_parse() {
    const EDITS: usize = 120;
    // An edit that leaves the document empty (or starts from an empty document)
    // has nothing to reuse, so handing it to the full parser is the right answer
    // rather than a missed opportunity. Those are counted separately: the rate
    // below is over the edits where the fast path could have applied.
    let mut total = 0usize;
    let mut eligible = 0usize;
    let mut fast = 0usize;
    let mut empty_total = 0usize;

    for (ci, (name, corpus)) in corpora().into_iter().enumerate() {
        let mut rng = Rng::new(0x2024_1201_0BAD_F00D ^ (ci as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut text = corpus;
        let mut engine = Engine::new(&text);
        assert_same(engine.blocks(), &full_parse(&text), &format!("{}: initial state", name));
        let mut corpus_fast = 0usize;
        let mut empty_doc = 0usize;

        for step in 0..EDITS {
            let next = edit(&mut rng, &text);
            let ctx = format!("{} step {}", name, step);

            // the pure function on its own, so a bug is caught even if the
            // engine were to take the fallback path
            let starts = incremental::line_starts(&text);
            let old_blocks = full_parse(&text);
            let reusable = !text.is_empty() && !next.is_empty();
            if reusable {
                eligible += 1;
            } else {
                empty_doc += 1;
                empty_total += 1;
            }
            match incremental::patch(&text, &starts, &old_blocks, &next) {
                Some(p) => {
                    assert_same(&p.blocks, &full_parse(&next), &ctx);
                    assert_boundaries_on_block_starts(&old_blocks, &p.info, &ctx);
                    corpus_fast += 1;
                    total += 1;
                }
                None => {
                    // a fallback is allowed, but only where it is inherent: a
                    // document that is empty on one side has nothing to reuse
                    assert!(
                        !reusable,
                        "{}: the fast path gave up on a non-empty edit\n  old = {:?}\n  new = {:?}",
                        ctx, text, next
                    );
                }
            }

            engine.apply(&next);
            assert_eq!(engine.text(), next, "{}: apply() changed the text", ctx);
            assert_same(engine.blocks(), &full_parse(&next), &format!("{}: engine cache", ctx));
            text = next;
        }

        assert!(
            corpus_fast >= EDITS - empty_doc,
            "corpus {}: only {}/{} reusable edits used the incremental path",
            name,
            corpus_fast,
            EDITS - empty_doc
        );
        fast += corpus_fast;
    }

    println!(
        "incremental path: {}/{} reusable edits ({:.1}%), {} empty-document edits fell back",
        fast,
        eligible,
        100.0 * fast as f64 / eligible as f64,
        empty_total
    );
    assert!(total >= 500, "only {} edits went through the fast path", total);
    assert_eq!(fast, eligible, "the fast path must cover every reusable edit");
}

/// The same sweep, but on a document big enough that the block vector's shape
/// matters (400 paragraphs), checking that the work stays bounded.
#[test]
fn a_mid_document_edit_reparses_a_handful_of_blocks() {
    let text: String = (0..400).map(|i| format!("段落 {}\n\n", i)).collect();
    let mut engine = Engine::new(&text);
    let starts = incremental::line_starts(&text);
    let blocks = full_parse(&text);
    let next = text.replace("段落 200", "段落 200 改过");

    let patched = incremental::patch(&text, &starts, &blocks, &next).expect("incremental path");
    assert_same(&patched.blocks, &full_parse(&next), "mid-document edit");
    assert!(
        patched.info.reparsed <= 4,
        "reparsed {} blocks for a one-line edit (of {})",
        patched.info.reparsed,
        blocks.len()
    );

    engine.apply(&next);
    assert_same(engine.blocks(), &full_parse(&next), "mid-document edit, engine cache");
}

// ---------------------------------------------------------------------------
// the block kinds that can straddle the reparse region
// ---------------------------------------------------------------------------

/// For a fence, a table, an HTML block and the front matter: an edit *inside*
/// the block must be reparsed from the block's first line to at least its last
/// line. Anything less would have cut the block in half.
#[test]
fn a_structural_block_that_straddles_the_edit_is_reparsed_to_its_end() {
    struct Case {
        name: &'static str,
        old: String,
        new: String,
        /// The block the edit lands inside, in the old parse.
        start: usize,
        end: usize,
    }

    let fence_old = format!("intro\n\n{F}rust\nfn a() {{}}\n\nfn b() {{}}\n{F}\n\noutro\n");
    // edit a line *inside* the fence
    let fence_new = fence_old.replacen("fn b()", "fn b() // changed", 1);

    let table_old = "intro\n\n| a | b |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n\noutro\n".to_string();
    // edit a cell in the middle of the table
    let table_new = table_old.replacen("| 3 | 4 |", "| 3 | 44 |", 1);

    // an HTML block ends at the first blank line, so this one has none inside
    let html_old = "<div>\n  <p>one</p>\n  <p>two</p>\n</div>\n\noutro\n".to_string();
    let html_new = html_old.replacen("<p>two</p>", "<p>two!</p>", 1);

    let fm_old = "---\ntitle: t\ntags: [a, b]\n---\n\nbody\n".to_string();
    let fm_new = fm_old.replacen("tags: [a, b]", "tags: [a, c]", 1);

    let cases = vec![
        Case { name: "fence", old: fence_old, new: fence_new, start: 2, end: 6 },
        Case { name: "table", old: table_old, new: table_new, start: 2, end: 5 },
        Case { name: "html", old: html_old, new: html_new, start: 0, end: 3 },
        Case { name: "front matter", old: fm_old, new: fm_new, start: 0, end: 3 },
    ];

    for case in cases {
        let starts = incremental::line_starts(&case.old);
        let blocks = full_parse(&case.old);
        // sanity: the block we are editing really is where the case says
        let b = blocks.iter().find(|b| b.start == case.start).expect("block start");
        assert_eq!((b.start, b.end), (case.start, case.end), "{}: fixture block", case.name);

        let p = incremental::patch(&case.old, &starts, &blocks, &case.new)
            .unwrap_or_else(|| panic!("{}: expected the incremental path", case.name));
        assert_same(&p.blocks, &full_parse(&case.new), case.name);
        assert!(
            p.info.from_line <= case.start,
            "{}: reparse started at line {} but the block starts at {}",
            case.name,
            p.info.from_line,
            case.start
        );
        assert!(
            p.info.to_line >= case.end + 1,
            "{}: reparse stopped at line {} but the block ends at {}",
            case.name,
            p.info.to_line,
            case.end
        );
        assert_boundaries_on_block_starts(&blocks, &p.info, case.name);
    }
}

/// A fence that opens *on the edited line* swallows everything after it; the
/// reparse has to run to the end of the document rather than resynchronise on a
/// line that used to be a block start.
#[test]
fn opening_a_fence_in_the_middle_swallows_the_rest_of_the_document() {
    let old = "a\n\nb\n\nc\n\nd\n";
    let new = format!("a\n\nb\n{F}\n\nc\n\nd\n");
    let starts = incremental::line_starts(old);
    let blocks = full_parse(old);
    let p = incremental::patch(old, &starts, &blocks, &new).expect("incremental path");
    assert_same(&p.blocks, &full_parse(&new), "opened fence");
    let last = p.blocks.last().unwrap();
    assert_eq!(
        last.end,
        new.split('\n').count() - 1,
        "the fence must reach the end of the document"
    );

    // ... and closing it again gives the lines back
    let closed = format!("a\n\nb\n{F}\n\nc\n\nd\n{F}\n");
    let p2 = incremental::patch(&new, &incremental::line_starts(&new), &p.blocks, &closed)
        .expect("incremental path");
    assert_same(&p2.blocks, &full_parse(&closed), "closed fence again");
}

/// `parse_block_at` is the whole foundation: a block may only depend on the
/// line it starts at and what follows it.
#[test]
fn parse_block_at_is_independent_of_everything_before_it() {
    for (name, corpus) in corpora() {
        let text = corpus;
        let lines: Vec<&str> = text.split('\n').collect();
        let blocks = block::parse_blocks(&lines);
        let starts: Vec<usize> = blocks.iter().map(|b| b.start).collect();
        for i in 0..lines.len() {
            let (b, next) = block::parse_block_at(&lines, i);
            assert_eq!(b.start, i, "{}: parse_block_at({}) started at {}", name, i, b.start);
            assert!(next > i, "{}: parse_block_at({}) did not advance", name, i);
            if let Some(k) = starts.iter().position(|s| *s == i) {
                assert_eq!(b, blocks[k], "{}: parse_block_at({}) disagrees with parse_blocks", name, i);
            } else {
                // not a block start: it must lie strictly inside one
                let owner = blocks
                    .iter()
                    .find(|o| o.start < i && o.end >= i)
                    .unwrap_or_else(|| panic!("{}: line {} belongs to no block", name, i));
                assert!(owner.end >= i, "{}: line {} inside {}..{}", name, i, owner.start, owner.end);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// the fallback paths
// ---------------------------------------------------------------------------

/// Everything the module documents as "hand it back to the full parser" must
/// actually come back as `None` — and the engine must still be correct.
#[test]
fn documented_fallbacks_return_none_and_stay_correct() {
    // a carriage return: Doc::replace would normalise it
    let old = "a\n\nb\n";
    let blocks = full_parse(old);
    let starts = incremental::line_starts(old);
    assert!(
        incremental::patch(old, &starts, &blocks, "a\r\n\r\nb\r\n").is_none(),
        "CR must fall back"
    );

    // empty documents
    assert!(incremental::patch("", &[0], &full_parse(""), "a\n").is_none(), "empty old must fall back");
    assert!(incremental::patch(old, &starts, &blocks, "").is_none(), "empty new must fall back");

    // a line index that does not start at 0 (a caller out of step with the text)
    assert!(
        incremental::patch(old, &[1, 3], &blocks, "a\n\nc\n").is_none(),
        "bad line index must fall back"
    );

    // an empty block list
    let mut empty: Vec<Block> = Vec::new();
    assert!(incremental::patch_in_place(old, &starts, &mut empty, "a\n\nc\n").is_none());

    // and the engine still agrees with a full parse after a CRLF edit
    let mut engine = Engine::new(old);
    engine.apply("a\r\n\r\nb\r\n");
    assert_same(engine.blocks(), &full_parse(engine.text()), "CRLF edit through the engine");
}

#[test]
fn undo_and_redo_keep_the_block_cache_in_step() {
    let mut engine = Engine::new(CORPUS_FULL);
    let v1 = engine.text().to_string();
    let v2 = format!("{}\nappended paragraph\n", v1);
    let v3 = v2.replace("## 二级标题", "## 二级标题（改）");

    engine.apply(&v2);
    assert_same(engine.blocks(), &full_parse(&v2), "after apply 1");
    engine.apply(&v3);
    assert_same(engine.blocks(), &full_parse(&v3), "after apply 2");

    assert_eq!(engine.undo().as_deref(), Some(v2.as_str()));
    assert_same(engine.blocks(), &full_parse(&v2), "after undo");
    assert_eq!(engine.undo().as_deref(), Some(v1.as_str()));
    assert_same(engine.blocks(), &full_parse(&v1), "after undo to the original");

    assert_eq!(engine.redo().as_deref(), Some(v2.as_str()));
    assert_same(engine.blocks(), &full_parse(&v2), "after redo");
    assert_eq!(engine.redo().as_deref(), Some(v3.as_str()));
    assert_same(engine.blocks(), &full_parse(&v3), "after redo to the latest");
}

/// The cached blocks feed the view, the outline, the statistics and the table
/// editor; if they ever drift, all four are wrong. This compares the rendered
/// window of an incrementally updated engine with a freshly built one.
#[test]
fn the_view_of_an_edited_engine_matches_a_fresh_engine() {
    let mut rng = Rng::new(0xDEAD_BEEF_1234_5678);
    let mut text = CORPUS_FULL.to_string();
    let mut engine = Engine::new(&text);

    for step in 0..80 {
        let next = edit(&mut rng, &text);
        engine.apply(&next);
        text = next;

        let fresh = Engine::new(&text);
        let a = engine.view(None);
        let b = fresh.view(None);
        assert_eq!(a.lines.len(), b.lines.len(), "step {}: line count", step);
        assert_eq!(a.outline.len(), b.outline.len(), "step {}: outline length", step);
        assert_eq!(a.title, b.title, "step {}: title", step);
        assert_eq!(a.stats.words, b.stats.words, "step {}: words", step);
        assert_eq!(a.blocks.len(), b.blocks.len(), "step {}: view blocks", step);
        assert_eq!(a.render_blocks.len(), b.render_blocks.len(), "step {}: render blocks", step);
        assert_eq!(a.tables.len(), b.tables.len(), "step {}: tables", step);
        for (x, y) in a.lines.iter().zip(b.lines.iter()) {
            assert_eq!(x.runs.len(), y.runs.len(), "step {}: runs on a line", step);
            for (rx, ry) in x.runs.iter().zip(y.runs.iter()) {
                assert_eq!(rx.t, ry.t, "step {}: run text", step);
                assert_eq!(rx.c, ry.c, "step {}: run class", step);
            }
        }

        // the windowed path shares the same cache
        let total = engine.line_count();
        let from = total / 3;
        let to = (from + 200).min(total);
        let w1 = engine.view_window(None, from, to);
        let w2 = fresh.view_window(None, from, to);
        assert_eq!(w1.lines.len(), w2.lines.len(), "step {}: window length", step);
        assert_eq!(w1.blocks.len(), w2.blocks.len(), "step {}: window blocks", step);
        assert_eq!(w1.tables.len(), w2.tables.len(), "step {}: window tables", step);
    }
}
