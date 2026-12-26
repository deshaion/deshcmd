mod output;
mod video;
pub(super) use video::Clip;

use super::{Key, plugins};
use deshcmd_engine::read_pool::{Cancellation, ReadPool};
use deshcmd_viewer_host::native::{
    AudioInfo, MAX_PCM_FRAMES, SEEK_AUDIO, Snapshot, ViewerEvent, ViewerSession, abi,
};
use eframe::egui::{self, Id};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering::Relaxed},
    },
    time::Duration,
};

const UI_INTERVAL: Duration = Duration::from_millis(100);
const FILL_INTERVAL: Duration = Duration::from_millis(8);

type Worker = ReadPool<(), Result<(), String>, Option<(u64, ViewerSession)>>;

pub(super) struct Audio {
    worker: Option<Worker>,
    generation: u64,
    active: Option<Active>,
    volume: Arc<AtomicU32>,
    video: video::Video,
}

impl Default for Audio {
    fn default() -> Self {
        Self {
            worker: None,
            generation: 0,
            active: None,
            volume: Arc::new(AtomicU32::new(1f32.to_bits())),
            video: video::Video::default(),
        }
    }
}

#[derive(Default)]
struct Active {
    playback: Option<Arc<output::Playback>>,
    position: u64,
    scrubbing: Option<u64>,
    settings: Vec<abi::ControlValue>,
    notice: Option<String>,
    ended: bool,
    started: bool,
    controls: [Option<Id>; 3],
}

impl Audio {
    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub fn clear(&mut self, ctx: &egui::Context) {
        self.video.clear();
        let Some(active) = self.active.take() else {
            return;
        };
        self.generation = self.generation.wrapping_add(1);
        if active.started
            && let Some(worker) = &self.worker
        {
            // Supersession silences the callback before the worker closes the session.
            worker.submit_with_state((), |session, _| {
                *session = None;
                Ok(())
            });
        }
        ctx.memory_mut(|memory| {
            for control in active.controls.into_iter().flatten() {
                memory.surrender_focus(control);
            }
        });
    }

    pub fn control_focused(&self, ctx: &egui::Context) -> bool {
        self.focused(ctx, 0)
    }

    pub fn slider_focused(&self, ctx: &egui::Context) -> bool {
        self.focused(ctx, 1)
    }

    fn focused(&self, ctx: &egui::Context, first: usize) -> bool {
        self.active.as_ref().is_some_and(|active| {
            ctx.memory(|memory| {
                memory
                    .focused()
                    .is_some_and(|id| active.controls[first..].contains(&Some(id)))
            })
        })
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        key: &Key,
        provider: &Arc<plugins::Provider>,
        info: &AudioInfo,
    ) {
        self.show_with(ui, key, provider, (info, None), &[], |ui, service| {
            ui.horizontal_wrapped(|ui| {
                service(ui, abi::TRANSPORT, "Play");
                service(ui, abi::CLOCK, "");
            });
            service(ui, abi::TIMELINE, "Seek");
            service(ui, abi::GAIN, "Volume");
        });
    }

