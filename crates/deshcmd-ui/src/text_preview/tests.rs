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
                        show_document(ui, id, &blocks, &[], false, &DocumentStyle::default());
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
            let DocumentLayout { job, .. } = document_layout(
                ui,
                std::slice::from_ref(&block),
                &[],
                false,
                &DocumentStyle::default(),
            );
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
        let DocumentLayout { job, .. } = document_layout(
            ui,
            std::slice::from_ref(&block),
            &[],
            false,
            &DocumentStyle::default(),
        );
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
                    show_document(ui, id, &blocks, &[], false, &DocumentStyle::default());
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

#[test]
fn document_layout_distinguishes_headings_links_lists_and_code() {
    use deshcmd_viewer_host::native::{Block, BlockKind, TextRun, abi};
    let plain = |kind, text: &str| Block {
        kind,
        text: text.into(),
        runs: Vec::new(),
    };
    let decorated = |kind, text: &str, styles| Block {
        runs: vec![TextRun {
            start: 0,
            end: text.len() as u32,
            styles,
        }],
        ..plain(kind, text)
    };
    let blocks = [
        decorated(BlockKind::Heading, "Main", 1 << abi::HEADING_LEVEL_SHIFT),
        decorated(BlockKind::Heading, "Detail", 2 << abi::HEADING_LEVEL_SHIFT),
        decorated(BlockKind::Paragraph, "Example", abi::LINK),
        plain(BlockKind::ListLine, "1. Item"),
        plain(BlockKind::Code, "let x = 1;"),
    ];
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let DocumentLayout { job, lists, .. } =
            document_layout(ui, &blocks, &[], false, &DocumentStyle::default());
        assert_eq!(
            job.text,
            "Main\n\nDetail\n\nExample\n\n1. Item\n\nlet x = 1;"
        );
        let format = |text| {
            &job.sections
                .iter()
                .find(|section| {
                    job.text[section.byte_range.start.0..section.byte_range.end.0].starts_with(text)
                })
                .expect(text)
                .format
        };
        assert!(format("Main").font_id.size > format("Detail").font_id.size);
        assert_ne!(format("Main").color, format("Detail").color);
        assert_ne!(format("Example").underline, egui::Stroke::NONE);
        assert_ne!(format("1. ").color, format("Item").color);
        assert_ne!(format("let x = 1;").background, Color32::TRANSPARENT);
        assert_eq!(lists.len(), 1);
    });
    output.textures_delta.clear();
}

#[test]
fn document_image_fits_the_pane_and_preserves_select_all() {
    use crate::previews::DocumentImage;
    use deshcmd_viewer_host::native::{Block, BlockKind};

    let ctx = egui::Context::default();
    let texture = ctx.load_texture(
        "test image",
        egui::ColorImage::filled([200, 100], Color32::GREEN),
        egui::TextureOptions::LINEAR,
    );
    let texture_id = texture.id();
    let images = [DocumentImage { block: 1, texture }];
    let blocks = [
        Block {
            kind: BlockKind::Paragraph,
            text: "Before".into(),
            runs: vec![],
        },
        Block {
            kind: BlockKind::Image("ignored.png".into()),
            text: "Café".into(),
            runs: vec![],
        },
        Block {
            kind: BlockKind::Paragraph,
            text: "After".into(),
            runs: vec![],
        },
    ];
    let id = Id::unique("document with image");
    let render = |events| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(160., 320.))),
                events,
                ..Default::default()
            },
            |ui| {
                show_document(ui, id, &blocks, &images, false, &reading_style());
            },
        );
        output.textures_delta.clear();
        output
    };

    let frame = render(vec![]);
    let image = frame
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Mesh(mesh) if mesh.texture_id == texture_id => Some(mesh.calc_bounds()),
            _ => None,
        })
        .expect("visible image mesh");
    assert!(image.width() <= 160.);
    assert!((image.width() / image.height() - 2.).abs() < 0.01);
    let text = frame
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text().starts_with("Before") => Some(text),
            _ => None,
        })
        .expect("selectable document galley");
    let caption = text.galley.text().find("Café").unwrap();
    let caption_row = text
        .galley
        .pos_from_cursor(egui::text::CCursor::new(caption));
    assert!(image.bottom() <= text.pos.y + caption_row.top());

    ctx.memory_mut(|memory| memory.request_focus(id));
    render(vec![egui::Event::Key {
        key: egui::Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    }]);
    let copied = render(vec![egui::Event::Copy]);
    assert!(copied.platform_output.commands.iter().any(|command| {
        matches!(command, egui::OutputCommand::CopyText(text)
            if text.split_whitespace().eq(["Before", "Café", "After"]))
    }));
}

