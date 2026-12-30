//! Pure-Rust OOXML (.docx) exporter with LaTeX-to-OMML math conversion and
//! zero external dependencies.
//!
//! Produces a standards-compliant WordprocessingML package readable by
//! Microsoft Word, WPS Office, LibreOffice Writer, Google Docs, and Pages.

use pulldown_cmark::{CodeBlockKind, CowStr, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::export::protect_math_for_docx;

/// Options for `.docx` export.
#[derive(Debug, Clone, Default)]
pub struct DocxOptions {
    pub title: Option<String>,
    pub show_title: bool,
}

/// Optional callback that resolves a local image reference (relative path or
/// Obsidian filename) into `(raw_bytes, mime_type)`.
pub type ImageResolver<'a> = &'a dyn Fn(&str) -> Option<(Vec<u8>, &'static str)>;

/// Convert markdown into a complete `.docx` byte buffer.
pub fn to_docx(
    markdown: &str,
    opts: &DocxOptions,
    resolve_image: Option<ImageResolver<'_>>,
) -> Vec<u8> {
    let (math_protected, math_prefix, math_slots) = protect_math_for_docx(markdown);
    let (protected, wiki_prefix, wiki_imgs) = protect_wiki_images(&math_protected);

    let mut b = DocxBuilder::new(resolve_image);

    if opts.show_title {
        if let Some(t) = opts.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            b.push_title_paragraph(t);
        }
    }

    let mut cm_opts = Options::empty();
    cm_opts.insert(Options::ENABLE_TABLES);
    cm_opts.insert(Options::ENABLE_FOOTNOTES);
    cm_opts.insert(Options::ENABLE_STRIKETHROUGH);
    cm_opts.insert(Options::ENABLE_TASKLISTS);

    let events: Vec<Event> = Parser::new_ext(&protected, cm_opts).collect();
    b.process_events(&events, &math_prefix, &math_slots, &wiki_prefix, &wiki_imgs);

    b.finish()
}

// ============================================================================
// Wiki image protection (![[file.png|300]])
// ============================================================================

#[derive(Debug, Clone)]
struct WikiImgSlot {
    target: String,
    width_px: Option<u32>,
    alt: String,
}

fn protect_wiki_images(md: &str) -> (String, String, Vec<WikiImgSlot>) {
    if !md.contains("![[") {
        return (md.to_string(), String::new(), Vec::new());
    }
    let mut prefix = String::from("MDRSWIKIIMG");
    while md.contains(&prefix) {
        prefix.push('X');
    }
    let mut out = String::with_capacity(md.len());
    let mut slots = Vec::new();
    let mut in_fence: Option<(char, usize)> = None;

    for (line_idx, line) in md.lines().enumerate() {
        if line_idx > 0 {
            out.push('\n');
        }
        let trim = line.trim_start();
        if let Some((fc, flen)) = in_fence {
            let run = trim.chars().take_while(|&c| c == fc).count();
            if run >= flen && trim[run..].trim().is_empty() {
                in_fence = None;
            }
            out.push_str(line);
            continue;
        }
        if let Some(fc) = trim.chars().next().filter(|&c| c == '`' || c == '~') {
            let run = trim.chars().take_while(|&c| c == fc).count();
            if run >= 3 {
                in_fence = Some((fc, run));
                out.push_str(line);
                continue;
            }
        }
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'!' && i + 2 < bytes.len() && bytes[i + 1] == b'[' && bytes[i + 2] == b'[' {
                if let Some(end_rel) = line[i + 3..].find("]]") {
                    let inner = line[i + 3..i + 3 + end_rel].trim();
                    if !inner.is_empty() {
                        let (target, meta) = match inner.split_once('|') {
                            Some((t, m)) => (t.trim(), m.trim()),
                            None => (inner, ""),
                        };
                        let width_px = meta
                            .strip_suffix("px")
                            .unwrap_or(meta)
                            .parse::<u32>()
                            .ok();
                        let alt = if width_px.is_none() && !meta.is_empty() {
                            meta.to_string()
                        } else {
                            target.to_string()
                        };
                        let idx = slots.len();
                        slots.push(WikiImgSlot {
                            target: target.to_string(),
                            width_px,
                            alt,
                        });
                        out.push_str(&format!("{}W{}END", prefix, idx));
                        i = i + 3 + end_rel + 2;
                        continue;
                    }
                }
            }
            let ch = line[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    (out, prefix, slots)
}

// ============================================================================
// Document XML Builder
// ============================================================================

#[derive(Clone, Default)]
struct RunStyle {
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    highlight: bool,
    link_rid: Option<String>,
}

struct RelItem {
    id: String,
    rel_type: &'static str,
    target: String,
    external: bool,
}

struct MediaFile {
    path: String, // e.g. "word/media/image1.png"
    bytes: Vec<u8>,
}

#[derive(Clone)]
struct TableCellData {
    xml: String,
    raw_text: String,
    align: &'static str,
}

struct DocxBuilder<'a> {
    body_xml: String,
    rels: Vec<RelItem>,
    media: Vec<MediaFile>,
    next_rid: usize,
    next_img_id: usize,
    resolve_image: Option<ImageResolver<'a>>,

    // Block / inline state
    cur_para_xml: String,
    in_para: bool,
    para_style: Option<String>,
    para_list: Option<(u32, usize)>, // (numId, ilvl)
    para_quote_depth: usize,
    para_callout: Option<&'static str>,
    run_style: RunStyle,
    list_stack: Vec<bool>, // true = ordered, false = unordered
    quote_depth: usize,
    in_code_block: bool,
    code_lang: String,
    code_buf: String,

    // Table state
    in_table: bool,
    in_table_head: bool,
    table_aligns: Vec<&'static str>,
    table_rows: Vec<(bool, Vec<TableCellData>)>, // (is_header, cells)
    cur_row: Vec<TableCellData>,
    in_cell: bool,
    cur_cell_xml: String,
    cur_cell_text: String,

    // Image alt suppression while inside Tag::Image
    in_image: Option<(String, String)>, // (dest_url, alt_buf)
}

impl<'a> DocxBuilder<'a> {
    fn new(resolve_image: Option<ImageResolver<'a>>) -> Self {
        DocxBuilder {
            body_xml: String::with_capacity(8192),
            rels: vec![
                RelItem {
                    id: "rId1".into(),
                    rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles",
                    target: "styles.xml".into(),
                    external: false,
                },
                RelItem {
                    id: "rId2".into(),
                    rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering",
                    target: "numbering.xml".into(),
                    external: false,
                },
            ],
            media: Vec::new(),
            next_rid: 3,
            next_img_id: 1,
            resolve_image,
            cur_para_xml: String::new(),
            in_para: false,
            para_style: None,
            para_list: None,
            para_quote_depth: 0,
            para_callout: None,
            run_style: RunStyle::default(),
            list_stack: Vec::new(),
            quote_depth: 0,
            in_code_block: false,
            code_lang: String::new(),
            code_buf: String::new(),
            in_table: false,
            in_table_head: false,
            table_aligns: Vec::new(),
            table_rows: Vec::new(),
            cur_row: Vec::new(),
            in_cell: false,
            cur_cell_xml: String::new(),
            cur_cell_text: String::new(),
            in_image: None,
        }
    }

    fn alloc_rid(&mut self) -> String {
        let id = format!("rId{}", self.next_rid);
        self.next_rid += 1;
        id
    }

    fn push_title_paragraph(&mut self, title: &str) {
        self.body_xml.push_str("<w:p><w:pPr><w:pStyle w:val=\"DocTitle\"/></w:pPr>");
        self.body_xml.push_str(&format!(
            "<w:r><w:t xml:space=\"preserve\">{}</w:t></w:r>",
            xml_escape(title)
        ));
        self.body_xml.push_str("</w:p>");
    }

    fn begin_para(&mut self, style: Option<&str>) {
        if self.in_para {
            self.end_para();
        }
        self.in_para = true;
        self.cur_para_xml.clear();
        self.para_style = style.map(|s| s.to_string());
        self.para_quote_depth = self.quote_depth;
        self.para_callout = None;
        if style.is_none() && !self.list_stack.is_empty() {
            let ordered = *self.list_stack.last().unwrap();
            let ilvl = self.list_stack.len().saturating_sub(1).min(4);
            self.para_list = Some((if ordered { 2 } else { 1 }, ilvl));
        } else {
            self.para_list = None;
        }
    }

    fn end_para(&mut self) {
        if !self.in_para {
            return;
        }
        self.in_para = false;
        let mut ppr = String::new();
        if let Some(ref st) = self.para_style {
            ppr.push_str(&format!("<w:pStyle w:val=\"{}\"/>", st));
        }
        if let Some((num_id, ilvl)) = self.para_list {
            ppr.push_str(&format!(
                "<w:numPr><w:ilvl w:val=\"{}\"/><w:numId w:val=\"{}\"/></w:numPr>",
                ilvl, num_id
            ));
        }
        if self.para_quote_depth > 0 {
            let (border_hex, fill_hex) = match self.para_callout {
                Some("NOTE") => ("2F6FEB", "EFF6FF"),
                Some("TIP") => ("1A7F37", "F0FDF4"),
                Some("IMPORTANT") => ("8250DF", "F5F3FF"),
                Some("WARNING") => ("BF8700", "FFFBEB"),
                Some("CAUTION") => ("CF222E", "FEF2F2"),
                _ => ("CBD5E1", "F8FAFC"),
            };
            let left_indent = 360 * self.para_quote_depth.min(4);
            ppr.push_str(&format!(
                "<w:pBdr><w:left w:val=\"single\" w:sz=\"18\" w:space=\"10\" w:color=\"{}\"/></w:pBdr><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{}\"/><w:ind w:left=\"{}\"/>",
                border_hex, fill_hex, left_indent
            ));
        }
        self.body_xml.push_str("<w:p>");
        if !ppr.is_empty() {
            self.body_xml.push_str("<w:pPr>");
            self.body_xml.push_str(&ppr);
            self.body_xml.push_str("</w:pPr>");
        }
        self.body_xml.push_str(&self.cur_para_xml);
        self.body_xml.push_str("</w:p>");
        self.cur_para_xml.clear();
        self.para_style = None;
        self.para_list = None;
        self.para_callout = None;
    }

    fn emit_inline_xml(&mut self, snippet: &str) {
        if self.in_cell {
            self.cur_cell_xml.push_str(snippet);
        } else {
            if !self.in_para {
                self.begin_para(None);
            }
            self.cur_para_xml.push_str(snippet);
        }
    }

    fn emit_text_run(&mut self, text: &str, style: &RunStyle) {
        if text.is_empty() {
            return;
        }
        if self.in_cell {
            self.cur_cell_text.push_str(text);
        }
        let mut rpr = String::new();
        if style.bold {
            rpr.push_str("<w:b/><w:bCs/>");
        }
        if style.italic {
            rpr.push_str("<w:i/><w:iCs/>");
        }
        if style.strike {
            rpr.push_str("<w:strike/>");
        }
        if style.code {
            rpr.push_str("<w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\" w:cs=\"Consolas\"/><w:sz w:val=\"19\"/><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F3F5F8\"/>");
        }
        if style.highlight {
            rpr.push_str("<w:highlight w:val=\"yellow\"/>");
        }
        if style.link_rid.is_some() {
            rpr.push_str("<w:color w:val=\"2F6FEB\"/><w:u w:val=\"single\"/>");
        }
        let mut run = String::new();
        run.push_str("<w:r>");
        if !rpr.is_empty() {
            run.push_str("<w:rPr>");
            run.push_str(&rpr);
            run.push_str("</w:rPr>");
        }
        run.push_str("<w:t xml:space=\"preserve\">");
        run.push_str(&xml_escape(text));
        run.push_str("</w:t></w:r>");

        if let Some(ref rid) = style.link_rid {
            let wrapped = format!("<w:hyperlink r:id=\"{}\">{}</w:hyperlink>", rid, run);
            self.emit_inline_xml(&wrapped);
        } else {
            self.emit_inline_xml(&run);
        }
    }

    fn emit_text_with_highlights(&mut self, text: &str) {
        if !text.contains("==") || self.run_style.code {
            let st = self.run_style.clone();
            self.emit_text_run(text, &st);
            return;
        }
        let mut rest = text;
        while let Some(open) = rest.find("==") {
            if open > 0 {
                let st = self.run_style.clone();
                self.emit_text_run(&rest[..open], &st);
            }
            let after = &rest[open + 2..];
            if let Some(close) = after.find("==") {
                let mut st = self.run_style.clone();
                st.highlight = true;
                self.emit_text_run(&after[..close], &st);
                rest = &after[close + 2..];
            } else {
                let st = self.run_style.clone();
                self.emit_text_run(&rest[open..], &st);
                return;
            }
        }
        if !rest.is_empty() {
            let st = self.run_style.clone();
            self.emit_text_run(rest, &st);
        }
    }

    fn emit_code_block(&mut self, lang: &str, code: &str) {
        if self.in_para {
            self.end_para();
        }
        if !lang.trim().is_empty() {
            self.body_xml.push_str(&format!(
                "<w:p><w:pPr><w:spacing w:before=\"120\" w:after=\"0\"/><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"EEF2F7\"/><w:pBdr><w:top w:val=\"single\" w:sz=\"4\" w:space=\"4\" w:color=\"D8DEE6\"/><w:left w:val=\"single\" w:sz=\"4\" w:space=\"8\" w:color=\"D8DEE6\"/><w:right w:val=\"single\" w:sz=\"4\" w:space=\"8\" w:color=\"D8DEE6\"/></w:pBdr></w:pPr><w:r><w:rPr><w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\"/><w:b/><w:color w:val=\"57606A\"/><w:sz w:val=\"17\"/></w:rPr><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
                xml_escape(lang.trim())
            ));
        }
        let trimmed = code.trim_end_matches('\n');
        let lines: Vec<&str> = if trimmed.is_empty() {
            vec![""]
        } else {
            trimmed.split('\n').collect()
        };
        self.body_xml.push_str("<w:p><w:pPr><w:pStyle w:val=\"CodeBlock\"/>");
        if !lang.trim().is_empty() {
            self.body_xml.push_str("<w:spacing w:before=\"0\" w:after=\"120\" w:line=\"280\" w:lineRule=\"auto\"/>");
        }
        self.body_xml.push_str("</w:pPr>");
        for (idx, ln) in lines.iter().enumerate() {
            if idx > 0 {
                self.body_xml.push_str("<w:r><w:br/></w:r>");
            }
            self.body_xml.push_str("<w:r><w:rPr><w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\" w:eastAsia=\"Microsoft YaHei\" w:cs=\"Consolas\"/><w:sz w:val=\"18\"/></w:rPr><w:t xml:space=\"preserve\">");
            self.body_xml.push_str(&xml_escape(ln.trim_end_matches('\r')));
            self.body_xml.push_str("</w:t></w:r>");
        }
        self.body_xml.push_str("</w:p>");
    }

    fn emit_image(&mut self, src: &str, alt: &str, width_px: Option<u32>) {
        if let Some(resolver) = self.resolve_image {
            if let Some((bytes, mime)) = resolver(src) {
                let ext = match mime {
                    "image/jpeg" => "jpg",
                    "image/gif" => "gif",
                    "image/bmp" => "bmp",
                    "image/webp" => "webp",
                    "image/png" => "png",
                    _ => {
                        // SVG or unsupported raster format in Word: fall back to clean caption
                        let st = self.run_style.clone();
                        self.emit_text_run(&format!("[图片: {}]", if alt.is_empty() { src } else { alt }), &st);
                        return;
                    }
                };
                let (w_px, h_px) = image_dimensions(&bytes).unwrap_or((640, 360));
                let target_w_px = width_px.unwrap_or(w_px).clamp(32, 620) as u64;
                let max_cx: u64 = 5_486_400; // ~15.24 cm (6 inches)
                let cx = (target_w_px * 9525).min(max_cx);
                let cy = if w_px > 0 {
                    ((cx as u128 * h_px as u128) / w_px as u128) as u64
                } else {
                    cx * 3 / 4
                };
                let cy = cy.clamp(9525 * 16, 7_600_000);

                let img_idx = self.next_img_id;
                self.next_img_id += 1;
                let rid = self.alloc_rid();
                let media_name = format!("media/image{}.{}", img_idx, ext);
                self.rels.push(RelItem {
                    id: rid.clone(),
                    rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image",
                    target: media_name.clone(),
                    external: false,
                });
                self.media.push(MediaFile {
                    path: format!("word/{}", media_name),
                    bytes,
                });
                let desc = xml_escape(if alt.is_empty() { src } else { alt });
                let drawing = format!(
                    "<w:r><w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\"><wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:docPr id=\"{img_idx}\" name=\"Picture {img_idx}\" descr=\"{desc}\"/><a:graphic xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:nvPicPr><pic:cNvPr id=\"{img_idx}\" name=\"image{img_idx}.{ext}\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed=\"{rid}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"
                );
                self.emit_inline_xml(&drawing);
                return;
            }
        }
        let st = self.run_style.clone();
        self.emit_text_run(&format!("[图片: {}]", if alt.is_empty() { src } else { alt }), &st);
    }

    fn emit_display_math(&mut self, tex: &str) {
        if self.in_para {
            self.end_para();
        }
        let omml = latex_to_omml(tex);
        self.body_xml.push_str("<w:p><w:pPr><w:jc w:val=\"center\"/><w:spacing w:before=\"120\" w:after=\"120\"/></w:pPr><m:oMathPara><m:oMath>");
        self.body_xml.push_str(&omml);
        self.body_xml.push_str("</m:oMath></m:oMathPara></w:p>");
    }

    fn emit_inline_math(&mut self, tex: &str) {
        let omml = latex_to_omml(tex);
        let snippet = format!("<m:oMath>{}</m:oMath>", omml);
        self.emit_inline_xml(&snippet);
    }

    fn flush_table(&mut self) {
        if self.table_rows.is_empty() {
            return;
        }
        let nrows = self.table_rows.len();
        let ncols = self
            .table_rows
            .iter()
            .map(|(_, r)| r.len())
            .max()
            .unwrap_or(1)
            .max(1);
        let col_w = (9000usize / ncols).max(800);

        // Compute horizontal (`<`) and vertical (`^`) merge metadata
        let mut grid_span = vec![vec![1usize; ncols]; nrows];
        let mut skip_h = vec![vec![false; ncols]; nrows];
        let mut v_merge = vec![vec![0u8; ncols]; nrows]; // 0 = none, 1 = restart, 2 = continue

        for r in 0..nrows {
            for c in 0..self.table_rows[r].1.len() {
                let txt = self.table_rows[r].1[c].raw_text.trim();
                if txt == "<" && c > 0 {
                    let mut anchor = c - 1;
                    while anchor > 0 && skip_h[r][anchor] {
                        anchor -= 1;
                    }
                    if !skip_h[r][anchor] {
                        grid_span[r][anchor] += 1;
                        skip_h[r][c] = true;
                    }
                } else if txt == "^" && r > 0 && c < self.table_rows[r - 1].1.len() && !skip_h[r - 1][c] {
                    if v_merge[r - 1][c] == 0 {
                        v_merge[r - 1][c] = 1;
                    }
                    v_merge[r][c] = 2;
                }
            }
        }

        self.body_xml.push_str("<w:tbl><w:tblPr><w:tblW w:w=\"9000\" w:type=\"dxa\"/><w:tblBorders>");
        for side in ["top", "left", "bottom", "right", "insideH", "insideV"] {
            self.body_xml.push_str(&format!(
                "<w:{side} w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"CBD5E1\"/>"
            ));
        }
        self.body_xml.push_str("</w:tblBorders><w:tblCellMar><w:top w:w=\"80\" w:type=\"dxa\"/><w:left w:w=\"120\" w:type=\"dxa\"/><w:bottom w:w=\"80\" w:type=\"dxa\"/><w:right w:w=\"120\" w:type=\"dxa\"/></w:tblCellMar></w:tblPr><w:tblGrid>");
        for _ in 0..ncols {
            self.body_xml.push_str(&format!("<w:gridCol w:w=\"{}\"/>", col_w));
        }
        self.body_xml.push_str("</w:tblGrid>");

        for (r_idx, (is_head, cells)) in self.table_rows.iter().enumerate() {
            self.body_xml.push_str("<w:tr>");
            if *is_head {
                self.body_xml.push_str("<w:trPr><w:tblHeader/><w:cantSplit/></w:trPr>");
            } else {
                self.body_xml.push_str("<w:trPr><w:cantSplit/></w:trPr>");
            }
            for c_idx in 0..ncols {
                if skip_h[r_idx][c_idx] {
                    continue;
                }
                let cell = cells.get(c_idx);
                let span = grid_span[r_idx][c_idx];
                let vm = v_merge[r_idx][c_idx];
                self.body_xml.push_str("<w:tc><w:tcPr>");
                self.body_xml.push_str(&format!("<w:tcW w:w=\"{}\" w:type=\"dxa\"/>", col_w * span));
                if span > 1 {
                    self.body_xml.push_str(&format!("<w:gridSpan w:val=\"{}\"/>", span));
                }
                if vm == 1 {
                    self.body_xml.push_str("<w:vMerge w:val=\"restart\"/>");
                } else if vm == 2 {
                    self.body_xml.push_str("<w:vMerge/>");
                }
                if *is_head {
                    self.body_xml.push_str("<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F1F5F9\"/>");
                }
                self.body_xml.push_str("</w:tcPr><w:p>");
                let align = cell.map(|c| c.align).unwrap_or("left");
                self.body_xml.push_str(&format!(
                    "<w:pPr><w:jc w:val=\"{}\"/><w:spacing w:before=\"0\" w:after=\"0\"/></w:pPr>",
                    align
                ));
                if vm != 2 {
                    if let Some(c) = cell {
                        if *is_head && !c.xml.is_empty() {
                            self.body_xml.push_str(&c.xml.replace("<w:r><w:t", "<w:r><w:rPr><w:b/><w:bCs/></w:rPr><w:t"));
                        } else {
                            self.body_xml.push_str(&c.xml);
                        }
                    }
                }
                self.body_xml.push_str("</w:p></w:tc>");
            }
            self.body_xml.push_str("</w:tr>");
        }
        self.body_xml.push_str("</w:tbl><w:p><w:pPr><w:spacing w:before=\"0\" w:after=\"60\"/></w:pPr></w:p>");
        self.table_rows.clear();
        self.table_aligns.clear();
    }

    fn emit_text_expanding_tokens(
        &mut self,
        text: &str,
        math_prefix: &str,
        math_slots: &[(bool, bool, String)],
        wiki_prefix: &str,
        wiki_imgs: &[WikiImgSlot],
    ) {
        // Handle callout prefix at start of blockquote paragraph
        let mut working = text;
        if self.para_quote_depth > 0 && self.cur_para_xml.is_empty() && !self.in_cell {
            let trimmed = working.trim_start();
            for label in ["NOTE", "TIP", "IMPORTANT", "WARNING", "CAUTION"] {
                let marker = format!("[!{}]", label);
                if trimmed.len() >= marker.len() && trimmed[..marker.len()].eq_ignore_ascii_case(&marker) {
                    self.para_callout = Some(label);
                    let mut tag_style = self.run_style.clone();
                    tag_style.bold = true;
                    self.emit_text_run(&format!("{}  ", label), &tag_style);
                    working = trimmed[marker.len()..].trim_start_matches([' ', '\t']);
                    break;
                }
            }
        }

        let has_math = !math_prefix.is_empty() && working.contains(math_prefix);
        let has_wiki = !wiki_prefix.is_empty() && working.contains(wiki_prefix);
        if !has_math && !has_wiki {
            self.emit_text_with_highlights(working);
            return;
        }

        let mut cur = working;
        while !cur.is_empty() {
            let next_m = if !math_prefix.is_empty() { cur.find(math_prefix) } else { None };
            let next_w = if !wiki_prefix.is_empty() { cur.find(wiki_prefix) } else { None };
            match (next_m, next_w) {
                (None, None) => {
                    self.emit_text_with_highlights(cur);
                    break;
                }
                (Some(mi), None) => {
                    if mi > 0 {
                        self.emit_text_with_highlights(&cur[..mi]);
                    }
                    cur = self.consume_math_token(&cur[mi..], math_prefix, math_slots);
                }
                (None, Some(wi)) => {
                    if wi > 0 {
                        self.emit_text_with_highlights(&cur[..wi]);
                    }
                    cur = self.consume_wiki_token(&cur[wi..], wiki_prefix, wiki_imgs);
                }
                (Some(mi), Some(wi)) => {
                    if mi <= wi {
                        if mi > 0 {
                            self.emit_text_with_highlights(&cur[..mi]);
                        }
                        cur = self.consume_math_token(&cur[mi..], math_prefix, math_slots);
                    } else {
                        if wi > 0 {
                            self.emit_text_with_highlights(&cur[..wi]);
                        }
                        cur = self.consume_wiki_token(&cur[wi..], wiki_prefix, wiki_imgs);
                    }
                }
            }
        }
    }

    fn consume_math_token<'t>(
        &mut self,
        s: &'t str,
        prefix: &str,
        slots: &[(bool, bool, String)],
    ) -> &'t str {
        let rest = &s[prefix.len()..];
        if let Some(end_pos) = rest.find("END") {
            let body = &rest[..end_pos];
            if body.len() >= 2 {
                let kind = body.as_bytes()[0];
                if let Ok(idx) = body[1..].parse::<usize>() {
                    if let Some((is_block, is_display, tex)) = slots.get(idx) {
                        if (*is_block || *is_display) && !self.in_cell && self.cur_para_xml.is_empty() && kind == b'B' {
                            self.emit_display_math(tex);
                        } else {
                            self.emit_inline_math(tex);
                        }
                        return &rest[end_pos + 3..];
                    }
                }
            }
        }
        self.emit_text_with_highlights(&s[..prefix.len()]);
        rest
    }

    fn consume_wiki_token<'t>(
        &mut self,
        s: &'t str,
        prefix: &str,
        slots: &[WikiImgSlot],
    ) -> &'t str {
        let rest = &s[prefix.len()..];
        if let Some(end_pos) = rest.find("END") {
            let body = &rest[..end_pos];
            if body.starts_with('W') {
                if let Ok(idx) = body[1..].parse::<usize>() {
                    if let Some(slot) = slots.get(idx) {
                        self.emit_image(&slot.target, &slot.alt, slot.width_px);
                        return &rest[end_pos + 3..];
                    }
                }
            }
        }
        self.emit_text_with_highlights(&s[..prefix.len()]);
        rest
    }

    fn process_events(
        &mut self,
        events: &[Event<'_>],
        math_prefix: &str,
        math_slots: &[(bool, bool, String)],
        wiki_prefix: &str,
        wiki_imgs: &[WikiImgSlot],
    ) {
        for ev in events {
            match ev {
                Event::Start(tag) => match tag {
                    Tag::Heading { level, .. } => {
                        let st = match level {
                            HeadingLevel::H1 => "Heading1",
                            HeadingLevel::H2 => "Heading2",
                            HeadingLevel::H3 => "Heading3",
                            HeadingLevel::H4 => "Heading4",
                            HeadingLevel::H5 => "Heading5",
                            HeadingLevel::H6 => "Heading6",
                        };
                        self.begin_para(Some(st));
                    }
                    Tag::Paragraph => {
                        if !self.in_cell {
                            self.begin_para(None);
                        }
                    }
                    Tag::BlockQuote(_) => {
                        self.quote_depth += 1;
                    }
                    Tag::CodeBlock(kind) => {
                        self.end_para();
                        self.in_code_block = true;
                        self.code_buf.clear();
                        self.code_lang = match kind {
                            CodeBlockKind::Fenced(info) => {
                                info.split_whitespace().next().unwrap_or("").to_string()
                            }
                            CodeBlockKind::Indented => String::new(),
                        };
                    }
                    Tag::List(first_num) => {
                        self.end_para();
                        self.list_stack.push(first_num.is_some());
                    }
                    Tag::Item => {
                        self.begin_para(None);
                    }
                    Tag::Emphasis => self.run_style.italic = true,
                    Tag::Strong => self.run_style.bold = true,
                    Tag::Strikethrough => self.run_style.strike = true,
                    Tag::Link { dest_url, .. } => {
                        let url = dest_url.trim();
                        if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:") {
                            let rid = self.alloc_rid();
                            self.rels.push(RelItem {
                                id: rid.clone(),
                                rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink",
                                target: url.to_string(),
                                external: true,
                            });
                            self.run_style.link_rid = Some(rid);
                        }
                    }
                    Tag::Image { dest_url, .. } => {
                        self.in_image = Some((dest_url.to_string(), String::new()));
                    }
                    Tag::Table(aligns) => {
                        self.end_para();
                        self.in_table = true;
                        self.table_rows.clear();
                        self.table_aligns = aligns
                            .iter()
                            .map(|a| match a {
                                pulldown_cmark::Alignment::Center => "center",
                                pulldown_cmark::Alignment::Right => "right",
                                _ => "left",
                            })
                            .collect();
                    }
                    Tag::TableHead => {
                        self.in_table_head = true;
                        self.cur_row.clear();
                    }
                    Tag::TableRow => {
                        self.cur_row.clear();
                    }
                    Tag::TableCell => {
                        self.in_cell = true;
                        self.cur_cell_xml.clear();
                        self.cur_cell_text.clear();
                    }
                    _ => {}
                },
                Event::End(tag) => match tag {
                    TagEnd::Heading(_) | TagEnd::Paragraph => {
                        if !self.in_cell {
                            self.end_para();
                        }
                    }
                    TagEnd::BlockQuote(_) => {
                        self.end_para();
                        self.quote_depth = self.quote_depth.saturating_sub(1);
                    }
                    TagEnd::CodeBlock => {
                        self.in_code_block = false;
                        let lang = std::mem::take(&mut self.code_lang);
                        let code = std::mem::take(&mut self.code_buf);
                        self.emit_code_block(&lang, &code);
                    }
                    TagEnd::List(_) => {
                        self.end_para();
                        self.list_stack.pop();
                    }
                    TagEnd::Item => {
                        self.end_para();
                    }
                    TagEnd::Emphasis => self.run_style.italic = false,
                    TagEnd::Strong => self.run_style.bold = false,
                    TagEnd::Strikethrough => self.run_style.strike = false,
                    TagEnd::Link => self.run_style.link_rid = None,
                    TagEnd::Image => {
                        if let Some((url, alt)) = self.in_image.take() {
                            self.emit_image(&url, &alt, None);
                        }
                    }
                    TagEnd::TableCell => {
                        self.in_cell = false;
                        let col_idx = self.cur_row.len();
                        let align = self.table_aligns.get(col_idx).copied().unwrap_or("left");
                        self.cur_row.push(TableCellData {
                            xml: std::mem::take(&mut self.cur_cell_xml),
                            raw_text: std::mem::take(&mut self.cur_cell_text),
                            align,
                        });
                    }
                    TagEnd::TableHead => {
                        self.in_table_head = false;
                        if !self.cur_row.is_empty() {
                            let row = std::mem::take(&mut self.cur_row);
                            self.table_rows.push((true, row));
                        }
                    }
                    TagEnd::TableRow => {
                        if !self.cur_row.is_empty() {
                            let row = std::mem::take(&mut self.cur_row);
                            self.table_rows.push((self.in_table_head, row));
                        }
                    }
                    TagEnd::Table => {
                        self.in_table = false;
                        self.flush_table();
                    }
                    _ => {}
                },
                Event::Text(CowStr::Borrowed(s)) => {
                    if let Some((_, ref mut alt)) = self.in_image {
                        alt.push_str(s);
                    } else if self.in_code_block {
                        self.code_buf.push_str(s);
                    } else {
                        self.emit_text_expanding_tokens(s, math_prefix, math_slots, wiki_prefix, wiki_imgs);
                    }
                }
                Event::Text(s) => {
                    if let Some((_, ref mut alt)) = self.in_image {
                        alt.push_str(s);
                    } else if self.in_code_block {
                        self.code_buf.push_str(s);
                    } else {
                        self.emit_text_expanding_tokens(s, math_prefix, math_slots, wiki_prefix, wiki_imgs);
                    }
                }
                Event::Code(s) => {
                    if let Some((_, ref mut alt)) = self.in_image {
                        alt.push_str(s);
                    } else {
                        let mut st = self.run_style.clone();
                        st.code = true;
                        self.emit_text_run(s, &st);
                    }
                }
                Event::SoftBreak => {
                    if self.in_code_block {
                        self.code_buf.push('\n');
                    } else if self.in_image.is_none() {
                        let st = self.run_style.clone();
                        self.emit_text_run(" ", &st);
                    }
                }
                Event::HardBreak => {
                    if self.in_code_block {
                        self.code_buf.push('\n');
                    } else if self.in_image.is_none() {
                        self.emit_inline_xml("<w:r><w:br/></w:r>");
                    }
                }
                Event::Rule => {
                    self.end_para();
                    self.body_xml.push_str("<w:p><w:pPr><w:pBdr><w:bottom w:val=\"single\" w:sz=\"6\" w:space=\"4\" w:color=\"D8DEE6\"/></w:pBdr><w:spacing w:before=\"120\" w:after=\"120\"/></w:pPr></w:p>");
                }
                Event::TaskListMarker(checked) => {
                    let st = self.run_style.clone();
                    self.emit_text_run(if *checked { "☑ " } else { "☐ " }, &st);
                }
                Event::FootnoteReference(label) => {
                    let mut st = self.run_style.clone();
                    st.bold = false;
                    let snippet = format!(
                        "<w:r><w:rPr><w:vertAlign w:val=\"superscript\"/><w:color w:val=\"2F6FEB\"/><w:sz w:val=\"16\"/></w:rPr><w:t>[{}]</w:t></w:r>",
                        xml_escape(label)
                    );
                    let _ = st;
                    self.emit_inline_xml(&snippet);
                }
                _ => {}
            }
        }
        self.end_para();
    }

    fn finish(self) -> Vec<u8> {
        let mut zip = ZipBuilder::new();
        zip.add_file("[Content_Types].xml", CONTENT_TYPES_XML.as_bytes());
        zip.add_file("_rels/.rels", ROOT_RELS_XML.as_bytes());
        zip.add_file("word/styles.xml", STYLES_XML.as_bytes());
        zip.add_file("word/numbering.xml", NUMBERING_XML.as_bytes());

        // word/_rels/document.xml.rels
        let mut rels_xml = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
        );
        for r in &self.rels {
            if r.external {
                rels_xml.push_str(&format!(
                    "<Relationship Id=\"{}\" Type=\"{}\" Target=\"{}\" TargetMode=\"External\"/>",
                    r.id,
                    r.rel_type,
                    xml_escape(&r.target)
                ));
            } else {
                rels_xml.push_str(&format!(
                    "<Relationship Id=\"{}\" Type=\"{}\" Target=\"{}\"/>",
                    r.id,
                    r.rel_type,
                    xml_escape(&r.target)
                ));
            }
        }
        rels_xml.push_str("</Relationships>");
        zip.add_file("word/_rels/document.xml.rels", rels_xml.as_bytes());

        // word/document.xml
        let mut doc_xml = String::with_capacity(self.body_xml.len() + 512);
        doc_xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
        doc_xml.push_str("<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:m=\"http://schemas.openxmlformats.org/officeDocument/2006/math\" xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\">");
        doc_xml.push_str("<w:body>");
        if self.body_xml.is_empty() {
            doc_xml.push_str("<w:p/>");
        } else {
            doc_xml.push_str(&self.body_xml);
        }
        doc_xml.push_str("<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/><w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\" w:header=\"720\" w:footer=\"720\"/></w:sectPr>");
        doc_xml.push_str("</w:body></w:document>");
        zip.add_file("word/document.xml", doc_xml.as_bytes());

        for m in &self.media {
            zip.add_file(&m.path, &m.bytes);
        }
        zip.finish()
    }
}

