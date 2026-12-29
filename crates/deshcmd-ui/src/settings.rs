mod custom_commands;
mod open_with;
pub(crate) mod plugins;

use deshcmd_engine::{Column, Command, MAX_PARALLEL_WORKERS, Settings, Side};
use eframe::egui::{self, Align, Id, Layout, Ui, gui_zoom::kb_shortcuts, vec2};

use crate::text_preview::{FONT_SIZE_RANGE, TextPreviewStyle};
use crate::{App, theme::*};

const MIN_ZOOM: u32 = 75;
const MAX_ZOOM: u32 = 125;
const ZOOM_STEP: u32 = 5;

fn zoom_percent(factor: f32) -> u32 {
    let percent = (factor * 100.).clamp(MIN_ZOOM as f32, MAX_ZOOM as f32);
    ((percent / ZOOM_STEP as f32).round() as u32 * ZOOM_STEP).max(MIN_ZOOM)
}

fn zoom_factor(percent: u32) -> f32 {
    percent as f32 / 100.
}

pub(crate) fn install_zoom(ctx: &egui::Context) {
    ctx.options_mut(|options| {
        options.zoom_factor = zoom_factor(zoom_percent(options.zoom_factor));
        options.zoom_with_keyboard = false;
    });
}

pub(crate) fn zoom_shortcuts(ctx: &egui::Context) {
    let consume = |shortcut| ctx.input_mut(|input| input.consume_shortcut(shortcut));
    let current = zoom_percent(ctx.zoom_factor());
    let next = if consume(&kb_shortcuts::ZOOM_RESET) {
        100
    } else if consume(&kb_shortcuts::ZOOM_IN) || consume(&kb_shortcuts::ZOOM_IN_SECONDARY) {
        (current + ZOOM_STEP).min(MAX_ZOOM)
    } else if consume(&kb_shortcuts::ZOOM_OUT) {
        (current - ZOOM_STEP).max(MIN_ZOOM)
    } else {
        return;
    };
    ctx.set_zoom_factor(zoom_factor(next));
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Interface,
    Panels,
    TextPreview,
    ImageDirectories,
    Plugins,
    Navigation,
    Operations,
    Transfers,
    Confirmations,
    Visibility,
    Sorting,
    Columns,
    OpenWith,
    Commands,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::Interface => "Interface",
            Self::Panels => "Panels",
            Self::Plugins => "Plugins",
            Self::ImageDirectories => "Trusted directories",
            Self::TextPreview => "Text Preview",
            Self::Navigation => "Navigation",
            Self::Operations => "Queue",
            Self::Transfers => "Transfers",
            Self::Confirmations => "Confirmations",
            Self::Visibility => "Visibility",
            Self::Sorting => "Sorting",
            Self::Columns => "Columns",
            Self::OpenWith => "Open with",
            Self::Commands => "Commands",
        }
    }
}

pub(crate) struct Preferences {
    image_directories: crate::previews::Directories,
    workspace: Settings,
    directory_tree: bool,
    persistent_inline_filters: [bool; 2],
    show_places: bool,
    show_bottom_bar: bool,
    ui_font: UiFont,
    text_preview_style: TextPreviewStyle,
    alternate_columns: [bool; 2],
    zoom: u32,
    page: Page,
    error: Option<String>,
    open_with: open_with::CommandSettings,
    custom_commands: custom_commands::CommandSettings,
    pub(crate) plugins: plugins::PluginPreferences,
}

impl Preferences {
    fn tree(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 3.;
        ui.spacing_mut().interact_size.y = 21.;
        for (group, pages) in [
            ("Appearance", &[Page::Interface, Page::Panels][..]),
            (
                "Quick View",
                &[Page::TextPreview, Page::ImageDirectories, Page::Plugins][..],
            ),
            ("Workspace", &[Page::Navigation][..]),
            (
                "File operations",
                &[
                    Page::Operations,
                    Page::Transfers,
                    Page::Confirmations,
                    Page::OpenWith,
                    Page::Commands,
                ][..],
            ),
            (
                "File lists",
                &[Page::Visibility, Page::Sorting, Page::Columns][..],
            ),
        ] {
            egui::CollapsingHeader::new(group)
                .default_open(true)
                .show(ui, |ui| {
                    for &page in pages {
                        if ui
                            .selectable_label(self.page == page, page.title())
                            .clicked()
                        {
                            self.page = page;
                        }
                    }
                });
        }
    }

