use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::time::Instant;

use deshcmd_engine::{
    self as engine, Column, Command, Entry, Location, Pane, Select, Side, Tab, TabLock, View,
};
use eframe::egui;
use egui::{
    Align, Align2, Color32, FontId, Id, Layout, Rect, Response, Sense, Stroke, Ui, pos2, vec2,
};

use crate::dialogs::{self, Tool};
use crate::folder_sizes::FolderSizes;
use crate::loading::{pending_since, spinner_ready};
use crate::open_with;
use crate::path_completion::PathCompletion;
use crate::previews::{CachedPreview, GALLERY_PIXELS, Previews};
use crate::text_preview::{FONT_SIZE_RANGE, LargeTextView, TextPreviewStyle, show_text};
use crate::{Action, child, path_label, theme::*};

// Tabs, navigation, and room for the details header and one row.
pub(crate) const MIN_HEIGHT: f32 = 142.;
const FILTER_HEIGHT: f32 = 37.;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum FilterPanelState {
    #[default]
    Hidden,
    Temporary,
    Persistent,
}

#[derive(Default)]
pub(crate) struct PanelUi {
    tab_id: u64,
    base: PathBuf,
    path_draft: String,
    path_completion: PathCompletion,
    filter: String,
    last_filter: String,
    pub(crate) filter_panel: FilterPanelState,
    request_filter: bool,
    editing_path: bool,
    request_path: bool,
    active_tab_in_strip: Option<(usize, u64, String, f32)>,
    large_text: Option<LargeTextView>,
    pub(crate) preview_text_id: Option<Id>,
    pub(crate) preview_header_ids: Option<[Id; 2]>,
    preview_page: Option<(u64, u64, Range<usize>)>,
    folder_sizes: FolderSizes,
    listing_pending: Option<((u64, u64), Instant)>,
    navigation_pending: Option<((u64, u64), Instant)>,
}
pub(crate) struct PaneScreen<'a> {
    pub pane: &'a Pane,
    pub side: Side,
    pub active: bool,
    pub home: &'a Path,
    pub space: Option<(u64, u64)>,
    pub columns: &'a [Column],
    pub show_modified_time: bool,
    pub double_click_new_tab: bool,
    pub show_file_tooltips: bool,
    pub open_with: &'a mut open_with::Menu,
    pub open_with_commands: &'a [engine::OpenWithCommand],
    pub custom_commands: &'a [engine::CustomCommand],
    pub reveal_cursor: bool,
    pub pending_jobs: &'a [&'a engine::Job],
    pub preview: Option<(Option<&'a Entry>, &'a mut TextPreviewStyle)>,
    pub history_preview: Option<engine::HistoryPreview<'a>>,
}

#[derive(Clone)]
struct Drag(Vec<PathBuf>);

pub(crate) fn filter_id(side: Side) -> Id {
    Id::unique(("filter", side.index()))
}
pub(crate) fn path_id(side: Side) -> Id {
    Id::unique(("path", side.index()))
}

impl PanelUi {
    pub fn set_filter_text(&mut self, text: &str) {
        self.filter = text.to_owned();
    }

    pub fn focus_filter(&mut self) {
        self.editing_path = false;
        self.request_path = false;
        self.path_completion.clear();
        if self.filter_panel == FilterPanelState::Hidden {
            self.filter_panel = FilterPanelState::Temporary;
        }
        self.request_filter = true;
    }

    pub fn min_height(&self) -> f32 {
        if self.filter_panel == FilterPanelState::Hidden {
            MIN_HEIGHT
        } else {
            MIN_HEIGHT + FILTER_HEIGHT
        }
    }

    pub fn close_filter(&mut self) {
        self.filter.clear();
        self.filter_panel = FilterPanelState::Hidden;
        self.request_filter = false;
    }

    pub fn start_path(&mut self) {
        if !self.editing_path {
            self.path_draft = path_label(&self.base);
        }
        self.editing_path = true;
        self.request_path = true;
    }

    pub(crate) fn preview_page(&self, tab: &Tab) -> Option<Range<usize>> {
        self.preview_page
            .as_ref()
            .filter(|(id, generation, _)| *id == tab.id && *generation == tab.listing_generation())
            .map(|(_, _, rows)| rows.clone())
    }

    pub fn show(
        &mut self,
        root: &mut Ui,
        rect: Rect,
        screen: PaneScreen<'_>,
        previews: &mut Previews,
        actions: &mut Vec<Action>,
    ) {
        let PaneScreen {
            pane,
            side,
            active,
            home,
            space,
            columns,
            show_modified_time,
            double_click_new_tab,
            show_file_tooltips,
            open_with,
            open_with_commands,
            custom_commands,
            reveal_cursor,
            preview,
            history_preview,
            pending_jobs,
        } = screen;
        let tab = pane.tab();
        let listing_started = pending_since(
            &mut self.listing_pending,
            (tab.listing_pending() || tab.incomplete_listing() || tab.refreshing())
                .then(|| (tab.id, tab.listing_generation())),
        );
        let navigation_started = pending_since(
            &mut self.navigation_pending,
            tab.pending_navigation().map(|_| tab.navigation_stamp()),
        );
        root.painter().rect(
            rect,
            10.,
            SURFACE,
            Stroke::new(
                1.,
                if active {
                    Color32::from_rgb(92, 134, 96)
                } else {
                    LINE
                },
            ),
            egui::StrokeKind::Inside,
        );
        let rect = if pending_jobs.is_empty() {
            rect
        } else {
            let body = Rect::from_min_max(rect.min, rect.max - vec2(0., 27.));
            operation_status(
                root,
                Rect::from_min_max(
                    pos2(rect.left() + 1., body.bottom()),
                    rect.max - vec2(1., 1.),
                ),
                side,
                pending_jobs,
                actions,
            );
            body
        };
        if let Some(selection) = preview {
            if self.editing_path {
                self.path_completion.clear();
            }
            self.preview_text_id =
                show_preview(root, rect, side, selection, previews, self, actions);
            return;
        }
        self.preview_text_id = None;
        self.preview_header_ids = None;
        self.large_text = None;
        self.folder_sizes.update(root.ctx(), tab);
        let display_path = tab.location().display_path();
        if self.tab_id != tab.id || self.base != display_path {
            self.path_completion.clear();
            self.tab_id = tab.id;
            self.path_draft = path_label(&display_path);
            self.base = display_path;
            self.filter.clone_from(&tab.filter().text);
        }
        if self.last_filter != tab.filter().text {
            self.last_filter.clone_from(&tab.filter().text);
            self.filter.clone_from(&self.last_filter);
        }
        let tabs = Rect::from_min_max(
            rect.min + vec2(9., 5.),
            pos2(rect.right() - 8., rect.top() + 38.),
        );
        self.tabs(
            root,
            tabs,
            pane,
            side,
            (active, double_click_new_tab),
            actions,
        );

        let nav = Rect::from_min_max(
            pos2(rect.left() + 8., tabs.bottom() + 2.),
            pos2(rect.right() - 8., tabs.bottom() + 34.),
        );
        self.navigation(root, nav, tab, side, home, actions);
        let mut body_top = nav.bottom() + 4.;
        if self.filter_panel != FilterPanelState::Hidden {
            let tools = Rect::from_min_max(
                pos2(rect.left() + 12., body_top),
                pos2(rect.right() - 11., body_top + FILTER_HEIGHT - 4.),
            );
            self.tools(root, tools, tab, side, actions);
            body_top = tools.bottom() + 4.;
        }
        let footer_height = 31.;
        let show_status = rect.height() >= self.min_height() + footer_height;
        let body_bottom = if show_status {
            rect.bottom() - footer_height
        } else {
            rect.bottom() - 1.
        };
        let body = Rect::from_min_max(
            pos2(rect.left() + 2., body_top.min(body_bottom)),
            pos2(rect.right() - 2., body_bottom),
        );
        let drop_area = root.interact(
            rect,
            Id::unique(("drop-pane", side.index())),
            Sense::hover(),
        );
        if let Some(payload) = drop_area.dnd_hover_payload::<Drag>()
            && !payload
                .0
                .iter()
                .all(|path| path.parent() == Some(tab.base()))
        {
            root.painter().rect_stroke(
                rect.shrink(3.),
                8.,
                Stroke::new(1.5, ACCENT),
                egui::StrokeKind::Inside,
            );
        }
        let mut contents = child(
            root,
            Id::unique(("file-list", side.index(), tab.id, tab.location())),
            body,
            Layout::top_down(Align::Min),
        );
        contents.spacing_mut().item_spacing = vec2(0., 0.);
        if tab.provisional() && !show_status {
            contents.label(label("Loading more files…", 11., SUB));
        }
        if let Some(preview) = &history_preview
            && body.height() >= 108.
        {
            contents.add(
                egui::Label::new(label(
                    format!("Cached rows · Opening {}", path_label(&preview.path)),
                    12.,
                    SUB,
                ))
                .truncate(),
            );
            for entry in preview.entries().take(3) {
                contents.add(egui::Label::new(label(&entry.name, 12., SUB)).truncate());
            }
            contents.separator();
        }
        let mut row_menus = RowMenus {
            open_with,
            open_with_commands,
            custom_commands,
            show_tooltips: show_file_tooltips,
        };
        let page = match tab.saved.view {
            View::Gallery => gallery(
                &mut contents,
                tab,
                side,
                reveal_cursor,
                &mut row_menus,
                previews,
                actions,
            ),
            View::Compact | View::Details => rows(
                &mut contents,
                tab,
                side,
                ListDisplay {
                    columns: (tab.saved.view == View::Details).then_some(columns),
                    show_modified_time,
                    reveal: reveal_cursor,
                    folder_sizes: &self.folder_sizes,
                },
                &mut row_menus,
                actions,
            ),
        };
        let listing_spinner =
            listing_started.is_some_and(|started| spinner_ready(root.ctx(), started));
        if tab.visible_count() == 0 {
            empty(&mut contents, tab, side, listing_spinner, actions);
        }
        let page = (tab.id, tab.listing_generation(), page);
        if self.preview_page.as_ref() != Some(&page) {
            self.preview_page = Some(page);
            root.ctx().request_repaint();
        }
        if let Some(payload) = drop_area.dnd_release_payload::<Drag>() {
            let moving = root.input(|input| input.modifiers.shift);
            if !payload
                .0
                .iter()
                .all(|path| path.parent() == Some(tab.base()))
            {
                actions.push(Action::Drop {
                    side,
                    paths: payload.0.clone(),
                    destination: tab.location().display_path(),
                    moving,
                });
            }
        }
        if !active
            && drop_area.container_contains_pointer()
            && root.input(|input| input.pointer.button_clicked(egui::PointerButton::Primary))
        {
            actions.insert(0, Action::Command(Command::Focus(side)));
        }
        if show_status {
            let footer = Rect::from_min_max(
                pos2(rect.left() + 1., body_bottom),
                rect.right_bottom() - vec2(1., 1.),
            );
            let navigation_spinner =
                navigation_started.is_some_and(|started| spinner_ready(root.ctx(), started));
            panel_status(
                root,
                footer,
                side,
                tab,
                space,
                self.folder_sizes.footer(),
                (navigation_spinner, listing_spinner),
            );
        }
    }