// ============================================================================
// LaTeX -> Word OMML (<m:oMath>) Recursive-Descent Converter
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Cmd(String),
    LBrace,
    RBrace,
    Caret,
    Underscore,
    Amp,
    Newline, // \\
    Char(char),
}

fn tokenize_latex(input: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        match ch {
            '{' => { out.push(Tok::LBrace); i += 1; }
            '}' => { out.push(Tok::RBrace); i += 1; }
            '^' => { out.push(Tok::Caret); i += 1; }
            '_' => { out.push(Tok::Underscore); i += 1; }
            '&' => { out.push(Tok::Amp); i += 1; }
            '\\' => {
                i += 1;
                if i >= chars.len() {
                    break;
                }
                if chars[i] == '\\' {
                    out.push(Tok::Newline);
                    i += 1;
                } else if chars[i].is_ascii_alphabetic() {
                    let start = i;
                    while i < chars.len() && chars[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    let name: String = chars[start..i].iter().collect();
                    out.push(Tok::Cmd(name));
                } else {
                    let sym = chars[i];
                    i += 1;
                    match sym {
                        ',' | ';' | ':' | '!' | ' ' => out.push(Tok::Char(' ')),
                        '{' | '}' | '%' | '$' | '#' | '_' | '&' => out.push(Tok::Char(sym)),
                        '|' => out.push(Tok::Char('‖')),
                        _ => out.push(Tok::Char(sym)),
                    }
                }
            }
            '\r' | '\n' | '\t' => { i += 1; }
            _ => { out.push(Tok::Char(ch)); i += 1; }
        }
    }
    out
}

