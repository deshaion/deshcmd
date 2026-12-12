use super::*;
use crate::tests::TestDesktop;

struct Session {
    _fixture: tempfile::TempDir,
    ctx: egui::Context,
    app: App,
    left: PathBuf,
    right: PathBuf,
}

impl Session {
    fn new() -> Self {
        let fixture = tempfile::tempdir().unwrap();
        let home = fixture.path().canonicalize().unwrap();
        let left = home.join("left");
        let right = home.join("right");
        std::fs::create_dir(&left).unwrap();
        std::fs::create_dir(&right).unwrap();
        std::fs::write(left.join("original.txt"), "abcdef").unwrap();
        let ctx = egui::Context::default();
        let creation = eframe::CreationContext::_new_kittest(ctx.clone());
        let app = App::new(
            &creation,
            Box::new(TestDesktop::default()),
            home,
            [left.clone(), right.clone()],
            true,
        );
        let mut session = Self {
            _fixture: fixture,
            ctx,
            app,
            left,
            right,
        };
        session.settle();
        session.focus(&session.left.join("original.txt"));
        session
    }

    fn settle(&mut self) {
        crate::tests::settle(&mut self.app);
    }

    fn focus(&mut self, path: &Path) {
        self.app.engine.dispatch(Command::Select(
            Side::Left,
            path.into(),
            engine::Select::Focus,
        ));
        assert_eq!(
            self.app.engine.tab(Side::Left).current().unwrap().path,
            path
        );
    }

    fn dialog(&mut self, tool: Tool) -> Dialog {
        self.app.invoke(Side::Left, tool, &self.ctx);
        super::tests::draw_dialog(&mut self.app, &self.ctx, None);
        self.app.dialog.take().expect("tool should open a dialog")
    }

    fn submit(&mut self, dialog: &Dialog) {
        self.app.submit(dialog, false, &self.ctx).unwrap();
        self.settle();
        if let Some(job) = self.app.engine.jobs.last() {
            assert_eq!(
                job.state,
                engine::JobState::Done,
                "{} {:?}",
                job.message,
                job.warnings
            );
        }
    }

    fn invalid(&mut self, dialog: &Dialog, expected: &str) {
        let jobs = self.app.engine.jobs.len();
        let error = self.app.submit(dialog, false, &self.ctx).unwrap_err();
        assert!(error.contains(expected), "{error}");
        assert_eq!(self.app.engine.jobs.len(), jobs);
    }

