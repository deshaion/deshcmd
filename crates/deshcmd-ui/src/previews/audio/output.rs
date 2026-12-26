use cpal::{
    FromSample, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use deshcmd_engine::read_pool::Cancellation;
use deshcmd_viewer_host::native::MAX_PCM_FRAMES;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

const CAPACITY: usize = MAX_PCM_FRAMES as usize * 4;

pub(super) struct Playback {
    queue: Mutex<Queue>,
    pub position: AtomicU64,
    audible: AtomicU64,
    device_failed: AtomicBool,
}

struct Queue {
    frames: VecDeque<[f32; 2]>,
    end: bool,
    last_playback: Option<Instant>,
}

impl Playback {
    pub fn new(start: u64) -> Self {
        Self {
            queue: Mutex::new(Queue {
                frames: VecDeque::with_capacity(CAPACITY),
                end: false,
                last_playback: None,
            }),
            position: AtomicU64::new(start),
            audible: AtomicU64::new(start),
            device_failed: AtomicBool::new(false),
        }
    }

    pub fn audible_position(&self, rate: u32) -> u64 {
        let queue = self.queue.lock().unwrap_or_else(|err| err.into_inner());
        let submitted = self.position.load(Relaxed);
        let pending = queue.last_playback.map_or(0, |time| {
            (time.saturating_duration_since(Instant::now()).as_secs_f64() * f64::from(rate)) as u64
        });
        let estimate = submitted.saturating_sub(pending);
        self.audible.fetch_max(estimate, Relaxed).max(estimate)
    }

    pub fn needs_pcm(&self) -> bool {
        let queue = self.queue.lock().unwrap_or_else(|err| err.into_inner());
        !queue.end && queue.frames.len() <= CAPACITY - MAX_PCM_FRAMES as usize
    }

    pub fn append(&self, frames: Vec<[f32; 2]>, end: bool) {
        let mut queue = self.queue.lock().unwrap_or_else(|err| err.into_inner());
        debug_assert!(queue.frames.len() + frames.len() <= CAPACITY);
        queue.frames.extend(frames);
        queue.end = end;
    }

    pub fn ready(&self, rate: u32) -> bool {
        let queue = self.queue.lock().unwrap_or_else(|err| err.into_inner());
        queue.end || queue.frames.len() >= (rate as usize / 10).min(CAPACITY / 2)
    }

    pub fn finished(&self) -> bool {
        let queue = self.queue.lock().unwrap_or_else(|err| err.into_inner());
        queue.end
            && queue.frames.is_empty()
            && queue
                .last_playback
                .is_none_or(|time| Instant::now() >= time)
    }

    pub fn failed(&self) -> bool {
        self.device_failed.load(Relaxed)
    }
}

pub(super) fn start(
    playback: &Arc<Playback>,
    source_rate: u32,
    volume: &Arc<AtomicU32>,
    cancel: &Cancellation,
) -> Result<Stream, String> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or_else(|| "No audio output device is available.".to_string())?;
    let default = device
        .default_output_config()
        .map_err(|err| err.to_string())?;
    let args = Output {
        playback: playback.clone(),
        volume: volume.clone(),
        cancel: cancel.clone(),
        source_rate,
    };
    let config = default.config();
    let stream = match default.sample_format() {
        SampleFormat::F32 => args.build::<f32>(&device, &config),
        SampleFormat::F64 => args.build::<f64>(&device, &config),
        SampleFormat::I8 => args.build::<i8>(&device, &config),
        SampleFormat::I16 => args.build::<i16>(&device, &config),
        SampleFormat::I24 => args.build::<cpal::I24>(&device, &config),
        SampleFormat::I32 => args.build::<i32>(&device, &config),
        SampleFormat::I64 => args.build::<i64>(&device, &config),
        SampleFormat::U8 => args.build::<u8>(&device, &config),
        SampleFormat::U16 => args.build::<u16>(&device, &config),
        SampleFormat::U24 => args.build::<cpal::U24>(&device, &config),
        SampleFormat::U32 => args.build::<u32>(&device, &config),
        SampleFormat::U64 => args.build::<u64>(&device, &config),
        _ => return Err("The audio device uses an unsupported sample format.".into()),
    }
    .map_err(|err| format!("Could not open audio output. {err}"))?;
    if !cancel.cancelled() {
        stream
            .play()
            .map_err(|err| format!("Could not start audio output. {err}"))?;
    }
    Ok(stream)
}

struct Output {
    playback: Arc<Playback>,
    volume: Arc<AtomicU32>,
    cancel: Cancellation,
    source_rate: u32,
}

impl Output {
    fn build<T: SizedSample + FromSample<f32>>(
        self,
        device: &cpal::Device,
        config: &StreamConfig,
    ) -> Result<Stream, cpal::BuildStreamError> {
        let playback = self.playback.clone();
        let channels = usize::from(config.channels);
        let mut resampler = Resampler {
            source_rate: self.source_rate,
            device_rate: config.sample_rate,
            phase: 0,
        };
        device.build_output_stream(
            config,
            move |data: &mut [T], info| {
                let times = info.timestamp();
                let latency = times
                    .playback
                    .duration_since(&times.callback)
                    .unwrap_or_default();
                self.fill(
                    data,
                    channels,
                    &mut resampler,
                    latency.min(Duration::from_secs(2)),
                );
            },
            move |_| playback.device_failed.store(true, Relaxed),
            Some(Duration::from_millis(500)),
        )
    }