/// Convert a LaTeX math expression into WordprocessingML OMML inner XML.
pub fn latex_to_omml(tex: &str) -> String {
    let tokens = tokenize_latex(tex.trim());
    let mut pos = 0usize;
    let xml = parse_seq(&tokens, &mut pos, &[]);
    if xml.is_empty() {
        omml_run(tex.trim(), true)
    } else {
        xml
    }
}

fn omml_run(text: &str, normal: bool) -> String {
    if text.is_empty() {
        return String::new();
    }
    if normal {
        format!(
            "<m:r><m:rPr><m:nor/></m:rPr><w:rPr><w:rFonts w:ascii=\"Cambria Math\" w:hAnsi=\"Cambria Math\"/></w:rPr><m:t xml:space=\"preserve\">{}</m:t></m:r>",
            xml_escape(text)
        )
    } else {
        format!(
            "<m:r><w:rPr><w:rFonts w:ascii=\"Cambria Math\" w:hAnsi=\"Cambria Math\"/></w:rPr><m:t xml:space=\"preserve\">{}</m:t></m:r>",
            xml_escape(text)
        )
    }
}

fn omml_styled_run(text: &str, style: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    format!(
        "<m:r><m:rPr><m:sty m:val=\"{}\"/></m:rPr><w:rPr><w:rFonts w:ascii=\"Cambria Math\" w:hAnsi=\"Cambria Math\"/></w:rPr><m:t xml:space=\"preserve\">{}</m:t></m:r>",
        style,
        xml_escape(text)
    )
}