    fn tabs(
        &mut self,
        root: &mut Ui,
        rect: Rect,
        pane: &Pane,
        side: Side,
        (active, double_click_new_tab): (bool, bool),
        actions: &mut Vec<Action>,
    ) {
        let mut ui = child(
            root,
            Id::unique(("tabs", side.index())),
            rect,
            Layout::left_to_right(Align::Center),
        );
        ui.spacing_mut().item_spacing.x = 4.;
        let add = Rect::from_center_size(pos2(rect.right() - 15., rect.center().y), vec2(29., 30.));
        let mut button = child(
            &mut ui,
            Id::unique("new-tab"),
            add,
            Layout::left_to_right(Align::Center),
        );
        if icon_button(&mut button, Icon::Plus, "New tab · Ctrl+T", true).clicked() {
            actions.push(Action::Command(Command::NewTab(side)));
        }
        let area = Rect::from_min_max(rect.min, pos2(add.left() - 5., rect.bottom()));
        let mut list = child(
            &mut ui,
            Id::unique("strip"),
            area,
            Layout::left_to_right(Align::Center),
        );
        let active_tab = pane.tab();
        let active_label = (pane.active, active_tab.id, active_tab.title(), area.width());
        let reveal_active = self.active_tab_in_strip.as_ref() != Some(&active_label);
        self.active_tab_in_strip = Some(active_label);
        egui::ScrollArea::horizontal()
            .max_width(area.width())
            .auto_shrink([false, true])
            .show(&mut list, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.;
                    let mut centers = Vec::with_capacity(pane.tabs.len());
                    let mut reorder = None;
                    for (index, tab) in pane.tabs.iter().enumerate() {
                        let current = index == pane.active;
                        let title = tab.title();
                        let ink = if current && active {
                            ACCENT
                        } else if current {
                            TEXT
                        } else {
                            SUB
                        };
                        let pinned = tab.saved.pinned;
                        let can_close = !pinned && pane.tabs.len() > 1;
                        let locked = tab.saved.lock != TabLock::Normal;
                        let label_left = 27.;
                        let label_right = if can_close || locked { 22. } else { 10. };
                        let padding = label_left + label_right;
                        let mut job = egui::text::LayoutJob::simple_singleline(
                            title.clone(),
                            FontId::proportional(13.),
                            ink,
                        );
                        job.wrap.max_width = (area.width().floor() - padding).max(0.);
                        job.wrap.max_rows = 1;
                        job.wrap.break_anywhere = true;
                        let galley = ui.painter().layout_job(job);
                        let elided = galley.elided;
                        let width = galley.size().x.ceil() + padding;
                        let (rect, response) =
                            ui.allocate_exact_size(vec2(width, 29.), Sense::click_and_drag());
                        centers.push(rect.center().x);
                        if current && reveal_active {
                            response.scroll_to_me(None);
                        }
                        if current || response.hovered() {
                            ui.painter().rect_filled(
                                rect,
                                6.,
                                if current && active {
                                    ACCENT_DARK
                                } else {
                                    RAISED
                                },
                            );
                        }
                        let icon = if pinned { Icon::Pin } else { Icon::Folder };
                        icon.draw(ui, pos2(rect.left() + 14., rect.center().y), 14., ink);
                        ui.painter().galley(
                            pos2(
                                rect.left() + label_left,
                                rect.center().y - galley.size().y / 2.,
                            ),
                            galley,
                            ink,
                        );
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::Role::Button,
                                true,
                                if pinned {
                                    format!("{title}, pinned tab")
                                } else {
                                    format!("{title} tab")
                                },
                            )
                        });
                        let trailing_icon = pos2(rect.right() - 11., rect.center().y);
                        let mut close_clicked = false;
                        let mut close_hovered = false;
                        if can_close {
                            let close = ui.interact(
                                Rect::from_center_size(trailing_icon, vec2(17., 20.)),
                                ui.scope_id().with(("close", tab.id)),
                                Sense::click(),
                            );
                            close_hovered = close.hovered();
                            if !locked && (current || response.hovered() || close_hovered) {
                                Icon::Close.draw(
                                    ui,
                                    trailing_icon,
                                    10.,
                                    if close_hovered { RED } else { MUTED },
                                );
                            }
                            close_clicked = close.clicked() || response.middle_clicked();
                        }
                        if locked {
                            Icon::Link.draw(
                                ui,
                                trailing_icon,
                                10.,
                                if close_hovered { ACCENT } else { MUTED },
                            );
                        }
                        if close_clicked {
                            actions.push(Action::Command(Command::CloseTab(side, index)));
                        } else if response.clicked() {
                            actions.push(Action::Command(Command::Tab(side, index)));
                        }
                        if response.drag_stopped()
                            && let Some(pos) = ui.input(|input| input.pointer.latest_pos())
                            && area.contains(pos)
                        {
                            reorder = Some((index, pos.x));
                        }
                        if let Some(payload) = response.dnd_release_payload::<Drag>() {
                            let moving = ui.input(|input| input.modifiers.shift);
                            actions.push(Action::Drop {
                                side,
                                paths: payload.0.clone(),
                                destination: tab.location().display_path(),
                                moving,
                            });
                        }
                        response
                            .on_hover_ui(|ui| {
                                if elided {
                                    ui.label(&title);
                                }
                                if pinned {
                                    ui.label("Pinned tab");
                                }
                                ui.label(path_label(&tab.location().display_path()));
                            })
                            .context_menu(|ui| {
                                let pin_label = if pinned { "Unpin tab" } else { "Pin tab" };
                                if ui.button(pin_label).clicked() {
                                    actions
                                        .push(Action::Command(Command::ToggleTabPin(side, index)));
                                    ui.close();
                                }
                                if ui.button("Rename tab").clicked() {
                                    actions.push(Action::Tool(side, Tool::RenameTab(index)));
                                    ui.close();
                                }
                                ui.menu_button("Tab lock", |ui| {
                                    for (label, lock) in [
                                        ("Normal", TabLock::Normal),
                                        ("Lock path", TabLock::Locked),
                                        ("Reset when leaving tab", TabLock::Reset),
                                        ("Open folders in new tabs", TabLock::NewTab),
                                    ] {
                                        if ui
                                            .selectable_label(tab.saved.lock == lock, label)
                                            .clicked()
                                        {
                                            actions.push(Action::Command(Command::LockTab(
                                                side, index, lock,
                                            )));
                                            ui.close();
                                        }
                                    }
                                });
                                if ui
                                    .add_enabled(
                                        !pinned,
                                        egui::Button::new("Move tab to other panel"),
                                    )
                                    .clicked()
                                {
                                    actions
                                        .push(Action::Command(Command::SendTab(side, index, true)));
                                    ui.close();
                                }
                                if ui.button("Copy tab to other panel").clicked() {
                                    actions.push(Action::Command(Command::SendTab(
                                        side, index, false,
                                    )));
                                    ui.close();
                                }
                                if ui.button("Close duplicate tabs").clicked() {
                                    actions.push(Action::Command(Command::CloseDuplicates(side)));
                                    ui.close();
                                }
                                if ui
                                    .add_enabled(can_close, egui::Button::new("Close tab"))
                                    .clicked()
                                {
                                    actions.push(Action::Command(Command::CloseTab(side, index)));
                                    ui.close();
                                }
                            });
                    }
                    let after_tabs = ui.cursor().left();
                    if double_click_new_tab && after_tabs < area.right() {
                        let empty =
                            Rect::from_min_max(pos2(after_tabs, area.top()), area.right_bottom());
                        if ui
                            .interact(empty, ui.scope_id().with("empty-tab-strip"), Sense::click())
                            .double_clicked()
                        {
                            actions.push(Action::Command(Command::NewTab(side)));
                        }
                    }
                    if let Some((from, x)) = reorder {
                        let to = centers
                            .iter()
                            .enumerate()
                            .filter(|&(index, center)| index != from && *center < x)
                            .count();
                        if to != from {
                            actions.push(Action::Command(Command::ReorderTab(side, from, to)));
                        }
                    }
                });
            });
    }

    fn navigation(
        &mut self,
        root: &mut Ui,
        rect: Rect,
        tab: &Tab,
        side: Side,
        home: &Path,
        actions: &mut Vec<Action>,
    ) {
        let mut ui = child(
            root,
            Id::unique(("nav", side.index())),
            rect,
            Layout::left_to_right(Align::Center),
        );
        ui.spacing_mut().item_spacing.x = 1.;
        let back = icon_button(&mut ui, Icon::Back, "Back · Alt+Left", tab.can_back());
        if back.clicked() {
            actions.push(Action::Command(Command::Back(side)));
        }
        back.context_menu(|ui| {
            ui.label(label("Directory history", 12., MUTED));
            egui::ScrollArea::vertical()
                .max_height(250.)
                .show(ui, |ui| {
                    for (index, location) in tab.history().enumerate().rev() {
                        if ui.button(path_label(&location.display_path())).clicked() {
                            actions.push(Action::Command(Command::History(side, index)));
                            ui.close();
                        }
                    }
                });
        });
        if icon_button(
            &mut ui,
            Icon::Next,
            "Forward · Alt+Right",
            tab.can_forward(),
        )
        .clicked()
        {
            actions.push(Action::Command(Command::Forward(side)));
        }
        let up = if let Location::Archive { folder, .. } = tab.location() {
            ui.small_button(if folder.as_os_str().is_empty() {
                "Exit archive"
            } else {
                "Up"
            })
            .on_hover_text("Go up one level · Left")
        } else {
            icon_button(
                &mut ui,
                Icon::Up,
                "Parent folder · Left",
                tab.base().parent().is_some() || !matches!(tab.location(), Location::Directory(_)),
            )
        };
        if up.clicked() {
            actions.push(Action::Command(Command::Parent(side)));
        }
        ui.add_space(4.);
        let width = ui.available_width().max(0.);
        let (path_rect, path_response) = ui.allocate_exact_size(vec2(width, 29.), Sense::click());
        ui.painter().rect(
            path_rect,
            6.,
            BASE,
            Stroke::new(1., LINE),
            egui::StrokeKind::Inside,
        );
        let path_ui_rect = path_rect.shrink2(vec2(5., 1.));
        let mut path_ui = child(
            &mut ui,
            Id::unique("breadcrumb"),
            path_ui_rect,
            Layout::left_to_right(Align::Center),
        );
        path_ui.spacing_mut().item_spacing.x = 1.;
        if self.editing_path {
            let id = path_id(side);
            self.path_completion.poll();
            let completion = self.path_completion.keyboard(root.ctx(), id);
            let field = path_ui.allocate_ui_with_layout(
                path_ui_rect.size(),
                Layout::centered_and_justified(path_ui.layout().main_dir()),
                |ui| {
                    egui::TextEdit::singleline(&mut self.path_draft)
                        .id(id)
                        .event_filter(egui::EventFilter {
                            tab: self.path_completion.available(),
                            horizontal_arrows: true,
                            vertical_arrows: true,
                            escape: true,
                        })
                        .frame(egui::Frame::NONE)
                        .align(Align2::LEFT_CENTER)
                        .font(egui::TextStyle::Monospace)
                        .show(ui)
                },
            );
            let field = field.inner;
            let edit = &field.response;
            if self.request_path {
                edit.request_focus();
                self.request_path = false;
            } else if (edit.has_focus() || edit.lost_focus())
                && root.input(|input| input.key_pressed(egui::Key::Enter))
            {
                let draft = self
                    .path_completion
                    .selected()
                    .filter(|_| !edit.changed())
                    .unwrap_or(&self.path_draft);
                let input = dialogs::path_input_text(draft);
                if !input.is_empty() {
                    let path = if draft == path_label(&self.base) {
                        self.base.clone()
                    } else {
                        PathBuf::from(input)
                    };
                    actions.push(Action::Path(side, path));
                }
                edit.surrender_focus();
                self.editing_path = false;
                self.path_completion.clear();
            } else {
                if edit.changed() {
                    self.path_completion
                        .request(root.ctx(), tab.base(), home, &self.path_draft);
                }
                let escape = root.input(|input| input.key_pressed(egui::Key::Escape));
                let completion = if escape {
                    None
                } else {
                    completion
                        .filter(|_| !edit.changed())
                        .or_else(|| self.path_completion.popup(&field))
                };
                if let Some(path) = completion {
                    self.path_draft = path;
                    if let Some(mut state) = egui::TextEdit::load_state(root.ctx(), id) {
                        let end = egui::text::CCursor::new(self.path_draft.chars().count());
                        state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::one(end)));
                        egui::TextEdit::store_state(root.ctx(), id, state);
                    }
                    edit.request_focus();
                    self.path_completion
                        .request(root.ctx(), tab.base(), home, &self.path_draft);
                    root.ctx().request_repaint();
                } else if escape || !edit.has_focus() || edit.clicked_elsewhere() {
                    edit.surrender_focus();
                    self.editing_path = false;
                    self.path_completion.clear();
                }
            }
        } else {
            let display_path = tab.location().display_path();
            let crumbs = crumbs(&display_path, home);
            let label_width = |text: &str| {
                path_ui
                    .painter()
                    .layout_no_wrap(text.to_owned(), FontId::proportional(12.), TEXT)
                    .size()
                    .x
                    + 19.
            };
            let mut total = 0.;
            let mut start = crumbs.len();
            for (text, _) in crumbs.iter().rev() {
                total += label_width(text);
                if total > width - 8. && start < crumbs.len() {
                    break;
                }
                start -= 1;
            }
            for (idx, (text, path)) in crumbs.iter().enumerate().skip(start) {
                if idx > start {
                    let (separator, _) =
                        path_ui.allocate_exact_size(vec2(11., 22.), Sense::hover());
                    Icon::Chevron.draw(&path_ui, separator.center(), 10., MUTED);
                }
                if path_ui
                    .add(
                        egui::Button::new(label(
                            text,
                            12.,
                            if idx == crumbs.len() - 1 { TEXT } else { SUB },
                        ))
                        .frame(false),
                    )
                    .clicked()
                {
                    if idx == crumbs.len() - 1 {
                        self.start_path();
                    } else {
                        actions.push(Action::Path(side, path.clone()));
                    }
                }
            }
            if path_response.clicked() {
                self.start_path();
            }
            path_response.on_hover_text(path_label(&display_path));
        }
    }

    fn tools(
        &mut self,
        root: &mut Ui,
        rect: Rect,
        tab: &Tab,
        side: Side,
        actions: &mut Vec<Action>,
    ) {
        let mut ui = child(
            root,
            Id::unique(("panel-tools", side.index())),
            rect,
            Layout::left_to_right(Align::Center),
        );
        let width = (rect.width() - 137.).clamp(60., 450.);
        let (filter_rect, _) = ui.allocate_exact_size(vec2(width, 28.), Sense::hover());
        ui.painter().rect(
            filter_rect,
            6.,
            RAIL,
            Stroke::new(1., LINE),
            egui::StrokeKind::Inside,
        );
        Icon::Search.draw(
            &ui,
            pos2(filter_rect.left() + 13., filter_rect.center().y),
            13.,
            MUTED,
        );
        let has_clear = !self.filter.is_empty() || tab.filter().is_active();
        let field = Rect::from_min_max(
            filter_rect.min + vec2(22., 1.),
            filter_rect.max - vec2(if has_clear { 23. } else { 5. }, 1.),
        );
        let mut filter = child(
            &mut ui,
            Id::unique("filter-field"),
            field,
            Layout::left_to_right(Align::Center),
        );
        let edit = filter.add_sized(
            field.size(),
            egui::TextEdit::singleline(&mut self.filter)
                .id(filter_id(side))
                .hint_text("Filter by name or mask")
                .align(Align2::LEFT_CENTER)
                .frame(egui::Frame::NONE),
        );
        if std::mem::take(&mut self.request_filter) {
            edit.request_focus();
        }
        if edit.changed() {
            let mut criteria = tab.filter().clone();
            criteria.text.clone_from(&self.filter);
            actions.push(Action::Command(Command::Filter(side, criteria)));
        }
        if has_clear {
            let clear = Rect::from_center_size(
                pos2(filter_rect.right() - 12., filter_rect.center().y),
                vec2(18., 25.),
            );
            let response = ui.interact(clear, ui.scope_id().with("clear-filter"), Sense::click());
            Icon::Close.draw(
                &ui,
                clear.center(),
                10.,
                if response.hovered() { ACCENT } else { MUTED },
            );
            if response.clicked() {
                self.filter.clear();
                actions.push(Action::Command(Command::Filter(
                    side,
                    engine::MatchOptions::filename(""),
                )));
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 1.;
            let close_label = if self.filter_panel == FilterPanelState::Temporary {
                "Close filter (Esc)"
            } else {
                "Close filter"
            };
            if icon_button(ui, Icon::Close, close_label, true).clicked() {
                actions.push(Action::CloseFilter(side));
            }
            for (icon, title, view) in [
                (Icon::Grid, "Gallery", View::Gallery),
                (Icon::List, "Compact list", View::Compact),
                (Icon::Columns, "Details", View::Details),
            ] {
                if action(ui, icon, "", title, true, tab.saved.view == view).clicked() {
                    actions.push(Action::Command(Command::View(side, view)));
                }
            }
        });
    }
}

