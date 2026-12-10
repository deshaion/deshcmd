use std::path::Path;

use deshcmd_engine::OpenWithCommand;
use eframe::egui::{
    self, Align, Frame, Id, Key, Layout, Margin, Modifiers, Sense, Stroke, TextEdit, Ui,
    text::{CCursor, CCursorRange},
    vec2,
};
use egui_extras::{Column, TableBuilder};

use crate::Desktop;
use crate::theme::{
    ACCENT, ACCENT_DARK, BASE, Icon, LINE, MUTED, RAISED, RED, SUB, SURFACE, TEXT, icon_button,
    label, mono,
};

const FILE_ARGUMENT: &str = "{file}";
const FIELD_PADDING: Margin = Margin::symmetric(10, 7);

#[derive(Default)]
pub(super) struct CommandSettings {
    selected: Option<usize>,
    editor: Option<CommandEditor>,
}

impl CommandSettings {
    pub(super) fn is_editing(&self) -> bool {
        self.editor.is_some()
    }

    pub(super) fn add(&mut self, extension: Option<&str>) {
        self.editor = Some(CommandEditor::new(
            None,
            OpenWithCommand::for_extension(extension),
        ));
    }

    pub(super) fn table(&mut self, ui: &mut Ui, commands: &[OpenWithCommand]) {
        let mut edit = None;
        ui.horizontal(|ui| {
            if ui.button("Add command").clicked() {
                self.add(None);
            }
            if ui
                .add_enabled(self.selected.is_some(), egui::Button::new("Edit"))
                .clicked()
            {
                edit = self.selected;
            }
        });
        ui.separator();
        let width = ui.available_width();
        TableBuilder::new(ui)
            .id_salt("open-with-commands")
            .striped(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::initial(width * 0.30).clip(true))
            .column(Column::initial(width * 0.23).clip(true))
            .column(Column::remainder().clip(true))
            .header(24., |mut header| {
                for title in ["Name", "Extensions", "Executable"] {
                    header.col(|ui| {
                        ui.strong(title);
                    });
                }
            })
            .body(|body| {
                body.rows(25., commands.len(), |mut row| {
                    let index = row.index();
                    let command = &commands[index];
                    row.set_selected(self.selected == Some(index));
                    for text in [
                        &command.name,
                        &command.extensions.join(", "),
                        &command.executable,
                    ] {
                        row.col(|ui| {
                            ui.add(
                                egui::Label::new(text)
                                    .selectable(false)
                                    .truncate()
                                    .show_tooltip_when_elided(true),
                            );
                        });
                    }
                    let response = row.response();
                    if response.clicked() {
                        self.selected = Some(index);
                    }
                    if response.double_clicked() {
                        edit = Some(index);
                    }
                });
            });
        if let Some(index) = edit
            && let Some(command) = commands.get(index)
        {
            self.editor = Some(CommandEditor::new(Some(index), command.clone()));
        }
    }

