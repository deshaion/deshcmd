use std::io;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Instant, SystemTime};

use deshcmd_engine::{Entry, TextPreviewReader, TextPreviewWindow, read_pool::Cancellation};
use deshcmd_viewer_host::native::DocumentStyle;
use eframe::egui::{self, Color32, FontId, Id, Rect, Sense, TextEdit, Ui, pos2, vec2};
use egui::text::{LayoutJob, LayoutSection};

use crate::{child, loading::spinner_ready, theme::*};

mod math;

pub(crate) const FONT_SIZE_RANGE: std::ops::RangeInclusive<u32> = 8..=32;
pub(crate) const SELECTION_BG: Color32 = Color32::from_rgb(49, 75, 112);

fn rgb([red, green, blue]: [u8; 3]) -> Color32 {
    Color32::from_rgb(red, green, blue)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct TextPreviewStyle {
    pub font: UiFont,
    pub size: u32,
    pub wrap: bool,
}

impl Default for TextPreviewStyle {
    fn default() -> Self {
        Self {
            font: UiFont::DejaVuSansMono,
            size: 12,
            wrap: false,
        }
    }
}

impl TextPreviewStyle {
    pub fn font_id(self) -> FontId {
        let size = self
            .size
            .clamp(*FONT_SIZE_RANGE.start(), *FONT_SIZE_RANGE.end());
        self.font.font_id(size as f32)
    }

    pub fn scroll_area(self, vertical: bool) -> egui::ScrollArea {
        let area = egui::ScrollArea::new([!self.wrap, vertical]).auto_shrink([false, false]);
        if self.wrap {
            area.horizontal_scroll_offset(0.)
        } else {
            area
        }
    }
}

fn layout_text(ui: &Ui, text: &str, font: &FontId, width: f32) -> Arc<egui::Galley> {
    let mut job = LayoutJob::simple(text.into(), font.clone(), TEXT, width);
    job.keep_trailing_whitespace = true;
    ui.fonts_mut(|fonts| fonts.layout_job(job))
}

pub(crate) fn show_text(
    ui: &mut Ui,
    id: Id,
    text: &str,
    style: TextPreviewStyle,
    visible_only: bool,
) -> Id {
    let font = style.font_id();
    let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, width: f32| {
        layout_text(
            ui,
            text.as_str(),
            &font,
            if style.wrap { width } else { f32::INFINITY },
        )
    };
    show_selectable_text(ui, id, text, font.clone(), visible_only, &mut layouter);
    id
}

pub(crate) fn show_document(
    ui: &mut Ui,
    id: Id,
    blocks: &[deshcmd_viewer_host::native::Block],
    images: &[crate::previews::DocumentImage],
    follow_links: bool,
    style: &DocumentStyle,
) -> (Id, Option<String>) {
    if let Some(background) = style.background {
        ui.painter()
            .rect_filled(ui.clip_rect(), 0., rgb(background));
    }
    let DocumentLayout {
        job,
        lists,
        slots,
        links,
        equations,
    } = document_layout(ui, blocks, images, follow_links, style);
    let mut rich_job = (!slots.is_empty() || !equations.is_empty()).then(|| job.clone());
    let body = document_body_font(ui, style);
    let body_size = body.size;
    let [horizontal, vertical] = style.margins.unwrap_or([12, 8]);
    let open = egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(horizontal as i8, vertical as i8))
        .show(ui, |ui| {
            let mut sizes = Vec::with_capacity(slots.len());
            let mut formulas = Vec::new();
            let mut layouter = |ui: &Ui, _: &dyn egui::TextBuffer, width: f32| {
                let Some(rich_job) = &mut rich_job else {
                    return layout_document(ui, &job, &lists, width, body_size);
                };
                sizes.clear();
                for slot in &slots {
                    let size = slot.texture.size_vec2();
                    let scale = (width.max(1.) / size.x).min(360. / size.y).min(1.);
                    let size = size * scale;
                    rich_job.sections[slot.section].format.line_height = Some(size.y + 4.);
                    sizes.push(size);
                }
                if equations.is_empty() {
                    return layout_document(ui, rich_job, &lists, width, body_size);
                }
                let mut math_job = rich_job.clone();
                formulas = math::substitute(ui, &mut math_job, &job.text, &equations, width);
                let translated: Vec<_> = lists
                    .iter()
                    .map(|list| ListLayout {
                        bytes: math::translated_byte(&formulas, list.bytes.start)
                            ..math::translated_byte(&formulas, list.bytes.end),
                        prefix_end: math::translated_byte(&formulas, list.prefix_end),
                    })
                    .collect();
                let galley = layout_document(ui, &math_job, &translated, width, body_size);
                if let Some(restored) = math::restore(galley, &job, &mut formulas, width) {
                    restored
                } else {
                    formulas.clear();
                    layout_document(ui, rich_job, &lists, width, body_size)
                }
            };
            // Keep the image gaps and captions in the same selectable document.
            let output = show_selectable_text(ui, id, &job.text, body, false, &mut layouter);
            let painter = ui.painter().with_clip_rect(output.text_clip_rect);
            for (slot, size) in slots.iter().zip(sizes) {
                let row = output
                    .galley
                    .pos_from_cursor(egui::text::CCursor::new(slot.character));
                let rect = Rect::from_min_size(output.galley_pos + vec2(0., row.top()), size);
                if output.text_clip_rect.intersects(rect) {
                    painter.image(
                        slot.texture.id(),
                        rect,
                        Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                        Color32::WHITE,
                    );
                }
            }
            math::paint(&painter, output.galley_pos, &formulas);
            if links.is_empty() {
                return None;
            }
            let hovered = output
                .response
                .hovered()
                .then(|| ui.input(|input| input.pointer.hover_pos()))
                .flatten()
                .filter(|position| output.text_clip_rect.contains(*position))
                .and_then(|position| character_at(&output.galley, position - output.galley_pos))
                .and_then(|character| link_at(&job.text, &links, character));
            if hovered.is_some() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if output.response.clicked() {
                return hovered.map(str::to_owned);
            }
            if output.response.has_focus()
                && let Some(cursor) = output.cursor_range.filter(|cursor| cursor.is_empty())
                && let Some(destination) = link_at(&job.text, &links, cursor.primary.index.0)
                && ui.input_mut(|input| {
                    input.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)
                })
            {
                return Some(destination.to_owned());
            }
            None
        })
        .inner;
    (id, open)
}

