// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc.
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.
//! An EPUB's chapters as a flowing document: what a reading view draws as
//! text out of each XHTML part of the spine — headings, paragraphs, lists,
//! quotations and code blocks.
//!
//! [`read_book`] walks the spine, reads each part ([`super::read_resource`])
//! and maps what its `<body>` holds to [`Block`]s: `h1`–`h6` to a heading
//! paragraph, `p` (and a `div` that holds text of its own) to a paragraph,
//! `li` to a list paragraph, `blockquote` to what it holds, indented, and
//! `pre` to a monospaced paragraph. A page break of its own parts the
//! chapters, as Markdown's `<!-- pagebreak -->` is read.
//!
//! A part that is not well-formed XML is not an error: its text becomes a
//! paragraph of its own, so that one broken chapter does not stop the book
//! from being read. Pictures, tables, links and footnotes are not mapped.

use std::sync::Arc;

use ibis_doc_model::{
    Block, DocProperties, DocumentViewMode, Emu, FlowDocument, FlowParagraph, FlowRun, FlowRunKind, FlowRunStyle, FlowStyle, FlowStyles, ParaFormat,
    RunFormat, StyleKind, VerticalPosition, EMU_PER_POINT,
};
use roxmltree::Node;

use super::{Book, read_resource};
use crate::Error;

/// How far a quotation's paragraphs are indented from the margin.
const QUOTE_INDENT: Emu = 18 * EMU_PER_POINT;

/// The space after a chapter's, a quotation's and a code block's paragraph.
const BODY_SPACE_AFTER: Emu = 6 * EMU_PER_POINT;

/// The typeface of code: the one Word's own code styles have.
const CODE_FONT: &str = crate::markdown::CODE_FONT;

/// The deepest list level a list's definitions have (its indents are set for
/// levels 0 to 8).
const MAX_LIST_LEVEL: u32 = 8;

/// Read the book `book` (which [`super::parse`] read from `data`) as a
/// flowing document that is shown in the reading view: its chapters, in the
/// spine's order, a page break between them, and the book's title in its
/// properties.
///
/// A spine item that the archive does not have is an error (as a package
/// document that cannot be read is): a chapter that is not XHTML is not — see
/// the module's comment.
pub fn read_book(book: &Book, data: &[u8]) -> Result<FlowDocument, Error> {
    let mut builder = Builder::new();
    let mut body: Vec<Block> = Vec::new();
    for item in &book.spine {
        // A broken book's `<itemref>` names an id the manifest does not have.
        if item.href.is_empty() {
            continue;
        }
        let bytes = read_resource(data, &book.opf_dir, &item.href)?;
        let blocks = builder.chapter(&item.href, &bytes);
        if blocks.is_empty() {
            continue;
        }
        if !body.is_empty() {
            body.push(builder.page_break());
        }
        body.extend(blocks);
    }
    let styles = builder.styles;
    resolve(&mut body, &styles);

    let mut document = FlowDocument::default();
    document.properties = DocProperties {
        title: book.metadata.title.clone(),
        creator: book.metadata.creator.clone(),
        description: book.metadata.description.clone(),
        created: book.metadata.date.clone(),
        ..DocProperties::default()
    };
    document.styles = Arc::new(styles);
    document.view_mode = DocumentViewMode::Reading;
    document.body = body;
    Ok(document)
}

/// What the chapters of a book are built with: the styles they are resolved
/// against (the list definitions they add to), the ids given out, and the
/// bullet list every `<ul>` of the book shares.
struct Builder {
    styles: FlowStyles,
    next_id: u32,
    bullet_list: Option<u32>,
}

impl Builder {
    /// A builder with the default styles and no list yet.
    fn new() -> Self {
        Self { styles: FlowStyles::default(), next_id: 1, bullet_list: None }
    }

    /// An id for a new paragraph (unique in the document).
    fn id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// The bullet list the book's `<ul>`s are in (one list, so that the
    /// bullets are the same everywhere).
    fn bullet_list(&mut self) -> u32 {
        if let Some(id) = self.bullet_list {
            return id;
        }
        let (numbering, num_id) = self.styles.numbering.with_new_list(true);
        self.styles.numbering = numbering;
        self.bullet_list = Some(num_id);
        num_id
    }

