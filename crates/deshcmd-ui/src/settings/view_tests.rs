use super::*;
use crate::tests::TestDesktop;

#[test]
fn settings_pages_render_and_saving_applies_display_and_visibility_changes() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    std::fs::write(root.join("visible.txt"), "sample").unwrap();
    std::fs::write(root.join(".hidden.txt"), "sample").unwrap();
    std::fs::write(root.join("ignore.tmp"), "sample").unwrap();
    let ctx = egui::Context::default();
    let creation = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = App::new(
        &creation,
        Box::new(TestDesktop::default()),
        root.clone(),
        [root.clone(), root],
        true,
    );
    crate::tests::settle(&mut app);
    app.open_settings(&ctx);
    let render_settings = |app: &mut App| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(1200., 800.),
                )),
                ..Default::default()
            },
            |_| app.show_settings(&ctx),
        );
        output.textures_delta.clear();
        output.shapes
    };
    render_settings(&mut app);
    for page in [
        Page::Interface,
        Page::Panels,
        Page::TextPreview,
        Page::ImageDirectories,
        Page::Plugins,
        Page::Navigation,
        Page::Confirmations,
        Page::Visibility,
        Page::Sorting,
        Page::Columns,
        Page::Commands,
    ] {
        app.preferences.as_mut().unwrap().page = page;
        let shapes = render_settings(&mut app);
        assert!(!shapes.is_empty(), "{}", page.title());
        if page == Page::Interface || page == Page::TextPreview {
            assert!(crate::tests::frame_contains(&shapes, "Quick View"));
            assert!(crate::tests::frame_contains(&shapes, "Text Preview"));
            assert_eq!(
                crate::tests::frame_contains(&shapes, "Font size"),
                page == Page::TextPreview,
            );
        }
        if page == Page::ImageDirectories {
            assert!(crate::tests::frame_contains(&shapes, "Add directory…"));
        }
        if page == Page::Plugins {
            assert!(crate::tests::frame_contains(&shapes, "Rescan"));
            assert!(crate::tests::frame_contains(
                &shapes,
                "No compatible plugins found."
            ));
        }
        assert!(
            app.preferences
                .as_ref()
                .is_some_and(|preferences| preferences.page == page)
        );
    }
    let mut draft = app.preferences.take().unwrap();
    draft.workspace.ignore = "[".into();
    assert!(app.save_settings(&draft, &ctx).is_err());
    assert_eq!(app.engine.settings.ignore, "");
    assert!(!app.engine.settings.show_hidden);

    draft.workspace.ignore = "*.tmp".into();
    let command = deshcmd_engine::CustomCommand {
        name: "Process files".into(),
        script: String::new(),
        targets: deshcmd_engine::CommandTargets::Files,
    };
    draft.workspace.custom_commands.push(command);
    assert!(app.save_settings(&draft, &ctx).is_err());
    assert!(app.engine.settings.custom_commands.is_empty());
    draft.workspace.custom_commands[0].script = "echo \"$file\"".into();
    draft.workspace.show_hidden = true;
    draft.workspace.natural_sort = false;
    draft.workspace.stacked = true;
    draft.workspace.split = 0.6;
    draft.directory_tree = true;
    draft.show_places = true;
    draft.persistent_inline_filters = [true; 2];
    for pane in &mut app.interface.panes {
        pane.close_filter();
    }
    draft.show_bottom_bar = false;
    draft.alternate_columns = [true, false];
    draft.ui_font = UiFont::DejaVuSansMono;
    draft.text_preview_style = TextPreviewStyle {
        font: UiFont::UbuntuLight,
        size: 20,
        wrap: true,
    };
    draft.zoom = 115;
    app.save_settings(&draft, &ctx).unwrap();
    crate::tests::settle(&mut app);
    assert!(app.engine.settings.stacked);
    let stored = serde_json::to_string(&app.engine.snapshot()).unwrap();
    let restored: Settings = serde_json::from_str(&stored).unwrap();
    assert_eq!(restored.custom_commands, draft.workspace.custom_commands);
    assert!(
        serde_json::from_str::<Settings>("{}")
            .unwrap()
            .custom_commands
            .is_empty()
    );
    assert_eq!(app.engine.settings.split, 0.6);
    assert!(app.interface.tree && app.interface.show_places);
    assert_eq!(app.persistent_inline_filters(), [true; 2]);
    assert!(!app.interface.show_bottom_bar);
    assert_eq!(app.interface.alternate_columns, [true, false]);
    assert!(app.interface.ui_font == UiFont::DejaVuSansMono);
    assert_eq!(app.interface.text_preview_style, draft.text_preview_style);
    assert_eq!(
        app.engine
            .tab(Side::Left)
            .visible_entries()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        [".hidden.txt", "visible.txt"]
    );

    let mut frame = eframe::Frame::_new_kittest();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(1200., 900.),
            )),
            ..Default::default()
        },
        |ui| eframe::App::ui(&mut app, ui, &mut frame),
    );
    output.textures_delta.clear();
    assert_eq!(zoom_percent(ctx.zoom_factor()), 115);
    assert!(crate::tests::frame_contains(
        &output.shapes,
        "Filter by name or mask"
    ));
}

#[test]
fn zoom_settings_round_to_steps_and_clamp_to_supported_limits() {
    assert_eq!(zoom_percent(0.1), MIN_ZOOM);
    assert_eq!(zoom_percent(1.08), 110);
    assert_eq!(zoom_percent(2.), MAX_ZOOM);
}