    pub(super) fn show_editor(
        &mut self,
        ctx: &egui::Context,
        commands: &mut Vec<OpenWithCommand>,
        desktop: &mut dyn Desktop,
        home: &Path,
    ) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let panel = Frame::new()
            .fill(SURFACE)
            .stroke(Stroke::new(1., LINE))
            .corner_radius(14)
            .inner_margin(Margin::same(16));
        let modal = egui::Modal::new(Id::unique("deshcmd-command-editor"))
            .frame(panel)
            .show(ctx, |ui| {
                let viewport = ctx.content_rect();
                ui.set_width((viewport.width() - 72.).clamp(220., 640.));
                let mut choice = None;
                ui.horizontal(|ui| {
                    Frame::new()
                        .fill(RAISED)
                        .corner_radius(8)
                        .inner_margin(Margin::same(7))
                        .show(ui, |ui| {
                            let (rect, _) = ui.allocate_exact_size(vec2(18., 18.), Sense::hover());
                            Icon::Code.draw(ui, rect.center(), 17., TEXT);
                        });
                    ui.heading(if editor.index.is_some() {
                        "Edit command"
                    } else {
                        "Add command"
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_button(ui, Icon::Close, "Close command editor", true).clicked() {
                            choice = Some(EditorAction::Cancel);
                        }
                    });
                });
                ui.separator();
                let browse = egui::ScrollArea::vertical()
                    .max_height((viewport.height() - 148.).clamp(100., 490.))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 6.;
                        editor.fields(ui)
                    })
                    .inner;
                if browse {
                    choice = Some(EditorAction::Browse);
                }
                if let Some(error) = &editor.error {
                    ui.label(label(error, 12., RED));
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if editor.index.is_some() {
                        let delete = ui.scope(|ui| {
                            let visuals = ui.visuals_mut();
                            visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
                            visuals.widgets.hovered.weak_bg_fill = RED.gamma_multiply(0.14);
                            visuals.widgets.hovered.bg_stroke =
                                Stroke::new(1., RED.gamma_multiply(0.34));
                            visuals.widgets.active.weak_bg_fill = RED.gamma_multiply(0.24);
                            visuals.widgets.active.bg_stroke =
                                Stroke::new(1., RED.gamma_multiply(0.50));
                            let trash = egui::Atom::paint(vec2(12., 12.), |ui, args| {
                                Icon::Trash.draw(ui, args.rect.center(), 12., RED);
                            });
                            ui.add(
                                egui::Button::new((trash, label("Delete command", 13., RED)))
                                    .frame(true)
                                    .frame_when_inactive(false)
                                    .corner_radius(6)
                                    .gap(6.),
                            )
                        });
                        if delete.inner.clicked() {
                            choice = Some(EditorAction::Remove);
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(label("Apply changes", 13., BASE).strong())
                                    .fill(ACCENT)
                                    .corner_radius(8)
                                    .min_size(vec2(110., 34.)),
                            )
                            .clicked()
                        {
                            choice = Some(EditorAction::Apply);
                        }
                        if ui
                            .add(
                                egui::Button::new("Cancel")
                                    .corner_radius(8)
                                    .min_size(vec2(66., 34.)),
                            )
                            .clicked()
                        {
                            choice = Some(EditorAction::Cancel);
                        }
                    });
                });
                choice
            });
        match modal.inner {
            Some(EditorAction::Apply) => {
                if let Err(error) = editor.validate() {
                    editor.error = Some(error);
                    return;
                }
                let index = editor.index.unwrap_or(commands.len());
                if let Some(command) = commands.get_mut(index) {
                    *command = editor.command.clone();
                } else {
                    commands.push(editor.command.clone());
                }
                self.selected = Some(index);
            }
            Some(EditorAction::Remove) => {
                if let Some(index) = editor.index {
                    commands.remove(index);
                    self.selected = None;
                }
            }
            Some(EditorAction::Browse) => {
                let initial = Path::new(&editor.command.executable)
                    .parent()
                    .filter(|path| path.is_absolute())
                    .unwrap_or(home);
                if let Some(path) = desktop.pick_file(initial, "Choose executable") {
                    if let Some(path) = path.to_str() {
                        editor.command.executable = path.into();
                        editor.error = None;
                    } else {
                        editor.error =
                            Some("The executable path contains unsupported characters.".into());
                    }
                }
                return;
            }
            Some(EditorAction::Cancel) => {}
            None if modal.should_close() => {}
            None => return,
        }
        self.editor = None;
    }
}

enum EditorAction {
    Apply,
    Remove,
    Browse,
    Cancel,
}

struct CommandEditor {
    index: Option<usize>,
    command: OpenWithCommand,
    extensions_input: String,
    arguments_input: String,
    arguments_focused: bool,
    focus_name: bool,
    error: Option<String>,
}

impl CommandEditor {
    fn new(index: Option<usize>, command: OpenWithCommand) -> Self {
        Self {
            index,
            arguments_input: format_arguments(&command.arguments),
            arguments_focused: false,
            command,
            extensions_input: String::new(),
            focus_name: true,
            error: None,
        }
    }

