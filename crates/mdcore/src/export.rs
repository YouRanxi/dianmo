//! HTML export (standalone document) built on pulldown-cmark.

use pulldown_cmark::{html, CowStr, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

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
    let parser = Parser::new_ext(markdown, cmark_options()).map(|ev| match ev {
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
    let mut headings: Vec<(u8, String, String)> = Vec::new();
    let mut in_heading: Option<(u8, String, String)> = None;
    let mut heading_seq: usize = 0;

    let mut events: Vec<Event> = Vec::new();
    for ev in Parser::new_ext(markdown, cmark_options()) {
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

    let mut body = String::with_capacity(markdown.len() * 3 / 2);
    html::push_html(&mut body, events.into_iter());

    let doc_title = opts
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

    let page_size = sanitize_page_size(&opts.page_size);
    let orientation = if opts.landscape { "landscape" } else { "portrait" };
    let mt = opts.margin_top_mm.min(45);
    let mr = opts.margin_right_mm.min(45);
    let mb = opts.margin_bottom_mm.min(45);
    let ml = opts.margin_left_mm.min(45);
    let scale = opts.scale.clamp(0.6, 1.5);
    let base_pt = 10.5_f32 * scale;
    let vendor = opts.vendor_prefix.trim_end_matches('/');
    let (page_w_mm, _page_h_mm) = page_dims_mm(page_size, opts.landscape);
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
            toc_html.push_str(&format!(
                "<li class=\"toc-d{}\"><a href=\"#{}\">{}</a></li>",
                indent,
                escape_html(id),
                escape_html(text)
            ));
        }
        toc_html.push_str("</ul></nav>");
    }

    let mut header_html = String::new();
    if opts.show_title {
        header_html.push_str("<header class=\"pdf-doc-header\"><h1 class=\"pdf-doc-title\">");
        header_html.push_str(&escape_html(&doc_title));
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
  break-inside: avoid;
  page-break-inside: avoid;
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
}}
pre {{
  background: #f6f8fa;
  border: 0.75pt solid #e5e7eb;
  padding: 10pt 12pt;
  border-radius: 6pt;
  overflow-x: auto;
  white-space: pre-wrap;
  word-break: break-word;
  break-inside: avoid;
  page-break-inside: avoid;
  margin: 0.9em 0;
}}
pre code {{ background: none; padding: 0; border-radius: 0; font-size: 0.86em; line-height: 1.55; }}
blockquote {{
  margin: 0.9em 0;
  padding: 4pt 12pt;
  color: #4b5563;
  border-left: 2.5pt solid #cbd5e1;
  background: #f8fafc;
  border-radius: 0 4pt 4pt 0;
  break-inside: avoid;
  page-break-inside: avoid;
}}
blockquote p:last-child {{ margin-bottom: 0; }}
table {{
  border-collapse: collapse;
  width: 100%;
  margin: 1em 0;
  font-size: 0.92em;
  break-inside: avoid;
  page-break-inside: avoid;
}}
th, td {{
  border: 0.75pt solid #d8dee6;
  padding: 6pt 9pt;
  text-align: left;
  vertical-align: top;
}}
th {{ background: #f3f6fa; font-weight: 600; color: #111827; }}
hr {{ border: 0; border-top: 0.75pt solid #e2e8f0; margin: 1.6em 0; }}
img {{ max-width: 100%; height: auto; border-radius: 4pt; break-inside: avoid; page-break-inside: avoid; }}
del {{ color: #6b7280; }}
mark {{ background: #fef08a; padding: 0 2pt; border-radius: 2pt; }}
input[type=checkbox] {{ margin-right: 0.45em; }}
.pdf-math-block {{ margin: 0.9em 0; text-align: center; break-inside: avoid; page-break-inside: avoid; }}
.hljs-keyword, .hljs-selector-tag {{ color: #cf222e; font-weight: 600; }}
.hljs-string, .hljs-attr {{ color: #0a3069; }}
.hljs-comment, .hljs-quote {{ color: #6e7781; font-style: italic; }}
.hljs-number, .hljs-literal {{ color: #0550ae; }}
.hljs-title, .hljs-section {{ color: #8250df; }}
"#
    );

    let enhance_script = r#"<script>
(function () {
  try {
    if (window.hljs) {
      var codes = document.querySelectorAll("pre code");
      for (var i = 0; i < codes.length; i++) {
        try { window.hljs.highlightElement(codes[i]); } catch (e) {}
      }
    }
    var wikiScope = document.querySelector(".pdf-sheet") || document.body;
    if (wikiScope) {
      var wWalker = document.createTreeWalker(wikiScope, NodeFilter.SHOW_TEXT, null);
      var wNodes = [];
      while (wWalker.nextNode()) {
        var wt = wWalker.currentNode;
        if (wt.parentElement && wt.parentElement.closest("code, pre, .katex")) continue;
        if (wt.nodeValue && wt.nodeValue.indexOf("![[") >= 0) wNodes.push(wt);
      }
      for (var wi = 0; wi < wNodes.length; wi++) {
        var wtn = wNodes[wi];
        var wval = wtn.nodeValue;
        var wre = /!\[\[([^\]\n]+?)\]\]/g;
        if (!wre.test(wval)) continue;
        wre.lastIndex = 0;
        var wfrag = document.createDocumentFragment();
        var wlast = 0, wm;
        while ((wm = wre.exec(wval)) !== null) {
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
          if (/^\d+(?:px)?$/i.test(metaText)) {
            img.style.maxWidth = parseInt(metaText, 10) + "px";
          }
          wfrag.appendChild(img);
          wlast = wre.lastIndex;
        }
        if (wlast < wval.length) wfrag.appendChild(document.createTextNode(wval.slice(wlast)));
        wtn.parentNode.replaceChild(wfrag, wtn);
      }
    }
    if (window.katex) {
      var paras = document.querySelectorAll("p, li, td, th, blockquote");
      for (var j = 0; j < paras.length; j++) {
        var el = paras[j];
        var txt = (el.textContent || "").trim();
        if (el.tagName === "P" && /^\$\$[\s\S]+\$\$$/.test(txt)) {
          var body = txt.slice(2, -2).trim();
          var box = document.createElement("div");
          box.className = "pdf-math-block";
          try {
            box.innerHTML = window.katex.renderToString(body, { displayMode: true, throwOnError: false, strict: false });
            el.replaceWith(box);
          } catch (e) {}
          continue;
        }
        var walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT, null);
        var nodes = [];
        while (walker.nextNode()) {
          var t = walker.currentNode;
          if (t.parentElement && t.parentElement.closest("code, pre, .katex")) continue;
          if (t.nodeValue && t.nodeValue.indexOf("$") >= 0) nodes.push(t);
        }
        for (var n = 0; n < nodes.length; n++) {
          var tn = nodes[n];
          var val = tn.nodeValue;
          if (!/\$\$[^$\n]+?\$\$|\$[^$\n]+?\$/.test(val)) continue;
          var frag = document.createDocumentFragment();
          var re = /\$\$([^$\n]+?)\$\$|\$([^$\n]+?)\$/g;
          var last = 0, m;
          while ((m = re.exec(val)) !== null) {
            if (m.index > last) frag.appendChild(document.createTextNode(val.slice(last, m.index)));
            var span = document.createElement("span");
            var isDisplay = typeof m[1] === "string";
            var expr = isDisplay ? m[1].trim() : m[2];
            try {
              span.innerHTML = window.katex.renderToString(expr, { displayMode: isDisplay, throwOnError: false, strict: false });
            } catch (e) {
              span.textContent = m[0];
            }
            frag.appendChild(span);
            last = re.lastIndex;
          }
          if (last < val.length) frag.appendChild(document.createTextNode(val.slice(last)));
          tn.parentNode.replaceChild(frag, tn);
        }
      }
    }
  } finally {
    window.__pdfReady = true;
  }
})();
</script>"#;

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
        "<!doctype html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n<title>{}</title>\n<link rel=\"stylesheet\" href=\"{}/katex.min.css\">\n<style>\n{}\n</style>\n</head>\n<body{}>\n{}<main class=\"pdf-sheet\">\n{}{}{}\n</main>\n{}\n<script src=\"{}/katex.min.js\"></script>\n<script src=\"{}/hljs.min.js\"></script>\n{}\n</body>\n</html>\n",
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
        enhance_script
    )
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
}