fn character_at(galley: &egui::Galley, position: egui::Vec2) -> Option<usize> {
    let cursor = galley.cursor_from_pos(position);
    let layout = galley.layout_from_cursor(cursor);
    let row = galley.rows.get(layout.row)?;
    if !row.rect().contains(position.to_pos2()) {
        return None;
    }
    let x = position.x - row.pos.x;
    let column = layout.column.0;
    // A caret rounds to the nearest glyph boundary. The click belongs to the
    // glyph under the pointer, including the right half before that boundary.
    let index = if row.glyphs.get(column).is_none_or(|glyph| x < glyph.pos.x) {
        column.checked_sub(1)?
    } else {
        column
    };
    let glyph = row.glyphs.get(index)?;
    (glyph.pos.x <= x && x < glyph.max_x()).then_some(cursor.index.0.saturating_sub(column - index))
}

fn link_at<'a>(text: &'a str, links: &[LinkLayout], character: usize) -> Option<&'a str> {
    let link = links.get(links.partition_point(|link| link.characters.end <= character))?;
    if !link.characters.contains(&character) {
        return None;
    }
    let destination = &text[link.destination.clone()];
    deshcmd_engine::is_local_document_link(destination).then_some(destination)
}

struct LinkLayout {
    characters: Range<usize>,
    destination: Range<usize>,
}

struct ImageSlot<'a> {
    section: usize,
    character: usize,
    texture: &'a egui::TextureHandle,
}

struct ListLayout {
    bytes: Range<usize>,
    prefix_end: usize,
}

struct DocumentLayout<'a> {
    job: LayoutJob,
    lists: Vec<ListLayout>,
    slots: Vec<ImageSlot<'a>>,
    links: Vec<LinkLayout>,
    equations: Vec<math::Slot>,
}