fn parse_group_plain(tokens: &[Tok], pos: &mut usize) -> String {
    skip_spaces(tokens, pos);
    if matches!(tokens.get(*pos), Some(Tok::LBrace)) {
        *pos += 1;
        let mut depth = 1usize;
        let mut out = String::new();
        while *pos < tokens.len() && depth > 0 {
            match &tokens[*pos] {
                Tok::LBrace => { depth += 1; *pos += 1; }
                Tok::RBrace => { depth -= 1; *pos += 1; }
                Tok::Char(c) => { out.push(*c); *pos += 1; }
                Tok::Cmd(n) => {
                    if let Some(sym) = latex_symbol(n) {
                        out.push_str(sym);
                    } else {
                        out.push_str(n);
                    }
                    *pos += 1;
                }
                _ => { *pos += 1; }
            }
        }
        out
    } else if let Some(Tok::Char(c)) = tokens.get(*pos) {
        *pos += 1;
        c.to_string()
    } else {
        String::new()
    }
}

fn skip_spaces(tokens: &[Tok], pos: &mut usize) {
    while matches!(tokens.get(*pos), Some(Tok::Char(' '))) {
        *pos += 1;
    }
}

fn parse_arg(tokens: &[Tok], pos: &mut usize) -> String {
    skip_spaces(tokens, pos);
    match tokens.get(*pos) {
        Some(Tok::LBrace) => {
            *pos += 1;
            let inner = parse_seq(tokens, pos, &["}"]);
            if matches!(tokens.get(*pos), Some(Tok::RBrace)) {
                *pos += 1;
            }
            inner
        }
        Some(_) => parse_atom(tokens, pos),
        None => String::new(),
    }
}

