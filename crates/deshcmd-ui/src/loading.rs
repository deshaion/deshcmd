use std::time::{Duration, Instant};

use eframe::egui;

pub(crate) fn spinner_ready(ctx: &egui::Context, started: Instant) -> bool {
    let remaining = spinner_delay(started.elapsed());
    if remaining.is_zero() {
        return true;
    }
    ctx.request_repaint_after(remaining);
    false
}

fn spinner_delay(elapsed: Duration) -> Duration {
    Duration::from_secs(2).saturating_sub(elapsed)
}

pub(crate) fn pending_since<K: PartialEq>(
    pending: &mut Option<(K, Instant)>,
    key: Option<K>,
) -> Option<Instant> {
    if pending.as_ref().map(|(key, _)| key) != key.as_ref() {
        *pending = key.map(|key| (key, Instant::now()));
    }
    pending.as_ref().map(|(_, started)| *started)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spinner_waits_two_seconds() {
        assert_eq!(spinner_delay(Duration::ZERO), Duration::from_secs(2));
        assert_eq!(
            spinner_delay(Duration::from_millis(1999)),
            Duration::from_millis(1)
        );
        assert_eq!(spinner_delay(Duration::from_secs(2)), Duration::ZERO);
        assert_eq!(spinner_delay(Duration::from_secs(3)), Duration::ZERO);
    }

    #[test]
    fn a_replaced_or_completed_request_resets_the_delay() {
        let old = Instant::now() - Duration::from_secs(3);
        let mut pending = Some((1, old));
        assert_eq!(pending_since(&mut pending, Some(1)), Some(old));
        assert!(pending_since(&mut pending, Some(2)).unwrap() > old);
        assert_eq!(pending_since(&mut pending, None), None);
        assert!(pending_since(&mut pending, Some(1)).unwrap() > old);
    }
}
