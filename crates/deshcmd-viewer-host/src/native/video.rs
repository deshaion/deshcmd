use super::{Output, PreviewError, Snapshot, abi, c_void, span};

#[derive(Debug, PartialEq, Eq)]
pub struct VideoPoster {
    pub duration: u64,
    pub has_audio: bool,
    pub image: VideoFrame,
}

#[derive(Debug, PartialEq, Eq)]
pub struct VideoFrame {
    pub timestamp: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub(super) unsafe extern "C" fn poster(
    context: *mut c_void,
    duration: u64,
    has_audio: u32,
    width: u32,
    height: u32,
    bytes: abi::Span,
) -> u32 {
    // SAFETY: The host supplies this context during render.
    let output = unsafe { &mut *context.cast::<Output>() };
    let allowed = output.views & (abi::VIDEO | abi::INTERACTION) == (abi::VIDEO | abi::INTERACTION);
    let bounds = output.dimensions;
    output.write(bytes.len.saturating_add(16), false, |snapshot| {
        if !allowed
            || snapshot.is_some()
            || !(1..=i64::MAX as u64).contains(&duration)
            || has_audio > 1
        {
            return Err(PreviewError::InvalidOutput);
        }
        // SAFETY: The plugin borrows pixel storage through the synchronous call.
        let image = unsafe { pixels(0, width, height, bytes, bounds) }?;
        *snapshot = Some(Snapshot::Video(VideoPoster {
            duration,
            has_audio: has_audio != 0,
            image,
        }));
        Ok(())
    })
}

pub(super) unsafe extern "C" fn frame(
    context: *mut c_void,
    timestamp: u64,
    width: u32,
    height: u32,
    bytes: abi::Span,
) -> u32 {
    // SAFETY: The host supplies this context during render.
    let output = unsafe { &mut *context.cast::<Output>() };
    let allowed = output.views == abi::VIDEO;
    let bounds = output.dimensions;
    output.write(bytes.len.saturating_add(8), false, |snapshot| {
        if !allowed || snapshot.is_some() || timestamp > i64::MAX as u64 {
            return Err(PreviewError::InvalidOutput);
        }
        let frame = if (timestamp, width, height, bytes.len) == (0, 0, 0, 0) {
            None
        } else {
            // SAFETY: The plugin borrows pixel storage through the synchronous call.
            Some(unsafe { pixels(timestamp, width, height, bytes, bounds) }?)
        };
        *snapshot = Some(Snapshot::TimedVideo(frame));
        Ok(())
    })
}

unsafe fn pixels(
    timestamp: u64,
    width: u32,
    height: u32,
    bytes: abi::Span,
    bounds: (u32, u32),
) -> Result<VideoFrame, PreviewError> {
    if width == 0
        || height == 0
        || width > bounds.0
        || height > bounds.1
        || u64::from(width) * u64::from(height) != bytes.len / 4
        || !bytes.len.is_multiple_of(4)
        || bytes.data.is_null()
    {
        return Err(PreviewError::InvalidOutput);
    }
    // SAFETY: Size and pointer were checked. The ABI requires live pixel bytes.
    let rgba = unsafe { span(bytes) }.to_vec();
    Ok(VideoFrame {
        timestamp,
        width,
        height,
        rgba,
    })
}
