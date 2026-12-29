//! Plugin-defined toolbars and worker-owned interactive snapshots.
use super::{Audio, Key, audio::Clip, plugins};
use deshcmd_engine::read_pool::ReadPool;
use deshcmd_viewer_host::native::{
    AudioInfo, Block, Control, DocumentStyle, Interaction, Snapshot, ViewerEvent, ViewerSession,
    abi,
};
use eframe::egui::{self, Id, Key as Input, TextureHandle, Ui, Vec2, vec2};
use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant},
};

pub(crate) struct Frame {
    interaction: Interaction,
    content: Content,
}

enum Content {
    Document(Vec<Block>, Option<Box<DocumentStyle>>),
    Image(TextureHandle, Vec2),
    Media(AudioInfo, Option<Clip>, Vec<abi::ControlValue>),
}

impl Frame {
    #[cfg(all(test, feature = "perf"))]
    pub(super) fn texture(&self) -> Option<&TextureHandle> {
        match &self.content {
            Content::Image(texture, _) => Some(texture),
            _ => None,
        }
    }

    pub(super) fn new(
        ctx: &egui::Context,
        key: &Key,
        interaction: Interaction,
        content: Snapshot,
    ) -> Option<Arc<Self>> {
        let content = match content {
            Snapshot::Document(blocks) => Content::Document(blocks, None),
            Snapshot::StyledDocument { blocks, style } => Content::Document(blocks, Some(style)),
            Snapshot::Surface {
                width,
                height,
                rgba,
                ..
            } => {
                let size = [width as usize, height as usize];
                let texture = ctx.load_texture(
                    crate::path_label(&key.path),
                    egui::ColorImage::from_rgba_unmultiplied(size, &rgba),
                    egui::TextureOptions::LINEAR,
                );
                Content::Image(texture, vec2(width as f32, height as f32))
            }
            Snapshot::Audio(info) => Content::Media(info, None, settings(&interaction)),
            Snapshot::Video(video) => {
                let size = [video.image.width, video.image.height];
                let poster = ctx.load_texture(
                    crate::path_label(&key.path),
                    egui::ColorImage::from_rgba_unmultiplied(
                        size.map(|value| value as usize),
                        &video.image.rgba,
                    ),
                    egui::TextureOptions::LINEAR,
                );
                let info = AudioInfo {
                    rate: abi::VIDEO_RATE,
                    frames: video.duration,
                    title: String::new(),
                };
                let clip = Clip {
                    poster,
                    size,
                    duration: video.duration,
                    has_audio: video.has_audio,
                };
                Content::Media(info, Some(clip), settings(&interaction))
            }
            _ => return None,
        };
        Some(Arc::new(Self {
            interaction,
            content,
        }))
    }
}

fn settings(interaction: &Interaction) -> Vec<abi::ControlValue> {
    interaction
        .controls
        .iter()
        .filter(|item| matches!(item.kind, abi::SLIDER | abi::TOGGLE))
        .map(|item| abi::ControlValue {
            action: item.action,
            value: item.value,
        })
        .collect()
}

type Worker = ReadPool<(), Result<Snapshot, String>, Option<(u64, ViewerSession)>>;

#[derive(Default)]
pub(super) struct Interactive {
    generation: u64,
    worker: Option<Worker>,
    active: Option<Active>,
}

#[derive(Clone, Copy, PartialEq)]
struct Viewport {
    pixels: (u32, u32),
    scale: u32,
}

struct Active {
    frame: Arc<Frame>,
    toolbar: Toolbar,
    viewport: Option<Viewport>,
    pending: bool,
    queue: VecDeque<ViewerEvent>,
    tick: Option<Instant>,
    notice: Option<String>,
    scroll: Option<Id>,
    text: Option<Id>,
}

impl Active {
    fn new(frame: Arc<Frame>) -> Self {
        Self {
            tick: deadline(&frame.interaction),
            frame,
            toolbar: Toolbar::default(),
            viewport: None,
            pending: false,
            queue: VecDeque::new(),
            notice: None,
            scroll: None,
            text: None,
        }
    }

