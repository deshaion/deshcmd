use super::{Output, PreviewError, Snapshot, abi, c_void, span};

#[derive(Debug, PartialEq, Eq)]
pub struct Interaction {
    pub flags: u32,
    pub tick_ms: u32,
    pub zoom_milli: u32,
    pub controls: Vec<Control>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Control {
    pub kind: u32,
    pub action: u64,
    pub label: String,
    pub enabled: bool,
    pub value: i64,
    pub min: i64,
    pub max: i64,
    pub shortcut: u32,
}

impl Interaction {
    pub fn bytes(&self) -> usize {
        size_of::<Self>()
            + self.controls.capacity() * size_of::<Control>()
            + self
                .controls
                .iter()
                .map(|item| item.label.capacity())
                .sum::<usize>()
    }

    fn in_menu(&self) -> bool {
        self.controls
            .iter()
            .rev()
            .find(|c| matches!(c.kind, abi::MENU | abi::END_MENU))
            .is_some_and(|c| c.kind == abi::MENU)
    }

    fn accepts(&self, item: &Control) -> bool {
        let action = matches!(item.kind, abi::BUTTON | abi::TOGGLE | abi::SLIDER);
        if !matches!(item.kind, abi::BUTTON..=abi::CLOCK)
            || (action && item.action <= abi::SEEK_AUDIO)
            || (!action && item.action != 0)
            || (self.in_menu() && !matches!(item.kind, abi::BUTTON | abi::TOGGLE | abi::END_MENU))
            || (!self.in_menu() && item.kind == abi::END_MENU)
            || (item.label.is_empty() != matches!(item.kind, abi::ROW | abi::END_MENU | abi::CLOCK))
            || item.shortcut > abi::KEY_DOWN
            || (item.shortcut != 0 && item.kind != abi::BUTTON)
            || self.controls.iter().any(|other| {
                action && other.action == item.action
                    || item.shortcut != 0 && item.shortcut == other.shortcut
                    || item.kind >= abi::TRANSPORT && other.kind == item.kind
            })
        {
            return false;
        }
        match item.kind {
            abi::SLIDER => {
                item.min < item.max
                    && (item.min..=item.max).contains(&item.value)
                    && item.min >= -9_007_199_254_740_991
                    && item.max <= 9_007_199_254_740_991
            }
            abi::TOGGLE => item.min == 0 && item.max == 0 && matches!(item.value, 0 | 1),
            _ => item.min == 0 && item.max == 0 && item.value == 0,
        }
    }