    fn page(&mut self, ui: &mut Ui, plugins: &mut plugins::Plugins) {
        ui.heading(self.page.title());
        match self.page {
            Page::ImageDirectories => {
                ui.label("Image access for documents in each directory and its subfolders");
                self.image_directories.retain(|path, allowed| {
                    ui.push_id(path, |ui| {
                        ui.separator();
                        ui.add(egui::Label::new(path.display().to_string()).wrap());
                        ui.horizontal_wrapped(|ui| {
                            ui.selectable_value(allowed, true, "Allowed");
                            ui.selectable_value(allowed, false, "Restricted");
                            !ui.button("Remove").clicked()
                        })
                        .inner
                    })
                    .inner
                });
            }
            Page::Plugins => plugins.show(ui, &mut self.plugins),
            Page::OpenWith => self.open_with.table(ui, &self.workspace.open_with_commands),
            Page::Commands => self
                .custom_commands
                .list(ui, &mut self.workspace.custom_commands),
            Page::Interface => {
                ui.label("Interface zoom");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::Slider::new(&mut self.zoom, MIN_ZOOM..=MAX_ZOOM)
                            .step_by(f64::from(ZOOM_STEP))
                            .suffix("%"),
                    );
                    if ui
                        .button("Reset")
                        .on_hover_text("Reset zoom to 100%")
                        .clicked()
                    {
                        self.zoom = 100;
                    }
                });
                ui.label("Interface font");
                ui.horizontal_wrapped(|ui| {
                    for font in [UiFont::UbuntuLight, UiFont::DejaVuSansMono] {
                        ui.selectable_value(&mut self.ui_font, font, font.name());
                    }
                });
            }
            Page::TextPreview => {
                ui.label("Font");
                ui.horizontal_wrapped(|ui| {
                    for font in [UiFont::DejaVuSansMono, UiFont::UbuntuLight] {
                        ui.selectable_value(&mut self.text_preview_style.font, font, font.name());
                    }
                });
                ui.label("Font size");
                ui.add(
                    egui::Slider::new(&mut self.text_preview_style.size, FONT_SIZE_RANGE)
                        .suffix(" pt"),
                );
                ui.checkbox(&mut self.text_preview_style.wrap, "Wrap text");
            }
            Page::Panels => {
                ui.label("Panel orientation");
                ui.radio_value(&mut self.workspace.stacked, false, "Side by side");
                ui.radio_value(&mut self.workspace.stacked, true, "Stacked")
                    .on_hover_text(
                        "Short windows use side-by-side panels when stacking cannot fit.",
                    );
                let mut split = self.workspace.split * 100.;
                if ui
                    .add(
                        egui::Slider::new(&mut split, 25.0..=75.0)
                            .fixed_decimals(0)
                            .suffix("%")
                            .text("First panel size"),
                    )
                    .changed()
                {
                    self.workspace.split = split / 100.;
                }
                ui.checkbox(&mut self.directory_tree, "Show the directory tree");
                for side in Side::ALL {
                    ui.checkbox(
                        &mut self.persistent_inline_filters[side.index()],
                        format!(
                            "Show the inline filter in the {} panel",
                            side.label().to_lowercase()
                        ),
                    );
                }
                ui.checkbox(&mut self.show_places, "Show the Places sidebar");
                ui.checkbox(&mut self.show_bottom_bar, "Show the bottom bar");
            }
            Page::Navigation => {
                ui.checkbox(&mut self.workspace.linked, "Synchronize navigation");
                ui.label(label(
                    "Navigate matching subfolders in both panels.",
                    12.,
                    SUB,
                ));
                ui.checkbox(
                    &mut self.workspace.auto_refresh,
                    "Refresh active folders automatically",
                );
                ui.checkbox(
                    &mut self.workspace.double_click_new_tab,
                    "Double-click empty tab bar space to open a new tab",
                );
            }
            Page::Operations => {
                ui.add(egui::Slider::new(
                    &mut self.workspace.parallel_workers,
                    1..=MAX_PARALLEL_WORKERS,
                ).text("Parallel workers"))
                    .on_hover_text("Limits bulk jobs in the parallel queue. Folder and empty-file creation have a reserved slot.");
            }
            Page::Transfers => {
                ui.checkbox(
                    &mut self.workspace.select_transfer_name,
                    "Select the destination name when opening Copy or Move",
                );
            }
            Page::Confirmations => {
                ui.checkbox(
                    &mut self.workspace.confirm_trash,
                    "Confirm before moving items to Trash",
                );
                ui.checkbox(
                    &mut self.workspace.confirm_delete,
                    "Confirm before permanently deleting items",
                );
            }
            Page::Visibility => {
                ui.checkbox(&mut self.workspace.show_hidden, "Show hidden files");
                ui.label("Ignore masks");
                if ui
                    .text_edit_singleline(&mut self.workspace.ignore)
                    .changed()
                {
                    self.error = None;
                }
            }
            Page::Sorting => {
                ui.checkbox(
                    &mut self.workspace.natural_sort,
                    "Sort numbers in filenames naturally",
                );
                ui.checkbox(
                    &mut self.workspace.directories_first,
                    "List folders before files",
                );
            }
            Page::Columns => {
                ui.checkbox(
                    &mut self.workspace.show_modified_time,
                    "Show time in the Modified column",
                );
                ui.separator();
                for (title, columns) in [
                    ("Default columns", &mut self.workspace.columns),
                    ("Alternate columns", &mut self.workspace.alternate_columns),
                ] {
                    ui.label(label(title, 13., TEXT).strong());
                    ui.horizontal_wrapped(|ui| {
                        for column in Column::ALL.into_iter().skip(1) {
                            let mut enabled = columns.contains(&column);
                            if ui.checkbox(&mut enabled, column.label()).changed() {
                                if enabled {
                                    columns.push(column);
                                } else {
                                    columns.retain(|value| *value != column);
                                }
                            }
                        }
                    });
                }
                ui.separator();
                for side in Side::ALL {
                    ui.checkbox(
                        &mut self.alternate_columns[side.index()],
                        format!(
                            "Use alternate columns in the {} panel",
                            side.label().to_lowercase()
                        ),
                    );
                }
            }
        }
    }
}