fn crumbs(path: &Path, home: &Path) -> Vec<(String, PathBuf)> {
    if let Ok(suffix) = path.strip_prefix(home) {
        let mut result = vec![("Home".into(), home.to_path_buf())];
        let mut current = home.to_path_buf();
        for component in suffix.components() {
            current.push(component);
            result.push((
                component.as_os_str().to_string_lossy().into_owned(),
                current.clone(),
            ));
        }
        return result;
    }
    let mut current = PathBuf::new();
    let mut result = Vec::new();
    let mut components = path.components().peekable();
    while let Some(component) = components.next() {
        current.push(component);
        let text = match component {
            Component::Prefix(_) => {
                if !path.has_root() || matches!(components.peek(), Some(Component::RootDir)) {
                    continue;
                }
                path_label(&current)
            }
            Component::RootDir => path_label(&current),
            _ => component.as_os_str().to_string_lossy().into_owned(),
        };
        result.push((text, current.clone()));
    }
    result
}

fn file_scroll_area(
    ui: &Ui,
    salt: &str,
    target: Option<usize>,
    height: f32,
    tab: &Tab,
    columns: usize,
) -> egui::ScrollArea {
    // Keep partial results from clamping the completed listing's saved offset.
    let scroll_salt = (salt, tab.provisional().then(|| tab.listing_generation()));
    let id = ui.make_persistent_id(egui::IdSalt::new(scroll_salt));
    let state = egui::scroll_area::State::load(ui.ctx(), id);
    let area = egui::ScrollArea::vertical()
        .id_salt(scroll_salt)
        .auto_shrink([false, false]);
    if !tab.provisional() {
        let id = ui.make_persistent_id(("provisional-scroll", salt, tab.listing_generation()));
        let anchor = ui.data_mut(|data| data.remove_temp::<PathBuf>(id));
        if target.is_none()
            && let Some(index) = anchor
                .as_deref()
                .and_then(|path| tab.visible_position(path))
        {
            return area.vertical_scroll_offset(
                (index / columns) as f32 * (height + ui.spacing().item_spacing.y),
            );
        }
    }
    if let Some(index) = target {
        let offset = state
            .map(|state| state.clamped_offset().y)
            .unwrap_or_default();
        let top = index as f32 * (height + ui.spacing().item_spacing.y);
        let bottom = top + height;
        if top < offset {
            return area.vertical_scroll_offset(top);
        }
        if bottom > offset + ui.available_height() {
            return area.vertical_scroll_offset((bottom - ui.available_height()).max(0.));
        }
    }
    area
}

