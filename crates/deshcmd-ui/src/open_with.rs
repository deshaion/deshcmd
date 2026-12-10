use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use std::sync::Arc;
use std::time::Duration;

use deshcmd_engine::{OpenWithCommand, Side, read_pool::ReadPool};
use eframe::egui::{self, Popup, Response, SetOpenCommand, Ui};

use crate::{Action, probes, scroll_menu, submenu};

pub struct OpenWithApplication {
    pub name: String,
    pub id: OsString,
}

pub type OpenWithSystemChooser = fn(&Path) -> Result<(), String>;

#[derive(Clone, Copy)]
pub struct OpenWithDesktop {
    pub applications: fn(&Path) -> Result<Vec<OpenWithApplication>, String>,
    pub launch: fn(&Path, &OsStr) -> Result<(), String>,
    pub choose_another: Option<OpenWithSystemChooser>,
}

type Applications = Result<Vec<OpenWithApplication>, String>;

pub(crate) struct Menu {
    desktop: Option<OpenWithDesktop>,
    apps: probes::ReadCache<PathBuf, Applications>,
    launches: ReadPool<(), Result<(), String>>,
    launching: bool,
    pub(crate) shortcut: Option<(Side, PathBuf)>,
}

pub(crate) enum Choice {
    Application(OsString),
    Command(OpenWithCommand),
    ChooseAnother,
    AddCommand,
}

impl Menu {
    pub(crate) fn new(ctx: &egui::Context, desktop: Option<OpenWithDesktop>) -> Self {
        Self {
            desktop,
            apps: probes::ReadCache::new(ctx, 1, Duration::from_secs(10), 32),
            launches: ReadPool::new(1, 1, probes::repaint(ctx)),
            launching: false,
            shortcut: None,
        }
    }

    pub(crate) fn poll(&mut self) -> Option<String> {
        self.apps.poll();
        if let Some(((), result)) = self.launches.drain().pop() {
            self.launching = false;
            return result.err();
        }
        None
    }

    fn applications(&mut self, path: &Path) -> Option<Arc<Applications>> {
        let desktop = self.desktop?;
        self.apps.request(path.to_path_buf(), move |path| {
            Some((desktop.applications)(path))
        })
    }

    pub(crate) fn submenu(
        &mut self,
        ui: &mut Ui,
        path: &Path,
        commands: &[OpenWithCommand],
        actions: &mut Vec<Action>,
    ) {
        // Start discovery as soon as the parent context menu opens.
        let apps = self.applications(path);
        submenu(ui, "Open with", |ui| {
            self.items(ui, path, commands, apps.as_deref(), actions)
        });
    }

    pub(crate) fn shortcut_menu(
        &mut self,
        response: &Response,
        side: Side,
        path: &Path,
        commands: &[OpenWithCommand],
        actions: &mut Vec<Action>,
    ) {
        let id = response.id.with("open-with");
        let open = self
            .shortcut
            .as_ref()
            .is_some_and(|(target_side, target)| *target_side == side && target == path);
        if open {
            self.shortcut = None;
        } else if !Popup::is_id_open(&response.ctx, id) {
            return;
        }
        Popup::menu(response)
            .id(id)
            .open_memory(open.then_some(SetOpenCommand::Bool(true)))
            .show(|ui| {
                let apps = self.applications(path);
                scroll_menu(ui, ui.ctx().content_rect().height(), |ui| {
                    self.items(ui, path, commands, apps.as_deref(), actions);
                });
            });
    }

