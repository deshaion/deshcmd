use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc;

use deshcmd_viewer_host::{Catalog, Package};
use eframe::egui::{self, Ui};
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, Serialize, Deserialize)]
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

    pub(crate) fn poll(&mut self, mut draft: Option<&mut PluginPreferences>) {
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
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.error = Some("Plugin scan stopped before completing.".into());
                    self.scan = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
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

fn show_choices(ui: &mut Ui, catalog: &Catalog, draft: &mut PluginPreferences) {
    let mut extensions: BTreeMap<_, Vec<_>> = draft
        .preferred
        .keys()
        .cloned()
        .map(|extension| (extension, Vec::new()))
        .collect();
    for package in &catalog.packages {
        let key = package.location_key();
        if draft.enabled(package, &key) {
            for extension in &package.extensions {
                extensions
                    .entry(extension.clone())
                    .or_default()
                    .push((key.clone(), package));
            }
        }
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
}