fn remember_provisional_scroll(
    ui: &Ui,
    salt: &str,
    tab: &Tab,
    offset: f32,
    stride: f32,
    columns: usize,
) {
    if tab.provisional() {
        let id = ui.make_persistent_id(("provisional-scroll", salt, tab.listing_generation()));
        let row = (offset / stride).floor() as usize;
        ui.data_mut(|data| {
            if row != 0
                && let Some(entry) = tab.visible_entry(row * columns)
            {
                data.insert_temp(id, entry.path.clone());
            } else {
                data.remove::<PathBuf>(id);
            }
        });
    }
}

fn file_row(
    ui: &mut Ui,
    size: egui::Vec2,
    side: Side,
    tab: &Tab,
    entry: &Entry,
) -> (Rect, Response) {
    let (_, rect) = ui.allocate_space(size);
    let id = Id::unique((
        "file-row",
        side.index(),
        tab.id,
        tab.listing_generation(),
        &entry.path,
    ));
    (rect, ui.interact(rect, id, Sense::click_and_drag()))
}

struct ListDisplay<'a> {
    columns: Option<&'a [Column]>,
    show_modified_time: bool,
    reveal: bool,
    folder_sizes: &'a FolderSizes,
}

struct RowMenus<'a> {
    open_with: &'a mut open_with::Menu,
    open_with_commands: &'a [engine::OpenWithCommand],
    custom_commands: &'a [engine::CustomCommand],
    show_tooltips: bool,
}

