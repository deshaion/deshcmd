use super::{
    BlockKind, CachedPreview, DocumentImage, Entry, Preview, Previews, ReadPool, egui, engine,
};
use std::{collections::BTreeMap, path::PathBuf};

pub(crate) type Directories = BTreeMap<PathBuf, bool>;

enum Decision {
    Once,
    Always,
    Restrict,
    Dismiss,
}

#[derive(Default)]
pub(super) struct ImageAccess {
    pool: Option<ReadPool<u64, engine::DocumentImages>>,
    revision: u64,
    started: bool,
    prompt: Option<PathBuf>,
    images: Vec<DocumentImage>,
}

impl ImageAccess {
    pub(super) fn clear(&mut self) {
        if let Some(pool) = &self.pool {
            pool.retain(|_| false);
        }
        self.revision += 1;
        self.started = false;
        self.prompt = None;
        self.images.clear();
    }
}

impl Previews {
    pub(crate) fn set_image_directories(&mut self, directories: Directories) {
        if self.image_directories != directories {
            self.image_directories = directories;
            self.image_access.clear();
            self.ctx.request_repaint();
        }
    }

    pub(crate) fn document_images<'a>(&'a self, local: &'a [DocumentImage]) -> &'a [DocumentImage] {
        if self.image_access.images.is_empty() {
            local
        } else {
            &self.image_access.images
        }
    }

    pub(crate) fn image_access_banner(&mut self, ui: &mut egui::Ui, entry: &Entry) {
        let key = self.quick_key(entry);
        if self.focus.as_ref() != Some(&key) || entry.archive.is_some() {
            return;
        }
        let Some(CachedPreview::Document(blocks, local, _)) = self.cached.get(&key) else {
            return;
        };
        let access = &mut self.image_access;
        let mut once = None;
        if let Some(pool) = &access.pool {
            for (revision, result) in pool.drain() {
                if revision != access.revision {
                    continue;
                }
                match result {
                    engine::DocumentImages::Ask(root) => access.prompt = Some(root),
                    engine::DocumentImages::Loaded(images) => {
                        if !images.is_empty() {
                            access.images.clone_from(local);
                            for (block, image) in images {
                                if let Preview::Image { size, rgba, .. } = image {
                                    let texture = self.ctx.load_texture(
                                        "approved document image",
                                        egui::ColorImage::from_rgba_unmultiplied(size, &rgba),
                                        egui::TextureOptions::LINEAR,
                                    );
                                    access.images.push(DocumentImage { block, texture });
                                }
                            }
                            access.images.sort_by_key(|image| image.block);
                        }
                    }
                }
            }
        }
        if let Some(root) = access.prompt.as_ref() {
            let mut choice = None;
            ui.group(|ui| {
                ui.label(
                    "Obsidian vault detected. Allow documents in this vault to load images from anywhere inside it?",
                );
                ui.add(
                    egui::Label::new(egui::RichText::new(root.display().to_string()).monospace())
                        .wrap(),
                );
                ui.horizontal_wrapped(|ui| {
                    for (label, action) in [
                        ("Allow once", Decision::Once),
                        ("Always allow", Decision::Always),
                        ("Keep restricted", Decision::Restrict),
                        ("Dismiss", Decision::Dismiss),
                    ] {
                        if ui.button(label).clicked() {
                            choice = Some(action);
                        }
                    }
                });
            });
            if let Some(choice) = choice
                && let Some(root) = access.prompt.take()
            {
                access.started = matches!(choice, Decision::Restrict | Decision::Dismiss);
                match choice {
                    Decision::Once => once = Some(root),
                    Decision::Always | Decision::Restrict => {
                        self.image_directories
                            .insert(root, matches!(choice, Decision::Always));
                    }
                    Decision::Dismiss => {}
                }
                ui.ctx().request_repaint();
            }
        }
        if access.started {
            return;
        }
        let requests: Vec<_> = blocks
            .iter()
            .enumerate()
            .filter_map(|(i, block)| {
                if let BlockKind::Image(dest) = &block.kind {
                    Some((i, dest))
                } else {
                    None
                }
            })
            .take(super::MAX_IMAGES)
            .filter(|(i, _)| !local.iter().any(|image| image.block == *i))
            .map(|(i, dest)| (i, dest.clone()))
            .collect();
        access.started = true;
        if requests.is_empty() {
            return;
        }

        let pool = access
            .pool
            .get_or_insert_with(|| ReadPool::new(1, 1, crate::probes::repaint(&self.ctx)));
        let decisions = self.image_directories.clone();
        let path = key.path;
        pool.submit(access.revision, move |cancel| {
            engine::resolve_document_images(
                &path,
                &requests,
                &decisions,
                once.as_deref(),
                super::IMAGE_PIXELS,
                cancel,
            )
        });
    }
}
