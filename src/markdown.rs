//! Markdown AST, stable UTF-16 text indexing, document search and peek cards.
//!
//! All searchable leaves own one text block. A span or search range is measured
//! in UTF-16 code units, never in UTF-8 bytes. Source ranges, in contrast, always
//! refer to byte offsets in the unmodified input.

use crate::state::{Anchor, CardSplit, DocKind};
use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, Options, Parser, Tag, TagEnd,
};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::OnceLock;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpanStyle {
    pub start_u16: usize,
    pub end_u16: usize,
    pub bold: bool,
    pub italic: bool,
    pub strikethrough: bool,
    pub underline: bool,
    pub code: bool,
    pub mark: bool,
    pub dim: bool,
    pub link_url: Option<String>,
    pub math_display: Option<bool>,
}

/// Alternate name for a styled run, useful to renderers.
pub type RichSpan = SpanStyle;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RichText {
    pub text: String,
    pub utf16_len: usize,
    pub spans: Vec<SpanStyle>,
    pub text_block_id: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl AlertKind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Note => "备注",
            Self::Tip => "提示",
            Self::Important => "重要",
            Self::Warning => "警告",
            Self::Caution => "注意",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_uppercase().as_str() {
            "NOTE" => Some(Self::Note),
            "TIP" => Some(Self::Tip),
            "IMPORTANT" => Some(Self::Important),
            "WARNING" => Some(Self::Warning),
            "CAUTION" => Some(Self::Caution),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColAlign {
    None,
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImageBlock {
    pub src: String,
    pub alt: String,
    pub title: String,
    pub width: Option<f32>,
    pub height: Option<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ListItem {
    pub number: Option<u64>,
    pub task_checked: Option<bool>,
    pub blocks: Vec<DocBlock>,
    pub source_range: Range<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DocBlock {
    Heading {
        level: u8,
        id: String,
        content: RichText,
        source_range: Range<usize>,
    },
    Paragraph {
        content: RichText,
        standalone_image: Option<ImageBlock>,
        source_range: Range<usize>,
    },
    CodeBlock {
        lang: String,
        code: String,
        utf16_len: usize,
        text_block_id: Option<usize>,
        source_range: Range<usize>,
    },
    BlockQuote {
        blocks: Vec<DocBlock>,
        source_range: Range<usize>,
    },
    Alert {
        kind: AlertKind,
        title: String,
        blocks: Vec<DocBlock>,
        source_range: Range<usize>,
    },
    List {
        ordered: bool,
        start: u64,
        is_task_list: bool,
        items: Vec<ListItem>,
        source_range: Range<usize>,
    },
    Table {
        alignments: Vec<ColAlign>,
        headers: Vec<RichText>,
        rows: Vec<Vec<RichText>>,
        source_range: Range<usize>,
    },
    ThematicBreak {
        source_range: Range<usize>,
    },
    Image(ImageBlock),
    PlainText {
        text: String,
        utf16_len: usize,
        mono: bool,
        text_block_id: Option<usize>,
        source_range: Range<usize>,
    },
}

impl DocBlock {
    pub fn source_range(&self) -> Option<&Range<usize>> {
        match self {
            Self::Heading { source_range, .. }
            | Self::Paragraph { source_range, .. }
            | Self::CodeBlock { source_range, .. }
            | Self::BlockQuote { source_range, .. }
            | Self::Alert { source_range, .. }
            | Self::List { source_range, .. }
            | Self::Table { source_range, .. }
            | Self::ThematicBreak { source_range }
            | Self::PlainText { source_range, .. } => Some(source_range),
            Self::Image(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutlineItem {
    pub id: String,
    pub text: String,
    pub level: u8,
    pub block_index: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedTextBlock {
    pub text: String,
    pub utf16_len: usize,
}

#[derive(Clone, Debug, Default)]
pub struct ParsedDoc {
    pub blocks: Vec<DocBlock>,
    pub outline: Vec<OutlineItem>,
    pub text_blocks: Vec<IndexedTextBlock>,
    /// JavaScript content.replace(/\s+/g, "").length, including Markdown syntax.
    pub char_count_no_ws: usize,
}

/// ECMAScript's \s set. Rust's char::is_whitespace also includes U+0085,
/// which JavaScript does not, and excludes the BOM, which JavaScript includes.
fn js_whitespace(c: char) -> bool {
    matches!(c, '\u{0009}'..='\u{000d}' | ' ' | '\u{00a0}' | '\u{1680}'
        | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}'
        | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

fn has_visible_text(s: &str) -> bool {
    s.chars().any(|c| !js_whitespace(c))
}

pub fn parse_document(
    content: &str,
    kind: DocKind,
    is_prose_plain: bool,
    render_html: bool,
) -> ParsedDoc {
    let mut parsed = ParsedDoc {
        char_count_no_ws: content
            .chars()
            .filter(|c| !js_whitespace(*c))
            .map(char::len_utf16)
            .sum(),
        ..ParsedDoc::default()
    };
    parsed.blocks = match kind {
        DocKind::Markdown => {
            let options = Options::ENABLE_TABLES
                | Options::ENABLE_TASKLISTS
                | Options::ENABLE_STRIKETHROUGH
                | Options::ENABLE_HEADING_ATTRIBUTES
                | Options::ENABLE_GFM
                | Options::ENABLE_MATH;
            let mut reader = DocReader {
                events: Parser::new_ext(content, options)
                    .into_offset_iter()
                    .collect(),
                pos: 0,
                render_html,
                slugger: Slugger::default(),
            };
            reader.blocks(None, false, &mut None, 0).0
        }
        DocKind::Text => plain_blocks(content, is_prose_plain),
    };
    for (top, block) in parsed.blocks.iter_mut().enumerate() {
        index_block(block, top, &mut parsed.text_blocks, &mut parsed.outline);
    }
    parsed
}

fn plain_blocks(content: &str, prose: bool) -> Vec<DocBlock> {
    if content.is_empty() {
        return Vec::new();
    }
    let make = |range: Range<usize>| {
        let text = content[range.clone()].to_string();
        DocBlock::PlainText {
            utf16_len: text.encode_utf16().count(),
            text,
            mono: !prose,
            text_block_id: None,
            source_range: range,
        }
    };
    if !prose {
        return vec![make(0..content.len())];
    }
    let mut blocks = Vec::new();
    let mut offset = 0;
    let mut start = None;
    let mut end = 0;
    for line in content.split_inclusive('\n') {
        let line_end = offset + line.len();
        let body = line.trim_end_matches(['\r', '\n']);
        if !has_visible_text(body) {
            if let Some(begin) = start.take() {
                blocks.push(make(begin..end));
            }
        } else {
            start.get_or_insert(offset);
            end = offset + body.len();
        }
        offset = line_end;
    }
    if let Some(begin) = start {
        blocks.push(make(begin..end));
    }
    blocks
}

fn index_rich(rich: &mut RichText, text_blocks: &mut Vec<IndexedTextBlock>) {
    rich.utf16_len = rich.text.encode_utf16().count();
    rich.text_block_id = index_text(&rich.text, rich.utf16_len, text_blocks);
}

fn index_text(
    text: &str,
    utf16_len: usize,
    text_blocks: &mut Vec<IndexedTextBlock>,
) -> Option<usize> {
    if !has_visible_text(text) {
        return None;
    }
    let id = text_blocks.len();
    text_blocks.push(IndexedTextBlock {
        text: text.to_owned(),
        utf16_len,
    });
    Some(id)
}

fn index_block(
    block: &mut DocBlock,
    top: usize,
    text_blocks: &mut Vec<IndexedTextBlock>,
    outline: &mut Vec<OutlineItem>,
) {
    match block {
        DocBlock::Heading {
            level, id, content, ..
        } => {
            index_rich(content, text_blocks);
            outline.push(OutlineItem {
                id: id.clone(),
                text: content.text.trim_matches(js_whitespace).to_owned(),
                level: *level,
                block_index: top,
            });
        }
        DocBlock::Paragraph { content, .. } => index_rich(content, text_blocks),
        DocBlock::CodeBlock {
            code,
            utf16_len,
            text_block_id,
            ..
        } => {
            *utf16_len = code.encode_utf16().count();
            *text_block_id = index_text(code, *utf16_len, text_blocks);
        }
        DocBlock::PlainText {
            text,
            utf16_len,
            text_block_id,
            ..
        } => {
            *utf16_len = text.encode_utf16().count();
            *text_block_id = index_text(text, *utf16_len, text_blocks);
        }
        DocBlock::BlockQuote { blocks, .. } | DocBlock::Alert { blocks, .. } => {
            for child in blocks {
                index_block(child, top, text_blocks, outline);
            }
        }
        DocBlock::List { items, .. } => {
            for item in items {
                for child in &mut item.blocks {
                    index_block(child, top, text_blocks, outline);
                }
            }
        }
        DocBlock::Table { headers, rows, .. } => {
            for cell in headers.iter_mut().chain(rows.iter_mut().flatten()) {
                index_rich(cell, text_blocks);
            }
        }
        DocBlock::ThematicBreak { .. } | DocBlock::Image(_) => {}
    }
}

struct DocReader<'a> {
    events: Vec<(Event<'a>, Range<usize>)>,
    pos: usize,
    render_html: bool,
    slugger: Slugger,
}

impl<'a> DocReader<'a> {
    fn next(&mut self) -> Option<(Event<'a>, Range<usize>)> {
        let event = self.events.get(self.pos)?.clone();
        self.pos += 1;
        Some(event)
    }

    fn blocks(
        &mut self,
        stop: Option<TagEnd>,
        dim: bool,
        task_checked: &mut Option<bool>,
        depth: usize,
    ) -> (Vec<DocBlock>, usize) {
        // Bound recursion even for deliberately hostile, deeply nested input.
        if depth >= 128 {
            return self.flatten_container(stop, dim, task_checked);
        }
        let mut out = Vec::new();
        let mut end = 0;
        while let Some((event, range)) = self.events.get(self.pos).cloned() {
            if matches!(event, Event::End(tag) if Some(tag) == stop) {
                self.pos += 1;
                return (out, range.end);
            }
            match event {
                Event::Start(Tag::Paragraph) => {
                    self.pos += 1;
                    let (flow, finish) = self.inlines(Some(TagEnd::Paragraph), dim, task_checked);
                    end = range.end.max(finish);
                    out.extend(flow.into_blocks(range.start..end));
                }
                Event::Start(Tag::Heading { level, id, .. }) => {
                    self.pos += 1;
                    let (flow, finish) =
                        self.inlines(Some(TagEnd::Heading(level)), dim, task_checked);
                    end = range.end.max(finish);
                    let content = flow.into_rich();
                    let id = self.slugger.unique(id.as_deref(), &content.text);
                    out.push(DocBlock::Heading {
                        level: level as u8,
                        id,
                        content,
                        source_range: range.start..end,
                    });
                }
                Event::Start(Tag::CodeBlock(kind)) => {
                    self.pos += 1;
                    let lang = match kind {
                        CodeBlockKind::Fenced(info) => {
                            info.split_whitespace().next().unwrap_or("").to_owned()
                        }
                        CodeBlockKind::Indented => String::new(),
                    };
                    let mut code = String::new();
                    end = range.end;
                    while let Some((part, r)) = self.next() {
                        end = end.max(r.end);
                        match part {
                            Event::End(TagEnd::CodeBlock) => break,
                            Event::Text(s)
                            | Event::Code(s)
                            | Event::Html(s)
                            | Event::InlineHtml(s) => code.push_str(&s),
                            Event::SoftBreak | Event::HardBreak => code.push('\n'),
                            _ => {}
                        }
                    }
                    out.push(DocBlock::CodeBlock {
                        lang,
                        utf16_len: code.encode_utf16().count(),
                        code,
                        text_block_id: None,
                        source_range: range.start..end,
                    });
                }
                Event::Start(Tag::BlockQuote(quote_kind)) => {
                    self.pos += 1;
                    let (mut children, finish) = self.blocks(
                        Some(TagEnd::BlockQuote(quote_kind)),
                        true,
                        &mut None,
                        depth + 1,
                    );
                    end = range.end.max(finish);
                    let kind = quote_kind
                        .map(|kind| match kind {
                            BlockQuoteKind::Note => AlertKind::Note,
                            BlockQuoteKind::Tip => AlertKind::Tip,
                            BlockQuoteKind::Important => AlertKind::Important,
                            BlockQuoteKind::Warning => AlertKind::Warning,
                            BlockQuoteKind::Caution => AlertKind::Caution,
                        })
                        .or_else(|| strip_alert_marker(&mut children));
                    if let Some(kind) = kind {
                        out.push(DocBlock::Alert {
                            kind,
                            title: kind.title().to_owned(),
                            blocks: children,
                            source_range: range.start..end,
                        });
                    } else {
                        out.push(DocBlock::BlockQuote {
                            blocks: children,
                            source_range: range.start..end,
                        });
                    }
                }
                Event::Start(Tag::List(start_number)) => {
                    self.pos += 1;
                    let ordered = start_number.is_some();
                    let start = start_number.unwrap_or(1);
                    let mut items = Vec::new();
                    end = range.end;
                    while let Some((part, r)) = self.events.get(self.pos).cloned() {
                        match part {
                            Event::End(TagEnd::List(_)) => {
                                self.pos += 1;
                                end = end.max(r.end);
                                break;
                            }
                            Event::Start(Tag::Item) => {
                                self.pos += 1;
                                let mut checked = None;
                                let (mut blocks, finish) =
                                    self.blocks(Some(TagEnd::Item), dim, &mut checked, depth + 1);
                                if checked == Some(true) {
                                    for block in &mut blocks {
                                        dim_block(block);
                                    }
                                }
                                let item_end = r.end.max(finish);
                                end = end.max(item_end);
                                items.push(ListItem {
                                    number: if ordered {
                                        Some(start.saturating_add(items.len() as u64))
                                    } else {
                                        None
                                    },
                                    task_checked: checked,
                                    blocks,
                                    source_range: r.start..item_end,
                                });
                            }
                            _ => {
                                self.pos += 1;
                                end = end.max(r.end);
                            }
                        }
                    }
                    let is_task_list = items.iter().any(|item| item.task_checked.is_some());
                    out.push(DocBlock::List {
                        ordered,
                        start,
                        is_task_list,
                        items,
                        source_range: range.start..end,
                    });
                }
                Event::Start(Tag::Table(alignments)) => {
                    self.pos += 1;
                    let (headers, rows, finish) = self.table(dim);
                    end = range.end.max(finish);
                    let alignments = alignments
                        .into_iter()
                        .map(|a| match a {
                            Alignment::None => ColAlign::None,
                            Alignment::Left => ColAlign::Left,
                            Alignment::Center => ColAlign::Center,
                            Alignment::Right => ColAlign::Right,
                        })
                        .collect();
                    out.push(DocBlock::Table {
                        alignments,
                        headers,
                        rows,
                        source_range: range.start..end,
                    });
                }
                Event::Start(Tag::HtmlBlock) => {
                    self.pos += 1;
                    let mut flow = Flow::new(dim);
                    end = range.end;
                    while let Some((part, r)) = self.next() {
                        end = end.max(r.end);
                        if part == Event::End(TagEnd::HtmlBlock) {
                            break;
                        }
                        if self.render_html {
                            match part {
                                Event::Html(html) | Event::InlineHtml(html) => flow.html(&html),
                                Event::Text(text) => flow.text(&text, false),
                                _ => {}
                            }
                        }
                    }
                    out.extend(flow.into_blocks(range.start..end));
                }
                Event::Rule => {
                    self.pos += 1;
                    end = range.end;
                    out.push(DocBlock::ThematicBreak {
                        source_range: range,
                    });
                }
                Event::TaskListMarker(checked) => {
                    self.pos += 1;
                    *task_checked = Some(checked);
                    end = range.end;
                }
                _ if inline_event(&event) => {
                    let (flow, finish) = self.inlines(None, dim, task_checked);
                    end = range.end.max(finish);
                    out.extend(flow.into_blocks(range.start..end));
                }
                _ => {
                    self.pos += 1;
                    end = end.max(range.end);
                }
            }
        }
        (out, end)
    }

    fn flatten_container(
        &mut self,
        stop: Option<TagEnd>,
        dim: bool,
        checked: &mut Option<bool>,
    ) -> (Vec<DocBlock>, usize) {
        let start = self.events.get(self.pos).map_or(0, |(_, r)| r.start);
        let mut end = start;
        let mut nested = 0usize;
        let mut flow = Flow::new(dim);
        while let Some((part, r)) = self.next() {
            end = end.max(r.end);
            match part {
                Event::End(tag) if nested == 0 && Some(tag) == stop => break,
                Event::Start(_) => {
                    nested += 1;
                }
                Event::End(_) => {
                    nested = nested.saturating_sub(1);
                    flow.newline();
                }
                Event::Text(text) => flow.text(&text, false),
                Event::Code(text) => flow.text(&text, true),
                Event::SoftBreak | Event::HardBreak => flow.text("\n", false),
                Event::TaskListMarker(value) => {
                    *checked = Some(value);
                }
                Event::Html(html) | Event::InlineHtml(html) if self.render_html => flow.html(&html),
                _ => {}
            }
        }
        (flow.into_blocks(start..end), end)
    }

    fn inlines(
        &mut self,
        stop: Option<TagEnd>,
        dim: bool,
        checked: &mut Option<bool>,
    ) -> (Flow, usize) {
        let mut flow = Flow::new(dim);
        let mut end = 0;
        while let Some((part, range)) = self.events.get(self.pos).cloned() {
            if matches!(part, Event::End(tag) if Some(tag) == stop) {
                self.pos += 1;
                return (flow, end.max(range.end));
            }
            if !inline_event(&part) {
                break;
            }
            self.pos += 1;
            end = end.max(range.end);
            match part {
                Event::Text(text) => flow.text(&text, false),
                Event::Code(text) => flow.text(&text, true),
                Event::SoftBreak | Event::HardBreak => flow.text("\n", false),
                Event::TaskListMarker(value) => {
                    *checked = Some(value);
                }
                Event::Start(Tag::Strong) => flow.push(
                    FrameKey::Markdown(TagEnd::Strong),
                    Style {
                        bold: true,
                        ..Style::default()
                    },
                ),
                Event::Start(Tag::Emphasis) => flow.push(
                    FrameKey::Markdown(TagEnd::Emphasis),
                    Style {
                        italic: true,
                        ..Style::default()
                    },
                ),
                Event::Start(Tag::Strikethrough) => flow.push(
                    FrameKey::Markdown(TagEnd::Strikethrough),
                    Style {
                        strikethrough: true,
                        ..Style::default()
                    },
                ),
                Event::Start(Tag::Link { dest_url, .. }) => flow.push(
                    FrameKey::Markdown(TagEnd::Link),
                    Style {
                        underline: true,
                        link_url: Some(dest_url.to_string()),
                        ..Style::default()
                    },
                ),
                Event::Start(Tag::Image {
                    dest_url, title, ..
                }) => {
                    let mut image = ImageBlock {
                        src: dest_url.to_string(),
                        alt: String::new(),
                        title: title.to_string(),
                        width: None,
                        height: None,
                    };
                    let mut nesting = 1usize;
                    while let Some((alt_event, r)) = self.next() {
                        end = end.max(r.end);
                        match alt_event {
                            Event::Start(Tag::Image { .. }) => {
                                nesting += 1;
                            }
                            Event::End(TagEnd::Image) => {
                                nesting -= 1;
                                if nesting == 0 {
                                    break;
                                }
                            }
                            Event::Text(text) | Event::Code(text) => image.alt.push_str(&text),
                            Event::SoftBreak | Event::HardBreak => image.alt.push('\n'),
                            Event::Html(html) | Event::InlineHtml(html) if self.render_html => {
                                let mut alt_flow = Flow::new(false);
                                alt_flow.html(&html);
                                image.alt.push_str(&alt_flow.into_rich().text);
                            }
                            _ => {}
                        }
                    }
                    flow.image(image);
                }
                Event::End(tag) => flow.pop(&FrameKey::Markdown(tag)),
                Event::Html(html) | Event::InlineHtml(html) if self.render_html => flow.html(&html),
                Event::InlineMath(text) => flow.math(&text, false),
                Event::DisplayMath(text) => flow.math(&text, true),
                Event::FootnoteReference(text) => flow.text(&text, false),
                _ => {}
            }
        }
        (flow, end)
    }

    fn table(&mut self, dim: bool) -> (Vec<RichText>, Vec<Vec<RichText>>, usize) {
        let mut headers = Vec::new();
        let mut rows = Vec::new();
        let mut row = Vec::new();
        let mut in_head = false;
        let mut end = 0;
        while let Some((part, range)) = self.next() {
            end = end.max(range.end);
            match part {
                Event::End(TagEnd::Table) => break,
                Event::Start(Tag::TableHead) => {
                    in_head = true;
                }
                Event::End(TagEnd::TableHead) => {
                    in_head = false;
                }
                Event::Start(Tag::TableRow) => {
                    row.clear();
                }
                Event::End(TagEnd::TableRow) => {
                    rows.push(std::mem::take(&mut row));
                }
                Event::Start(Tag::TableCell) => {
                    let (flow, finish) = self.inlines(Some(TagEnd::TableCell), dim, &mut None);
                    end = end.max(finish);
                    if in_head {
                        headers.push(flow.into_rich());
                    } else {
                        row.push(flow.into_rich());
                    }
                }
                _ => {}
            }
        }
        (headers, rows, end)
    }
}

fn inline_event(event: &Event<'_>) -> bool {
    match event {
        Event::Start(tag) => matches!(
            tag,
            Tag::Emphasis
                | Tag::Strong
                | Tag::Strikethrough
                | Tag::Link { .. }
                | Tag::Image { .. }
                | Tag::Subscript
                | Tag::Superscript
        ),
        Event::End(tag) => matches!(
            tag,
            TagEnd::Emphasis
                | TagEnd::Strong
                | TagEnd::Strikethrough
                | TagEnd::Link
                | TagEnd::Image
                | TagEnd::Subscript
                | TagEnd::Superscript
        ),
        Event::Rule => false,
        _ => true,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Style {
    bold: bool,
    italic: bool,
    strikethrough: bool,
    underline: bool,
    code: bool,
    mark: bool,
    dim: bool,
    link_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum FrameKey {
    Markdown(TagEnd),
    Html(String),
}

enum InlinePart {
    Text(RichText),
    Image(ImageBlock),
    Rule,
}

struct Flow {
    current: RichText,
    parts: Vec<InlinePart>,
    frames: Vec<(FrameKey, Style)>,
    dim: bool,
    in_comment: bool,
}

impl Flow {
    fn new(dim: bool) -> Self {
        Self {
            current: RichText::default(),
            parts: Vec::new(),
            frames: Vec::new(),
            dim,
            in_comment: false,
        }
    }

    fn push(&mut self, key: FrameKey, style: Style) {
        self.frames.push((key, style));
    }

    fn pop(&mut self, key: &FrameKey) {
        if let Some(index) = self
            .frames
            .iter()
            .rposition(|(candidate, _)| candidate == key)
        {
            self.frames.remove(index);
        }
    }

    fn text(&mut self, text: &str, code: bool) {
        if text.is_empty() {
            return;
        }
        let mut style = Style {
            code,
            dim: self.dim,
            ..Style::default()
        };
        for (_, frame) in &self.frames {
            style.bold |= frame.bold;
            style.italic |= frame.italic;
            style.strikethrough |= frame.strikethrough;
            style.underline |= frame.underline;
            style.code |= frame.code;
            style.mark |= frame.mark;
            style.dim |= frame.dim;
            if frame.link_url.is_some() {
                style.link_url = frame.link_url.clone();
            }
        }
        let start = self.current.utf16_len;
        self.current.text.push_str(text);
        self.current.utf16_len += text.encode_utf16().count();
        let span = SpanStyle {
            start_u16: start,
            end_u16: self.current.utf16_len,
            bold: style.bold,
            italic: style.italic,
            strikethrough: style.strikethrough,
            underline: style.underline,
            code: style.code,
            mark: style.mark,
            dim: style.dim,
            link_url: style.link_url,
            math_display: None,
        };
        if let Some(last) = self.current.spans.last_mut() {
            if last.end_u16 == span.start_u16 && same_style(last, &span) {
                last.end_u16 = span.end_u16;
                return;
            }
        }
        self.current.spans.push(span);
    }

    fn math(&mut self, text: &str, display: bool) {
        if display {
            self.flush();
        }
        let start_u16 = self.current.utf16_len;
        self.current.text.push_str(text);
        self.current.utf16_len += text.encode_utf16().count();
        self.current.spans.push(SpanStyle {
            start_u16,
            end_u16: self.current.utf16_len,
            math_display: Some(display),
            dim: self.dim,
            ..SpanStyle::default()
        });
        if display {
            self.flush();
        }
    }

    fn newline(&mut self) {
        if !self.current.text.is_empty() && !self.current.text.ends_with('\n') {
            self.text("\n", false);
        }
    }

    fn flush(&mut self) {
        if !self.current.text.is_empty() {
            self.parts
                .push(InlinePart::Text(std::mem::take(&mut self.current)));
        }
    }

    fn image(&mut self, image: ImageBlock) {
        self.flush();
        self.parts.push(InlinePart::Image(image));
    }

    fn html(&mut self, html: &str) {
        let mut at = 0;
        while at < html.len() {
            if self.in_comment {
                if let Some(end) = html[at..].find("-->") {
                    at += end + 3;
                    self.in_comment = false;
                } else {
                    return;
                }
                continue;
            }
            if html[at..].starts_with("<!--") {
                self.in_comment = true;
                at += 4;
                continue;
            }
            if html.as_bytes()[at] == b'<' {
                if let Some(end) = html_tag_end(html, at) {
                    if let Some(tag) = HtmlTag::parse(&html[at + 1..end]) {
                        self.html_tag(tag);
                    } else if !html[at + 1..end].starts_with(['!', '?']) {
                        // Not a tag: preserve a literal comparison/expression.
                        self.text(&decode_entities(&html[at..=end]), false);
                    }
                    at = end + 1;
                    continue;
                }
                self.text("<", false);
                at += 1;
                continue;
            }
            let finish = html[at..]
                .find('<')
                .map_or(html.len(), |relative| at + relative);
            self.text(&decode_entities(&html[at..finish]), false);
            at = finish;
        }
    }

    fn html_tag(&mut self, tag: HtmlTag) {
        let block = matches!(
            tag.name.as_str(),
            "p" | "div"
                | "section"
                | "article"
                | "header"
                | "footer"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "li"
                | "tr"
                | "pre"
                | "blockquote"
        );
        if block {
            self.flush();
        }
        if tag.closing {
            self.pop(&FrameKey::Html(tag.name));
            return;
        }
        let style = match tag.name.as_str() {
            "br" => {
                self.text("\n", false);
                return;
            }
            "hr" => {
                self.flush();
                self.parts.push(InlinePart::Rule);
                return;
            }
            "img" => {
                self.image(ImageBlock {
                    src: tag.attr("src").unwrap_or("").to_owned(),
                    alt: tag.attr("alt").unwrap_or("").to_owned(),
                    title: tag.attr("title").unwrap_or("").to_owned(),
                    width: tag.attr("width").and_then(html_dimension),
                    height: tag.attr("height").and_then(html_dimension),
                });
                return;
            }
            "b" | "strong" => Style {
                bold: true,
                ..Style::default()
            },
            "i" | "em" => Style {
                italic: true,
                ..Style::default()
            },
            "del" | "s" | "strike" => Style {
                strikethrough: true,
                ..Style::default()
            },
            "u" | "ins" => Style {
                underline: true,
                ..Style::default()
            },
            "code" | "kbd" => Style {
                code: true,
                ..Style::default()
            },
            "mark" => Style {
                mark: true,
                ..Style::default()
            },
            "a" => Style {
                underline: true,
                link_url: tag.attr("href").map(str::to_owned),
                ..Style::default()
            },
            "small" => Style {
                dim: true,
                ..Style::default()
            },
            _ => return,
        };
        if !tag.self_closing {
            self.push(FrameKey::Html(tag.name), style);
        }
    }

    fn into_blocks(mut self, source_range: Range<usize>) -> Vec<DocBlock> {
        self.flush();
        self.parts
            .into_iter()
            .filter_map(|part| match part {
                InlinePart::Text(content) if has_visible_text(&content.text) => {
                    Some(DocBlock::Paragraph {
                        content,
                        standalone_image: None,
                        source_range: source_range.clone(),
                    })
                }
                // Image-only paragraphs retain a source range and do not put their
                // alt text into the DOM/search index as if it were visible text.
                InlinePart::Image(image) => Some(DocBlock::Paragraph {
                    content: RichText::default(),
                    standalone_image: Some(image),
                    source_range: source_range.clone(),
                }),
                InlinePart::Rule => Some(DocBlock::ThematicBreak {
                    source_range: source_range.clone(),
                }),
                _ => None,
            })
            .collect()
    }

    fn into_rich(mut self) -> RichText {
        self.flush();
        let mut result = RichText::default();
        for part in self.parts {
            if let InlinePart::Text(mut rich) = part {
                for span in &mut rich.spans {
                    span.start_u16 += result.utf16_len;
                    span.end_u16 += result.utf16_len;
                }
                result.text.push_str(&rich.text);
                result.utf16_len += rich.utf16_len;
                result.spans.extend(rich.spans);
            }
        }
        result
    }
}

fn same_style(a: &SpanStyle, b: &SpanStyle) -> bool {
    a.math_display.is_none()
        && b.math_display.is_none()
        && a.bold == b.bold
        && a.italic == b.italic
        && a.strikethrough == b.strikethrough
        && a.underline == b.underline
        && a.code == b.code
        && a.mark == b.mark
        && a.dim == b.dim
        && a.link_url == b.link_url
}

fn dim_block(block: &mut DocBlock) {
    match block {
        DocBlock::Heading { content, .. } | DocBlock::Paragraph { content, .. } => {
            for span in &mut content.spans {
                span.dim = true;
            }
        }
        DocBlock::BlockQuote { blocks, .. } | DocBlock::Alert { blocks, .. } => {
            for block in blocks {
                dim_block(block);
            }
        }
        DocBlock::List { items, .. } => {
            for item in items {
                for block in &mut item.blocks {
                    dim_block(block);
                }
            }
        }
        DocBlock::Table { headers, rows, .. } => {
            for cell in headers.iter_mut().chain(rows.iter_mut().flatten()) {
                for span in &mut cell.spans {
                    span.dim = true;
                }
            }
        }
        _ => {}
    }
}

fn strip_alert_marker(blocks: &mut Vec<DocBlock>) -> Option<AlertKind> {
    let DocBlock::Paragraph {
        content,
        standalone_image,
        ..
    } = blocks.first_mut()?
    else {
        return None;
    };
    let leading = content.text.len() - content.text.trim_start_matches(js_whitespace).len();
    let text = &content.text[leading..];
    if !text.starts_with("[!") {
        return None;
    }
    let close = text.find(']')?;
    let kind = AlertKind::from_name(&text[2..close])?;
    let after_marker = leading + close + 1;
    let tail = &content.text[after_marker..];
    let remove_bytes = after_marker + tail.len() - tail.trim_start_matches(js_whitespace).len();
    let remove_u16 = content.text[..remove_bytes].encode_utf16().count();
    content.text.drain(..remove_bytes);
    content.utf16_len = content.text.encode_utf16().count();
    content.spans.retain_mut(|span| {
        if span.end_u16 <= remove_u16 {
            return false;
        }
        span.start_u16 = span.start_u16.saturating_sub(remove_u16);
        span.end_u16 -= remove_u16;
        true
    });
    if !has_visible_text(&content.text) && standalone_image.is_none() {
        blocks.remove(0);
    }
    Some(kind)
}

fn html_tag_end(html: &str, start: usize) -> Option<usize> {
    let mut quote = None;
    for (relative, c) in html[start + 1..].char_indices() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
        } else if c == '\'' || c == '"' {
            quote = Some(c);
        } else if c == '>' {
            return Some(start + 1 + relative);
        }
    }
    None
}

struct HtmlTag {
    name: String,
    closing: bool,
    self_closing: bool,
    attrs: Vec<(String, String)>,
}

impl HtmlTag {
    fn parse(body: &str) -> Option<Self> {
        let body = body.trim();
        let closing = body.starts_with('/');
        let body = if closing {
            body[1..].trim_start()
        } else {
            body
        };
        let self_closing = body.ends_with('/');
        let body = if self_closing {
            body[..body.len() - 1].trim_end()
        } else {
            body
        };
        let name_end = body
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b':' | b'_'))
            .count();
        if name_end == 0 || !body.as_bytes()[0].is_ascii_alphabetic() {
            return None;
        }
        let mut tag = Self {
            name: body[..name_end].to_ascii_lowercase(),
            closing,
            self_closing,
            attrs: Vec::new(),
        };
        let mut at = name_end;
        while at < body.len() {
            while at < body.len() && body.as_bytes()[at].is_ascii_whitespace() {
                at += 1;
            }
            let start = at;
            while at < body.len()
                && !body.as_bytes()[at].is_ascii_whitespace()
                && !matches!(body.as_bytes()[at], b'=' | b'/' | b'>' | b'\'' | b'"')
            {
                at += 1;
            }
            if at == start {
                at += 1;
                continue;
            }
            let name = body[start..at].to_ascii_lowercase();
            while at < body.len() && body.as_bytes()[at].is_ascii_whitespace() {
                at += 1;
            }
            let mut value = String::new();
            if at < body.len() && body.as_bytes()[at] == b'=' {
                at += 1;
                while at < body.len() && body.as_bytes()[at].is_ascii_whitespace() {
                    at += 1;
                }
                if at < body.len() && matches!(body.as_bytes()[at], b'\'' | b'"') {
                    let quote = body.as_bytes()[at];
                    at += 1;
                    let value_start = at;
                    while at < body.len() && body.as_bytes()[at] != quote {
                        at += 1;
                    }
                    value = decode_entities(&body[value_start..at]);
                    if at < body.len() {
                        at += 1;
                    }
                } else {
                    let value_start = at;
                    while at < body.len() && !body.as_bytes()[at].is_ascii_whitespace() {
                        at += 1;
                    }
                    value = decode_entities(&body[value_start..at]);
                }
            }
            // HTML uses the first occurrence of a duplicate attribute.
            if !tag.attrs.iter().any(|(key, _)| key == &name) {
                tag.attrs.push((name, value));
            }
        }
        Some(tag)
    }

    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

fn html_dimension(value: &str) -> Option<f32> {
    let value = value.trim();
    let number = value
        .strip_suffix("px")
        .unwrap_or(value)
        .trim()
        .parse::<f32>()
        .ok()?;
    if number.is_finite() && number >= 0.0 {
        Some(number)
    } else {
        None
    }
}

fn decode_entities(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        if text.as_bytes()[at] == b'&' {
            let tail = &text[at + 1..];
            let length = tail
                .bytes()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == b'#')
                .take(32)
                .count();
            if length > 0 {
                let terminated = tail.as_bytes().get(length) == Some(&b';');
                let unambiguous = tail
                    .as_bytes()
                    .get(length)
                    .map_or(true, |c| !c.is_ascii_alphanumeric() && *c != b'=');
                if terminated || unambiguous {
                    if let Some(value) = entity(&tail[..length]) {
                        result.push_str(&value);
                        at += 1 + length + usize::from(terminated);
                        continue;
                    }
                }
            }
        }
        let c = text[at..]
            .chars()
            .next()
            .expect("valid UTF-8 character boundary");
        result.push(c);
        at += c.len_utf8();
    }
    result
}

fn entity(name: &str) -> Option<String> {
    if let Some(numeric) = name.strip_prefix('#') {
        let number = if let Some(hex) = numeric
            .strip_prefix('x')
            .or_else(|| numeric.strip_prefix('X'))
        {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            numeric.parse::<u32>().ok()?
        };
        let number = match number {
            0 => 0xfffd,
            0x80 => 0x20ac,
            0x82 => 0x201a,
            0x83 => 0x0192,
            0x84 => 0x201e,
            0x85 => 0x2026,
            0x86 => 0x2020,
            0x87 => 0x2021,
            0x88 => 0x02c6,
            0x89 => 0x2030,
            0x8a => 0x0160,
            0x8b => 0x2039,
            0x8c => 0x0152,
            0x8e => 0x017d,
            0x91 => 0x2018,
            0x92 => 0x2019,
            0x93 => 0x201c,
            0x94 => 0x201d,
            0x95 => 0x2022,
            0x96 => 0x2013,
            0x97 => 0x2014,
            0x98 => 0x02dc,
            0x99 => 0x2122,
            0x9a => 0x0161,
            0x9b => 0x203a,
            0x9c => 0x0153,
            0x9e => 0x017e,
            0x9f => 0x0178,
            other => other,
        };
        return Some(char::from_u32(number).unwrap_or('\u{fffd}').to_string());
    }
    Some(
        match name {
            "amp" | "AMP" => "&",
            "lt" | "LT" => "<",
            "gt" | "GT" => ">",
            "quot" | "QUOT" => "\"",
            "apos" => "'",
            "nbsp" | "NonBreakingSpace" => "\u{00a0}",
            "ensp" => "\u{2002}",
            "emsp" => "\u{2003}",
            "thinsp" => "\u{2009}",
            "zwnj" => "\u{200c}",
            "zwj" => "\u{200d}",
            "lrm" => "\u{200e}",
            "rlm" => "\u{200f}",
            "copy" => "©",
            "reg" => "®",
            "trade" => "™",
            "hellip" => "…",
            "ndash" => "–",
            "mdash" => "—",
            "lsquo" => "‘",
            "rsquo" => "’",
            "ldquo" => "“",
            "rdquo" => "”",
            "bull" => "•",
            "middot" => "·",
            "laquo" => "«",
            "raquo" => "»",
            "euro" => "€",
            "pound" => "£",
            "yen" => "¥",
            "cent" => "¢",
            "sect" => "§",
            "para" => "¶",
            "deg" => "°",
            "plusmn" => "±",
            "times" => "×",
            "divide" => "÷",
            "micro" => "µ",
            "acute" => "´",
            "cedil" => "¸",
            "sup1" => "¹",
            "sup2" => "²",
            "sup3" => "³",
            "frac14" => "¼",
            "frac12" => "½",
            "frac34" => "¾",
            "not" => "¬",
            "shy" => "\u{00ad}",
            "iexcl" => "¡",
            "iquest" => "¿",
            "larr" => "←",
            "rarr" => "→",
            "uarr" => "↑",
            "darr" => "↓",
            "harr" => "↔",
            "ne" => "≠",
            "le" => "≤",
            "ge" => "≥",
            "infin" => "∞",
            "radic" => "√",
            "sum" => "∑",
            "prod" => "∏",
            "alpha" => "α",
            "beta" => "β",
            "gamma" => "γ",
            "delta" => "δ",
            "pi" => "π",
            "sigma" => "σ",
            "omega" => "ω",
            "Agrave" => "À",
            "Aacute" => "Á",
            "Acirc" => "Â",
            "Atilde" => "Ã",
            "Auml" => "Ä",
            "Aring" => "Å",
            "AElig" => "Æ",
            "Ccedil" => "Ç",
            "Egrave" => "È",
            "Eacute" => "É",
            "Ecirc" => "Ê",
            "Euml" => "Ë",
            "Igrave" => "Ì",
            "Iacute" => "Í",
            "Icirc" => "Î",
            "Iuml" => "Ï",
            "Ntilde" => "Ñ",
            "Ograve" => "Ò",
            "Oacute" => "Ó",
            "Ocirc" => "Ô",
            "Otilde" => "Õ",
            "Ouml" => "Ö",
            "Oslash" => "Ø",
            "Ugrave" => "Ù",
            "Uacute" => "Ú",
            "Ucirc" => "Û",
            "Uuml" => "Ü",
            "Yacute" => "Ý",
            "agrave" => "à",
            "aacute" => "á",
            "acirc" => "â",
            "atilde" => "ã",
            "auml" => "ä",
            "aring" => "å",
            "aelig" => "æ",
            "ccedil" => "ç",
            "egrave" => "è",
            "eacute" => "é",
            "ecirc" => "ê",
            "euml" => "ë",
            "igrave" => "ì",
            "iacute" => "í",
            "icirc" => "î",
            "iuml" => "ï",
            "ntilde" => "ñ",
            "ograve" => "ò",
            "oacute" => "ó",
            "ocirc" => "ô",
            "otilde" => "õ",
            "ouml" => "ö",
            "oslash" => "ø",
            "ugrave" => "ù",
            "uacute" => "ú",
            "ucirc" => "û",
            "uuml" => "ü",
            "yacute" => "ý",
            "yuml" => "ÿ",
            "szlig" => "ß",
            "eth" => "ð",
            "thorn" => "þ",
            "ETH" => "Ð",
            "THORN" => "Þ",
            _ => return None,
        }
        .to_owned(),
    )
}

#[derive(Default)]
struct Slugger {
    occurrences: HashMap<String, usize>,
}

impl Slugger {
    fn unique(&mut self, explicit: Option<&str>, text: &str) -> String {
        let base = explicit
            .map(str::to_owned)
            .unwrap_or_else(|| github_slug(text));
        let mut result = base.clone();
        // Counting only identical input headings is insufficient: headings
        // "foo", "foo-1", "foo" must produce "foo", "foo-1", "foo-2".
        while self.occurrences.contains_key(&result) {
            let count = self.occurrences.entry(base.clone()).or_insert(0);
            *count += 1;
            result = format!("{base}-{count}");
        }
        self.occurrences.entry(result.clone()).or_insert(0);
        result
    }
}

fn github_slug(text: &str) -> String {
    let mut result = String::new();
    for c in text.to_lowercase().chars() {
        if !slug_remove(c) {
            result.push(if c == ' ' { '-' } else { c });
        }
    }
    result
}

// github-slugger's generated Unicode character class (ISC licensed):
// https://github.com/Flet/github-slugger/blob/master/regex.js
// Copyright (c) 2015, Dan Flettre <fletd01@yahoo.com>
// Permission to use, copy, modify, and/or distribute this software for any
// purpose with or without fee is hereby granted, provided that the above
// copyright notice and this permission notice appear in all copies.
// THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
// WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
// MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
// ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
// WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN ACTION
// OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF OR IN
// CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.
// Keep the actual class rather than is_alphanumeric(): the latter incorrectly
// removes combining marks and preserves many symbols that GitHub removes.
const SLUG_REGEX: &str = r"[\0-\x1F!-,\.\/:-@\[-\^`\{-\xA9\xAB-\xB4\xB6-\xB9\xBB-\xBF\xD7\xF7\u02C2-\u02C5\u02D2-\u02DF\u02E5-\u02EB\u02ED\u02EF-\u02FF\u0375\u0378\u0379\u037E\u0380-\u0385\u0387\u038B\u038D\u03A2\u03F6\u0482\u0530\u0557\u0558\u055A-\u055F\u0589-\u0590\u05BE\u05C0\u05C3\u05C6\u05C8-\u05CF\u05EB-\u05EE\u05F3-\u060F\u061B-\u061F\u066A-\u066D\u06D4\u06DD\u06DE\u06E9\u06FD\u06FE\u0700-\u070F\u074B\u074C\u07B2-\u07BF\u07F6-\u07F9\u07FB\u07FC\u07FE\u07FF\u082E-\u083F\u085C-\u085F\u086B-\u089F\u08B5\u08C8-\u08D2\u08E2\u0964\u0965\u0970\u0984\u098D\u098E\u0991\u0992\u09A9\u09B1\u09B3-\u09B5\u09BA\u09BB\u09C5\u09C6\u09C9\u09CA\u09CF-\u09D6\u09D8-\u09DB\u09DE\u09E4\u09E5\u09F2-\u09FB\u09FD\u09FF\u0A00\u0A04\u0A0B-\u0A0E\u0A11\u0A12\u0A29\u0A31\u0A34\u0A37\u0A3A\u0A3B\u0A3D\u0A43-\u0A46\u0A49\u0A4A\u0A4E-\u0A50\u0A52-\u0A58\u0A5D\u0A5F-\u0A65\u0A76-\u0A80\u0A84\u0A8E\u0A92\u0AA9\u0AB1\u0AB4\u0ABA\u0ABB\u0AC6\u0ACA\u0ACE\u0ACF\u0AD1-\u0ADF\u0AE4\u0AE5\u0AF0-\u0AF8\u0B00\u0B04\u0B0D\u0B0E\u0B11\u0B12\u0B29\u0B31\u0B34\u0B3A\u0B3B\u0B45\u0B46\u0B49\u0B4A\u0B4E-\u0B54\u0B58-\u0B5B\u0B5E\u0B64\u0B65\u0B70\u0B72-\u0B81\u0B84\u0B8B-\u0B8D\u0B91\u0B96-\u0B98\u0B9B\u0B9D\u0BA0-\u0BA2\u0BA5-\u0BA7\u0BAB-\u0BAD\u0BBA-\u0BBD\u0BC3-\u0BC5\u0BC9\u0BCE\u0BCF\u0BD1-\u0BD6\u0BD8-\u0BE5\u0BF0-\u0BFF\u0C0D\u0C11\u0C29\u0C3A-\u0C3C\u0C45\u0C49\u0C4E-\u0C54\u0C57\u0C5B-\u0C5F\u0C64\u0C65\u0C70-\u0C7F\u0C84\u0C8D\u0C91\u0CA9\u0CB4\u0CBA\u0CBB\u0CC5\u0CC9\u0CCE-\u0CD4\u0CD7-\u0CDD\u0CDF\u0CE4\u0CE5\u0CF0\u0CF3-\u0CFF\u0D0D\u0D11\u0D45\u0D49\u0D4F-\u0D53\u0D58-\u0D5E\u0D64\u0D65\u0D70-\u0D79\u0D80\u0D84\u0D97-\u0D99\u0DB2\u0DBC\u0DBE\u0DBF\u0DC7-\u0DC9\u0DCB-\u0DCE\u0DD5\u0DD7\u0DE0-\u0DE5\u0DF0\u0DF1\u0DF4-\u0E00\u0E3B-\u0E3F\u0E4F\u0E5A-\u0E80\u0E83\u0E85\u0E8B\u0EA4\u0EA6\u0EBE\u0EBF\u0EC5\u0EC7\u0ECE\u0ECF\u0EDA\u0EDB\u0EE0-\u0EFF\u0F01-\u0F17\u0F1A-\u0F1F\u0F2A-\u0F34\u0F36\u0F38\u0F3A-\u0F3D\u0F48\u0F6D-\u0F70\u0F85\u0F98\u0FBD-\u0FC5\u0FC7-\u0FFF\u104A-\u104F\u109E\u109F\u10C6\u10C8-\u10CC\u10CE\u10CF\u10FB\u1249\u124E\u124F\u1257\u1259\u125E\u125F\u1289\u128E\u128F\u12B1\u12B6\u12B7\u12BF\u12C1\u12C6\u12C7\u12D7\u1311\u1316\u1317\u135B\u135C\u1360-\u137F\u1390-\u139F\u13F6\u13F7\u13FE-\u1400\u166D\u166E\u1680\u169B-\u169F\u16EB-\u16ED\u16F9-\u16FF\u170D\u1715-\u171F\u1735-\u173F\u1754-\u175F\u176D\u1771\u1774-\u177F\u17D4-\u17D6\u17D8-\u17DB\u17DE\u17DF\u17EA-\u180A\u180E\u180F\u181A-\u181F\u1879-\u187F\u18AB-\u18AF\u18F6-\u18FF\u191F\u192C-\u192F\u193C-\u1945\u196E\u196F\u1975-\u197F\u19AC-\u19AF\u19CA-\u19CF\u19DA-\u19FF\u1A1C-\u1A1F\u1A5F\u1A7D\u1A7E\u1A8A-\u1A8F\u1A9A-\u1AA6\u1AA8-\u1AAF\u1AC1-\u1AFF\u1B4C-\u1B4F\u1B5A-\u1B6A\u1B74-\u1B7F\u1BF4-\u1BFF\u1C38-\u1C3F\u1C4A-\u1C4C\u1C7E\u1C7F\u1C89-\u1C8F\u1CBB\u1CBC\u1CC0-\u1CCF\u1CD3\u1CFB-\u1CFF\u1DFA\u1F16\u1F17\u1F1E\u1F1F\u1F46\u1F47\u1F4E\u1F4F\u1F58\u1F5A\u1F5C\u1F5E\u1F7E\u1F7F\u1FB5\u1FBD\u1FBF-\u1FC1\u1FC5\u1FCD-\u1FCF\u1FD4\u1FD5\u1FDC-\u1FDF\u1FED-\u1FF1\u1FF5\u1FFD-\u203E\u2041-\u2053\u2055-\u2070\u2072-\u207E\u2080-\u208F\u209D-\u20CF\u20F1-\u2101\u2103-\u2106\u2108\u2109\u2114\u2116-\u2118\u211E-\u2123\u2125\u2127\u2129\u212E\u213A\u213B\u2140-\u2144\u214A-\u214D\u214F-\u215F\u2189-\u24B5\u24EA-\u2BFF\u2C2F\u2C5F\u2CE5-\u2CEA\u2CF4-\u2CFF\u2D26\u2D28-\u2D2C\u2D2E\u2D2F\u2D68-\u2D6E\u2D70-\u2D7E\u2D97-\u2D9F\u2DA7\u2DAF\u2DB7\u2DBF\u2DC7\u2DCF\u2DD7\u2DDF\u2E00-\u2E2E\u2E30-\u3004\u3008-\u3020\u3030\u3036\u3037\u303D-\u3040\u3097\u3098\u309B\u309C\u30A0\u30FB\u3100-\u3104\u3130\u318F-\u319F\u31C0-\u31EF\u3200-\u33FF\u4DC0-\u4DFF\u9FFD-\u9FFF\uA48D-\uA4CF\uA4FE\uA4FF\uA60D-\uA60F\uA62C-\uA63F\uA673\uA67E\uA6F2-\uA716\uA720\uA721\uA789\uA78A\uA7C0\uA7C1\uA7CB-\uA7F4\uA828-\uA82B\uA82D-\uA83F\uA874-\uA87F\uA8C6-\uA8CF\uA8DA-\uA8DF\uA8F8-\uA8FA\uA8FC\uA92E\uA92F\uA954-\uA95F\uA97D-\uA97F\uA9C1-\uA9CE\uA9DA-\uA9DF\uA9FF\uAA37-\uAA3F\uAA4E\uAA4F\uAA5A-\uAA5F\uAA77-\uAA79\uAAC3-\uAADA\uAADE\uAADF\uAAF0\uAAF1\uAAF7-\uAB00\uAB07\uAB08\uAB0F\uAB10\uAB17-\uAB1F\uAB27\uAB2F\uAB5B\uAB6A-\uAB6F\uABEB\uABEE\uABEF\uABFA-\uABFF\uD7A4-\uD7AF\uD7C7-\uD7CA\uD7FC-\uD7FF\uE000-\uF8FF\uFA6E\uFA6F\uFADA-\uFAFF\uFB07-\uFB12\uFB18-\uFB1C\uFB29\uFB37\uFB3D\uFB3F\uFB42\uFB45\uFBB2-\uFBD2\uFD3E-\uFD4F\uFD90\uFD91\uFDC8-\uFDEF\uFDFC-\uFDFF\uFE10-\uFE1F\uFE30-\uFE32\uFE35-\uFE4C\uFE50-\uFE6F\uFE75\uFEFD-\uFF0F\uFF1A-\uFF20\uFF3B-\uFF3E\uFF40\uFF5B-\uFF65\uFFBF-\uFFC1\uFFC8\uFFC9\uFFD0\uFFD1\uFFD8\uFFD9\uFFDD-\uFFFF]|\uD800[\uDC0C\uDC27\uDC3B\uDC3E\uDC4E\uDC4F\uDC5E-\uDC7F\uDCFB-\uDD3F\uDD75-\uDDFC\uDDFE-\uDE7F\uDE9D-\uDE9F\uDED1-\uDEDF\uDEE1-\uDEFF\uDF20-\uDF2C\uDF4B-\uDF4F\uDF7B-\uDF7F\uDF9E\uDF9F\uDFC4-\uDFC7\uDFD0\uDFD6-\uDFFF]|\uD801[\uDC9E\uDC9F\uDCAA-\uDCAF\uDCD4-\uDCD7\uDCFC-\uDCFF\uDD28-\uDD2F\uDD64-\uDDFF\uDF37-\uDF3F\uDF56-\uDF5F\uDF68-\uDFFF]|\uD802[\uDC06\uDC07\uDC09\uDC36\uDC39-\uDC3B\uDC3D\uDC3E\uDC56-\uDC5F\uDC77-\uDC7F\uDC9F-\uDCDF\uDCF3\uDCF6-\uDCFF\uDD16-\uDD1F\uDD3A-\uDD7F\uDDB8-\uDDBD\uDDC0-\uDDFF\uDE04\uDE07-\uDE0B\uDE14\uDE18\uDE36\uDE37\uDE3B-\uDE3E\uDE40-\uDE5F\uDE7D-\uDE7F\uDE9D-\uDEBF\uDEC8\uDEE7-\uDEFF\uDF36-\uDF3F\uDF56-\uDF5F\uDF73-\uDF7F\uDF92-\uDFFF]|\uD803[\uDC49-\uDC7F\uDCB3-\uDCBF\uDCF3-\uDCFF\uDD28-\uDD2F\uDD3A-\uDE7F\uDEAA\uDEAD-\uDEAF\uDEB2-\uDEFF\uDF1D-\uDF26\uDF28-\uDF2F\uDF51-\uDFAF\uDFC5-\uDFDF\uDFF7-\uDFFF]|\uD804[\uDC47-\uDC65\uDC70-\uDC7E\uDCBB-\uDCCF\uDCE9-\uDCEF\uDCFA-\uDCFF\uDD35\uDD40-\uDD43\uDD48-\uDD4F\uDD74\uDD75\uDD77-\uDD7F\uDDC5-\uDDC8\uDDCD\uDDDB\uDDDD-\uDDFF\uDE12\uDE38-\uDE3D\uDE3F-\uDE7F\uDE87\uDE89\uDE8E\uDE9E\uDEA9-\uDEAF\uDEEB-\uDEEF\uDEFA-\uDEFF\uDF04\uDF0D\uDF0E\uDF11\uDF12\uDF29\uDF31\uDF34\uDF3A\uDF45\uDF46\uDF49\uDF4A\uDF4E\uDF4F\uDF51-\uDF56\uDF58-\uDF5C\uDF64\uDF65\uDF6D-\uDF6F\uDF75-\uDFFF]|\uD805[\uDC4B-\uDC4F\uDC5A-\uDC5D\uDC62-\uDC7F\uDCC6\uDCC8-\uDCCF\uDCDA-\uDD7F\uDDB6\uDDB7\uDDC1-\uDDD7\uDDDE-\uDDFF\uDE41-\uDE43\uDE45-\uDE4F\uDE5A-\uDE7F\uDEB9-\uDEBF\uDECA-\uDEFF\uDF1B\uDF1C\uDF2C-\uDF2F\uDF3A-\uDFFF]|\uD806[\uDC3B-\uDC9F\uDCEA-\uDCFE\uDD07\uDD08\uDD0A\uDD0B\uDD14\uDD17\uDD36\uDD39\uDD3A\uDD44-\uDD4F\uDD5A-\uDD9F\uDDA8\uDDA9\uDDD8\uDDD9\uDDE2\uDDE5-\uDDFF\uDE3F-\uDE46\uDE48-\uDE4F\uDE9A-\uDE9C\uDE9E-\uDEBF\uDEF9-\uDFFF]|\uD807[\uDC09\uDC37\uDC41-\uDC4F\uDC5A-\uDC71\uDC90\uDC91\uDCA8\uDCB7-\uDCFF\uDD07\uDD0A\uDD37-\uDD39\uDD3B\uDD3E\uDD48-\uDD4F\uDD5A-\uDD5F\uDD66\uDD69\uDD8F\uDD92\uDD99-\uDD9F\uDDAA-\uDEDF\uDEF7-\uDFAF\uDFB1-\uDFFF]|\uD808[\uDF9A-\uDFFF]|\uD809[\uDC6F-\uDC7F\uDD44-\uDFFF]|[\uD80A\uD80B\uD80E-\uD810\uD812-\uD819\uD824-\uD82B\uD82D\uD82E\uD830-\uD833\uD837\uD839\uD83D\uD83F\uD87B-\uD87D\uD87F\uD885-\uDB3F\uDB41-\uDBFF][\uDC00-\uDFFF]|\uD80D[\uDC2F-\uDFFF]|\uD811[\uDE47-\uDFFF]|\uD81A[\uDE39-\uDE3F\uDE5F\uDE6A-\uDECF\uDEEE\uDEEF\uDEF5-\uDEFF\uDF37-\uDF3F\uDF44-\uDF4F\uDF5A-\uDF62\uDF78-\uDF7C\uDF90-\uDFFF]|\uD81B[\uDC00-\uDE3F\uDE80-\uDEFF\uDF4B-\uDF4E\uDF88-\uDF8E\uDFA0-\uDFDF\uDFE2\uDFE5-\uDFEF\uDFF2-\uDFFF]|\uD821[\uDFF8-\uDFFF]|\uD823[\uDCD6-\uDCFF\uDD09-\uDFFF]|\uD82C[\uDD1F-\uDD4F\uDD53-\uDD63\uDD68-\uDD6F\uDEFC-\uDFFF]|\uD82F[\uDC6B-\uDC6F\uDC7D-\uDC7F\uDC89-\uDC8F\uDC9A-\uDC9C\uDC9F-\uDFFF]|\uD834[\uDC00-\uDD64\uDD6A-\uDD6C\uDD73-\uDD7A\uDD83\uDD84\uDD8C-\uDDA9\uDDAE-\uDE41\uDE45-\uDFFF]|\uD835[\uDC55\uDC9D\uDCA0\uDCA1\uDCA3\uDCA4\uDCA7\uDCA8\uDCAD\uDCBA\uDCBC\uDCC4\uDD06\uDD0B\uDD0C\uDD15\uDD1D\uDD3A\uDD3F\uDD45\uDD47-\uDD49\uDD51\uDEA6\uDEA7\uDEC1\uDEDB\uDEFB\uDF15\uDF35\uDF4F\uDF6F\uDF89\uDFA9\uDFC3\uDFCC\uDFCD]|\uD836[\uDC00-\uDDFF\uDE37-\uDE3A\uDE6D-\uDE74\uDE76-\uDE83\uDE85-\uDE9A\uDEA0\uDEB0-\uDFFF]|\uD838[\uDC07\uDC19\uDC1A\uDC22\uDC25\uDC2B-\uDCFF\uDD2D-\uDD2F\uDD3E\uDD3F\uDD4A-\uDD4D\uDD4F-\uDEBF\uDEFA-\uDFFF]|\uD83A[\uDCC5-\uDCCF\uDCD7-\uDCFF\uDD4C-\uDD4F\uDD5A-\uDFFF]|\uD83B[\uDC00-\uDDFF\uDE04\uDE20\uDE23\uDE25\uDE26\uDE28\uDE33\uDE38\uDE3A\uDE3C-\uDE41\uDE43-\uDE46\uDE48\uDE4A\uDE4C\uDE50\uDE53\uDE55\uDE56\uDE58\uDE5A\uDE5C\uDE5E\uDE60\uDE63\uDE65\uDE66\uDE6B\uDE73\uDE78\uDE7D\uDE7F\uDE8A\uDE9C-\uDEA0\uDEA4\uDEAA\uDEBC-\uDFFF]|\uD83C[\uDC00-\uDD2F\uDD4A-\uDD4F\uDD6A-\uDD6F\uDD8A-\uDFFF]|\uD83E[\uDC00-\uDFEF\uDFFA-\uDFFF]|\uD869[\uDEDE-\uDEFF]|\uD86D[\uDF35-\uDF3F]|\uD86E[\uDC1E\uDC1F]|\uD873[\uDEA2-\uDEAF]|\uD87A[\uDFE1-\uDFFF]|\uD87E[\uDE1E-\uDFFF]|\uD884[\uDF4B-\uDFFF]|\uDB40[\uDC00-\uDCFF\uDDF0-\uDFFF]";

fn slug_remove(c: char) -> bool {
    static RANGES: OnceLock<Vec<(u32, u32)>> = OnceLock::new();
    let ranges = RANGES.get_or_init(|| {
        let mut all = Vec::new();
        for alternative in SLUG_REGEX.split('|') {
            let mut at = 0;
            let first = slug_atom(alternative.as_bytes(), &mut at);
            if at == alternative.len() {
                all.extend(first);
            } else {
                let low = slug_atom(alternative.as_bytes(), &mut at);
                for (high_start, high_end) in first {
                    for high in high_start..=high_end {
                        for &(low_start, low_end) in &low {
                            let base = 0x10000 + ((high - 0xd800) << 10);
                            all.push((base + low_start - 0xdc00, base + low_end - 0xdc00));
                        }
                    }
                }
            }
        }
        all.sort_unstable();
        let mut merged: Vec<(u32, u32)> = Vec::new();
        for (start, end) in all {
            if let Some(last) = merged.last_mut() {
                if start <= last.1 + 1 {
                    last.1 = last.1.max(end);
                    continue;
                }
            }
            merged.push((start, end));
        }
        merged
    });
    let code = c as u32;
    let index = ranges.partition_point(|&(start, _)| start <= code);
    index > 0 && code <= ranges[index - 1].1
}

fn slug_atom(bytes: &[u8], at: &mut usize) -> Vec<(u32, u32)> {
    if bytes.get(*at) != Some(&b'[') {
        let c = slug_char(bytes, at);
        return vec![(c, c)];
    }
    *at += 1;
    let mut ranges = Vec::new();
    while *at < bytes.len() && bytes[*at] != b']' {
        let start = slug_char(bytes, at);
        let end = if bytes.get(*at) == Some(&b'-') {
            *at += 1;
            slug_char(bytes, at)
        } else {
            start
        };
        ranges.push((start, end));
    }
    *at += 1;
    ranges
}

fn slug_char(bytes: &[u8], at: &mut usize) -> u32 {
    let c = bytes[*at];
    *at += 1;
    if c != b'\\' {
        return c as u32;
    }
    let escaped = bytes[*at];
    *at += 1;
    let digits = match escaped {
        b'u' => 4,
        b'x' => 2,
        b'0' => return 0,
        _ => return escaped as u32,
    };
    let mut value = 0;
    for _ in 0..digits {
        let digit = bytes[*at];
        *at += 1;
        value = value * 16
            + match digit {
                b'0'..=b'9' => (digit - b'0') as u32,
                b'a'..=b'f' => (digit - b'a' + 10) as u32,
                b'A'..=b'F' => (digit - b'A' + 10) as u32,
                _ => 0,
            };
    }
    value
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchMatch {
    pub text_block_id: usize,
    pub start_u16: usize,
    pub end_u16: usize,
    pub top_block_index: usize,
}

struct LowerChar {
    c: char,
    start_u16: usize,
    end_u16: usize,
}

fn lowercase_map(text: &str) -> Vec<LowerChar> {
    // Whole-string lowercasing handles contextual Greek final sigma. Per-char
    // expansion lengths retain the mapping for e.g. U+0130 -> i + U+0307.
    let lowercase = text.to_lowercase();
    let mut lower_chars = lowercase.chars();
    let mut result = Vec::new();
    let mut offset = 0;
    for original in text.chars() {
        let end = offset + original.len_utf16();
        for _ in original.to_lowercase() {
            if let Some(c) = lower_chars.next() {
                result.push(LowerChar {
                    c,
                    start_u16: offset,
                    end_u16: end,
                });
            }
        }
        offset = end;
    }
    result
}

#[derive(Clone, Copy)]
enum QueryToken {
    Literal(char),
    Whitespace,
}

pub fn search_document(parsed: &ParsedDoc, query: &str) -> Vec<SearchMatch> {
    if !has_visible_text(query) {
        return Vec::new();
    }
    let mut tokens = Vec::new();
    for c in query.to_lowercase().chars() {
        if js_whitespace(c) {
            if !matches!(tokens.last(), Some(QueryToken::Whitespace)) {
                tokens.push(QueryToken::Whitespace);
            }
        } else {
            tokens.push(QueryToken::Literal(c));
        }
    }
    let mut owners = vec![0; parsed.text_blocks.len()];
    for (top, block) in parsed.blocks.iter().enumerate() {
        visit_text_ids(block, &mut |id| {
            if let Some(owner) = owners.get_mut(id) {
                *owner = top;
            }
        });
    }
    let mut matches = Vec::new();
    for (id, block) in parsed.text_blocks.iter().enumerate() {
        let chars = lowercase_map(&block.text);
        let mut start = 0;
        while start < chars.len() {
            let mut end = start;
            let mut success = true;
            for token in &tokens {
                match token {
                    QueryToken::Literal(expected) => {
                        if chars.get(end).map(|unit| unit.c) != Some(*expected) {
                            success = false;
                            break;
                        }
                        end += 1;
                    }
                    QueryToken::Whitespace => {
                        let before = end;
                        while end < chars.len() && js_whitespace(chars[end].c) {
                            end += 1;
                        }
                        if end == before {
                            success = false;
                            break;
                        }
                    }
                }
            }
            if success && end > start {
                let hit = SearchMatch {
                    text_block_id: id,
                    start_u16: chars[start].start_u16,
                    end_u16: chars[end - 1].end_u16,
                    top_block_index: owners[id],
                };
                // A lowercase expansion may expose two matches for the same
                // original scalar; report its highlight only once.
                if matches.last() != Some(&hit) {
                    matches.push(hit);
                }
                start = end; // Same non-overlapping behaviour as a global regex.
            } else {
                start += 1;
            }
        }
    }
    matches
}

fn visit_text_ids(block: &DocBlock, visit: &mut impl FnMut(usize)) {
    match block {
        DocBlock::Heading { content, .. } | DocBlock::Paragraph { content, .. } => {
            if let Some(id) = content.text_block_id {
                visit(id);
            }
        }
        DocBlock::CodeBlock { text_block_id, .. } | DocBlock::PlainText { text_block_id, .. } => {
            if let Some(id) = text_block_id {
                visit(*id);
            }
        }
        DocBlock::BlockQuote { blocks, .. } | DocBlock::Alert { blocks, .. } => {
            for block in blocks {
                visit_text_ids(block, visit);
            }
        }
        DocBlock::List { items, .. } => {
            for item in items {
                for block in &item.blocks {
                    visit_text_ids(block, visit);
                }
            }
        }
        DocBlock::Table { headers, rows, .. } => {
            for cell in headers.iter().chain(rows.iter().flatten()) {
                if let Some(id) = cell.text_block_id {
                    visit(id);
                }
            }
        }
        _ => {}
    }
}

#[derive(Clone, Debug)]
pub struct StepInfo {
    pub n: usize,
    pub total: usize,
}

#[derive(Clone, Debug)]
pub struct CardSpec {
    pub blocks: Vec<DocBlock>,
    pub title: String,
    pub step: Option<StepInfo>,
    pub anchor: Anchor,
}

#[derive(Default)]
struct Section<'a> {
    heads: Vec<(usize, &'a DocBlock)>,
    body: Vec<(usize, &'a DocBlock)>,
}

impl Section<'_> {
    fn first_index(&self) -> usize {
        self.heads
            .first()
            .or_else(|| self.body.first())
            .map_or(0, |(i, _)| *i)
    }

    fn title(&self) -> String {
        match self.heads.last() {
            Some((_, DocBlock::Heading { content, .. })) if has_visible_text(&content.text) => {
                content.text.trim_matches(js_whitespace).to_owned()
            }
            _ => "开头".to_owned(),
        }
    }

    fn head_blocks(&self) -> Vec<DocBlock> {
        self.heads
            .iter()
            .map(|(_, block)| (*block).clone())
            .collect()
    }
}

pub fn build_cards(parsed: &ParsedDoc, split: CardSplit) -> Vec<CardSpec> {
    let mut sections = Vec::new();
    let mut current = Section::default();
    for (i, block) in parsed.blocks.iter().enumerate() {
        if matches!(block, DocBlock::Heading { .. }) {
            if !current.body.is_empty() {
                sections.push(std::mem::take(&mut current));
            }
            current.heads.push((i, block));
        } else {
            current.body.push((i, block));
        }
    }
    if !current.heads.is_empty() || !current.body.is_empty() {
        sections.push(current);
    }
    let mut cards = Vec::new();
    for section in sections {
        let candidates: Vec<usize> = match split {
            CardSplit::Section => Vec::new(),
            CardSplit::Step => section
                .body
                .iter()
                .enumerate()
                .filter_map(|(offset, (_, block))| match block {
                    DocBlock::List {
                        ordered,
                        is_task_list,
                        items,
                        ..
                    } if (*ordered || *is_task_list) && items.len() >= 2 => Some(offset),
                    _ => None,
                })
                .collect(),
        };
        if candidates.is_empty() {
            let mut blocks = section.head_blocks();
            blocks.extend(section.body.iter().map(|(_, block)| (*block).clone()));
            cards.push(CardSpec {
                blocks,
                title: section.title(),
                step: None,
                anchor: Anchor {
                    i: section.first_index(),
                    f: 0.0,
                },
            });
            continue;
        }
        let mut lead_start = 0;
        for (group, &offset) in candidates.iter().enumerate() {
            let (list_index, list) = section.body[offset];
            let DocBlock::List {
                ordered,
                start,
                is_task_list,
                items,
                source_range,
            } = list
            else {
                continue;
            };
            let lead = &section.body[lead_start..offset];
            for (k, item) in items.iter().enumerate() {
                let mut blocks = section.head_blocks();
                if k == 0 {
                    blocks.extend(lead.iter().map(|(_, block)| (*block).clone()));
                }
                blocks.push(DocBlock::List {
                    ordered: *ordered,
                    // Preserve both the original item number and the list's
                    // HTML-style starting number for independent rendering.
                    start: item.number.unwrap_or(*start),
                    is_task_list: *is_task_list,
                    items: vec![item.clone()],
                    source_range: source_range.clone(),
                });
                if k + 1 == items.len() && group + 1 == candidates.len() {
                    blocks.extend(
                        section.body[offset + 1..]
                            .iter()
                            .map(|(_, block)| (*block).clone()),
                    );
                }
                let anchor = if k == 0 {
                    Anchor {
                        // Only the first group's first step starts at the heading. Later
                        // groups need unique, increasing anchors so reopening does not jump.
                        i: if group == 0 {
                            section.heads.first()
                        } else {
                            None
                        }
                        .or_else(|| lead.first())
                        .map_or(list_index, |(i, _)| *i),
                        f: 0.0,
                    }
                } else {
                    Anchor {
                        i: list_index,
                        f: k as f32 / items.len() as f32,
                    }
                };
                cards.push(CardSpec {
                    blocks,
                    title: section.title(),
                    step: Some(StepInfo {
                        n: k + 1,
                        total: items.len(),
                    }),
                    anchor,
                });
            }
            lead_start = offset + 1;
        }
    }
    cards
}

pub fn card_for_anchor(cards: &[CardSpec], anchor: Anchor) -> usize {
    let mut found = 0;
    for (k, card) in cards.iter().enumerate() {
        if card.anchor.i < anchor.i
            || (card.anchor.i == anchor.i && card.anchor.f <= anchor.f + 0.02)
        {
            found = k;
        }
    }
    found
}

pub fn block_for_source_offset(parsed: &ParsedDoc, byte_offset: usize) -> usize {
    let mut found = 0;
    for (i, block) in parsed.blocks.iter().enumerate() {
        if let Some(range) = block.source_range() {
            if byte_offset < range.start {
                break;
            }
            found = i;
            if byte_offset < range.end {
                return i;
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn md(text: &str) -> ParsedDoc {
        parse_document(text, DocKind::Markdown, false, true)
    }

    #[test]
    fn github_slugs_and_collision_suffixes() {
        let parsed = md("# Hello, 世界! 😀\n# Hello, 世界! 😀\n# hello-世界--1\n# Hello, 世界! 😀\n# e\u{301}_x\n");
        let ids: Vec<_> = parsed.outline.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "hello-世界-",
                "hello-世界--1",
                "hello-世界--1-1",
                "hello-世界--2",
                "e\u{301}_x"
            ]
        );
        let mut slugger = Slugger::default();
        assert_eq!(slugger.unique(None, "foo"), "foo");
        assert_eq!(slugger.unique(None, "foo-1"), "foo-1");
        assert_eq!(slugger.unique(None, "foo"), "foo-2");
        assert_eq!(github_slug("𠀀 😀 𐐀"), "𠀀--𐐨");
        assert_eq!(github_slug(" a  b "), "-a--b-");
    }

    #[test]
    fn styles_are_utf16_and_combine() {
        let parsed = md("a **😀 <u><mark>x</mark></u>** ~~z~~ `k` [go](https://example.com)");
        let DocBlock::Paragraph { content, .. } = &parsed.blocks[0] else {
            panic!("paragraph");
        };
        assert_eq!(content.text, "a 😀 x z k go");
        assert_eq!(content.utf16_len, content.text.encode_utf16().count());
        let emoji = content.spans.iter().find(|s| s.start_u16 == 2).unwrap();
        assert!(emoji.bold);
        assert_eq!(emoji.end_u16, 5);
        let x = content.spans.iter().find(|s| s.mark).unwrap();
        assert!(x.bold && x.underline);
        assert_eq!((x.start_u16, x.end_u16), (5, 6));
        assert!(content.spans.iter().any(|s| s.code));
        assert!(content
            .spans
            .iter()
            .any(|s| s.link_url.as_deref() == Some("https://example.com")));
    }

    #[test]
    fn alerts_strip_marker_and_skip_fixed_titles_in_index() {
        let parsed = md("> [!tip]\n> **测试** 😀\n\n> [!WARNING]\n> careful\n");
        let DocBlock::Alert {
            kind,
            title,
            blocks,
            ..
        } = &parsed.blocks[0]
        else {
            panic!("alert");
        };
        assert_eq!(*kind, AlertKind::Tip);
        assert_eq!(title, "提示");
        let DocBlock::Paragraph { content, .. } = &blocks[0] else {
            panic!("paragraph");
        };
        assert_eq!(content.text, "测试 😀");
        assert!(content.spans.iter().all(|s| s.dim));
        assert!(search_document(&parsed, "[!tip]").is_empty());
        assert!(search_document(&parsed, "提示").is_empty());
        assert_eq!(search_document(&parsed, "careful")[0].top_block_index, 1);
    }

    #[test]
    fn nested_lists_preserve_numbers_tasks_and_leaf_ids() {
        let parsed = md("7. first\n8. second\n   - [x] done\n   - [ ] next\n");
        let DocBlock::List { start, items, .. } = &parsed.blocks[0] else {
            panic!("list");
        };
        assert_eq!(*start, 7);
        assert_eq!(items[1].number, Some(8));
        let hit = &search_document(&parsed, "done")[0];
        assert_eq!(hit.top_block_index, 0);
        assert_eq!(parsed.text_blocks[hit.text_block_id].text, "done");
        let DocBlock::List {
            is_task_list,
            items: nested,
            ..
        } = &items[1].blocks[1]
        else {
            panic!("nested list");
        };
        assert!(*is_task_list);
        assert_eq!(nested[0].task_checked, Some(true));
        let DocBlock::Paragraph { content, .. } = &nested[0].blocks[0] else {
            panic!("task paragraph");
        };
        assert!(content.spans.iter().all(|s| s.dim));
    }

    #[test]
    fn table_cells_and_code_are_separate_search_blocks() {
        let parsed = md("| A | B |\n| :- | -: |\n| **one** | two |\n\n```rust\nlet x = 1;\n```\n");
        let DocBlock::Table {
            headers,
            rows,
            alignments,
            ..
        } = &parsed.blocks[0]
        else {
            panic!("table");
        };
        assert_eq!(alignments, &[ColAlign::Left, ColAlign::Right]);
        assert_ne!(headers[0].text_block_id, rows[0][0].text_block_id);
        assert!(search_document(&parsed, "one two").is_empty());
        assert!(search_document(&parsed, "rust").is_empty());
        assert_eq!(search_document(&parsed, "let")[0].top_block_index, 1);
    }

    #[test]
    fn html_entities_dimensions_and_render_switch() {
        let text = "<div><b>Hi &amp; &#x1F600;</b><br/><kbd>K</kbd><hr><img src='a&amp;b.png' alt='A &quot;B&quot;' width='120' height='40px'></div>";
        let parsed = md(text);
        assert!(parsed
            .text_blocks
            .iter()
            .any(|b| b.text.contains("Hi & 😀")));
        let image = parsed
            .blocks
            .iter()
            .find_map(|block| match block {
                DocBlock::Paragraph {
                    standalone_image: Some(image),
                    ..
                } => Some(image),
                _ => None,
            })
            .unwrap();
        assert_eq!(image.src, "a&b.png");
        assert_eq!(image.alt, "A \"B\"");
        assert_eq!((image.width, image.height), (Some(120.0), Some(40.0)));
        assert!(parsed
            .blocks
            .iter()
            .any(|b| matches!(b, DocBlock::ThematicBreak { .. })));
        assert!(parse_document(text, DocKind::Markdown, false, false)
            .blocks
            .is_empty());
        let inline = parse_document("a <mark>b</mark> c", DocKind::Markdown, false, false);
        assert_eq!(inline.text_blocks[0].text, "a b c");
        assert_eq!(
            decode_entities("&lt; &nbsp; &unknown; &#0; &#128;"),
            "< \u{a0} &unknown; � €"
        );
    }

    #[test]
    fn search_lowercase_expansions_whitespace_and_surrogates() {
        let parsed = md("😀 İX foo\n\tbar ΟΣ\n\nfoo\n\nbar");
        let hits = search_document(&parsed, "i\u{307}x");
        assert_eq!((hits[0].start_u16, hits[0].end_u16), (3, 5));
        assert_eq!(search_document(&parsed, "foo  bar").len(), 1);
        assert_eq!(search_document(&parsed, "ος").len(), 1);
        assert!(search_document(&parsed, "").is_empty());
        assert!(search_document(&parsed, " \t\u{feff}").is_empty());
        let plain = parse_document("😀\u{feff}X\u{0085}Y", DocKind::Text, false, false);
        assert_eq!(plain.char_count_no_ws, 5);
        assert_eq!(
            (
                search_document(&plain, "x")[0].start_u16,
                search_document(&plain, "x")[0].end_u16
            ),
            (3, 4)
        );
    }

    #[test]
    fn cards_merge_heads_preserve_step_numbers_and_anchors() {
        let parsed = md("# Book\n## Chapter\n\nlead\n\n7. first\n8. second\n9. third\n\ntail\n\n## End\n\nfinish");
        let cards = build_cards(&parsed, CardSplit::Step);
        assert_eq!(cards.len(), 4);
        assert_eq!(cards[0].title, "Chapter");
        assert_eq!(cards[0].anchor.i, 0);
        assert_eq!(cards[1].anchor.i, 3);
        assert!((cards[1].anchor.f - 1.0 / 3.0).abs() < 0.00001);
        for k in 0..3 {
            let list = cards[k]
                .blocks
                .iter()
                .find(|b| matches!(b, DocBlock::List { .. }))
                .unwrap();
            let DocBlock::List { start, items, .. } = list else {
                unreachable!();
            };
            assert_eq!(*start, 7 + k as u64);
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].number, Some(7 + k as u64));
            assert_eq!(cards[k].step.as_ref().unwrap().n, k + 1);
        }
        assert!(cards[0]
            .blocks
            .iter()
            .any(|b| matches!(b, DocBlock::Paragraph { content, .. } if content.text == "lead")));
        assert!(cards[2]
            .blocks
            .iter()
            .any(|b| matches!(b, DocBlock::Paragraph { content, .. } if content.text == "tail")));
        assert_eq!(card_for_anchor(&cards, Anchor { i: 3, f: 0.32 }), 1);
        assert_eq!(build_cards(&parsed, CardSplit::Section).len(), 2);
        assert_eq!(block_for_source_offset(&parsed, 0), 0);
        assert_eq!(
            block_for_source_offset(&parsed, usize::MAX),
            parsed.blocks.len() - 1
        );
    }

    #[test]
    fn multiple_step_lists_carry_their_own_lead_and_local_step_count() {
        let parsed = md("# H\n\nintro\n\n1. a\n2. b\n\nbetween\n\n- [ ] c\n- [x] d\n\nlast");
        let cards = build_cards(&parsed, CardSplit::Step);
        assert_eq!(cards.len(), 4);
        for card in &cards {
            assert_eq!(card.step.as_ref().unwrap().total, 2);
            assert!(matches!(
                card.blocks.first(),
                Some(DocBlock::Heading { .. })
            ));
        }
        let has = |card: &CardSpec, text: &str| {
            card.blocks.iter().any(|block| matches!(block, DocBlock::Paragraph { content, .. } if content.text == text))
        };
        assert!(has(&cards[0], "intro"));
        assert!(!has(&cards[1], "between"));
        assert!(has(&cards[2], "between"));
        assert!(!has(&cards[2], "last"));
        assert!(has(&cards[3], "last"));
        assert_eq!(cards[2].step.as_ref().unwrap().n, 1);
        assert!(cards.windows(2).all(|pair| {
            let [a, b] = pair else { unreachable!() };
            a.anchor.i < b.anchor.i || (a.anchor.i == b.anchor.i && a.anchor.f < b.anchor.f)
        }));
        for (index, card) in cards.iter().enumerate() {
            assert_eq!(card_for_anchor(&cards, card.anchor), index);
        }
        let ordinary = md("- a\n- b\n\n1. only");
        assert_eq!(build_cards(&ordinary, CardSplit::Step).len(), 1);
    }

    #[test]
    fn prose_plain_ranges_and_empty_documents() {
        let parsed = parse_document("alpha\r\nbeta\r\n\r\ngamma\n", DocKind::Text, true, false);
        assert_eq!(parsed.text_blocks[0].text, "alpha\r\nbeta");
        assert_eq!(parsed.text_blocks[1].text, "gamma");
        let DocBlock::PlainText {
            mono, source_range, ..
        } = &parsed.blocks[1]
        else {
            panic!("plain text");
        };
        assert!(!mono);
        assert_eq!(source_range, &(15..20));
        assert!(build_cards(&md(""), CardSplit::Step).is_empty());
        assert_eq!(card_for_anchor(&[], Anchor { i: 5, f: 0.5 }), 0);
    }
}