fn rows(
    ui: &mut Ui,
    tab: &Tab,
    side: Side,
    display: ListDisplay<'_>,
    row_menus: &mut RowMenus<'_>,
    actions: &mut Vec<Action>,
) -> Range<usize> {
    let ListDisplay {
        columns,
        show_modified_time,
        reveal,
        folder_sizes,
    } = display;
    let width = ui.available_width();
    let details = columns.is_some();
    let (columns, show_modified_time) = column_widths(
        columns.unwrap_or(&[Column::Name]),
        width,
        show_modified_time,
    );
    if details {
        let (header, _) = ui.allocate_exact_size(vec2(width, 28.), Sense::hover());
        ui.painter().rect_filled(header, 0., RAISED);
        ui.painter()
            .hline(header.x_range(), header.bottom(), Stroke::new(1., LINE));
        let mut x = header.left();
        for &(column, width) in &columns {
            let rect = Rect::from_min_size(pos2(x, header.top()), vec2(width, header.height()));
            let response = ui
                .interact(
                    rect,
                    ui.scope_id().with(("column", column.label())),
                    Sense::click(),
                )
                .on_hover_text("Click to sort · Shift-click to add to sort");
            if response.clicked() {
                actions.push(Action::Command(Command::Sort(
                    side,
                    column,
                    ui.input(|input| input.modifiers.shift),
                )));
            }
            let sort = tab.saved.sort.iter().find(|item| item.column == column);
            let ink = if sort.is_some() || response.hovered() {
                ACCENT
            } else {
                MUTED
            };
            let name = ui
                .painter()
                .with_clip_rect(rect.intersect(ui.clip_rect()))
                .text(
                    pos2(rect.left() + 13., rect.center().y),
                    Align2::LEFT_CENTER,
                    column.label(),
                    FontId::proportional(11.5),
                    ink,
                );
            if let Some(sort) = sort
                && name.right() + 12. < rect.right()
            {
                let center = pos2(name.right() + 8., rect.center().y);
                let rise = if sort.descending { -2.5 } else { 2.5 };
                ui.painter().add(egui::Shape::line(
                    vec![
                        center + vec2(-2.8, rise),
                        center - vec2(0., rise),
                        center + vec2(2.8, rise),
                    ],
                    Stroke::new(1.1, ink),
                ));
            }
            x += width;
        }
    }
    if tab.visible_count() == 0 {
        return 0..0;
    }
    let h = if details { 36. } else { 29. };
    let target = if reveal { tab.cursor_position() } else { None };
    let output = file_scroll_area(ui, "rows", target, h, tab, 1).show_rows(
        ui,
        h,
        tab.visible_count(),
        |ui, range| {
            for index in range.clone() {
                let entry = tab.visible_entry(index).unwrap();
                let (rect, response) = file_row(ui, vec2(width, h), side, tab, entry);
                row_interaction(ui, &response, entry, tab, side, row_menus, actions);
                let marked = tab.is_marked(&entry.path);
                let focused = tab.cursor_position() == Some(index);
                let background = if marked {
                    ACCENT_DARK
                } else if response.hovered() {
                    HOVER
                } else if index % 2 == 1 {
                    Color32::from_rgb(20, 26, 32)
                } else {
                    SURFACE
                };
                ui.painter().rect_filled(rect, 0., background);
                if marked {
                    ui.painter().vline(
                        rect.left() + 1.,
                        rect.top() + 6. ..=rect.bottom() - 6.,
                        Stroke::new(2., ACCENT),
                    );
                }
                if focused {
                    ui.painter().rect_stroke(
                        rect.shrink2(vec2(3., 2.)),
                        4.,
                        Stroke::new(2., ACCENT),
                        egui::StrokeKind::Inside,
                    );
                }
                ui.painter().hline(
                    rect.x_range(),
                    rect.bottom() - 0.5,
                    Stroke::new(1., Color32::from_rgb(28, 35, 43)),
                );
                let (icon, ink) = icon_for(entry.kind);
                let mut x = rect.left();
                for &(column, width) in &columns {
                    let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(width, h));
                    let painter = ui
                        .painter()
                        .with_clip_rect(cell.shrink2(vec2(5., 0.)).intersect(ui.clip_rect()));
                    if column == Column::Name {
                        let icon_rect =
                            Rect::from_center_size(pos2(x + 23., rect.center().y), vec2(25., 25.));
                        if details {
                            ui.painter()
                                .rect_filled(icon_rect, 6., ink.gamma_multiply(0.13));
                        }
                        icon.draw(ui, icon_rect.center(), 15., ink);
                        if entry.link {
                            Icon::Link.draw(ui, pos2(x + 33., rect.center().y + 7.), 8., SUB);
                        }
                        painter.text(
                            pos2(x + 41., rect.center().y),
                            Align2::LEFT_CENTER,
                            &entry.name,
                            FontId::proportional(14.),
                            if marked {
                                TEXT
                            } else if entry.hidden {
                                SUB
                            } else {
                                TEXT
                            },
                        );
                    } else {
                        painter.text(
                            pos2(x + 13., rect.center().y),
                            Align2::LEFT_CENTER,
                            if column == Column::Size && entry.is_dir() {
                                folder_sizes.column(tab, entry)
                            } else {
                                value(entry, column, show_modified_time)
                            },
                            FontId::proportional(12.),
                            if marked { TEXT } else { SUB },
                        );
                    }
                    x += width;
                }
                folder_drop(ui, &response, entry, side, actions);
            }
            range
        },
    );
    remember_provisional_scroll(
        ui,
        "rows",
        tab,
        output.state.clamped_offset().y,
        h + ui.spacing().item_spacing.y,
        1,
    );
    output.inner
}

fn row_interaction(
    ui: &Ui,
    response: &Response,
    entry: &Entry,
    tab: &Tab,
    side: Side,
    row_menus: &mut RowMenus<'_>,
    actions: &mut Vec<Action>,
) {
    let marked = tab.is_marked(&entry.path);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::ListItem, true, marked, &entry.name)
    });
    let (ctrl, shift) = ui.input(|input| {
        let modifiers = input
            .events
            .iter()
            .rev()
            .find_map(|event| match event {
                egui::Event::PointerButton {
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers,
                    ..
                } => Some(*modifiers),
                _ => None,
            })
            .unwrap_or(input.modifiers);
        (modifiers.ctrl || modifiers.command, modifiers.shift)
    });
    if response.double_clicked() || response.middle_clicked() && entry.is_dir() {
        actions.push(Action::Open(
            side,
            entry.clone(),
            ctrl || response.middle_clicked(),
        ));
    } else if response.clicked() {
        let mode = if shift {
            Select::Extend
        } else if ctrl {
            Select::Toggle
        } else {
            Select::Cursor
        };
        actions.push(Action::Command(Command::Select(
            side,
            entry.path.clone(),
            mode,
        )));
    } else if response.secondary_clicked() && !marked {
        actions.push(Action::Command(Command::Select(
            side,
            entry.path.clone(),
            Select::Focus,
        )));
    }
    if response.drag_started() && entry.archive.is_none() {
        let paths = if marked {
            tab.operands()
        } else {
            vec![entry.path.clone()]
        };
        response.dnd_set_drag_payload(Drag(paths));
    }
    if row_menus.show_tooltips {
        response.clone().on_hover_text({
            let mut hint = format!("{}\n{}", path_label(&entry.path), entry.kind.label());
            if !entry.is_dir() {
                hint.push_str(&format!(" · {}", metric(entry.size)));
            }
            if !entry.comment.is_empty() {
                hint.push_str(&format!("\n{}", entry.comment));
            }
            hint
        });
    }
    let can_open_with = !entry.is_dir() && entry.archive.is_none();
    if can_open_with
        && tab
            .current()
            .is_some_and(|current| current.path == entry.path)
    {
        row_menus.open_with.shortcut_menu(
            response,
            side,
            &entry.path,
            row_menus.open_with_commands,
            actions,
        );
    }
    response.context_menu(|ui| {
        if ui.button("Open").clicked() {
            actions.push(Action::Open(side, entry.clone(), false));
            ui.close();
        }
        if can_open_with {
            row_menus
                .open_with
                .submenu(ui, &entry.path, row_menus.open_with_commands, actions);
        }
        custom_commands_menu(ui, side, tab, entry, row_menus.custom_commands, actions);
        if entry.is_dir() && ui.button("Open in background tab").clicked() {
            actions.push(Action::Open(side, entry.clone(), true));
            ui.close();
        }
        if ui.button("Quick View").clicked() {
            actions.push(Action::ToggleQuick(side));
            ui.close();
        }
        ui.separator();
        dialogs::entry_menu(ui, side, entry, actions);
    });
}

