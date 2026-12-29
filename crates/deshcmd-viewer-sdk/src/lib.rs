//! Safe plugin authoring API for Quick View v1.
//!
//! Export a `Viewer` with `export_viewer!` from a Cargo `cdylib`. Link
//! plugin-specific native dependencies statically. DeshCmd validates initial
//! platform runtime imports and rejects private dynamic imports and custom
//! dependency search paths before opening the library.
pub use deshcmd_viewer_abi as abi;
use std::{
    ffi::c_void,
    mem::size_of,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Skip,
    Unsupported,
    Cancelled,
    Limit,
    Error,
}

type Result<T> = std::result::Result<T, Failure>;

impl Failure {
    fn from_status(status: u32) -> Result<()> {
        match status {
            abi::OK => Ok(()),
            abi::SKIP => Err(Self::Skip),
            abi::UNSUPPORTED => Err(Self::Unsupported),
            abi::CANCELLED => Err(Self::Cancelled),
            abi::LIMIT => Err(Self::Limit),
            _ => Err(Self::Error),
        }
    }

    fn status(self) -> u32 {
        match self {
            Self::Skip => abi::SKIP,
            Self::Unsupported => abi::UNSUPPORTED,
            Self::Cancelled => abi::CANCELLED,
            Self::Limit => abi::LIMIT,
            Self::Error => abi::ERROR,
        }
    }
}

pub struct Request<'a>(&'a abi::Request, u64, &'a [abi::ControlValue]);

impl<'a> Request<'a> {
    unsafe fn read(ptr: *const abi::Request) -> Result<Self> {
        // SAFETY: The host supplies a live record with an advertised byte size.
        let prefix = unsafe { record(ptr)? };
        let surface_max_bytes = if prefix.size as usize
            >= size_of::<abi::RequestWithSurfaceBudget>()
        {
            // SAFETY: A sufficiently large record exposes the v1.1 tail.
            unsafe {
                (&raw const (*ptr.cast::<abi::RequestWithSurfaceBudget>()).surface_max_bytes).read()
            }
        } else {
            prefix.max_bytes
        };
        let values = if prefix.size as usize >= size_of::<abi::RequestWithControls>() {
            // SAFETY: The record size covers the controls tail.
            let record = unsafe { &*ptr.cast::<abi::RequestWithControls>() };
            if record.count == 0 {
                &[][..]
            } else {
                if record.count > abi::MAX_CONTROLS
                    || record.values.is_null()
                    || !record.values.is_aligned()
                {
                    return Err(Failure::Error);
                }
                // SAFETY: The host supplies a live array of count pairs for the call.
                unsafe { std::slice::from_raw_parts(record.values, record.count as usize) }
            }
        } else {
            &[]
        };
        Ok(Self(prefix, surface_max_bytes, values))
    }

    /// Last accepted toggle or slider value on a PCM step.
    pub fn control_value(&self, action: u64) -> Option<i64> {
        self.2
            .iter()
            .find(|pair| pair.action == action)
            .map(|pair| pair.value)
    }

    pub fn path(&self) -> Result<PathBuf> {
        // SAFETY: The host keeps path storage alive for the call.
        let bytes = unsafe { bytes(self.0.path)? };
        #[cfg(unix)]
        if self.0.path_kind == abi::UNIX_PATH {
            use std::os::unix::ffi::OsStrExt;
            return Ok(std::ffi::OsStr::from_bytes(bytes).into());
        }
        #[cfg(windows)]
        if self.0.path_kind == abi::WINDOWS_PATH && bytes.len().is_multiple_of(2) {
            use std::os::windows::ffi::OsStringExt;
            let wide: Vec<_> = bytes
                .chunks_exact(2)
                .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
                .collect();
            return Ok(std::ffi::OsString::from_wide(&wide).into());
        }
        Err(Failure::Unsupported)
    }

    pub fn cancelled(&self) -> bool {
        self.0.is_cancelled.is_some_and(|callback| {
            // SAFETY: The context and callback belong to the host for this call.
            unsafe { callback(self.0.context) != 0 }
        })
    }
    pub fn revision(&self) -> u64 {
        self.0.revision
    }
    pub fn dimensions(&self) -> (u32, u32) {
        (self.0.width, self.0.height)
    }
    pub fn scale_milli(&self) -> u32 {
        self.0.scale_milli
    }
    /// Budget for document text plus DOCUMENT_BLOCK_BYTES per block when documents are available.
    pub fn max_bytes(&self) -> u64 {
        self.0.max_bytes
    }
    pub fn surface_max_bytes(&self) -> u64 {
        self.1
    }
    pub fn views(&self) -> u64 {
        self.0.views
    }
}

