use super::{Key, output, plugins};
use deshcmd_engine::read_pool::{Cancellation, ReadPool};
use deshcmd_viewer_host::native::{Snapshot, VideoFrame, ViewerEvent, abi::VIDEO_RATE};
use eframe::egui;
use std::{
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

type Worker = ReadPool<(), Result<(), String>>;
type Image = (egui::TextureHandle, egui::Vec2);

#[derive(Clone)]
pub(in crate::previews) struct Clip {
    pub poster: egui::TextureHandle,
    pub size: [u32; 2],
    pub duration: u64,
    pub has_audio: bool,
}

#[derive(Default)]
pub(super) struct Video {
    worker: Option<Worker>,
    job: Option<Arc<Job>>,
    image: Option<Image>,
}

struct Job {
    at: u64,
    duration: u64,
    playing: bool,
    audio: Option<Arc<output::Playback>>,
    started: OnceLock<Instant>,
    frames: Mutex<Latest>,
}

#[derive(Default)]
struct Latest {
    frame: Option<VideoFrame>,
    dropped: u64,
    peak_bytes: usize,
}

impl Latest {
    fn publish(&mut self, frame: VideoFrame) {
        self.dropped += u64::from(self.frame.replace(frame).is_some());
    }
}

impl Job {
    fn position(&self) -> u64 {
        let position = if let Some(audio) = &self.audio {
            if audio.finished() {
                self.duration
            } else {
                audio.audible_position(VIDEO_RATE)
            }
        } else {
            self.at
                + self
                    .started
                    .get()
                    .filter(|_| self.playing)
                    .map_or(0, |start| {
                        (start.elapsed().as_secs_f64() * f64::from(VIDEO_RATE)) as u64
                    })
        };
        position.min(self.duration)
    }
}

pub(super) struct Request<'a> {
    pub key: &'a Key,
    pub provider: &'a Arc<plugins::Provider>,
    pub clip: &'a Clip,
    pub at: u64,
    pub playing: bool,
    pub audio: Option<Arc<output::Playback>>,
}

impl Video {
    #[cfg(test)]
    pub fn has_image(&self) -> bool {
        self.image.is_some()
    }

    #[cfg(test)]
    pub fn measurements(&self) -> Option<(u64, usize)> {
        let latest = self.job.as_ref()?.frames.lock().unwrap();
        Some((latest.dropped, latest.peak_bytes))
    }

    pub fn running(&self) -> bool {
        self.job.as_ref().is_some_and(|job| job.playing)
    }

    pub fn pause(&mut self) {
        if let Some(worker) = &self.worker {
            worker.retain(|_| false);
        }
        self.job = None;
    }

    pub fn clear(&mut self) {
        self.pause();
        self.image = None;
    }

    pub fn position(&self) -> Option<u64> {
        self.job.as_ref().map(|job| job.position())
    }

    pub fn update(&mut self, ctx: &egui::Context) -> Result<(), String> {
        let Some(job) = &self.job else { return Ok(()) };
        let result = self.worker.as_ref().and_then(|worker| worker.drain().pop());
        let frame = job
            .frames
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .frame
            .take();
        if let Some(frame) = frame {
            let size = [frame.width as usize, frame.height as usize];
            let pixels = egui::ColorImage::from_rgba_unmultiplied(size, &frame.rgba);
            if let Some((texture, displayed_size)) = &mut self.image {
                texture.set(pixels, egui::TextureOptions::LINEAR);
                *displayed_size = egui::vec2(frame.width as f32, frame.height as f32);
            } else {
                let texture =
                    ctx.load_texture("Quick View video", pixels, egui::TextureOptions::LINEAR);
                self.image = Some((texture, egui::vec2(frame.width as f32, frame.height as f32)));
            }
        }
        if let Some(((), result)) = result {
            result?;
            if !job.playing {
                self.pause();
            }
        }
        Ok(())
    }

    pub fn show(&self, ui: &mut egui::Ui, clip: &Clip) {
        let (texture, size) = self.image.as_ref().map_or_else(
            || {
                (
                    &clip.poster,
                    egui::vec2(clip.size[0] as f32, clip.size[1] as f32),
                )
            },
            |(texture, size)| (texture, *size),
        );
        let bounds = ui.available_size().max(egui::Vec2::splat(1.));
        let scale = (bounds.x / size.x).min(bounds.y / size.y);
        ui.vertical_centered(|ui| {
            ui.image((texture.id(), size * scale))
                .on_hover_text("Video preview");
        });
    }

    pub fn submit(&mut self, ctx: &egui::Context, request: Request<'_>) {
        let Request {
            key,
            provider,
            clip,
            at,
            playing,
            audio,
        } = request;
        let ctx = ctx.clone();
        let worker = self.worker.get_or_insert_with(|| {
            let ctx = ctx.clone();
            Worker::new(1, 1, Arc::new(move || ctx.request_repaint()))
        });
        let job = Arc::new(Job {
            at,
            duration: clip.duration,
            playing,
            audio,
            started: OnceLock::new(),
            frames: Mutex::default(),
        });
        self.job = Some(job.clone());
        let key = key.clone();
        let provider = provider.clone();
        let [width, height] = clip.size;
        let bounds = (width, height);
        worker.submit((), move |cancel| {
            let cancelled = || cancel.cancelled();
            let request =
                plugins::request(&key, bounds, 1000, plugins::FOREGROUND_BYTES, &cancelled);
            let mut session = provider.open(&request)?;
            decode(
                &job,
                cancel,
                |event| {
                    session
                        .step(&request, event)
                        .map_err(|err| plugins::preview_notice(err, false))
                },
                || job.position(),
                || ctx.request_repaint(),
            )
        });
    }
}

