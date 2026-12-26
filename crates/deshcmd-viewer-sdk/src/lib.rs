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

pub struct Request<'a>(&'a abi::Request, u64);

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
        Ok(Self(prefix, surface_max_bytes))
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

pub struct Output<'a>(&'a abi::Sink);

#[repr(u32)]
pub enum Block {
    Paragraph = abi::PARAGRAPH,
    Heading = abi::HEADING,
    Code = abi::CODE,
    ListItem = abi::LIST_ITEM,
}

impl Output<'_> {
    pub fn block(&mut self, kind: Block, text: &str) -> Result<()> {
        let send = self.0.block.ok_or(Failure::Unsupported)?;
        // SAFETY: The callback and context are valid for this call. Text is borrowed.
        Failure::from_status(unsafe {
            send(self.0.context, kind as u32, abi::Span::new(text.as_bytes()))
        })
    }
    pub fn rgba(&mut self, width: u32, height: u32, stride: u32, rgba: &[u8]) -> Result<()> {
        let send = self.0.surface.ok_or(Failure::Unsupported)?;
        // SAFETY: The callback and context are valid for this call. Pixels are borrowed.
        Failure::from_status(unsafe {
            send(self.0.context, width, height, stride, abi::Span::new(rgba))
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
        let (request, mut output) = unsafe { (Request::read(request)?, Output(record(sink)?)) };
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
        let (request, event, mut output) = unsafe {
            (
                Request::read(request)?,
                record(event)?,
                Output(record(sink)?),
            )
        };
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