    fn add_extensions(&mut self) -> Result<(), String> {
        let pending = self
            .extensions_input
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|extension| !extension.is_empty());
        if pending
            .clone()
            .any(|extension| !OpenWithCommand::is_valid_extension(extension))
        {
            return Err("Enter an extension such as .md or .jpg.".into());
        }
        for extension in pending {
            let extension = extension.trim_start_matches('.').to_lowercase();
            if !self
                .command
                .extensions
                .iter()
                .any(|saved| saved.trim().trim_start_matches('.').to_lowercase() == extension)
            {
                self.command.extensions.push(extension);
            }
        }
        self.extensions_input.clear();
        Ok(())
    }

    fn validate(&mut self) -> Result<(), String> {
        self.add_extensions()?;
        self.command.arguments = parse_arguments(&self.arguments_input)?;
        self.command.validate().map_err(|error| error.to_string())
    }

    fn fields(&mut self, ui: &mut Ui) -> bool {
        let name_label = ui.label(label("Name", 13., SUB));
        let name = ui
            .add(input(&mut self.command.name, FIELD_PADDING))
            .labelled_by(name_label.id);
        let initialize = self.focus_name && !ui.is_sizing_pass();
        if initialize {
            name.request_focus();
            self.focus_name = false;
        }
        self.extension_field(ui);
        let executable_label = ui.label(label("Executable", 13., SUB));
        let browse = ui
            .horizontal(|ui| {
                let width = (ui.available_width() - 36. - ui.spacing().item_spacing.x).max(40.);
                if ui
                    .add(
                        input(&mut self.command.executable, FIELD_PADDING)
                            .desired_width(width)
                            .hint_text("Executable name or path"),
                    )
                    .labelled_by(executable_label.id)
                    .changed()
                {
                    self.error = None;
                }
                icon_button(ui, Icon::Folder, "Browse for executable", true).clicked()
            })
            .inner;
        let args_label = ui
            .label(label("Arguments", 13., SUB))
            .on_hover_text("Separate arguments with spaces. Use double quotes to group words.");
        let args = ui
            .add(input(&mut self.arguments_input, FIELD_PADDING).font(egui::TextStyle::Monospace))
            .labelled_by(args_label.id);
        self.arguments_focused |= args.has_focus();
        if name.changed() || args.changed() {
            self.error = None;
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add(
                    egui::Button::new(mono("+ {file}", 12., ACCENT))
                        .fill(ACCENT_DARK)
                        .corner_radius(6),
                )
                .on_hover_text("Insert the selected file path variable")
                .clicked()
            {
                insert_file_argument(&mut self.arguments_input, &args, self.arguments_focused);
                self.error = None;
            }
            ui.label(label("Selected file path", 12., SUB))
                .on_hover_text("Use double quotes around arguments that contain spaces.");
        });
        self.preview(ui);
        browse
    }

    fn extension_field(&mut self, ui: &mut Ui) {
        let extension_label = ui.label(label("File extensions", 13., SUB));
        Frame::new()
            .fill(BASE)
            .stroke(Stroke::new(1., LINE))
            .corner_radius(8)
            .inner_margin(Margin::symmetric(8, 5))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let mut remove = None;
                    let spacing = ui.spacing().item_spacing.x;
                    const ADD_BUTTON_WIDTH: f32 = 30.;
                    if !self.command.extensions.is_empty() {
                        let chips_width =
                            (ui.available_width() - 130. - ADD_BUTTON_WIDTH - 2. * spacing).max(1.);
                        egui::ScrollArea::horizontal()
                            .id_salt("extension-chips")
                            .max_width(chips_width)
                            .auto_shrink([true, true])
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    for (index, extension) in
                                        self.command.extensions.iter().enumerate()
                                    {
                                        ui.push_id(index, |ui| {
                                            let extension = format!(
                                                ".{}",
                                                extension.trim().trim_start_matches('.')
                                            );
                                            let chip = ui.add(
                                                egui::Button::new(label(
                                                    format!("{extension}  "),
                                                    13.,
                                                    ACCENT,
                                                ))
                                                .fill(ACCENT_DARK)
                                                .corner_radius(6),
                                            );
                                            Icon::Close.draw(
                                                ui,
                                                chip.rect.right_center() - vec2(8., 0.),
                                                9.,
                                                ACCENT,
                                            );
                                            if chip
                                                .on_hover_text(format!("Remove {extension}"))
                                                .clicked()
                                            {
                                                remove = Some(index);
                                            }
                                        });
                                    }
                                });
                            });
                    }
                    if let Some(index) = remove {
                        self.command.extensions.remove(index);
                        self.error = None;
                    }
                    let width = (ui.available_width() - ADD_BUTTON_WIDTH - spacing).max(24.);
                    let entry = ui
                        .add(
                            input(&mut self.extensions_input, Margin::symmetric(8, 4))
                                .desired_width(width)
                                .return_key(None)
                                .hint_text("Add extension…"),
                        )
                        .labelled_by(extension_label.id);
                    let enter = (entry.has_focus() || entry.lost_focus())
                        && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Enter));
                    if entry.changed() {
                        self.error = None;
                    }
                    if icon_button(ui, Icon::Plus, "Add extension", true).clicked() || enter {
                        self.error = self.add_extensions().err();
                        entry.request_focus();
                    }
                });
            });
    }

    fn preview(&self, ui: &mut Ui) {
        let preview = parse_arguments(&self.arguments_input).map(|arguments| {
            let executable = self.command.executable.as_str();
            let executable = if executable.trim().is_empty() {
                "{exe}"
            } else {
                executable
            };
            std::iter::once(executable)
                .chain(arguments.iter().map(String::as_str))
                .map(format_argument)
                .collect::<Vec<_>>()
                .join(" ")
        });
        Frame::new()
            .fill(RAISED)
            .corner_radius(10)
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(label("Command preview", 13., SUB));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_button(ui, Icon::Copy, "Copy command preview", preview.is_ok())
                            .clicked()
                            && let Ok(command) = &preview
                        {
                            ui.ctx().copy_text(command.clone());
                        }
                    });
                });
                ui.horizontal_top(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(12., 18.), Sense::hover());
                    Icon::Chevron.draw(ui, rect.center(), 10., ACCENT);
                    match &preview {
                        Ok(command) => {
                            ui.add(egui::Label::new(mono(command, 13., TEXT)).wrap());
                        }
                        Err(error) => {
                            ui.label(label(error, 13., MUTED));
                        }
                    }
                });
            });
    }
}

