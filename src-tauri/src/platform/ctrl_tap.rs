use super::InputSignal;

const MAX_TAP_MS: u64 = 350;

#[derive(Default)]
pub(super) struct CtrlTap {
    held: u8,
    started_at: Option<u64>,
    tap_pending: bool,
}

impl CtrlTap {
    // The mask tracks physical Ctrl keys so releasing one while holding the other
    // never completes a gesture. Any other input invalidates the entire hold.
    pub(super) fn update(
        &mut self,
        held: u8,
        other_input: bool,
        timestamp_ms: u64,
    ) -> Option<InputSignal> {
        let previous = std::mem::replace(&mut self.held, held);
        if other_input || previous != 0 && held != 0 && previous != held {
            self.started_at = None;
            return self.interrupt();
        }
        if previous == 0 && held.count_ones() == 1 {
            self.started_at = Some(timestamp_ms);
        } else if previous != 0 && held == 0 {
            if self
                .started_at
                .take()
                .is_some_and(|started| timestamp_ms.saturating_sub(started) <= MAX_TAP_MS)
            {
                self.tap_pending = true;
                return Some(InputSignal::CtrlSoloTap(timestamp_ms));
            }
            return self.interrupt();
        }
        None
    }

    fn interrupt(&mut self) -> Option<InputSignal> {
        std::mem::take(&mut self.tap_pending).then_some(InputSignal::CtrlTapInterrupted)
    }

    #[cfg(target_os = "windows")]
    pub(super) fn held(&self) -> u8 {
        self.held
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triggers_once_on_release_for_either_ctrl() {
        for ctrl in [1, 2] {
            let mut tap = CtrlTap::default();
            assert!(tap.update(ctrl, false, 100).is_none());
            assert!(tap.update(ctrl, false, 110).is_none());
            assert!(matches!(
                tap.update(0, false, 130),
                Some(InputSignal::CtrlSoloTap(130))
            ));
            assert!(tap.update(0, false, 140).is_none());
        }
    }

    #[test]
    fn chords_and_overlapping_controls_do_not_trigger() {
        for events in [
            [(1, false), (1, true), (0, false), (0, true)], // Ctrl+C, release Ctrl first
            [(1, false), (1, true), (1, true), (0, false)], // Ctrl+C, release C first
            [(1, true), (1, true), (1, false), (0, false)], // another key held before Ctrl
            [(1, false), (3, false), (2, false), (0, false)],
        ] {
            let mut tap = CtrlTap::default();
            for (i, (mask, other)) in events.into_iter().enumerate() {
                assert!(tap.update(mask, other, i as u64 * 25).is_none());
            }
        }
    }

    #[test]
    fn other_input_breaks_a_double_tap_and_long_holds_do_not_trigger() {
        let mut tap = CtrlTap::default();
        tap.update(1, false, 100);
        assert!(matches!(
            tap.update(0, false, 125),
            Some(InputSignal::CtrlSoloTap(125))
        ));
        assert!(matches!(
            tap.update(0, true, 150),
            Some(InputSignal::CtrlTapInterrupted)
        ));
        tap.update(1, false, 200);
        assert!(tap.update(0, false, 551).is_none());
    }
}
