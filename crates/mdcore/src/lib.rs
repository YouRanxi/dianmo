//! mdcore: the Rust document engine behind mdrs.
//!
//! Responsibilities (the parts an Electron renderer would otherwise carry):
//!   * document text + line index          (document)
//!   * block classification                 (block)
//!   * inline span scanning                 (inline)
//!   * instant-render view payload          (render)
//!   * outline, statistics, search          (outline, stats, search)
//!   * HTML export                          (export)
//!   * undo / redo                          (history)
//!
//! The front end only paints the view payload and reports caret coordinates;
//! it holds no document state of its own.

pub mod block;
pub mod document;
pub mod docx;
pub mod export;
pub mod history;
pub mod incremental;
pub mod inline;
pub mod outline;
pub mod render;
pub mod search;
pub mod stats;
pub mod table;

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;

pub use document::Doc;
pub use outline::Heading;
pub use render::{LineView, Run, View};
pub use stats::Stats;

#[derive(Debug, Clone, Serialize)]
pub struct EngineState {
    pub path: Option<String>,
    pub dirty: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub version: u64,
    pub crlf: bool,
}

#[derive(Debug)]
pub struct Engine {
    doc: Doc,
    hist: history::History,
    path: Option<PathBuf>,
    saved_hash: u64,
    version: u64,
    /// Cached "text differs from what was saved". Hashing a million-character
    /// document on every keystroke cost more than the edit itself.
    dirty_cache: std::cell::Cell<Option<bool>>,
    /// Block structure of the current text. Kept in step with the document by
    /// `apply`, which reparses only the blocks an edit touched instead of the
    /// whole file — the largest single piece of a keystroke on a
    /// million-character document before this cache existed.
    blocks: Vec<block::Block>,
}