    /// A numbered list of its own, so that each `<ol>` counts from 1.
    fn ordered_list(&mut self) -> u32 {
        let (numbering, num_id) = self.styles.numbering.with_new_list(false);
        self.styles.numbering = numbering;
        num_id
    }

    /// The blocks of the chapter `bytes`, which the package's manifest names
    /// as `part` (its name in the archive, for an error).
    fn chapter(&mut self, part: &str, bytes: &[u8]) -> Vec<Block> {
        let Ok(document) = super::container::xml_of(part, bytes) else {
            return self.plain_text(bytes);
        };
        let Some(body) = document.descendants().find(|node| node.is_element() && node.tag_name().name().eq_ignore_ascii_case("body")) else {
            return Vec::new();
        };
        let mut blocks = Vec::new();
        self.blocks_of(body, &mut blocks);
        blocks
    }

    /// The chapter `bytes` as text, for a part that is not XHTML: one
    /// paragraph, its lines as line breaks.
    fn plain_text(&mut self, bytes: &[u8]) -> Vec<Block> {
        let text = String::from_utf8_lossy(bytes);
        let mut paragraph = self.body_paragraph();
        for (index, line) in text.split('\n').enumerate() {
            let line = line.trim_end_matches('\r').trim();
            if index > 0 && !paragraph.runs.is_empty() {
                paragraph.runs.push(FlowRun::new(FlowRunKind::LineBreak, FlowRunStyle::default()));
            }
            if !line.is_empty() {
                paragraph.runs.push(FlowRun::new(FlowRunKind::Text(line.to_string()), FlowRunStyle::default()));
            }
        }
        if paragraph.runs.is_empty() {
            return Vec::new();
        }
        vec![Block::Paragraph(paragraph)]
    }

    /// The blocks `node` holds: its elements, one after another, and the text
    /// it holds itself (a paragraph of its own).
    fn blocks_of(&mut self, node: Node<'_, '_>, out: &mut Vec<Block>) {
        for child in node.children() {
            if child.is_text() {
                let text = child.text().unwrap_or_default();
                if text.trim().is_empty() {
                    continue;
                }
                let mut inline = Inline::new(false);
                inline.text(text);
                let block = self.paragraph_of(inline);
                out.push(block);
            } else if child.is_element() {
                self.block_of(child, out);
            }
        }
    }