    pub(super) fn attach(self, content: Snapshot) -> Result<Snapshot, PreviewError> {
        if matches!(content, Snapshot::Video(ref poster) if !poster.has_audio && self.controls.iter().any(|control| control.kind == abi::GAIN))
            || self.in_menu()
            || (!matches!(content, Snapshot::Surface { .. })
                && (self.zoom_milli != 1000
                    || self.flags & (abi::ON_POINTER | abi::ON_SCROLL) != 0))
            || (!matches!(content, Snapshot::Audio(_) | Snapshot::Video(_))
                && self
                    .controls
                    .iter()
                    .any(|control| control.kind >= abi::TRANSPORT))
        {
            return Err(PreviewError::InvalidOutput);
        }
        Ok(Snapshot::Interactive {
            interaction: self,
            content: Box::new(content),
        })
    }
}

pub(super) unsafe extern "C" fn interaction(
    context: *mut c_void,
    flags: u32,
    tick_ms: u32,
    zoom_milli: u32,
) -> u32 {
    // SAFETY: The host supplies a live, exclusive context during this call.
    let output = unsafe { &mut *context.cast::<Output>() };
    let allowed = output.views & abi::INTERACTION != 0 && output.interaction.is_none();
    let status = output.write(abi::CONTROL_BYTES, false, |_| {
        if !allowed
            || flags & !(abi::ON_RESIZE | abi::ON_POINTER | abi::ON_SCROLL) != 0
            || !matches!(tick_ms, 0 | 16..=60000)
            || !(100..=4000).contains(&zoom_milli)
        {
            return Err(PreviewError::InvalidOutput);
        }
        Ok(())
    });
    if status == abi::OK {
        output.interaction = Some(Interaction {
            flags,
            tick_ms,
            zoom_milli,
            controls: Vec::new(),
        });
    }
    status
}

pub(super) unsafe extern "C" fn control(
    context: *mut c_void,
    kind: u32,
    action: u64,
    label: abi::Span,
    enabled: u32,
    value: i64,
    min: i64,
    max: i64,
    shortcut: u32,
) -> u32 {
    // SAFETY: Callbacks run sequentially on the worker with this host context.
    let output = unsafe { &mut *context.cast::<Output>() };
    let mut interaction = output.interaction.take();
    let status = output.write(abi::CONTROL_BYTES.saturating_add(label.len), false, |_| {
        let ui = interaction.as_mut().ok_or(PreviewError::InvalidOutput)?;
        if ui.controls.len() >= abi::MAX_CONTROLS as usize || label.len > 1024 {
            return Err(PreviewError::Limit);
        }
        if enabled > 1 || label.len != 0 && label.data.is_null() {
            return Err(PreviewError::InvalidOutput);
        }
        // SAFETY: Length and pointer were checked. The ABI guarantees a live span.
        let label =
            std::str::from_utf8(unsafe { span(label) }).map_err(|_| PreviewError::InvalidOutput)?;
        let item = Control {
            kind,
            action,
            label: label.into(),
            enabled: enabled != 0,
            value,
            min,
            max,
            shortcut,
        };
        if !ui.accepts(&item) {
            return Err(PreviewError::InvalidOutput);
        }
        ui.controls.push(item);
        Ok(())
    });
    output.interaction = interaction;
    status
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::PreviewError;

    fn output() -> Output {
        Output {
            remaining: 65536,
            document_remaining: 65536,
            views: abi::DOCUMENT | abi::INTERACTION,
            dimensions: (100, 100),
            expected_page: None,
            pcm_only: false,
            interaction: None,
            snapshot: None,
            failure: None,
        }
    }

    fn begin(output: &mut Output) -> u32 {
        // SAFETY: The context stays live through the callback.
        unsafe { interaction(std::ptr::from_mut(output).cast(), 0, 0, 1000) }
    }

    fn send(
        output: &mut Output,
        kind: u32,
        action: u64,
        label: &[u8],
        value: i64,
        shortcut: u32,
    ) -> u32 {
        // SAFETY: Both context and label are borrowed for this synchronous call.
        unsafe {
            control(
                std::ptr::from_mut(output).cast(),
                kind,
                action,
                abi::Span::new(label),
                1,
                value,
                0,
                if kind == abi::SLIDER { 100 } else { 0 },
                shortcut,
            )
        }
    }

    #[test]
    fn requires_negotiation_and_charges_before_copying() {
        let mut plain = output();
        plain.views = abi::DOCUMENT;
        assert_eq!(begin(&mut plain), abi::ERROR);
        let mut small = output();
        small.remaining = 2 * abi::CONTROL_BYTES;
        assert_eq!(begin(&mut small), abi::OK);
        assert_eq!(send(&mut small, abi::BUTTON, 3, b"Run", 0, 0), abi::LIMIT);
        assert!(small.interaction.unwrap().controls.is_empty());
        let mut full = output();
        assert_eq!(begin(&mut full), abi::OK);
        for _ in 0..abi::MAX_CONTROLS {
            assert_eq!(send(&mut full, abi::LABEL, 0, b"Label", 0, 0), abi::OK);
        }
        assert_eq!(send(&mut full, abi::LABEL, 0, b"Label", 0, 0), abi::LIMIT);
    }

    #[test]
    fn rejects_malformed_controls_and_duplicate_bindings() {
        for (kind, action, label, value, shortcut) in [
            (abi::BUTTON, 3, &b"Repeat"[..], 0, 0),
            (abi::BUTTON, 4, b"Other", 0, abi::KEY_PLUS),
            (abi::BUTTON, 4, &[0xff], 0, 0),
            (abi::SLIDER, 4, b"Size", 101, 0),
            (abi::TOGGLE, 4, b"Auto", 2, 0),
            (abi::BUTTON, abi::SEEK_AUDIO, b"Reserved", 0, 0),
            (abi::END_MENU, 0, b"", 0, 0),
            (999, 0, b"Unknown", 0, 0),
        ] {
            let mut out = output();
            assert_eq!(begin(&mut out), abi::OK);
            assert_eq!(
                send(&mut out, abi::BUTTON, 3, b"Go", 0, abi::KEY_PLUS),
                abi::OK
            );
            assert_eq!(
                send(&mut out, kind, action, label, value, shortcut),
                abi::ERROR
            );
            assert_eq!(out.failure, Some(PreviewError::InvalidOutput));
        }
    }

    #[test]
    fn rejects_unclosed_menus_and_inapplicable_audio_bindings() {
        for kind in [abi::MENU, abi::TRANSPORT] {
            let mut out = output();
            assert_eq!(begin(&mut out), abi::OK);
            assert_eq!(send(&mut out, kind, 0, b"Start", 0, 0), abi::OK);
            assert_eq!(
                out.interaction.unwrap().attach(Snapshot::Document(vec![])),
                Err(PreviewError::InvalidOutput)
            );
        }
    }
}