    fn dialog_frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
        self.dialog_frame_at_height(events, 740.)
    }

    fn dialog_frame_at_height(
        &mut self,
        events: Vec<egui::Event>,
        height: f32,
    ) -> egui::FullOutput {
        self.app.poll_dialog_reads(&self.ctx);
        let mut output = self.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1100., height),
                )),
                events,
                ..Default::default()
            },
            |_| self.app.dialogs(&self.ctx),
        );
        output.textures_delta.clear();
        output
    }

    fn find_dialog_text(&mut self, name: &str) -> egui::Pos2 {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Some(position) = self
                .dialog_frame(Vec::new())
                .shapes
                .iter()
                .find_map(|item| {
                    let egui::Shape::Text(text) = &item.shape else {
                        return None;
                    };
                    (text.galley.text() == name)
                        .then(|| text.pos + text.galley.rect.center().to_vec2())
                })
            {
                return position;
            }
            assert!(std::time::Instant::now() < deadline, "Missing text: {name}");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn click_dialog_text(&mut self, name: &str) {
        self.find_dialog_text(name);
        // The modal may recenter one frame after its content changes height.
        self.dialog_frame(Vec::new());
        let pos = self.find_dialog_text(name);
        self.click_dialog_at(pos);
    }

    fn click_dialog_at(&mut self, pos: egui::Pos2) {
        self.dialog_frame(vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.dialog_frame(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
    }
}

#[test]
fn transfer_actions_offer_immediate_serial_and_paused_submission() {
    for (tool, action, choice, queue, paused) in [
        (
            Tool::Copy,
            "Copy",
            "Copy\nStart immediately",
            OperationQueue::Parallel,
            false,
        ),
        (
            Tool::Move,
            "Move",
            "Add to queue\nExecute sequentially",
            OperationQueue::Serial,
            false,
        ),
        (
            Tool::Copy,
            "Copy",
            "Queue paused\nStart manually later",
            OperationQueue::Parallel,
            true,
        ),
    ] {
        let mut session = Session::new();
        session.app.invoke(Side::Left, tool, &session.ctx);
        session.find_dialog_text(action);
        let action_pos = session.find_dialog_text(action);
        assert!(session.app.engine.jobs.is_empty());
        session.click_dialog_at(action_pos + egui::vec2(39., 0.));
        session.find_dialog_text(&format!("{action}\nStart immediately"));
        session.click_dialog_text(choice);
        crate::tests::wait_for_dialog_read(&mut session.app, &session.ctx, |app| {
            app.dialog.is_none()
        });
        let job = session.app.engine.jobs.last().unwrap();
        assert_eq!(job.queue, queue);
        assert_eq!(job.state == engine::JobState::Held, paused);
    }
}

#[test]
fn transfer_destination_enter_starts_the_primary_action() {
    let mut session = Session::new();
    session.app.invoke(Side::Left, Tool::Copy, &session.ctx);
    super::tests::draw_dialog(&mut session.app, &session.ctx, None);
    super::tests::draw_dialog(&mut session.app, &session.ctx, Some(egui::Key::Enter));
    crate::tests::wait_for_dialog_read(&mut session.app, &session.ctx, |app| app.dialog.is_none());
    let job = session.app.engine.jobs.last().unwrap();
    assert_eq!(job.queue, OperationQueue::Parallel);
    assert_ne!(job.state, engine::JobState::Held);
}

#[test]
fn typing_replaces_the_selected_destination_name() {
    for (name, renamed, folder, tool) in [
        ("café.tar.gz", "renamed.gz", false, Tool::Copy),
        ("folder.v1", "renamed", true, Tool::Move),
        (".hidden", "renamed", false, Tool::Copy),
    ] {
        let mut session = Session::new();
        let source = session.left.join(name);
        if folder {
            std::fs::create_dir(&source).unwrap();
        } else {
            std::fs::write(&source, "original contents").unwrap();
        }
        session.app.engine.settings.show_hidden = true;
        session.app.engine.dispatch(Command::Refresh);
        session.settle();
        session.focus(&source);
        session.app.invoke(Side::Left, tool, &session.ctx);
        session.dialog_frame(Vec::new());
        session.dialog_frame(vec![egui::Event::Text("renamed".into())]);
        let target = session.right.join(renamed);
        assert_eq!(
            session.app.dialog.as_ref().unwrap().primary,
            path_label(&target)
        );
        super::tests::draw_dialog(&mut session.app, &session.ctx, Some(egui::Key::Enter));
        crate::tests::wait_for_dialog_read(&mut session.app, &session.ctx, |app| {
            app.dialog.is_none()
        });
        session.settle();
        assert!(target.exists());
        assert_eq!(source.exists(), !folder);
    }
}

#[test]
fn transfer_destination_focus_respects_disabled_name_selection_and_multiple_items() {
    let mut session = Session::new();
    session.app.engine.settings.select_transfer_name = false;
    session.app.invoke(Side::Left, Tool::Copy, &session.ctx);
    session.dialog_frame(Vec::new());
    session.dialog_frame(vec![egui::Event::Text(".backup".into())]);
    assert_eq!(
        session.app.dialog.as_ref().unwrap().primary,
        path_label(&session.right.join("original.txt.backup"))
    );

    session.app.engine.settings.select_transfer_name = true;
    session.app.open_transfer(
        Side::Left,
        Side::Right,
        vec![
            session.left.join("original.txt"),
            session.left.join("second.txt"),
        ],
        session.right.clone(),
        false,
    );
    session.dialog_frame(Vec::new());
    session.dialog_frame(vec![egui::Event::Text("/subfolder".into())]);
    assert_eq!(
        session.app.dialog.as_ref().unwrap().primary,
        path_label(&session.right.join("subfolder"))
    );
}

#[test]
fn expanded_transfer_dialog_scrolls_and_keeps_the_footer_visible() {
    let mut session = Session::new();
    session.app.invoke(Side::Left, Tool::Copy, &session.ctx);
    session.click_dialog_text("Advanced options");

    let visible_text = |frame: &egui::FullOutput, name: &str| {
        frame.shapes.iter().find_map(|item| {
            let egui::Shape::Text(text) = &item.shape else {
                return None;
            };
            let point = text.pos + text.galley.rect.center().to_vec2();
            (text.galley.text() == name && item.clip_rect.contains(point)).then_some(point)
        })
    };
    let height = 360.;
    session.dialog_frame_at_height(Vec::new(), height);
    let before = session.dialog_frame_at_height(Vec::new(), height);
    let header = visible_text(&before, "Copy files").unwrap();
    let footer = visible_text(&before, "Cancel").unwrap();
    assert!(header.y < 40. && footer.y > height - 40.);
    assert!(footer.y < height);
    assert!(visible_text(&before, "Wait for overlapping active transfers").is_none());
    for policy in ["Files: Ask", "Folders: Ask"] {
        assert!((visible_text(&before, policy).unwrap().y - footer.y).abs() < 4.);
    }

    let scroll = vec![
        egui::Event::PointerMoved(egui::pos2(header.x, height / 2.)),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0., -2000.),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::NONE,
        },
    ];
    session.dialog_frame_at_height(scroll, height);
    // Allow the smooth wheel scroll to reach the bottom of the form.
    let after = (0..30)
        .map(|_| session.dialog_frame_at_height(Vec::new(), height))
        .find(|frame| visible_text(frame, "Wait for overlapping active transfers").is_some())
        .expect("the scheduling controls should scroll into view");
    assert_eq!(visible_text(&after, "Cancel"), Some(footer));
}

