use std::path::Path;

use deshcmd_engine::{complete_directory_path, read_pool::ReadPool};
use eframe::egui::{self, Key, Modifiers};

#[derive(Default)]
pub(crate) struct PathCompletion {
    reads: Option<ReadPool<(), Vec<String>>>,
    matches: Vec<String>,
    selected: Option<usize>,
}

impl PathCompletion {
    pub(crate) fn clear(&mut self) {
        if let Some(reads) = &self.reads {
            reads.retain(|_| false);
        }
        self.matches.clear();
        self.selected = None;
    }

    pub(crate) fn request(&mut self, ctx: &egui::Context, base: &Path, home: &Path, input: &str) {
        if input.trim().is_empty() {
            self.clear();
            return;
        }
        self.matches.clear();
        self.selected = None;
        let reads = self
            .reads
            .get_or_insert_with(|| ReadPool::new(1, 1, crate::probes::repaint(ctx)));
        let (base, home, input) = (base.to_owned(), home.to_owned(), input.to_owned());
        reads.submit((), move |cancel| {
            complete_directory_path(&base, &home, &input, cancel).unwrap_or_default()
        });
    }

    pub(crate) fn poll(&mut self) {
        if let Some(reads) = &self.reads
            && let Some(((), matches)) = reads.drain().pop()
        {
            self.matches = matches;
        }
    }

    pub(crate) fn available(&self) -> bool {
        !self.matches.is_empty()
    }

    pub(crate) fn selected(&self) -> Option<&str> {
        self.selected.map(|index| self.matches[index].as_str())
    }

    pub(crate) fn keyboard(&mut self, ctx: &egui::Context, id: egui::Id) -> Option<String> {
        if !self.available() || !ctx.memory(|memory| memory.has_focus(id)) {
            return None;
        }
        let consume = |key| {
            ctx.input_mut(|input| {
                input.modifiers.is_none() && input.consume_key(Modifiers::NONE, key)
            })
        };
        let last = self.matches.len() - 1;
        if consume(Key::ArrowDown) {
            self.selected = Some(self.selected.map_or(0, |index| (index + 1).min(last)));
        }
        if consume(Key::ArrowUp) {
            self.selected = Some(self.selected.map_or(last, |index| index.saturating_sub(1)));
        }
        if consume(Key::Tab) {
            ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
            return Some(self.matches[self.selected.unwrap_or(0)].clone());
        }
        None
    }

    pub(crate) fn popup(&self, field: &egui::text_edit::TextEditOutput) -> Option<String> {
        if !self.available() {
            return None;
        }
        let edit = &field.response;
        let cursor = field
            .cursor_range
            .or_else(|| field.state.cursor.char_range())
            .map_or_else(|| field.galley.end(), |range| range.primary);
        let caret_x = field.galley_pos.x - field.galley.rect.left()
            + field.galley.pos_from_cursor(cursor).left();
        let x = caret_x.clamp(field.text_clip_rect.left(), field.text_clip_rect.right());
        let mut anchor = egui::Rect::from_min_max(
            egui::pos2(x, edit.rect.top()),
            egui::pos2(x, edit.rect.bottom()),
        );
        if let Some(to_global) = edit.ctx.layer_transform_to_global(edit.layer_id) {
            anchor = to_global * anchor;
        }
        egui::Popup::from_response(edit)
            .anchor(anchor)
            .close_behavior(egui::PopupCloseBehavior::IgnoreClicks)
            .width(edit.rect.width())
            .layout(egui::Layout::top_down_justified(egui::Align::Min))
            .show(|ui| {
                self.matches.iter().enumerate().find_map(|(index, path)| {
                    let name = Path::new(path)
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or(path);
                    ui.add(egui::Button::selectable(self.selected == Some(index), name).truncate())
                        .on_hover_text(path)
                        .clicked()
                        .then(|| path.clone())
                })
            })
            .and_then(|popup| popup.inner)
    }
}
