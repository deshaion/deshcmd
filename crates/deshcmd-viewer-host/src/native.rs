//! Worker-side loading and validation for explicitly approved native viewers.
use crate::{Package, Prefetch, read_package};
mod interaction;
mod presentation;
pub use presentation::DocumentStyle;
mod video;
pub use deshcmd_viewer_abi as abi;
pub use deshcmd_viewer_abi::{
    DISPLAY_MATH, EMPHASIS, INLINE_CODE, INLINE_MATH, MAX_PCM_FRAMES, SEEK_AUDIO, SHOW_PAGE,
    STRIKETHROUGH, STRONG, TextRun,
};
pub use interaction::{Control, Interaction};
use libloading::Library;
use std::{
    collections::HashMap,
    ffi::c_void,
    mem::{offset_of, size_of},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    ptr::{self, NonNull},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};
pub use video::{VideoFrame, VideoPoster};

const MAX_DOCUMENT_BYTES: u64 = 512 * 1024;
const MAX_OUTPUT: u64 = 64 * 1024 * 1024;
const MAX_BLOCKS: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadError {
    Cancelled,
    ApprovalChanged,
    RestartRequired,
    LibraryAlias,
    Dependencies(String),
    Io(String),
    Library(String),
    Incompatible(&'static str),
}

#[derive(Debug, PartialEq, Eq)]
pub enum PreviewError {
    Skip,
    Unsupported,
    Cancelled,
    Limit,
    Plugin,
    InvalidOutput,
}

#[derive(Debug, PartialEq, Eq)]
pub enum BlockKind {
    Paragraph,
    Heading,
    Code,
    ListItem,
    ListLine,
    Image(String),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Block {
    pub kind: BlockKind,
    pub text: String,
    pub runs: Vec<TextRun>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageInfo {
    pub number: u32,
    pub count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioInfo {
    pub rate: u32,
    pub frames: u64,
    pub title: String,
}

#[derive(Debug, PartialEq)]
pub enum Snapshot {
    Video(VideoPoster),
    TimedVideo(Option<VideoFrame>),
    Interactive {
        interaction: Interaction,
        content: Box<Snapshot>,
    },
    Audio(AudioInfo),
    Pcm {
        frames: Vec<[f32; 2]>,
        end: bool,
    },
    Document(Vec<Block>),
    StyledDocument {
        style: Box<DocumentStyle>,
        blocks: Vec<Block>,
    },
    Surface {
        width: u32,
        height: u32,
        stride: u32,
        rgba: Vec<u8>,
        page: Option<PageInfo>,
    },
}

pub struct PreviewRequest<'a> {
    pub path: &'a Path,
    pub revision: u64,
    pub width: u32,
    pub height: u32,
    pub scale_milli: u32,
    pub max_bytes: u64,
    pub cancelled: &'a dyn Fn() -> bool,
}

#[derive(Clone, Copy)]
struct Calls {
    prepare: abi::Render,
    prefetch: Option<abi::Render>,
    session: Option<(abi::Open, abi::Step, abi::Close)>,
    views: u64,
    concurrent: bool,
}

struct Resident {
    _library: Library,
    identity: usize,
    calls: Result<Calls, LoadError>,
    fingerprint: String,
    gate: Arc<Gate>,
}

#[derive(Default)]
struct Gate {
    serial: Mutex<()>,
    invalid: AtomicBool,
}

// Retain even incompatible binaries after loading because initialization may
// have started background work. Updates to a loaded path require restarting.
static RESIDENT: OnceLock<Mutex<HashMap<PathBuf, Resident>>> = OnceLock::new();

#[derive(Clone)]
pub struct NativeViewer {
    calls: Calls,
    gate: Arc<Gate>,
    prefetch_enabled: bool,
}

impl NativeViewer {
    /// Revalidate the package immediately before opening its native library.
    ///
    /// # Safety
    /// The caller must trust the native code, its dependencies and the package
    /// location. A fingerprint records approval and cannot provide isolation.
    /// Call on a worker because hashing and library initialization can block.
    pub unsafe fn load(package: &Package, approved_fingerprint: &str) -> Result<Self, LoadError> {
        // SAFETY: This convenience entry point has the same trust requirements.
        unsafe { Self::load_cancellable(package, approved_fingerprint, &|| false) }
    }

    /// Check cancellation before starting native initialization.
    ///
    /// # Safety
    /// The caller must meet the same trust requirements as [Self::load].
    /// Initialization already in progress cannot be interrupted.
    pub unsafe fn load_cancellable(
        package: &Package,
        approved_fingerprint: &str,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Self, LoadError> {
        let check_cancelled = || {
            if cancelled() {
                Err(LoadError::Cancelled)
            } else {
                Ok(())
            }
        };
        check_cancelled()?;

        if package.fingerprint != approved_fingerprint
            || package.directory.canonicalize().ok().as_ref() != Some(&package.directory)
        {
            return Err(LoadError::ApprovalChanged);
        }
        let current = read_package(&package.directory).map_err(|e| LoadError::Io(e.to_string()))?;
        check_cancelled()?;
        if current.fingerprint != approved_fingerprint || current.library != package.library {
            return Err(LoadError::ApprovalChanged);
        }
        let mut libraries = RESIDENT
            .get_or_init(Mutex::default)
            .lock()
            .map_err(|_| LoadError::Library("library registry unavailable".into()))?;
        check_cancelled()?;
        if !libraries.contains_key(&current.library) {
            super::dependencies::validate(&current.library)?;
            check_cancelled()?;
            // SAFETY: The caller explicitly authorizes this native package.
            let (library, identity) = unsafe { open_library(&current.library) }
                .map_err(|e| LoadError::Library(e.to_string()))?;
            if libraries
                .values()
                .any(|resident| resident.identity == identity)
            {
                return Err(LoadError::LibraryAlias);
            }
            // SAFETY: Query the trusted module before publishing any callbacks.
            let calls = unsafe { query_library(&library, &current) };
            libraries.insert(
                current.library.clone(),
                Resident {
                    _library: library,
                    identity,
                    calls,
                    fingerprint: current.fingerprint.clone(),
                    gate: Arc::default(),
                },
            );
        }
        let resident = &libraries[&current.library];
        if resident.fingerprint != current.fingerprint {
            return Err(LoadError::RestartRequired);
        }
        let calls = resident.calls.clone()?;
        let prefetch_enabled =
            current.prefetch == Prefetch::Nearby && calls.concurrent && calls.prefetch.is_some();
        Ok(Self {
            calls,
            gate: Arc::clone(&resident.gate),
            prefetch_enabled,
        })
    }

    pub fn supports_prefetch(&self) -> bool {
        self.prefetch_enabled
    }
    pub fn supports_sessions(&self) -> bool {
        self.calls.session.is_some()
    }

    pub fn prepare(&self, request: &PreviewRequest<'_>) -> Result<Snapshot, PreviewError> {
        self.render(request, Some(1), None, false, |raw, sink| {
            // SAFETY: Both ABI records and callbacks stay live through this call.
            unsafe { (self.calls.prepare)(raw, sink) }
        })
    }

    pub fn prefetch(&self, request: &PreviewRequest<'_>) -> Result<Snapshot, PreviewError> {
        let Some(prefetch) = self.calls.prefetch.filter(|_| self.prefetch_enabled) else {
            return Err(PreviewError::Skip);
        };
        self.render(request, Some(1), None, false, |raw, sink| {
            // SAFETY: Both ABI records and callbacks stay live through this call.
            unsafe { prefetch(raw, sink) }
        })
    }

    pub fn open(&self, request: &PreviewRequest<'_>) -> Result<ViewerSession, PreviewError> {
        let (open, step, close) = self.calls.session.ok_or(PreviewError::Unsupported)?;
        let _lock = self.lock()?;
        let raw = RawRequest::new(request, self.calls.views)?;
        let mut handle = ptr::null_mut();
        // SAFETY: Request and writable output slot are live through the call.
        let record = raw.record();
        let code = unsafe { open((&raw const record).cast(), &mut handle) };
        let handle = NonNull::new(handle);
        let handle = match (status(code), handle) {
            (Ok(()), Some(handle)) => handle,
            (Err(error), None) if error != PreviewError::InvalidOutput => return Err(error),
            _ => {
                self.gate.invalid.store(true, Ordering::Relaxed);
                return Err(PreviewError::InvalidOutput);
            }
        };
        let session = ViewerSession {
            viewer: self.clone(),
            handle,
            step,
            close,
        };
        // Drop the serialization guard before session cleanup can acquire it.
        drop(_lock);
        if cancelled(request) {
            return Err(PreviewError::Cancelled);
        }
        Ok(session)
    }

    fn lock(&self) -> Result<Option<std::sync::MutexGuard<'_, ()>>, PreviewError> {
        let guard = if self.calls.concurrent {
            None
        } else {
            Some(self.gate.serial.lock().map_err(|_| PreviewError::Plugin)?)
        };
        if self.gate.invalid.load(Ordering::Relaxed) {
            return Err(PreviewError::InvalidOutput);
        }
        Ok(guard)
    }

    fn render(
        &self,
        request: &PreviewRequest<'_>,
        expected_page: Option<u32>,
        pcm_settings: Option<&[abi::ControlValue]>,
        video_only: bool,
        call: impl FnOnce(*const abi::Request, *const abi::Sink) -> u32,
    ) -> Result<Snapshot, PreviewError> {
        let _lock = self.lock()?;
        let raw = RawRequest::new(request, self.calls.views)?;
        let pcm_only = pcm_settings.is_some();
        let mut output = Output {
            remaining: raw.budget,
            document_remaining: raw.document_budget(),
            views: if pcm_only {
                abi::AUDIO
            } else if video_only {
                abi::VIDEO
            } else {
                self.calls.views
            },
            dimensions: (request.width, request.height),
            expected_page,
            pcm_only,
            interaction: None,
            snapshot: None,
            failure: None,
        };
        let sink = abi::SinkWithVideo {
            prefix: abi::SinkWithInteraction {
                prefix: abi::SinkWithAudio {
                    prefix: abi::SinkWithPages {
                        prefix: abi::SinkWithStyles {
                            prefix: abi::Sink {
                                size: size_of::<abi::SinkWithVideo>() as u32,
                                context: ptr::from_mut(&mut output).cast(),
                                block: Some(block),
                                surface: Some(surface),
                            },
                            styled_block: Some(styled_block),
                        },
                        paged_surface: Some(paged_surface),
                    },
                    audio_info: Some(audio_info),
                    pcm: Some(pcm),
                },
                interaction: Some(interaction::interaction),
                control: Some(interaction::control),
            },
            video_poster: Some(video::poster),
            video_frame: Some(video::frame),
        };
        let code = {
            let mut prefix = raw.record();
            let values = pcm_settings.unwrap_or_default();
            if pcm_only && self.calls.views & abi::INTERACTION != 0 {
                prefix.prefix.size = size_of::<abi::RequestWithControls>() as u32;
            }
            let record = abi::RequestWithControls {
                prefix,
                values: values.as_ptr(),
                count: values.len() as u32,
            };
            // Preserve the full record provenance for optional suffix readers.
            call((&raw const record).cast(), (&raw const sink).cast())
        };
        let result = match output.failure {
            Some(error) => Err(error),
            None if cancelled(request) => Err(PreviewError::Cancelled),
            None => status(code).and_then(|()| {
                let content = output.snapshot.ok_or(PreviewError::InvalidOutput)?;
                if matches!(&content, Snapshot::StyledDocument { blocks, .. } if blocks.is_empty())
                {
                    return Err(PreviewError::InvalidOutput);
                }
                match output.interaction {
                    Some(ui) => ui.attach(content),
                    None if matches!(content, Snapshot::Video(_)) => {
                        Err(PreviewError::InvalidOutput)
                    }
                    None => Ok(content),
                }
            }),
        };
        if result == Err(PreviewError::InvalidOutput) {
            self.gate.invalid.store(true, Ordering::Relaxed);
        }
        result
    }
}

/// Keep a session on the worker that opened it. Each step is exclusive.
pub struct ViewerSession {
    viewer: NativeViewer,
    handle: NonNull<c_void>,
    step: abi::Step,
    close: abi::Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewerEvent {
    Pointer { kind: u32, x: u32, y: u32 },
    Scroll(i64),
    UiTick,
    VideoSeek(u64),
    VideoNext,
    Action { id: u64, value: i64 },
    Resize,
    Tick,
}

impl ViewerSession {
    pub fn step(
        &mut self,
        request: &PreviewRequest<'_>,
        event: ViewerEvent,
    ) -> Result<Snapshot, PreviewError> {
        self.step_with_controls(request, event, &[])
    }

    /// Supply the latest plugin-defined slider and toggle values to the PCM session.
    pub fn step_with_controls(
        &mut self,
        request: &PreviewRequest<'_>,
        event: ViewerEvent,
        controls: &[abi::ControlValue],
    ) -> Result<Snapshot, PreviewError> {
        if controls.len() > abi::MAX_CONTROLS as usize {
            return Err(PreviewError::Limit);
        }
        let (kind, action, value) = match event {
            ViewerEvent::Action { id, value } => (abi::ACTION, id, value),
            ViewerEvent::Pointer { kind, x, y }
                if matches!(
                    kind,
                    abi::POINTER_CLICK | abi::POINTER_DRAG | abi::POINTER_RELEASE
                ) =>
            {
                (kind, u64::from(x), i64::from(y))
            }
            ViewerEvent::Pointer { .. } => return Err(PreviewError::Unsupported),
            ViewerEvent::Scroll(delta) => (abi::SCROLL, 0, delta),
            ViewerEvent::VideoSeek(ticks) => (
                abi::VIDEO_SEEK,
                0,
                i64::try_from(ticks).map_err(|_| PreviewError::Limit)?,
            ),
            ViewerEvent::VideoNext => (abi::VIDEO_NEXT, 0, 0),
            ViewerEvent::UiTick => (abi::UI_TICK, 0, 0),
            ViewerEvent::Resize => (abi::RESIZE, 0, 0),
            ViewerEvent::Tick => (abi::TICK, 0, 0),
        };
        let event = abi::Event {
            size: size_of::<abi::Event>() as u32,
            kind,
            action,
            value,
        };
        let expected_page = (kind == abi::ACTION && action == abi::SHOW_PAGE)
            .then(|| u32::try_from(value).unwrap_or(0));
        let pcm_only = self.viewer.calls.views & (abi::AUDIO | abi::VIDEO) != 0
            && (kind == abi::TICK || kind == abi::ACTION && action == abi::SEEK_AUDIO);
        let video_only = matches!(kind, abi::VIDEO_SEEK | abi::VIDEO_NEXT);
        if video_only && self.viewer.calls.views & abi::VIDEO == 0 {
            return Err(PreviewError::Unsupported);
        }
        self.viewer.render(
            request,
            expected_page,
            pcm_only.then_some(controls),
            video_only,
            |raw, sink| {
                // SAFETY: The records are live and this caller exclusively owns the handle.
                unsafe { (self.step)(self.handle.as_ptr(), raw, &event, sink) }
            },
        )
    }
}

impl Drop for ViewerSession {
    fn drop(&mut self) {
        let _serial = (!self.viewer.calls.concurrent).then(|| {
            self.viewer
                .gate
                .serial
                .lock()
                .unwrap_or_else(|e| e.into_inner())
        });
        // SAFETY: This handle was returned by open and is owned by this session.
        unsafe { (self.close)(self.handle.as_ptr()) };
    }
}

#[cfg(windows)]
unsafe fn open_library(path: &Path) -> Result<(Library, usize), libloading::Error> {
    use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library as WindowsLibrary};
    // SAFETY: The approved viewer is absolute. Imports use the OS runtime search.
    let library = unsafe { WindowsLibrary::load_with_flags(path, LOAD_LIBRARY_SEARCH_SYSTEM32) }?;
    let handle = library.into_raw();
    // SAFETY: Restore ownership of the live handle returned by into_raw.
    Ok((
        unsafe { WindowsLibrary::from_raw(handle) }.into(),
        handle as usize,
    ))
}

#[cfg(unix)]
unsafe fn open_library(path: &Path) -> Result<(Library, usize), libloading::Error> {
    use libloading::os::unix::{Library as UnixLibrary, RTLD_LOCAL, RTLD_NOW};
    // SAFETY: Caller approves the package and dependency validation succeeded.
    let library = unsafe { UnixLibrary::open(Some(path), RTLD_NOW | RTLD_LOCAL) }?;
    let handle = library.into_raw();
    // SAFETY: Restore ownership of the live handle returned by into_raw.
    Ok((
        unsafe { UnixLibrary::from_raw(handle) }.into(),
        handle as usize,
    ))
}

unsafe fn query_library(library: &Library, package: &Package) -> Result<Calls, LoadError> {
    // SAFETY: The agreed symbol has the v1 query signature and returns a static table.
    let query = unsafe { library.get::<abi::Query>(abi::SYMBOL) }
        .map_err(|e| LoadError::Library(e.to_string()))?;
    unsafe { read_table(query(), package) }
}

unsafe fn read_table(table: *const abi::Header, package: &Package) -> Result<Calls, LoadError> {
    if table.is_null() || !table.cast::<abi::Prefix>().is_aligned() {
        return Err(LoadError::Incompatible("missing or unaligned table"));
    }
    // SAFETY: The query contract guarantees that at least the size is readable.
    let size = unsafe { table.cast::<u32>().read() } as usize;
    if size < size_of::<abi::Prefix>() {
        return Err(LoadError::Incompatible("short table"));
    }
    // SAFETY: This read is within the advertised mandatory prefix.
    let prefix = unsafe { table.cast::<abi::Prefix>().read() };
    let header = prefix.header;
    if header.major != abi::MAJOR || header.required_features & !abi::CONCURRENT != 0 {
        return Err(LoadError::Incompatible(
            "unsupported ABI or required feature",
        ));
    }
    if header.plugin_id.len != package.id.len() as u64 || header.plugin_id.data.is_null()
        // SAFETY: Plugin supplies the ID bytes as part of its static table.
        || unsafe { span(header.plugin_id) } != package.id.as_bytes()
    {
        return Err(LoadError::Incompatible("plugin ID mismatch"));
    }
    let mut views = 0;
    for view in &package.views {
        views |= match view.as_str() {
            "document.v1" => abi::DOCUMENT,
            "surface.v1" => abi::SURFACE,
            "paged-surface.v1" => abi::PAGED_SURFACE,
            "audio.v1" if header.minor >= 4 => abi::AUDIO,
            "video.v1" if header.minor >= 6 => abi::VIDEO,
            "interaction.v1" if header.minor >= 5 => abi::INTERACTION,
            _ => 0,
        };
    }
    views &= header.views;
    if views & abi::INTERACTION == 0 {
        views &= !abi::VIDEO;
    }
    if views & !abi::INTERACTION == 0 {
        return Err(LoadError::Incompatible("no shared view format"));
    }
    let prepare = prefix
        .prepare
        .ok_or(LoadError::Incompatible("missing prepare function"))?;
    // SAFETY: Every optional read is bounded by the advertised size.
    let (prefetch, open, step, close) = unsafe {
        (
            optional::<abi::Render>(table, size, offset_of!(abi::Table, prefetch)),
            optional::<abi::Open>(table, size, offset_of!(abi::Table, open)),
            optional::<abi::Step>(table, size, offset_of!(abi::Table, step)),
            optional::<abi::Close>(table, size, offset_of!(abi::Table, close)),
        )
    };
    let session = match (open, step, close) {
        (None, None, None) => None,
        (Some(open), Some(step), Some(close)) => Some((open, step, close)),
        _ => return Err(LoadError::Incompatible("incomplete session functions")),
    };
    if views & (abi::PAGED_SURFACE | abi::AUDIO | abi::INTERACTION | abi::VIDEO) != 0
        && session.is_none()
    {
        return Err(LoadError::Incompatible(
            "interactive view requires session functions",
        ));
    }
    Ok(Calls {
        prepare,
        prefetch,
        session,
        views,
        concurrent: (header.required_features | header.optional_features) & abi::CONCURRENT != 0,
    })
}

unsafe fn optional<T: Copy>(table: *const abi::Header, size: usize, offset: usize) -> Option<T> {
    (size >= offset + size_of::<Option<T>>())
        .then(|| {
            // SAFETY: The field is fully present at its ABI-defined aligned offset.
            unsafe { table.cast::<u8>().add(offset).cast::<Option<T>>().read() }
        })
        .flatten()
}

fn status(code: u32) -> Result<(), PreviewError> {
    match code {
        abi::OK => Ok(()),
        abi::SKIP => Err(PreviewError::Skip),
        abi::UNSUPPORTED => Err(PreviewError::Unsupported),
        abi::CANCELLED => Err(PreviewError::Cancelled),
        abi::LIMIT => Err(PreviewError::Limit),
        abi::ERROR => Err(PreviewError::Plugin),
        _ => Err(PreviewError::InvalidOutput),
    }
}

struct RawRequest<'a> {
    request: &'a PreviewRequest<'a>,
    path: Vec<u8>,
    path_kind: u32,
    budget: u64,
    views: u64,
}

impl<'a> RawRequest<'a> {
    fn new(request: &'a PreviewRequest<'a>, views: u64) -> Result<Self, PreviewError> {
        if cancelled(request) {
            return Err(PreviewError::Cancelled);
        }
        #[cfg(unix)]
        let (path, path_kind) = (
            request.path.as_os_str().as_encoded_bytes().to_vec(),
            abi::UNIX_PATH,
        );
        #[cfg(windows)]
        let (path, path_kind) = {
            use std::os::windows::ffi::OsStrExt;
            (
                request
                    .path
                    .as_os_str()
                    .encode_wide()
                    .flat_map(u16::to_le_bytes)
                    .collect(),
                abi::WINDOWS_PATH,
            )
        };
        Ok(Self {
            request,
            path,
            path_kind,
            budget: request.max_bytes.min(MAX_OUTPUT),
            views,
        })
    }

    fn document_budget(&self) -> u64 {
        self.budget.min(MAX_DOCUMENT_BYTES)
    }

    fn record(&self) -> abi::RequestWithSurfaceBudget {
        let prefix = abi::Request {
            size: size_of::<abi::RequestWithSurfaceBudget>() as u32,
            path_kind: self.path_kind,
            path: abi::Span::new(&self.path),
            revision: self.request.revision,
            width: self.request.width,
            height: self.request.height,
            scale_milli: self.request.scale_milli,
            max_bytes: if self.views & abi::DOCUMENT != 0 {
                self.document_budget()
            } else {
                self.budget
            },
            views: self.views
                | if self.views & abi::DOCUMENT != 0 {
                    abi::DOCUMENT_DECORATIONS
                        | abi::DOCUMENT_IMAGES
                        | abi::DOCUMENT_LINKS
                        | abi::DOCUMENT_PRESENTATION
                        | abi::DOCUMENT_MATH
                } else {
                    0
                },
            context: ptr::from_ref(self.request).cast_mut().cast(),
            is_cancelled: Some(check_cancelled),
        };
        abi::RequestWithSurfaceBudget {
            prefix,
            surface_max_bytes: self.budget,
        }
    }
}

fn cancelled(request: &PreviewRequest<'_>) -> bool {
    guarded(|| (request.cancelled)()).unwrap_or(true)
}

fn guarded<T>(run: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(run))
        .map_err(std::mem::forget)
        .ok()
}

unsafe extern "C" fn check_cancelled(context: *mut c_void) -> u32 {
    // SAFETY: The host created the context and keeps the request alive.
    u32::from(cancelled(unsafe { &*context.cast::<PreviewRequest<'_>>() }))
}

struct Output {
    remaining: u64,
    document_remaining: u64,
    views: u64,
    dimensions: (u32, u32),
    expected_page: Option<u32>,
    pcm_only: bool,
    interaction: Option<Interaction>,
    snapshot: Option<Snapshot>,
    failure: Option<PreviewError>,
}

impl Output {
    fn write(
        &mut self,
        cost: u64,
        document: bool,
        emit: impl FnOnce(&mut Option<Snapshot>) -> Result<(), PreviewError>,
    ) -> u32 {
        if self.failure.is_some() {
            return abi::ERROR;
        }
        let result = if cost > self.remaining || document && cost > self.document_remaining {
            Err(PreviewError::Limit)
        } else {
            guarded(|| emit(&mut self.snapshot)).unwrap_or(Err(PreviewError::InvalidOutput))
        };
        match result {
            Ok(()) => {
                self.remaining -= cost;
                if document {
                    self.document_remaining -= cost;
                }
                abi::OK
            }
            Err(error) => {
                let code = if error == PreviewError::Limit {
                    abi::LIMIT
                } else {
                    abi::ERROR
                };
                self.failure = Some(error);
                code
            }
        }
    }
}

unsafe fn span<'a>(bytes: abi::Span) -> &'a [u8] {
    if bytes.len == 0 {
        return &[];
    }
    // SAFETY: Caller validated the bounds and the ABI requires live readable bytes.
    unsafe { std::slice::from_raw_parts(bytes.data, bytes.len as usize) }
}

unsafe extern "C" fn block(context: *mut c_void, tag: u32, bytes: abi::Span) -> u32 {
    // SAFETY: Same context and span as write_block, with no runs.
    unsafe { write_block(context, tag, bytes, ptr::null(), 0, false) }
}

unsafe extern "C" fn styled_block(
    context: *mut c_void,
    tag: u32,
    bytes: abi::Span,
    runs: *const TextRun,
    count: u32,
) -> u32 {
    // SAFETY: The ABI supplies the live context and borrowed spans.
    unsafe { write_block(context, tag, bytes, runs, count, true) }
}

unsafe fn write_block(
    context: *mut c_void,
    tag: u32,
    bytes: abi::Span,
    runs: *const TextRun,
    count: u32,
    styled: bool,
) -> u32 {
    // SAFETY: The host supplies this context for sequential callbacks during render.
    let output = unsafe { &mut *context.cast::<Output>() };
    let supported = output.views & abi::DOCUMENT != 0;
    output.write(
        bytes
            .len
            .saturating_add(abi::DOCUMENT_BLOCK_BYTES)
            .saturating_add(u64::from(count) * size_of::<TextRun>() as u64),
        true,
        |snapshot| {
            let kind = match tag {
                abi::PARAGRAPH => BlockKind::Paragraph,
                abi::HEADING => BlockKind::Heading,
                abi::CODE => BlockKind::Code,
                abi::LIST_ITEM => BlockKind::ListItem,
                abi::LIST_LINE if styled => BlockKind::ListLine,
                _ => return Err(PreviewError::InvalidOutput),
            };
            if !supported || (bytes.len != 0 && bytes.data.is_null()) {
                return Err(PreviewError::InvalidOutput);
            }
            // SAFETY: The byte span passed size and null checks.
            let text = std::str::from_utf8(unsafe { span(bytes) })
                .map_err(|_| PreviewError::InvalidOutput)?;
            let runs = if count == 0 {
                &[]
            } else {
                if runs.is_null() || !runs.is_aligned() {
                    return Err(PreviewError::InvalidOutput);
                }
                // SAFETY: The budget bounds count and the ABI requires live aligned runs.
                unsafe { std::slice::from_raw_parts(runs, count as usize) }
            };
            if let [run] = runs
                && run.styles == abi::PRESENTATION
            {
                if snapshot.is_some()
                    || kind != BlockKind::Paragraph
                    || run.start != 0
                    || run.end as usize != text.len()
                {
                    return Err(PreviewError::InvalidOutput);
                }
                *snapshot = Some(Snapshot::StyledDocument {
                    style: Box::new(DocumentStyle::parse(text)?),
                    blocks: Vec::new(),
                });
                return Ok(());
            }
            let blocks = match snapshot.get_or_insert_with(|| Snapshot::Document(Vec::new())) {
                Snapshot::Document(blocks) | Snapshot::StyledDocument { blocks, .. } => blocks,
                _ => return Err(PreviewError::InvalidOutput),
            };
            if blocks.len() == MAX_BLOCKS {
                return Err(PreviewError::Limit);
            }
            if let [run] = runs
                && run.styles == abi::IMAGE
            {
                let Some((alt, destination)) = text.split_once('\0') else {
                    return Err(PreviewError::InvalidOutput);
                };
                if kind != BlockKind::Paragraph
                    || run.start != 0
                    || run.end as usize != text.len()
                    || destination.contains('\0')
                {
                    return Err(PreviewError::InvalidOutput);
                }
                blocks.push(Block {
                    kind: BlockKind::Image(destination.to_owned()),
                    text: alt.to_owned(),
                    runs: Vec::new(),
                });
                return Ok(());
            }
            let styles = EMPHASIS
                | STRONG
                | INLINE_CODE
                | STRIKETHROUGH
                | abi::LINK
                | abi::QUOTE
                | abi::RULE
                | abi::HEADING_LEVEL_MASK
                | abi::LINK_TARGET
                | INLINE_MATH
                | DISPLAY_MATH;
            let mut end = 0;
            for run in runs {
                let level = (run.styles & abi::HEADING_LEVEL_MASK) >> abi::HEADING_LEVEL_SHIFT;
                if run.start < end
                    || run.start >= run.end
                    || !text.is_char_boundary(run.start as usize)
                    || !text.is_char_boundary(run.end as usize)
                    || run.styles == 0
                    || run.styles & !styles != 0
                    || (run.styles & INLINE_MATH != 0 && kind == BlockKind::Code)
                    || (run.styles & DISPLAY_MATH != 0
                        && (run.styles != DISPLAY_MATH
                            || kind != BlockKind::Paragraph
                            || run.start != 0
                            || run.end as usize != text.len()))
                    || level > 6
                    || (level != 0 && kind != BlockKind::Heading)
                {
                    return Err(PreviewError::InvalidOutput);
                }
                end = run.end;
            }
            blocks.push(Block {
                kind,
                text: text.to_owned(),
                runs: runs.to_vec(),
            });
            Ok(())
        },
    )
}

unsafe extern "C" fn audio_info(
    context: *mut c_void,
    rate: u32,
    frames: u64,
    title: abi::Span,
) -> u32 {
    // SAFETY: The host supplies this context during render.
    let output = unsafe { &mut *context.cast::<Output>() };
    let supported = output.views & abi::AUDIO != 0 && !output.pcm_only;
    output.write(title.len.saturating_add(16), false, |snapshot| {
        if !supported
            || snapshot.is_some()
            || !(8000..=192000).contains(&rate)
            || frames > i64::MAX as u64
            || title.len > 4096
            || title.len != 0 && title.data.is_null()
        {
            return Err(PreviewError::InvalidOutput);
        }
        // SAFETY: Length and pointer have been checked against the ABI contract.
        let title =
            std::str::from_utf8(unsafe { span(title) }).map_err(|_| PreviewError::InvalidOutput)?;
        *snapshot = Some(Snapshot::Audio(AudioInfo {
            rate,
            frames,
            title: title.into(),
        }));
        Ok(())
    })
}

unsafe extern "C" fn pcm(context: *mut c_void, samples: *const f32, count: u32, end: u32) -> u32 {
    // SAFETY: The host supplies this context during render.
    let output = unsafe { &mut *context.cast::<Output>() };
    let supported = output.pcm_only;
    output.write(u64::from(count) * 8, false, |snapshot| {
        if !supported
            || snapshot.is_some()
            || count > abi::MAX_PCM_FRAMES
            || end > 1
            || count == 0 && end == 0
            || count != 0 && (samples.is_null() || !samples.is_aligned())
        {
            return Err(PreviewError::InvalidOutput);
        }
        let frames = if count == 0 {
            &[]
        } else {
            // SAFETY: The ABI requires a live array of count stereo pairs.
            unsafe { std::slice::from_raw_parts(samples.cast::<[f32; 2]>(), count as usize) }
        };
        if frames
            .iter()
            .flatten()
            .any(|sample| !(-1.0..=1.0).contains(sample))
        {
            return Err(PreviewError::InvalidOutput);
        }
        *snapshot = Some(Snapshot::Pcm {
            frames: frames.to_vec(),
            end: end != 0,
        });
        Ok(())
    })
}

unsafe extern "C" fn surface(
    context: *mut c_void,
    width: u32,
    height: u32,
    stride: u32,
    bytes: abi::Span,
) -> u32 {
    // SAFETY: Context and span come from this synchronous ABI call.
    unsafe { write_surface(context, width, height, stride, bytes, None) }
}

unsafe extern "C" fn paged_surface(
    context: *mut c_void,
    width: u32,
    height: u32,
    stride: u32,
    bytes: abi::Span,
    number: u32,
    count: u32,
) -> u32 {
    // SAFETY: Context and span come from this synchronous ABI call.
    unsafe {
        write_surface(
            context,
            width,
            height,
            stride,
            bytes,
            Some(PageInfo { number, count }),
        )
    }
}

unsafe fn write_surface(
    context: *mut c_void,
    width: u32,
    height: u32,
    stride: u32,
    bytes: abi::Span,
    page: Option<PageInfo>,
) -> u32 {
    // SAFETY: The host supplies this context for sequential callbacks during render.
    let output = unsafe { &mut *context.cast::<Output>() };
    let (max_width, max_height) = output.dimensions;
    let view = if page.is_some() {
        abi::PAGED_SURFACE
    } else {
        abi::SURFACE
    };
    let supported = output.views & view != 0;
    let expected_page = output.expected_page;
    let budget = bytes
        .len
        .saturating_add(page.map_or(0, |_| abi::PAGE_METADATA_BYTES));
    output.write(budget, false, |snapshot| {
        if !supported
            || page.is_some_and(|page| {
                page.number == 0
                    || page.number > page.count
                    || expected_page.is_some_and(|number| page.number != number)
            })
            || snapshot.is_some()
            || width == 0
            || height == 0
            || width > max_width
            || height > max_height
            || width.checked_mul(4) != Some(stride)
            || u64::from(stride) * u64::from(height) != bytes.len
            || bytes.data.is_null()
        {
            return Err(PreviewError::InvalidOutput);
        }
        // SAFETY: Tight RGBA stride, expected size and budget have been checked.
        *snapshot = Some(Snapshot::Surface {
            width,
            height,
            stride,
            rgba: unsafe { span(bytes) }.to_vec(),
            page,
        });
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" fn prepare(_: *const abi::Request, _: *const abi::Sink) -> u32 {
        abi::SKIP
    }

    #[test]
    fn pcm_is_bounded_and_only_accepted_in_audio_steps() {
        let emit = |pcm_only, samples: &[[f32; 2]], end, budget| {
            let mut output = Output {
                remaining: budget,
                document_remaining: budget,
                views: abi::AUDIO,
                dimensions: (0, 0),
                expected_page: None,
                pcm_only,
                interaction: None,
                snapshot: None,
                failure: None,
            };
            // SAFETY: The context and all advertised sample pairs are live.
            unsafe {
                pcm(
                    ptr::from_mut(&mut output).cast(),
                    samples.as_ptr().cast(),
                    samples.len() as u32,
                    end,
                );
            }
            output
                .failure
                .map_or_else(|| Ok(output.snapshot.unwrap()), Err)
        };
        let samples = [[0.5, -0.5]];
        assert_eq!(
            emit(true, &samples, 0, 8),
            Ok(Snapshot::Pcm {
                frames: samples.to_vec(),
                end: false
            })
        );
        assert_eq!(
            emit(false, &samples, 0, 8),
            Err(PreviewError::InvalidOutput)
        );
        assert_eq!(
            emit(true, &[[f32::NAN, 0.]], 0, 8),
            Err(PreviewError::InvalidOutput)
        );
        assert_eq!(emit(true, &samples, 0, 7), Err(PreviewError::Limit));
        assert_eq!(emit(true, &[], 0, 0), Err(PreviewError::InvalidOutput));
        assert_eq!(
            emit(true, &[], 1, 0),
            Ok(Snapshot::Pcm {
                frames: vec![],
                end: true
            })
        );
        let oversized = vec![[0.; 2]; abi::MAX_PCM_FRAMES as usize + 1];
        assert_eq!(
            emit(true, &oversized, 0, 65536),
            Err(PreviewError::InvalidOutput)
        );
    }

    #[test]
    fn validates_styled_ranges_and_charges_their_bytes() {
        let text = "aéz";
        let cost = text.len() as u64 + abi::DOCUMENT_BLOCK_BYTES + 2 * size_of::<TextRun>() as u64;
        let valid = [
            TextRun {
                start: 0,
                end: 1,
                styles: STRONG,
            },
            TextRun {
                start: 1,
                end: 3,
                styles: EMPHASIS | INLINE_CODE,
            },
        ];
        let validate = |kind, runs: &[TextRun], budget| {
            let mut output = Output {
                remaining: budget,
                document_remaining: budget,
                views: abi::DOCUMENT,
                dimensions: (1, 1),
                expected_page: None,
                pcm_only: false,
                interaction: None,
                snapshot: None,
                failure: None,
            };
            // SAFETY: The context, text and run storage are valid during the callback.
            unsafe {
                styled_block(
                    ptr::from_mut(&mut output).cast(),
                    kind,
                    abi::Span::new(text.as_bytes()),
                    runs.as_ptr(),
                    runs.len() as u32,
                )
            };
            output.failure
        };
        assert_eq!(validate(abi::PARAGRAPH, &valid, cost), None);
        assert_eq!(
            validate(abi::PARAGRAPH, &valid, cost - 1),
            Some(PreviewError::Limit)
        );
        let heading = TextRun {
            styles: 2 << abi::HEADING_LEVEL_SHIFT,
            ..valid[0]
        };
        assert_eq!(validate(abi::HEADING, &[heading], cost), None);
        assert_eq!(
            validate(abi::PARAGRAPH, &[heading], cost),
            Some(PreviewError::InvalidOutput)
        );
        let link = TextRun {
            styles: abi::LINK | abi::QUOTE,
            ..valid[0]
        };
        assert_eq!(validate(abi::PARAGRAPH, &[link], cost), None);
        let inline = TextRun {
            styles: INLINE_MATH,
            ..valid[1]
        };
        assert_eq!(validate(abi::PARAGRAPH, &[inline], cost), None);
        let display = TextRun {
            start: 0,
            end: text.len() as u32,
            styles: DISPLAY_MATH,
        };
        assert_eq!(validate(abi::PARAGRAPH, &[display], cost), None);
        assert_eq!(
            validate(
                abi::PARAGRAPH,
                &[TextRun {
                    start: 1,
                    ..display
                }],
                cost
            ),
            Some(PreviewError::InvalidOutput)
        );
        for bad in [
            TextRun {
                start: 0,
                ..valid[1]
            },
            TextRun {
                start: 2,
                ..valid[1]
            },
            TextRun {
                end: 100,
                ..valid[1]
            },
            TextRun {
                styles: u32::MAX,
                ..valid[1]
            },
        ] {
            assert_eq!(
                validate(abi::PARAGRAPH, &[valid[0], bad], cost),
                Some(PreviewError::InvalidOutput)
            );
        }
    }

    #[test]
    fn validates_page_numbers_and_charges_page_metadata() {
        let emit = |number, count, budget| {
            let mut output = Output {
                remaining: budget,
                document_remaining: budget,
                views: abi::PAGED_SURFACE,
                dimensions: (1, 1),
                expected_page: Some(2),
                pcm_only: false,
                interaction: None,
                snapshot: None,
                failure: None,
            };
            // SAFETY: Both the context and pixel span are live for this call.
            unsafe {
                paged_surface(
                    ptr::from_mut(&mut output).cast(),
                    1,
                    1,
                    4,
                    abi::Span::new(&[255; 4]),
                    number,
                    count,
                )
            };
            (output.failure, output.snapshot)
        };
        let cost = 4 + abi::PAGE_METADATA_BYTES;
        assert_eq!(emit(2, 2, cost - 1), (Some(PreviewError::Limit), None));
        for (number, count) in [(0, 2), (2, 1), (1, 2)] {
            assert_eq!(
                emit(number, count, cost),
                (Some(PreviewError::InvalidOutput), None)
            );
        }
        assert!(matches!(
            emit(2, 2, cost),
            (
                None,
                Some(Snapshot::Surface {
                    page: Some(PageInfo {
                        number: 2,
                        count: 2
                    }),
                    ..
                })
            )
        ));
    }

    #[test]
    fn negotiates_short_prefixes_and_newer_minor_versions() {
        let package = Package {
            id: "test.viewer".into(),
            version: "1".into(),
            directory: PathBuf::new(),
            library: PathBuf::new(),
            extensions: vec!["md".into()],
            views: vec!["document.v1".into()],
            prefetch: Prefetch::Off,
            fingerprint: String::new(),
        };
        let mut prefix = abi::Prefix {
            header: abi::Header {
                size: size_of::<abi::Prefix>() as u32,
                major: abi::MAJOR,
                minor: abi::MINOR + 1,
                plugin_id: abi::Span::new(package.id.as_bytes()),
                required_features: 0,
                optional_features: 1 << 63,
                views: abi::DOCUMENT,
            },
            prepare: Some(prepare),
        };
        // SAFETY: The advertised size fits the provided allocation.
        let calls = unsafe { read_table((&raw const prefix).cast(), &package) }.unwrap();
        assert!(calls.prefetch.is_none() && calls.session.is_none() && !calls.concurrent);
        prefix.header.required_features = 1 << 63;
        assert!(matches!(
            unsafe { read_table((&raw const prefix).cast(), &package) },
            Err(LoadError::Incompatible(_))
        ));
        prefix.header.required_features = 0;
        prefix.header.size = size_of::<abi::Header>() as u32;
        assert!(matches!(
            unsafe { read_table((&raw const prefix).cast(), &package) },
            Err(LoadError::Incompatible("short table"))
        ));
    }
    #[test]
    fn malformed_open_quarantines_all_handles() {
        unsafe extern "C" fn null_handle(_: *const abi::Request, _: *mut *mut c_void) -> u32 {
            abi::OK
        }

        unsafe extern "C" fn unknown_status(_: *const abi::Request, _: *mut *mut c_void) -> u32 {
            99
        }

        unsafe extern "C" fn step(
            _: *mut c_void,
            _: *const abi::Request,
            _: *const abi::Event,
            _: *const abi::Sink,
        ) -> u32 {
            abi::OK
        }

        unsafe extern "C" fn close(_: *mut c_void) {}

        let request = PreviewRequest {
            path: Path::new("sample.md"),
            revision: 0,
            width: 1,
            height: 1,
            scale_milli: 1000,
            max_bytes: 4096,
            cancelled: &|| false,
        };
        for open in [null_handle as abi::Open, unknown_status as abi::Open] {
            let calls = Calls {
                prepare,
                prefetch: Some(prepare),
                session: Some((open, step, close)),
                views: abi::DOCUMENT,
                concurrent: true,
            };
            let first = NativeViewer {
                calls,
                gate: Arc::default(),
                prefetch_enabled: true,
            };
            let second = NativeViewer {
                calls,
                gate: Arc::clone(&first.gate),
                prefetch_enabled: true,
            };
            assert!(matches!(
                first.open(&request),
                Err(PreviewError::InvalidOutput)
            ));
            assert!(matches!(
                second.open(&request),
                Err(PreviewError::InvalidOutput)
            ));
            assert_eq!(second.prepare(&request), Err(PreviewError::InvalidOutput));
            assert_eq!(second.prefetch(&request), Err(PreviewError::InvalidOutput));
        }
    }
}
