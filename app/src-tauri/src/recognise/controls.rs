//! UI ownership, not a recognizer. The gate decides when speech is final; this owner
//! binds the original target and preview to that same shortcut press.
#![allow(
    dead_code,
    reason = "B2 has no selectable provider; exercised by its local product entry point."
)]
use super::presentation::{project, ConfirmedText};
use super::session::{Failure, Notice, Output, RecoveredDraft};
use crate::streaming_preview::Preview;
use std::num::NonZeroU64;
use std::time::Instant;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Idle,
    Connecting,
    Recording,
    Finalizing,
    Finished,
    Cancelled,
    Failed(Failure),
}

/// Only the confirmed variant can carry an original target and grant desktop delivery.
pub enum RoundEnd<T> {
    Confirmed(Option<(T, ConfirmedText)>),
    Recovered(RecoveredDraft),
}

impl<T> RoundEnd<T> {
    /// Delivery-only consumers (QA and disposable native-field checks) cannot type a draft.
    pub fn into_delivery(self) -> Option<(T, ConfirmedText)> {
        match self {
            Self::Confirmed(result) => result,
            Self::Recovered(_) => None,
        }
    }
}

pub struct Controls<T> {
    last_id: u64,
    target: Option<(NonZeroU64, T)>,
    held_since: Option<Instant>,
    pub status: Status,
    pub preview: Preview,
}

impl<T> Default for Controls<T> {
    fn default() -> Self {
        Self {
            last_id: 0,
            target: None,
            held_since: None,
            status: Status::Idle,
            preview: Preview::default(),
        }
    }
}

impl<T> Controls<T> {
    /// Store the place the first press came from, never derive it from a later focus event.
    pub fn begin(&mut self, target: T, held_since: Option<Instant>) -> Option<NonZeroU64> {
        self.begin_at(self.next_id()?, target, held_since)
    }

    pub(super) fn next_id(&self) -> Option<NonZeroU64> {
        NonZeroU64::new(self.last_id.checked_add(1)?)
    }

    /// Native delivery rechecks the app-wide generation, not a B2-only press counter.
    /// Other engines may use intervening IDs. Never resurrect an earlier recording.
    pub(super) fn begin_at(
        &mut self,
        id: NonZeroU64,
        target: T,
        held_since: Option<Instant>,
    ) -> Option<NonZeroU64> {
        if self.target.is_some() || id.get() <= self.last_id {
            return None;
        }
        self.last_id = id.get();
        self.target = Some((id, target));
        self.held_since = held_since;
        self.status = Status::Connecting;
        self.preview.begin(id.get());
        Some(id)
    }

    /// The release of a short tap latches, exactly as it does in the installed app.
    pub fn release_stops(&mut self, now: Instant) -> bool {
        crate::record_gesture::release_stops(self.held_since.take(), now)
    }

    pub fn active(&self) -> Option<NonZeroU64> {
        self.target.as_ref().map(|(id, _)| *id)
    }

    /// Call after flushing the capture tail. Stop before Ready aborts without waiting for data.
    pub fn stop(&mut self, id: NonZeroU64) {
        if self.active() != Some(id) {
            return;
        }
        self.held_since = None;
        match self.status {
            Status::Connecting => self.end(id, Status::Cancelled),
            Status::Recording => self.status = Status::Finalizing,
            _ => {}
        }
    }

    pub fn cancel(&mut self, id: NonZeroU64) {
        self.end(id, Status::Cancelled);
    }
    pub fn fail(&mut self, id: NonZeroU64, why: Failure) {
        self.end(id, Status::Failed(why));
    }

    fn end(&mut self, id: NonZeroU64, status: Status) {
        if self.active() == Some(id) {
            self.target = None;
            self.held_since = None;
            self.preview.clear_recording(id.get());
            self.status = status;
        }
    }

    /// Applies only gate-approved notices. A delivery is consumed with its original target.
    /// Pass its generation to ConfirmedText::deliver when a real desktop adapter is authorized.
    pub fn observe(&mut self, notice: Notice) -> Option<(T, ConfirmedText)> {
        self.observe_round(notice).and_then(RoundEnd::into_delivery)
    }