fn document_layout<'a>(
    ui: &Ui,
    blocks: &[deshcmd_viewer_host::native::Block],
    images: &'a [crate::previews::DocumentImage],
    follow_links: bool,
    style: &DocumentStyle,
) -> DocumentLayout<'a> {
    use deshcmd_viewer_host::native::abi::{
        HEADING_LEVEL_MASK, HEADING_LEVEL_SHIFT, LINK, LINK_TARGET, QUOTE, RULE,
    };
    use deshcmd_viewer_host::native::{
        BlockKind, DISPLAY_MATH, EMPHASIS, INLINE_CODE, INLINE_MATH, STRIKETHROUGH, STRONG,
    };
    use egui::TextStyle;

    let body = document_body_font(ui, style);
    let heading = if style.monospace == Some(true) {
        body.clone()
    } else {
        TextStyle::Heading.resolve(ui.style())
    };
    let monospace = if style.monospace == Some(true) {
        body.clone()
    } else {
        TextStyle::Monospace.resolve(ui.style())
    };
    let mut job = LayoutJob::default();
    let mut lists = Vec::new();
    let mut links = Vec::new();
    let mut counted = (0, 0);
    let mut equations = Vec::new();
    let mut math_budget = math::Budget::default();
    let mut slots = Vec::with_capacity(images.len());
    let mut images = images.iter().peekable();
    let format = |font_id| egui::TextFormat {
        font_id,
        color: style.foreground.map_or(TEXT, rgb),
        ..Default::default()
    };
    for (index, block) in blocks.iter().enumerate() {
        if index > 0 {
            append_document_section(
                &mut job,
                block_separator(&blocks[index - 1], block, style),
                format(body.clone()),
                &equations,
                false,
            );
        }
        if images.peek().is_some_and(|image| image.block == index)
            && let Some(image) = images.next()
        {
            slots.push(ImageSlot {
                section: job.sections.len(),
                character: job.text.chars().count(),
                texture: &image.texture,
            });
            // A dedicated blank line reserves space without adding placeholder glyphs.
            job.append(
                "\n",
                0.,
                egui::TextFormat {
                    line_height: Some(1.),
                    ..format(body.clone())
                },
            );
        }
        let mut base = match block.kind {
            BlockKind::Heading => format(heading.clone()),
            BlockKind::Code => format(monospace.clone()),
            BlockKind::Paragraph
            | BlockKind::ListItem
            | BlockKind::ListLine
            | BlockKind::Image(_) => format(body.clone()),
        };
        let code_color = rgb(style.code.unwrap_or([164, 211, 153]));
        match block.kind {
            BlockKind::Heading => {
                let level = block.runs.first().map_or(0, |run| {
                    (run.styles & HEADING_LEVEL_MASK) >> HEADING_LEVEL_SHIFT
                });
                let index = level.saturating_sub(1) as usize;
                base.color = style.heading_colors.map_or_else(
                    || {
                        if index == 0 {
                            Color32::from_rgb(244, 151, 178)
                        } else {
                            Color32::from_rgb(241, 185, 139)
                        }
                    },
                    |colors| rgb(colors[index]),
                );
                if level != 0 || style.heading_percent.is_some() {
                    let sizes = style
                        .heading_percent
                        .unwrap_or([145, 128, 117, 110, 105, 100]);
                    base.font_id.size = body.size * f32::from(sizes[index]) / 100.;
                }
                strong_text_format(&mut base);
            }
            BlockKind::Code => {
                base.color = code_color;
                if style.shade_code.unwrap_or(true) {
                    base.background = LINE;
                }
            }
            _ => {}
        }

        let block_start = job.text.len();
        let marker_color = rgb(style.link.unwrap_or([139, 188, 225]));
        let marker_format = egui::TextFormat {
            color: marker_color,
            ..base.clone()
        };
        let marker_end = if block.kind == BlockKind::ListLine {
            list_marker_end(&block.text)
        } else {
            0
        };
        if block.kind == BlockKind::ListItem {
            job.append("• ", 0., marker_format.clone());
        }
        let text_start = job.text.len();
        let mut append = |range: Range<usize>, style: &egui::TextFormat, math_flags: u32| {
            let split = marker_end.clamp(range.start, range.end);
            if range.start < split {
                job.append(&block.text[range.start..split], 0., marker_format.clone());
            }
            if split < range.end {
                let text = &block.text[split..range.end];
                let mut equation_slot = false;
                if math_flags != 0 && split == range.start {
                    let display = math_flags & DISPLAY_MATH != 0;
                    if let Some(equation) = math::get(
                        &mut math_budget,
                        ui,
                        text,
                        display,
                        &style.font_id,
                        style.color,
                    ) {
                        equation_slot = true;
                        equations.push(math::Slot {
                            section: job.sections.len(),
                            equation,
                            display,
                        });
                    }
                }
                append_document_section(&mut job, text, style.clone(), &equations, equation_slot);
            }
        };
        let mut start = 0;
        for run in &block.runs {
            let range = run.start as usize..run.end as usize;
            append(start..range.start, &base, 0);
            let mut styled = base.clone();
            styled.italics = run.styles & EMPHASIS != 0;
            if run.styles & (QUOTE | RULE) != 0 && block.kind == BlockKind::Paragraph {
                styled.color = rgb(style.quote.unwrap_or([153, 189, 184]));
            }
            if run.styles & INLINE_CODE != 0 {
                styled.font_id = monospace.clone();
                styled.font_id.size = base.font_id.size;
                if style.shade_code.unwrap_or(true) {
                    styled.background = LINE;
                }
                styled.color = code_color;
            }
            if run.styles & STRONG != 0
                && (block.kind != BlockKind::Heading || run.styles & INLINE_CODE != 0)
            {
                strong_text_format(&mut styled);
                if block.kind != BlockKind::Heading && run.styles & INLINE_CODE == 0 {
                    styled.color = rgb(style.strong.unwrap_or([244, 151, 178]));
                }
            }
            if run.styles & LINK != 0 {
                styled.color = marker_color;
                styled.underline = egui::Stroke::new(1., styled.color);
            }
            if run.styles & STRIKETHROUGH != 0 {
                styled.strikethrough = egui::Stroke::new(1., styled.color);
            }
            if run.styles & LINK_TARGET != 0
                && let Some(color) = style.destination
            {
                styled.color = rgb(color);
            }
            if run.styles & RULE != 0
                && let Some(color) = style.divider
            {
                // Keep the original divider selectable while painting one continuous stroke.
                styled.strikethrough = egui::Stroke::new(1., rgb(color));
                styled.color = Color32::TRANSPARENT;
            }
            start = range.end;
            append(range, &styled, run.styles & (INLINE_MATH | DISPLAY_MATH));
        }
        append(start..block.text.len(), &base, 0);

        if follow_links {
            for (index, run) in block.runs.iter().enumerate() {
                if run.styles & LINK_TARGET == 0 {
                    continue;
                }
                let start = run.start as usize;
                let end = text_start + run.end as usize;
                let mut label = start;
                if start >= 2 && block.text.as_bytes()[start - 2..start] == *b" (" {
                    let mut label_start = start - 2;
                    for previous in block.runs[..index].iter().rev() {
                        if previous.end as usize != label_start
                            || previous.styles & (LINK | LINK_TARGET) != LINK
                        {
                            break;
                        }
                        label_start = previous.start as usize;
                    }
                    if label_start < start - 2 {
                        label = label_start;
                    }
                }
                let label = (text_start + label).max(counted.0);
                let start_character = counted.1 + job.text[counted.0..label].chars().count();
                let end_character = start_character + job.text[label..end].chars().count();
                counted = (end, end_character);
                links.push(LinkLayout {
                    characters: start_character..end_character,
                    destination: text_start + start..end,
                });
            }
        }

        if matches!(block.kind, BlockKind::ListItem | BlockKind::ListLine) {
            let text = &job.text[block_start..];
            let prefix = list_marker_end(text);
            if prefix > 0 && prefix < text.len() {
                lists.push(ListLayout {
                    bytes: block_start..job.text.len(),
                    prefix_end: block_start + prefix,
                });
            }
        }
    }
    job.keep_trailing_whitespace = true;
    DocumentLayout {
        job,
        lists,
        slots,
        links,
        equations,
    }
}

