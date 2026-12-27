use super::*;

#[test]
fn stored_text_style_without_wrap_preserves_the_font_and_size() {
    let style: TextPreviewStyle =
        serde_json::from_str(r#"{"font":"UbuntuLight","size":23}"#).unwrap();
    assert_eq!(style.font, UiFont::UbuntuLight);
    assert_eq!(style.size, 23);
    assert!(!style.wrap);
}

fn entry(path: PathBuf, size: u64) -> Entry {
    Entry {
        path,
        archive: None,
        name: "log.txt".into(),
        extension: "txt".into(),
        kind: deshcmd_engine::Kind::Text,
        size,
        modified: None,
        created: None,
        accessed: None,
        read_only: false,
        link: false,
        hidden: false,
        comment: String::new(),
        attributes: String::new(),
    }
}

fn draw(view: &mut LargeTextView, ctx: &egui::Context, events: Vec<egui::Event>) -> Rect {
    draw_with_style(view, ctx, TextPreviewStyle::default(), events).0
}

fn draw_with_style(
    view: &mut LargeTextView,
    ctx: &egui::Context,
    style: TextPreviewStyle,
    events: Vec<egui::Event>,
) -> (Rect, egui::FullOutput) {
    let mut rect = Rect::NOTHING;
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400., 220.))),
            events,
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                rect = ui.available_rect_before_wrap();
                view.show(ui, style);
            });
        },
    );
    output.textures_delta.clear();
    (rect, output)
}