fn parse_bracket_opt(tokens: &[Tok], pos: &mut usize) -> Option<String> {
    skip_spaces(tokens, pos);
    if !matches!(tokens.get(*pos), Some(Tok::Char('['))) {
        return None;
    }
    *pos += 1;
    let mut sub = Vec::new();
    let mut depth = 0usize;
    while *pos < tokens.len() {
        match &tokens[*pos] {
            Tok::LBrace => { depth += 1; sub.push(tokens[*pos].clone()); *pos += 1; }
            Tok::RBrace => { depth = depth.saturating_sub(1); sub.push(tokens[*pos].clone()); *pos += 1; }
            Tok::Char(']') if depth == 0 => { *pos += 1; break; }
            t => { sub.push(t.clone()); *pos += 1; }
        }
    }
    let mut sp = 0usize;
    Some(parse_seq(&sub, &mut sp, &[]))
}

fn parse_seq(tokens: &[Tok], pos: &mut usize, stop_cmds: &[&str]) -> String {
    let mut out = String::new();
    while *pos < tokens.len() {
        match &tokens[*pos] {
            Tok::RBrace if stop_cmds.contains(&"}") => break,
            Tok::Amp if stop_cmds.contains(&"&") => break,
            Tok::Newline if stop_cmds.contains(&"\\\\") => break,
            Tok::Cmd(name) if stop_cmds.contains(&name.as_str()) => break,
            Tok::Char(' ') => { *pos += 1; }
            _ => {
                let before = *pos;
                let part = parse_scripted(tokens, pos);
                out.push_str(&part);
                if *pos == before {
                    *pos += 1;
                }
            }
        }
    }
    out
}

fn parse_scripted(tokens: &[Tok], pos: &mut usize) -> String {
    // Check for n-ary operators (\sum, \int, \prod, ...)
    if let Some(Tok::Cmd(name)) = tokens.get(*pos) {
        if let Some(op_char) = nary_symbol(name) {
            *pos += 1;
            let mut sub: Option<String> = None;
            let mut sup: Option<String> = None;
            loop {
                skip_spaces(tokens, pos);
                match tokens.get(*pos) {
                    Some(Tok::Cmd(c)) if c == "limits" || c == "nolimits" => { *pos += 1; }
                    Some(Tok::Underscore) if sub.is_none() => {
                        *pos += 1;
                        sub = Some(parse_arg(tokens, pos));
                    }
                    Some(Tok::Caret) if sup.is_none() => {
                        *pos += 1;
                        sup = Some(parse_arg(tokens, pos));
                    }
                    _ => break,
                }
            }
            let sub_hide = if sub.is_none() { "<m:subHide m:val=\"1\"/>" } else { "" };
            let sup_hide = if sup.is_none() { "<m:supHide m:val=\"1\"/>" } else { "" };
            let lim_loc = if op_char == "∫" || op_char == "∬" || op_char == "∭" || op_char == "∮" {
                "subSup"
            } else {
                "undOvr"
            };
            return format!(
                "<m:nary><m:naryPr><m:chr m:val=\"{}\"/><m:limLoc m:val=\"{}\"/>{}{}</m:naryPr><m:sub>{}</m:sub><m:sup>{}</m:sup><m:e>{}</m:e></m:nary>",
                xml_escape(op_char),
                lim_loc,
                sub_hide,
                sup_hide,
                sub.unwrap_or_default(),
                sup.unwrap_or_default(),
                omml_run("", false)
            );
        }
    }

    let base = parse_atom(tokens, pos);
    let mut sub: Option<String> = None;
    let mut sup: Option<String> = None;
    loop {
        skip_spaces(tokens, pos);
        match tokens.get(*pos) {
            Some(Tok::Underscore) if sub.is_none() => {
                *pos += 1;
                sub = Some(parse_arg(tokens, pos));
            }
            Some(Tok::Caret) if sup.is_none() => {
                *pos += 1;
                sup = Some(parse_arg(tokens, pos));
            }
            _ => break,
        }
    }
    match (sub, sup) {
        (Some(sb), Some(sp)) => format!(
            "<m:sSubSup><m:e>{}</m:e><m:sub>{}</m:sub><m:sup>{}</m:sup></m:sSubSup>",
            base, sb, sp
        ),
        (Some(sb), None) => format!("<m:sSub><m:e>{}</m:e><m:sub>{}</m:sub></m:sSub>", base, sb),
        (None, Some(sp)) => format!("<m:sSup><m:e>{}</m:e><m:sup>{}</m:sup></m:sSup>", base, sp),
        (None, None) => base,
    }
}