fn input(text: &mut String, padding: Margin) -> TextEdit<'_> {
    TextEdit::singleline(text)
        .desired_width(f32::INFINITY)
        .frame(
            Frame::new()
                .fill(BASE)
                .stroke(Stroke::new(1., LINE))
                .corner_radius(7)
                .inner_margin(padding),
        )
}

fn format_arguments(arguments: &[String]) -> String {
    arguments
        .iter()
        .map(|argument| format_argument(argument))
        .collect::<Vec<_>>()
        .join(" ")
}

fn format_argument(argument: &str) -> String {
    if argument.is_empty() || argument.chars().any(|c| c.is_whitespace() || c == '"') {
        format!(
            "\"{}\"",
            argument.replace('\\', "\\\\").replace('"', "\\\"")
        )
    } else {
        argument.to_owned()
    }
}

// Double quotes group an argument. Only quotes and backslashes can be escaped inside them,
// so an unquoted Windows path keeps its backslashes. The result is passed as argv, not as shell text.
fn parse_arguments(text: &str) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut argument = String::new();
    let mut quoted = false;
    let mut started = false;
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            '\\' if quoted && chars.peek().is_some_and(|c| matches!(c, '"' | '\\')) => {
                argument.extend(chars.next());
            }
            c if !quoted && c.is_whitespace() => {
                if started {
                    args.push(std::mem::take(&mut argument));
                    started = false;
                }
            }
            c => {
                argument.push(c);
                started = true;
            }
        }
    }
    if quoted {
        return Err("Close the quoted argument.".into());
    }
    if started {
        args.push(argument);
    }
    Ok(args)
}

