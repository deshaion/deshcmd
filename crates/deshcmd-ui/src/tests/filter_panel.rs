use super::*;

struct Workspace {
    app: App,
    ctx: egui::Context,
    frame: eframe::Frame,
    time: f64,
}

impl Workspace {
    fn new(root: &Path, storage: &MemoryStorage) -> Self {
        let ctx = egui::Context::default();
        let mut creation = eframe::CreationContext::_new_kittest(ctx.clone());
        creation.storage = Some(storage);
        let mut app = App::new(
            &creation,
            Box::new(TestDesktop::default()),
            root.into(),
            [root.into(), root.into()],
            false,
        );
        settle(&mut app);
        Self {
            app,
            ctx,
            frame: eframe::Frame::_new_kittest(),
            time: 0.,
        }
    }

    fn draw(&mut self, events: Vec<egui::Event>) -> Vec<egui::epaint::ClippedShape> {
        self.time += 1. / 60.;
        let mut output = self.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1280., 800.))),
                time: Some(self.time),
                events,
                ..Default::default()
            },
            |ui| self.app.ui(ui, &mut self.frame),
        );
        output.textures_delta.clear();
        output.shapes
    }

    fn press(&mut self, key: Key, modifiers: egui::Modifiers) {
        self.draw(
            [true, false]
                .map(|pressed| egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers,
                })
                .into(),
        );
    }

    fn focus_filter(&mut self) {
        self.press(Key::F, egui::Modifiers::CTRL);
        assert!(self.filter_focused(self.app.engine.settings.active));
    }

    fn filter_focused(&self, side: Side) -> bool {
        self.ctx
            .memory(|memory| memory.has_focus(panes::filter_id(side)))
    }

    fn type_filter(&mut self, text: &str) {
        self.draw(vec![egui::Event::Text(text.into())]);
        assert_eq!(
            self.app
                .engine
                .tab(self.app.engine.settings.active)
                .filter()
                .text,
            text
        );
    }

    fn panel_state(&self, side: Side) -> FilterPanelState {
        self.app.interface.panes[side.index()].filter_panel
    }

    fn click(&mut self, pos: egui::Pos2) {
        self.draw(vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.draw(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
    }

    fn click_label(&mut self, label: &str) {
        let center =
            label_center(&self.draw(vec![]), label).unwrap_or_else(|| panic!("missing {label}"));
        self.click(center);
    }

    fn toggle_from_toolbar(&mut self) {
        self.click_label("View");
        self.click_label("Inline filter");
    }

    fn close_with_button(&mut self, side: Side, tooltip: &str) {
        self.draw(vec![]);
        let pane = self
            .ctx
            .read_response(Id::unique(("drop-pane", side.index())))
            .unwrap()
            .rect;
        let field = self.ctx.read_response(panes::filter_id(side)).unwrap().rect;
        let close = pos2(pane.right() - 26., field.center().y);
        self.time += 0.2;
        self.draw(vec![egui::Event::PointerMoved(close)]);
        self.time += 1.;
        self.draw(vec![]);
        let shapes = self.draw(vec![]);
        assert!(
            label_center(&shapes, tooltip).is_some(),
            "missing tooltip {tooltip}"
        );
        self.click(close);
        assert!(self.panel_state(side) == FilterPanelState::Hidden);
        assert!(!self.filter_focused(side));
        assert!(!self.app.engine.tab(side).filter().is_active());
        assert_eq!(self.app.engine.settings.active, side);
    }
}

fn label_center(shapes: &[egui::epaint::ClippedShape], label: &str) -> Option<egui::Pos2> {
    shapes.iter().find_map(|shape| match &shape.shape {
        egui::Shape::Text(text) if text.galley.text() == label => {
            Some(text.pos + text.galley.size() / 2.)
        }
        _ => None,
    })
}

fn hidden_filters() -> MemoryStorage {
    let mut storage = MemoryStorage::default();
    eframe::set_value(&mut storage, "show_inline_filter", &false);
    storage
}

#[test]
fn escape_closes_a_temporary_filter_from_the_input_or_list() {
    let fixture = tempfile::tempdir().unwrap();
    let mut workspace = Workspace::new(fixture.path(), &hidden_filters());
    let side = Side::Left;
    for from_list in [false, true] {
        assert!(!frame_contains(
            &workspace.draw(vec![]),
            "Filter by name or mask"
        ));
        workspace.focus_filter();
        assert!(workspace.panel_state(side) == FilterPanelState::Temporary);
        workspace.type_filter("keep");
        if from_list {
            workspace.press(Key::Enter, egui::Modifiers::NONE);
            assert!(!workspace.filter_focused(side));
            assert!(workspace.panel_state(side) == FilterPanelState::Temporary);
            assert_eq!(workspace.app.engine.tab(side).filter().text, "keep");
            workspace.focus_filter();
            assert!(workspace.panel_state(side) == FilterPanelState::Temporary);
            assert_eq!(workspace.app.engine.tab(side).filter().text, "keep");
            workspace.press(Key::Enter, egui::Modifiers::NONE);
        }
        workspace.press(Key::Escape, egui::Modifiers::NONE);
        assert!(!workspace.filter_focused(side));
        assert!(!workspace.app.engine.tab(side).filter().is_active());
        assert!(!frame_contains(
            &workspace.draw(vec![]),
            "Filter by name or mask"
        ));
    }
}

#[test]
fn persistent_filter_preserves_text_with_escape_enter_and_control_f() {
    let fixture = tempfile::tempdir().unwrap();
    for file in ["keep-a", "keep-b", "other"] {
        std::fs::write(fixture.path().join(file), "").unwrap();
    }
    let mut workspace = Workspace::new(fixture.path(), &hidden_filters());
    let side = Side::Left;
    workspace.toggle_from_toolbar();
    assert!(workspace.panel_state(side) == FilterPanelState::Persistent);
    workspace.focus_filter();
    workspace.type_filter("keep");
    for key in [Key::Escape, Key::Enter] {
        workspace.focus_filter();
        assert!(workspace.panel_state(side) == FilterPanelState::Persistent);
        workspace.press(key, egui::Modifiers::NONE);
        assert!(!workspace.filter_focused(side));
        assert!(workspace.panel_state(side) == FilterPanelState::Persistent);
        assert_eq!(workspace.app.engine.tab(side).filter().text, "keep");
    }
    workspace.press(Key::Escape, egui::Modifiers::NONE);
    assert!(workspace.panel_state(side) == FilterPanelState::Persistent);
    assert_eq!(workspace.app.engine.tab(side).filter().text, "keep");
    settle(&mut workspace.app);
    assert_eq!(workspace.app.engine.tab(side).visible_count(), 2);
    workspace.press(Key::End, egui::Modifiers::NONE);
    assert_eq!(
        workspace.app.engine.tab(side).current().unwrap().name,
        "keep-b"
    );
    workspace.close_with_button(side, "Close filter");
    workspace.toggle_from_toolbar();
    assert!(workspace.panel_state(side) == FilterPanelState::Persistent);
    workspace.toggle_from_toolbar();
    assert!(workspace.panel_state(side) == FilterPanelState::Hidden);
}

#[test]
fn each_pane_keeps_its_own_filter_and_only_persistent_visibility_is_saved() {
    let fixture = tempfile::tempdir().unwrap();
    let mut storage = hidden_filters();
    let mut workspace = Workspace::new(fixture.path(), &storage);
    workspace.toggle_from_toolbar();
    workspace.focus_filter();
    workspace.type_filter("left");
    workspace.press(Key::Enter, egui::Modifiers::NONE);
    workspace.press(Key::Tab, egui::Modifiers::NONE);
    assert_eq!(workspace.app.engine.settings.active, Side::Right);
    workspace.focus_filter();
    workspace.type_filter("right");
    workspace.focus_filter();
    assert!(workspace.panel_state(Side::Right) == FilterPanelState::Temporary);
    assert!(workspace.panel_state(Side::Left) == FilterPanelState::Persistent);
    assert_eq!(workspace.app.engine.tab(Side::Left).filter().text, "left");

    workspace.app.save(&mut storage);
    let mut restored = Workspace::new(fixture.path(), &storage);
    assert!(restored.panel_state(Side::Left) == FilterPanelState::Persistent);
    assert!(restored.panel_state(Side::Right) == FilterPanelState::Hidden);
    restored.draw(vec![]);
    assert!(
        restored
            .ctx
            .read_response(panes::filter_id(Side::Left))
            .is_some()
    );
    assert!(
        restored
            .ctx
            .read_response(panes::filter_id(Side::Right))
            .is_none()
    );

    workspace.close_with_button(Side::Right, "Close filter (Esc)");
    assert!(workspace.panel_state(Side::Left) == FilterPanelState::Persistent);
    assert_eq!(workspace.app.engine.tab(Side::Left).filter().text, "left");
}

#[test]
fn escape_leaves_the_temporary_filter_alone_when_a_menu_or_dialog_is_open() {
    let fixture = tempfile::tempdir().unwrap();
    let mut workspace = Workspace::new(fixture.path(), &hidden_filters());
    workspace.focus_filter();
    workspace.type_filter("keep");
    workspace.press(Key::Enter, egui::Modifiers::NONE);
    workspace.click_label("View");
    assert!(egui::Popup::is_any_open(&workspace.ctx));
    workspace.press(Key::Escape, egui::Modifiers::NONE);
    assert!(!egui::Popup::is_any_open(&workspace.ctx));
    assert!(workspace.panel_state(Side::Left) == FilterPanelState::Temporary);

    workspace.press(Key::F, egui::Modifiers::CTRL | egui::Modifiers::SHIFT);
    assert!(workspace.app.find_files.open);
    workspace.press(Key::Escape, egui::Modifiers::NONE);
    assert!(!workspace.app.find_files.open);
    assert!(workspace.panel_state(Side::Left) == FilterPanelState::Temporary);
    assert_eq!(workspace.app.engine.tab(Side::Left).filter().text, "keep");

    workspace.press(Key::L, egui::Modifiers::COMMAND);
    assert!(
        workspace
            .ctx
            .memory(|memory| memory.has_focus(panes::path_id(Side::Left)))
    );
    workspace.press(Key::Escape, egui::Modifiers::NONE);
    assert!(
        !workspace
            .ctx
            .memory(|memory| memory.has_focus(panes::path_id(Side::Left)))
    );
    assert!(workspace.panel_state(Side::Left) == FilterPanelState::Temporary);
}

#[test]
fn escape_from_the_file_list_also_cancels_pending_navigation() {
    let fixture = tempfile::tempdir().unwrap();
    let destination = fixture.path().join("other");
    std::fs::create_dir(&destination).unwrap();
    let mut workspace = Workspace::new(fixture.path(), &hidden_filters());
    let side = Side::Left;
    workspace.focus_filter();
    workspace.type_filter("keep");
    workspace.press(Key::Enter, egui::Modifiers::NONE);
    workspace.app.engine.dispatch(Command::Navigate {
        side,
        path: destination,
        new_tab: false,
        background: false,
    });
    assert!(
        workspace
            .app
            .engine
            .tab(side)
            .pending_navigation()
            .is_some()
    );
    workspace.press(Key::Escape, egui::Modifiers::NONE);
    assert!(
        workspace
            .app
            .engine
            .tab(side)
            .pending_navigation()
            .is_none()
    );
    assert!(workspace.panel_state(side) == FilterPanelState::Hidden);
    assert!(!workspace.app.engine.tab(side).filter().is_active());
}