    pub fn show_with(
        &mut self,
        ui: &mut egui::Ui,
        key: &Key,
        provider: &Arc<plugins::Provider>,
        (info, clip): (&AudioInfo, Option<&Clip>),
        settings: &[abi::ControlValue],
        toolbar: impl FnOnce(&mut egui::Ui, &mut dyn FnMut(&mut egui::Ui, u32, &str)),
    ) {
        let active = self.active.get_or_insert_with(Active::default);
        if let Some(playback) = &active.playback {
            active.position = if clip.is_some() {
                playback.audible_position(info.rate)
            } else {
                playback.position.load(Relaxed)
            };
            if let Some(((), result)) = self.worker.as_ref().and_then(|worker| worker.drain().pop())
            {
                active.playback = None;
                active.ended = result.is_ok();
                active.notice = result.err().filter(|message| !message.is_empty());
            } else {
                ui.ctx().request_repaint_after(UI_INTERVAL);
            }
        }

        if let Some(clip) = clip {
            if self.video.running()
                && let Some(position) = self.video.position()
            {
                active.position = position;
            }
            let video_error = self.video.update(ui.ctx()).err();
            if self.video.running()
                && (video_error.is_some()
                    || active.notice.is_some()
                    || active.position >= clip.duration)
            {
                self.video.pause();
                if let Some(worker) = &self.worker {
                    worker.retain(|_| false);
                }
                active.playback = None;
                active.ended = active.position >= clip.duration;
            }
            if let Some(error) = video_error {
                self.video.pause();
                active.notice = Some(error);
            }
        }
        let playing = if clip.is_some() {
            self.video.running()
        } else {
            active.playback.is_some()
        };
        let mut start = None;
        let mut preview_seek = None;
        let mut paused = false;
        if playing {
            ui.ctx().request_repaint_after(UI_INTERVAL);
        }
        ui.push_id(("quick-view-audio", self.generation), |ui| {
            if !info.title.is_empty() {
                ui.label(&info.title);
            }
            let position = if info.frames == 0 {
                active.position
            } else {
                active.position.min(info.frames)
            };
            active.controls = [None; 3];
            toolbar(ui, &mut |ui, kind, label| match kind {
                abi::TRANSPORT => {
                    let toggle = ui.button(if playing { "Pause" } else { label });
                    active.controls[0] = Some(toggle.id);
                    if toggle.clicked() {
                        if playing {
                            if let Some(worker) = &self.worker {
                                worker.retain(|_| false);
                            }
                            active.playback = None;
                            self.video.pause();
                            paused = true;
                        } else {
                            start = Some(
                                if active.ended || position == info.frames && info.frames != 0 {
                                    0
                                } else {
                                    position
                                },
                            );
                        }
                    }
                }
                abi::CLOCK => {
                    let displayed = active.scrubbing.unwrap_or(position);
                    if info.frames == 0 {
                        ui.label(time_label(displayed, info.rate));
                    } else {
                        ui.label(format!(
                            "{} / {}",
                            time_label(displayed, info.rate),
                            time_label(info.frames, info.rate)
                        ));
                    }
                }
                abi::TIMELINE if info.frames != 0 => {
                    let mut frame = active.scrubbing.unwrap_or(position);
                    let seek = ui.add(
                        egui::Slider::new(&mut frame, 0..=info.frames)
                            .text(label)
                            .show_value(false)
                            .smart_aim(false),
                    );
                    active.controls[1] = Some(seek.id);
                    if seek.dragged() {
                        active.scrubbing = Some(frame);
                    } else if active.scrubbing.take().is_some() || seek.changed() {
                        active.position = frame;
                        active.ended = false;
                        if playing && !paused {
                            start = Some(frame);
                        } else if clip.is_some() {
                            preview_seek = Some(frame);
                        }
                        ui.ctx().request_repaint();
                    }
                }
                abi::GAIN => {
                    let mut volume =
                        (f32::from_bits(self.volume.load(Relaxed)) * 100.).round() as u32;
                    let response = ui.add(
                        egui::Slider::new(&mut volume, 0..=100)
                            .text(label)
                            .show_value(false),
                    );
                    active.controls[2] = Some(response.id);
                    if response.changed() {
                        self.volume.store((volume as f32 / 100.).to_bits(), Relaxed);
                    }
                }
                _ => {}
            });
            if let Some(notice) = &active.notice {
                ui.label(notice);
            }
        });
        if active.settings != settings {
            active.settings = settings.to_vec();
            if playing && !paused {
                start.get_or_insert(active.position);
            }
        }
        if let (Some(clip), Some(at)) = (clip, preview_seek) {
            self.video.submit(
                ui.ctx(),
                video::Request {
                    key,
                    provider,
                    clip,
                    at: at.min(clip.duration - 1),
                    playing: false,
                    audio: None,
                },
            );
        }
        if let Some(clip) = clip {
            self.video.show(ui, clip);
        }
        if let Some(frame) = start {
            let settings = active.settings.clone();
            active.started = true;
            let playback = clip
                .is_none_or(|clip| clip.has_audio)
                .then(|| Arc::new(output::Playback::new(frame)));
            active.position = frame;
            active.playback = playback.clone();
            active.notice = None;
            active.ended = false;
            if let Some(clip) = clip {
                self.video.submit(
                    ui.ctx(),
                    video::Request {
                        key,
                        provider,
                        clip,
                        at: frame,
                        playing: true,
                        audio: playback.clone(),
                    },
                );
            }
            let Some(playback) = playback else { return };
            let worker = self.worker.get_or_insert_with(|| {
                let ctx = ui.ctx().clone();
                Worker::with_worker_state(1, 1, Arc::new(move || ctx.request_repaint()), || None)
            });
            let (generation, key, provider, rate, volume) = (
                self.generation,
                key.clone(),
                provider.clone(),
                info.rate,
                self.volume.clone(),
            );
            let streaming_video = clip.is_some();
            worker.submit_with_state((), move |session, cancel| {
                if session
                    .as_ref()
                    .is_some_and(|(owner, _)| *owner != generation)
                {
                    *session = None;
                }
                let cancelled = || cancel.cancelled();
                let request = plugins::request(
                    &key,
                    (0, 0),
                    1000,
                    u64::from(MAX_PCM_FRAMES) * 8,
                    &cancelled,
                );
                if session.is_none() {
                    *session = Some((generation, provider.open(&request)?));
                }
                let Some((_, decoder)) = session else {
                    return Ok(());
                };
                let result = play(
                    &playback,
                    frame,
                    cancel,
                    |event| {
                        decoder
                            .step_with_controls(&request, event, &settings)
                            .map_err(|error| plugins::preview_notice(error, false))
                    },
                    || output::start(&playback, rate, &volume, cancel),
                    rate,
                );
                if streaming_video || !cancel.cancelled() {
                    *session = None;
                }
                result
            });
            ui.ctx().request_repaint_after(UI_INTERVAL);
        }
    }
}