#[test]
fn new_text_file_uses_first_free_suffix_and_focuses_the_created_file() {
    let mut session = Session::new();
    for name in ["untitled.txt", "untitled1.txt", "untitled3.txt"] {
        std::fs::write(session.left.join(name), "existing").unwrap();
    }

    let file = session.dialog(Tool::NewFile);
    assert_eq!(file.primary, "untitled2.txt");
    session.submit(&file);
    assert_eq!(
        session.app.engine.tab(Side::Left).current().unwrap().path,
        session.left.join("untitled2.txt")
    );
    assert_eq!(
        std::fs::read_to_string(session.left.join("untitled1.txt")).unwrap(),
        "existing"
    );
    assert_eq!(session.dialog(Tool::NewFile).primary, "untitled4.txt");
}

#[test]
fn new_folder_focuses_the_created_folder_in_the_current_listing() {
    let mut session = Session::new();
    for (name, visible_name) in [("created", "created"), ("nested/child", "nested")] {
        let mut folder = session.dialog(Tool::NewFolder);
        folder.primary = name.into();
        session.submit(&folder);

        assert!(session.left.join(name).is_dir());
        let tab = session.app.engine.tab(Side::Left);
        assert_eq!(tab.base(), session.left);
        assert_eq!(tab.current().unwrap().path, session.left.join(visible_name));
        assert!(session.app.engine.take_cursor_restored(Side::Left));
    }
}