pub use abi::TextRun;

/// A toolbar item. Layout and audio service items use action zero.
pub struct Control<'a> {
    pub kind: u32,
    pub action: u64,
    pub label: &'a str,
    pub enabled: bool,
    pub value: i64,
    pub min: i64,
    pub max: i64,
    pub shortcut: u32,
}

impl<'a> Control<'a> {
    pub fn new(kind: u32, action: u64, label: &'a str) -> Self {
        Self {
            kind,
            action,
            label,
            enabled: true,
            value: 0,
            min: 0,
            max: 0,
            shortcut: 0,
        }
    }

    pub fn button(action: u64, label: &'a str) -> Self {
        Self::new(abi::BUTTON, action, label)
    }

    pub fn toggle(action: u64, label: &'a str, checked: bool) -> Self {
        Self {
            value: i64::from(checked),
            ..Self::new(abi::TOGGLE, action, label)
        }
    }

    pub fn slider(
        action: u64,
        label: &'a str,
        value: i64,
        range: std::ops::RangeInclusive<i64>,
    ) -> Self {
        Self {
            value,
            min: *range.start(),
            max: *range.end(),
            ..Self::new(abi::SLIDER, action, label)
        }
    }
}

pub struct Output<'a> {
    prefix: &'a abi::Sink,
    styled: Option<abi::StyledBlock>,
    paged: Option<abi::PagedSurface>,
    audio: Option<abi::AudioInfo>,
    pcm: Option<abi::Pcm>,
    interaction: Option<abi::Interaction>,
    control: Option<abi::Control>,
    video_poster: Option<abi::VideoPoster>,
    video_frame: Option<abi::VideoFrame>,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Block {
    Paragraph = abi::PARAGRAPH,
    Heading = abi::HEADING,
    Code = abi::CODE,
    ListItem = abi::LIST_ITEM,
    /// The text includes the list marker and indentation.
    ListLine = abi::LIST_LINE,
}

