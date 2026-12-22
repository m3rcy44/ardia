use ardia_state::WindowId;
use ardia_state::windows::WindowKind;
use ardia_ui::report::state::RecordingState;

use super::{ReportHub, ReportView};

impl ReportHub {
    pub(super) fn window_is_private(&self, window: &WindowId) -> bool {
        self.store.as_ref().is_some_and(|store| {
            store
                .snapshot()
                .window(window.as_str())
                .is_some_and(|w| w.kind == WindowKind::Incognito || w.profile_id.is_incognito())
        })
    }

    pub(super) fn recorded_window_closed(&self, view: &ReportView) -> bool {
        matches!(view.recording, RecordingState::Recording { .. })
            && self
                .store
                .as_ref()
                .zip(view.window.as_ref())
                .is_some_and(|(store, id)| store.snapshot().window(id.as_str()).is_none())
    }
}
