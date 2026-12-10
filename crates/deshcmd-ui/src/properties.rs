use std::path::Path;

use deshcmd_engine::{
    Entry, format_size, path_label,
    properties::{LocalProperties, Permissions},
};
use eframe::egui::{self, Align, Layout, Ui, vec2};

use crate::theme::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    General,
    Permissions,
}

pub(crate) enum Outcome {
    KeepOpen,
    Close,
    Apply(Permissions, u32),
}

pub(crate) struct Properties {
    entry: Entry,
    local: Option<LocalProperties>,
    tab: Tab,
    draft: String,
    error: Option<String>,
    applying: bool,
}

impl Properties {
    pub fn new(entry: Entry) -> Self {
        Self {
            entry,
            local: None,
            tab: Tab::General,
            draft: String::new(),
            error: None,
            applying: false,
        }
    }

    pub fn loaded(&mut self, result: std::io::Result<LocalProperties>) {
        match result {
            Ok(local) => {
                if let Some(permissions) = local.permissions {
                    self.draft = format!("{:04o}", permissions.mode);
                }
                self.local = Some(local);
            }
            Err(error) => self.error = Some(format!("Could not read properties: {error}")),
        }
    }

    pub fn applied(&mut self, requested: u32, result: std::io::Result<Permissions>) -> bool {
        self.applying = false;
        match result {
            Ok(permissions) if permissions.mode == requested => true,
            Ok(permissions) => {
                if let Some(local) = &mut self.local {
                    local.permissions = Some(permissions);
                }
                self.draft = format!("{:04o}", permissions.mode);
                self.error = Some(format!(
                    "The filesystem saved mode {:04o}.",
                    permissions.mode
                ));
                false
            }
            Err(error) => {
                self.error = Some(format!("Could not change permissions: {error}"));
                false
            }
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Outcome {
        let mut outcome = Outcome::KeepOpen;
        let viewport = ctx.content_rect().size();
        let width = (viewport.x - 44.).clamp(240., 530.);
        let frame = egui::Frame::window(&ctx.style_of(ctx.theme()))
            .inner_margin(14.)
            .corner_radius(12.);
        let response = egui::Modal::new(egui::Id::unique("deshcmd-properties"))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width(width);
                ui.horizontal(|ui| {
                    ui.label(label("Properties", 21., TEXT).strong());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_button(ui, Icon::Close, "Close properties", !self.applying)
                            .clicked()
                        {
                            outcome = Outcome::Close;
                        }
                    });
                });
                ui.add_space(4.);
                self.header(ui);
                ui.add_space(4.);
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.tab, Tab::General, "General");
                    ui.selectable_value(&mut self.tab, Tab::Permissions, "Permissions");
                });
                ui.separator();

                ui.spacing_mut().scroll.floating = false;
                egui::ScrollArea::vertical()
                    .id_salt(self.tab == Tab::Permissions)
                    .max_height((viewport.y - 228.).max(64.))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 5.;
                        ui.spacing_mut().interact_size.y = 18.;
                        ui.add_enabled_ui(!self.applying, |ui| match self.tab {
                            Tab::General => self.general(ui),
                            Tab::Permissions => self.permissions(ui),
                        });
                    });

                if let Some(error) = &self.error {
                    ui.label(label(error, 13., RED));
                }
                ui.separator();

                let permissions = self.local.as_ref().and_then(|local| local.permissions);
                let mode = parse_mode(&self.draft);
                let change = permissions
                    .zip(mode)
                    .filter(|(original, mode)| original.mode != *mode);
                let dirty = permissions.is_some_and(|original| Some(original.mode) != mode);
                ui.horizontal(|ui| {
                    if self.applying {
                        ui.spinner();
                        ui.label(label("Applying permissions…", 12., SUB));
                    } else if dirty {
                        ui.label(label("Unsaved changes", 12., AMBER));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if permissions.is_some()
                            && ui
                                .add_enabled(
                                    change.is_some() && !self.applying,
                                    egui::Button::new(label("Apply", 13., BASE).strong())
                                        .fill(ACCENT)
                                        .stroke(egui::Stroke::NONE),
                                )
                                .clicked()
                            && let Some((original, mode)) = change
                        {
                            self.applying = true;
                            self.error = None;
                            outcome = Outcome::Apply(original, mode);
                        }
                        let caption = if permissions.is_some() {
                            "Cancel"
                        } else {
                            "Close"
                        };
                        if ui
                            .add_enabled(!self.applying, egui::Button::new(caption))
                            .clicked()
                        {
                            outcome = Outcome::Close;
                        }
                    });
                });
            });

        if !self.applying && response.should_close() && matches!(outcome, Outcome::KeepOpen) {
            outcome = Outcome::Close;
        }
        outcome
    }

    fn header(&self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let (icon, color) = icon_for(self.entry.kind);
            let (rect, _) = ui.allocate_exact_size(vec2(48., 48.), egui::Sense::hover());
            ui.painter()
                .rect_filled(rect, 10., color.gamma_multiply(0.18));
            icon.draw(ui, rect.center(), 24., color);

            ui.vertical(|ui| {
                truncated(
                    ui,
                    label(&self.entry.name, 18., TEXT).strong(),
                    &self.entry.name,
                );
                ui.label(label(self.file_type(), 13., SUB));
            });
        });
    }

    fn file_type(&self) -> &'static str {
        match self.local.as_ref().map(|local| &local.metadata) {
            Some(metadata) if metadata.is_symlink() => "Symbolic link",
            Some(metadata) if metadata.is_dir() => "Folder",
            Some(metadata) if !metadata.is_file() => "Special file",
            _ if self.entry.link => "Symbolic link",
            _ if self.entry.archive.is_some() && !self.entry.is_dir() => "Archive member",
            _ => self.entry.kind.label(),
        }
    }

    fn general(&mut self, ui: &mut Ui) {
        section(ui, "File information");
        let metadata = self.local.as_ref().map(|local| &local.metadata);
        info_row(ui, "Type", self.file_type());
        if !metadata.map_or(self.entry.is_dir(), |metadata| metadata.is_dir()) {
            let size = metadata.map_or(self.entry.size, |metadata| metadata.len());
            info_row(ui, "Size", size_label(size));
        }
        if let Some(local) = &self.local {
            if let Some(allocated) = local.allocated {
                info_row(ui, "Size on disk", size_label(allocated));
            }
            if let Some(links) = local.links.filter(|_| local.metadata.is_file()) {
                info_row(ui, "Hard links", links.to_string());
            }
            if let Some(target) = &local.link_target {
                info_row(ui, "Link target", path_label(target));
            }
        }
        let location = self.entry.path.parent().unwrap_or(&self.entry.path);
        ui.label(label("Location", 12., SUB));
        path_row(ui, location);

        if !self.entry.comment.is_empty() {
            info_row(ui, "Comment", &self.entry.comment);
        }

        ui.separator();
        section(ui, "Timestamps");
        let (created, modified, accessed) = match metadata {
            Some(metadata) => (
                metadata.created().ok(),
                metadata.modified().ok(),
                metadata.accessed().ok(),
            ),
            None => (self.entry.created, self.entry.modified, self.entry.accessed),
        };
        for (name, time) in [
            ("Created", created),
            ("Modified", modified),
            ("Accessed", accessed),
        ] {
            info_row(ui, name, super::dialogs::metadata_date(time));
        }

        if self
            .local
            .as_ref()
            .is_some_and(|local| local.metadata.is_file() && local.permissions.is_some())
        {
            ui.separator();
            let current = parse_mode(&self.draft);
            let mut executable = current.is_some_and(|mode| mode & 0o100 != 0);
            if ui
                .add_enabled(
                    current.is_some(),
                    egui::Checkbox::new(&mut executable, "Allow owner to execute as a program"),
                )
                .changed()
                && let Some(mode) = current
            {
                self.set_bit(mode, 0o100, executable);
            }
        }
    }

    fn permissions(&mut self, ui: &mut Ui) {
        let Some(local) = &self.local else {
            if self.entry.archive.is_some() {
                section(ui, "Permissions are unavailable for archive members.");
            } else if self.error.is_none() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Loading permissions…");
                });
            }
            return;
        };

        if let (Some(owner), Some(group)) = (&local.owner, &local.group) {
            section(ui, "Ownership");
            info_row(ui, "Owner", owner);
            info_row(ui, "Group", group);
            ui.separator();
        }

        if local.permissions.is_none() {
            if local.metadata.is_symlink() {
                ui.label("Permissions editing is unavailable for symbolic links.");
            } else if !local.metadata.is_file() && !local.metadata.is_dir() {
                ui.label("Permissions editing is unavailable for special files.");
            } else {
                info_row(
                    ui,
                    "Access",
                    if local.metadata.permissions().readonly() {
                        "Read-only"
                    } else {
                        "Writable"
                    },
                );
            }
            return;
        }

        let hard_linked = local.metadata.is_file() && local.links.is_some_and(|links| links > 1);
        let folder = local.metadata.is_dir();
        let current = parse_mode(&self.draft);
        let mut mode = current.unwrap_or_default();
        section(ui, "Access permissions");
        let width = ui.available_width();
        let row_header = (width * 0.25).max(63.);
        let column = ((width - row_header - 3. * ui.spacing().item_spacing.x) / 3.).max(43.);
        egui::Grid::new("permissions-matrix")
            .striped(true)
            .show(ui, |ui| {
                ui.add_sized([row_header, 22.], egui::Label::new(""));
                let access = ["Read", "Write", "Execute"];
                for name in access {
                    ui.add_sized([column, 22.], egui::Label::new(label(name, 12., SUB)));
                }
                ui.end_row();

                for (row, who) in ["Owner", "Group", "Others"].into_iter().enumerate() {
                    ui.label(who);
                    for (col, name) in access.into_iter().enumerate() {
                        let bit = 1 << (8 - row * 3 - col);
                        let mut checked = mode & bit != 0;
                        let checkbox_width = 24.;
                        ui.allocate_ui_with_layout(
                            vec2(column, 25.),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.add_space((column - checkbox_width) / 2.);
                                let title = format!("{who} · {name}");
                                let response = ui
                                    .add_enabled_ui(current.is_some(), |ui| {
                                        ui.add_sized(
                                            [checkbox_width, 25.],
                                            egui::Checkbox::without_text(&mut checked),
                                        )
                                    })
                                    .inner;
                                response.widget_info(|| {
                                    egui::WidgetInfo::selected(
                                        egui::Role::CheckBox,
                                        current.is_some(),
                                        checked,
                                        &title,
                                    )
                                });
                                if response.on_hover_text(title).changed() {
                                    mode = self.set_bit(mode, bit, checked);
                                }
                            },
                        );
                    }
                    ui.end_row();
                }
            });

        ui.add_space(5.);
        egui::Frame::new()
            .fill(RAISED)
            .corner_radius(7.)
            .inner_margin(10.)
            .show(ui, |ui| {
                let valid = ui
                    .allocate_ui_with_layout(
                        vec2(ui.available_width(), 24.),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            let caption = ui.label(label("Octal mode", 13., SUB));
                            let edit = ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.draft)
                                        .font(egui::TextStyle::Monospace)
                                        .desired_width(56.),
                                )
                                .labelled_by(caption.id);
                            let valid = parse_mode(&self.draft);
                            if edit.lost_focus()
                                && let Some(mode) = valid
                            {
                                self.draft = format!("{mode:04o}");
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(mono(
                                    valid.map_or_else(|| "—".into(), symbolic_mode),
                                    12.,
                                    TEXT,
                                ));
                                ui.label(label("Symbolic mode", 13., SUB));
                            });
                            valid
                        },
                    )
                    .inner;
                if valid.is_none() {
                    ui.label(label("Enter 3 or 4 octal digits (0–7).", 12., RED));
                }
            });
        ui.label(label(
            if hard_linked {
                "Changes also affect other hard links to this file."
            } else if folder {
                "Changes apply to this folder only."
            } else {
                "Changes apply to this file only."
            },
            12.,
            SUB,
        ));
    }

    fn set_bit(&mut self, mode: u32, bit: u32, enabled: bool) -> u32 {
        let updated = if enabled { mode | bit } else { mode & !bit };
        self.draft = format!("{updated:04o}");
        updated
    }
}

