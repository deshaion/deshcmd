use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, mpsc};

use crate::previews::plugins::Provider;

use deshcmd_viewer_host::{Catalog, Package};
use eframe::egui::{self, Ui};
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PluginPreferences {
    approvals: BTreeMap<String, String>,
    preferred: BTreeMap<String, String>,
}

#[derive(Default)]
pub(crate) struct Plugins {
    pub(crate) preferences: PluginPreferences,
    roots: Vec<PathBuf>,
    catalog: Catalog,
    scan: Option<mpsc::Receiver<Catalog>>,
    error: Option<String>,
}

impl Plugins {
    pub(crate) fn start(&mut self, ctx: &egui::Context, roots: Vec<PathBuf>) {
        self.roots = roots;
        self.rescan(ctx);
    }

    fn rescan(&mut self, ctx: &egui::Context) {
        if self.scan.is_some() {
            return;
        }
        self.error = None;
        let (send, receive) = mpsc::channel();
        let roots = self.roots.clone();
        let ctx = ctx.clone();
        match std::thread::Builder::new()
            .name("plugin-discovery".into())
            .spawn(move || {
                let _ = send.send(Catalog::scan(&roots));
                ctx.request_repaint();
            }) {
            Ok(_) => self.scan = Some(receive),
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    pub(crate) fn poll(&mut self, mut draft: Option<&mut PluginPreferences>) -> bool {
        if let Some(scan) = &self.scan {
            match scan.try_recv() {
                Ok(catalog) => {
                    for package in &catalog.packages {
                        let key = package.location_key();
                        self.preferences.revoke_if_changed(package, &key);
                        if let Some(draft) = draft.as_deref_mut() {
                            draft.revoke_if_changed(package, &key);
                        }
                    }
                    self.catalog = catalog;
                    self.scan = None;
                    return true;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.error = Some("Plugin scan stopped before completing.".into());
                    self.scan = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        false
    }

    pub(crate) fn providers(&self) -> HashMap<String, Arc<Provider>> {
        let mut loaded_by_location = HashMap::new();
        self.preferences
            .candidates(&self.catalog)
            .into_iter()
            .filter_map(|(extension, options)| {
                let (key, package) = match (
                    self.preferences.preferred.get(&extension),
                    options.as_slice(),
                ) {
                    (Some(preferred), _) => options.iter().find(|(key, _)| key == preferred)?,
                    (None, [only]) => only,
                    _ => return None,
                };
                let provider = loaded_by_location.entry(key.clone()).or_insert_with(|| {
                    // SAFETY: candidates filters by explicit saved approval for both
                    // the canonical package location and its fingerprint.
                    Arc::new(unsafe { Provider::native((*package).clone()) })
                });
                Some((extension, Arc::clone(provider)))
            })
            .collect()
    }

    pub(crate) fn show(&mut self, ui: &mut Ui, draft: &mut PluginPreferences) {
        let scanning = self.scan.is_some();
        if ui
            .add_enabled(!scanning, egui::Button::new("Rescan"))
            .clicked()
        {
            self.rescan(ui.ctx());
        }
        if self.scan.is_some() {
            ui.label("Scanning plugin folders…");
        }
        if let Some(error) = &self.error {
            ui.label(error);
        }
        if self.catalog.packages.is_empty() && !scanning {
            ui.label("No compatible plugins found.");
        }
        ui.collapsing("Plugin folders", |ui| {
            for root in &self.roots {
                ui.label(root.to_string_lossy());
            }
        });
        ui.add_enabled_ui(self.scan.is_none(), |ui| {
            for package in &self.catalog.packages {
                let key = package.location_key();
                let mut enabled = draft.enabled(package, &key);
                ui.separator();
                ui.push_id(&key, |ui| {
                    if ui
                        .checkbox(
                            &mut enabled,
                            format!("{} · {}", package.id, package.version),
                        )
                        .changed()
                    {
                        draft.set_enabled(package, key.clone(), enabled);
                    }
                });
                ui.label(package.directory.to_string_lossy());
                ui.label(
                    package
                        .extensions
                        .iter()
                        .map(|ext| format!(".{ext}"))
                        .collect::<Vec<_>>()
                        .join(", "),
                );
            }
            show_choices(ui, &self.catalog, draft);
        });
        if !self.catalog.errors.is_empty() {
            ui.separator();
            ui.collapsing("Discovery errors", |ui| {
                for (path, error) in &self.catalog.errors {
                    ui.label(format!("{} — {error}", path.display()));
                }
            });
        }
    }
}

impl PluginPreferences {
    fn enabled(&self, package: &Package, key: &str) -> bool {
        self.approvals.get(key) == Some(&package.fingerprint)
    }

    fn revoke_if_changed(&mut self, package: &Package, key: &str) {
        if self
            .approvals
            .get(key)
            .is_some_and(|digest| digest != &package.fingerprint)
        {
            self.approvals.remove(key);
        }
    }

    fn set_enabled(&mut self, package: &Package, key: String, enabled: bool) {
        if enabled {
            self.approvals.insert(key, package.fingerprint.clone());
        } else {
            self.approvals.remove(&key);
        }
    }
}

impl PluginPreferences {
    fn candidates<'a>(&self, catalog: &'a Catalog) -> BTreeMap<String, Vec<(String, &'a Package)>> {
        let mut extensions = BTreeMap::<_, Vec<_>>::new();
        for package in &catalog.packages {
            let key = package.location_key();
            if self.enabled(package, &key) {
                for extension in &package.extensions {
                    extensions
                        .entry(extension.clone())
                        .or_default()
                        .push((key.clone(), package));
                }
            }
        }
        extensions
    }
}

fn show_choices(ui: &mut Ui, catalog: &Catalog, draft: &mut PluginPreferences) {
    let mut extensions = draft.candidates(catalog);
    for extension in draft.preferred.keys() {
        extensions.entry(extension.clone()).or_default();
    }
    for (extension, options) in extensions {
        let previous = draft.preferred.get(&extension).cloned();
        if options.len() < 2 && previous.is_none() {
            continue;
        }
        let mut choice = previous.clone();
        let selected = match &choice {
            None => "Automatic".into(),
            Some(key) => options
                .iter()
                .find(|(candidate, _)| candidate == key)
                .map(|(_, package)| package.id.clone())
                .unwrap_or_else(|| "Preferred viewer unavailable".into()),
        };
        egui::ComboBox::from_label(format!(".{extension}"))
            .selected_text(selected)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut choice, None, "Automatic");
                for (key, package) in options {
                    ui.selectable_value(&mut choice, Some(key), &package.id)
                        .on_hover_text(package.directory.to_string_lossy());
                }
            });
        if choice != previous {
            if let Some(key) = choice {
                draft.preferred.insert(extension, key);
            } else {
                draft.preferred.remove(&extension);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deshcmd_viewer_host::Prefetch;

    fn package() -> Package {
        Package {
            id: "example.viewer".into(),
            version: "1".into(),
            directory: PathBuf::from("viewer"),
            library: PathBuf::from("viewer/library"),
            extensions: vec!["md".into()],
            views: vec!["document.v1".into()],
            prefetch: Prefetch::Off,
            fingerprint: "first".into(),
        }
    }

    #[test]
    fn saved_approval_is_bound_to_contents_and_location() {
        let mut package = package();
        let key = package.location_key();
        let mut draft = PluginPreferences::default();
        assert!(!draft.enabled(&package, &key));
        draft.set_enabled(&package, key.clone(), true);
        draft.preferred.insert("md".into(), key.clone());
        let mut saved: PluginPreferences =
            serde_json::from_slice(&serde_json::to_vec(&draft).unwrap()).unwrap();
        assert_eq!(saved.preferred.get("md"), Some(&key));
        assert!(saved.enabled(&package, &key));
        package.directory = PathBuf::from("replaced-location");
        assert!(!saved.enabled(&package, &package.location_key()));
        package.fingerprint = "second".into();
        assert!(!saved.enabled(&package, &key));
        saved.set_enabled(&package, key.clone(), true);
        assert!(saved.enabled(&package, &key));
        saved.set_enabled(&package, key.clone(), false);
        assert!(!saved.enabled(&package, &key));
    }
    #[test]
    fn restored_contents_do_not_reactivate_a_revoked_approval() {
        let mut plugins = Plugins::default();
        let mut package = package();
        let key = package.location_key();
        plugins.preferences.set_enabled(&package, key.clone(), true);
        let mut draft = plugins.preferences.clone();
        for fingerprint in ["second", "first"] {
            package.fingerprint = fingerprint.into();
            let (send, receive) = mpsc::channel();
            send.send(Catalog {
                packages: vec![package],
                errors: vec![],
            })
            .unwrap();
            plugins.scan = Some(receive);
            plugins.poll(Some(&mut draft));
            assert!(!draft.approvals.contains_key(&key));
            assert!(!plugins.preferences.approvals.contains_key(&key));
            package = plugins.catalog.packages.remove(0);
        }
    }

    #[test]
    fn saved_preference_is_visible_without_any_packages() {
        let ctx = egui::Context::default();
        let mut draft = PluginPreferences::default();
        draft.preferred.insert("md".into(), "removed".into());
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            show_choices(ui, &Catalog::default(), &mut draft);
        });
        output.textures_delta.clear();
        assert!(crate::tests::frame_contains(
            &output.shapes,
            "Preferred viewer unavailable"
        ));
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn documented_example_renders_after_approval_and_disappears_on_disable() {
        use crate::{
            Action, App,
            tests::{TestDesktop, frame_contains, settle},
        };
        use deshcmd_engine::{Command, Select, Side};
        use eframe::App as _;
        use std::{
            fs,
            path::Path,
            process::Command as Process,
            time::{Duration, Instant},
        };

        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let build = root.join("build");
        fs::create_dir_all(build.join("src")).unwrap();
        let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).join("../deshcmd-viewer-sdk");
        let manifest = include_str!("../../../../docs/examples/quick-viewer-plugin/Cargo.toml")
            .replace(
                "\"../../../crates/deshcmd-viewer-sdk\"",
                &serde_json::to_string(&sdk).unwrap(),
            );
        fs::write(build.join("Cargo.toml"), manifest).unwrap();
        fs::write(
            build.join("src/lib.rs"),
            include_str!("../../../../docs/examples/quick-viewer-plugin/src/lib.rs"),
        )
        .unwrap();
        let output = Process::new(env!("CARGO"))
            .args([
                "build",
                "--offline",
                "--target",
                deshcmd_viewer_host::TARGET,
            ])
            .arg("--target-dir")
            .arg(build.join("target"))
            .current_dir(&build)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );

        let plugins = root.join("plugins");
        let package_dir = plugins.join("org.deshcmd.example");
        fs::create_dir_all(&package_dir).unwrap();
        let binary = "libquick_viewer_example.so";
        fs::copy(
            build
                .join("target")
                .join(deshcmd_viewer_host::TARGET)
                .join("debug")
                .join(binary),
            package_dir.join(binary),
        )
        .unwrap();
        let mut manifest: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../docs/examples/quick-viewer-plugin/plugin.json"
        ))
        .unwrap();
        manifest["libraries"][deshcmd_viewer_host::TARGET] = binary.into();
        fs::write(package_dir.join("plugin.json"), manifest.to_string()).unwrap();
        let file = root.join("sample.qvdemo");
        fs::write(&file, "Sample plugin document").unwrap();