    fn fill<T: SizedSample + FromSample<f32>>(
        &self,
        data: &mut [T],
        channels: usize,
        resampler: &mut Resampler,
        latency: Duration,
    ) {
        data.fill(T::from_sample(0.));
        if self.cancel.cancelled() {
            return;
        }
        // Never wait for the decoder or allocate from the device callback.
        let Ok(mut queue) = self.playback.queue.try_lock() else {
            return;
        };
        let volume = f32::from_bits(self.volume.load(Relaxed));
        let mut consumed = 0;
        let mut written = 0;
        for device_frame in data.chunks_exact_mut(channels) {
            if self.cancel.cancelled() {
                // Discard even the portion of this callback filled before cancellation.
                data.fill(T::from_sample(0.));
                return;
            }
            let Some(([left, right], advance)) = resampler.next(&mut queue) else {
                break;
            };
            consumed += advance;
            written += 1;
            if let [mono] = device_frame {
                *mono = T::from_sample((left + right) * (volume / 2.));
            } else {
                device_frame[0] = T::from_sample(left * volume);
                device_frame[1] = T::from_sample(right * volume);
            }
        }
        self.playback.position.fetch_add(consumed as u64, Relaxed);
        if written != 0 {
            let duration =
                Duration::from_secs_f64(written as f64 / f64::from(resampler.device_rate));
            queue.last_playback = Some(Instant::now() + latency + duration);
        }
    }
}

struct Resampler {
    source_rate: u32,
    device_rate: u32,
    phase: u64,
}

impl Resampler {
    fn next(&mut self, queue: &mut Queue) -> Option<([f32; 2], usize)> {
        let first = *queue.frames.front()?;
        let next_phase = self.phase + u64::from(self.source_rate);
        let rate = u64::from(self.device_rate);
        let advance = (next_phase / rate) as usize;
        let needed = advance.max(if self.phase == 0 { 1 } else { 2 });
        if queue.frames.len() < needed && !queue.end {
            return None;
        }
        let second = queue.frames.get(1).copied().unwrap_or(first);
        let fraction = self.phase as f32 / rate as f32;
        let frame = [
            first[0] + (second[0] - first[0]) * fraction,
            first[1] + (second[1] - first[1]) * fraction,
        ];
        self.phase = next_phase % rate;
        let advance = advance.min(queue.frames.len());
        queue.frames.drain(..advance);
        Some((frame, advance))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callback_resamples_and_stops_consuming_on_cancellation() {
        let cancel = Cancellation::default();
        let playback = Arc::new(Playback::new(120));
        playback.append(vec![[0.25, -0.25], [0.75, 0.25]], true);
        let output = Output {
            playback: playback.clone(),
            cancel: cancel.clone(),
            volume: Arc::new(AtomicU32::new(0.5f32.to_bits())),
            source_rate: 24000,
        };
        let mut rate = Resampler {
            source_rate: 24000,
            device_rate: 48000,
            phase: 0,
        };
        let mut data = [0.; 4];
        output.fill(&mut data, 2, &mut rate, Duration::ZERO);
        assert_eq!(data, [0.125, -0.125, 0.25, 0.]);
        assert_eq!(playback.position.load(Relaxed), 121);
        cancel.cancel();
        output.fill(&mut data, 2, &mut rate, Duration::ZERO);
        assert_eq!(data, [0.; 4]);
        assert_eq!(playback.position.load(Relaxed), 121);
    }

    #[test]
    fn video_clock_tracks_audible_samples_and_freezes_on_underrun() {
        let playback = Playback::new(48000);
        playback.position.store(52800, Relaxed);
        playback.queue.lock().unwrap().last_playback =
            Some(Instant::now() + Duration::from_secs(1));
        assert_eq!(playback.audible_position(48000), 48000);
        playback.queue.lock().unwrap().last_playback = Some(Instant::now());
        assert_eq!(playback.audible_position(48000), 52800);
        assert_eq!(playback.audible_position(48000), 52800);
        playback.queue.lock().unwrap().last_playback =
            Some(Instant::now() + Duration::from_secs(1));
        assert_eq!(playback.audible_position(48000), 52800);
    }

    #[test]
    fn queue_is_bounded_and_drains_before_end() {
        let playback = Playback::new(0);
        for _ in 0..4 {
            assert!(playback.needs_pcm());
            playback.append(vec![[0.1; 2]; MAX_PCM_FRAMES as usize], false);
        }
        assert!(!playback.needs_pcm());
        let mut queue = playback.queue.lock().unwrap();
        queue.end = true;
        queue.frames.clear();
        queue.last_playback = Some(Instant::now() + Duration::from_secs(1));
        drop(queue);
        assert!(!playback.finished());
        playback.queue.lock().unwrap().last_playback = None;
        assert!(playback.finished());
    }
}