fn render_until(
    view: &mut LargeTextView,
    ctx: &egui::Context,
    ready: impl Fn(&LargeTextView) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !ready(view) {
        assert!(
            std::time::Instant::now() < deadline,
            "Quick View did not load its text window"
        );
        draw(view, ctx, Vec::new());
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

#[test]
fn large_text_preview_scrolls_and_loads_a_window_at_the_end() {
    let fixture = tempfile::tempdir().unwrap();
    let path = fixture.path().join("log.txt");
    let mut log = "a line from the beginning of the log\n".repeat(20_000);
    log.push_str("MARKER AT END OF THE LOG\n");
    std::fs::write(&path, &log).unwrap();
    let mut file = entry(path, log.len() as u64);
    let ctx = egui::Context::default();
    let mut view = LargeTextView::new(&file, ctx.clone(), None);
    assert!(view.matches(&file));
    file.modified = Some(SystemTime::UNIX_EPOCH);
    assert!(!view.matches(&file));

    let rect = draw(&mut view, &ctx, Vec::new());
    render_until(&mut view, &ctx, |view| view.window.is_some());
    assert_eq!(view.offset, 0);
    draw(
        &mut view,
        &ctx,
        vec![
            egui::Event::PointerMoved(rect.center()),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                delta: vec2(0., -120.),
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    assert!(view.offset > 0);
    let position = pos2(rect.right() - 5., rect.bottom() - 2.);
    let button = |pressed| egui::Event::PointerButton {
        pos: position,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    draw(
        &mut view,
        &ctx,
        vec![egui::Event::PointerMoved(position), button(true)],
    );
    draw(&mut view, &ctx, vec![button(false)]);
    render_until(&mut view, &ctx, |view| {
        view.window
            .as_ref()
            .is_some_and(|window| window.bytes.end == view.len)
    });
    assert!(view.offset > view.len / 2);
    assert_eq!(
        view.window.as_ref().unwrap().rows.last().unwrap().1,
        "MARKER AT END OF THE LOG"
    );
}

#[test]
fn missing_file_switches_preview_to_a_read_error() {
    let fixture = tempfile::tempdir().unwrap();
    let file = entry(fixture.path().join("missing"), 50_000);
    let ctx = egui::Context::default();
    let mut view = LargeTextView::new(&file, ctx.clone(), None);
    render_until(&mut view, &ctx, |view| view.failed);
    assert!(view.window.is_none());
    draw(&mut view, &ctx, Vec::new());
}

#[test]
fn large_text_wrap_scrolls_within_a_long_line_and_keeps_its_text() {
    let fixture = tempfile::tempdir().unwrap();
    let path = fixture.path().join("log.txt");
    let line = "Café résumé ".repeat(125);
    let log = format!("{line}\n").repeat(200);
    std::fs::write(&path, &log).unwrap();
    let ctx = egui::Context::default();
    let mut view = LargeTextView::new(&entry(path, log.len() as u64), ctx.clone(), None);
    render_until(&mut view, &ctx, |view| view.window.is_some());
    let style = TextPreviewStyle {
        wrap: true,
        ..Default::default()
    };
    let (rect, output) = draw_with_style(&mut view, &ctx, style, Vec::new());
    let (start, from, end, to) = view.displayed_text.unwrap();
    assert_eq!((start, from, end), (0, 0, 0));
    assert!(to < line.len());
    assert!(output.shapes.iter().any(|shape| match &shape.shape {
        egui::Shape::Text(text) => {
            text.galley.text() == &line[..to] && text.galley.rows.len() > 1
        }
        _ => false,
    }));
    draw_with_style(
        &mut view,
        &ctx,
        style,
        vec![
            egui::Event::PointerMoved(rect.center()),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                delta: vec2(0., -90.),
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    assert_eq!(view.offset, 0);
    assert!(view.wrapped_row > 0);
    let (_, from, _, _) = view.displayed_text.unwrap();
    assert!(from > 0 && line.is_char_boundary(from));
}

#[test]
fn rendered_document_wraps_scrolls_and_copies_across_styled_blocks() {
    use deshcmd_viewer_host::native::{Block, BlockKind, EMPHASIS, TextRun};
    let mut blocks = vec![Block {
        kind: BlockKind::Heading,
        text: "Café".into(),
        runs: Vec::new(),
    }];
    let paragraph = "Styled and selectable across several lines. ".repeat(12);
    blocks.push(Block {
        kind: BlockKind::Paragraph,
        text: paragraph.clone(),
        runs: vec![TextRun {
            start: 0,
            end: 6,
            styles: EMPHASIS,
        }],
    });

    let ctx = egui::Context::default();
    let id = Id::unique("test document");
    let mut offset = 0.;
    let mut render = |events| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(250., 150.))),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let scroll = egui::ScrollArea::vertical().show(ui, |ui| {
                        show_document(ui, id, &blocks);
                    });
                    offset = scroll.state.unclamped_offset().y;
                });
            },
        );
        output.textures_delta.clear();
        (output, offset)
    };

    let (output, start) = render(Vec::new());
    assert_eq!(start, 0.);
    assert!(output.shapes.iter().any(|shape| match &shape.shape {
        egui::Shape::Text(text) if text.galley.text().starts_with("Café") => {
            text.galley.rows.len() > 10
                && text
                    .galley
                    .job
                    .sections
                    .iter()
                    .any(|section| section.format.italics)
                && text.galley.size().x <= 250.
        }
        _ => false,
    }));
    let (_, scrolled) = render(vec![
        egui::Event::PointerMoved(pos2(100., 80.)),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            delta: vec2(0., -90.),
            modifiers: egui::Modifiers::NONE,
        },
    ]);
    assert!(scrolled > 0.);

    ctx.memory_mut(|memory| memory.request_focus(id));
    render(vec![egui::Event::Key {
        key: egui::Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    }]);
    let (output, _) = render(vec![egui::Event::Copy]);
    assert!(
        output
            .platform_output
            .commands
            .contains(&egui::OutputCommand::CopyText(format!(
                "Café\n\n{paragraph}"
            ),))
    );
}