    /// The blocks the element `node` is, by its name.
    fn block_of(&mut self, node: Node<'_, '_>, out: &mut Vec<Block>) {
        let tag = node.tag_name().name().to_ascii_lowercase();
        match tag.as_str() {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = tag.get(1..).and_then(|level| level.parse::<u8>().ok()).unwrap_or(1);
                let block = self.heading(node, level);
                out.push(block);
            }
            "p" => {
                let block = self.paragraph(node);
                out.push(block);
            }
            // A `div` that holds text is a paragraph; one that only wraps
            // other blocks is the blocks it holds.
            "div" => {
                if has_text(node) {
                    let block = self.paragraph(node);
                    out.push(block);
                } else {
                    self.blocks_of(node, out);
                }
            }
            "ul" => self.list(node, out, false),
            "ol" => self.list(node, out, true),
            "blockquote" => self.quote(node, out),
            "pre" => {
                let block = self.code(node);
                out.push(block);
            }
            // Not mapped (see the module's comment), and nothing a reader
            // would read as text.
            "table" | "img" | "svg" | "figure" | "script" | "style" | "head" | "nav" | "hr" => {}
            // A wrapper of blocks (`section`, `article`, `body`, ...): the
            // blocks it holds.
            _ => self.blocks_of(node, out),
        }
    }

    /// The heading paragraph of the element `node`, which is an `h` of
    /// `level`.
    fn heading(&mut self, node: Node<'_, '_>, level: u8) -> Block {
        let style = self.heading_style(level);
        let mut paragraph = FlowParagraph {
            id: self.id(),
            style: Some(style),
            direct: ParaFormat { keep_next: Some(true), keep_lines: Some(true), ..ParaFormat::default() },
            ..FlowParagraph::default()
        };
        let mut inline = Inline::new(false);
        inline.walk(node);
        paragraph.runs = inline.finish();
        Block::Paragraph(paragraph)
    }

    /// The paragraph of the element `node`, its text as it holds it.
    fn paragraph(&mut self, node: Node<'_, '_>) -> Block {
        let mut inline = Inline::new(false);
        inline.walk(node);
        self.paragraph_of(inline)
    }

    /// A body paragraph of the runs `inline` collected.
    fn paragraph_of(&mut self, inline: Inline) -> Block {
        let mut paragraph = self.body_paragraph();
        paragraph.runs = inline.finish();
        Block::Paragraph(paragraph)
    }

    /// An empty paragraph with the space after one of the body's.
    fn body_paragraph(&mut self) -> FlowParagraph {
        FlowParagraph { id: self.id(), direct: ParaFormat { after: Some(BODY_SPACE_AFTER), ..ParaFormat::default() }, ..FlowParagraph::default() }
    }

    /// The blocks of the quotation `node`, indented: the blocks it holds, or
    /// a paragraph of its text when it only holds text.
    fn quote(&mut self, node: Node<'_, '_>, out: &mut Vec<Block>) {
        let start = out.len();
        if node.children().any(|child| child.is_element() && is_block_element(child)) {
            self.blocks_of(node, out);
        } else {
            let block = self.paragraph(node);
            out.push(block);
        }
        for block in &mut out[start..] {
            if let Block::Paragraph(paragraph) = block {
                paragraph.direct.left = Some(QUOTE_INDENT);
            }
        }
    }

    /// The items of the list `node`, each a list paragraph of `num_id` at
    /// `level`, and the items of the lists nested in them.
    fn list_element(&mut self, node: Node<'_, '_>, out: &mut Vec<Block>, num_id: u32, level: u32) {
        for item in node.children().filter(|child| child.is_element() && child.tag_name().name().eq_ignore_ascii_case("li")) {
            let mut inline = Inline::new(true);
            inline.walk(item);
            let mut paragraph = FlowParagraph {
                id: self.id(),
                direct: ParaFormat { num_id: Some(num_id), level: Some(level), ..ParaFormat::default() },
                ..FlowParagraph::default()
            };
            paragraph.runs = inline.finish();
            out.push(Block::Paragraph(paragraph));

            for nested in item.children().filter(Node::is_element) {
                let tag = nested.tag_name().name().to_ascii_lowercase();
                if tag != "ul" && tag != "ol" {
                    continue;
                }
                let nested_id = if tag == "ol" { self.ordered_list() } else { self.bullet_list() };
                self.list_element(nested, out, nested_id, (level + 1).min(MAX_LIST_LEVEL));
            }
        }
    }

    /// The list `node` (a `ul` or an `ol`) as a list of its own, its items at
    /// the first level.
    fn list(&mut self, node: Node<'_, '_>, out: &mut Vec<Block>, ordered: bool) {
        let num_id = if ordered { self.ordered_list() } else { self.bullet_list() };
        self.list_element(node, out, num_id, 0);
    }

    /// The code block `node`: one monospaced paragraph, its lines as line
    /// breaks (as the source writes them).
    fn code(&mut self, node: Node<'_, '_>) -> Block {
        let format = RunFormat { font: Some(CODE_FONT.to_string()), h_ansi_font: Some(CODE_FONT.to_string()), ..RunFormat::default() };
        let mut paragraph = FlowParagraph {
            id: self.id(),
            direct: ParaFormat { after: Some(BODY_SPACE_AFTER), keep_lines: Some(true), ..ParaFormat::default() },
            ..FlowParagraph::default()
        };
        let text = raw_text(node);
        let mut lines = text.lines().collect::<Vec<_>>();
        while lines.first().is_some_and(|line| line.trim().is_empty()) {
            lines.remove(0);
        }
        while lines.last().is_some_and(|line| line.trim().is_empty()) {
            lines.pop();
        }
        for (index, line) in lines.iter().enumerate() {
            if index > 0 {
                paragraph.runs.push(FlowRun::new(FlowRunKind::LineBreak, format.style()));
            }
            let line = line.trim_end();
            if line.is_empty() {
                continue;
            }
            let mut run = FlowRun::new(FlowRunKind::Text(line.to_string()), format.style());
            run.format = format.clone();
            paragraph.runs.push(run);
        }
        Block::Paragraph(paragraph)
    }

    /// A page break of its own, between two chapters.
    fn page_break(&mut self) -> Block {
        let paragraph = FlowParagraph {
            id: self.id(),
            runs: vec![FlowRun::new(FlowRunKind::PageBreak, FlowRunStyle::default())],
            ..FlowParagraph::default()
        };
        Block::Paragraph(paragraph)
    }

    /// The id of the style of a heading of `level`, made when the document
    /// has none of that name yet: bold, larger than the body's text and
    /// spaced as Markdown's headings are.
    fn heading_style(&mut self, level: u8) -> String {
        let level = level.clamp(1, 6);
        let id = format!("Heading{level}");
        if self.styles.styles.contains_key(&id) {
            return id;
        }
        let (size, before, after) = heading_metrics(level);
        let style = FlowStyle {
            kind: StyleKind::Paragraph,
            name: format!("heading {level}"),
            based_on: self.styles.default_paragraph.clone(),
            next: self.styles.default_paragraph.clone(),
            para: ParaFormat {
                before: Some(before),
                after: Some(after),
                keep_next: Some(true),
                keep_lines: Some(true),
                ..ParaFormat::default()
            },
            run: RunFormat { bold: Some(true), size: Some(size), cs_size: Some(size), ..RunFormat::default() },
            auto_update: false,
            ui_priority: Some(9),
            quick: true,
            conditional: Vec::new(),
            num_id: None,
        };
        self.styles.styles.insert(id.clone(), style);
        id
    }
}