fn insert_file_argument(text: &mut String, response: &egui::Response, at_caret: bool) {
    let len = text.chars().count();
    let mut state = TextEdit::load_state(&response.ctx, response.id).unwrap_or_default();
    let mut range = at_caret
        .then(|| state.cursor.char_range())
        .flatten()
        .map(|range| {
            let range = range.as_sorted_char_range();
            usize::from(range.start)..usize::from(range.end)
        })
        .unwrap_or(len..len);
    let byte = |index| {
        text.char_indices()
            .nth(index)
            .map_or(text.len(), |(offset, _)| offset)
    };
    let mut range_bytes = byte(range.start)..byte(range.end);
    let left = &text[..range_bytes.start];
    let right = &text[range_bytes.end..];
    let splits_argument = left.chars().next_back().is_some_and(|c| !c.is_whitespace())
        && right.chars().next().is_some_and(|c| !c.is_whitespace());
    if splits_argument || parse_arguments(left).is_err() || parse_arguments(right).is_err() {
        range = len..len;
        range_bytes = text.len()..text.len();
    }
    let space_before = text[..range_bytes.start]
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_whitespace());
    let space_after = text[range_bytes.end..]
        .chars()
        .next()
        .is_some_and(|c| !c.is_whitespace());
    let insertion = format!(
        "{}{FILE_ARGUMENT}{}",
        if space_before { " " } else { "" },
        if space_after { " " } else { "" }
    );
    text.replace_range(range_bytes, &insertion);
    state
        .cursor
        .set_char_range(Some(CCursorRange::one(CCursor::new(
            range.start.min(len) + insertion.len(),
        ))));
    state.store(&response.ctx, response.id);
    response.request_focus();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Page;
    use crate::{App, tests::TestDesktop};

    fn render(
        app: &mut App,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        text: &str,
    ) -> Option<egui::Pos2> {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 620.),
                )),
                events,
                ..Default::default()
            },
            |_| app.show_settings(ctx),
        );
        output.textures_delta.clear();
        output
            .shapes
            .into_iter()
            .rev()
            .find_map(|shape| match shape.shape {
                egui::Shape::Text(shape) if shape.galley.text().trim() == text => {
                    Some(shape.pos + shape.galley.size() * 0.5)
                }
                _ => None,
            })
    }

    fn click(app: &mut App, ctx: &egui::Context, pos: egui::Pos2) {
        render(app, ctx, vec![egui::Event::PointerMoved(pos)], "");
        for pressed in [true, false] {
            render(
                app,
                ctx,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
                "",
            );
        }
    }

    fn find(app: &mut App, ctx: &egui::Context, text: &str) -> egui::Pos2 {
        render(app, ctx, vec![], text).unwrap_or_else(|| panic!("missing {text}"))
    }

    #[test]
    fn double_click_edits_one_row_and_removal_is_saved_from_settings() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().canonicalize().unwrap();
        let ctx = egui::Context::default();
        let creation = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(
            &creation,
            Box::new(TestDesktop::default()),
            path.clone(),
            [path.clone(), path],
            true,
        );
        let mut command = OpenWithCommand::for_extension(Some("jpg"));
        command.name = "Open image".into();
        command.executable = "image-viewer".into();
        app.engine.settings.open_with_commands.push(command);
        app.open_settings(&ctx);
        app.preferences.as_mut().unwrap().page = Page::OpenWith;
        render(&mut app, &ctx, vec![], "");
        find(&mut app, &ctx, "Name");
        find(&mut app, &ctx, "Extensions");
        find(&mut app, &ctx, "Executable");
        let row = find(&mut app, &ctx, "Open image");

        click(&mut app, &ctx, row);
        assert!(!app.preferences.as_ref().unwrap().open_with.is_editing());
        assert_eq!(
            app.preferences.as_ref().unwrap().open_with.selected,
            Some(0)
        );
        click(&mut app, &ctx, row);
        find(&mut app, &ctx, "Edit command");
        render(
            &mut app,
            &ctx,
            vec![egui::Event::Text(" updated".into())],
            "",
        );
        let apply = find(&mut app, &ctx, "Apply changes");
        click(&mut app, &ctx, apply);

        assert_eq!(app.engine.settings.open_with_commands[0].name, "Open image");
        let edited = app
            .preferences
            .as_ref()
            .unwrap()
            .workspace
            .open_with_commands[0]
            .name
            .clone();
        assert!(edited.contains("updated"), "name was {edited}");
        find(&mut app, &ctx, &edited);
        let edit = find(&mut app, &ctx, "Edit");
        click(&mut app, &ctx, edit);
        let remove = find(&mut app, &ctx, "Delete command");
        click(&mut app, &ctx, remove);
        assert!(
            app.preferences
                .as_ref()
                .unwrap()
                .workspace
                .open_with_commands
                .is_empty()
        );
        assert_eq!(app.engine.settings.open_with_commands.len(), 1);
        let save = find(&mut app, &ctx, "Save");
        click(&mut app, &ctx, save);
        assert!(app.preferences.is_none());
        assert!(app.engine.settings.open_with_commands.is_empty());
    }

    #[test]
    fn adding_for_an_extension_prefills_a_separate_draft() {
        let mut settings = CommandSettings::default();
        settings.add(Some("JPG"));
        let editor = settings.editor.unwrap();
        assert!(editor.index.is_none());
        assert_eq!(editor.command.extensions, ["JPG"]);
        assert_eq!(editor.command.arguments, ["{file}"]);
    }

    #[test]
    fn command_arguments_round_trip_without_shell_expansion() {
        let arguments = [
            "{file}",
            "--title=Daily report",
            "",
            r"C:\Users\A B\",
            r#"quoted "text""#,
            "#tag",
            "$HOME;*",
            "café",
        ]
        .map(String::from);
        assert_eq!(
            parse_arguments(&format_arguments(&arguments)).unwrap(),
            arguments
        );
        assert_eq!(
            parse_arguments(r#"--title="Daily report" C:\Temp\file.md {file}"#).unwrap(),
            ["--title=Daily report", r"C:\Temp\file.md", "{file}"],
        );
        assert!(parse_arguments(r#""unterminated"#).is_err());
    }

    #[test]
    fn command_input_insets_text_from_the_frame() {
        let ctx = egui::Context::default();
        let mut text = "subl".to_owned();
        let mut bounds = egui::Rect::NOTHING;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            bounds = ui.add(input(&mut text, FIELD_PADDING)).rect;
        });
        output.textures_delta.clear();
        let origin = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(shape) if shape.galley.text() == "subl" => Some(shape.pos),
                _ => None,
            })
            .unwrap();
        assert!(origin.x - bounds.left() >= 9.);
        assert!(origin.y - bounds.top() >= 6.);
    }

    #[test]
    fn editing_chips_and_inserting_file_update_the_command_preview() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().canonicalize().unwrap();
        let ctx = egui::Context::default();
        let creation = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(
            &creation,
            Box::new(TestDesktop::default()),
            path.clone(),
            [path.clone(), path],
            true,
        );
        app.open_command_settings(&ctx, Some("md"));
        app.preferences
            .as_mut()
            .unwrap()
            .open_with
            .editor
            .as_mut()
            .unwrap()
            .arguments_input = "--check".into();
        render(&mut app, &ctx, vec![], "");
        render(&mut app, &ctx, vec![], "");
        let executable = find(&mut app, &ctx, "Executable name or path");
        click(&mut app, &ctx, executable);
        render(&mut app, &ctx, vec![egui::Event::Text("subl".into())], "");

        let extension = find(&mut app, &ctx, "Add extension…");
        click(&mut app, &ctx, extension);
        render(
            &mut app,
            &ctx,
            vec![egui::Event::Text(".TXT, .MD".into())],
            "",
        );
        render(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            "",
        );
        let md = find(&mut app, &ctx, ".md");
        let txt = find(&mut app, &ctx, ".txt");
        let extension = find(&mut app, &ctx, "Add extension…");
        assert!(md.x < txt.x && txt.x < extension.x);
        assert!((md.y - extension.y).abs() < 4.);
        click(&mut app, &ctx, md);

        let insert = find(&mut app, &ctx, "+ {file}");
        click(&mut app, &ctx, insert);
        let editor = app
            .preferences
            .as_ref()
            .unwrap()
            .open_with
            .editor
            .as_ref()
            .unwrap();
        assert_eq!(editor.command.extensions, ["txt"]);
        assert_eq!(editor.command.executable, "subl");
        assert_eq!(
            parse_arguments(&editor.arguments_input).unwrap(),
            ["--check", "{file}"]
        );
        find(&mut app, &ctx, "subl --check {file}");
    }
}
