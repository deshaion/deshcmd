use super::{Key, plugins};
use deshcmd_engine::read_pool::{Cancellation, ReadPool};
use deshcmd_viewer_host::native::{
    PageInfo, PreviewRequest, SHOW_PAGE, Snapshot, ViewerEvent, ViewerSession,
};
use eframe::egui::{self, ColorImage, Id, Key as InputKey, TextureHandle, Vec2, vec2};
use std::sync::Arc;

const ZOOMS: [f32; 5] = [0.5, 0.75, 1., 1.5, 2.];
const FIT: usize = 2;

#[derive(Clone)]
pub(crate) struct PageImage {
    pub texture: TextureHandle,
    pub size: Vec2,
    pub info: PageInfo,
}

impl PageImage {
    pub fn new(
        ctx: &egui::Context,
        key: &Key,
        size: [usize; 2],
        rgba: &[u8],
        info: PageInfo,
    ) -> Self {
        Self {
            texture: ctx.load_texture(
                crate::path_label(&key.path),
                ColorImage::from_rgba_unmultiplied(size, rgba),
                egui::TextureOptions::LINEAR,
            ),
            size: vec2(size[0] as f32, size[1] as f32),
            info,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Target {
    page: u32,
    zoom: usize,
    pixels: (u32, u32),
    scale_milli: u32,
}

struct Response {
    generation: u64,
    sequence: u64,
    result: Result<Snapshot, String>,
}

type Worker = ReadPool<(), Option<Response>, Option<(u64, ViewerSession)>>;

#[derive(Default)]
pub(super) struct Pages {
    worker: Option<Worker>,
    generation: u64,
    active: Option<Active>,
}

struct Active {
    requested_page: u32,
    requested_zoom: usize,
    count: u32,
    interacting: bool,
    target: Option<Target>,
    sequence: u64,
    pending: bool,
    rendered: Option<(PageImage, usize)>,
    notice: Option<String>,
    buttons: [Id; 5],
    scroll_id: Option<Id>,
}

impl Active {
    fn new(info: PageInfo) -> Self {
        Self {
            requested_page: info.number,
            requested_zoom: FIT,
            count: info.count,
            interacting: false,
            target: None,
            sequence: 0,
            pending: false,
            rendered: None,
            notice: None,
            buttons: [Id::NULL; 5],
            scroll_id: None,
        }
    }

    fn change_page(&mut self, amount: i32) {
        let page = self
            .requested_page
            .saturating_add_signed(amount)
            .clamp(1, self.count);
        self.interacting |= page != self.requested_page;
        self.requested_page = page;
    }

    fn change_zoom(&mut self, amount: isize) {
        let zoom = self
            .requested_zoom
            .saturating_add_signed(amount)
            .min(ZOOMS.len() - 1);
        self.interacting |= zoom != self.requested_zoom;
        self.requested_zoom = zoom;
    }

    fn accept(&mut self, ctx: &egui::Context, key: &Key, generation: u64, response: Response) {
        if response.generation != generation || response.sequence != self.sequence {
            return;
        }
        let Some(target) = self.target else { return };
        self.pending = false;
        match response.result {
            Ok(Snapshot::Surface {
                width,
                height,
                rgba,
                page: Some(info),
                ..
            }) if info.number == target.page && info.count == self.count => {
                let image =
                    PageImage::new(ctx, key, [width as usize, height as usize], &rgba, info);
                self.rendered = Some((image, target.zoom));
            }
            Ok(_) => self.notice = Some("The viewer returned unexpected page data.".into()),
            Err(notice) if !notice.is_empty() => self.notice = Some(notice),
            Err(_) => {}
        }
    }
}

impl Pages {
    pub fn clear(&mut self, ctx: &egui::Context) {
        let Some(active) = self.active.take() else {
            return;
        };
        let id = self.id();
        self.generation = self.generation.wrapping_add(1);
        // Replacing the job cancels the running call and drops its result.
        // The worker closes the session after the call returns.
        if active.interacting
            && let Some(worker) = &self.worker
        {
            worker.submit_with_state((), |session, _| {
                *session = None;
                None
            });
        }
        ctx.memory_mut(|memory| {
            memory.surrender_focus(id);
            for button in active.buttons {
                memory.surrender_focus(button);
            }
        });
        if let Some(scroll_id) = active.scroll_id {
            ctx.data_mut(|data| data.remove::<egui::scroll_area::State>(scroll_id));
        }
    }

    fn id(&self) -> Id {
        Id::unique(("quick-view-page", self.generation))
    }

    pub fn button_focused(&self, ctx: &egui::Context) -> bool {
        self.active.as_ref().is_some_and(|active| {
            ctx.memory(|memory| {
                memory
                    .focused()
                    .is_some_and(|id| active.buttons.contains(&id))
            })
        })
    }

    pub fn keyboard(&mut self, ctx: &egui::Context) {
        if !ctx.memory(|memory| memory.has_focus(self.id())) {
            return;
        }
        let Some(active) = &mut self.active else {
            return;
        };
        let pressed = |key| ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key));
        if crate::consume_exact_key(ctx, egui::Modifiers::NONE, InputKey::PageUp) {
            active.change_page(-1);
        }
        if crate::consume_exact_key(ctx, egui::Modifiers::NONE, InputKey::PageDown) {
            active.change_page(1);
        }
        if pressed(InputKey::Minus) {
            active.change_zoom(-1);
        }
        if pressed(InputKey::Plus) || pressed(InputKey::Equals) {
            active.change_zoom(1);
        }
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        key: &Key,
        provider: &Arc<plugins::Provider>,
        first: &PageImage,
    ) {
        let id = self.id();
        let active = self.active.get_or_insert_with(|| Active::new(first.info));
        ui.horizontal_wrapped(|ui| {
            let previous = ui.add_enabled(
                active.requested_page > 1,
                egui::Button::new("Previous page"),
            );
            if previous.clicked() {
                active.change_page(-1);
            }
            let current = active
                .rendered
                .as_ref()
                .map_or(first.info.number, |(image, _)| image.info.number);
            ui.label(format!("Page {current} of {}", active.count));
            let next = ui.add_enabled(
                active.requested_page < active.count,
                egui::Button::new("Next page"),
            );
            if next.clicked() {
                active.change_page(1);
            }
            let zoom_out = ui.add_enabled(active.requested_zoom > 0, egui::Button::new("Zoom out"));
            if zoom_out.clicked() {
                active.change_zoom(-1);
            }
            let zoom = ZOOMS[active.requested_zoom];
            let reset_zoom = ui
                .button(format!("{}%", (100. * zoom) as u32))
                .on_hover_text("Fit page");
            if reset_zoom.clicked() {
                active.change_zoom(FIT as isize - active.requested_zoom as isize);
            }
            let zoom_in = ui.add_enabled(
                active.requested_zoom + 1 < ZOOMS.len(),
                egui::Button::new("Zoom in"),
            );
            if zoom_in.clicked() {
                active.change_zoom(1);
            }
            active.buttons = [previous.id, next.id, zoom_out.id, reset_zoom.id, zoom_in.id];
        });
        let bounds = (ui.available_size() - vec2(4., 10.)).max(Vec2::splat(1.));
        let ctx = ui.ctx();
        if active.interacting {
            let dpi = ctx.pixels_per_point();
            let limit = ctx.input(|input| input.max_texture_side.min(2048)) as u32;
            let bucket = |points: f32| {
                ((points * ZOOMS[active.requested_zoom] * dpi / 64.).ceil() as u32)
                    .saturating_mul(64)
                    .clamp(1, limit.max(1))
            };
            let target = Target {
                page: active.requested_page,
                zoom: active.requested_zoom,
                pixels: (bucket(bounds.x), bucket(bounds.y)),
                scale_milli: (dpi * 1000.).round() as u32,
            };
            let worker = self.worker.get_or_insert_with(|| {
                let ctx = ctx.clone();
                Worker::with_worker_state(1, 1, Arc::new(move || ctx.request_repaint()), || None)
            });
            if active.target != Some(target) {
                active.sequence = active.sequence.wrapping_add(1);
                active.target = Some(target);
                active.notice = None;
                let (generation, sequence) = (self.generation, active.sequence);
                let key = key.clone();
                let provider = provider.clone();
                active.pending = worker.submit_with_state((), move |session, cancel| {
                    let result = render_page(session, generation, &provider, &key, target, cancel);
                    Some(Response {
                        generation,
                        sequence,
                        result,
                    })
                });
            }
            if let Some(response) = worker
                .drain()
                .into_iter()
                .find_map(|(_, response)| response)
            {
                active.accept(ctx, key, self.generation, response);
                ctx.request_repaint();
            }
        }
        if active.pending {
            ui.label("Rendering page…");
        }
        if let Some(notice) = &active.notice {
            ui.label(notice);
        }
        let (image, zoom) = active
            .rendered
            .as_ref()
            .map_or((first, FIT), |(image, zoom)| (image, *zoom));
        let size =
            image.size * (bounds.x / image.size.x).min(bounds.y / image.size.y) * ZOOMS[zoom];
        let focused = ui.memory(|memory| memory.has_focus(id));
        let scroll = egui::ScrollArea::both()
            .id_salt(id.with(image.info.number))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    let (_, rect) = ui.allocate_space(size);
                    let response = ui.interact(rect, id, egui::Sense::click());
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::Role::Image,
                            true,
                            format!("Page {} of {}", image.info.number, image.info.count),
                        )
                    });
                    if response.clicked() {
                        response.request_focus();
                    }
                    ui.painter().image(
                        image.texture.id(),
                        rect,
                        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                        egui::Color32::WHITE,
                    );
                    if focused {
                        ui.painter().rect_stroke(
                            rect,
                            0.,
                            ui.visuals().selection.stroke,
                            egui::StrokeKind::Inside,
                        );
                    }
                });
            });
        // Keep only the displayed page's offset and kinetic scrolling state.
        if let Some(old_id) = active
            .scroll_id
            .replace(scroll.id)
            .filter(|id| *id != scroll.id)
        {
            ui.data_mut(|data| data.remove::<egui::scroll_area::State>(old_id));
        }
    }
}