fn read_delimiter(tokens: &[Tok], pos: &mut usize) -> String {
    skip_spaces(tokens, pos);
    match tokens.get(*pos) {
        Some(Tok::Char('.')) => { *pos += 1; String::new() }
        Some(Tok::Char(c)) => { *pos += 1; c.to_string() }
        Some(Tok::Cmd(n)) => {
            *pos += 1;
            match n.as_str() {
                "langle" => "⟨".into(),
                "rangle" => "⟩".into(),
                "lfloor" => "⌊".into(),
                "rfloor" => "⌋".into(),
                "lceil" => "⌈".into(),
                "rceil" => "⌉".into(),
                "vert" => "|".into(),
                "Vert" => "‖".into(),
                "lbrace" => "{".into(),
                "rbrace" => "}".into(),
                _ => latex_symbol(n).unwrap_or("").to_string(),
            }
        }
        _ => String::new(),
    }
}

fn parse_atom(tokens: &[Tok], pos: &mut usize) -> String {
    skip_spaces(tokens, pos);
    let Some(tok) = tokens.get(*pos).cloned() else {
        return String::new();
    };
    match tok {
        Tok::LBrace => {
            *pos += 1;
            let inner = parse_seq(tokens, pos, &["}"]);
            if matches!(tokens.get(*pos), Some(Tok::RBrace)) {
                *pos += 1;
            }
            inner
        }
        Tok::RBrace | Tok::Amp | Tok::Newline | Tok::Caret | Tok::Underscore => {
            *pos += 1;
            String::new()
        }
        Tok::Char(c) => {
            *pos += 1;
            let mut s = c.to_string();
            // Coalesce consecutive digits into a single run
            if c.is_ascii_digit() {
                while let Some(Tok::Char(nc)) = tokens.get(*pos) {
                    if nc.is_ascii_digit() || *nc == '.' {
                        s.push(*nc);
                        *pos += 1;
                    } else {
                        break;
                    }
                }
                return omml_run(&s, false);
            }
            omml_run(&s, false)
        }
        Tok::Cmd(name) => {
            *pos += 1;
            match name.as_str() {
                "frac" | "dfrac" | "tfrac" | "cfrac" => {
                    let num = parse_arg(tokens, pos);
                    let den = parse_arg(tokens, pos);
                    format!("<m:f><m:num>{}</m:num><m:den>{}</m:den></m:f>", num, den)
                }
                "sqrt" => {
                    let deg = parse_bracket_opt(tokens, pos);
                    let body = parse_arg(tokens, pos);
                    match deg {
                        Some(d) => format!("<m:rad><m:deg>{}</m:deg><m:e>{}</m:e></m:rad>", d, body),
                        None => format!("<m:rad><m:radPr><m:degHide m:val=\"1\"/></m:radPr><m:deg/><m:e>{}</m:e></m:rad>", body),
                    }
                }
                "left" => {
                    let beg = read_delimiter(tokens, pos);
                    let inner = parse_seq(tokens, pos, &["right"]);
                    let end = if matches!(tokens.get(*pos), Some(Tok::Cmd(ref c)) if c == "right") {
                        *pos += 1;
                        read_delimiter(tokens, pos)
                    } else {
                        String::new()
                    };
                    format!(
                        "<m:d><m:dPr><m:begChr m:val=\"{}\"/><m:endChr m:val=\"{}\"/></m:dPr><m:e>{}</m:e></m:d>",
                        xml_escape(&beg),
                        xml_escape(&end),
                        inner
                    )
                }
                "hat" | "widehat" => omml_accent("̂", &parse_arg(tokens, pos)),
                "tilde" | "widetilde" => omml_accent("̃", &parse_arg(tokens, pos)),
                "vec" | "overrightarrow" => omml_accent("⃗", &parse_arg(tokens, pos)),
                "dot" => omml_accent("̇", &parse_arg(tokens, pos)),
                "ddot" => omml_accent("̈", &parse_arg(tokens, pos)),
                "bar" | "overline" => {
                    let e = parse_arg(tokens, pos);
                    format!("<m:bar><m:barPr><m:pos m:val=\"top\"/></m:barPr><m:e>{}</m:e></m:bar>", e)
                }
                "underline" => {
                    let e = parse_arg(tokens, pos);
                    format!("<m:bar><m:barPr><m:pos m:val=\"bot\"/></m:barPr><m:e>{}</m:e></m:bar>", e)
                }
                "text" | "textrm" | "mathrm" | "operatorname" | "mbox" => {
                    let plain = parse_group_plain(tokens, pos);
                    omml_run(&plain, true)
                }
                "mathbf" | "boldsymbol" | "bm" => {
                    let plain = parse_group_plain(tokens, pos);
                    omml_styled_run(&plain, "b")
                }
                "mathbb" => {
                    let plain = parse_group_plain(tokens, pos);
                    let mapped: String = plain.chars().map(blackboard_char).collect();
                    omml_run(&mapped, true)
                }
                "begin" => {
                    let env = parse_group_plain(tokens, pos);
                    parse_matrix_env(&env, tokens, pos)
                }
                "quad" => omml_run("  ", true),
                "qquad" => omml_run("    ", true),
                "displaystyle" | "textstyle" | "scriptstyle" | "limits" | "nolimits" | "big" | "Big" | "bigg" | "Bigg" | "bigl" | "bigr" | "Bigl" | "Bigr" => {
                    String::new()
                }
                _ => {
                    if let Some(sym) = latex_symbol(&name) {
                        omml_run(sym, false)
                    } else if is_math_func(&name) {
                        omml_run(&name, true)
                    } else {
                        omml_run(&format!("\\{}", name), true)
                    }
                }
            }
        }
    }
}

fn omml_accent(chr: &str, inner: &str) -> String {
    format!(
        "<m:acc><m:accPr><m:chr m:val=\"{}\"/></m:accPr><m:e>{}</m:e></m:acc>",
        xml_escape(chr),
        inner
    )
}

fn parse_matrix_env(env: &str, tokens: &[Tok], pos: &mut usize) -> String {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut cur_row: Vec<String> = Vec::new();
    while *pos < tokens.len() {
        if let Some(Tok::Cmd(c)) = tokens.get(*pos) {
            if c == "end" {
                *pos += 1;
                let _ = parse_group_plain(tokens, pos);
                break;
            }
        }
        let cell = parse_seq(tokens, pos, &["&", "\\\\", "end"]);
        cur_row.push(cell);
        match tokens.get(*pos) {
            Some(Tok::Amp) => { *pos += 1; }
            Some(Tok::Newline) => {
                *pos += 1;
                rows.push(std::mem::take(&mut cur_row));
            }
            Some(Tok::Cmd(c)) if c == "end" => {
                *pos += 1;
                let _ = parse_group_plain(tokens, pos);
                break;
            }
            _ => break,
        }
    }
    if !cur_row.is_empty() && !(cur_row.len() == 1 && cur_row[0].is_empty()) {
        rows.push(cur_row);
    }
    let mut m_xml = String::from("<m:m>");
    for row in &rows {
        m_xml.push_str("<m:mr>");
        for cell in row {
            m_xml.push_str("<m:e>");
            m_xml.push_str(cell);
            m_xml.push_str("</m:e>");
        }
        m_xml.push_str("</m:mr>");
    }
    m_xml.push_str("</m:m>");
    let (beg, end) = match env {
        "pmatrix" => ("(", ")"),
        "bmatrix" => ("[", "]"),
        "Bmatrix" => ("{", "}"),
        "vmatrix" => ("|", "|"),
        "Vmatrix" => ("‖", "‖"),
        "cases" => ("{", ""),
        _ => ("", ""),
    };
    if beg.is_empty() && end.is_empty() {
        m_xml
    } else {
        format!(
            "<m:d><m:dPr><m:begChr m:val=\"{}\"/><m:endChr m:val=\"{}\"/></m:dPr><m:e>{}</m:e></m:d>",
            xml_escape(beg),
            xml_escape(end),
            m_xml
        )
    }
}

fn blackboard_char(c: char) -> char {
    match c {
        'C' => 'ℂ',
        'E' => '𝔼',
        'H' => 'ℍ',
        'N' => 'ℕ',
        'P' => 'ℙ',
        'Q' => 'ℚ',
        'R' => 'ℝ',
        'Z' => 'ℤ',
        _ => c,
    }
}

