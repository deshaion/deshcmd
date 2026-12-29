//! Quick View v1 native ABI. See the C header for lifetime and threading rules.
use std::ffi::c_void;

pub const SYMBOL: &[u8] = b"deshcmd_viewer_v1\0";
pub const MAJOR: u32 = 1;
pub const MINOR: u32 = 6;
pub const DOCUMENT_BLOCK_BYTES: u64 = 32;

pub type Status = u32;
pub const OK: Status = 0;
pub const SKIP: Status = 1;
pub const UNSUPPORTED: Status = 2;
pub const CANCELLED: Status = 3;
pub const LIMIT: Status = 4;
pub const ERROR: Status = 5;

pub const DOCUMENT: u64 = 1;
/// Host request capability for the extended document text styles.
pub const DOCUMENT_DECORATIONS: u64 = 64;
/// Host request capability for local document image references.
pub const DOCUMENT_IMAGES: u64 = 128;
/// Host request capability for document link destinations.
pub const DOCUMENT_LINKS: u64 = 256;
/// Allows one v1 presentation record before the first document block.
/// See deshcmd_viewer_v1.h for the optional fields and their limits.
pub const DOCUMENT_PRESENTATION: u64 = 512;
/// Host request capability for TeX math runs in document blocks.
pub const DOCUMENT_MATH: u64 = 1 << 10;
pub const PRESENTATION: u32 = 1 << 12;
pub const MAX_PRESENTATION_BYTES: usize = 2048;
pub const SURFACE: u64 = 2;
pub const PAGED_SURFACE: u64 = 4;
pub const AUDIO: u64 = 8;
pub const VIDEO: u64 = 32;
/// Video timestamps and duration use the same 48 kHz units as companion PCM.
pub const VIDEO_RATE: u32 = 48000;
pub const VIDEO_SEEK: u32 = 9;
pub const VIDEO_NEXT: u32 = 10;
pub const INTERACTION: u64 = 16;
pub const CONTROL_BYTES: u64 = 64;
pub const MAX_CONTROLS: u32 = 64;
pub const BUTTON: u32 = 1;
pub const TOGGLE: u32 = 2;
pub const SLIDER: u32 = 3;
pub const LABEL: u32 = 4;
pub const ROW: u32 = 5;
pub const MENU: u32 = 6;
pub const END_MENU: u32 = 7;
pub const TRANSPORT: u32 = 8;
pub const TIMELINE: u32 = 9;
pub const GAIN: u32 = 10;
pub const CLOCK: u32 = 11;
pub const ON_RESIZE: u32 = 1;
pub const ON_POINTER: u32 = 2;
pub const ON_SCROLL: u32 = 4;
pub const KEY_PAGE_UP: u32 = 1;
pub const KEY_PAGE_DOWN: u32 = 2;
pub const KEY_MINUS: u32 = 3;
pub const KEY_PLUS: u32 = 4;
pub const KEY_SPACE: u32 = 5;
pub const KEY_LEFT: u32 = 6;
pub const KEY_RIGHT: u32 = 7;
pub const KEY_UP: u32 = 8;
pub const KEY_DOWN: u32 = 9;
pub const POINTER_CLICK: u32 = 4;
pub const POINTER_DRAG: u32 = 5;
pub const POINTER_RELEASE: u32 = 6;
pub const SCROLL: u32 = 7;
pub const UI_TICK: u32 = 8;
pub const MAX_PCM_FRAMES: u32 = 4096;
/// Absolute source frame index. A tick continues from the previous batch.
pub const SEEK_AUDIO: u64 = 2;
pub const PAGE_METADATA_BYTES: u64 = 8;
/// Absolute, one-based page number for a paged surface.
pub const SHOW_PAGE: u64 = 1;
pub const CONCURRENT: u64 = 1;
pub const UNIX_PATH: u32 = 1;
pub const WINDOWS_PATH: u32 = 2;
pub const PARAGRAPH: u32 = 1;
pub const HEADING: u32 = 2;
pub const CODE: u32 = 3;
pub const LIST_ITEM: u32 = 4;
/// A list item whose text includes its marker and indentation. Styled sink only.
pub const LIST_LINE: u32 = 5;
pub const EMPHASIS: u32 = 1;
pub const STRONG: u32 = 2;
pub const INLINE_CODE: u32 = 4;
pub const STRIKETHROUGH: u32 = 8;
pub const LINK: u32 = 16;
pub const QUOTE: u32 = 32;
pub const RULE: u32 = 64;
/// A paragraph with a single full-span run and UTF-8 'alt NUL destination'.
pub const IMAGE: u32 = 128;
/// Heading level (1–6) in a Heading block's styled runs. Zero uses the default.
pub const HEADING_LEVEL_SHIFT: u32 = 8;
pub const HEADING_LEVEL_MASK: u32 = 7 << HEADING_LEVEL_SHIFT;
/// A visible destination after its LINK-styled label and the literal separator " (".
pub const LINK_TARGET: u32 = 1 << 11;
/// One inline TeX expression, including its dollar delimiters.
pub const INLINE_MATH: u32 = 1 << 13;
/// One display TeX expression with double dollar delimiters, covering a paragraph.
pub const DISPLAY_MATH: u32 = 1 << 14;
pub const ACTION: u32 = 1;
pub const RESIZE: u32 = 2;
pub const TICK: u32 = 3;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Span {
    pub data: *const u8,
    pub len: u64,
}