fn command_entries<'a>(tab: &'a Tab, entry: &'a Entry) -> Vec<&'a Entry> {
    if tab.is_marked(&entry.path) {
        tab.marked_entries().collect()
    } else {
        vec![entry]
    }
}

fn custom_commands_menu(
    ui: &mut Ui,
    side: Side,
    tab: &Tab,
    entry: &Entry,
    commands: &[engine::CustomCommand],
    actions: &mut Vec<Action>,
) {
    if commands.is_empty() || entry.archive.is_some() {
        return;
    }

    let entries = command_entries(tab, entry);
    let mut available = commands
        .iter()
        .filter(|command| {
            command.validate().is_ok()
                && !entries.is_empty()
                && entries.iter().all(|entry| command.matches(entry))
        })
        .peekable();
    if available.peek().is_none() {
        return;
    }

    crate::submenu(ui, "Commands", |ui| {
        for command in available {
            if ui.button(command.name.trim()).clicked() {
                let operation = engine::Operation::CustomCommand {
                    command: command.clone(),
                    paths: entries.iter().map(|entry| entry.path.clone()).collect(),
                };
                actions.push(Action::Command(Command::QueueFor(side, operation, false)));
                ui.close();
            }
        }
    });
}

fn folder_drop(ui: &Ui, response: &Response, entry: &Entry, side: Side, actions: &mut Vec<Action>) {
    if !entry.is_dir() {
        return;
    }
    if response.dnd_hover_payload::<Drag>().is_some() {
        ui.painter().rect_stroke(
            response.rect.shrink(2.),
            4.,
            Stroke::new(1., ACCENT),
            egui::StrokeKind::Inside,
        );
    }
    if let Some(payload) = response.dnd_release_payload::<Drag>() {
        actions.push(Action::Drop {
            side,
            paths: payload.0.clone(),
            destination: entry.path.clone(),
            moving: ui.input(|input| input.modifiers.shift),
        });
    }
}

fn gallery(
    ui: &mut Ui,
    tab: &Tab,
    side: Side,
    reveal: bool,
    row_menus: &mut RowMenus<'_>,
    previews: &mut Previews,
    actions: &mut Vec<Action>,
) -> Range<usize> {
    if tab.visible_count() == 0 {
        return 0..0;
    }
    let outer_width = ui.available_width();
    let columns = ((outer_width - 10.) / 123.).floor().max(1.) as usize;
    let width = ((outer_width - 12.) / columns as f32).max(40.);
    let height = 112.;
    let target = if reveal {
        tab.cursor_position().map(|index| index / columns)
    } else {
        None
    };
    let output = file_scroll_area(ui, "gallery", target, height, tab, columns).show_rows(
        ui,
        height,
        tab.visible_count().div_ceil(columns),
        |ui, range| {
            for row in range.clone() {
                ui.horizontal(|ui| {
                    ui.add_space(5.);
                    for index in row * columns..(row * columns + columns).min(tab.visible_count()) {
                        let entry = tab.visible_entry(index).unwrap();
                        let (outer, response) = file_row(ui, vec2(width, height), side, tab, entry);
                        row_interaction(ui, &response, entry, tab, side, row_menus, actions);
                        let rect = outer.shrink(4.);
                        let marked = tab.is_marked(&entry.path);
                        let (icon, ink) = icon_for(entry.kind);
                        ui.painter().rect(
                            rect,
                            10.,
                            if marked {
                                ACCENT_DARK
                            } else if response.hovered() {
                                HOVER
                            } else {
                                RAIL
                            },
                            if tab.cursor_position() == Some(index) {
                                Stroke::new(2., ACCENT)
                            } else {
                                Stroke::new(1., LINE)
                            },
                            egui::StrokeKind::Inside,
                        );
                        let image = Rect::from_min_max(
                            rect.min + vec2(4., 4.),
                            pos2(rect.right() - 4., rect.bottom() - 28.),
                        );
                        if entry.kind == engine::Kind::Image
                            && let Some(CachedPreview::Image { texture, size, .. }) =
                                previews.get(entry, GALLERY_PIXELS)
                        {
                            ui.painter().image(
                                texture.id(),
                                Rect::from_center_size(
                                    image.center(),
                                    contained_size(*size, image.size() - vec2(4., 4.)),
                                ),
                                Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                                Color32::WHITE,
                            );
                        } else {
                            icon.draw(ui, image.center(), 32., ink);
                        }
                        ui.painter()
                            .with_clip_rect(rect.shrink2(vec2(6., 0.)).intersect(ui.clip_rect()))
                            .text(
                                pos2(rect.center().x, rect.bottom() - 14.),
                                Align2::CENTER_CENTER,
                                &entry.name,
                                FontId::proportional(12.),
                                if marked { ACCENT } else { TEXT },
                            );
                        folder_drop(ui, &response, entry, side, actions);
                    }
                });
            }
            range
        },
    );
    remember_provisional_scroll(
        ui,
        "gallery",
        tab,
        output.state.clamped_offset().y,
        height + ui.spacing().item_spacing.y,
        columns,
    );
    output.inner.start * columns..(output.inner.end * columns).min(tab.visible_count())
}

fn empty(ui: &mut Ui, tab: &Tab, side: Side, listing_spinner: bool, actions: &mut Vec<Action>) {
    let in_archive = matches!(tab.location(), Location::Archive { .. });
    let error_title = if tab.archive_locked {
        "Archive locked"
    } else if in_archive {
        "Archive unavailable"
    } else {
        "Folder unavailable"
    };
    let up_label = if matches!(tab.location(), Location::Archive { folder, .. } if folder.as_os_str().is_empty())
    {
        "Exit archive"
    } else {
        "Go up"
    };
    let filtering = tab.filter().is_active();
    let empty_message = if filtering {
        "No matching items"
    } else {
        "This location is empty"
    };
    if ui.available_height() < 45. {
        ui.vertical_centered(|ui| {
            if let Some(message) = tab.error.as_deref() {
                ui.label(label(error_title, 13., TEXT))
                    .on_hover_text(message);
            } else if tab.incomplete_listing() || tab.listing_pending() && tab.entry_count() == 0 {
                ui.label(label("Loading files…", 13., SUB));
            } else {
                ui.label(label(empty_message, 13., TEXT));
            }
        });
        return;
    }
    let offset = (ui.available_height() * 0.28).min(86.);
    ui.add_space(offset);
    ui.vertical_centered(|ui| {
        if let Some(message) = tab.error.as_deref() {
            ui.label(label(error_title, 15., TEXT).strong());
            ui.label(label(message, 12., SUB));
            ui.add_space(5.);
            let primary_label = if tab.archive_locked {
                "Unlock archive…"
            } else {
                "Retry"
            };
            let gap = 8.;
            let font = egui::TextStyle::Body.resolve(ui.style());
            let button_width = |text: &str| {
                let text_width = ui
                    .painter()
                    .layout_no_wrap(text.to_owned(), font.clone(), TEXT)
                    .size()
                    .x;
                text_width + 2. * ui.spacing().button_padding.x
            };
            let row_width = button_width(primary_label) + gap + button_width(up_label);
            let mut buttons = |ui: &mut Ui| {
                if ui.button(primary_label).clicked() {
                    if tab.archive_locked {
                        actions.push(Action::Tool(side, Tool::UnlockArchive));
                    } else {
                        actions.push(Action::Command(Command::Refresh));
                    }
                }
                if ui.button(up_label).clicked() {
                    actions.push(Action::Command(Command::Parent(side)));
                }
            };
            if row_width <= ui.available_width() {
                ui.allocate_ui_with_layout(
                    vec2(row_width, ui.spacing().interact_size.y),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        buttons(ui);
                    },
                );
            } else {
                buttons(ui);
            }
        } else if tab.incomplete_listing() || tab.listing_pending() && tab.entry_count() == 0 {
            if listing_spinner {
                ui.spinner();
            }
            ui.label(label("Loading files…", 13., SUB));
        } else {
            let (rect, _) = ui.allocate_exact_size(vec2(40., 38.), Sense::hover());
            ui.painter().rect_filled(rect, 9., RAISED);
            if filtering {
                Icon::Search
            } else {
                Icon::Folder
            }
            .draw(ui, rect.center(), 21., if filtering { BLUE } else { AMBER });
            ui.add_space(7.);
            ui.label(label(empty_message, 15., TEXT).strong());
            ui.add_space(4.);
            if !filtering
                && matches!(tab.location(), Location::Directory(_))
                && ui.button("New folder").clicked()
            {
                actions.push(Action::Tool(side, Tool::NewFolder));
            }
        }
    });
}