fn parse_mode(text: &str) -> Option<u32> {
    if (3..=4).contains(&text.len()) && text.bytes().all(|digit| matches!(digit, b'0'..=b'7')) {
        u32::from_str_radix(text, 8).ok()
    } else {
        None
    }
}

fn symbolic_mode(mode: u32) -> String {
    let mut display = ['-'; 9];
    for (index, letter) in "rwxrwxrwx".chars().enumerate() {
        if mode & (1 << (8 - index)) != 0 {
            display[index] = letter;
        }
    }
    for (bit, index, letter) in [(0o4000, 2, 's'), (0o2000, 5, 's'), (0o1000, 8, 't')] {
        if mode & bit != 0 {
            display[index] = if display[index] == 'x' {
                letter
            } else {
                letter.to_ascii_uppercase()
            };
        }
    }
    display.into_iter().collect()
}

fn section(ui: &mut Ui, name: &str) {
    ui.label(label(name, 13., SUB).strong());
}

fn info_row(ui: &mut Ui, name: &str, value: impl AsRef<str>) {
    let value = value.as_ref();
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(94., 18.), Layout::left_to_right(Align::Center), |ui| {
            ui.label(label(name, 13., SUB));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            truncated(ui, mono(value, 12., TEXT), value);
        });
    });
}