fn render_page(
    session: &mut Option<(u64, ViewerSession)>,
    generation: u64,
    provider: &plugins::Provider,
    key: &Key,
    target: Target,
    cancel: &Cancellation,
) -> Result<Snapshot, String> {
    if session
        .as_ref()
        .is_some_and(|(owner, _)| *owner != generation)
    {
        *session = None;
    }
    let cancelled = || cancel.cancelled();
    let request = plugins::request(
        key,
        target.pixels,
        target.scale_milli,
        plugins::FOREGROUND_BYTES,
        &cancelled,
    );
    // Open lazily. A promoted first page never reaches this worker.
    let (_, session) = match session {
        Some(existing) => existing,
        empty => empty.insert((generation, open_page(provider, &request)?)),
    };
    session
        .step(
            &request,
            ViewerEvent::Action {
                id: SHOW_PAGE,
                value: i64::from(target.page),
            },
        )
        .map_err(|error| plugins::preview_notice(error, false))
}

fn open_page(
    provider: &plugins::Provider,
    request: &PreviewRequest<'_>,
) -> Result<ViewerSession, String> {
    let viewer = provider
        .native
        .as_ref()
        .and_then(|native| native.get())
        .and_then(|loaded| loaded.as_ref().ok())
        .ok_or_else(|| "The paged viewer is unavailable.".to_string())?;
    viewer
        .open(request)
        .map_err(|error| plugins::preview_notice(error, false))
}

