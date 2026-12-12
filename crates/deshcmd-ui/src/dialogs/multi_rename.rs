use std::ops::Range;
use std::path::PathBuf;

use deshcmd_engine::multi_rename::{
    DEFAULT_PATTERN, Pattern, PreviewRow, Replacement, Selection, replacement_spans,
};
use eframe::egui::{self, Align, Key, Layout, Modifiers, Popup, TextEdit, Ui, Vec2};
use egui_extras::{Column, TableBuilder};

use crate::theme::{ACCENT, BASE, Icon, SUB, TEXT, action, icon_button, label};

const PATTERN_HISTORY_LIMIT: usize = 15;

type RenamePairs = Vec<(PathBuf, PathBuf)>;

pub(super) enum Outcome {
    Open,
    Close,
    Rename(RenamePairs),
}

pub(super) struct Editor {
    expression: String,
    selection: Option<Result<Selection, String>>,
    preview: Result<Vec<PreviewRow>, String>,
    completion: Option<Completion>,
    rule: Option<RuleEdit>,
    cursor: Option<usize>,
    resize_origin: Option<Vec2>,
}

struct RuleEdit {
    span: Range<usize>,
    rule: Replacement,
    anchor: egui::Pos2,
    focus: bool,
}

struct Completion {
    span: Range<usize>,
    choices: Vec<Choice>,
    selected: usize,
}