#[test]
fn local_link_label_can_be_clicked_and_web_link_stays_copyable() {
    use deshcmd_viewer_host::native::{Block, BlockKind, TextRun, abi};
    let text = "Café guide (docs/a%20b.md) and Web (https://example.com)";
    let range = |part: &str, styles| {
        let start = text.find(part).unwrap();
        TextRun {
            start: start as u32,
            end: (start + part.len()) as u32,
            styles,
        }
    };
    let block = Block {
        kind: BlockKind::Paragraph,
        text: text.to_owned(),
        runs: vec![
            range("Café", abi::LINK | abi::STRONG),
            range(" guide", abi::LINK),
            range("docs/a%20b.md", abi::LINK_TARGET),
            range("Web", abi::LINK),
            range("https://example.com", abi::LINK_TARGET),
        ],
    };
    let ctx = egui::Context::default();
    let id = Id::unique("local document link test");
    let render = |events| {
        let mut destination = None;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(340., 200.))),
                events,
                ..Default::default()
            },
            |ui| {
                destination = show_document(
                    ui,
                    id,
                    std::slice::from_ref(&block),
                    &[],
                    true,
                    &reading_style(),
                )
                .1;
            },
        );
        output.textures_delta.clear();
        (output, destination)
    };
    let (frame, destination) = render(vec![]);
    assert_eq!(destination, None);
    let shape = frame
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text().starts_with("Café") => Some(text),
            _ => None,
        })
        .expect("document text");
    let click = |word: &str| {
        let offset = text[..text.find(word).unwrap()].chars().count();
        let start = shape
            .galley
            .pos_from_cursor(egui::text::CCursor::new(offset))
            .center();
        let end = shape
            .galley
            .pos_from_cursor(egui::text::CCursor::new(offset + 1))
            .center();
        let pos = shape.pos + start.lerp(end, 0.75).to_vec2();
        let event = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        render(vec![egui::Event::PointerMoved(pos), event(true)]);
        render(vec![event(false)]).1
    };
    assert_eq!(click("Web"), None);
    assert_eq!(click("Café").as_deref(), Some("docs/a%20b.md"));
    let keyboard = render(vec![egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    }]);
    assert_eq!(keyboard.1.as_deref(), Some("docs/a%20b.md"));
}

fn reading_style() -> DocumentStyle {
    DocumentStyle::parse(
        r#"{"version":1,"background":[57,57,57],"foreground":[238,238,238],
        "monospace":true,"space_lists":true,"shade_code":false,"divider":[139,139,139]}"#,
    )
    .unwrap()
}