        let ctx = egui::Context::default();
        let creation = eframe::CreationContext::_new_kittest(ctx.clone());
        let desktop = TestDesktop::default();
        let clipboard = desktop.state.clone();
        let mut app = App::new(
            &creation,
            Box::new(desktop),
            root.clone(),
            [root.clone(), root],
            true,
        );
        settle(&mut app);
        app.start_plugin_scan(&ctx, vec![plugins.clone()]);
        app.engine
            .dispatch(Command::Select(Side::Left, file.clone(), Select::Focus));
        let mut frame = eframe::Frame::_new_kittest();
        let mut draw = |app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280., 800.),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.logic(&ctx, &mut frame);
                    app.ui(ui, &mut frame);
                },
            );
            output.textures_delta.clear();
            output.shapes
        };
        let f3 = egui::Event::Key {
            key: egui::Key::F3,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        draw(&mut app, vec![f3.clone()]);
        assert_eq!(app.interface.quick, Some(Side::Left));
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.plugins.catalog.packages.is_empty() {
            assert!(!frame_contains(
                &draw(&mut app, Vec::new()),
                "Quick View example"
            ));
            assert!(Instant::now() < deadline, "plugin scan did not complete");
            std::thread::sleep(Duration::from_millis(2));
        }

        let package = app.plugins.catalog.packages[0].clone();
        let save_approval = |app: &mut App, enabled| {
            app.open_settings(&ctx);
            let mut draft = app.preferences.take().unwrap();
            draft
                .plugins
                .set_enabled(&package, package.location_key(), enabled);
            app.save_settings(&draft, &ctx).unwrap();
        };
        save_approval(&mut app, true);
        let deadline = Instant::now() + Duration::from_secs(5);
        let position = loop {
            let shapes = draw(&mut app, Vec::new());
            if frame_contains(&shapes, "Quick View example") {
                let bounds = shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text)
                            if text.galley.text().contains("Sample plugin document") =>
                        {
                            Some(text.pos + egui::vec2(10., 6.))
                        }
                        _ => None,
                    })
                    .expect("example document contents");
                break bounds;
            }
            assert!(Instant::now() < deadline, "example did not render");
            std::thread::sleep(Duration::from_millis(2));
        };
        let button = |pressed| egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let shortcut = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND | egui::Modifiers::CTRL,
        };
        draw(
            &mut app,
            vec![egui::Event::PointerMoved(position), button(true)],
        );
        draw(&mut app, vec![button(false)]);
        draw(&mut app, vec![shortcut(egui::Key::A)]);
        draw(&mut app, vec![shortcut(egui::Key::C)]);
        assert!(
            clipboard
                .borrow()
                .text
                .as_deref()
                .is_some_and(|text| text.contains("Sample plugin document"))
        );
        let generation = app.previews.focus_plugin_generation();
        clipboard.borrow_mut().text = None;
        app.start_plugin_scan(&ctx, vec![plugins]);
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.plugins.scan.is_some() {
            assert!(frame_contains(
                &draw(&mut app, Vec::new()),
                "Quick View example"
            ));
            assert!(Instant::now() < deadline, "rescan did not complete");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(app.previews.focus_plugin_generation(), generation);
        draw(&mut app, vec![shortcut(egui::Key::C)]);
        assert!(
            clipboard
                .borrow()
                .text
                .as_deref()
                .is_some_and(|text| text.contains("Sample plugin document"))
        );

        draw(&mut app, vec![f3.clone()]);
        assert!(app.interface.quick.is_none());
        draw(&mut app, vec![f3]);
        assert_eq!(app.interface.quick, Some(Side::Left));

        let modified = fs::metadata(&file).unwrap().modified().unwrap();
        fs::write(&file, "Edited plugin document").unwrap();
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(modified))
            .unwrap();
        app.apply(Action::Command(Command::Refresh), &ctx);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let shapes = draw(&mut app, Vec::new());
            if frame_contains(&shapes, "Edited plugin document") {
                break;
            }
            assert!(Instant::now() < deadline, "refresh kept the stale document");
            std::thread::sleep(Duration::from_millis(2));
        }

        // Use a new file revision here. The same-size, same-mtime rewrite
        // above exercises plugin refresh independently of built-in caching.
        fs::write(&file, "# Source fallback text").unwrap();
        app.apply(Action::Command(Command::Refresh), &ctx);
        save_approval(&mut app, false);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let shapes = draw(&mut app, Vec::new());
            assert!(!frame_contains(&shapes, "Quick View example"));
            if frame_contains(&shapes, "# Source fallback text") {
                break;
            }
            assert!(Instant::now() < deadline, "source fallback did not render");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}