fn append_document_section(
    job: &mut LayoutJob,
    text: &str,
    format: egui::TextFormat,
    equations: &[math::Slot],
    is_equation: bool,
) {
    let follows_equation = equations
        .last()
        .is_some_and(|slot| slot.section + 1 == job.sections.len());
    if is_equation || follows_equation {
        // Keep each equation in its own section, including when a block
        // separator has the same text format as the equation.
        let start = job.text.len();
        job.text.push_str(text);
        job.sections.push(LayoutSection {
            leading_space: 0.,
            byte_range: start.into()..job.text.len().into(),
            format,
        });
    } else {
        job.append(text, 0., format);
    }
}

fn list_marker_end(text: &str) -> usize {
    let Some((marker, item)) = text.trim_start_matches(' ').split_once(' ') else {
        return 0;
    };
    if !marker.contains(['\n', '\r', '\t']) && !item.is_empty() {
        text.len() - item.trim_start_matches(' ').len()
    } else {
        0
    }
}

fn layout_document(
    ui: &Ui,
    job: &LayoutJob,
    lists: &[ListLayout],
    width: f32,
    min_item_width: f32,
) -> Arc<egui::Galley> {
    let mut layout = job.clone();
    layout.wrap.max_width = width;
    if lists.is_empty() {
        return ui.fonts_mut(|fonts| fonts.layout_job(layout));
    }

    let pixels_per_point = ui.ctx().pixels_per_point();
    ui.fonts_mut(|fonts| {
        let mut galleys = Vec::new();
        let mut start = 0;
        for list in lists {
            if start < list.bytes.start {
                // Galley::concat accounts for one newline between its children.
                galleys.push(fonts.layout_job(layout_slice(
                    job,
                    start..list.bytes.start - 1,
                    width,
                )));
            }
            let prefix = layout_slice(job, list.bytes.start..list.prefix_end, f32::INFINITY);
            let indent = fonts
                .layout_job(prefix)
                .size()
                .x
                .min((width - min_item_width).max(0.));
            let mut item = layout_slice(job, list.bytes.clone(), width - indent);
            // Reserve width for the indent on every row, then hang the marker
            // to the left of that inset on the first row only.
            item.sections[0].leading_space = -indent;
            let mut galley = fonts.layout_job(item);
            if indent > 0. {
                for row in &mut Arc::make_mut(&mut galley).rows {
                    row.pos.x += indent;
                }
            }
            galleys.push(galley);
            start = list.bytes.end + 1;
        }
        if start <= job.text.len() {
            galleys.push(fonts.layout_job(layout_slice(job, start..job.text.len(), width)));
        }
        Arc::new(egui::Galley::concat(
            Arc::new(layout),
            &galleys,
            pixels_per_point,
        ))
    })
}