    fn enqueue(&mut self, event: ViewerEvent) {
        use ViewerEvent::*;
        self.tick = None;
        // Never replace a stateful click, or cancel a partially applied step.
        if let Some(last) = self.queue.back_mut() {
            match (*last, event) {
                (Resize, Resize)
                | (
                    Pointer {
                        kind: abi::POINTER_DRAG,
                        ..
                    },
                    Pointer {
                        kind: abi::POINTER_DRAG,
                        ..
                    },
                ) => {
                    *last = event;
                    return;
                }
                (Action { id, .. }, Action { id: next, .. })
                    if id == next
                        && self
                            .frame
                            .interaction
                            .controls
                            .iter()
                            .any(|c| c.action == id && c.kind == abi::SLIDER) =>
                {
                    *last = event;
                    return;
                }
                (Scroll(previous), Scroll(next)) => {
                    *last = Scroll(previous.saturating_add(next));
                    return;
                }
                _ => {}
            }
        }
        if self.queue.len() < 32 {
            self.queue.push_back(event);
        } else {
            self.notice = Some("Viewer is busy. Try the action again.".into());
        }
    }

    fn accept(&mut self, ctx: &egui::Context, key: &Key, result: Result<Snapshot, String>) {
        self.pending = false;
        let next = result.and_then(|snapshot| {
            if let Snapshot::Interactive {
                interaction,
                content,
            } = snapshot
                && let Some(frame) = Frame::new(ctx, key, interaction, *content)
            {
                Ok(frame)
            } else {
                Err("The viewer returned an incomplete interaction.".into())
            }
        });
        match next {
            Ok(frame) => {
                self.notice = None;
                self.tick = deadline(&frame.interaction);
                self.frame = frame;
            }
            Err(message) => {
                self.queue.clear();
                self.notice = Some(message);
                self.tick = None;
            }
        }
    }
}

fn deadline(ui: &Interaction) -> Option<Instant> {
    (ui.tick_ms != 0).then(|| Instant::now() + Duration::from_millis(ui.tick_ms.into()))
}

impl Interactive {
    pub fn id(&self) -> Id {
        Id::unique(("plugin-interaction", self.generation))
    }

    pub fn clear(&mut self, ctx: &egui::Context) {
        let Some(active) = self.active.take() else {
            return;
        };
        let id = self.id();
        self.generation = self.generation.wrapping_add(1);
        if let Some(worker) = &self.worker {
            worker.submit_with_state((), |session, _| {
                *session = None;
                Err(String::new())
            });
        }
        ctx.memory_mut(|memory| {
            memory.surrender_focus(id);
            for (widget, _) in active.toolbar.widgets {
                memory.surrender_focus(widget);
            }
            if let Some(text) = active.text {
                memory.surrender_focus(text);
            }
        });
        if let Some(scroll) = active.scroll {
            ctx.data_mut(|data| data.remove::<egui::scroll_area::State>(scroll));
        }
    }

    pub fn focused(&self, ctx: &egui::Context, slider_only: bool) -> bool {
        self.active.as_ref().is_some_and(|active| {
            ctx.memory(|memory| {
                active
                    .toolbar
                    .widgets
                    .iter()
                    .any(|&(id, slider)| (!slider_only || slider) && memory.has_focus(id))
            })
        })
    }