fn nary_symbol(name: &str) -> Option<&'static str> {
    match name {
        "sum" => Some("∑"),
        "prod" => Some("∏"),
        "coprod" => Some("∐"),
        "int" => Some("∫"),
        "iint" => Some("∬"),
        "iiint" => Some("∭"),
        "oint" => Some("∮"),
        "bigcup" => Some("⋃"),
        "bigcap" => Some("⋂"),
        "bigoplus" => Some("⨁"),
        "bigotimes" => Some("⨂"),
        _ => None,
    }
}

fn is_math_func(name: &str) -> bool {
    matches!(
        name,
        "sin" | "cos" | "tan" | "cot" | "sec" | "csc"
            | "arcsin" | "arccos" | "arctan"
            | "sinh" | "cosh" | "tanh"
            | "log" | "ln" | "lg" | "exp"
            | "lim" | "limsup" | "liminf" | "sup" | "inf" | "max" | "min" | "arg"
            | "det" | "dim" | "gcd" | "hom" | "ker" | "deg" | "Pr" | "mod" | "bmod" | "pmod"
    )
}

fn latex_symbol(name: &str) -> Option<&'static str> {
    match name {
        // Greek lowercase
        "alpha" => Some("α"), "beta" => Some("β"), "gamma" => Some("γ"), "delta" => Some("δ"),
        "epsilon" => Some("ϵ"), "varepsilon" => Some("ε"), "zeta" => Some("ζ"), "eta" => Some("η"),
        "theta" => Some("θ"), "vartheta" => Some("ϑ"), "iota" => Some("ι"), "kappa" => Some("κ"),
        "lambda" => Some("λ"), "mu" => Some("μ"), "nu" => Some("ν"), "xi" => Some("ξ"),
        "pi" => Some("π"), "varpi" => Some("ϖ"), "rho" => Some("ρ"), "varrho" => Some("ϱ"),
        "sigma" => Some("σ"), "varsigma" => Some("ς"), "tau" => Some("τ"), "upsilon" => Some("υ"),
        "phi" => Some("ϕ"), "varphi" => Some("φ"), "chi" => Some("χ"), "psi" => Some("ψ"), "omega" => Some("ω"),
        // Greek uppercase
        "Gamma" => Some("Γ"), "Delta" => Some("Δ"), "Theta" => Some("Θ"), "Lambda" => Some("Λ"),
        "Xi" => Some("Ξ"), "Pi" => Some("Π"), "Sigma" => Some("Σ"), "Upsilon" => Some("Υ"),
        "Phi" => Some("Φ"), "Psi" => Some("Ψ"), "Omega" => Some("Ω"),
        // Operators & relations
        "pm" => Some("±"), "mp" => Some("∓"), "times" => Some("×"), "div" => Some("÷"),
        "cdot" => Some("·"), "ast" => Some("∗"), "star" => Some("⋆"), "circ" => Some("∘"),
        "bullet" => Some("•"), "oplus" => Some("⊕"), "otimes" => Some("⊗"),
        "le" | "leq" => Some("≤"), "ge" | "geq" => Some("≥"), "neq" | "ne" => Some("≠"),
        "approx" => Some("≈"), "equiv" => Some("≡"), "sim" => Some("∼"), "simeq" => Some("≃"),
        "cong" => Some("≅"), "propto" => Some("∝"), "ll" => Some("≪"), "gg" => Some("≫"),
        "infty" => Some("∞"), "partial" => Some("∂"), "nabla" => Some("∇"),
        "forall" => Some("∀"), "exists" => Some("∃"), "nexists" => Some("∄"),
        "in" => Some("∈"), "notin" => Some("∉"), "ni" => Some("∋"),
        "subset" => Some("⊂"), "subseteq" => Some("⊆"), "supset" => Some("⊃"), "supseteq" => Some("⊇"),
        "cup" => Some("∪"), "cap" => Some("∩"), "emptyset" | "varnothing" => Some("∅"),
        "setminus" => Some("∖"), "land" | "wedge" => Some("∧"), "lor" | "vee" => Some("∨"), "lnot" | "neg" => Some("¬"),
        "to" | "rightarrow" => Some("→"), "leftarrow" | "gets" => Some("←"),
        "leftrightarrow" => Some("↔"), "Rightarrow" | "implies" => Some("⇒"),
        "Leftarrow" => Some("⇐"), "Leftrightarrow" | "iff" => Some("⇔"),
        "mapsto" => Some("↦"), "uparrow" => Some("↑"), "downarrow" => Some("↓"),
        "ldots" | "dots" => Some("…"), "cdots" => Some("⋯"), "vdots" => Some("⋮"), "ddots" => Some("⋱"),
        "angle" => Some("∠"), "perp" => Some("⊥"), "parallel" => Some("∥"),
        "triangle" => Some("△"), "prime" => Some("′"), "hbar" => Some("ℏ"), "ell" => Some("ℓ"),
        "Re" => Some("ℜ"), "Im" => Some("ℑ"), "aleph" => Some("ℵ"),
        "therefore" => Some("∴"), "because" => Some("∵"), "mid" => Some("∣"),
        _ => None,
    }
}

// ============================================================================
// Image dimension sniffing (PNG / JPEG / GIF / BMP / WEBP)
// ============================================================================

fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    // PNG
    if bytes.len() >= 24 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return Some((w, h));
    }
    // GIF
    if bytes.len() >= 10 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        let w = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
        let h = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
        return Some((w, h));
    }
    // BMP
    if bytes.len() >= 26 && bytes.starts_with(b"BM") {
        let w = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]).unsigned_abs();
        let h = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]).unsigned_abs();
        return Some((w, h));
    }
    // JPEG SOF0/SOF2
    if bytes.len() >= 4 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
        let mut i = 2usize;
        while i + 9 < bytes.len() {
            if bytes[i] != 0xFF {
                i += 1;
                continue;
            }
            let marker = bytes[i + 1];
            i += 2;
            if marker == 0xD9 || marker == 0xDA {
                break;
            }
            if (0xC0..=0xC3).contains(&marker) || (0xC5..=0xC7).contains(&marker) || (0xC9..=0xCB).contains(&marker) {
                let h = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]) as u32;
                let w = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
                return Some((w, h));
            }
            if i + 2 > bytes.len() {
                break;
            }
            let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
            if seg_len < 2 {
                break;
            }
            i += seg_len;
        }
    }
    None
}

// ============================================================================
// Pure-Rust ZIP (STORED) Writer + CRC32
// ============================================================================

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320u32 & mask);
        }
    }
    !crc
}

struct ZipEntry {
    name: Vec<u8>,
    crc: u32,
    size: u32,
    offset: u32,
}

struct ZipBuilder {
    buf: Vec<u8>,
    entries: Vec<ZipEntry>,
}

impl ZipBuilder {
    fn new() -> Self {
        ZipBuilder {
            buf: Vec::with_capacity(16 * 1024),
            entries: Vec::new(),
        }
    }

    fn add_file(&mut self, name: &str, data: &[u8]) {
        let offset = self.buf.len() as u32;
        let name_bytes = name.as_bytes().to_vec();
        let crc = crc32(data);
        let size = data.len() as u32;

        // Local file header
        self.buf.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        self.buf.extend_from_slice(&20u16.to_le_bytes()); // version needed
        self.buf.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
        self.buf.extend_from_slice(&0u16.to_le_bytes()); // STORED
        self.buf.extend_from_slice(&0u16.to_le_bytes()); // mod time
        self.buf.extend_from_slice(&0x5421u16.to_le_bytes()); // mod date
        self.buf.extend_from_slice(&crc.to_le_bytes());
        self.buf.extend_from_slice(&size.to_le_bytes());
        self.buf.extend_from_slice(&size.to_le_bytes());
        self.buf.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        self.buf.extend_from_slice(&0u16.to_le_bytes()); // extra len
        self.buf.extend_from_slice(&name_bytes);
        self.buf.extend_from_slice(data);

        self.entries.push(ZipEntry {
            name: name_bytes,
            crc,
            size,
            offset,
        });
    }