fn layout_slice(job: &LayoutJob, bytes: Range<usize>, width: f32) -> LayoutJob {
    let mut slice = LayoutJob {
        text: job.text[bytes.clone()].into(),
        keep_trailing_whitespace: job.keep_trailing_whitespace,
        ..Default::default()
    };
    slice.wrap.max_width = width;
    let start = job
        .sections
        .partition_point(|section| section.byte_range.end.0 <= bytes.start);
    for section in &job.sections[start..] {
        let range = &section.byte_range;
        if range.start.0 >= bytes.end {
            break;
        }
        let start = range.start.0.saturating_sub(bytes.start);
        let end = range.end.0.min(bytes.end) - bytes.start;
        slice.sections.push(LayoutSection {
            leading_space: 0.,
            byte_range: start.into()..end.into(),
            format: section.format.clone(),
        });
    }
    slice
}

fn document_body_font(ui: &Ui, style: &DocumentStyle) -> FontId {
    let mut body = egui::TextStyle::Body.resolve(ui.style());
    if let Some(size) = style.font_size {
        body.size = f32::from(size);
    }
    match style.monospace {
        Some(true) => FontId::monospace(body.size),
        Some(false) => FontId::proportional(body.size),
        None => body,
    }
}

fn block_separator(
    before: &deshcmd_viewer_host::native::Block,
    after: &deshcmd_viewer_host::native::Block,
    style: &DocumentStyle,
) -> &'static str {
    use deshcmd_viewer_host::native::BlockKind::{ListItem, ListLine};
    if matches!(before.kind, ListItem | ListLine)
        && matches!(after.kind, ListItem | ListLine)
        && (!style.space_lists.unwrap_or(false) || after.text.starts_with(' '))
    {
        "\n"
    } else {
        "\n\n"
    }
}