fn digest(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

impl Engine {
    pub fn new(text: &str) -> Self {
        let doc = Doc::new(text);
        let blocks = block::parse_blocks(&doc.lines());
        let saved_hash = digest(doc.text());
        Engine {
            doc,
            hist: history::History::new(200),
            path: None,
            saved_hash,
            version: 0,
            dirty_cache: std::cell::Cell::new(Some(false)),
            blocks,
        }
    }

    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let text = std::fs::read_to_string(&path)?;
        let mut e = Engine::new(&text);
        e.saved_hash = digest(e.doc.text());
        e.path = Some(path);
        Ok(e)
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Give a freshly created engine the identity of the document it came from.
    ///
    /// The Android shell reads a document through a SAF content URI and has no
    /// filesystem path to open, so without this the engine thinks the note is
    /// untitled: drafts, history and the tab title all key off that identity and
    /// would collide between different documents.
    pub fn attach_path(&mut self, path: impl AsRef<Path>) {
        self.path = Some(path.as_ref().to_path_buf());
        self.saved_hash = digest(self.doc.text());
        self.dirty_cache.set(Some(false));
        self.hist.clear();
        self.version += 1;
    }

    pub fn text(&self) -> &str {
        self.doc.text()
    }

    pub fn doc(&self) -> &Doc {
        &self.doc
    }

    /// Replace the document text from an edit, recording history first.
    ///
    /// The block structure is carried over: only the blocks the edit touched are
    /// reparsed, and the blocks after them are shifted by the line delta
    /// (`incremental::patch`). When that cannot be done safely it falls back to
    /// parsing the whole document.
    pub fn apply(&mut self, text: &str) {
        let normalized;
        let cmp = if text.contains('\r') {
            normalized = text.replace("\r\n", "\n").replace('\r', "\n");
            normalized.as_str()
        } else {
            text
        };
        if cmp == self.doc.text() {
            return;
        }
        let patched = incremental::patch_in_place(self.doc.text(), self.doc.line_starts(), &mut self.blocks, text);
        self.hist.record(self.doc.text());
        self.doc.replace(text);
        if patched.is_none() {
            self.blocks = block::parse_blocks(&self.doc.lines());
        }
        self.version += 1;
        self.dirty_cache.set(None);
    }

    /// Replay an undo; returns the restored text when something changed.
    pub fn undo(&mut self) -> Option<String> {
        let current = self.doc.text().to_string();
        let prev = self.hist.undo(&current)?;
        self.doc.replace(&prev);
        // An undo can jump anywhere, so there is no edited region to reuse.
        self.blocks = block::parse_blocks(&self.doc.lines());
        self.version += 1;
        self.dirty_cache.set(None);
        Some(prev)
    }

    pub fn redo(&mut self) -> Option<String> {
        let current = self.doc.text().to_string();
        let next = self.hist.redo(&current)?;
        self.doc.replace(&next);
        self.blocks = block::parse_blocks(&self.doc.lines());
        self.version += 1;
        self.dirty_cache.set(None);
        Some(next)
    }

    pub fn dirty(&self) -> bool {
        if let Some(v) = self.dirty_cache.get() {
            return v;
        }
        let v = digest(self.doc.text()) != self.saved_hash;
        self.dirty_cache.set(Some(v));
        v
    }

    /// Record that the current text is safely on disk.
    ///
    /// The Android shell writes through a SAF `content://` URI itself, outside
    /// this engine, so it has to say "this is saved" explicitly — otherwise the
    /// document stays dirty forever and autosave keeps rewriting the file.
    pub fn mark_saved(&mut self) {
        self.saved_hash = digest(self.doc.text());
        self.dirty_cache.set(Some(false));
    }

    /// Update the document path without resetting history or dirty state
    /// (used when a file/folder is renamed or moved, or detached after deletion).
    pub fn set_path_preserving_state(&mut self, path: Option<PathBuf>) {
        self.path = path;
        self.version += 1;
        if self.path.is_none() {
            // Detached from disk: ensure dirty() reports true so the user knows it's unsaved.
            self.saved_hash = digest(self.doc.text()).wrapping_add(1);
            self.dirty_cache.set(Some(true));
        }
    }

    /// Save to the given path, or to the document path when omitted.
    pub fn save(&mut self, path: Option<&Path>) -> io::Result<PathBuf> {
        let target = match path {
            Some(p) => p.to_path_buf(),
            None => self
                .path
                .clone()
                .ok_or_else(|| io::Error::new(io::ErrorKind::Other, "no path for document"))?,
        };
        // A document opened through SAF has a content:// identity, not a path.
        // Writing it out would create a directory literally named "content:"
        // (the shell handles the real write); refuse instead of guessing.
        if target.to_string_lossy().contains("://") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "document identity is not a filesystem path",
            ));
        }
        if let Some(dir) = target.parent() {
            if !dir.as_os_str().is_empty() {
                std::fs::create_dir_all(dir)?;
            }
        }
        // Atomic-ish save: write a sibling temp file, flush it, keep the previous
        // version as .bak, then rename over the target. A crash mid-write leaves
        // the original document intact instead of a truncated file.
        let text = self.doc.to_disk_string();
        let mut tmp_os = target.clone().into_os_string();
        tmp_os.push(".tmp");
        let tmp = std::path::PathBuf::from(tmp_os);
        {
            use std::io::Write;
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(text.as_bytes())?;
            let _ = f.sync_all();
        }
        if target.exists() {
            let mut bak_os = target.clone().into_os_string();
            bak_os.push(".bak");
            let _ = std::fs::copy(&target, std::path::PathBuf::from(bak_os));
        }
        std::fs::rename(&tmp, &target)?;
        self.saved_hash = digest(self.doc.text());
        self.dirty_cache.set(Some(false));
        self.path = Some(target.clone());
        Ok(target)
    }

    pub fn state(&self) -> EngineState {
        let (cu, cr) = self.hist.depth();
        EngineState {
            path: self.path.as_ref().map(|p| p.display().to_string()),
            dirty: self.dirty(),
            can_undo: cu > 0,
            can_redo: cr > 0,
            version: self.version,
            crlf: self.doc.uses_crlf(),
        }
    }

    /// The cached block structure of the current text.
    pub fn blocks(&self) -> &[block::Block] {
        &self.blocks
    }

    pub fn view(&self, active: Option<usize>) -> View {
        render::build_with_blocks(&self.doc, active, &self.blocks)
    }

    /// Only the lines in `[from, to)` are rendered, and the block structure is
    /// the cached one (see `apply`), so a keystroke on a million-character
    /// document costs neither a full parse nor a full render.
    pub fn view_window(&self, active: Option<usize>, from: usize, to: usize) -> View {
        render::build_range_with_blocks(&self.doc, active, from, to, &self.blocks)
    }

    pub fn line_count(&self) -> usize {
        self.doc.lines().len()
    }

    /// Outline, counters and title — without rendering a single line.
    ///
    /// `/api/meta` used to build the whole view (every line, every run) just to
    /// throw the lines away; on a million characters that was 240 ms.
    pub fn meta(&self) -> (Vec<crate::outline::Heading>, crate::stats::Stats, String, usize) {
        let lines = self.doc.lines();
        let blocks = &self.blocks;
        let outline = crate::outline::build(blocks, &lines);
        let title = outline
            .iter()
            .find(|h| h.level == 1)
            .map(|h| h.text.clone())
            .unwrap_or_else(|| {
                crate::inline::strip_markup(self.doc.line(0)).chars().take(60).collect::<String>()
            });
        (outline, crate::stats::compute(&self.doc), title, lines.len())
    }

    /// Verbatim source view (the </> toggle).
    pub fn source_view(&self, active: Option<usize>) -> View {
        render::build_source(&self.doc, active)
    }

    pub fn html(&self) -> String {
        self.html_with(false)
    }

    /// HTML export with an explicit raw-HTML policy (used by the export dialog).
    pub fn html_with(&self, allow_raw_html: bool) -> String {
        let opts = export::ExportOptions {
            allow_raw_html,
            ..export::ExportOptions::default()
        };
        export::to_html(self.doc.text(), &opts)
    }

    /// Print-grade HTML prepared for direct vector PDF rendering (headless Chromium or Android PdfDocument).
    pub fn pdf_html(&self, opts: &export::PdfHtmlOptions) -> String {
        export::to_pdf_html(self.doc.text(), opts)
    }

    /// Card-styled HTML prepared for full-height PNG long-image capture.
    pub fn png_html(&self, opts: &export::PngHtmlOptions) -> String {
        export::to_png_html(self.doc.text(), opts)
    }

    /// Pure-Rust OOXML (.docx) document bytes with optional local image resolver.
    pub fn to_docx(
        &self,
        opts: &docx::DocxOptions,
        resolve_image: Option<docx::ImageResolver<'_>>,
    ) -> Vec<u8> {
        docx::to_docx(self.doc.text(), opts, resolve_image)
    }

    /// Bounds and kind of the block containing a line.
    pub fn block_at(&self, line: usize) -> Option<(usize, usize, &'static str)> {
        self.blocks
            .iter()
            .find(|b| (b.start..=b.end).contains(&line))
            .map(|b| (b.start, b.end, render::kind_name(&b.kind)))
    }

    /// Parse the table block containing a line.
    pub fn table_at(&self, line: usize) -> Option<(table::Table, usize, usize)> {
        let lines = self.doc.lines();
        let b = self.blocks.iter().find(|b| (b.start..=b.end).contains(&line))?;
        if !matches!(b.kind, block::BlockKind::Table) {
            return None;
        }
        let end = b.end.min(lines.len().saturating_sub(1));
        let slice: Vec<&str> = lines[b.start..=end].to_vec();
        let t = table::parse(&slice)?;
        Some((t, b.start, b.end))
    }

    /// Replace a block's lines with new ones (used by structured table edits).
    pub fn replace_block(&mut self, start: usize, end: usize, new_lines: &[String]) {
        let text = self.doc.text().to_string();
        let mut lines: Vec<String> = text.split('\n').map(|s| s.to_string()).collect();
        let end = end.min(lines.len().saturating_sub(1));
        if start > end {
            return;
        }
        lines.splice(start..=end, new_lines.iter().cloned());
        self.apply(&lines.join("\n"));
    }

    pub fn search(&self, q: &str, opts: search::Options) -> Result<Vec<search::Hit>, String> {
        search::search(self.doc.text(), q, &opts, 500)
    }

    pub fn replace(&mut self, q: &str, with: &str, opts: search::Options) -> Result<usize, String> {
        let (next, n) = search::replace_all(self.doc.text(), q, with, &opts)?;
        if n > 0 {
            self.apply(&next);
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
---
title: demo
---

# Heading one

Some **bold** and `code` plus a [link](https://example.com).

- item
- [x] done

> quote line

| a | b |
|---|---|
| 1 | 2 |

```rust
fn main() {}
```

$$
x^2
$$

---

tail
";

    #[test]
    fn blocks_are_classified() {
        let doc = Doc::new(SAMPLE);
        let lines = doc.lines();
        let blocks = block::parse_blocks(&lines);
        let kinds: Vec<&block::BlockKind> = blocks.iter().map(|b| &b.kind).collect();
        assert!(matches!(kinds[0], block::BlockKind::FrontMatter));
        assert!(kinds.iter().any(|k| matches!(k, block::BlockKind::Heading(1))));
        assert!(kinds.iter().any(|k| matches!(k, block::BlockKind::Fence { .. })));
        assert!(kinds.iter().any(|k| matches!(k, block::BlockKind::Table)));
        assert!(kinds.iter().any(|k| matches!(k, block::BlockKind::Task { checked: true })));
        assert!(kinds.iter().any(|k| matches!(k, block::BlockKind::Math)));
        assert!(kinds.iter().any(|k| matches!(k, block::BlockKind::Rule)));
    }

    #[test]
    fn view_preserves_every_character() {
        let doc = Doc::new(SAMPLE);
        let view = render::build(&doc, Some(6));
        let rebuilt: String = view
            .lines
            .iter()
            .map(|l| l.runs.iter().map(|r| r.t.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(rebuilt, doc.text());
    }

    #[test]
    fn outline_skips_markup() {
        let doc = Doc::new(SAMPLE);
        let view = render::build(&doc, None);
        assert_eq!(view.outline[0].text, "Heading one");
        assert_eq!(view.outline[0].level, 1);
    }

    #[test]
    fn markers_hidden_off_active_line() {
        let doc = Doc::new("# Title");
        let view = render::build(&doc, Some(1));
        // block prefixes carry the extra md-prefix class so the UI can keep them
        // visible while hiding inline (per-caret) markers
        let markers: Vec<&str> = view.lines[0]
            .runs
            .iter()
            .filter(|r| r.c.contains("md-marker") && r.c.contains("md-prefix"))
            .map(|r| r.t.as_str())
            .collect();
        assert_eq!(markers, vec!["# "]);
    }

    #[test]
    fn stats_count_cjk_as_words() {
        let doc = Doc::new("hello world \u{4f60}\u{597d}");
        let s = stats::compute(&doc);
        assert_eq!(s.cjk, 2);
        assert_eq!(s.words, 4);
    }

    #[test]
    fn engine_undo_redo() {
        let mut e = Engine::new("one");
        e.apply("one two");
        assert!(e.dirty());
        assert_eq!(e.undo().as_deref(), Some("one"));
        assert_eq!(e.redo().as_deref(), Some("one two"));
    }

    #[test]
    fn search_is_case_insensitive_by_default() {
        let e = Engine::new("Alpha\nalpha beta");
        let hits = e.search("alpha", search::Options::default()).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[1].line, 1);
        assert_eq!(hits[1].col, 0);
    }

    #[test]
    fn replace_all_counts() {
        let mut e = Engine::new("a a a");
        let n = e.replace("a", "b", search::Options::default()).unwrap();
        assert_eq!(n, 3);
        assert_eq!(e.text(), "b b b");
    }

    #[test]
    fn utf8_and_tabs_never_panic_the_view() {
        // Regression: "- x 快…" sliced three *bytes* of the list content and
        // panicked; a tab-indented heading used column width as a byte offset.
        let text = "- x 快速列表\n- 中文项\n\t# 制表符标题\n\n> 引用里也有中文\n";
        let doc = Doc::new(text);
        let view = render::build(&doc, Some(2));
        let rebuilt: String = view
            .lines
            .iter()
            .map(|l| l.runs.iter().map(|r| r.t.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(rebuilt, doc.text());
        assert_eq!(view.outline.len(), 1);
    }

    #[test]
    fn save_keeps_a_backup_and_replaces_atomically() {
        let dir = std::env::temp_dir().join(format!("mdcore-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("note.md");

        let mut e = Engine::new("# 第一版\n");
        e.save(Some(&file)).unwrap();
        e.apply("# 第二版\n");
        e.save(Some(&file)).unwrap();

        let current = std::fs::read_to_string(&file).unwrap();
        assert!(current.contains("第二版"), "{}", current);
        let bak = std::fs::read_to_string(dir.join("note.md.bak")).unwrap();
        assert!(bak.contains("第一版"), "{}", bak);
        assert!(!dir.join("note.md.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_is_standalone() {
        let e = Engine::new("# T\n\n- a\n");
        let html = e.html();
        assert!(html.contains("<h1>T</h1>"));
        assert!(html.contains("<li>a</li>"));
    }

    #[test]
    fn export_escapes_raw_html_and_javascript_urls() {
        let e = Engine::new("<script>alert(1)</script>\n\n[x](javascript:alert(1))\n");
        let html = e.html();
        assert!(!html.contains("<script>"), "{}", html);
        assert!(html.contains("&lt;script&gt;"), "{}", html);
        assert!(!html.contains("javascript:alert"), "{}", html);
    }

    #[test]
    fn escaped_asterisks_do_not_close_emphasis_early() {
        let k = inline::scan_line("**a \\* b**");
        assert!(k.iter().any(|sp| sp.kind == inline::SpanKind::Strong && sp.start == 2 && sp.end == 8), "{:?}", k);
    }

    #[test]
    fn single_line_math_and_unclosed_fence_render_properly() {
        let doc = Doc::new("$$ E = mc^2 $$\n\n```rust\nlet x = 1;\n```python\n");
        let view = render::build(&doc, None);
        assert_eq!(view.render_blocks.len(), 2);
        assert_eq!(view.render_blocks[0].kind, "math");
        assert_eq!(view.render_blocks[0].text, "E = mc^2");
        assert_eq!(view.render_blocks[1].kind, "fence");
        // Trailing ```python has an info string so it is not a closing fence
        assert!(view.render_blocks[1].text.contains("```python"), "{}", view.render_blocks[1].text);
    }

    #[test]
    fn search_col_uses_utf16_units_for_dom_compatibility() {
        let e = Engine::new("🚀 rocket");
        let hits = e.search("rocket", search::Options::default()).unwrap();
        assert_eq!(hits.len(), 1);
        // '🚀' is 2 UTF-16 code units + 1 space = col 3
        assert_eq!(hits[0].col, 3);
    }

    #[test]
    fn nested_list_and_quote_indentation_is_included_in_marker() {
        let doc = Doc::new("    - nested item\n  1) ordered\n> > deep quote\n");
        let view = render::build(&doc, None);
        assert!(view.lines[0].runs[0].c.contains("md-prefix"));
        assert_eq!(view.lines[0].runs[0].t, "    - ");
        assert!(view.lines[1].runs[0].c.contains("md-prefix"));
        assert_eq!(view.lines[1].runs[0].t, "  1) ");
        assert!(view.lines[2].runs[0].c.contains("md-prefix"));
        assert_eq!(view.lines[2].runs[0].t, "> > ");
    }

    #[test]
    fn wikilink_and_callout_runs_are_classified() {
        let doc = Doc::new("> [!NOTE]\n> see [[Target Note]]\n");
        let view = render::build(&doc, None);
        assert!(view.lines[0].runs.iter().any(|r| r.c == "md-callout-tag" && r.t == "[!NOTE]"));
        assert!(view.lines[1].runs.iter().any(|r| r.c == "md-wiki" && r.t == "Target Note"));
    }
}
    #[test]
    fn attach_path_gives_a_document_its_identity() {
        let mut e = Engine::new("# note\n");
        assert!(e.path().is_none());
        // document opened through a SAF content URI: identity, no filesystem path
        e.attach_path("content://com.android.providers.media.documents/document/42");
        assert_eq!(
            e.path().map(|p| p.to_string_lossy().to_string()).as_deref(),
            Some("content://com.android.providers.media.documents/document/42")
        );
        assert!(!e.dirty(), "attaching identity means the text came from disk");
        // saving such an identity must fail instead of making a "content:" folder
        assert!(e.save(None).is_err());
    }

    #[test]
    fn mark_saved_clears_dirty_without_touching_the_text() {
        let mut e = Engine::new("a");
        e.apply("a b");
        assert!(e.dirty());
        e.mark_saved();
        assert!(!e.dirty(), "the shell wrote the file itself");
        assert_eq!(e.text(), "a b");
    }