fn column_widths(
    columns: &[Column],
    width: f32,
    show_modified_time: bool,
) -> (Vec<(Column, f32)>, bool) {
    let mut chosen = vec![Column::Name];
    for column in columns {
        if *column != Column::Name && !chosen.contains(column) && chosen.len() < 5 {
            chosen.push(*column);
        }
    }
    let date_only_width = |column| match column {
        Column::Size => 79.,
        Column::Modified => 116.,
        Column::Kind => 87.,
        Column::Extension => 88.,
        Column::Attributes => 90.,
        Column::Path | Column::Comment => 140.,
        _ => 110.,
    };
    let budget = width + 30.;
    let mut estimated_width = chosen.iter().copied().map(date_only_width).sum::<f32>();
    while chosen.len() > 1 && estimated_width > budget {
        estimated_width -= date_only_width(chosen.pop().unwrap());
    }
    let time_width = 36.;
    let show_modified_time = show_modified_time
        && chosen.contains(&Column::Modified)
        && estimated_width + time_width <= budget;
    let mut columns: Vec<_> = chosen
        .into_iter()
        .map(|column| {
            let width = date_only_width(column);
            if column == Column::Modified && show_modified_time {
                (column, width + time_width)
            } else {
                (column, width)
            }
        })
        .collect();
    columns[0].1 = width - columns.iter().skip(1).map(|(_, width)| width).sum::<f32>();
    (columns, show_modified_time)
}

pub(crate) fn value(entry: &Entry, column: Column, show_modified_time: bool) -> String {
    match column {
        Column::Name => entry.name.clone(),
        Column::Size => {
            if entry.is_dir() {
                "—".into()
            } else {
                metric(entry.size)
            }
        }
        Column::Modified => entry
            .modified
            .map(|date| {
                let format = if show_modified_time {
                    "%d %b %Y %H:%M"
                } else {
                    "%d %b %Y"
                };
                chrono::DateTime::<chrono::Local>::from(date)
                    .format(format)
                    .to_string()
            })
            .unwrap_or_else(|| "—".into()),
        Column::Kind => entry.kind.label().into(),
        Column::Extension => entry.extension.clone(),
        Column::Path => path_label(&entry.path),
        Column::Attributes => entry.attributes.clone(),
        Column::Comment => entry.comment.clone(),
    }
}

fn operation_status(
    root: &mut Ui,
    rect: Rect,
    side: Side,
    jobs: &[&engine::Job],
    actions: &mut Vec<Action>,
) {
    root.painter().rect_filled(
        rect,
        egui::CornerRadius {
            nw: 0,
            ne: 0,
            sw: 9,
            se: 9,
        },
        OPERATION_SURFACE,
    );
    root.painter()
        .hline(rect.x_range(), rect.top(), Stroke::new(1., LINE));
    let mut ui = child(
        root,
        Id::unique(("operation-status", side.index())),
        rect.shrink2(vec2(10., 1.)),
        Layout::left_to_right(Align::Center),
    );
    let summary = |job: &engine::Job| {
        let mut summary = format!("{} · {}", job.title, job.state.label());
        if let Some(status) = crate::verification_status(&job.progress, job.state) {
            summary.push_str(" · ");
            summary.push_str(&status);
        }
        summary
    };
    let more = jobs.len().saturating_sub(2);
    let details = jobs
        .iter()
        .map(|job| summary(job))
        .collect::<Vec<_>>()
        .join("\n");
    let text = if more > 0 {
        format!("{}  |  {}  +{more}", summary(jobs[0]), summary(jobs[1]))
    } else {
        jobs.iter()
            .map(|job| summary(job))
            .collect::<Vec<_>>()
            .join("  |  ")
    };
    let progress = if jobs.len() == 1 {
        jobs[0].progress.overall()
    } else {
        None
    };
    let reserved = if progress.is_some() { 158. } else { 68. };
    ui.add_sized(
        vec2((ui.available_width() - reserved).max(0.), 20.),
        egui::Label::new(label(text, 11., SUB)).truncate(),
    )
    .on_hover_text(details);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if ui
            .small_button("Queue")
            .on_hover_text("Show operation queue")
            .clicked()
        {
            actions.push(Action::ShowQueue);
        }
        if let Some((done, total)) = progress {
            ui.add(crate::operation_progress(done, total, 80.));
        }
    });
}

fn panel_status(
    root: &mut Ui,
    rect: Rect,
    side: Side,
    tab: &Tab,
    space: Option<(u64, u64)>,
    size: Option<&str>,
    (navigation_spinner, listing_spinner): (bool, bool),
) {
    root.painter()
        .hline(rect.x_range(), rect.top(), Stroke::new(1., LINE));
    let mut ui = child(
        root,
        Id::unique(("panel-status", side.index())),
        rect.shrink2(vec2(12., 2.)),
        Layout::left_to_right(Align::Center),
    );
    if let Some(path) = tab.pending_navigation() {
        if navigation_spinner {
            ui.spinner();
        }
        ui.add(egui::Label::new(label("Opening…", 11., ACCENT)).truncate())
            .on_hover_text(path_label(path));
    }
    let shown = tab.visible_count();
    if listing_spinner
        && (tab.provisional() || tab.refreshing() || tab.listing_pending() && shown != 0)
    {
        ui.spinner();
    }
    if tab.provisional() {
        ui.label(mono(format!("{shown} shown · loading…"), 11., ACCENT));
    } else if tab.refreshing() {
        ui.add(egui::Label::new(label("Refreshing…", 11., ACCENT)).truncate());
    }
    let mut title = if tab.marked_count() > 0 {
        format!("{} selected", tab.marked_count())
    } else if tab.provisional() {
        String::new()
    } else if shown == 1 {
        "1 item".into()
    } else {
        format!("{shown} items")
    };
    if let Some(size) = size {
        if !title.is_empty() {
            title.push_str(" · ");
        }
        title.push_str(size);
    }
    if !title.is_empty() {
        ui.label(mono(
            title,
            11.,
            if tab.marked_count() == 0 { SUB } else { ACCENT },
        ));
    }
    if tab.filter().is_active() {
        ui.label(label("Filtered", 11., ACCENT))
            .on_hover_text("Ctrl+F to edit the inline filter");
    }
    if tab.skipped > 0 {
        ui.label(label(format!("{} unavailable", tab.skipped), 11., AMBER));
    }
    if !matches!(tab.location(), Location::Directory(_)) {
        ui.label(label(tab.title(), 11., BLUE));
    }
    if let Some((free, total)) = space {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.available_width() > 100. {
                ui.label(mono(format!("{} free", metric(free)), 11., MUTED))
                    .on_hover_text(format!("{} free of {}", metric(free), metric(total)));
            }
        });
    }
}