impl Output<'_> {
    unsafe fn read(ptr: *const abi::Sink) -> Result<Self> {
        // SAFETY: The host provides a live record with an advertised byte size.
        let prefix = unsafe { record(ptr)? };
        let styled = if prefix.size as usize >= size_of::<abi::SinkWithStyles>() {
            // SAFETY: The advertised size includes the optional callback.
            unsafe { (&raw const (*ptr.cast::<abi::SinkWithStyles>()).styled_block).read() }
        } else {
            None
        };
        let paged = if prefix.size as usize >= size_of::<abi::SinkWithPages>() {
            // SAFETY: The advertised size includes the optional callback.
            unsafe { (&raw const (*ptr.cast::<abi::SinkWithPages>()).paged_surface).read() }
        } else {
            None
        };
        let (audio, pcm) = if prefix.size as usize >= size_of::<abi::SinkWithAudio>() {
            let tail = ptr.cast::<abi::SinkWithAudio>();
            // SAFETY: Both callbacks are present in the advertised record.
            unsafe {
                (
                    (&raw const (*tail).audio_info).read(),
                    (&raw const (*tail).pcm).read(),
                )
            }
        } else {
            (None, None)
        };
        let (interaction, control) =
            if prefix.size as usize >= size_of::<abi::SinkWithInteraction>() {
                let tail = ptr.cast::<abi::SinkWithInteraction>();
                // SAFETY: The advertised size includes both optional fields.
                unsafe {
                    (
                        (&raw const (*tail).interaction).read(),
                        (&raw const (*tail).control).read(),
                    )
                }
            } else {
                (None, None)
            };
        let (video_poster, video_frame) = if prefix.size as usize >= size_of::<abi::SinkWithVideo>()
        {
            let tail = ptr.cast::<abi::SinkWithVideo>();
            // SAFETY: The host advertises both video callbacks in this tail.
            unsafe {
                (
                    (&raw const (*tail).video_poster).read(),
                    (&raw const (*tail).video_frame).read(),
                )
            }
        } else {
            (None, None)
        };
        Ok(Self {
            prefix,
            styled,
            paged,
            audio,
            pcm,
            interaction,
            control,
            video_poster,
            video_frame,
        })
    }

    /// Begin a complete toolbar for a document, image or audio snapshot.
    /// Use zero flags and tick delay for a static toolbar, 1000 for fit zoom.
    pub fn interaction(&mut self, flags: u32, tick_ms: u32, zoom_milli: u32) -> Result<()> {
        let send = self.interaction.ok_or(Failure::Unsupported)?;
        // SAFETY: The host owns the callback context for this call.
        Failure::from_status(unsafe { send(self.prefix.context, flags, tick_ms, zoom_milli) })
    }

    /// Send a borrowed control. Action IDs 0..=2 are reserved by the host.
    pub fn control(&mut self, control: Control<'_>) -> Result<()> {
        let send = self.control.ok_or(Failure::Unsupported)?;
        // SAFETY: The callback borrows the UTF-8 label only during this call.
        Failure::from_status(unsafe {
            send(
                self.prefix.context,
                control.kind,
                control.action,
                abi::Span::new(control.label.as_bytes()),
                u32::from(control.enabled),
                control.value,
                control.min,
                control.max,
                control.shortcut,
            )
        })
    }

    /// Emit a video poster. Duration is in 48 kHz ticks.
    pub fn video_poster(
        &mut self,
        duration: u64,
        has_audio: bool,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<()> {
        let send = self.video_poster.ok_or(Failure::Unsupported)?;
        // SAFETY: Pixels are borrowed for this synchronous call.
        Failure::from_status(unsafe {
            send(
                self.prefix.context,
                duration,
                u32::from(has_audio),
                width,
                height,
                abi::Span::new(rgba),
            )
        })
    }

    /// Emit a timed video frame. A zero-size, empty frame marks end of stream.
    pub fn video_frame(
        &mut self,
        timestamp: u64,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<()> {
        let send = self.video_frame.ok_or(Failure::Unsupported)?;
        // SAFETY: Pixels are borrowed for this synchronous call.
        Failure::from_status(unsafe {
            send(
                self.prefix.context,
                timestamp,
                width,
                height,
                abi::Span::new(rgba),
            )
        })
    }

    /// Send a v1 JSON style once before document content when the request
    /// advertises DOCUMENT_PRESENTATION. See the ABI header for field limits.
    pub fn document_style(&mut self, json: &str) -> Result<()> {
        if self.styled.is_none() {
            return Err(Failure::Unsupported);
        }
        if json.is_empty() || json.len() > abi::MAX_PRESENTATION_BYTES {
            return Err(Failure::Limit);
        }
        self.styled_block(
            Block::Paragraph,
            json,
            &[TextRun {
                start: 0,
                end: json.len() as u32,
                styles: abi::PRESENTATION,
            }],
        )
    }

    pub fn block(&mut self, kind: Block, text: &str) -> Result<()> {
        self.styled_block(kind, text, &[])
    }

    /// Emit a block with sorted, disjoint UTF-8 byte ranges. Hosts without
    /// the optional callback receive the same text without styling.
    pub fn styled_block(&mut self, kind: Block, text: &str, runs: &[TextRun]) -> Result<()> {
        if let Some(send) = self
            .styled
            .filter(|_| kind == Block::ListLine || !runs.is_empty())
        {
            let count = u32::try_from(runs.len()).map_err(|_| Failure::Limit)?;
            // SAFETY: The callback borrows the text and runs only for this call.
            return Failure::from_status(unsafe {
                send(
                    self.prefix.context,
                    kind as u32,
                    abi::Span::new(text.as_bytes()),
                    runs.as_ptr(),
                    count,
                )
            });
        }
        let send = self.prefix.block.ok_or(Failure::Unsupported)?;
        let kind = if kind == Block::ListLine {
            Block::Paragraph
        } else {
            kind
        };
        // SAFETY: The callback and context are valid for this call. Text is borrowed.
        Failure::from_status(unsafe {
            send(
                self.prefix.context,
                kind as u32,
                abi::Span::new(text.as_bytes()),
            )
        })
    }

    /// Emit tightly packed sRGB RGBA8 and the one-based page number and count.
    pub fn page_rgba(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
        page: u32,
        page_count: u32,
    ) -> Result<()> {
        let send = self.paged.ok_or(Failure::Unsupported)?;
        let stride = width.checked_mul(4).ok_or(Failure::Limit)?;
        // SAFETY: The callback and context are valid for this call. Pixels are borrowed.
        Failure::from_status(unsafe {
            send(
                self.prefix.context,
                width,
                height,
                stride,
                abi::Span::new(rgba),
                page,
                page_count,
            )
        })
    }

    /// Emit the audio snapshot. A frame count of zero means unknown duration.
    pub fn audio_info(&mut self, rate: u32, frames: u64, title: &str) -> Result<()> {
        let send = self.audio.ok_or(Failure::Unsupported)?;
        // SAFETY: The callback borrows the title only during this call.
        Failure::from_status(unsafe {
            send(
                self.prefix.context,
                rate,
                frames,
                abi::Span::new(title.as_bytes()),
            )
        })
    }

    /// Emit one batch of stereo frames. An empty batch must mark end of stream.
    pub fn pcm(&mut self, frames: &[[f32; 2]], end: bool) -> Result<()> {
        let send = self.pcm.ok_or(Failure::Unsupported)?;
        let count = u32::try_from(frames.len()).map_err(|_| Failure::Limit)?;
        // SAFETY: The pointer addresses count pairs of contiguous native floats.
        Failure::from_status(unsafe {
            send(
                self.prefix.context,
                frames.as_ptr().cast(),
                count,
                u32::from(end),
            )
        })
    }

    pub fn rgba(&mut self, width: u32, height: u32, stride: u32, rgba: &[u8]) -> Result<()> {
        let send = self.prefix.surface.ok_or(Failure::Unsupported)?;
        // SAFETY: The callback and context are valid for this call. Pixels are borrowed.
        Failure::from_status(unsafe {
            send(
                self.prefix.context,
                width,
                height,
                stride,
                abi::Span::new(rgba),
            )
        })
    }
}

pub trait Viewer {
    const ID: &'static str;
    const VIEWS: u64;
    const PREFETCH: bool = false;
    const CONCURRENT: bool = false;
    const INTERACTIVE: bool = false;
    fn prepare(request: &Request<'_>, output: &mut Output<'_>) -> Result<()>;
    fn prefetch(_request: &Request<'_>, _output: &mut Output<'_>) -> Result<()> {
        Err(Failure::Skip)
    }
    fn open(_request: &Request<'_>) -> Result<Box<dyn Session>> {
        Err(Failure::Unsupported)
    }
}

pub trait Session {
    fn step(
        &mut self,
        request: &Request<'_>,
        event: &abi::Event,
        output: &mut Output<'_>,
    ) -> Result<()>;
}

/// Build the static function table and export the v1 symbol.
#[macro_export]
macro_rules! export_viewer {
    ($viewer:ty) => {
        #[unsafe(no_mangle)]
        extern "C" fn deshcmd_viewer_v1() -> *const $crate::abi::Header {
            static TABLE: $crate::abi::Table = $crate::table::<$viewer>();
            (&raw const TABLE).cast()
        }
    };
}

#[doc(hidden)]
pub const fn table<V: Viewer>() -> abi::Table {
    abi::Table {
        prefix: abi::Prefix {
            header: abi::Header {
                size: size_of::<abi::Table>() as u32,
                major: abi::MAJOR,
                minor: abi::MINOR,
                plugin_id: abi::Span::new(V::ID.as_bytes()),
                required_features: 0,
                optional_features: if V::CONCURRENT { abi::CONCURRENT } else { 0 },
                views: V::VIEWS,
            },
            prepare: Some(render::<V, false>),
        },
        prefetch: if V::PREFETCH {
            Some(render::<V, true>)
        } else {
            None
        },
        open: if V::INTERACTIVE {
            Some(open::<V>)
        } else {
            None
        },
        step: if V::INTERACTIVE { Some(step) } else { None },
        close: if V::INTERACTIVE { Some(close) } else { None },
    }
}

fn boundary(run: impl FnOnce() -> Result<()>) -> u32 {
    match catch_unwind(AssertUnwindSafe(run)) {
        Ok(Ok(())) => abi::OK,
        Ok(Err(failure)) => failure.status(),
        Err(payload) => {
            // A panic payload may itself panic when dropped.
            std::mem::forget(payload);
            abi::ERROR
        }
    }
}

// SAFETY: Callers provide the live writable/readable pointers from the ABI contract.
unsafe fn record<'a, T>(ptr: *const T) -> Result<&'a T> {
    if ptr.is_null()
        || !ptr.is_aligned()
        || unsafe { ptr.cast::<u32>().read() } < size_of::<T>() as u32
    {
        return Err(Failure::Error);
    }
    Ok(unsafe { &*ptr })
}

unsafe fn bytes<'a>(span: abi::Span) -> Result<&'a [u8]> {
    if span.len == 0 {
        return Ok(&[]);
    }
    if span.data.is_null() || span.len > isize::MAX as u64 {
        return Err(Failure::Error);
    }
    Ok(unsafe { std::slice::from_raw_parts(span.data, span.len as usize) })
}

unsafe extern "C" fn render<V: Viewer, const PREFETCH: bool>(
    request: *const abi::Request,
    sink: *const abi::Sink,
) -> u32 {
    boundary(|| {
        // SAFETY: ABI supplies the records for the duration of the call.
        let (request, mut output) = unsafe { (Request::read(request)?, Output::read(sink)?) };
        if request.cancelled() {
            return Err(Failure::Cancelled);
        }
        if PREFETCH {
            V::prefetch(&request, &mut output)
        } else {
            V::prepare(&request, &mut output)
        }
    })
}

unsafe extern "C" fn open<V: Viewer>(
    request: *const abi::Request,
    handle: *mut *mut c_void,
) -> u32 {
    boundary(|| {
        // SAFETY: The request and output slot are live for this call.
        let request = unsafe { Request::read(request)? };
        if handle.is_null() {
            return Err(Failure::Error);
        }
        if request.cancelled() {
            return Err(Failure::Cancelled);
        }
        let session = V::open(&request)?;
        unsafe { handle.write(Box::into_raw(Box::new(session)).cast()) };
        Ok(())
    })
}

unsafe extern "C" fn step(
    handle: *mut c_void,
    request: *const abi::Request,
    event: *const abi::Event,
    sink: *const abi::Sink,
) -> u32 {
    boundary(|| {
        // SAFETY: Host supplies valid records and exclusive access to its session.
        let (request, event, mut output) =
            unsafe { (Request::read(request)?, record(event)?, Output::read(sink)?) };
        if request.cancelled() {
            return Err(Failure::Cancelled);
        }
        let session =
            unsafe { handle.cast::<Box<dyn Session>>().as_mut() }.ok_or(Failure::Error)?;
        session.step(&request, event, &mut output)
    })
}

unsafe extern "C" fn close(handle: *mut c_void) {
    boundary(|| {
        if !handle.is_null() {
            // SAFETY: The handle was returned by open and is closed once.
            drop(unsafe { Box::from_raw(handle.cast::<Box<dyn Session>>()) });
        }
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    type Received = Option<(u32, Vec<u8>, Vec<TextRun>)>;

    unsafe extern "C" fn receive_block(ctx: *mut c_void, kind: u32, text: abi::Span) -> u32 {
        // SAFETY: The test passes a live capture and the SDK supplies a live span.
        unsafe {
            *ctx.cast::<Received>() = Some((kind, bytes(text).unwrap().into(), Vec::new()));
        }
        abi::OK
    }

    unsafe extern "C" fn receive_styled_block(
        ctx: *mut c_void,
        kind: u32,
        text: abi::Span,
        runs: *const TextRun,
        count: u32,
    ) -> u32 {
        // SAFETY: The test passes a live capture and the SDK supplies valid spans.
        unsafe {
            *ctx.cast::<Received>() = Some((
                kind,
                bytes(text).unwrap().into(),
                std::slice::from_raw_parts(runs, count as usize).into(),
            ));
        }
        abi::OK
    }

    #[test]
    fn older_sinks_decline_interaction_without_reading_the_tail() {
        let sink = abi::Sink {
            size: size_of::<abi::Sink>() as u32,
            context: std::ptr::null_mut(),
            block: None,
            surface: None,
        };
        // SAFETY: Only the live prefix is advertised.
        let mut output = unsafe { Output::read(&sink) }.unwrap();
        assert_eq!(output.interaction(0, 0, 1000), Err(Failure::Unsupported));
        assert_eq!(
            output.control(Control::button(3, "Test")),
            Err(Failure::Unsupported)
        );
    }

    #[test]
    fn list_line_uses_styled_sink_only_when_its_tail_is_advertised() {
        let text = "• café";
        let runs = [TextRun {
            start: 4,
            end: 9,
            styles: abi::STRONG,
        }];
        let mut received: Received = None;
        let baseline = abi::Sink {
            size: size_of::<abi::Sink>() as u32,
            context: (&raw mut received).cast(),
            block: Some(receive_block),
            surface: None,
        };
        let mut extended = abi::SinkWithStyles {
            prefix: baseline,
            styled_block: Some(receive_styled_block),
        };
        let emit = |sink| {
            // SAFETY: Both test records are live and their advertised sizes fit.
            unsafe { Output::read(sink) }
                .unwrap()
                .styled_block(Block::ListLine, text, &runs)
                .unwrap();
        };

        emit(&baseline);
        let plain = Some((abi::PARAGRAPH, text.as_bytes().into(), Vec::new()));
        assert_eq!(received.take(), plain);
        emit((&raw const extended).cast());
        assert_eq!(received.take(), plain);

        extended.prefix.size = size_of::<abi::SinkWithStyles>() as u32;
        emit((&raw const extended).cast());
        assert_eq!(
            received.take(),
            Some((abi::LIST_LINE, text.as_bytes().into(), runs.into()))
        );

        extended.styled_block = None;
        emit((&raw const extended).cast());
        assert_eq!(received, plain);
    }
}
