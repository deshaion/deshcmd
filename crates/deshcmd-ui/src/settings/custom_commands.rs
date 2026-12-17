use deshcmd_engine::{CommandTargets, CustomCommand};
use eframe::egui::{self, Id, Ui};

use crate::theme::{ACCENT, BASE, RED, label};

#[derive(Default)]
pub(super) struct CommandSettings {
    selected: Option<usize>,
    editor: Option<Editor>,
}

struct Editor {
    index: Option<usize>,
    command: CustomCommand,
    error: Option<String>,
}

impl CommandSettings {
    pub(super) fn is_editing(&self) -> bool {
        self.editor.is_some()
    }

    pub(super) fn list(&mut self, ui: &mut Ui, commands: &mut Vec<CustomCommand>) {
        let mut edit = None;
        ui.horizontal(|ui| {
            if ui.button("Add command").clicked() {
                self.editor = Some(Editor {
                    index: None,
                    command: CustomCommand::default(),
                    error: None,
                });
            }
            if ui
                .add_enabled(self.selected.is_some(), egui::Button::new("Edit"))
                .clicked()
            {
                edit = self.selected;
            }
            if ui
                .add_enabled(self.selected.is_some(), egui::Button::new("Remove"))
                .clicked()
                && let Some(index) = self.selected.take()
            {
                commands.remove(index);
            }
        });
        ui.separator();
        for (index, command) in commands.iter().enumerate() {
            let row = ui.selectable_label(
                self.selected == Some(index),
                format!("{} · {}", command.name, command.targets.label()),
            );
            if row.clicked() {
                self.selected = Some(index);
            }
            if row.double_clicked() {
                edit = Some(index);
            }
        }
        if let Some(index) = edit {
            self.editor = Some(Editor {
                index: Some(index),
                command: commands[index].clone(),
                error: None,
            });
        }
    }

    pub(super) fn show_editor(&mut self, ctx: &egui::Context, commands: &mut Vec<CustomCommand>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let mut cancel = false;
        let mut apply = false;
        let modal = egui::Modal::new(Id::unique("deshcmd-custom-command-editor")).show(ctx, |ui| {
            let viewport = ctx.content_rect().size();
            ui.set_width((viewport.x - 48.).clamp(200., 520.));
            ui.heading(if editor.index.is_some() {
                "Edit command"
            } else {
                "Add command"
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height((viewport.y - 125.).max(100.))
                .show(ui, |ui| {
                    ui.label("Name");
                    ui.add(
                        egui::TextEdit::singleline(&mut editor.command.name)
                            .desired_width(f32::INFINITY),
                    );
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Applies to");
                        for targets in [
                            CommandTargets::Files,
                            CommandTargets::Folders,
                            CommandTargets::Both,
                        ] {
                            ui.radio_value(&mut editor.command.targets, targets, targets.label());
                        }
                    });
                    ui.label(if cfg!(windows) {
                        "PowerShell command or script"
                    } else {
                        "Shell command or script"
                    });
                    ui.add(
                        egui::TextEdit::multiline(&mut editor.command.script)
                            .code_editor()
                            .desired_width(f32::INFINITY)
                            .desired_rows(5),
                    );
                    ui.label(if cfg!(windows) {
                        "Use $file for the full path. The script runs once per selected item."
                    } else {
                        "Use \"$file\" for the full path. The script runs once per selected item."
                    });
                    if let Some(error) = &editor.error {
                        ui.label(label(error, 12., RED));
                    }
                });
            ui.separator();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                apply = ui
                    .add(egui::Button::new(label("Apply", 13., BASE).strong()).fill(ACCENT))
                    .clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        if apply {
            if let Err(error) = editor.command.validate() {
                editor.error = Some(error.to_string());
                return;
            }
            editor.command.name = editor.command.name.trim().to_owned();
            let index = editor.index.unwrap_or(commands.len());
            if let Some(command) = commands.get_mut(index) {
                *command = editor.command.clone();
            } else {
                commands.push(editor.command.clone());
            }
            self.selected = Some(index);
        } else if !cancel && !modal.should_close() {
            return;
        }
        self.editor = None;
    }
}