impl Span {
    pub const fn new(bytes: &[u8]) -> Self {
        Self {
            data: bytes.as_ptr(),
            len: bytes.len() as u64,
        }
    }
}

// SAFETY: The value is a read-only address. Dereferencing it still requires
// the caller to establish lifetime, thread safety and accessible length.
unsafe impl Sync for Span {}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Request {
    pub size: u32,
    pub path_kind: u32,
    pub path: Span,
    pub revision: u64,
    pub width: u32,
    pub height: u32,
    pub scale_milli: u32,
    pub max_bytes: u64,
    pub views: u64,
    pub context: *mut c_void,
    pub is_cancelled: Option<unsafe extern "C" fn(*mut c_void) -> u32>,
}

/// Optional v1.1 tail. Check the prefix size before reading the surface budget.
#[repr(C)]
pub struct RequestWithSurfaceBudget {
    pub prefix: Request,
    pub surface_max_bytes: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControlValue {
    pub action: u64,
    pub value: i64,
}

/// Optional v1.5 tail on PCM steps. Values are borrowed for this call only.
#[repr(C)]
pub struct RequestWithControls {
    pub prefix: RequestWithSurfaceBudget,
    pub values: *const ControlValue,
    pub count: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Event {
    pub size: u32,
    pub kind: u32,
    pub action: u64,
    pub value: i64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Sink {
    pub size: u32,
    pub context: *mut c_void,
    pub block: Option<unsafe extern "C" fn(*mut c_void, u32, Span) -> Status>,
    pub surface: Option<unsafe extern "C" fn(*mut c_void, u32, u32, u32, Span) -> Status>,
}

/// A styled range of UTF-8 bytes within a block.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextRun {
    pub start: u32,
    pub end: u32,
    pub styles: u32,
}

pub type StyledBlock = unsafe extern "C" fn(*mut c_void, u32, Span, *const TextRun, u32) -> Status;

/// Optional v1.2 tail for document.v1. Unstyled text still uses the baseline sink.
#[repr(C)]
pub struct SinkWithStyles {
    pub prefix: Sink,
    pub styled_block: Option<StyledBlock>,
}

pub type PagedSurface = unsafe extern "C" fn(*mut c_void, u32, u32, u32, Span, u32, u32) -> Status;

/// Optional v1.3 tail for paged-surface.v1.
#[repr(C)]
pub struct SinkWithPages {
    pub prefix: SinkWithStyles,
    pub paged_surface: Option<PagedSurface>,
}

pub type AudioInfo = unsafe extern "C" fn(*mut c_void, u32, u64, Span) -> Status;
pub type Pcm = unsafe extern "C" fn(*mut c_void, *const f32, u32, u32) -> Status;

/// Optional v1.4 tail for audio.v1. PCM is stereo at the advertised source rate.
#[repr(C)]
pub struct SinkWithAudio {
    pub prefix: SinkWithPages,
    pub audio_info: Option<AudioInfo>,
    pub pcm: Option<Pcm>,
}

/// Optional v1.5 tail. An interaction declaration precedes its controls.
pub type Interaction = unsafe extern "C" fn(*mut c_void, u32, u32, u32) -> Status;
pub type Control =
    unsafe extern "C" fn(*mut c_void, u32, u64, Span, u32, i64, i64, i64, u32) -> Status;

#[repr(C)]
pub struct SinkWithInteraction {
    pub prefix: SinkWithAudio,
    pub interaction: Option<Interaction>,
    pub control: Option<Control>,
}

pub type VideoPoster = unsafe extern "C" fn(*mut c_void, u64, u32, u32, u32, Span) -> Status;
pub type VideoFrame = unsafe extern "C" fn(*mut c_void, u64, u32, u32, Span) -> Status;

#[repr(C)]
pub struct SinkWithVideo {
    pub prefix: SinkWithInteraction,
    pub video_poster: Option<VideoPoster>,
    pub video_frame: Option<VideoFrame>,
}

pub type Render = unsafe extern "C" fn(*const Request, *const Sink) -> Status;
pub type Open = unsafe extern "C" fn(*const Request, *mut *mut c_void) -> Status;
pub type Step =
    unsafe extern "C" fn(*mut c_void, *const Request, *const Event, *const Sink) -> Status;
pub type Close = unsafe extern "C" fn(*mut c_void);
pub type Query = unsafe extern "C" fn() -> *const Header;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Header {
    pub size: u32,
    pub major: u32,
    pub minor: u32,
    pub plugin_id: Span,
    pub required_features: u64,
    pub optional_features: u64,
    pub views: u64,
}

/// Mandatory v1 prefix. The optional function pointers follow it in Table.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Prefix {
    pub header: Header,
    pub prepare: Option<Render>,
}

#[repr(C)]
pub struct Table {
    pub prefix: Prefix,
    pub prefetch: Option<Render>,
    pub open: Option<Open>,
    pub step: Option<Step>,
    pub close: Option<Close>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn required_and_optional_fields_have_stable_prefixes() {
        assert_eq!(offset_of!(Header, size), 0);
        assert_eq!(offset_of!(Prefix, header), 0);
        assert_eq!(offset_of!(Table, prefix), 0);
        assert_eq!(offset_of!(Table, prefetch), size_of::<Prefix>());
        assert_eq!(offset_of!(RequestWithSurfaceBudget, prefix), 0);
        assert!(offset_of!(RequestWithSurfaceBudget, surface_max_bytes) >= size_of::<Request>());
        assert_eq!(offset_of!(RequestWithControls, prefix), 0);
        assert_eq!(
            offset_of!(RequestWithControls, values),
            size_of::<RequestWithSurfaceBudget>()
        );
        assert_eq!(size_of::<ControlValue>(), 16);
        assert_eq!(offset_of!(Request, size), 0);
        assert_eq!(offset_of!(Event, size), 0);
        assert_eq!(offset_of!(Sink, size), 0);
        assert_eq!(offset_of!(SinkWithStyles, prefix), 0);
        assert_eq!(offset_of!(SinkWithStyles, styled_block), size_of::<Sink>());
        assert_eq!(offset_of!(SinkWithPages, prefix), 0);
        assert_eq!(
            offset_of!(SinkWithPages, paged_surface),
            size_of::<SinkWithStyles>()
        );
        assert_eq!(offset_of!(SinkWithAudio, prefix), 0);
        assert_eq!(
            offset_of!(SinkWithAudio, audio_info),
            size_of::<SinkWithPages>()
        );
        assert_eq!(offset_of!(SinkWithInteraction, prefix), 0);
        assert_eq!(
            offset_of!(SinkWithInteraction, interaction),
            size_of::<SinkWithAudio>()
        );
        assert_eq!(offset_of!(SinkWithVideo, prefix), 0);
        assert_eq!(
            offset_of!(SinkWithVideo, video_poster),
            size_of::<SinkWithInteraction>()
        );
        assert_eq!(size_of::<TextRun>(), 12);
    }
}