fn path_row(ui: &mut Ui, path: &Path) {
    let location = path_label(path);
    egui::Frame::new()
        .fill(RAISED)
        .corner_radius(7.)
        .inner_margin(vec2(9., 3.))
        .show(ui, |ui| {
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 30.),
                Layout::right_to_left(Align::Center),
                |ui| {
                    if icon_button(ui, Icon::Copy, "Copy location", true).clicked() {
                        ui.ctx().copy_text(location.clone());
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(vec2(18., 18.), egui::Sense::hover());
                        Icon::Folder.draw(ui, rect.center(), 15., SUB);
                        truncated(ui, mono(&location, 12., TEXT), &location);
                    });
                },
            );
        });
}

fn truncated(ui: &mut Ui, text: egui::RichText, full: &str) {
    ui.add(
        egui::Label::new(text)
            .truncate()
            .show_tooltip_when_elided(false),
    )
    .on_hover_text(full);
}

fn size_label(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} bytes")
    } else {
        format!("{} ({bytes} bytes)", format_size(bytes, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn octal_mode_accepts_only_three_or_four_octal_digits() {
        assert_eq!(parse_mode("644"), Some(0o644));
        assert_eq!(parse_mode("4760"), Some(0o4760));
        for invalid in ["", "+644", "6448", " 644", "64", "00644"] {
            assert_eq!(parse_mode(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn symbolic_mode_displays_special_bits_with_and_without_execute() {
        assert_eq!(symbolic_mode(0o666), "rw-rw-rw-");
        assert_eq!(symbolic_mode(0o7654), "rwSr-sr-T");
        assert_eq!(symbolic_mode(0o1755), "rwxr-xr-t");
    }
}