    pub fn keyboard(&mut self, ctx: &egui::Context) {
        let id = self.id();
        let Some(active) = &mut self.active else {
            return;
        };
        if !ctx.memory(|m| m.has_focus(id) || active.text.is_some_and(|text| m.has_focus(text))) {
            return;
        }
        let frame = active.frame.clone();
        let mut menu_enabled = true;
        for control in &frame.interaction.controls {
            match control.kind {
                abi::MENU => menu_enabled = control.enabled,
                abi::END_MENU => menu_enabled = true,
                _ => {}
            }
            if !menu_enabled || !control.enabled {
                continue;
            }
            let key = match control.shortcut {
                abi::KEY_PAGE_UP => Input::PageUp,
                abi::KEY_PAGE_DOWN => Input::PageDown,
                abi::KEY_MINUS => Input::Minus,
                abi::KEY_PLUS => Input::Plus,
                abi::KEY_SPACE => Input::Space,
                abi::KEY_LEFT => Input::ArrowLeft,
                abi::KEY_RIGHT => Input::ArrowRight,
                abi::KEY_UP => Input::ArrowUp,
                abi::KEY_DOWN => Input::ArrowDown,
                _ => continue,
            };
            if crate::consume_exact_key(ctx, egui::Modifiers::NONE, key)
                || key == Input::Plus
                    && (crate::consume_exact_key(ctx, egui::Modifiers::NONE, Input::Equals)
                        || crate::consume_exact_key(ctx, egui::Modifiers::SHIFT, Input::Plus))
            {
                ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
                active.enqueue(ViewerEvent::Action {
                    id: control.action,
                    value: 1,
                });
            }
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        key: &Key,
        provider: &Arc<plugins::Provider>,
        first: Arc<Frame>,
        audio: &mut Audio,
    ) -> Option<Id> {
        let id = self.id();
        let active = self.active.get_or_insert_with(|| Active::new(first));
        if active.pending
            && let Some((_, result)) = self.worker.as_ref()?.drain().pop()
        {
            active.accept(ui.ctx(), key, result);
        }
        let frame = active.frame.clone();
        let toolbar = &mut active.toolbar;
        toolbar.widgets.clear();
        let mut action = None;
        ui.push_id(id, |ui| {
            if let Content::Media(info, clip, values) = &frame.content {
                audio.show_with(
                    ui,
                    key,
                    provider,
                    (info, clip.as_ref()),
                    values,
                    |ui, service| {
                        action = toolbar.show(ui, &frame.interaction.controls, service);
                    },
                );
            } else {
                audio.clear(ui.ctx());
                action = toolbar.show(ui, &frame.interaction.controls, &mut |_, _, _| {});
            }
        });
        if let Some(event) = action {
            active.enqueue(event);
        }
        if let Some(message) = &active.notice {
            ui.label(message);
        }
        let bounds = (ui.available_size() - vec2(4., 10.)).max(Vec2::splat(1.));
        let dpi = ui.ctx().pixels_per_point();
        let zoom = frame.interaction.zoom_milli as f32 / 1000.;
        let limit = ui.input(|input| input.max_texture_side.clamp(1, 2048)) as u32;
        let pixels = |points: f32| ((points * dpi * zoom).ceil() as u32).clamp(1, limit);
        let viewport = Viewport {
            pixels: (pixels(bounds.x), pixels(bounds.y)),
            scale: (dpi * 1000.).round() as u32,
        };
        let previous = active.viewport.replace(viewport);
        if previous.is_some_and(|old| old != viewport)
            && frame.interaction.flags & abi::ON_RESIZE != 0
        {
            active.enqueue(ViewerEvent::Resize);
        }
        active.text = None;
        match &frame.content {
            Content::Document(blocks, style) => {
                let scroll = egui::ScrollArea::vertical()
                    .id_salt(id)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        crate::text_preview::show_document(
                            ui,
                            id.with("document"),
                            blocks,
                            &[],
                            false,
                            style.as_deref().unwrap_or(&Default::default()),
                        )
                        .0
                    });
                active.scroll = Some(scroll.id);
                active.text = Some(scroll.inner);
            }
            Content::Image(texture, size) => {
                let size = *size * (bounds.x / size.x).min(bounds.y / size.y) * zoom;
                let flags = frame.interaction.flags;
                let mut source = egui::scroll_area::ScrollSource {
                    mouse_wheel: flags & abi::ON_SCROLL == 0,
                    ..Default::default()
                };
                if flags & abi::ON_POINTER != 0 {
                    source.drag = egui::scroll_area::ScrollSource::NONE.drag;
                }
                let scroll = egui::ScrollArea::both()
                    .id_salt(id)
                    .scroll_source(source)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            if let Some(event) = canvas(ui, id, texture, size, flags) {
                                active.enqueue(event);
                            }
                        });
                    });
                active.scroll = Some(scroll.id);
            }
            Content::Media(..) => {}
        }
        if !active.pending {
            if let Some(at) = active.tick {
                let delay = at.saturating_duration_since(Instant::now());
                if delay.is_zero() && active.queue.is_empty() {
                    active.enqueue(ViewerEvent::UiTick);
                } else {
                    ui.ctx().request_repaint_after(delay);
                }
            }
            if let Some(event) = active.queue.pop_front() {
                let worker = self.worker.get_or_insert_with(|| {
                    let ctx = ui.ctx().clone();
                    Worker::with_worker_state(1, 1, Arc::new(move || ctx.request_repaint()), || {
                        None
                    })
                });
                let generation = self.generation;
                let provider = provider.clone();
                let key = key.clone();
                active.pending = worker.submit_with_state((), move |session, cancel| {
                    if session
                        .as_ref()
                        .is_some_and(|(owner, _)| *owner != generation)
                    {
                        *session = None;
                    }
                    let cancelled = || cancel.cancelled();
                    let request = plugins::request(
                        &key,
                        viewport.pixels,
                        viewport.scale,
                        plugins::FOREGROUND_BYTES,
                        &cancelled,
                    );
                    let (_, viewer) = match session {
                        Some(existing) => existing,
                        empty => empty.insert((generation, provider.open(&request)?)),
                    };
                    viewer
                        .step(&request, event)
                        .map_err(|error| plugins::preview_notice(error, false))
                });
            }
        }
        active.text
    }
}