#[cfg(test)]
impl Pages {
    pub(super) fn has_worker(&self) -> bool {
        self.worker.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::previews::Revision;

    fn key_event(key: InputKey, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn fake_provider() -> Arc<plugins::Provider> {
        Arc::new(plugins::Provider {
            native: None,
            identity: None,
            nearby: Box::new(|| false),
            decode: Box::new(|_, _, _| unreachable!("the tests supply their own page")),
        })
    }

    fn test_page(ctx: &egui::Context) -> (Key, PageImage) {
        let key = Key {
            path: "book.pdf".into(),
            revision: Revision::Local(None, 0),
            pixels: 720,
            plugin_generation: Some(1),
            plugin_refresh: 0,
        };
        let image = PageImage::new(
            ctx,
            &key,
            [1, 1],
            &[255; 4],
            PageInfo {
                number: 1,
                count: 4,
            },
        );
        (key, image)
    }

    #[test]
    fn focused_page_buttons_activate_without_file_shortcuts() {
        use crate::{
            Action, App, Command, Side,
            tests::{TestDesktop, settle},
        };

        let files = tempfile::tempdir().unwrap();
        std::fs::write(files.path().join("book.pdf"), []).unwrap();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let creation = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(
            &creation,
            Box::new(TestDesktop::default()),
            files.path().into(),
            [files.path().into(), files.path().into()],
            true,
        );
        settle(&mut app);
        app.interface.quick = Some(Side::Left);
        let (key, image) = test_page(&ctx);
        let provider = fake_provider();
        let draw = |app: &mut App, events| {
            let mut actions = Vec::new();
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.keyboard(&ctx, &mut actions);
                    app.previews.pages.show(ui, &key, &provider, &image);
                },
            );
            output.textures_delta.clear();
            (actions, output)
        };
        let (_, output) = draw(&mut app, vec![]);
        let target = output
            .platform_output
            .accesskit_update
            .unwrap()
            .nodes
            .into_iter()
            .find_map(|(id, node)| (node.label() == Some("Zoom in")).then_some(id))
            .expect("the zoom button must be keyboard accessible");
        let focus = egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Focus,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: target,
            data: None,
        });
        draw(&mut app, vec![focus]);
        assert_eq!(
            ctx.memory(|mem| mem.focused().unwrap().accesskit_id()),
            target
        );
        for (key, zoom) in [(InputKey::Enter, FIT + 1), (InputKey::Space, FIT + 2)] {
            let (actions, _) = draw(&mut app, vec![key_event(key, egui::Modifiers::NONE)]);
            assert!(
                actions.is_empty(),
                "{key:?} on a PDF button must not issue file actions"
            );
            assert_eq!(
                app.previews.pages.active.as_ref().unwrap().requested_zoom,
                zoom
            );
        }

        ctx.memory_mut(|memory| {
            if let Some(id) = memory.focused() {
                memory.surrender_focus(id);
            }
        });
        let (actions, _) = draw(
            &mut app,
            vec![key_event(InputKey::Enter, egui::Modifiers::NONE)],
        );
        assert!(matches!(
            actions.as_slice(),
            [Action::Open(Side::Left, _, false)]
        ));
        let (actions, _) = draw(
            &mut app,
            vec![key_event(InputKey::Space, egui::Modifiers::NONE)],
        );
        assert!(matches!(
            actions.as_slice(),
            [Action::Command(Command::Select(
                Side::Left,
                _,
                deshcmd_engine::Select::Toggle
            ))]
        ));
    }

    #[test]
    fn shifted_page_keys_remain_available_for_file_selection() {
        let ctx = egui::Context::default();
        for key in [InputKey::PageUp, InputKey::PageDown] {
            let mut pages = Pages {
                active: Some(Active::new(PageInfo {
                    number: 2,
                    count: 3,
                })),
                ..Default::default()
            };
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events: vec![
                        key_event(key, egui::Modifiers::SHIFT),
                        key_event(InputKey::Plus, egui::Modifiers::SHIFT),
                    ],
                    ..Default::default()
                },
                |ui| {
                    let (_, rect) = ui.allocate_space(vec2(20., 20.));
                    ui.interact(rect, pages.id(), egui::Sense::click());
                    ctx.memory_mut(|memory| memory.request_focus(pages.id()));
                    pages.keyboard(&ctx);
                    assert!(ctx.input(|input| input.key_pressed(key)));
                    let active = pages.active.as_ref().unwrap();
                    assert_eq!(active.requested_page, 2);
                    assert_eq!(active.requested_zoom, FIT + 1);
                },
            );
            output.textures_delta.clear();
        }
    }

    #[test]
    fn page_scroll_state_is_released_on_page_and_preview_changes() {
        let ctx = egui::Context::default();
        let (key, first) = test_page(&ctx);
        let provider = fake_provider();
        let mut pages = Pages::default();
        let draw = |pages: &mut Pages| {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                pages.show(ui, &key, &provider, &first);
            });
            output.textures_delta.clear();
            ctx.data(|data| data.count::<egui::scroll_area::State>())
        };
        assert_eq!(draw(&mut pages), 1);
        let mut second = first.clone();
        second.info.number = 2;
        pages.active.as_mut().unwrap().rendered = Some((second, FIT));
        assert_eq!(
            draw(&mut pages),
            1,
            "obsolete page scroll state was retained"
        );
        pages.clear(&ctx);
        assert_eq!(ctx.data(|data| data.count::<egui::scroll_area::State>()), 0);
        assert_eq!(draw(&mut pages), 1);
    }

    #[test]
    fn drops_late_page_responses_after_resize_and_navigation() {
        let ctx = egui::Context::default();
        let key = Key {
            path: "book.pdf".into(),
            revision: Revision::Local(None, 0),
            pixels: 720,
            plugin_generation: Some(1),
            plugin_refresh: 0,
        };
        let mut active = Active::new(PageInfo {
            number: 1,
            count: 4,
        });
        active.change_page(1);
        active.change_zoom(1);
        active.target = Some(Target {
            page: 2,
            zoom: FIT + 1,
            pixels: (2, 2),
            scale_milli: 1000,
        });
        active.sequence = 3;
        active.pending = true;
        let response = |generation, sequence| Response {
            generation,
            sequence,
            result: Ok(Snapshot::Surface {
                width: 2,
                height: 2,
                stride: 8,
                rgba: vec![255; 16],
                page: Some(PageInfo {
                    number: 2,
                    count: 4,
                }),
            }),
        };
        active.accept(&ctx, &key, 2, response(2, 2));
        active.accept(&ctx, &key, 2, response(1, 3));
        assert!(active.pending);
        assert!(active.rendered.is_none());
        active.accept(&ctx, &key, 2, response(2, 3));
        let (rendered, zoom) = active.rendered.as_ref().unwrap();
        assert_eq!(rendered.info.number, 2);
        assert_eq!(*zoom, FIT + 1);
        assert!(!active.pending);
    }

    #[test]
    #[ignore = "requires the standalone PDF plugin release build"]
    fn quick_view_native_pdf_handles_paging_zoom_resize_and_close() {
        use crate::{
            App, Command, Side,
            tests::{TestDesktop, frame_contains, settle},
        };
        use eframe::App as _;
        use std::{
            collections::HashMap,
            fs,
            path::PathBuf,
            time::{Duration, Instant},
        };

        let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../viewer-plugins/pdf");
        let library = format!(
            "{}deshcmd_pdf{}",
            std::env::consts::DLL_PREFIX,
            std::env::consts::DLL_SUFFIX,
        );
        let temp = tempfile::tempdir().unwrap();
        let package = temp.path().join("dev.deshhub.deshcmd.pdf");
        let files = temp.path().join("files");
        fs::create_dir(&package).unwrap();
        fs::create_dir(&files).unwrap();
        fs::copy(source.join("plugin.json"), package.join("plugin.json")).unwrap();
        fs::copy(
            source.join("target/release").join(&library),
            package.join(library),
        )
        .unwrap();
        let pdf = files.join("Café.PDF");
        fs::copy(source.join("sample.pdf"), &pdf).unwrap();
        let note = files.join("note.txt");
        fs::write(&note, "Text after leaving PDF").unwrap();
        let catalog = deshcmd_viewer_host::Catalog::scan(&[temp.path().into()]);
        let registry = catalog.registry(|_| true);
        // SAFETY: This opt-in test loads the package built from the sibling PDF project.
        let provider =
            unsafe { plugins::Provider::native(registry.resolve(&pdf, None).unwrap().clone()) };
        let ctx = egui::Context::default();
        let creation = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(
            &creation,
            Box::new(TestDesktop::default()),
            files.clone(),
            [files.clone(), files],
            true,
        );
        settle(&mut app);
        app.previews
            .set_providers(HashMap::from([("pdf".into(), Arc::new(provider))]));
        let select = |app: &mut App, path| {
            app.engine.dispatch(Command::Select(
                Side::Left,
                path,
                deshcmd_engine::Select::Focus,
            ));
        };
        select(&mut app, pdf.clone());
        let mut frame = eframe::Frame::_new_kittest();
        let mut draw = |app: &mut App, size, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    events,
                    ..Default::default()
                },
                |ui| app.ui(ui, &mut frame),
            );
            output.textures_delta.clear();
            output
        };
        let size = vec2(1280., 800.);
        let press = |key| {
            vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]
        };
        draw(&mut app, size, press(InputKey::F3));
        let wait = |draw: &mut dyn FnMut(&mut App, Vec2, Vec<egui::Event>) -> egui::FullOutput,
                    app: &mut App,
                    size,
                    ready: &dyn Fn(&App, &egui::FullOutput) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let output = draw(app, size, vec![]);
                if ready(app, &output) {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "PDF Quick View did not reach expected state"
                );
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        wait(&mut draw, &mut app, size, &|_, output| {
            frame_contains(&output.shapes, "Page 1 of 2")
        });
        assert!(!app.previews.pages.has_worker());
        let id = app.previews.pages.id();
        ctx.memory_mut(|memory| memory.request_focus(id));
        draw(&mut app, size, press(InputKey::PageDown));
        wait(&mut draw, &mut app, size, &|_, output| {
            frame_contains(&output.shapes, "Page 2 of 2")
        });
        let fitted = rendered_size(&app);
        draw(&mut app, size, press(InputKey::Plus));
        wait(&mut draw, &mut app, size, &|app, _| {
            rendered_size(app).x > fitted.x
        });
        let zoomed = rendered_size(&app);
        wait(&mut draw, &mut app, vec2(900., 550.), &|app, _| {
            rendered_size(app).x < zoomed.x
        });
        select(&mut app, note);
        draw(&mut app, size, vec![]);
        assert!(app.previews.pages.active.is_none());
        select(&mut app, pdf);
        let output = draw(&mut app, size, vec![]);
        assert!(frame_contains(&output.shapes, "Page 1 of 2"));
        draw(&mut app, size, press(InputKey::F3));
        assert!(app.interface.quick.is_none());
        assert!(app.previews.pages.active.is_none());
    }

    fn rendered_size(app: &crate::App) -> Vec2 {
        app.previews
            .pages
            .active
            .as_ref()
            .unwrap()
            .rendered
            .as_ref()
            .unwrap()
            .0
            .size
    }
}