impl App {
    pub(crate) fn open_settings(&mut self, ctx: &egui::Context) {
        self.preferences = Some(Preferences {
            image_directories: self.previews.image_directories.clone(),
            workspace: self.engine.settings.clone(),
            directory_tree: self.interface.tree,
            persistent_inline_filters: self.persistent_inline_filters(),
            show_places: self.interface.show_places,
            show_bottom_bar: self.interface.show_bottom_bar,
            ui_font: self.interface.ui_font,
            text_preview_style: self.interface.text_preview_style,
            alternate_columns: self.interface.alternate_columns,
            zoom: zoom_percent(ctx.zoom_factor()),
            page: Page::Interface,
            error: None,
            open_with: open_with::CommandSettings::default(),
            custom_commands: custom_commands::CommandSettings::default(),
            plugins: self.plugins.preferences.clone(),
        });
    }

    pub(crate) fn open_command_settings(&mut self, ctx: &egui::Context, extension: Option<&str>) {
        self.open_settings(ctx);
        if let Some(preferences) = &mut self.preferences {
            preferences.page = Page::OpenWith;
            preferences.open_with.add(extension);
        }
    }

    pub(crate) fn show_settings(&mut self, ctx: &egui::Context) {
        let Some(mut preferences) = self.preferences.take() else {
            return;
        };
        let viewport = ctx.content_rect().size();
        let width = (viewport.x - 36.).min(620.);
        let height = (viewport.y - 154.).min(330.);
        let tree_width = if self.interface.ui_font == UiFont::DejaVuSansMono {
            168.
        } else {
            146.
        };
        let mut cancel = false;
        let mut save = false;

        let modal = egui::Modal::new(Id::unique("deshcmd-settings")).show(ctx, |ui| {
            ui.set_width(width);
            ui.horizontal(|ui| {
                ui.label(label("Settings", 21., TEXT).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    cancel = icon_button(ui, Icon::Close, "Close Settings", true).clicked();
                });
            });
            ui.separator();
            ui.allocate_ui_with_layout(
                vec2(width, height),
                Layout::left_to_right(Align::Min),
                |ui| {
                    ui.set_height(height);
                    ui.allocate_ui_with_layout(
                        vec2(tree_width, height),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(tree_width);
                            egui::ScrollArea::vertical()
                                .id_salt("settings-tree")
                                .max_height(height)
                                .auto_shrink([false, false])
                                .show(ui, |ui| preferences.tree(ui));
                        },
                    );
                    ui.separator();
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), height),
                        Layout::top_down(Align::Min),
                        |ui| {
                            if preferences.page == Page::OpenWith {
                                ui.set_height(height);
                                preferences.page(ui, &mut self.plugins);
                            } else {
                                egui::ScrollArea::vertical()
                                    .id_salt(("settings-page", preferences.page.title()))
                                    .max_height(height)
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        preferences.page(ui, &mut self.plugins);
                                        if preferences.page == Page::ImageDirectories
                                            && ui.button("Add directory…").clicked()
                                            && let Some(path) = self.desktop.pick_directory(
                                                &self.engine.home,
                                                "Allow local images within directory",
                                            )
                                            && path.parent().is_some()
                                        {
                                            preferences.image_directories.insert(path, true);
                                        }
                                    });
                            }
                        },
                    );
                },
            );
            if let Some(error) = &preferences.error {
                ui.label(label(error, 12., RED));
            }
            ui.separator();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                save = ui
                    .add(egui::Button::new(label("Save", 13., BASE).strong()).fill(ACCENT))
                    .clicked();
                cancel |= ui.button("Cancel").clicked();
            });
        });
        if preferences.custom_commands.is_editing() {
            preferences
                .custom_commands
                .show_editor(ctx, &mut preferences.workspace.custom_commands);
        } else if preferences.open_with.is_editing() {
            let commands = &mut preferences.workspace.open_with_commands;
            preferences
                .open_with
                .show_editor(ctx, commands, &mut *self.desktop, &self.engine.home);
        } else {
            if save && !cancel {
                match self.save_settings(&preferences, ctx) {
                    Ok(()) => return,
                    Err(error) => preferences.error = Some(error.to_string()),
                }
            }
            if cancel || modal.should_close() {
                return;
            }
        }
        self.preferences = Some(preferences);
    }

    fn save_settings(
        &mut self,
        preferences: &Preferences,
        ctx: &egui::Context,
    ) -> std::io::Result<()> {
        let draft = &preferences.workspace;
        for (index, command) in draft.open_with_commands.iter().enumerate() {
            command.validate().map_err(|error| {
                std::io::Error::new(
                    error.kind(),
                    format!("Open with command {} — {error}", index + 1),
                )
            })?;
        }
        for command in &draft.custom_commands {
            command.validate()?;
        }
        if self.engine.settings.ignore != draft.ignore {
            self.engine.set_ignore(draft.ignore.clone())?;
        }

        let settings = &mut self.engine.settings;
        let toggle_hidden = settings.show_hidden != draft.show_hidden;
        settings.stacked = draft.stacked;
        settings.split = draft.split;
        settings.linked = draft.linked;
        settings.auto_refresh = draft.auto_refresh;
        settings.double_click_new_tab = draft.double_click_new_tab;
        settings.parallel_workers = draft.parallel_workers.clamp(1, MAX_PARALLEL_WORKERS);
        settings.select_transfer_name = draft.select_transfer_name;
        settings.confirm_trash = draft.confirm_trash;
        settings.confirm_delete = draft.confirm_delete;
        settings.show_modified_time = draft.show_modified_time;
        settings
            .open_with_commands
            .clone_from(&draft.open_with_commands);
        settings.custom_commands.clone_from(&draft.custom_commands);
        settings.columns.clone_from(&draft.columns);
        settings
            .alternate_columns
            .clone_from(&draft.alternate_columns);
        self.interface.tree = preferences.directory_tree;
        for side in Side::ALL {
            let pane = &mut self.interface.panes[side.index()];
            if preferences.persistent_inline_filters[side.index()] {
                pane.filter_panel = crate::panes::FilterPanelState::Persistent;
            } else if pane.filter_panel == crate::panes::FilterPanelState::Persistent {
                self.close_inline_filter(side);
            }
        }
        self.interface.show_places = preferences.show_places;
        self.interface.show_bottom_bar = preferences.show_bottom_bar;
        self.interface.alternate_columns = preferences.alternate_columns;
        self.previews
            .set_image_directories(preferences.image_directories.clone());
        self.interface.text_preview_style = preferences.text_preview_style;
        if self.plugins.preferences != preferences.plugins {
            self.plugins.preferences.clone_from(&preferences.plugins);
            self.previews.set_providers(self.plugins.providers());
        }
        ctx.set_zoom_factor(zoom_factor(preferences.zoom));
        if self.interface.ui_font != preferences.ui_font {
            self.interface.ui_font = preferences.ui_font;
            set_ui_font(ctx, preferences.ui_font);
        }

        if toggle_hidden {
            self.engine.dispatch(Command::ToggleHidden);
        }
        self.engine
            .set_sort_preferences(draft.natural_sort, draft.directories_first);
        ctx.request_repaint();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::TestDesktop;

    #[test]
    fn open_with_settings_prefill_validate_and_persist_multiple_rules() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().to_path_buf();
        let ctx = egui::Context::default();
        let creation = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(
            &creation,
            Box::new(TestDesktop::default()),
            path.clone(),
            [path.clone(), path],
            true,
        );
        app.open_command_settings(&ctx, Some("JPG"));
        let mut draft = app.preferences.take().unwrap();
        assert!(draft.page == Page::OpenWith);
        assert!(draft.open_with.is_editing());
        assert!(draft.workspace.open_with_commands.is_empty());
        assert!(app.engine.settings.open_with_commands.is_empty());

        let mut rule = deshcmd_engine::OpenWithCommand::for_extension(Some("JPG"));
        rule.name = "Edit image".into();
        rule.executable = "image-editor".into();
        let mut another = rule.clone();
        another.name = "View image".into();
        draft.workspace.open_with_commands = vec![rule, another];
        draft.workspace.open_with_commands[1].name.clear();
        assert!(app.save_settings(&draft, &ctx).is_err());
        assert!(app.engine.settings.open_with_commands.is_empty());
        draft.workspace.open_with_commands[1].name = "View image".into();
        app.save_settings(&draft, &ctx).unwrap();

        let stored = serde_json::to_string(&app.engine.snapshot()).unwrap();
        let restored: Settings = serde_json::from_str(&stored).unwrap();
        assert_eq!(
            restored.open_with_commands,
            draft.workspace.open_with_commands
        );
        let old: Settings = serde_json::from_str("{}").unwrap();
        assert!(old.open_with_commands.is_empty());
    }

    #[test]
    fn deletion_confirmations_default_on_and_can_be_saved_independently() {
        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path().to_owned();
        let ctx = egui::Context::default();
        let creation = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(
            &creation,
            Box::new(TestDesktop::default()),
            path.clone(),
            [path.clone(), path],
            true,
        );
        let older_settings: Settings = serde_json::from_str("{}").unwrap();
        assert!(older_settings.confirm_trash && older_settings.confirm_delete);
        app.engine.settings.confirm_delete = false;
        app.open_settings(&ctx);
        let mut draft = app.preferences.take().unwrap();
        draft.workspace.confirm_trash = false;
        draft.workspace.confirm_delete = true;
        app.save_settings(&draft, &ctx).unwrap();

        let restored: Settings =
            serde_json::from_str(&serde_json::to_string(&app.engine.snapshot()).unwrap()).unwrap();
        assert!(!restored.confirm_trash && restored.confirm_delete);
    }

    #[test]
    fn transfer_name_selection_defaults_on_and_can_be_disabled() {
        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path().to_owned();
        let ctx = egui::Context::default();
        let creation = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(
            &creation,
            Box::new(TestDesktop::default()),
            path.clone(),
            [path.clone(), path],
            true,
        );
        let older_settings: Settings = serde_json::from_str("{}").unwrap();
        assert!(older_settings.select_transfer_name);
        app.open_settings(&ctx);
        let mut draft = app.preferences.take().unwrap();
        draft.workspace.select_transfer_name = false;
        app.save_settings(&draft, &ctx).unwrap();
        let restored: Settings =
            serde_json::from_str(&serde_json::to_string(&app.engine.snapshot()).unwrap()).unwrap();
        assert!(!restored.select_transfer_name);
    }

    #[test]
    fn parallel_worker_limit_defaults_and_persists() {
        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path().to_owned();
        let ctx = egui::Context::default();
        let creation = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(
            &creation,
            Box::new(TestDesktop::default()),
            path.clone(),
            [path.clone(), path],
            true,
        );
        let older_settings: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(older_settings.parallel_workers, 2);
        app.open_settings(&ctx);
        let mut draft = app.preferences.take().unwrap();
        draft.workspace.parallel_workers = 5;
        app.save_settings(&draft, &ctx).unwrap();

        let saved = serde_json::to_string(&app.engine.snapshot()).unwrap();
        let restored: Settings = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored.parallel_workers, 5);
    }

    #[test]
    fn modified_time_preference_is_enabled_by_default_and_can_be_saved_off() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().to_path_buf();
        let ctx = egui::Context::default();
        let creation = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(
            &creation,
            Box::new(TestDesktop::default()),
            path.clone(),
            [path.clone(), path],
            true,
        );

        let older_settings: Settings = serde_json::from_str("{}").unwrap();
        assert!(older_settings.show_modified_time);
        app.open_settings(&ctx);
        let mut draft = app.preferences.take().unwrap();
        assert!(draft.workspace.show_modified_time);
        draft.workspace.show_modified_time = false;
        app.save_settings(&draft, &ctx).unwrap();

        let saved = serde_json::to_string(&app.engine.snapshot()).unwrap();
        let restored: Settings = serde_json::from_str(&saved).unwrap();
        assert!(!restored.show_modified_time);
    }
}

#[cfg(test)]
mod view_tests;
