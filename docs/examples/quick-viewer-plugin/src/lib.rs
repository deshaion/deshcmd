use deshcmd_viewer_sdk::{Block, Failure, Output, Request, Viewer, abi, export_viewer};
use std::{fs::File, io::Read};

struct Example;

impl Viewer for Example {
    const ID: &'static str = "org.deshcmd.example";
    const VIEWS: u64 = abi::DOCUMENT;
    const PREFETCH: bool = true;
    const CONCURRENT: bool = true;

    fn prepare(request: &Request<'_>, output: &mut Output<'_>) -> Result<(), Failure> {
        let path = request.path()?;
        let mut file = File::open(&path).map_err(|_| Failure::Error)?.take(4097);
        let mut bytes = Vec::new();
        let mut chunk = [0; 1024];
        loop {
            if request.cancelled() {
                return Err(Failure::Cancelled);
            }
            let n = file.read(&mut chunk).map_err(|_| Failure::Error)?;
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&chunk[..n]);
        }
        if bytes.len() > 4096 {
            return Err(Failure::Limit);
        }
        let text = std::str::from_utf8(&bytes).map_err(|_| Failure::Unsupported)?;
        output.block(Block::Heading, "Quick View example")?;
        output.block(Block::Paragraph, "This preview was rendered by DeshCmd.")?;
        output.block(Block::Code, text)?;
        output.block(Block::ListItem, "Try moving between two .qvdemo files.")
    }

    fn prefetch(request: &Request<'_>, output: &mut Output<'_>) -> Result<(), Failure> {
        let size = std::fs::metadata(request.path()?)
            .map_err(|_| Failure::Skip)?
            .len();
        if size > 4096 {
            return Err(Failure::Skip);
        }
        Self::prepare(request, output)
    }
}

export_viewer!(Example);