fn time_label(frame: u64, rate: u32) -> String {
    let seconds = frame / u64::from(rate);
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn play<Stream>(
    playback: &output::Playback,
    frame: u64,
    cancel: &Cancellation,
    mut decode: impl FnMut(ViewerEvent) -> Result<Snapshot, String>,
    start: impl FnOnce() -> Result<Stream, String>,
    rate: u32,
) -> Result<(), String> {
    let mut device = None;
    let mut start = Some(start);
    let mut event = ViewerEvent::Action {
        id: SEEK_AUDIO,
        value: frame as i64,
    };
    while !cancel.cancelled() {
        if playback.failed() {
            return Err("The audio output device stopped responding.".into());
        }
        if playback.finished() {
            break;
        }
        if playback.needs_pcm() {
            let Snapshot::Pcm { frames, end } = decode(event)? else {
                return Err("The viewer returned unexpected audio data.".into());
            };
            if cancel.cancelled() {
                break;
            }
            playback.append(frames, end);
            event = ViewerEvent::Tick;
        } else {
            std::thread::sleep(FILL_INTERVAL);
        }
        if let Some(start) =
            start.take_if(|_| playback.ready(rate) && !playback.finished() && !cancel.cancelled())
        {
            device = Some(start()?);
        }
    }
    // Device teardown may block and must stay on this worker.
    drop(device);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{previews::Previews, tests::frame_contains};
    use deshcmd_engine::{Entry, Kind, Preview};
    use std::{collections::HashMap, sync::mpsc, time::Instant};

    const TIMEOUT: Duration = Duration::from_secs(5);

    fn entry(name: &str) -> Entry {
        Entry {
            path: name.into(),
            archive: None,
            name: name.into(),
            extension: "wav".into(),
            kind: Kind::Audio,
            size: 1,
            modified: Some(std::time::SystemTime::UNIX_EPOCH),
            created: None,
            accessed: None,
            read_only: false,
            link: false,
            hidden: false,
            comment: String::new(),
            attributes: String::new(),
        }
    }

    #[test]
    #[ignore = "requires a standalone media release build and FFmpeg"]
    fn video_quick_view_stays_idle_until_play_and_stops_on_navigation() {
        use crate::{
            App, Command, Side,
            tests::{TestDesktop, settle},
        };
        use eframe::App as _;
        use std::{fs, path::Path, process::Command as Process};

        let temp = tempfile::tempdir().unwrap();
        let files = temp.path().join("files");
        let plugins_dir = temp.path().join("plugins/dev.deshhub.deshcmd.media");
        fs::create_dir(&files).unwrap();
        fs::create_dir_all(&plugins_dir).unwrap();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../viewer-plugins/media");
        let filename = format!(
            "{}deshcmd_media{}",
            std::env::consts::DLL_PREFIX,
            std::env::consts::DLL_SUFFIX
        );
        fs::copy(
            source.join("target/release").join(&filename),
            plugins_dir.join(filename),
        )
        .unwrap();
        fs::copy(source.join("plugin.json"), plugins_dir.join("plugin.json")).unwrap();
        let file = files.join("test.mp4");
        assert!(
            Process::new("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-nostdin",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=160x90:rate=25:duration=3",
                    "-c:v",
                    "mpeg4",
                    "-threads",
                    "1",
                ])
                .arg(&file)
                .status()
                .unwrap()
                .success()
        );
        let note = files.join("note.txt");
        fs::write(&note, "Text after video").unwrap();
        let catalog = deshcmd_viewer_host::Catalog::scan(&[temp.path().join("plugins")]);
        let registry = catalog.registry(|_| true);
        // SAFETY: The opt-in test loads the locally built media plugin.
        let provider =
            unsafe { plugins::Provider::native(registry.resolve(&file, None).unwrap().clone()) };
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
            .set_providers(HashMap::from([("mp4".into(), Arc::new(provider))]));
        let select = |app: &mut App, path| {
            app.engine.dispatch(Command::Select(
                Side::Left,
                path,
                deshcmd_engine::Select::Focus,
            ));
        };
        select(&mut app, file.clone());
        let mut frame = eframe::Frame::_new_kittest();
        let mut draw = |app: &mut App, key: Option<egui::Key>| {
            let mut drawn = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280., 800.),
                    )),
                    events: key
                        .map(|key| egui::Event::Key {
                            key,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers: egui::Modifiers::NONE,
                        })
                        .into_iter()
                        .collect(),
                    ..Default::default()
                },
                |ui| app.ui(ui, &mut frame),
            );
            drawn.textures_delta.clear();
        };
        draw(&mut app, Some(egui::Key::F3));
        let deadline = Instant::now() + TIMEOUT;
        while app.previews.audio.active.is_none() {
            draw(&mut app, None);
            assert!(
                Instant::now() < deadline,
                "{:?}",
                app.previews.focus_notice()
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(!app.previews.audio.video.running());
        assert!(!app.previews.audio.video.has_image());
        assert!(app.previews.audio.worker.is_none());
        let play = app.previews.audio.active.as_ref().unwrap().controls[0].unwrap();
        ctx.memory_mut(|memory| memory.request_focus(play));
        draw(&mut app, Some(egui::Key::Space));
        let deadline = Instant::now() + TIMEOUT;
        while !app.previews.audio.video.has_image() {
            draw(&mut app, None);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(app.previews.audio.video.running());
        assert!(app.previews.audio.worker.is_none());
        let deadline = Instant::now() + TIMEOUT;
        while app.previews.audio.video.position().unwrap() < 24000 {
            draw(&mut app, None);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        let (dropped, bytes) = app.previews.audio.video.measurements().unwrap();
        println!(
            "Silent 160×90 Quick View over 0.5 s: {dropped} dropped frames, {bytes} peak queued RGBA bytes"
        );
        assert!((160 * 90 * 4..=160 * 90 * 4 * 3).contains(&bytes));
        select(&mut app, note);
        draw(&mut app, None);
        assert!(!app.previews.audio.video.running());
        assert!(!app.previews.audio.video.has_image());
        select(&mut app, file);
        draw(&mut app, None);
        assert!(!app.previews.audio.video.running());
        assert!(!app.previews.audio.video.has_image());
    }

    #[test]
    fn prediction_promotes_audio_controls_without_starting_a_session() {
        let ctx = egui::Context::default();
        let mut previews =
            Previews::with_decoder(ctx.clone(), Arc::new(|_, _, _, _| Preview::Unavailable));
        previews.prefetch = true;
        let a = entry("a.wav");
        let (calls, requests) = mpsc::channel();
        previews.set_providers(HashMap::from([(
            "wav".into(),
            Arc::new(plugins::Provider {
                native: None,
                identity: None,
                nearby: Box::new(|| true),
                decode: Box::new(move |_, speculative, _| {
                    calls.send(speculative).unwrap();
                    Ok(Snapshot::Audio(AudioInfo {
                        rate: 8000,
                        frames: 16000,
                        title: "Test track".into(),
                    }))
                }),
            }),
        )]));
        previews.update_quick(Some(&a), &[], false, &[]);
        assert!(requests.recv_timeout(TIMEOUT).unwrap());
        let deadline = Instant::now() + TIMEOUT;
        while previews.warm_cache.is_empty() {
            previews.update_quick(Some(&a), &[], false, &[]);
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert!(!previews.audio.is_active());
        previews.update_quick(Some(&a), &[], true, &[]);
        let Some(super::super::CachedPreview::Audio(info)) =
            previews.get(&a, super::super::QUICK_PIXELS)
        else {
            panic!("expected the promoted audio snapshot");
        };
        let info = info.clone();
        let draw = |previews: &mut Previews, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    previews.show_audio(ui, &a, &info);
                },
            );
            output.textures_delta.clear();
            output
        };
        let frame = draw(&mut previews, vec![]);
        assert!(frame_contains(&frame.shapes, "Play"));
        assert!(frame_contains(&frame.shapes, "Test track"));
        assert!(frame_contains(&frame.shapes, "0:00 / 0:02"));
        assert!(requests.try_recv().is_err());
        assert!(previews.audio.worker.is_none());

        let button = previews.audio.active.as_ref().unwrap().controls[0].unwrap();
        ctx.memory_mut(|memory| memory.request_focus(button));
        draw(
            &mut previews,
            vec![egui::Event::Key {
                key: egui::Key::Space,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(previews.audio.worker.is_some());

        let (started, running) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        previews
            .audio
            .worker
            .as_ref()
            .unwrap()
            .submit_with_state((), move |_, cancel| {
                started.send(cancel.clone()).unwrap();
                gate.recv_timeout(TIMEOUT).unwrap();
                Ok(())
            });
        let token = running.recv_timeout(TIMEOUT).unwrap();
        let b = entry("b.wav");
        previews.update_quick(Some(&b), &[], true, &[]);
        assert!(token.cancelled());
        assert!(!previews.audio.is_active());
        assert!(!previews.audio.control_focused(&ctx));
        release.send(()).unwrap();
    }

    #[test]
    fn replaces_a_blocked_seek_and_never_starts_its_output() {
        let (seeks, requests) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let worker = ReadPool::new(1, 1, Arc::new(|| {}));
        let blocked = seeks.clone();
        worker.submit((), move |cancel| {
            let playback = output::Playback::new(100);
            play::<()>(
                &playback,
                100,
                cancel,
                move |event| {
                    let ViewerEvent::Action {
                        id: SEEK_AUDIO,
                        value,
                    } = event
                    else {
                        panic!("expected absolute seek");
                    };
                    blocked.send(value).unwrap();
                    gate.recv_timeout(TIMEOUT).unwrap();
                    Ok(Snapshot::Pcm {
                        frames: vec![[0.1; 2]; 1024],
                        end: true,
                    })
                },
                || panic!("superseded seek opened the device"),
                8000,
            )
            .unwrap();
            assert_eq!(playback.position.load(Relaxed), 100);
            0
        });
        assert_eq!(requests.recv_timeout(TIMEOUT).unwrap(), 100);
        for frame in [200, 300] {
            let seeks = seeks.clone();
            worker.submit((), move |cancel| {
                let playback = output::Playback::new(frame);
                play::<()>(
                    &playback,
                    frame,
                    cancel,
                    |event| {
                        let ViewerEvent::Action {
                            id: SEEK_AUDIO,
                            value,
                        } = event
                        else {
                            panic!("expected absolute seek");
                        };
                        seeks.send(value).unwrap();
                        Ok(Snapshot::Pcm {
                            frames: vec![],
                            end: true,
                        })
                    },
                    || panic!("end of stream opened the device"),
                    8000,
                )
                .unwrap();
                frame
            });
        }
        release.send(()).unwrap();
        assert_eq!(requests.recv_timeout(TIMEOUT).unwrap(), 300);
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Some(result) = worker.drain().pop() {
                assert_eq!(result, ((), 300));
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
    }
}