fn canvas(
    ui: &mut Ui,
    id: Id,
    texture: &TextureHandle,
    size: Vec2,
    flags: u32,
) -> Option<ViewerEvent> {
    let (_, rect) = ui.allocate_space(size);
    let pointer = flags & abi::ON_POINTER != 0;
    let response = ui.interact(
        rect,
        id,
        if pointer {
            egui::Sense::click_and_drag()
        } else {
            egui::Sense::click()
        },
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Viewer surface"));
    ui.painter().image(
        texture.id(),
        rect,
        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
        egui::Color32::WHITE,
    );
    if response.clicked() || response.drag_started() {
        response.request_focus();
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            0.,
            ui.visuals().selection.stroke,
            egui::StrokeKind::Inside,
        );
    }
    if pointer && let Some(pos) = response.interact_pointer_pos() {
        let kind = if response.clicked() {
            Some(abi::POINTER_CLICK)
        } else if response.drag_stopped() {
            Some(abi::POINTER_RELEASE)
        } else if response.dragged()
            && (response.drag_started() || response.drag_delta() != Vec2::ZERO)
        {
            Some(abi::POINTER_DRAG)
        } else {
            None
        };
        if let Some(kind) = kind {
            let point = (pos - rect.min) / size * texture.size_vec2();
            let [width, height] = texture.size();
            return Some(ViewerEvent::Pointer {
                kind,
                x: (point.x as u32).min(width as u32 - 1),
                y: (point.y as u32).min(height as u32 - 1),
            });
        }
    }
    if flags & abi::ON_SCROLL != 0 && response.hovered() {
        let delta = ui.input(|input| input.smooth_scroll_delta.y.round() as i64);
        if delta != 0 {
            return Some(ViewerEvent::Scroll(delta));
        }
    }
    None
}

#[derive(Default)]
struct Toolbar {
    widgets: Vec<(Id, bool)>,
    drag: Option<(u64, i64)>,
}

impl Toolbar {
    fn show(
        &mut self,
        ui: &mut Ui,
        items: &[Control],
        service: &mut dyn FnMut(&mut Ui, u32, &str),
    ) -> Option<ViewerEvent> {
        self.drag = self.drag.filter(|(id, _)| {
            items
                .iter()
                .any(|item| item.action == *id && item.enabled && item.kind == abi::SLIDER)
        });
        let mut event = None;
        for row in items
            .split(|item| item.kind == abi::ROW)
            .filter(|row| !row.is_empty())
        {
            ui.horizontal_wrapped(|ui| {
                let mut iter = row.iter();
                while let Some(item) = iter.next() {
                    match item.kind {
                        abi::LABEL => {
                            ui.label(&item.label);
                        }
                        abi::MENU => {
                            let entries: Vec<_> = iter
                                .by_ref()
                                .take_while(|c| c.kind != abi::END_MENU)
                                .collect();
                            ui.add_enabled_ui(item.enabled, |ui| {
                                let menu = ui.menu_button(&item.label, |ui| {
                                    for entry in entries {
                                        if let Some(click) = self.widget(ui, entry) {
                                            event = Some(click);
                                            ui.close();
                                        }
                                    }
                                });
                                self.widgets.push((menu.response.id, false));
                            });
                        }
                        abi::TRANSPORT | abi::TIMELINE | abi::GAIN | abi::CLOCK => {
                            ui.add_enabled_ui(item.enabled, |ui| {
                                service(ui, item.kind, &item.label)
                            });
                        }
                        _ => {
                            if let Some(action) = self.widget(ui, item) {
                                event = Some(action);
                            }
                        }
                    }
                }
            });
        }
        event
    }