    fn items(
        &self,
        ui: &mut Ui,
        path: &Path,
        commands: &[OpenWithCommand],
        apps: Option<&Applications>,
        actions: &mut Vec<Action>,
    ) {
        let mut selected = None;
        let system_chooser = self
            .desktop
            .and_then(|desktop| desktop.choose_another)
            .is_some();
        ui.add_enabled_ui(!self.launching, |ui| {
            for command in commands.iter().filter(|command| command.matches(path)) {
                if ui.button(&command.name).clicked() {
                    selected = Some(Choice::Command(command.clone()));
                }
            }
            match apps {
                Some(Ok(apps)) => {
                    for app in apps {
                        if ui.button(&app.name).clicked() {
                            selected = Some(Choice::Application(app.id.clone()));
                        }
                    }
                    if apps.is_empty() && !system_chooser {
                        ui.label("No registered applications");
                    }
                }
                Some(Err(error)) => {
                    ui.label("Could not find applications").on_hover_text(error);
                }
                None if self.desktop.is_some() => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Finding applications…");
                    });
                }
                None => {}
            }
            if system_chooser && ui.button("Choose another app…").clicked() {
                selected = Some(Choice::ChooseAnother);
            }
            if let Some(extension) = path.extension().and_then(OsStr::to_str) {
                ui.separator();
                if ui
                    .button(format!("Add command for .{extension}…"))
                    .clicked()
                {
                    selected = Some(Choice::AddCommand);
                }
            }
        });
        if self.launching {
            ui.label("Opening…");
        }
        if let Some(choice) = selected {
            actions.push(Action::LaunchOpenWith(path.to_owned(), choice));
            ui.close();
        }
    }

    pub(crate) fn launch(&mut self, path: PathBuf, choice: Choice) {
        if self.launching {
            return;
        }
        let desktop = self.desktop;
        self.launching = self.launches.submit((), move |_| match choice {
            Choice::Application(id) => desktop
                .ok_or_else(|| "Application launching is unavailable.".to_owned())
                .and_then(|desktop| (desktop.launch)(&path, &id)),
            Choice::ChooseAnother => desktop
                .and_then(|desktop| desktop.choose_another)
                .ok_or_else(|| "The system app chooser is unavailable.".to_owned())
                .and_then(|choose| choose(&path)),
            Choice::Command(command) => command
                .launch(&path)
                .map_err(|error| format!("Could not run {}: {error}", command.executable)),
            Choice::AddCommand => Ok(()),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::App;
    use crate::tests::{TestDesktop, settle};
    use eframe::App as _;

    const COMMAND: &str = "Edit test image";

    fn app(ctx: &egui::Context, path: &Path) -> App {
        std::fs::write(path.join("sample.JPG"), []).unwrap();
        let creation = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(
            &creation,
            Box::new(TestDesktop::default()),
            path.to_owned(),
            [path.to_owned(), path.to_owned()],
            true,
        );
        let mut command = OpenWithCommand::for_extension(Some("jpg"));
        command.name = COMMAND.into();
        command.executable = path.join("missing-opener").to_string_lossy().into_owned();
        app.engine.settings.open_with_commands.push(command);
        settle(&mut app);
        app
    }

    fn render(
        app: &mut App,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        text: &str,
    ) -> Option<egui::Pos2> {
        let mut frame = eframe::Frame::_new_kittest();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 500.),
                )),
                events,
                ..Default::default()
            },
            |ui| app.ui(ui, &mut frame),
        );
        output.textures_delta.clear();
        output
            .shapes
            .into_iter()
            .find_map(|shape| match shape.shape {
                egui::Shape::Text(shape) if shape.galley.text() == text => {
                    Some(shape.pos + shape.galley.size() * 0.5)
                }
                _ => None,
            })
    }

    fn click(app: &mut App, ctx: &egui::Context, pos: egui::Pos2, button: egui::PointerButton) {
        render(app, ctx, vec![egui::Event::PointerMoved(pos)], "");
        for pressed in [true, false] {
            render(
                app,
                ctx,
                vec![egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
                "",
            );
        }
    }

    fn key(key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]
    }

    #[test]
    fn context_submenu_launches_a_matching_command_without_opening_a_dialog() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut app = app(&ctx, directory.path());
        let row = render(&mut app, &ctx, vec![], "sample.JPG").unwrap();
        click(&mut app, &ctx, row, egui::PointerButton::Secondary);
        let submenu = render(&mut app, &ctx, vec![], "Open with").unwrap();
        click(&mut app, &ctx, submenu, egui::PointerButton::Primary);
        let command = render(&mut app, &ctx, vec![], COMMAND).unwrap();
        click(&mut app, &ctx, command, egui::PointerButton::Primary);
        assert!(app.open_with.launching);
        assert!(app.dialog.is_none() && app.preferences.is_none());
        assert!(!Popup::is_any_open(&ctx));

        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(error) = app.open_with.poll() {
                assert!(error.starts_with("Could not run "));
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
    }

    #[test]
    fn keyboard_opens_the_same_choices_as_a_popup_and_escape_closes_it() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut app = app(&ctx, directory.path());
        render(&mut app, &ctx, vec![], "");
        render(
            &mut app,
            &ctx,
            key(egui::Key::Enter, egui::Modifiers::SHIFT),
            "",
        );
        assert!(render(&mut app, &ctx, vec![], COMMAND).is_some());
        assert!(Popup::is_any_open(&ctx));
        render(
            &mut app,
            &ctx,
            key(egui::Key::Escape, egui::Modifiers::NONE),
            "",
        );
        assert!(!Popup::is_any_open(&ctx));
    }
}
