//! A file histogram with two views. No UI framework or host dependency.
use deshcmd_viewer_sdk::{
    Block, Control, Failure, Output, Request, Session, Viewer, abi, export_viewer,
};
use std::{fs::File, io::Read};

type Result<T> = std::result::Result<T, Failure>;
const PREVIOUS: u64 = 10;
const NEXT: u64 = 11;
const SELECT: u64 = 12;
const ANIMATE: u64 = 13;
const CHART: u64 = 14;
const DETAILS: u64 = 15;
const WIDTH: usize = 512;
const HEIGHT: usize = 180;

#[derive(Default)]
struct Plot {
    counts: Vec<u32>,
    selected: usize,
    animate: bool,
    details: bool,
}

impl Viewer for Plot {
    const ID: &'static str = "dev.deshhub.deshcmd.byteplot";
    const VIEWS: u64 = abi::DOCUMENT | abi::SURFACE | abi::INTERACTION;
    const INTERACTIVE: bool = true;
    const PREFETCH: bool = true;
    const CONCURRENT: bool = true;

    fn prepare(request: &Request<'_>, output: &mut Output<'_>) -> Result<()> {
        Self::read(request)?.draw(request, output)
    }

    fn prefetch(request: &Request<'_>, output: &mut Output<'_>) -> Result<()> {
        Self::prepare(request, output)
    }

    fn open(request: &Request<'_>) -> Result<Box<dyn Session>> {
        Ok(Box::new(Self::read(request)?))
    }
}

impl Plot {
    fn read(request: &Request<'_>) -> Result<Self> {
        let mut file = File::open(request.path()?)
            .map_err(|_| Failure::Error)?
            .take(65536);
        let mut counts = vec![0; 256];
        let mut buffer = [0; 4096];
        loop {
            if request.cancelled() {
                return Err(Failure::Cancelled);
            }
            let size = file.read(&mut buffer).map_err(|_| Failure::Error)?;
            if size == 0 {
                break;
            }
            for byte in &buffer[..size] {
                counts[*byte as usize] += 1;
            }
        }
        Ok(Self {
            counts,
            selected: 65,
            ..Self::default()
        })
    }

    fn draw(&self, request: &Request<'_>, output: &mut Output<'_>) -> Result<()> {
        if request.views() & abi::INTERACTION == 0 {
            return Err(Failure::Unsupported);
        }
        let flags = if self.details {
            0
        } else {
            abi::ON_POINTER | abi::ON_SCROLL | abi::ON_RESIZE
        };
        output.interaction(flags, if self.animate { 250 } else { 0 }, 1000)?;
        output.control(Control {
            shortcut: abi::KEY_LEFT,
            ..Control::button(PREVIOUS, "Previous byte")
        })?;
        output.control(Control {
            shortcut: abi::KEY_RIGHT,
            ..Control::button(NEXT, "Next byte")
        })?;
        output.control(Control::toggle(ANIMATE, "Auto advance", self.animate))?;
        output.control(Control::new(abi::MENU, 0, "View"))?;
        output.control(Control::button(CHART, "Histogram"))?;
        output.control(Control::button(DETAILS, "Details"))?;
        output.control(Control::new(abi::END_MENU, 0, ""))?;
        output.control(Control::new(abi::ROW, 0, ""))?;
        output.control(Control::slider(
            SELECT,
            "Byte",
            self.selected as i64,
            0..=255,
        ))?;
        let status = format!(
            "Byte {:02X} · {} occurrences",
            self.selected, self.counts[self.selected]
        );
        if self.details {
            output.block(Block::Heading, &status)?;
            return output.block(Block::Paragraph, "Counts cover the first 64 KiB.");
        }
        output.control(Control::new(abi::LABEL, 0, &status))?;
        let (width, height) = request.dimensions();
        let width = WIDTH.min(width as usize);
        let height = HEIGHT.min(height as usize);
        if width == 0 || height == 0 {
            return Err(Failure::Limit);
        }
        let peak = self.counts.iter().copied().max().unwrap_or(1).max(1);
        let mut pixels = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            for x in 0..width {
                let byte = x * 256 / width;
                let filled = (height - y) * peak as usize <= self.counts[byte] as usize * height;
                let color = match (byte == self.selected, filled) {
                    (true, true) => [255, 220, 108, 255],
                    (true, false) => [166, 108, 42, 255],
                    (false, true) => [82, 204, 179, 255],
                    (false, false) => [25, 33, 47, 255],
                };
                pixels.extend(color);
            }
        }
        output.rgba(width as u32, height as u32, width as u32 * 4, &pixels)
    }
}

impl Session for Plot {
    fn step(
        &mut self,
        request: &Request<'_>,
        event: &abi::Event,
        output: &mut Output<'_>,
    ) -> Result<()> {
        match (event.kind, event.action) {
            (abi::ACTION, PREVIOUS) => self.selected = (self.selected + 255) % 256,
            (abi::ACTION, NEXT) | (abi::UI_TICK, _) => self.selected = (self.selected + 1) % 256,
            (abi::ACTION, SELECT) => self.selected = event.value.clamp(0, 255) as usize,
            (abi::ACTION, ANIMATE) => self.animate = event.value != 0,
            (abi::ACTION, CHART) => self.details = false,
            (abi::ACTION, DETAILS) => self.details = true,
            (abi::SCROLL, _) => {
                self.selected =
                    (self.selected as i64 - event.value.signum()).rem_euclid(256) as usize
            }
            (abi::POINTER_CLICK | abi::POINTER_DRAG | abi::POINTER_RELEASE, x) => {
                let width = WIDTH.min(request.dimensions().0 as usize).max(1);
                self.selected = (x as usize * 256 / width).min(255);
            }
            (abi::RESIZE, _) => {}
            _ => return Err(Failure::Unsupported),
        }
        self.draw(request, output)
    }
}

export_viewer!(Plot);