#[test]
fn strong_runs_use_distinct_glyphs_with_both_ui_fonts() {
    use deshcmd_viewer_host::native::{Block, BlockKind, INLINE_CODE, STRONG, TextRun};
    let block = Block {
        kind: BlockKind::Paragraph,
        text: "S S S S".into(),
        runs: vec![
            TextRun {
                start: 2,
                end: 3,
                styles: STRONG,
            },
            TextRun {
                start: 4,
                end: 5,
                styles: INLINE_CODE,
            },
            TextRun {
                start: 6,
                end: 7,
                styles: STRONG | INLINE_CODE,
            },
        ],
    };
    for font in [UiFont::UbuntuLight, UiFont::DejaVuSansMono] {
        let ctx = egui::Context::default();
        install(&ctx, font);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let (job, _) = document_layout(ui, std::slice::from_ref(&block));
            let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
            let glyphs = &galley.rows[0].glyphs;
            assert_ne!(glyphs[0].uv_rect, glyphs[2].uv_rect, "body uses {font:?}");
            assert_ne!(glyphs[4].uv_rect, glyphs[6].uv_rect, "code uses {font:?}");
        });
        output.textures_delta.clear();
    }
}

#[test]
fn adjacent_identically_styled_runs_share_a_shaping_section() {
    use deshcmd_viewer_host::native::{Block, BlockKind, EMPHASIS, TextRun};
    let block = Block {
        kind: BlockKind::Paragraph,
        text: "AV".into(),
        runs: vec![
            TextRun {
                start: 0,
                end: 1,
                styles: EMPHASIS,
            },
            TextRun {
                start: 1,
                end: 2,
                styles: EMPHASIS,
            },
        ],
    };
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let (job, _) = document_layout(ui, std::slice::from_ref(&block));
        assert_eq!(job.sections.len(), 1);
        assert!(job.sections[0].format.italics);
    });
    output.textures_delta.clear();
}

#[test]
fn wrapped_list_rows_align_with_item_text_and_copy_without_extra_spaces() {
    use deshcmd_viewer_host::native::{Block, BlockKind};
    let nested =
        "    12. This nested item has enough words to wrap.\nA hard break also stays indented.";
    let expected = format!("• Parent\n{nested}\n\nNext paragraph");
    let blocks = [
        Block {
            kind: BlockKind::ListItem,
            text: "Parent".into(),
            runs: Vec::new(),
        },
        Block {
            kind: BlockKind::ListLine,
            text: nested.into(),
            runs: Vec::new(),
        },
        Block {
            kind: BlockKind::Paragraph,
            text: "Next paragraph".into(),
            runs: Vec::new(),
        },
    ];

    let ctx = egui::Context::default();
    let id = Id::unique("wrapped list");
    let render = |events| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(185., 300.))),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    show_document(ui, id, &blocks);
                });
            },
        );
        output.textures_delta.clear();
        output
    };
    let output = render(Vec::new());
    let galley = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == expected => Some(&text.galley),
            _ => None,
        })
        .unwrap();
    let first_row = &galley.rows[1];
    assert!((first_row.pos.x + first_row.glyphs[0].pos.x).abs() < 1.1);
    let item_x = first_row.pos.x + first_row.glyphs[8].pos.x;
    assert!(item_x > 0.);
    let next_paragraph = galley.rows.len() - 1;
    assert!(next_paragraph > 4, "the nested item must wrap");
    for row in &galley.rows[2..next_paragraph - 1] {
        let text_x = row.pos.x + row.glyphs[0].pos.x;
        assert!((text_x - item_x).abs() < 1.1, "{text_x} != {item_x}");
        assert!(row.rect().right() <= 170.);
    }
    assert_eq!(galley.rows[next_paragraph].pos.x, 0.);

    ctx.memory_mut(|memory| memory.request_focus(id));
    render(vec![egui::Event::Key {
        key: egui::Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    }]);
    let output = render(vec![egui::Event::Copy]);
    assert!(
        output
            .platform_output
            .commands
            .contains(&egui::OutputCommand::CopyText(expected))
    );
}