/// The size (hundredths of a point) of a heading's text and the space before
/// and after it, by level: the ones Markdown's headings have.
fn heading_metrics(level: u8) -> (u32, Emu, Emu) {
    let (size, before, after) = match level {
        1 => (2000, 14, 6),
        2 => (1600, 12, 6),
        3 => (1350, 10, 4),
        4 => (1200, 6, 4),
        5 => (1100, 6, 4),
        _ => (1050, 6, 4),
    };
    (size, before * EMU_PER_POINT, after * EMU_PER_POINT)
}

/// Resolve every paragraph against `styles` (as a reader does once the
/// document is built) and tidy its runs.
fn resolve(blocks: &mut [Block], styles: &FlowStyles) {
    for block in blocks.iter_mut() {
        match block {
            Block::Paragraph(paragraph) => {
                paragraph.resolve(styles);
                paragraph.normalize();
            }
            Block::Table(_) => {}
        }
    }
}

/// Whether the element `node` is a block of its own (what a quotation holds
/// as blocks rather than as text).
fn is_block_element(node: Node<'_, '_>) -> bool {
    matches!(
        node.tag_name().name().to_ascii_lowercase().as_str(),
        "p" | "div" | "ul" | "ol" | "blockquote" | "pre" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "section" | "article" | "table" | "figure"
    )
}

/// Whether the element `node` holds text of its own (not only elements).
fn has_text(node: Node<'_, '_>) -> bool {
    node.children().any(|child| child.is_text() && child.text().is_some_and(|text| !text.trim().is_empty()))
}

/// The text under `node` as it is written, each line's end kept: the text of
/// a code block.
fn raw_text(node: Node<'_, '_>) -> String {
    let mut text = String::new();
    for descendant in node.descendants() {
        if descendant.is_text() {
            text.push_str(descendant.text().unwrap_or_default());
        }
    }
    text
}

