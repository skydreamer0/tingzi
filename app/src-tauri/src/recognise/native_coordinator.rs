//! Native acquisition on the B2 worker's own thread. Capture begins only after
//! the selected provider passes preflight, not when a user selects an engine.

use super::coordinator::{Capture, Coordinator, Provider, ProviderRound, StartError};
use super::session::Failure;
use crate::audio::b2_native;
use std::{num::NonZeroU64, time::Instant};

impl Capture for b2_native::Capture {
    fn stop(self) {
        self.stop();
    }
    fn cancel(self) {
        self.cancel();
    }
}

pub(crate) enum NativeStartError {
    Provider(#[allow(dead_code, reason = "Retain the typed cause; the UI shows a redacted provider failure.")] StartError),
    Microphone(String),
}

impl<T, R: ProviderRound> Coordinator<T, b2_native::Capture, R> {
    /// Preserve the operator's chosen microphone and actionable native error. The common
    /// coordinator performs eligibility checks before invoking even device enumeration.
    pub(crate) fn begin_native<P: Provider<Round = R>>(
        &mut self,
        app_generation: NonZeroU64,
        provider: Option<&P>,
        target: T,
        held_since: Option<Instant>,
        language: &str,
        device: Option<&str>,
    ) -> Result<NonZeroU64, NativeStartError> {
        let mut device_error = None;
        self.begin_at(
            app_generation,
            provider,
            target,
            held_since,
            language,
            || {
                b2_native::open(device).map_err(|reason| {
                    device_error = Some(reason);
                    Failure::Transport
                })
            },
        )
        .map_err(|why| match device_error {
            Some(message) => NativeStartError::Microphone(message),
            None => NativeStartError::Provider(why),
        })
    }
}