type TextLayouter<'a> =
    dyn FnMut(&Ui, &dyn egui::TextBuffer, f32) -> std::sync::Arc<egui::Galley> + 'a;

fn show_selectable_text(
    ui: &mut Ui,
    id: Id,
    mut text: &str,
    font: FontId,
    visible_only: bool,
    layouter: &mut TextLayouter<'_>,
) -> egui::widgets::text_edit::TextEditOutput {
    let previous_selection =
        TextEdit::load_state(ui.ctx(), id).and_then(|state| state.cursor.char_range());
    ui.visuals_mut().selection.bg_fill = SELECTION_BG;
    ui.visuals_mut().selection.stroke.color = TEXT;
    let mut output = TextEdit::multiline(&mut text)
        .id(id)
        .font(font.clone())
        .layouter(layouter)
        .frame(egui::Frame::NONE)
        .margin(0)
        .desired_rows(1)
        .desired_width(f32::INFINITY)
        .return_key(None)
        .show(ui);
    let response = &output.response;
    // TextEdit collapses the selection on a secondary press or when the menu takes focus.
    let secondary_press = response.contains_pointer()
        && ui.input(|input| input.pointer.button_pressed(egui::PointerButton::Secondary));
    if (secondary_press || response.context_menu_opened())
        && previous_selection != output.state.cursor.char_range()
    {
        output.state.cursor.set_char_range(previous_selection);
        output.state.clone().store(ui.ctx(), id);
    }
    if response.secondary_clicked() {
        response.request_focus();
    }
    response.context_menu(|ui| {
        let selection = output
            .state
            .cursor
            .range(&output.galley)
            .filter(|range| !range.is_empty());
        let copy = ui.add_enabled(selection.is_some(), egui::Button::new("Copy to Clipboard"));
        if copy.clicked()
            && let Some(range) = selection
        {
            ui.ctx().copy_text(range.slice_str(text).to_owned());
            response.request_focus();
            ui.close();
        }
        let select_all = if visible_only {
            "Select All Visible Text"
        } else {
            "Select All"
        };
        if ui.button(select_all).clicked() {
            output
                .state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::select_all_str(text)));
            output.state.clone().store(ui.ctx(), id);
            response.request_focus();
            ui.close();
        }
    });
    output
}

pub(crate) struct LargeTextView {
    path: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
    requests: mpsc::Sender<u64>,
    cancel: Cancellation,
    results: mpsc::Receiver<io::Result<TextPreviewWindow>>,
    initial_started: Option<Instant>,
    loading_since: Option<Instant>,
    requested: Option<u64>,
    failed: bool,
    window: Option<TextPreviewWindow>,
    displayed_text: Option<(u64, usize, u64, usize)>,
    offset: u64,
    wrapped_row: usize,
    wheel_remainder: f32,
    thumb_grab: f32,
}

impl Drop for LargeTextView {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl LargeTextView {
    pub fn new(entry: &Entry, ctx: egui::Context, initial_started: Option<Instant>) -> Self {
        let (requests, read) = mpsc::channel();
        let (write, results) = mpsc::channel();
        let path = entry.path.clone();
        let len = entry.size;
        let cancel = Cancellation::default();
        let read_cancel = cancel.clone();
        std::thread::spawn(move || {
            let mut reader = None;
            while let Ok(block) = read.recv() {
                let result = (|| {
                    read_cancel.check()?;
                    if reader.is_none() {
                        reader = Some(TextPreviewReader::open(&path, len)?);
                    }
                    reader
                        .as_mut()
                        .unwrap()
                        .read_window_cancellable(block, &read_cancel)
                })();
                if read_cancel.cancelled() {
                    break;
                }
                let failed = result.is_err();
                if write.send(result).is_err() {
                    break;
                }
                ctx.request_repaint();
                if failed {
                    break;
                }
            }
        });
        Self {
            path: entry.path.clone(),
            modified: entry.modified,
            len,
            requests,
            cancel,
            results,
            initial_started,
            loading_since: None,
            requested: None,
            failed: false,
            window: None,
            displayed_text: None,
            offset: 0,
            wrapped_row: 0,
            wheel_remainder: 0.,
            thumb_grab: 0.,
        }
    }