/// The runs a paragraph is made of, collected from an element's text: the
/// text with its whitespace as XHTML collapses it (a run of spaces is one
/// space, the ends of the paragraph's text are none), a `<br>` as a line
/// break, and bold, italic, code and superscript or subscript text with the
/// formatting its element asks for.
struct Inline {
    runs: Vec<FlowRun>,
    /// The formatting the text being collected has (from the elements it is
    /// in).
    format: RunFormat,
    /// A space is waiting for the next character (only one, wherever the
    /// source breaks its line).
    space: bool,
    /// Leave the nested lists of a list item out (they are paragraphs of
    /// their own).
    skip_lists: bool,
}

impl Inline {
    /// An empty paragraph's runs; `skip_lists` for a list item's.
    fn new(skip_lists: bool) -> Self {
        Self { runs: Vec::new(), format: RunFormat::default(), space: false, skip_lists }
    }

    /// Collect the text under `node`.
    fn walk(&mut self, node: Node<'_, '_>) {
        for child in node.children() {
            if child.is_text() {
                self.text(child.text().unwrap_or_default());
            } else if child.is_element() {
                self.element(child);
            }
        }
    }

    /// Collect the text of the element `node`, with the formatting its name
    /// asks for.
    fn element(&mut self, node: Node<'_, '_>) {
        let tag = node.tag_name().name().to_ascii_lowercase();
        if self.skip_lists && (tag == "ul" || tag == "ol") {
            return;
        }
        match tag.as_str() {
            "br" => self.line_break(),
            "b" | "strong" => {
                let format = RunFormat { bold: Some(true), ..self.format.clone() };
                self.with_format(node, format);
            }
            "i" | "em" => {
                let format = RunFormat { italic: Some(true), ..self.format.clone() };
                self.with_format(node, format);
            }
            "code" | "kbd" | "samp" | "tt" => {
                let format = RunFormat {
                    font: Some(CODE_FONT.to_string()),
                    h_ansi_font: Some(CODE_FONT.to_string()),
                    ..self.format.clone()
                };
                self.with_format(node, format);
            }
            "sup" => {
                let format = RunFormat { position: Some(VerticalPosition::Superscript), ..self.format.clone() };
                self.with_format(node, format);
            }
            "sub" => {
                let format = RunFormat { position: Some(VerticalPosition::Subscript), ..self.format.clone() };
                self.with_format(node, format);
            }
            // A link, a span and the rest: the text they hold, without
            // formatting of their own (links are not mapped).
            _ => self.walk(node),
        }
    }

    /// Collect the text under `node` with `format`.
    fn with_format(&mut self, node: Node<'_, '_>, format: RunFormat) {
        let saved = std::mem::replace(&mut self.format, format);
        self.walk(node);
        self.format = saved;
    }

    /// Collect a text node: its whitespace as XHTML collapses it.
    fn text(&mut self, text: &str) {
        let mut buffer = String::new();
        for character in text.chars() {
            if character.is_whitespace() {
                self.space = true;
                continue;
            }
            if self.space {
                // No space before the paragraph's first character.
                if !self.runs.is_empty() || !buffer.is_empty() {
                    buffer.push(' ');
                }
                self.space = false;
            }
            buffer.push(character);
        }
        if !buffer.is_empty() {
            self.push(FlowRunKind::Text(buffer));
        }
    }

    /// Collect a line break (`<br>`).
    fn line_break(&mut self) {
        self.space = false;
        self.push(FlowRunKind::LineBreak);
    }

    /// Add a run of `kind` in the formatting being collected.
    fn push(&mut self, kind: FlowRunKind) {
        let mut run = FlowRun::new(kind, self.format.style());
        run.format = self.format.clone();
        self.runs.push(run);
    }

    /// The runs collected, without the line breaks at their ends.
    fn finish(mut self) -> Vec<FlowRun> {
        while self.runs.last().is_some_and(|run| matches!(run.kind, FlowRunKind::LineBreak)) {
            self.runs.pop();
        }
        while self.runs.first().is_some_and(|run| matches!(run.kind, FlowRunKind::LineBreak)) {
            self.runs.remove(0);
        }
        self.runs
    }
}