    fn finish(mut self) -> Vec<u8> {
        let cd_offset = self.buf.len() as u32;
        for e in &self.entries {
            self.buf.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            self.buf.extend_from_slice(&20u16.to_le_bytes()); // version made by
            self.buf.extend_from_slice(&20u16.to_le_bytes()); // version needed
            self.buf.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8
            self.buf.extend_from_slice(&0u16.to_le_bytes()); // STORED
            self.buf.extend_from_slice(&0u16.to_le_bytes()); // mod time
            self.buf.extend_from_slice(&0x5421u16.to_le_bytes()); // mod date
            self.buf.extend_from_slice(&e.crc.to_le_bytes());
            self.buf.extend_from_slice(&e.size.to_le_bytes());
            self.buf.extend_from_slice(&e.size.to_le_bytes());
            self.buf.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
            self.buf.extend_from_slice(&0u16.to_le_bytes()); // extra
            self.buf.extend_from_slice(&0u16.to_le_bytes()); // comment
            self.buf.extend_from_slice(&0u16.to_le_bytes()); // disk start
            self.buf.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            self.buf.extend_from_slice(&0u32.to_le_bytes()); // external attrs
            self.buf.extend_from_slice(&e.offset.to_le_bytes());
            self.buf.extend_from_slice(&e.name);
        }
        let cd_size = (self.buf.len() as u32) - cd_offset;
        let count = self.entries.len() as u16;
        // EOCD
        self.buf.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        self.buf.extend_from_slice(&0u16.to_le_bytes());
        self.buf.extend_from_slice(&0u16.to_le_bytes());
        self.buf.extend_from_slice(&count.to_le_bytes());
        self.buf.extend_from_slice(&count.to_le_bytes());
        self.buf.extend_from_slice(&cd_size.to_le_bytes());
        self.buf.extend_from_slice(&cd_offset.to_le_bytes());
        self.buf.extend_from_slice(&0u16.to_le_bytes());
        self.buf
    }
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

// ============================================================================
// Static OOXML boilerplate
// ============================================================================

const CONTENT_TYPES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Default Extension="png" ContentType="image/png"/>
  <Default Extension="jpg" ContentType="image/jpeg"/>
  <Default Extension="jpeg" ContentType="image/jpeg"/>
  <Default Extension="gif" ContentType="image/gif"/>
  <Default Extension="bmp" ContentType="image/bmp"/>
  <Default Extension="webp" ContentType="image/webp"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
  <Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
  <Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/>
</Types>"#;

const ROOT_RELS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#;

const STYLES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:docDefaults>
    <w:rPrDefault>
      <w:rPr>
        <w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Microsoft YaHei" w:cs="Calibri"/>
        <w:color w:val="1F2328"/>
        <w:sz w:val="21"/>
        <w:szCs w:val="21"/>
      </w:rPr>
    </w:rPrDefault>
    <w:pPrDefault>
      <w:pPr>
        <w:spacing w:after="120" w:line="320" w:lineRule="auto"/>
      </w:pPr>
    </w:pPrDefault>
  </w:docDefaults>
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
    <w:name w:val="Normal"/>
  </w:style>
  <w:style w:type="paragraph" w:styleId="DocTitle">
    <w:name w:val="Title"/>
    <w:pPr><w:spacing w:before="0" w:after="220"/><w:pBdr><w:bottom w:val="single" w:sz="10" w:space="6" w:color="D8DEE6"/></w:pBdr></w:pPr>
    <w:rPr><w:b/><w:bCs/><w:color w:val="111827"/><w:sz w:val="40"/><w:szCs w:val="40"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading1">
    <w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/>
    <w:pPr><w:keepNext/><w:spacing w:before="300" w:after="140"/><w:outlineLvl w:val="0"/></w:pPr>
    <w:rPr><w:b/><w:bCs/><w:color w:val="111827"/><w:sz w:val="34"/><w:szCs w:val="34"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading2">
    <w:name w:val="heading 2"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/>
    <w:pPr><w:keepNext/><w:spacing w:before="260" w:after="120"/><w:pBdr><w:bottom w:val="single" w:sz="4" w:space="4" w:color="E5E7EB"/></w:pBdr><w:outlineLvl w:val="1"/></w:pPr>
    <w:rPr><w:b/><w:bCs/><w:color w:val="111827"/><w:sz w:val="28"/><w:szCs w:val="28"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading3">
    <w:name w:val="heading 3"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/>
    <w:pPr><w:keepNext/><w:spacing w:before="220" w:after="100"/><w:outlineLvl w:val="2"/></w:pPr>
    <w:rPr><w:b/><w:bCs/><w:color w:val="111827"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading4">
    <w:name w:val="heading 4"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/>
    <w:pPr><w:keepNext/><w:spacing w:before="180" w:after="80"/><w:outlineLvl w:val="3"/></w:pPr>
    <w:rPr><w:b/><w:bCs/><w:color w:val="1F2328"/><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading5">
    <w:name w:val="heading 5"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/>
    <w:pPr><w:keepNext/><w:spacing w:before="140" w:after="60"/><w:outlineLvl w:val="4"/></w:pPr>
    <w:rPr><w:b/><w:bCs/><w:color w:val="4B5563"/><w:sz w:val="21"/><w:szCs w:val="21"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading6">
    <w:name w:val="heading 6"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/>
    <w:pPr><w:keepNext/><w:spacing w:before="120" w:after="60"/><w:outlineLvl w:val="5"/></w:pPr>
    <w:rPr><w:b/><w:bCs/><w:color w:val="6B7280"/><w:sz w:val="20"/><w:szCs w:val="20"/></w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="CodeBlock">
    <w:name w:val="Code Block"/><w:basedOn w:val="Normal"/>
    <w:pPr>
      <w:spacing w:before="100" w:after="120" w:line="280" w:lineRule="auto"/>
      <w:shd w:val="clear" w:color="auto" w:fill="F6F8FA"/>
      <w:pBdr>
        <w:top w:val="single" w:sz="4" w:space="6" w:color="D8DEE6"/>
        <w:left w:val="single" w:sz="4" w:space="8" w:color="D8DEE6"/>
        <w:bottom w:val="single" w:sz="4" w:space="6" w:color="D8DEE6"/>
        <w:right w:val="single" w:sz="4" w:space="8" w:color="D8DEE6"/>
      </w:pBdr>
    </w:pPr>
    <w:rPr><w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:eastAsia="Microsoft YaHei" w:cs="Consolas"/><w:sz w:val="18"/></w:rPr>
  </w:style>
</w:styles>"#;

const NUMBERING_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:abstractNum w:abstractNumId="0">
    <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="420" w:hanging="240"/></w:pPr></w:lvl>
    <w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="◦"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="780" w:hanging="240"/></w:pPr></w:lvl>
    <w:lvl w:ilvl="2"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="▪"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="1140" w:hanging="240"/></w:pPr></w:lvl>
    <w:lvl w:ilvl="3"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="1500" w:hanging="240"/></w:pPr></w:lvl>
    <w:lvl w:ilvl="4"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="◦"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="1860" w:hanging="240"/></w:pPr></w:lvl>
  </w:abstractNum>
  <w:abstractNum w:abstractNumId="1">
    <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="420" w:hanging="260"/></w:pPr></w:lvl>
    <w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%2."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="780" w:hanging="260"/></w:pPr></w:lvl>
    <w:lvl w:ilvl="2"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%3."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="1140" w:hanging="260"/></w:pPr></w:lvl>
    <w:lvl w:ilvl="3"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%4."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="1500" w:hanging="260"/></w:pPr></w:lvl>
    <w:lvl w:ilvl="4"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%5."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="1860" w:hanging="260"/></w:pPr></w:lvl>
  </w:abstractNum>
  <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
  <w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>
</w:numbering>"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_zip_docx_with_omml_table_and_image() {
        let md = "# 标题一\n\n正文含 **粗体**、*斜体*、==高亮==、行内公式 $E = mc^2$ 与链接 [官网](https://example.com)。\n\n$$\n\\frac{\\int_0^1 x^2\\,dx}{\\sqrt{2}} = \\alpha + \\beta\n$$\n\n| A | B |\n|---|---|\n| 1 | < |\n| ^ | 2 |\n\n> [!NOTE]\n> 提示内容\n\n```rust\nfn main() {}\n```\n\n![[demo.png|200]]\n";
        // Minimal 1x1 valid PNG
        let tiny_png: Vec<u8> = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A,
            0, 0, 0, 13, b'I', b'H', b'D', b'R',
            0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0,
        ];
        let resolver = |src: &str| {
            if src == "demo.png" {
                Some((tiny_png.clone(), "image/png"))
            } else {
                None
            }
        };
        let bytes = to_docx(
            md,
            &DocxOptions {
                title: Some("测试文档".into()),
                show_title: true,
            },
            Some(&resolver),
        );
        // Valid ZIP magic header & EOCD
        assert!(bytes.starts_with(b"PK\x03\x04"));
        let as_lossy = String::from_utf8_lossy(&bytes);
        assert!(as_lossy.contains("word/document.xml"));
        assert!(as_lossy.contains("word/media/image1.png"));
        assert!(as_lossy.contains("<m:oMathPara>"));
        assert!(as_lossy.contains("<m:f>"));
        assert!(as_lossy.contains("<m:rad>"));
        assert!(as_lossy.contains("<m:nary>"));
        assert!(as_lossy.contains("α"));
        assert!(as_lossy.contains("gridSpan"));
        assert!(as_lossy.contains("vMerge"));
    }

    #[test]
    fn latex_to_omml_converts_matrix_and_blackboard() {
        let omml = latex_to_omml(r"\mathbf{x} \in \mathbb{R}^n, \begin{pmatrix} a & b \\ c & d \end{pmatrix}");
        assert!(omml.contains("ℝ"));
        assert!(omml.contains("<m:m>"));
        assert!(omml.contains("<m:sSup>"));
        assert!(omml.contains("<m:sty m:val=\"b\"/>"));
    }
}