    fn widget(&mut self, ui: &mut Ui, item: &Control) -> Option<ViewerEvent> {
        let action = |value| ViewerEvent::Action {
            id: item.action,
            value,
        };
        let mut value = self
            .drag
            .filter(|(id, _)| *id == item.action)
            .map_or(item.value, |(_, value)| value);
        let mut checked = value != 0;
        let response = ui
            .push_id(item.action, |ui| match item.kind {
                abi::TOGGLE => {
                    ui.add_enabled(item.enabled, egui::Checkbox::new(&mut checked, &item.label))
                }
                abi::SLIDER => ui.add_enabled(
                    item.enabled,
                    egui::Slider::new(&mut value, item.min..=item.max)
                        .text(&item.label)
                        .show_value(false),
                ),
                _ => ui.add_enabled(item.enabled, egui::Button::new(&item.label)),
            })
            .inner;
        self.widgets.push((response.id, item.kind == abi::SLIDER));
        if !item.enabled {
            return None;
        }
        match item.kind {
            abi::BUTTON if response.clicked() => Some(action(1)),
            abi::TOGGLE if response.changed() => Some(action(i64::from(checked))),
            abi::SLIDER if response.dragged() => {
                self.drag = Some((item.action, value));
                None
            }
            abi::SLIDER if response.drag_stopped() || response.changed() => {
                self.drag = None;
                Some(action(value))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
impl Interactive {
    pub(super) fn image_size(&self) -> Option<Vec2> {
        match &self.active.as_ref()?.frame.content {
            Content::Image(_, size) => Some(*size),
            _ => None,
        }
    }

    pub(super) fn has_worker(&self) -> bool {
        self.worker.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        App, Command, Side,
        tests::{TestDesktop, frame_contains, settle},
    };
    use eframe::App as _;
    use std::{collections::HashMap, fs, path::Path, process::Command as Process};

    #[test]
    fn canvas_maps_clicks_to_source_pixels_only_when_subscribed() {
        let ctx = egui::Context::default();
        let texture = ctx.load_texture(
            "canvas",
            egui::ColorImage::filled([100, 50], egui::Color32::BLACK),
            Default::default(),
        );
        let id = Id::unique("canvas");
        let draw = |events, flags| {
            let mut event = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    event = canvas(ui, id, &texture, vec2(400., 200.), flags);
                },
            );
            output.textures_delta.clear();
            event
        };
        for flags in [abi::ON_POINTER, 0] {
            draw(vec![], flags);
            let pos = ctx.read_response(id).unwrap().rect.min + vec2(81., 121.);
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            draw(vec![egui::Event::PointerMoved(pos), button(true)], flags);
            let event = draw(vec![button(false)], flags);
            assert_eq!(
                event,
                (flags != 0).then_some(ViewerEvent::Pointer {
                    kind: abi::POINTER_CLICK,
                    x: 20,
                    y: 30,
                })
            );
        }
    }

    #[test]
    fn installs_independent_viewer_after_host_build_and_routes_f3_actions() {
        // Build from outside the workspace after this host test binary is running.
        let root = tempfile::tempdir().unwrap();
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/examples/interactive-viewer");
        let target = deshcmd_viewer_host::TARGET;
        let build = Process::new(env!("CARGO"))
            .current_dir(&source)
            .args([
                "build",
                "--locked",
                "--offline",
                "--target",
                target,
                "--target-dir",
            ])
            .arg(root.path().join("build"))
            .output()
            .unwrap();
        assert!(
            build.status.success(),
            "{}",
            String::from_utf8_lossy(&build.stderr)
        );

        let files = root.path().join("files");
        let plugins = root.path().join("plugins");
        fs::create_dir(&files).unwrap();
        let path = files.join("Test.QVPLOT");
        fs::copy(source.join("sample.qvplot"), &path).unwrap();
        let other = files.join("other.txt");
        fs::write(&other, "After navigation").unwrap();
        let ctx = egui::Context::default();
        let mut app = App::new(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            Box::new(TestDesktop::default()),
            files.clone(),
            [files.clone(), files],
            true,
        );
        settle(&mut app);
        let package = plugins.join("dev.deshhub.deshcmd.byteplot");
        fs::create_dir_all(&package).unwrap();
        let library = format!(
            "{}byte_plot{}",
            std::env::consts::DLL_PREFIX,
            std::env::consts::DLL_SUFFIX
        );
        fs::copy(
            root.path()
                .join("build")
                .join(target)
                .join("debug")
                .join(&library),
            package.join(&library),
        )
        .unwrap();
        fs::copy(source.join("plugin.json"), package.join("plugin.json")).unwrap();
        let catalog = deshcmd_viewer_host::Catalog::scan(&[plugins]);
        assert!(catalog.registry(|_| false).resolve(&path, None).is_none());
        let registry = catalog.registry(|_| true);
        let package = registry.resolve(&path, None).unwrap();
        // SAFETY: Only the cdylib built from our example is installed here.
        let provider = unsafe { plugins::Provider::native(package.clone()) };
        app.previews.set_providers(HashMap::from([(
            package.extensions[0].clone(),
            Arc::new(provider),
        )]));
        let select = |app: &mut App, path| {
            app.engine.dispatch(Command::Select(
                Side::Left,
                path,
                deshcmd_engine::Select::Focus,
            ));
        };
        select(&mut app, path.clone());
        let mut frame = eframe::Frame::_new_kittest();
        let mut draw = |app: &mut App, key: Option<Input>| {
            let events = key
                .into_iter()
                .map(|key| egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                })
                .collect();
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(1500., 850.),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| app.ui(ui, &mut frame),
            );
            out.textures_delta.clear();
            out
        };
        let mut wait = |app: &mut App, key, expected: &str| {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut output = draw(app, Some(key));
            while !frame_contains(&output.shapes, expected) {
                assert!(
                    Instant::now() < deadline,
                    "missing {expected}: {:?}",
                    app.previews.focus_notice()
                );
                std::thread::sleep(Duration::from_millis(2));
                output = draw(app, None);
            }
        };
        wait(&mut app, Input::F3, "Byte 41");
        assert!(!app.previews.interactive.has_worker());
        let widget = |app: &App, index: usize| {
            app.previews
                .interactive
                .active
                .as_ref()
                .unwrap()
                .toolbar
                .widgets[index]
                .0
        };
        let next = widget(&app, 1);
        ctx.memory_mut(|memory| memory.request_focus(next));
        wait(&mut app, Input::Space, "Byte 42");
        let id = app.previews.interactive.id();
        ctx.memory_mut(|memory| memory.request_focus(id));
        wait(&mut app, Input::ArrowRight, "Byte 43");
        let toggle = widget(&app, 2);
        ctx.memory_mut(|memory| memory.request_focus(toggle));
        wait(&mut app, Input::Space, "Byte 44");
        let menu = widget(&app, 3);
        ctx.memory_mut(|memory| memory.request_focus(menu));
        wait(&mut app, Input::Enter, "Details");
        let details = widget(&app, 4);
        ctx.memory_mut(|memory| memory.request_focus(details));
        wait(&mut app, Input::Enter, "Counts cover");
        assert!(
            app.previews
                .interactive
                .active
                .as_ref()
                .unwrap()
                .text
                .is_some()
        );
        select(&mut app, other);
        draw(&mut app, None);
        assert!(app.previews.interactive.active.is_none());
        select(&mut app, path);
        let output = draw(&mut app, None);
        assert!(frame_contains(&output.shapes, "Byte 41"));
        draw(&mut app, Some(Input::F3));
        assert!(app.interface.quick.is_none());
        assert!(app.previews.interactive.active.is_none());
    }
}
