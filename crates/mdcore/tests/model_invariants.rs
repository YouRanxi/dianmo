//! Scratch probe: logic invariants of the editor model.
use mdcore::{block, render, table, Doc, Engine};

fn rebuild(lines: &[render::LineView]) -> String {
    lines.iter().map(|l| l.runs.iter().map(|r| r.t.as_str()).collect::<String>()).collect::<Vec<_>>().join("\n")
}

fn check(name: &str, text: &str) {
    let doc = Doc::new(text);
    assert_eq!(rebuild(&render::build(&doc, None).lines), doc.text(), "[{name}] view(None) differs");
    assert_eq!(rebuild(&render::build(&doc, Some(0)).lines), doc.text(), "[{name}] view(Some(0)) differs");
    assert_eq!(rebuild(&render::build_source(&doc, None).lines), doc.text(), "[{name}] source view differs");
}

#[test]
fn roundtrip_corpus() {
    check("empty", "");
    check("nl", "\n");
    check("trail", "a\n");
    check("two", "a\n\n");
    check("crlf", "a\r\nb\r\n");
    check("lone cr", "a\rb");
    check("bom", "\u{feff}# title\n");
    check("tab heading", "\t# tab heading\n");
    check("fence4 closed by 3", "\u{60}\u{60}\u{60}\u{60}\nx\n\u{60}\u{60}\u{60}\n");
    check("tilde fence", "~~~rust\nlet a = 1;\n~~~\n");
    check("fence inner", "\u{60}\u{60}\u{60}\n\u{60}\u{60}\u{60}\n\u{60}\u{60}\u{60}\n");
    check("math inline", "$$ E = mc^2 $$\n");
    check("math block", "$$\nx^2\n$$\n");
    check("math unclosed", "$$\nx^2\n");
    check("table pipes in code", "| a | b |\n|---|---|\n| \u{60}x|y\u{60} | 2 |\n");
    check("table escaped", "| a | b |\n|---|---|\n| x\\\\|y | z |\n");
    check("table trailing", "| a | b |\n|---|---|\n| 1 | 2 |\n");
    check("html block", "<div>\n  <span>x</span>\n</div>\n\ntail\n");
    check("footnote", "text[^1]\n\n[^1]: note\n");
    check("footnote in code", "\u{60}[^1]\u{60}\n");
    check("wiki", "[[Target|alias]] and [[#head]]\n");
    check("callout", "> [!NOTE]\n> body\n");
    check("checkboxes", "- [x] done\n- [ ] todo\n- [X] upper\n");
    check("nested quote", "> > deep\n");
    check("rule variants", "---\n***\n___\n- - -\n");
    check("frontmatter", "---\ntitle: x\n---\n\n# h\n");
    check("frontmatter only", "---\n");
    check("escapes", "a \\* b \\_ c \\\\ d\n");
    check("emoji", "# \u{6d4b}\u{8bd5} \u{1f600} emoji \u{1f680}\n");
    check("cjk list", "- \u{4e2d}\u{6587}\u{9879}\n  - \u{5d4c}\u{5957}\n");
    check("link", "[text](https://e.com/a_(b)) [ref][1] [x]\n");
    check("image", "![alt](assets/a.png)\n");
    check("ordered big", "123456789. x\n1234567890. y\n");
    check("setext-ish", "Title\n=====\n");
    check("toc", "[TOC]\n");
    check("dollar money", "cost is $5 and $6 total\n");
    check("backtick run", "\u{60}\u{60}a\u{60}\u{60} b\n");
    check("angle url", "<https://example.com>\n");
}

#[test]
fn every_prefix_roundtrips() {
    let text = "---\nt: 1\n---\n\n# H\n\n- [x] a\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n\u{60}\u{60}\u{60}rs\nlet x = 1;\n\u{60}\u{60}\u{60}\n\n$$\ny\n$$\n\n> q\n\n[^1]: f\n";
    let doc = Doc::new(text);
    let full = doc.text().to_string();
    for i in 0..=full.len() {
        if !full.is_char_boundary(i) { continue; }
        let d = Doc::new(&full[..i]);
        let rebuilt = rebuild(&render::build(&d, Some(1)).lines);
        assert_eq!(rebuilt, d.text(), "prefix {i} of {len}", len = full.len());
    }
}

#[test]
fn table_roundtrip_is_stable() {
    let cases: Vec<Vec<&str>> = vec![
        vec!["| a | b |", "|---|---|", "| 1 | 2 |"],
        vec!["| a | b |", "|:--|--:|", "| x\\|y | z |"],
        vec!["|  |  |", "|---|---|", "|  |  |"],
        vec!["| \u{4e2d}\u{6587} | x |", "|---|---|", "| \u{957f}\u{6587}\u{672c}\u{5185}\u{5bb9} | y |"],
        vec!["| a |", "|---|", "| \u{60}c\u{60} |"],
        vec!["| a | b |", "|:-:|--:|", "| 1 | 2 |"],
    ];
    for c in &cases {
        let t = table::parse(&c.iter().map(|s| *s).collect::<Vec<_>>()).expect("parses");
        let l1 = t.to_lines();
        let t2 = table::parse(&l1.iter().map(|s| s.as_str()).collect::<Vec<_>>()).expect("reparses");
        assert_eq!(t2.header, t.header, "{c:?}");
        assert_eq!(t2.rows, t.rows, "{c:?}");
        assert_eq!(t2.align, t.align, "{c:?}");
        assert_eq!(t2.to_lines(), l1, "second serialisation differs for {c:?}");
    }
}

#[test]
fn block_ranges_are_sane() {
    let text = "a\n\n${T3}\ncode\n${T3}\n\nz\n";
    let doc = Doc::new(&text);
    let lines = doc.lines();
    let blocks = block::parse_blocks(&lines);
    let mut covered = vec![false; lines.len()];
    for b in &blocks {
        assert!(b.start <= b.end, "inverted block {b:?}");
        assert!(b.end < lines.len(), "block past end {b:?}");
        for l in b.start..=b.end {
            assert!(!covered[l], "line {l} covered twice");
            covered[l] = true;
        }
    }
    assert!(covered.iter().all(|c| *c), "uncovered lines: {covered:?}");
}

#[test]
fn engine_state_machine() {
    let mut e = Engine::new("one");
    assert!(!e.dirty());
    e.apply("one two");
    assert!(e.dirty());
    assert_eq!(e.undo().as_deref(), Some("one"));
    e.apply("one three");
    assert_eq!(e.redo(), None, "a new edit must clear the redo stack");
    assert_eq!(e.text(), "one three");
}