fn decode(
    job: &Job,
    cancel: &Cancellation,
    mut step: impl FnMut(ViewerEvent) -> Result<Snapshot, String>,
    position: impl Fn() -> u64,
    repaint: impl Fn(),
) -> Result<(), String> {
    let mut event = ViewerEvent::VideoSeek(job.at);
    let mut last_timestamp = None;
    let mut due: Option<VideoFrame> = None;
    while !cancel.cancelled() {
        let Snapshot::TimedVideo(frame) = step(event)? else {
            return Err("The viewer returned unexpected video data.".into());
        };
        if cancel.cancelled() {
            break;
        }
        let Some(frame) = frame else {
            if last_timestamp.is_none() {
                return Err("The viewer returned no video frame at this position.".into());
            }
            if let Some(due) = due.take() {
                job.frames
                    .lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .publish(due);
                repaint();
            }
            break;
        };
        if last_timestamp.is_some_and(|last| last >= frame.timestamp)
            || frame.timestamp >= job.duration
            || last_timestamp.is_none() && frame.timestamp != job.at
        {
            return Err("The viewer returned an invalid frame timestamp.".into());
        }
        last_timestamp = Some(frame.timestamp);
        event = ViewerEvent::VideoNext;
        job.started.get_or_init(Instant::now);

        let mut latest = job.frames.lock().unwrap_or_else(|err| err.into_inner());
        let bytes = frame.rgba.capacity()
            + due.as_ref().map_or(0, |frame| frame.rgba.capacity())
            + latest
                .frame
                .as_ref()
                .map_or(0, |frame| frame.rgba.capacity());
        latest.peak_bytes = latest.peak_bytes.max(bytes);
        if !job.playing {
            latest.publish(frame);
            drop(latest);
            repaint();
            break;
        }
        // Present on time, or retain only the newest frame while catching up.
        let now = position();
        if frame.timestamp + u64::from(VIDEO_RATE) / 25 < now {
            latest.dropped += u64::from(due.replace(frame).is_some());
            continue;
        }
        if let Some(previous) = due.take() {
            if frame.timestamp > now {
                latest.publish(previous);
                drop(latest);
                repaint();
            } else {
                latest.dropped += 1;
                drop(latest);
            }
        } else {
            drop(latest);
        }
        while !cancel.cancelled() && frame.timestamp > position() {
            let remaining =
                frame.timestamp.saturating_sub(position()) as f64 / f64::from(VIDEO_RATE);
            std::thread::sleep(
                Duration::from_secs_f64(remaining)
                    .clamp(Duration::from_millis(1), Duration::from_millis(10)),
            );
        }
        if !cancel.cancelled() {
            job.frames
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .publish(frame);
            repaint();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn job(playing: bool) -> Job {
        Job {
            at: 0,
            duration: 48000,
            playing,
            audio: None,
            started: OnceLock::new(),
            frames: Mutex::default(),
        }
    }

    #[test]
    fn keeps_the_newest_due_frame_under_load_with_bounded_memory() {
        let job = job(true);
        let clock = Cell::new(0);
        let next = Cell::new(0);
        let presented = Cell::new(0);
        const WIDTH: u32 = 720;
        const HEIGHT: u32 = 405;
        const PIXELS: usize = WIDTH as usize * HEIGHT as usize * 4;
        decode(
            &job,
            &Cancellation::default(),
            |event| {
                let index = next.get();
                next.set(index + 1);
                assert_eq!(
                    event,
                    if index == 0 {
                        ViewerEvent::VideoSeek(0)
                    } else {
                        ViewerEvent::VideoNext
                    }
                );
                // Force a stall after frame 0. A later decode takes the clock
                // back to one frame being due per step.
                clock.set(if index == 0 {
                    0
                } else {
                    14400.max(index * 1920)
                });
                Ok(Snapshot::TimedVideo((index < 25).then(|| VideoFrame {
                    timestamp: index * 1920,
                    width: WIDTH,
                    height: HEIGHT,
                    rgba: vec![0; PIXELS],
                })))
            },
            || clock.get(),
            || {
                let frame = job.frames.lock().unwrap().frame.take().unwrap();
                assert!(frame.timestamp <= clock.get());
                presented.set(presented.get() + 1);
            },
        )
        .unwrap();
        let measured = job.frames.lock().unwrap();
        assert_eq!(measured.dropped, 6);
        assert_eq!(presented.get(), 19);
        assert!(measured.peak_bytes <= 3 * PIXELS);
        println!(
            "720×405, 25 decoded frames, {} presented, {} dropped, {} peak RGBA bytes",
            presented.get(),
            measured.dropped,
            measured.peak_bytes
        );
    }

    #[test]
    fn paused_seek_emits_one_frame_and_cancelled_decode_emits_none() {
        let preview = job(false);
        let cancel = Cancellation::default();
        let frame = || {
            Snapshot::TimedVideo(Some(VideoFrame {
                timestamp: 0,
                width: 1,
                height: 1,
                rgba: vec![0; 4],
            }))
        };
        let calls = Cell::new(0);
        decode(
            &preview,
            &cancel,
            |event| {
                assert_eq!(event, ViewerEvent::VideoSeek(0));
                calls.set(calls.get() + 1);
                Ok(frame())
            },
            || panic!("paused seeks do not wait on a clock"),
            || {},
        )
        .unwrap();
        assert_eq!(calls.get(), 1);
        assert!(preview.frames.lock().unwrap().frame.take().is_some());
        decode(
            &preview,
            &cancel,
            |_| {
                cancel.cancel();
                Ok(frame())
            },
            || 0,
            || panic!("cancelled frame was painted"),
        )
        .unwrap();
        assert!(preview.frames.lock().unwrap().frame.is_none());
    }
}
