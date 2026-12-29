use deshcmd_viewer_sdk::{Block, Failure, Output, Request, Session, Viewer, abi};

struct Fixture;

impl Viewer for Fixture {
    const ID: &'static str = "test.viewer";
    const VIEWS: u64 = abi::DOCUMENT | abi::SURFACE;
    const PREFETCH: bool = true;
    const CONCURRENT: bool = true;
    const INTERACTIVE: bool = true;

    fn prepare(request: &Request<'_>, out: &mut Output<'_>) -> Result<(), Failure> {
        match request.revision() {
            1 => {
                // Even if a plugin ignores a sink error, the host rejects the result.
                let _ = out.rgba(2, 1, 1, &[0]);
                Ok(())
            }
            2 => panic!("fixture panic in prepare"),
            3 => out.rgba(1, 1, 4, &[10, 20, 30, 255]),
            4 => {
                out.block(Block::Paragraph, "partial")?;
                Err(Failure::Unsupported)
            }
            5 => {
                if request.cancelled() { Err(Failure::Cancelled) } else { Err(Failure::Error) }
            }
            6 | 7 => {
                if request.max_bytes() != 512 * 1024 || request.surface_max_bytes() != 1024 * 1024 {
                    return Err(Failure::Error);
                }
                let size = request.max_bytes() - abi::DOCUMENT_BLOCK_BYTES;
                let size = size + u64::from(request.revision() == 7);
                out.block(Block::Paragraph, &"x".repeat(size as usize))
            }
            8 => {
                if request.views() & abi::DOCUMENT_PRESENTATION == 0 {
                    return Err(Failure::Unsupported);
                }
                out.document_style(r#"{"version":1,"font_size":18,"margins":[6,9]}"#)?;
                out.block(Block::Paragraph, "styled")
            }
            _ => {
                let path = request.path()?;
                let name = path.file_name().ok_or(Failure::Error)?;
                out.block(Block::Heading, &name.to_string_lossy())
            }
        }
    }

    fn prefetch(_: &Request<'_>, out: &mut Output<'_>) -> Result<(), Failure> {
        out.block(Block::Paragraph, "warmed")
    }

    fn open(request: &Request<'_>) -> Result<Box<dyn Session>, Failure> {
        Ok(Box::new(FixtureSession(request.path()?)))
    }
}

struct FixtureSession(std::path::PathBuf);

impl Session for FixtureSession {
    fn step(&mut self, _: &Request<'_>, event: &abi::Event, out: &mut Output<'_>) -> Result<(), Failure> {
        out.block(Block::Paragraph, &event.value.to_string())
    }
}

impl Drop for FixtureSession {
    fn drop(&mut self) {
        std::fs::write(&self.0, b"closed").unwrap();
    }
}

#[unsafe(no_mangle)]
extern "C" fn deshcmd_viewer_v1() -> *const abi::Header {
    use std::sync::atomic::{AtomicBool, Ordering};
    static QUERIED: AtomicBool = AtomicBool::new(false);
    static TABLE: abi::Table = deshcmd_viewer_sdk::table::<Fixture>();
    if QUERIED.swap(true, Ordering::Relaxed) {
        return std::ptr::null();
    }
    (&raw const TABLE).cast()
}