type Choice = (&'static str, &'static str, &'static str);

const VARIABLES: &[Choice] = &[
    ("N", "Original name", "photo"),
    ("E", "Extension", "jpg"),
    ("F", "Full filename", "photo.jpg"),
    ("P", "Parent folder", "Vacation"),
    ("C", "Counter", "1"),
    ("D", "Modification date", "2026-12-10"),
    ("T", "Modification time", "17-30-00"),
    ("CD", "Creation date", "2026-12-01"),
];
const SUBSTRINGS: &[Choice] = &[
    ("3", "From the third character", "oto"),
    ("1:5", "First five characters", "photo"),
    ("3:4", "Up to four characters from position three", "oto"),
    ("-3", "Last three characters", "oto"),
];
const PARENT: &[Choice] = &[
    ("2", "Second-level parent", "Pictures"),
    ("1:5", "First five characters", "Vacat"),
    ("-3", "Last three characters", "ion"),
];
const COUNTERS: &[Choice] = &[
    ("001", "Padded counter", "001, 002, 003"),
    ("010", "Start at ten", "010, 011, 012"),
    ("001:5", "Increment by five", "001, 006, 011"),
];
const TRANSFORMS: &[Choice] = &[
    ("upper", "Uppercase", "PHOTO"),
    ("lower", "Lowercase", "photo"),
    ("title", "Title case", "My Photo"),
    ("trim", "Trim whitespace", "photo"),
    ("capitalize", "Capitalize first character", "Photo"),
];

fn primary_button(caption: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(label(caption.into(), 14., BASE).strong())
        .fill(ACCENT)
        .stroke(egui::Stroke::NONE)
}

fn escaped(text: &str, index: usize) -> bool {
    text.as_bytes()[..index]
        .iter()
        .rev()
        .take_while(|&&byte| byte == b'\\')
        .count()
        % 2
        != 0
}

fn completion(text: &str, caret: usize) -> Option<Completion> {
    let (open, delimiter) = text[..caret]
        .rmatch_indices(['[', ']'])
        .find(|(i, _)| !escaped(text, *i))?;
    if delimiter != "["
        || replacement_spans(text)
            .iter()
            .any(|(span, _)| span.contains(&open))
    {
        return None;
    }
    let query = &text[open + 1..caret];
    let (offset, choices) = if let Some((prefix, _)) = query.rsplit_once('|') {
        (prefix.len() + 1, TRANSFORMS)
    } else if let Some((name, _)) = query.split_once(':') {
        let choices = match name.to_ascii_uppercase().as_str() {
            "C" => COUNTERS,
            "P" => PARENT,
            "N" | "E" | "F" | "D" | "T" | "CD" => SUBSTRINGS,
            _ => return None,
        };
        (name.len() + 1, choices)
    } else {
        (0, VARIABLES)
    };
    let query = query[offset..].to_lowercase();
    let choices: Vec<_> = choices
        .iter()
        .copied()
        .filter(|(key, description, _)| {
            key.to_lowercase().contains(&query) || description.to_lowercase().contains(&query)
        })
        .collect();
    if choices.is_empty() {
        return None;
    }
    let end = text[caret..]
        .find([']', '[', '{'])
        .filter(|&end| &text[caret + end..caret + end + 1] == "]")
        .map_or(caret, |end| caret + end + 1);
    Some(Completion {
        span: open + 1 + offset..end,
        choices,
        selected: 0,
    })
}

fn remember_pattern(history: &mut Vec<String>, expression: &str) {
    history.retain(|pattern| pattern != expression);
    history.insert(0, expression.to_owned());
    history.truncate(PATTERN_HISTORY_LIMIT);
}

impl Editor {
    pub(super) fn new() -> Self {
        Self {
            expression: DEFAULT_PATTERN.into(),
            selection: None,
            preview: Ok(Vec::new()),
            completion: None,
            rule: None,
            cursor: Some(DEFAULT_PATTERN.chars().count()),
            resize_origin: None,
        }
    }

    pub(super) fn loaded(&mut self, selection: std::io::Result<Selection>) {
        self.selection = Some(selection.map_err(|error| error.to_string()));
        self.refresh();
    }

    fn refresh(&mut self) {
        self.preview = match &self.selection {
            Some(Ok(selection)) => {
                Pattern::parse(&self.expression).and_then(|pattern| selection.preview(&pattern))
            }
            Some(Err(error)) => Err(error.clone()),
            None => Ok(Vec::new()),
        };
    }

    fn replace(&mut self, span: Range<usize>, text: &str) {
        self.cursor = Some(self.expression[..span.start].chars().count() + text.chars().count());
        self.expression.replace_range(span, text);
        self.refresh();
    }

    fn choose(&mut self, completion: Completion) {
        let choice = completion.choices[completion.selected].0;
        self.replace(completion.span, &format!("{choice}]"));
    }

    fn pattern(&mut self, ui: &mut Ui, history: &[String], insert_token: bool) {
        let id = ui.scope_id().with("expression");
        // Handle popup keys before the focused text edit does.
        if let Some(mut menu) = self.completion.take() {
            let (up, down, enter, escape) = ui.input_mut(|input| {
                (
                    input.consume_key(Modifiers::NONE, Key::ArrowUp),
                    input.consume_key(Modifiers::NONE, Key::ArrowDown),
                    input.consume_key(Modifiers::NONE, Key::Enter),
                    input.consume_key(Modifiers::NONE, Key::Escape),
                )
            });
            if enter {
                self.choose(menu);
            } else if !escape {
                let count = menu.choices.len();
                if up {
                    menu.selected = (menu.selected + count - 1) % count;
                }
                if down {
                    menu.selected = (menu.selected + 1) % count;
                }
                self.completion = Some(menu);
            }
        }
        let typed_brace = ui.input(|input| {
            input
                .events
                .iter()
                .any(|event| matches!(event, egui::Event::Text(text) if text == "{"))
        });
        let row = ui.horizontal(|ui| {
            let recent = icon_button(
                ui,
                Icon::ChevronDown,
                "Recent patterns",
                self.rule.is_none() && !history.is_empty(),
            );
            let popup_id = id.with("history");
            if recent.clicked() {
                Popup::toggle_id(ui.ctx(), popup_id);
                self.completion = None;
            }
            TextEdit::singleline(&mut self.expression)
                .id(id)
                .interactive(self.rule.is_none())
                .font(egui::TextStyle::Monospace)
                .desired_width(f32::INFINITY)
                .show(ui)
        });
        let mut edit = row.inner;
        let frame = egui::Frame::popup(ui.style());
        Popup::new(
            id.with("history"),
            ui.ctx().clone(),
            row.response.rect,
            ui.layer_id(),
        )
        .open_memory(None)
        .frame(frame)
        .gap(3.)
        .show(|ui| {
            ui.set_width((row.response.rect.width() - frame.total_margin().sum().x).max(1.));
            egui::ScrollArea::vertical()
                .max_height(320.)
                .show(ui, |ui| {
                    for pattern in history.iter().take(PATTERN_HISTORY_LIMIT) {
                        let caption = egui::RichText::new(pattern).monospace();
                        if ui
                            .add(
                                egui::Button::selectable(pattern == &self.expression, caption)
                                    .truncate()
                                    .min_size(egui::vec2(ui.available_width(), 0.)),
                            )
                            .on_hover_text(pattern)
                            .clicked()
                        {
                            self.completion = None;
                            self.replace(0..self.expression.len(), pattern);
                            ui.close();
                        }
                    }
                });
        });
        if let Some(index) = self.cursor.take() {
            edit.response.request_focus();
            let cursor = egui::text::CCursor::new(index);
            edit.state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(cursor)));
            edit.state.store(ui.ctx(), id);
            edit.cursor_range = Some(egui::text::CCursorRange::one(cursor));
        }
        let cursor = edit
            .cursor_range
            .map(|range| range.primary)
            .unwrap_or_default();
        let byte = self
            .expression
            .char_indices()
            .nth(cursor.index.into())
            .map_or(self.expression.len(), |(byte, _)| byte);
        let caret = edit
            .galley
            .pos_from_cursor(cursor)
            .translate(edit.galley_pos.to_vec2())
            .intersect(edit.text_clip_rect);
        let anchor = egui::pos2(
            caret
                .left()
                .clamp(edit.text_clip_rect.left(), edit.text_clip_rect.right()),
            caret.bottom(),
        );
        if edit.response.changed() {
            self.refresh();
            if typed_brace
                && byte > 0
                && self.expression.as_bytes()[byte - 1] == b'{'
                && !escaped(&self.expression, byte - 1)
                && !replacement_spans(&self.expression)
                    .iter()
                    .any(|(span, _)| span.contains(&(byte - 1)))
            {
                self.rule = Some(RuleEdit {
                    span: byte - 1..byte,
                    rule: Replacement::default(),
                    anchor,
                    focus: true,
                });
                self.completion = None;
            } else if self.rule.is_none() {
                self.completion = completion(&self.expression, byte);
            }
        } else if self.completion.is_some() {
            let previous = self.completion.take();
            self.completion = completion(&self.expression, byte).map(|mut menu| {
                if let Some(previous) = previous
                    && menu.span == previous.span
                    && menu.choices == previous.choices
                {
                    menu.selected = previous.selected;
                }
                menu
            });
        }
        if let Some(mut menu) = self.completion.take() {
            let mut picked = false;
            Popup::new(
                id.with("completion"),
                ui.ctx().clone(),
                anchor,
                ui.layer_id(),
            )
            .gap(4.)
            .show(|ui| {
                ui.set_min_width(300.);
                for (index, (key, description, example)) in menu.choices.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui
                            .selectable_label(
                                menu.selected == index,
                                format!("{key}   {description}"),
                            )
                            .clicked()
                        {
                            menu.selected = index;
                            picked = true;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(label(*example, 12., SUB));
                        });
                    });
                }
                ui.separator();
                ui.label(label(
                    "Up/Down to navigate, Enter to select, Esc to dismiss",
                    12.,
                    SUB,
                ));
            });
            if picked {
                self.choose(menu);
            } else if edit.response.has_focus() {
                self.completion = Some(menu);
            }
        }

        if insert_token && self.rule.is_none() {
            self.replace(byte..byte, "[");
            self.completion = completion(&self.expression, byte + 1);
        }
        let chips = replacement_spans(&self.expression);
        egui::ScrollArea::horizontal()
            .id_salt("replacement chips")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (span, rule) in chips {
                        let caption =
                            format!("{} → {} {}", rule.find, rule.replace, rule.modifiers());
                        let button = ui
                            .add(
                                egui::Button::new(
                                    label(caption.trim_end(), 13., ACCENT).monospace(),
                                )
                                .truncate(),
                            )
                            .on_hover_text(rule.expression());
                        if button.clicked() {
                            self.rule = Some(RuleEdit {
                                span,
                                rule,
                                anchor: button.rect.left_bottom(),
                                focus: true,
                            });
                            self.completion = None;
                        }
                    }
                    let add = ui.button("+ Replace");
                    if add.clicked() {
                        let end = self.expression.len();
                        self.rule = Some(RuleEdit {
                            span: end..end,
                            rule: Replacement::default(),
                            anchor: add.rect.left_bottom(),
                            focus: true,
                        });
                        self.completion = None;
                    }
                });
            });
        ui.label(label(
            "Type [ for variables, { for replacements, inside [ ] : for options or | for transformations.",
            13.,
            SUB,
        ));
        if let Some(mut rule) = self.rule.take() {
            let escape = ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
            let mut applied = false;
            let mut removed = false;
            let mut closed = escape;
            let focus = std::mem::take(&mut rule.focus);
            let mut open = true;
            if !escape {
                Popup::new(
                    id.with("rule"),
                    ui.ctx().clone(),
                    rule.anchor,
                    ui.layer_id(),
                )
                .gap(4.)
                .open_bool(&mut open)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    ui.set_width(380.);
                    ui.horizontal(|ui| {
                        ui.strong("Replacement rule");
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            closed |= ui
                                .button("×")
                                .on_hover_text("Close replacement editor")
                                .clicked();
                        });
                    });
                    ui.columns(2, |columns| {
                        columns[0].label("Find");
                        let find = columns[0].text_edit_singleline(&mut rule.rule.find);
                        if focus {
                            find.request_focus();
                        }
                        columns[1].label("Replace with");
                        columns[1].text_edit_singleline(&mut rule.rule.replace);
                    });
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut rule.rule.regex, "Regular expression");
                        ui.checkbox(&mut rule.rule.match_case, "Match case");
                    });
                    let validation = rule.rule.validate();
                    if let Err(error) = &validation
                        && !rule.rule.find.is_empty()
                    {
                        ui.label(egui::RichText::new(error).color(ui.visuals().error_fg_color));
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        if rule.span.start != rule.span.end
                            && self.expression.get(rule.span.clone()) != Some("{")
                        {
                            removed = ui.button("Remove").clicked();
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            applied = ui
                                .add_enabled(validation.is_ok(), egui::Button::new("Apply"))
                                .clicked();
                        });
                    });
                });
            }
            if applied {
                self.replace(rule.span, &rule.rule.expression());
            } else if removed
                || ((closed || !open) && self.expression.get(rule.span.clone()) == Some("{"))
            {
                self.replace(rule.span, "");
            } else if !closed && open {
                self.rule = Some(rule);
            }
        }
    }

    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        count: usize,
        remembered: &mut [f32; 2],
        column_ratio: &mut f32,
        history: &mut Vec<String>,
    ) -> Outcome {
        let mut outcome = Outcome::Open;
        let popup_was_open = self.rule.is_some() || self.completion.is_some();
        let screen = ctx.content_rect().size();
        let max_size = (screen - egui::vec2(36., 36.)).max(egui::vec2(100., 100.));
        let min_size = egui::vec2(420., 325.).min(max_size);
        let size = egui::vec2(remembered[0], remembered[1])
            .max(min_size)
            .min(max_size);
        let modal = egui::Modal::new(egui::Id::unique("multi-rename"));
        let response = modal.show(ctx, |ui| {
            ui.set_width(size.x);
            ui.set_height(size.y);
            ui.horizontal(|ui| {
                ui.label(label("Multi-rename", 21., TEXT).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("×").on_hover_text("Close multi-rename").clicked() {
                        outcome = Outcome::Close;
                    }
                });
            });
            ui.label(label(format!("{count} items selected"), 13., SUB));
            ui.separator();
            let insert_token = ui
                .horizontal(|ui| {
                    ui.label("Rename pattern");
                    ui.add_enabled(self.rule.is_none(), egui::Button::new("Insert token"))
                        .clicked()
                })
                .inner;
            self.pattern(ui, history, insert_token);
            ui.separator();

            let (changed, valid) = self.summary();
            ui.horizontal(|ui| {
                ui.strong("Preview");
                if changed != 0 {
                    ui.label(label(format!("{changed} changed"), 13., ACCENT));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (caption, color) = match &self.preview {
                        Err(error) => (error.as_str(), ui.visuals().error_fg_color),
                        Ok(_) if self.selection.is_none() => ("Loading filenames…", SUB),
                        Ok(_) if valid => ("No conflicts in preview", ACCENT),
                        Ok(_) => ("Resolve the marked filenames", ui.visuals().error_fg_color),
                    };
                    ui.horizontal(|ui| {
                        if valid {
                            let (rect, _) =
                                ui.allocate_exact_size(egui::vec2(13., 13.), egui::Sense::hover());
                            Icon::Check.draw(ui, rect.center(), 12., ACCENT);
                        }
                        ui.add(egui::Label::new(label(caption, 13., color)).truncate())
                            .on_hover_text(caption);
                    });
                });
            });
            let footer_space = 40.;
            let table_height = (ui.available_height() - footer_space).max(32.);
            ui.allocate_ui_with_layout(
                egui::vec2(size.x, table_height),
                Layout::top_down(Align::Min),
                |ui| {
                    self.table(ui, table_height, column_ratio);
                },
            );
            ui.separator();
            ui.horizontal(|ui| {
                if action(
                    ui,
                    Icon::Refresh,
                    "Reset",
                    "Reset rename pattern",
                    true,
                    false,
                )
                .clicked()
                {
                    self.expression = DEFAULT_PATTERN.into();
                    self.rule = None;
                    self.completion = None;
                    self.cursor = Some(self.expression.chars().count());
                    self.refresh();
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (grip, drag) =
                        ui.allocate_exact_size(egui::vec2(18., 22.), egui::Sense::drag());
                    let drag = drag
                        .on_hover_cursor(egui::CursorIcon::ResizeNwSe)
                        .on_hover_text("Resize multi-rename");
                    for length in [4., 8., 12.] {
                        let corner = grip.right_bottom() - egui::vec2(2., 2.);
                        ui.painter().line_segment(
                            [
                                corner - egui::vec2(length, 0.),
                                corner - egui::vec2(0., length),
                            ],
                            egui::Stroke::new(1., SUB),
                        );
                    }
                    if drag.drag_started() {
                        self.resize_origin = Some(size);
                    }
                    if drag.dragged()
                        && let Some(origin) = self.resize_origin
                        && let Some(delta) = drag.total_drag_delta()
                    {
                        // The modal is centered, so its edge moves by half its size change.
                        let next = (origin + 2. * delta).max(min_size).min(max_size);
                        *remembered = [next.x, next.y];
                    }
                    if drag.drag_stopped() {
                        self.resize_origin = None;
                    }
                    let rename = ui.add_enabled(
                        valid && changed != 0,
                        if valid && changed != 0 {
                            primary_button(format!("Rename {changed} items"))
                        } else {
                            egui::Button::new("Rename")
                        },
                    );
                    if rename.clicked() {
                        remember_pattern(history, &self.expression);
                        outcome = Outcome::Rename(self.pairs());
                    }
                    if ui.button("Cancel").clicked() {
                        outcome = Outcome::Close;
                    }
                });
            });
        });
        if !popup_was_open
            && self.rule.is_none()
            && self.completion.is_none()
            && response.should_close()
        {
            Outcome::Close
        } else {
            outcome
        }
    }

    fn summary(&self) -> (usize, bool) {
        match (&self.selection, &self.preview) {
            (Some(Ok(selection)), Ok(rows)) => (
                selection
                    .items
                    .iter()
                    .zip(rows)
                    .filter(|(item, row)| {
                        row.target
                            .as_ref()
                            .is_some_and(|target| *target != item.path)
                    })
                    .count(),
                rows.iter().all(|row| row.error.is_none()),
            ),
            _ => (0, false),
        }
    }

    fn pairs(&self) -> RenamePairs {
        match (&self.selection, &self.preview) {
            (Some(Ok(selection)), Ok(rows)) => selection
                .items
                .iter()
                .zip(rows)
                .filter_map(|(item, row)| {
                    let target = row.target.as_ref()?;
                    (*target != item.path).then(|| (item.path.clone(), target.clone()))
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    fn table(&self, ui: &mut Ui, height: f32, ratio: &mut f32) {
        let items = match &self.selection {
            Some(Ok(selection)) => selection.items.as_slice(),
            _ => &[],
        };
        let spacing = ui.spacing().item_spacing.x;
        let names_width =
            (ui.available_width() - 26. - 2. * spacing - ui.spacing().scroll.allocated_width())
                .max(200.);
        let current_width = current_column_width(names_width, *ratio);
        let top = ui.cursor().top();
        let mut separator_x = 0.;
        TableBuilder::new(ui)
            .striped(true)
            .column(Column::exact(26.))
            .column(Column::exact(current_width).clip(true))
            .column(Column::remainder().at_least(110.).clip(true))
            .min_scrolled_height(0.)
            .max_scroll_height((height - 24.).max(8.))
            .auto_shrink([false, false])
            .header(22., |mut row| {
                row.col(|ui| {
                    ui.label("#");
                });
                row.col(|ui| {
                    separator_x = ui.max_rect().right() + spacing * 0.5;
                    ui.label("Current name");
                });
                row.col(|ui| {
                    ui.label("New name");
                });
            })
            .body(|body| {
                body.rows(24., items.len(), |mut row| {
                    let index = row.index();
                    let current = items[index]
                        .path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy();
                    row.col(|ui| {
                        ui.label((index + 1).to_string());
                    });
                    row.col(|ui| {
                        ui.add(egui::Label::new(current.as_ref()).truncate())
                            .on_hover_text(current.as_ref());
                    });
                    row.col(|ui| {
                        if let Some(next) =
                            self.preview.as_ref().ok().and_then(|rows| rows.get(index))
                        {
                            let (caption, color) = match next.error {
                                Some(error) => (
                                    format!("{} · {error}", next.name),
                                    ui.visuals().error_fg_color,
                                ),
                                None if next.name != current => (next.name.clone(), ACCENT),
                                None => (next.name.clone(), SUB),
                            };
                            ui.add(egui::Label::new(label(&caption, 13., color)).truncate())
                                .on_hover_text(caption);
                        }
                    });
                });
            });
        let divider = egui::Rect::from_min_max(
            egui::pos2(separator_x - 4., top),
            egui::pos2(separator_x + 4., top + height),
        );
        let drag = ui
            .interact(
                divider,
                ui.scope_id().with("name divider"),
                egui::Sense::drag(),
            )
            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal)
            .on_hover_text("Resize name columns");
        if drag.dragged() {
            *ratio =
                (current_width + drag.drag_delta().x).clamp(90., names_width - 110.) / names_width;
        }
        let color = if drag.hovered() || drag.dragged() {
            ACCENT
        } else {
            ui.visuals().widgets.noninteractive.bg_stroke.color
        };
        ui.painter()
            .vline(separator_x, divider.y_range(), egui::Stroke::new(1., color));
    }
}

fn current_column_width(names_width: f32, ratio: f32) -> f32 {
    (names_width * ratio).clamp(90., names_width - 110.)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_columns_scale_with_the_saved_ratio_and_respect_minimum_widths() {
        let ratio = 0.65;
        assert_eq!(current_column_width(400., ratio), 260.);
        assert_eq!(current_column_width(600., ratio), 390.);
        assert_eq!(current_column_width(200., ratio), 90.);
        assert_eq!(current_column_width(600., ratio), 390.);
    }

    #[test]
    fn pattern_history_keeps_the_latest_fifteen_unique_expressions() {
        let mut history = Vec::new();
        for counter in 1..=16 {
            remember_pattern(&mut history, &format!("[C:{counter}]"));
        }
        assert_eq!(history.len(), 15);
        assert_eq!(history.last().unwrap(), "[C:2]");
        remember_pattern(&mut history, "[C:3]");
        assert_eq!(history.first().unwrap(), "[C:3]");
        assert_eq!(
            history.iter().filter(|pattern| *pattern == "[C:3]").count(),
            1
        );
        assert_eq!(history.len(), 15);
    }

    #[test]
    fn completion_filters_by_context_and_replaces_existing_token_suffix() {
        for (text, expected) in [
            ("[ext", "E"),
            ("[N:", "3"),
            ("[C:010", "010"),
            ("[N:1:10|upp", "upper"),
            ("[P:2", "2"),
        ] {
            let menu = completion(text, text.len()).unwrap();
            assert_eq!(menu.choices[0].0, expected);
        }
        let mut editor = Editor::new();
        editor.expression = "é[N|up].jpg".into();
        editor.choose(completion(&editor.expression, "é[N|u".len()).unwrap());
        assert_eq!(editor.expression, "é[N|upper].jpg");
        assert!(completion(r"\[", 2).is_none());
    }

    #[test]
    fn keyboard_completion_and_pasted_expression_update_the_preview() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("photo.JPG");
        std::fs::write(&path, "").unwrap();
        let mut editor = Editor::new();
        editor.loaded(Selection::read(vec![path]));
        let ctx = egui::Context::default();
        let mut dimensions = [600., 440.];
        let mut column_ratio = 0.49;
        let mut history = Vec::new();
        let key = |key, modifiers| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let mut draw = |editor: &mut Editor, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900., 700.),
                    )),
                    events,
                    ..Default::default()
                },
                |_| {
                    assert!(matches!(
                        editor.show(&ctx, 1, &mut dimensions, &mut column_ratio, &mut history),
                        Outcome::Open
                    ));
                },
            );
            output.textures_delta.clear();
        };
        draw(&mut editor, Vec::new());
        draw(&mut editor, Vec::new());
        draw(
            &mut editor,
            vec![
                key(Key::A, Modifiers::COMMAND),
                egui::Event::Text("[".into()),
            ],
        );
        assert!(editor.completion.is_some(), "{}", editor.expression);
        draw(&mut editor, vec![key(Key::Enter, Modifiers::NONE)]);
        assert_eq!(editor.expression, "[N]");
        draw(&mut editor, vec![egui::Event::Text("{".into())]);
        assert!(editor.rule.is_some());
        draw(&mut editor, vec![key(Key::Escape, Modifiers::NONE)]);
        assert_eq!(editor.expression, "[N]");
        draw(&mut editor, Vec::new());
        draw(
            &mut editor,
            vec![
                key(Key::A, Modifiers::COMMAND),
                egui::Event::Paste(r#"[N|upper].[E|lower]{"^PHOTO":"Picture"|.*}"#.into()),
            ],
        );
        assert_eq!(editor.pairs()[0].1.file_name().unwrap(), "Picture.jpg");
        assert_eq!(replacement_spans(&editor.expression).len(), 1);
    }
}