#[test]
fn create_rename_link_and_comment_dialogs_validate_and_apply() {
    let mut session = Session::new();
    let mut folder = session.dialog(Tool::NewFolder);
    folder.primary = "../escape".into();
    session.invalid(&folder, "relative path");
    folder.primary = "nested/child".into();
    session.submit(&folder);
    assert!(session.left.join("nested/child").is_dir());

    let mut file = session.dialog(Tool::NewFile);
    assert_eq!(file.primary, "untitled.txt");
    file.primary = "nested/file".into();
    session.invalid(&file, "single file");
    file.primary = "created.txt".into();
    session.submit(&file);
    let created = session.left.join("created.txt");
    std::fs::write(&created, "new content").unwrap();
    assert_eq!(
        session.app.engine.tab(Side::Left).current().unwrap().path,
        created
    );

    let mut rename = session.dialog(Tool::Rename);
    assert_eq!(rename.primary, "created.txt");
    rename.primary = "renamed.txt".into();
    session.submit(&rename);
    let renamed = session.left.join("renamed.txt");
    assert!(!created.exists());
    assert_eq!(std::fs::read_to_string(&renamed).unwrap(), "new content");
    assert_eq!(
        session.app.engine.tab(Side::Left).current().unwrap().path,
        renamed
    );
    assert!(session.app.engine.take_cursor_restored(Side::Left));
    assert!(!session.app.interface.queue);

    session.app.interface.queue = true;
    let hardlink = session.dialog(Tool::Hardlink);
    session.submit(&hardlink);
    assert!(session.app.interface.queue);
    assert_eq!(
        std::fs::read(session.right.join("renamed.txt")).unwrap(),
        b"new content"
    );

    #[cfg(unix)]
    {
        let mut symlink = session.dialog(Tool::Symlink);
        assert!(symlink.flags[0]);
        symlink.primary = session.right.join("link").display().to_string();
        session.submit(&symlink);
        assert_eq!(
            std::fs::read_link(session.right.join("link")).unwrap(),
            Path::new("../left/renamed.txt")
        );
    }
    let mut comment = session.dialog(Tool::Comment);
    comment.primary = "Important fixture".into();
    session.submit(&comment);
    session.focus(&renamed);
    session.app.invoke(Side::Left, Tool::Inspect, &session.ctx);
    session.find_dialog_text("Important fixture");
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn properties_execute_toggle_updates_the_draft_and_apply_saves_it() {
    use std::os::unix::fs::PermissionsExt;

    let mut session = Session::new();
    let file = session.left.join("original.txt");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let mode = || file.metadata().unwrap().permissions().mode() & 0o7777;

    for finish in ["Cancel", "Apply"] {
        session.app.invoke(Side::Left, Tool::Inspect, &session.ctx);
        session.click_dialog_text("Allow owner to execute as a program");
        session.find_dialog_text("Unsaved changes");
        session.click_dialog_text("Permissions");
        session.find_dialog_text("rwxr--r--");
        assert_eq!(mode(), 0o644);
        session.click_dialog_text(finish);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while session.app.dialog.is_some() {
            session.dialog_frame(Vec::new());
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(mode(), if finish == "Apply" { 0o744 } else { 0o644 });
    }
}

#[test]
#[cfg(unix)]
fn copy_and_move_keep_the_original_destination_until_edited() {
    let mut session = Session::new();
    let destination = session.right.join("folder with trailing space ");
    std::fs::create_dir(&destination).unwrap();
    let source = session.left.join("original.txt");

    let copy = Dialog::transfer(Side::Left, vec![source.clone()], destination.clone(), false);
    session.submit(&copy);
    assert!(destination.join("original.txt").is_file());

    let mut moving = Dialog::transfer(Side::Left, vec![source.clone()], destination, true);
    moving.primary = "~/right/".into();
    session.submit(&moving);
    assert!(session.right.join("original.txt").is_file());
    assert!(!source.exists());
}

#[test]
fn transfer_split_and_checksum_forms_queue_expected_work() {
    let mut session = Session::new();
    let original = session.left.join("original.txt");
    let mut copy = session.dialog(Tool::Copy);
    assert_eq!(
        copy.primary,
        path_label(&session.right.join("original.txt"))
    );
    copy.primary = "missing/original.txt".into();
    assert!(
        session
            .app
            .probe_dialog_destination(&mut copy, false)
            .unwrap()
    );
    session.app.dialog = Some(copy);
    crate::tests::wait_for_dialog_read(&mut session.app, &session.ctx, |app| {
        app.dialog.as_ref().is_some_and(|dialog| {
            dialog
                .error
                .as_ref()
                .is_some_and(|error| error.contains("existing destination"))
        })
    });
    let mut copy = session.app.dialog.take().unwrap();
    assert!(session.app.engine.jobs.is_empty());
    copy.primary = "~/right/original.txt".into();
    session.submit(&copy);
    assert_eq!(session.app.engine.jobs.last().unwrap().target, Side::Right);
    assert_eq!(
        std::fs::read(session.right.join("original.txt")).unwrap(),
        b"abcdef"
    );

    session.focus(&original);
    let mut split = session.dialog(Tool::Split);
    split.numeric = "0".into();
    session.invalid(&split, "positive");
    split.numeric = "2".into();
    split.flags[0] = true;
    split.primary = "~".into();
    session.submit(&split);
    assert_eq!(
        std::fs::read(session.app.engine.home.join("original.txt.001")).unwrap(),
        b"abc"
    );

    session.focus(&original);
    let mut verify = session.dialog(Tool::Verify);
    session.invalid(&verify, "expected checksum");
    verify.algorithm = Algorithm::Md5;
    verify.primary = " e80b5017098950fc58aad83c8c14978e ".into();
    session.submit(&verify);
    assert!(
        session
            .app
            .engine
            .jobs
            .last()
            .unwrap()
            .message
            .contains("Verified original.txt")
    );

    session.focus(&original);
    let mut hash = session.dialog(Tool::Hash);
    hash.manifest = ManifestMode::PerFile;
    hash.algorithm = Algorithm::Md5;
    session.submit(&hash);
    let manifest = session.left.join("original.txt.md5");
    assert_eq!(
        std::fs::read_to_string(&manifest).unwrap(),
        "e80b5017098950fc58aad83c8c14978e  original.txt\n"
    );
    std::fs::write(&original, b"abc").unwrap();
    hash.sidecar_conflict = ManifestConflict::Skip;
    session.submit(&hash);
    assert_eq!(
        std::fs::read_to_string(&manifest).unwrap(),
        "e80b5017098950fc58aad83c8c14978e  original.txt\n"
    );
    hash.sidecar_conflict = ManifestConflict::Overwrite;
    session.submit(&hash);
    assert_eq!(
        std::fs::read_to_string(&manifest).unwrap(),
        "900150983cd24fb0d6963f7d28e17f72  original.txt\n"
    );
    session.focus(&manifest);
    let verify_manifest = session.dialog(Tool::Verify);
    assert!(verify_manifest.flags[0]);
    assert_eq!(verify_manifest.algorithm, Algorithm::Md5);
    session.submit(&verify_manifest);
    let job = session.app.engine.jobs.last().unwrap();
    assert_eq!(
        crate::verification_status(&job.progress, job.state).as_deref(),
        Some("1/1 files checked · 1 verified")
    );
}

#[test]
fn checksum_manifest_scan_uses_the_selected_folder_or_volume() {
    let mut session = Session::new();
    let manifest_folder = session.left.join("reports");
    std::fs::create_dir(&manifest_folder).unwrap();
    std::fs::write(manifest_folder.join("report.txt"), "abc").unwrap();
    std::fs::write(
        manifest_folder.join("checksums.md5"),
        "900150983cd24fb0d6963f7d28e17f72  report.txt\n",
    )
    .unwrap();
    std::fs::write(manifest_folder.join("broken.md5"), "invalid contents").unwrap();
    session.app.engine.dispatch(Command::Refresh);
    session.settle();
    session.focus(&manifest_folder);
    let mut dialog = session.dialog(Tool::VerifyManifests);
    assert_eq!(
        dialog.primary_path.as_deref(),
        Some(manifest_folder.as_path())
    );
    assert!(dialog.secondary.is_empty());
    dialog.secondary = "checksums*.md5".into();
    session.submit(&dialog);
    assert_eq!(
        session.app.engine.jobs.last().unwrap().message,
        "Verified 1 of 1 checksum manifests"
    );
    let job = session.app.engine.jobs.last().unwrap();
    assert_eq!(
        crate::verification_status(&job.progress, job.state).as_deref(),
        Some("1/1 files checked · 1 verified · 1/1 manifests processed")
    );

    std::fs::write(manifest_folder.join("report.txt"), "changed").unwrap();
    dialog.secondary.clear();
    session.app.submit(&dialog, false, &session.ctx).unwrap();
    session.settle();
    let job = session.app.engine.jobs.last().unwrap();
    assert_eq!(job.state, engine::JobState::Failed);
    assert_eq!(
        crate::verification_status(&job.progress, job.state).as_deref(),
        Some("1/1 files checked · 0 verified · 1 failed · 2/2 manifests processed")
    );
    assert_eq!(job.warnings.len(), 2);

    session.app.apply(
        Action::VerifyManifests(Side::Left, session.right.clone()),
        &session.ctx,
    );
    let dialog = session.app.dialog.take().unwrap();
    assert_eq!(
        dialog.primary_path.as_deref(),
        Some(session.right.as_path())
    );
    assert_eq!(session.app.engine.tab(Side::Left).base(), session.left);
}

#[test]
fn criteria_bookmarks_attributes_and_wipe_dialogs_report_invalid_input() {
    let mut session = Session::new();
    let original = session.left.join("original.txt");
    let mut filter = session.dialog(Tool::FilterOptions);
    filter.criteria = engine::MatchOptions::filename("[");
    session.invalid(&filter, "glob");
    filter.criteria = engine::MatchOptions::filename("*.txt");
    session.submit(&filter);
    assert_eq!(session.app.engine.tab(Side::Left).filter().text, "*.txt");

    let mut mark = session.dialog(Tool::MarkMask);
    mark.criteria = engine::MatchOptions::filename("orig*");
    session.submit(&mark);
    assert_eq!(session.app.engine.tab(Side::Left).marked_count(), 1);
    let mut unmark = session.dialog(Tool::UnmarkMask);
    unmark.criteria = mark.criteria;
    session.submit(&unmark);
    assert_eq!(session.app.engine.tab(Side::Left).marked_count(), 0);

    let mut bookmark = session.dialog(Tool::Bookmark);
    bookmark.primary.clear();
    session.invalid(&bookmark, "bookmark name");
    bookmark.primary = "Working pair".into();
    bookmark.flags[0] = true;
    bookmark.description = "~/right".into();
    session.submit(&bookmark);
    assert_eq!(
        session.app.engine.settings.bookmarks[0].opposite.as_ref(),
        Some(&session.right)
    );

    let mut edit = session.dialog(Tool::EditBookmark(0));
    assert_eq!(edit.primary, "Working pair");
    edit.group = "  Tests  ".into();
    session.submit(&edit);
    assert_eq!(session.app.engine.settings.bookmarks[0].group, "Tests");

    session.focus(&original);
    let mut attributes = session.dialog(Tool::ChangeAttributes);
    session.invalid(&attributes, "attribute or timestamp");
    attributes.flags[2] = true;
    attributes.primary = "not a date".into();
    session.invalid(&attributes, "valid local date");
    attributes.primary = "2024-07-01 12:30:10".into();
    session.submit(&attributes);

    session.focus(&original);
    let mut wipe = session.dialog(Tool::Wipe);
    wipe.numeric = "17".into();
    session.invalid(&wipe, "1 to 16");
    assert_eq!(std::fs::read(original).unwrap(), b"abcdef");
}

#[test]
fn file_clipboard_distinguishes_local_cut_from_external_copies_and_text() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let left = root.join("left");
    let right = root.join("right");
    std::fs::create_dir(&left).unwrap();
    std::fs::create_dir(&right).unwrap();
    let source = left.join("sample.txt");
    std::fs::write(&source, b"clipboard fixture").unwrap();
    let ctx = egui::Context::default();
    let creation = eframe::CreationContext::_new_kittest(ctx.clone());
    let desktop = TestDesktop::default();
    let native = desktop.state.clone();
    let mut app = App::new(
        &creation,
        Box::new(desktop),
        root,
        [left.clone(), right.clone()],
        true,
    );
    crate::tests::settle(&mut app);
    app.engine.dispatch(Command::Select(
        Side::Left,
        source.clone(),
        engine::Select::Focus,
    ));
    app.invoke(Side::Left, Tool::OpenTerminal, &ctx);
    assert_eq!(native.borrow().terminal.as_ref(), Some(&left));

    app.invoke(Side::Left, Tool::CutClipboard, &ctx);
    assert_eq!(
        native.borrow().files.as_slice(),
        std::slice::from_ref(&source)
    );
    app.invoke(Side::Right, Tool::Paste, &ctx);
    let transfer = app.dialog.take().unwrap();
    assert!(matches!(transfer.tool, Tool::Move));
    assert_eq!(transfer.paths, std::slice::from_ref(&source));
    assert_eq!(transfer.primary, path_label(&right.join("sample.txt")));

    let external = left.join("external.folder");
    std::fs::create_dir(&external).unwrap();
    native.borrow_mut().files = vec![external.clone()];
    app.invoke(Side::Right, Tool::Paste, &ctx);
    crate::tests::wait_for_dialog_read(&mut app, &ctx, |app| app.dialog.is_some());
    let transfer = app.dialog.take().unwrap();
    assert!(matches!(transfer.tool, Tool::Copy));
    assert_eq!(transfer.paths, [external]);
    assert!(transfer.transfer_folder);

    native.borrow_mut().files.clear();
    native.borrow_mut().file_clipboard_unavailable = true;
    app.invoke(Side::Left, Tool::CutClipboard, &ctx);
    app.invoke(Side::Right, Tool::Paste, &ctx);
    assert!(matches!(app.dialog.take().unwrap().tool, Tool::Move));

    native.borrow_mut().text = Some("unrelated text".into());
    app.invoke(Side::Right, Tool::Paste, &ctx);
    assert!(app.dialog.is_none());
    assert_eq!(
        app.interface.notice.as_ref().unwrap().0,
        "Clipboard does not contain files"
    );

    let mut output = ctx.run_ui(egui::RawInput::default(), |_| {
        app.invoke(Side::Left, Tool::CopyNames, &ctx);
        app.publish_text_clipboard(&ctx);
    });
    output.textures_delta.clear();
    assert_eq!(native.borrow().text.as_deref(), Some("sample.txt"));
    assert!(app.interface.clipboard.is_none());
}

#[test]
fn dropping_into_an_archive_offers_pack_and_rejects_moving() {
    let mut session = Session::new();
    let source = session.left.join("original.txt");
    let archive = session.right.join("target.zip");
    std::fs::write(&archive, "archive path fixture").unwrap();
    let internal = archive.join("folder");
    for moving in [true, false] {
        session.app.apply(
            Action::Drop {
                side: Side::Left,
                paths: vec![source.clone()],
                destination: internal.clone(),
                moving,
            },
            &session.ctx,
        );
        if moving {
            assert!(session.app.dialog.is_none());
            assert_eq!(
                session.app.interface.notice.as_ref().unwrap().0,
                "Use Copy to add files to an archive"
            );
        } else {
            let dialog = session.app.dialog.take().unwrap();
            assert!(matches!(dialog.kind, Kind::Pack));
            assert_eq!(
                dialog.archive_target,
                Some((archive.clone(), "folder".into()))
            );
            assert!(dialog.pack.update);
            assert_eq!(dialog.paths, std::slice::from_ref(&source));
        }
    }
    session.app.apply(
        Action::Drop {
            side: Side::Right,
            paths: vec![source],
            destination: session.right.clone(),
            moving: false,
        },
        &session.ctx,
    );
    let dialog = session.app.dialog.take().unwrap();
    assert!(matches!(dialog.kind, Kind::Transfer));
    assert_eq!(
        dialog.primary,
        path_label(&session.right.join("original.txt"))
    );
    assert!(session.app.engine.jobs.is_empty());
}

#[test]
fn named_workspaces_and_numbered_parts_use_dialog_defaults() {
    let mut session = Session::new();
    let first = session.left.join("parts.001");
    std::fs::write(&first, "first").unwrap();
    std::fs::write(session.left.join("parts.002"), "second").unwrap();
    session.app.engine.dispatch(Command::Refresh);
    session.settle();
    session.focus(&first);
    session.app.invoke(Side::Left, Tool::Combine, &session.ctx);
    crate::tests::wait_for_dialog_read(&mut session.app, &session.ctx, |app| app.dialog.is_some());
    let combine = session.app.dialog.take().unwrap();
    assert_eq!(combine.paths, [first, session.left.join("parts.002")]);
    session.submit(&combine);
    assert_eq!(
        std::fs::read(session.right.join("parts.joined")).unwrap(),
        b"firstsecond"
    );

    let mut rename_tab = session.dialog(Tool::RenameTab(0));
    rename_tab.primary = "Work".into();
    session.submit(&rename_tab);
    assert_eq!(session.app.engine.tab(Side::Left).title(), "Work");
    let mut save_favorite = session.dialog(Tool::SaveFavorite);
    session.invalid(&save_favorite, "workspace");
    save_favorite.primary = "  My workspace  ".into();
    session.submit(&save_favorite);
    assert_eq!(
        session.app.engine.settings.favorites[0].name,
        "My workspace"
    );
    assert!(matches!(
        session.dialog(Tool::Favorites).kind,
        Kind::Favorites
    ));
}

#[test]
fn copy_and_verify_dialogs_submit_their_queue_options() {
    let mut session = Session::new();
    let mut copy = session.dialog(Tool::Copy);
    assert!(!copy.serial_queue && !copy.wait_for_overlap);
    copy.serial_queue = true;
    copy.wait_for_overlap = true;
    session.app.submit(&copy, true, &session.ctx).unwrap();
    let job = session.app.engine.jobs.last().unwrap();
    assert_eq!(job.queue, OperationQueue::Serial);
    assert_eq!(job.state, engine::JobState::Held);
    session.app.engine.dispatch(Command::CancelJob(job.id));

    let mut verify = session.dialog(Tool::Verify);
    verify.flags[0] = false;
    verify.algorithm = Algorithm::Crc32;
    verify.primary = "4b8e39ef".into();
    verify.serial_queue = true;
    session.submit(&verify);
    assert_eq!(
        session.app.engine.jobs.last().unwrap().queue,
        OperationQueue::Serial
    );
}

#[test]
fn ctrl_m_opens_multi_rename_for_marked_items() {
    let mut session = Session::new();
    let original = session.left.join("original.txt");
    let second = session.left.join("second.txt");
    std::fs::write(&second, "").unwrap();
    session.app.engine.dispatch(Command::Refresh);
    session.settle();
    for path in [original, second] {
        session
            .app
            .engine
            .dispatch(Command::Select(Side::Left, path, engine::Select::Toggle));
    }
    let saved_pattern = "[N]-saved.[E]";
    session.app.engine.settings.multi_rename_history = vec![
        "[F]".into(),
        r#"[F]{"x":"y"|regex}"#.into(),
        saved_pattern.into(),
    ];
    let mut actions = Vec::new();
    let mut output = session.ctx.run_ui(
        egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::M,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            }],
            ..Default::default()
        },
        |_| session.app.keyboard(&session.ctx, &mut actions),
    );
    output.textures_delta.clear();
    assert!(matches!(
        actions.as_slice(),
        [Action::Tool(Side::Left, Tool::MultiRename)]
    ));
    for action in actions {
        session.app.apply(action, &session.ctx);
    }
    let dialog = session.app.dialog.as_ref().unwrap();
    assert_eq!(dialog.paths.len(), 2);
    assert!(dialog.multi_rename.is_some());

    assert_eq!(
        session.app.engine.settings.multi_rename_history,
        ["[F]", saved_pattern]
    );
    let input = session.find_dialog_text("[F]");
    session.click_dialog_at(input - egui::vec2(29., 0.));
    session.click_dialog_text(saved_pattern);
    session.find_dialog_text("original-saved.txt");
    session.find_dialog_text("second-saved.txt");
    session.click_dialog_text("Rename 2 items");
    session.settle();
    assert!(session.left.join("original-saved.txt").is_file());
    assert!(session.left.join("second-saved.txt").is_file());
    let settings = session.app.engine.snapshot();
    let restored: engine::Settings =
        serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
    assert_eq!(restored.multi_rename_history, [saved_pattern, "[F]"]);
}