    pub(super) fn observe_round(&mut self, notice: Notice) -> Option<RoundEnd<T>> {
        let id = notice.run;
        if self.active() != Some(id) {
            return None;
        }
        match &notice.output {
            Output::Ready if self.status == Status::Connecting => self.status = Status::Recording,
            Output::Error(why) => {
                self.fail(id, *why);
                return None;
            }
            // Do not accept an unsolicited completion before the user stopped recording.
            Output::Completed(_) | Output::Recovered(_) if self.status != Status::Finalizing => {
                self.fail(id, Failure::Protocol);
                return None;
            }
            _ => {}
        }
        if let Output::Recovered(draft) = notice.output {
            self.end(id, Status::Finished);
            return Some(RoundEnd::Recovered(draft));
        }
        let done = matches!(&notice.output, Output::Completed(_));
        let (_, result) = project(&mut self.preview, notice);
        if !done {
            return None;
        }
        self.status = Status::Finished;
        self.held_since = None;
        let (_, target) = self.target.take()?;
        Some(RoundEnd::Confirmed(result.map(|text| (target, text))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    fn event(id: NonZeroU64, output: Output) -> Notice {
        Notice { run: id, output }
    }

    #[test]
    fn recovery_has_no_delivery_target_and_cannot_escape_its_round() {
        use super::super::session::RecoveryReason;
        let recovery = |id| event(id, Output::Recovered(RecoveredDraft {
            reason: RecoveryReason::Deadline,
            text: "舊稿".into(),
        }));
        let mut ui = Controls::default();
        let id = ui.begin("original field", None).unwrap();
        ui.observe(event(id, Output::Ready));
        ui.stop(id);
        let Some(RoundEnd::Recovered(draft)) = ui.observe_round(recovery(id)) else {
            panic!("expected a non-deliverable draft");
        };
        assert_eq!(draft.text, "舊稿");
        assert_eq!(ui.status, Status::Finished);
        assert!(ui.active().is_none());
        let next = ui.begin("new field", None).unwrap();
        assert!(ui.observe_round(recovery(id)).is_none());
        assert_eq!(ui.active(), Some(next));
    }

    #[test]
    fn desktop_generation_survives_switching_engines_and_binds_the_exact_final() {
        let mut ui = Controls::default();
        let first = NonZeroU64::new(42).unwrap(); // Other engines consumed 1..=41.
        assert_eq!(ui.begin_at(first, "original field", None), Some(first));
        ui.observe(event(first, Output::Ready));
        ui.stop(first);
        let (target, delivery) = ui
            .observe(event(first, Output::Completed(Some("同輪".into()))))
            .unwrap();
        assert_eq!((target, delivery.round), ("original field", first));
        assert!(ui.begin_at(first, "later field", None).is_none());
        let second = NonZeroU64::new(48).unwrap(); // Intervening non-B2 recordings.
        assert_eq!(ui.begin_at(second, "later field", None), Some(second));
        assert!(ui
            .observe(event(first, Output::Completed(Some("late".into()))))
            .is_none());
        assert_eq!(ui.active(), Some(second));
    }

    #[test]
    fn tap_latches_but_holding_releases_once() {
        let mut ui = Controls::default();
        let now = Instant::now();
        let id = ui.begin(1, Some(now)).unwrap();
        assert!(!ui.release_stops(now + Duration::from_millis(349)));
        assert_eq!(ui.active(), Some(id));
        ui.cancel(id);
        ui.begin(2, Some(now)).unwrap();
        assert!(ui.release_stops(now + Duration::from_millis(350)));
        assert!(!ui.release_stops(now + Duration::from_secs(2)));
    }

    #[test]
    fn late_events_do_not_clear_a_new_interim_or_change_its_target() {
        let mut ui = Controls::default();
        let old = ui.begin("old field", None).unwrap();
        ui.stop(old); // pre-ready release
        assert_eq!(ui.status, Status::Cancelled);
        let current = ui.begin("new field", None).unwrap();
        ui.observe(event(current, Output::Ready));
        ui.observe(event(current, Output::Interim("新，COPD".into())));
        ui.observe(event(old, Output::Ready));
        ui.cancel(old);
        ui.fail(old, Failure::Transport);
        assert!(ui
            .observe(event(old, Output::Completed(Some("舊的".into()))))
            .is_none());
        assert_eq!(ui.preview.sentences, ["新，COPD"]);
        ui.stop(current);
        ui.observe(event(current, Output::Final));
        let (target, value) = ui
            .observe(event(current, Output::Completed(Some("新，COPD。".into()))))
            .unwrap();
        assert_eq!(
            (target, value.round, value.text.as_str()),
            ("new field", current, "新，COPD。")
        );
        assert!(!ui.preview.visible());
        assert!(ui
            .observe(event(current, Output::Completed(Some("again".into()))))
            .is_none());
    }

    #[test]
    fn failure_or_unsolicited_completion_does_not_deliver_or_keep_partial() {
        let mut ui = Controls::default();
        for disconnect in [true, false] {
            let id = ui.begin((), None).unwrap();
            ui.observe(event(id, Output::Ready));
            ui.observe(event(id, Output::Interim("pass".into())));
            if disconnect {
                ui.fail(id, Failure::Transport);
            } else {
                assert!(ui
                    .observe(event(id, Output::Completed(Some("unexpected".into()))))
                    .is_none());
            }
            assert!(matches!(ui.status, Status::Failed(_)));
            assert!(ui.active().is_none() && !ui.preview.visible());
        }
    }
}