#[test]
fn markdown_uses_charcoal_surface_and_plain_monospace_code() {
    use deshcmd_viewer_host::native::{Block, BlockKind, TextRun, abi};

    let blocks = [
        Block {
            kind: BlockKind::Paragraph,
            text: "Text".into(),
            runs: vec![],
        },
        Block {
            kind: BlockKind::ListLine,
            text: "1. First".into(),
            runs: vec![],
        },
        Block {
            kind: BlockKind::ListLine,
            text: "    • Nested".into(),
            runs: vec![],
        },
        Block {
            kind: BlockKind::ListLine,
            text: "2. Last".into(),
            runs: vec![],
        },
        Block {
            kind: BlockKind::Code,
            text: "code".into(),
            runs: vec![],
        },
        Block {
            kind: BlockKind::Paragraph,
            text: "----------------".into(),
            runs: vec![TextRun {
                start: 0,
                end: 16,
                styles: abi::RULE,
            }],
        },
    ];
    let ctx = egui::Context::default();
    install(&ctx, UiFont::UbuntuLight);
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let DocumentLayout { job, .. } = document_layout(ui, &blocks, &[], false, &reading_style());
        assert_eq!(
            job.text,
            "Text\n\n1. First\n    • Nested\n\n2. Last\n\ncode\n\n----------------",
        );
        let format = |byte: usize| {
            &job.sections
                .iter()
                .find(|section| section.byte_range.contains(&byte.into()))
                .unwrap()
                .format
        };
        assert_eq!(format(0).font_id.family, egui::FontFamily::Monospace);
        assert_eq!(format(0).color, Color32::from_gray(238));
        let code = format(job.text.find("code").unwrap());
        assert_ne!(code.color, Color32::from_gray(238));
        assert_eq!(code.background, Color32::TRANSPARENT);
        assert_ne!(format(job.text.len() - 1).strikethrough, egui::Stroke::NONE);
        show_document(
            ui,
            Id::unique("Markdown reading surface"),
            &blocks,
            &[],
            false,
            &reading_style(),
        );
    });
    assert!(output.shapes.iter().any(|shape| {
        matches!(&shape.shape, egui::Shape::Rect(rect)
            if rect.fill == Color32::from_gray(57) && rect.rect.is_positive())
    }));
    output.textures_delta.clear();
}

#[test]
fn markdown_background_covers_scrolled_viewport() {
    use deshcmd_viewer_host::native::{Block, BlockKind};
    let blocks = [Block {
        kind: BlockKind::Paragraph,
        text: "line\n".repeat(100),
        runs: vec![],
    }];
    let ctx = egui::Context::default();
    let mut viewport = Rect::NOTHING;
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(320., 180.))),
            ..Default::default()
        },
        |ui| {
            let scroll = egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .vertical_scroll_offset(110.)
                .show(ui, |ui| {
                    show_document(
                        ui,
                        Id::unique("scrolled Markdown"),
                        &blocks,
                        &[],
                        false,
                        &reading_style(),
                    );
                });
            viewport = scroll.inner_rect;
        },
    );
    output.textures_delta.clear();
    assert!(output.shapes.iter().any(|shape| {
        matches!(&shape.shape, egui::Shape::Rect(rect)
            if rect.fill == Color32::from_gray(57) && rect.rect.contains_rect(viewport))
    }));
}

#[test]
fn document_paints_math_and_copies_latex_source() {
    use deshcmd_viewer_host::native::{Block, BlockKind, TextRun, abi};

    let inline = r"$x^2$";
    let display = r"$$\frac{1}{2}$$";
    let prefix = "Café ";
    let blocks = [
        Block {
            kind: BlockKind::Paragraph,
            text: format!("{prefix}{inline} after"),
            runs: vec![TextRun {
                start: prefix.len() as u32,
                end: (prefix.len() + inline.len()) as u32,
                styles: abi::INLINE_MATH,
            }],
        },
        Block {
            kind: BlockKind::Paragraph,
            text: display.into(),
            runs: vec![TextRun {
                start: 0,
                end: display.len() as u32,
                styles: abi::DISPLAY_MATH,
            }],
        },
    ];
    let ctx = egui::Context::default();
    let id = Id::unique("math preview");
    let render = |events| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(160., 240.))),
                events,
                ..Default::default()
            },
            |ui| {
                show_document(ui, id, &blocks, &[], false, &reading_style());
            },
        );
        output.textures_delta.clear();
        output
    };
    let deadline = Instant::now() + std::time::Duration::from_secs(3);
    let equations = loop {
        let frame = render(vec![]);
        let equations: Vec<_> = frame
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Mesh(mesh) if mesh.texture_id != egui::TextureId::default() => {
                    Some(mesh.calc_bounds())
                }
                _ => None,
            })
            .collect();
        if equations.len() == 2 {
            break equations;
        }
        assert!(
            Instant::now() < deadline,
            "both equations should be painted"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    assert!(equations[0].bottom() < equations[1].top());
    assert!((equations[1].center().x - 80.).abs() <= 2.);
    ctx.memory_mut(|memory| memory.request_focus(id));
    render(vec![egui::Event::Key {
        key: egui::Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    }]);
    let copied = render(vec![egui::Event::Copy]);
    let expected = format!("{prefix}{inline} after\n\n{display}");
    assert!(copied.platform_output.commands.iter().any(|command| {
        matches!(command, egui::OutputCommand::CopyText(text) if text == &expected)
    }));
}