fn show_preview(
    root: &mut Ui,
    rect: Rect,
    side: Side,
    (entry, style): (Option<&Entry>, &mut TextPreviewStyle),
    previews: &mut Previews,
    pane: &mut PanelUi,
    actions: &mut Vec<Action>,
) -> Option<Id> {
    let source = side.other();
    if pane.large_text.as_ref().is_some_and(|view| {
        entry.is_none_or(|entry| entry.archive.is_some() || !view.matches(entry))
    }) {
        pane.large_text = None;
    }
    let mut ui = child(
        root,
        Id::unique(("quickview", side.index())),
        rect.shrink2(vec2(13., 9.)),
        Layout::top_down(Align::Min),
    );
    let preview = entry
        .filter(|entry| !entry.is_dir())
        .and_then(|entry| previews.quick_preview(entry));
    pane.preview_header_ids = None;
    ui.horizontal(|ui| {
        ui.label(label("Quick View", 14., TEXT).strong());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if icon_button(ui, Icon::Close, "Close Quick View", true).clicked() {
                actions.push(Action::ToggleQuick(source));
            }
            if matches!(preview, Some(CachedPreview::Text(_))) {
                let wrap = icon_toggle(ui, Icon::Wrap, "Wrap text", style.wrap);
                if wrap.clicked() {
                    style.wrap = !style.wrap;
                    ui.ctx().request_repaint();
                }
                wrap.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::CheckBox, true, style.wrap, "Wrap text")
                });
                let size = ui
                    .add(
                        egui::DragValue::new(&mut style.size)
                            .range(FONT_SIZE_RANGE)
                            .min_size(vec2(36., 0.))
                            .update_while_editing(false),
                    )
                    .on_hover_text("Text size (pt) · Click to type or drag to adjust");
                let size = size.labelled_by(ui.label(label("Aa", 13., SUB)).id);
                pane.preview_header_ids = Some([wrap.id, size.id]);
            }
        });
    });
    ui.separator();
    let Some(entry) = entry else {
        ui.label(label("Select a file to preview.", 13., SUB));
        return None;
    };
    ui.label(label(&entry.name, 17., TEXT).strong());
    let details = if entry.is_dir() {
        entry.attributes.clone()
    } else {
        metric(entry.size)
    };
    let mut metadata = format!("{} · {details}", entry.kind.label());
    if let Some(CachedPreview::Image {
        original_size: Some([width, height]),
        ..
    }) = preview
    {
        use std::fmt::Write as _;
        let _ = write!(metadata, " · {width} × {height} px");
    }
    ui.label(mono(metadata, 11., SUB));
    if entry.is_dir() {
        if ui.button("Calculate folder size").clicked() {
            actions.push(Action::Tool(source, Tool::Statistics));
        }
    } else {
        if let Some(notice) = previews.focus_notice() {
            ui.label(label(notice, 12., SUB));
        }
        if matches!(preview, Some(CachedPreview::Document(..))) {
            previews.image_access_banner(&mut ui, entry);
        }
        let preview = previews.quick_preview(entry);
        let preview_started = previews.focus_started();
        let plugin_generation = previews.focus_plugin_generation();
        match preview {
            Some(CachedPreview::Image { texture, size, .. }) => {
                let bounds = ui.available_size() - vec2(4., 10.);
                let target = contained_size(*size, bounds);
                ui.vertical_centered(|ui| {
                    ui.image((texture.id(), target));
                });
            }
            Some(CachedPreview::Text(_))
                if entry.archive.is_none() && entry.size > engine::TEXT_PREVIEW_BYTES =>
            {
                let view = pane.large_text.get_or_insert_with(|| {
                    LargeTextView::new(
                        entry,
                        ui.ctx().clone(),
                        previews.take_focus_completed_load(),
                    )
                });
                return view.show(&mut ui, *style);
            }
            Some(CachedPreview::Text(text)) => {
                let id = ui
                    .scope_id()
                    .with((&entry.path, entry.modified, entry.size));
                return Some(
                    style
                        .scroll_area(true)
                        .show(&mut ui, |ui| show_text(ui, id, text, *style, false))
                        .inner,
                );
            }
            Some(CachedPreview::Interactive(frame)) => {
                let frame = frame.clone();
                return previews.show_interactive(&mut ui, entry, frame);
            }
            Some(CachedPreview::Audio(info)) => {
                let info = info.clone();
                previews.show_audio(&mut ui, entry, &info);
            }
            Some(CachedPreview::Page(first)) => {
                let first = first.clone();
                previews.show_page(&mut ui, entry, &first);
            }
            Some(CachedPreview::Document(blocks, images, style)) => {
                let id = ui.scope_id().with((
                    "plugin-document",
                    plugin_generation,
                    &entry.path,
                    entry.modified,
                    entry.size,
                ));
                let (id, destination) = egui::ScrollArea::vertical()
                    .id_salt(id)
                    .auto_shrink([false, false])
                    .show(&mut ui, |ui| {
                        crate::text_preview::show_document(
                            ui,
                            id,
                            blocks,
                            previews.document_images(images),
                            entry.archive.is_none(),
                            style.as_deref().unwrap_or(&Default::default()),
                        )
                    })
                    .inner;
                if let Some(destination) = destination {
                    actions.push(Action::Command(Command::FollowDocumentLink {
                        side: source,
                        document: entry.path.clone(),
                        destination,
                    }));
                }
                return Some(id);
            }
            Some(CachedPreview::None) => {
                ui.label(label("Preview unavailable for this file.", 13., SUB));
                if entry.archive.is_some() && ui.button("Unlock archive…").clicked() {
                    actions.push(Action::Tool(source, Tool::UnlockArchive));
                }
                if ui.button("Open file").clicked() {
                    actions.push(Action::Open(source, entry.clone(), false));
                }
            }
            None => {
                if preview_started.is_some_and(|started| spinner_ready(ui.ctx(), started)) {
                    ui.spinner();
                }
            }
        }
    }
    None
}

pub(crate) fn tree(
    ui: &mut Ui,
    side: Side,
    path: &Path,
    current: &Path,
    depth: usize,
    cache: &mut crate::probes::ReadCache<PathBuf, Vec<PathBuf>>,
    actions: &mut Vec<Action>,
) {
    if depth > 15 {
        return;
    }
    let response = egui::CollapsingHeader::new(label(
        engine::display_name(path),
        12.,
        if path == current { ACCENT } else { SUB },
    ))
    .id_salt(path)
    .default_open(depth == 0 || current.starts_with(path))
    .show(ui, |ui| {
        if ui.small_button("Open folder").clicked() {
            actions.push(Action::Path(side, path.to_path_buf()));
        }
        let Some(folders) = cache.request(path.to_owned(), |path| {
            engine::tree_folders(path).ok().map(|mut folders| {
                folders.truncate(251);
                folders.shrink_to_fit();
                folders
            })
        }) else {
            return;
        };
        for folder in folders.iter().take(250) {
            tree(ui, side, folder, current, depth + 1, cache, actions);
        }
        if folders.len() > 250 {
            ui.label(label("More folders in the file panel", 11., MUTED));
        }
    });
    if response.header_response.double_clicked() {
        actions.push(Action::Path(side, path.to_path_buf()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn windows_breadcrumb_labels_keep_native_navigation_targets() {
        let home = Path::new(r"D:\Home");
        let drive = Path::new(r"\\?\C:\");
        let folder = drive.join("Test");
        assert_eq!(
            crumbs(&folder, home),
            vec![("C:\\".into(), drive.into()), ("Test".into(), folder)]
        );
        assert_eq!(crumbs(drive, home), vec![("C:\\".into(), drive.into())]);

        let share = Path::new(r"\\?\UNC\server\share");
        assert_eq!(
            crumbs(share, home),
            vec![(r"\\server\share".into(), share.into())]
        );
    }

    #[test]
    fn modified_column_keeps_the_date_when_the_time_will_not_fit() {
        let default_columns = &[Column::Name, Column::Size, Column::Modified];
        for width in [275., 300., 310.] {
            let (columns, includes_time) = column_widths(default_columns, width, true);
            assert_eq!(columns.last(), Some(&(Column::Modified, 116.)));
            assert!(!includes_time);
        }
        let (columns, includes_time) = column_widths(default_columns, 311., true);
        assert_eq!(columns.last(), Some(&(Column::Modified, 152.)));
        assert!(includes_time);
        let (columns, includes_time) = column_widths(default_columns, 400., false);
        assert_eq!(columns.last(), Some(&(Column::Modified, 116.)));
        assert!(!includes_time);
    }
}