    pub fn matches(&self, entry: &Entry) -> bool {
        self.path == entry.path && self.modified == entry.modified && self.len == entry.size
    }

    fn request_window(&mut self, offset: u64) {
        let block = TextPreviewReader::block(offset);
        if self.loading_since.is_none() && self.requested != Some(block) {
            if self.requests.send(block).is_err() {
                self.failed = true;
                return;
            }
            self.requested = Some(block);
            self.loading_since = Some(self.initial_started.take().unwrap_or_else(Instant::now));
        }
    }

    pub fn show(&mut self, ui: &mut Ui, style: TextPreviewStyle) -> Option<Id> {
        if self.loading_since.is_some() {
            match self.results.try_recv() {
                Ok(Ok(window)) => {
                    self.window = Some(window);
                    self.loading_since = None;
                }
                Ok(Err(_)) | Err(mpsc::TryRecvError::Disconnected) => self.failed = true,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if self.failed {
            ui.label(label("Could not read the file in Quick View.", 13., SUB));
            return None;
        }

        let rect = ui.available_rect_before_wrap();
        if rect.width() <= 14. || rect.height() <= 0. {
            return None;
        }
        let bar = Rect::from_min_max(pos2(rect.right() - 10., rect.top()), rect.max);
        let viewport = Rect::from_min_max(rect.min, pos2(bar.left() - 4., rect.bottom()));
        let font = style.font_id();
        let row_height = ui.fonts_mut(|fonts| fonts.row_height(&font));
        let visible = ((viewport.height() - 12.) / row_height).floor().max(1.) as usize;
        let offset = self.offset;
        // Keep the file position in bytes and lay out only the rows we visit.
        let mut visible_text = None;
        let mut at_end = false;
        if let Some(window) = &self.window
            && window.bytes.contains(&offset)
            && !window.rows.is_empty()
        {
            let row = window
                .rows
                .partition_point(|(start, _)| *start <= offset)
                .saturating_sub(1);
            let layout_row =
                |row: usize| layout_text(ui, &window.rows[row].1, &font, viewport.width().max(24.));
            let row_count = |row| {
                if style.wrap {
                    layout_row(row).rows.len()
                } else {
                    1
                }
            };
            let last = window.rows.len() - 1;
            let end = (last, row_count(last) - 1);
            let move_rows = |top: (usize, usize), delta| {
                if style.wrap {
                    move_visual_rows(top, delta, end, row_count)
                } else {
                    (top.0.saturating_add_signed(delta).min(last), 0)
                }
            };
            let mut top = (row, self.wrapped_row.min(row_count(row) - 1));
            if offset == self.len - 1 && window.bytes.end == self.len {
                top = end;
            }
            if ui.rect_contains_pointer(rect) {
                let wheel = ui.input_mut(|input| std::mem::take(&mut input.smooth_scroll_delta.y));
                self.wheel_remainder -= wheel / row_height;
                let steps = self.wheel_remainder.trunc();
                self.wheel_remainder -= steps;
                let steps = if style.wrap {
                    (steps as isize).clamp(-(visible as isize), visible as isize)
                } else {
                    steps as isize
                };
                top = move_rows(top, steps);
            }
            let screen_rows = visible.saturating_sub(1) as isize;
            if window.bytes.end == self.len {
                let max_top = move_rows(end, -screen_rows);
                top = top.min(max_top);
                at_end = top == max_top && top != (0, 0);
            }
            self.offset = window.rows[top.0].0;
            self.wrapped_row = top.1;

            let bottom = move_rows(top, screen_rows);
            let start = if top.1 > 0 {
                visual_row_byte(&window.rows[top.0].1, &layout_row(top.0), top.1)
            } else {
                0
            };
            let final_line = &window.rows[bottom.0].1;
            let finish = if bottom.1 + 1 < row_count(bottom.0) {
                visual_row_byte(final_line, &layout_row(bottom.0), bottom.1 + 1)
            } else {
                final_line.len()
            };
            let mut text = String::new();
            for (index, (_, line)) in window.rows[top.0..=bottom.0].iter().enumerate() {
                if index != 0 {
                    text.push('\n');
                }
                let from = if index == 0 { start } else { 0 };
                let to = if top.0 + index == bottom.0 {
                    finish
                } else {
                    line.len()
                };
                text.push_str(&line[from..to]);
            }
            visible_text = Some(((self.offset, start, window.rows[bottom.0].0, finish), text));
        }

        let jump = self.scrollbar(ui, bar, at_end);
        if let Some(offset) = jump {
            self.offset = offset;
            self.wrapped_row = 0;
            self.wheel_remainder = 0.;
            ui.ctx().request_repaint();
        }
        // A jump into the current window can be rendered on the next frame.
        // Requesting a neighboring window also preloads the next and previous blocks.
        self.request_window(self.offset);
        let mut contents = child(
            ui,
            ui.scope_id().with("large text rows"),
            viewport,
            egui::Layout::top_down(egui::Align::Min),
        );
        if let Some((range, text)) = visible_text {
            let id = contents.scope_id().with((&self.path, "text"));
            if self.displayed_text != Some(range) {
                TextEdit::store_state(ui.ctx(), id, Default::default());
                self.displayed_text = Some(range);
            }
            return Some(
                style
                    .scroll_area(false)
                    .id_salt(&self.path)
                    .show(&mut contents, |ui| show_text(ui, id, &text, style, true))
                    .inner,
            );
        } else if self
            .loading_since
            .is_some_and(|started| spinner_ready(ui.ctx(), started))
        {
            contents.spinner();
        }
        None
    }

    fn scrollbar(&mut self, ui: &mut Ui, bar: Rect, at_end: bool) -> Option<u64> {
        let response = ui.interact(
            bar,
            ui.scope_id().with("large text scrollbar"),
            Sense::click_and_drag(),
        );
        let thumb_height = 30_f32.min(bar.height());
        let travel = (bar.height() - thumb_height).max(1.);
        let fraction = if at_end {
            1.
        } else {
            (self.offset as f64 / (self.len - 1) as f64) as f32
        };
        let thumb = Rect::from_min_size(
            pos2(bar.left(), bar.top() + fraction * travel),
            vec2(bar.width(), thumb_height),
        );
        if response.drag_started()
            && let Some(press) = ui.input(|input| input.pointer.press_origin())
        {
            self.thumb_grab = if thumb.contains(press) {
                press.y - thumb.top()
            } else {
                thumb_height / 2.
            };
        }
        ui.painter().rect_filled(bar, 4., LINE);
        ui.painter().rect_filled(
            thumb,
            4.,
            if response.hovered() || response.dragged() {
                SUB
            } else {
                MUTED
            },
        );
        if (response.drag_started()
            || response.drag_stopped()
            || response.dragged() && ui.input(|input| input.pointer.delta().y != 0.)
            || response.clicked()
                && !response
                    .interact_pointer_pos()
                    .is_some_and(|p| thumb.contains(p)))
            && let Some(pointer) = response.interact_pointer_pos()
        {
            let grab = if response.clicked() {
                thumb_height / 2.
            } else {
                self.thumb_grab
            };
            let fraction = ((pointer.y - bar.top() - grab) / travel).clamp(0., 1.);
            return Some((f64::from(fraction) * (self.len - 1) as f64).round() as u64);
        }
        None
    }
}

fn move_visual_rows(
    (mut row, visual): (usize, usize),
    delta: isize,
    end: (usize, usize),
    row_count: impl Fn(usize) -> usize,
) -> (usize, usize) {
    let mut visual = visual as isize + delta;
    while visual < 0 {
        if row == 0 {
            return (0, 0);
        }
        row -= 1;
        visual += row_count(row) as isize;
    }
    loop {
        let count = row_count(row) as isize;
        if visual < count {
            return (row, visual as usize);
        }
        if row == end.0 {
            return end;
        }
        row += 1;
        visual -= count;
    }
}

fn visual_row_byte(text: &str, galley: &egui::Galley, row: usize) -> usize {
    let chars = galley.rows[..row]
        .iter()
        .map(|row| row.char_count_excluding_newline().0)
        .sum();
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(index, _)| index)
}

#[cfg(test)]
mod tests;