#[test]
fn math_at_end_of_list_item_keeps_the_following_separator() {
    use deshcmd_viewer_host::native::{Block, BlockKind, TextRun, abi};

    let parent = "• Value $x$";
    let nested = "    • Nested";
    let blocks = [
        Block {
            kind: BlockKind::ListLine,
            text: parent.into(),
            runs: vec![TextRun {
                start: (parent.len() - "$x$".len()) as u32,
                end: parent.len() as u32,
                styles: abi::INLINE_MATH,
            }],
        },
        Block {
            kind: BlockKind::ListLine,
            text: nested.into(),
            runs: vec![],
        },
    ];
    let ctx = egui::Context::default();
    let deadline = Instant::now() + std::time::Duration::from_secs(3);
    let style = reading_style();
    loop {
        let mut checked = false;
        let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
            let layout = document_layout(ui, &blocks, &[], false, &style);
            if let [equation] = layout.equations.as_slice() {
                let section = &layout.job.sections[equation.section];
                assert_eq!(
                    &layout.job.text[section.byte_range.start.0..section.byte_range.end.0],
                    "$x$"
                );
                let mut job = layout.job.clone();
                let width = 120.;
                let mut placements =
                    math::substitute(ui, &mut job, &layout.job.text, &layout.equations, width);
                let lists: Vec<_> = layout
                    .lists
                    .iter()
                    .map(|list| ListLayout {
                        bytes: math::translated_byte(&placements, list.bytes.start)
                            ..math::translated_byte(&placements, list.bytes.end),
                        prefix_end: math::translated_byte(&placements, list.prefix_end),
                    })
                    .collect();
                let galley = layout_document(ui, &job, &lists, width, 16.);
                let restored = math::restore(galley, &layout.job, &mut placements, width).unwrap();
                assert_eq!(restored.text(), format!("{parent}\n{nested}"));
                assert_eq!(
                    restored
                        .rows
                        .iter()
                        .map(|row| row.text())
                        .collect::<Vec<_>>(),
                    [parent, nested]
                );
                checked = true;
            }
        });
        frame.textures_delta.clear();
        if checked {
            break;
        }
        assert!(Instant::now() < deadline, "equation should be typeset");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn math_document_continues_beyond_one_worker_queue() {
    use deshcmd_viewer_host::native::{Block, BlockKind, TextRun, abi};
    let blocks: Vec<_> = (0..80)
        .map(|i| {
            let text = format!("$x_{i}$");
            Block {
                kind: BlockKind::Paragraph,
                runs: vec![TextRun {
                    start: 0,
                    end: text.len() as u32,
                    styles: abi::INLINE_MATH,
                }],
                text,
            }
        })
        .collect();
    let ctx = egui::Context::default();
    let deadline = Instant::now() + std::time::Duration::from_secs(3);
    let style = reading_style();
    loop {
        let mut rendered = 0;
        let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
            rendered = document_layout(ui, &blocks, &[], false, &style)
                .equations
                .len();
        });
        frame.textures_delta.clear();
        if rendered == blocks.len() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "rendered {rendered} of {}",
            blocks.len()
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}
