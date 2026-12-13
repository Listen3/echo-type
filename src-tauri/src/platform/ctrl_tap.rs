use super::InputSignal;

const MAX_TAP_MS: u64 = 350;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TapKind {
    Ctrl,
    Alt,
    #[cfg(target_os = "macos")]
    Command,
}

#[derive(Default)]
pub(super) struct CtrlTap {
    held: u8,
    started_at: Option<u64>,
    tap_pending: bool,
}

impl CtrlTap {
    #[cfg(test)]
    pub(super) fn update(
        &mut self,
        held: u8,
        other_input: bool,
        timestamp_ms: u64,
    ) -> Option<InputSignal> {
        self.update_for(TapKind::Ctrl, held, other_input, timestamp_ms)
    }

    // The mask tracks physical modifier keys so releasing one while holding the other
    // never completes a gesture. Any other input invalidates the entire hold.
    pub(super) fn update_for(
        &mut self,
        kind: TapKind,
        held: u8,
        other_input: bool,
        timestamp_ms: u64,
    ) -> Option<InputSignal> {
        let previous = std::mem::replace(&mut self.held, held);
        if other_input || previous != 0 && held != 0 && previous != held {
            self.started_at = None;
            return self.interrupt(kind);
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
                return Some(match kind {
                    TapKind::Ctrl => InputSignal::CtrlSoloTap(timestamp_ms),
                    TapKind::Alt => InputSignal::AltSoloTap,
                    #[cfg(target_os = "macos")]
                    TapKind::Command => InputSignal::CommandSoloTap,
                });
            }
            return self.interrupt(kind);
        }
        None
    }

    fn interrupt(&mut self, kind: TapKind) -> Option<InputSignal> {
        match (kind, std::mem::take(&mut self.tap_pending)) {
            (TapKind::Ctrl, true) => Some(InputSignal::CtrlTapInterrupted),
            _ => None,
        }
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

    #[test]
    #[cfg(target_os = "macos")]
    fn command_only_fires_on_a_clean_release() {
        for side in [1, 2] {
            let mut tap = CtrlTap::default();
            let mut event = |held, other, time| tap.update_for(TapKind::Command, held, other, time);
            assert!(event(side, false, 100).is_none());
            assert!(matches!(event(0, false, 180), Some(InputSignal::CommandSoloTap)));
            assert!(event(0, false, 181).is_none());
            // Another key, mouse click or scroll during the hold cancels this tap.
            assert!(event(side, false, 200).is_none());
            assert!(event(side, true, 210).is_none());
            assert!(event(0, false, 250).is_none());
            assert!(event(side, true, 300).is_none());
            assert!(event(0, false, 330).is_none());
            assert!(event(side, false, 400).is_none());
            assert!(event(3, false, 420).is_none());
            assert!(event(0, false, 430).is_none());
            assert!(event(side, false, 500).is_none());
            assert!(event(0, false, 900).is_none());
        }
    }

    #[test]
    fn alt_solo_tap_triggers_cleanly_and_ignores_chords_and_long_holds() {
        let mut alt = CtrlTap::default();
        assert!(alt.update_for(TapKind::Alt, 1, false, 100).is_none());
        assert!(matches!(
            alt.update_for(TapKind::Alt, 0, false, 160),
            Some(InputSignal::AltSoloTap)
        ));

        // Alt+Tab / Alt+Enter chord rejects trigger
        assert!(alt.update_for(TapKind::Alt, 1, false, 300).is_none());
        assert!(alt.update_for(TapKind::Alt, 1, true, 320).is_none());
        assert!(alt.update_for(TapKind::Alt, 0, false, 350).is_none());

        // Overlapping Left+Right Alt or long hold rejects trigger
        assert!(alt.update_for(TapKind::Alt, 1, false, 400).is_none());
        assert!(alt.update_for(TapKind::Alt, 3, false, 420).is_none());
        assert!(alt.update_for(TapKind::Alt, 0, false, 450).is_none());

        assert!(alt.update_for(TapKind::Alt, 2, false, 500).is_none());
        assert!(alt.update_for(TapKind::Alt, 2, false, 860).is_none());
        assert!(alt.update_for(TapKind::Alt, 0, false, 880).is_none());
    }
}
