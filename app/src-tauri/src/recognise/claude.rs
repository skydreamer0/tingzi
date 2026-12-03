//! Release-only admission for independent Claude dictation. A Lab fixture, a local QA listener or
//! a saved engine choice can never register a provider: only the reviewed port below can, and only
//! while the user's own consent (`ClaudeDictation::use_claude_login`) is on.
use super::{
    adapter::{Adapter, Transport},
    auth::{self, AuthProblem},
    claude_transport::{self, Dial, DialError},
    coordinator::Provider,
    opening::{OpenSignal, OpenSlot, Opening},
    session::Failure,
};
use crate::settings::ClaudeDictation;
use std::{
    num::NonZeroU64,
    sync::{
        atomic::{AtomicU8, Ordering::SeqCst},
        Arc, LazyLock, Mutex,
    },
    time::{Duration, Instant},
};

/// What a build with no registered provider says. `main` keeps this branch so a disabled build
/// still explains itself; on this branch `product_available()` is always true, so it only shows up
/// in the entry points that a build without the provider reaches.
pub(crate) const PRODUCT_UNAVAILABLE: &str =
    "此版本未開放 Claude 語音辨識，不會讀取 Claude Code 的登入或傳送錄音。請選其他辨識方式。";
pub(crate) const WAV_UNSUPPORTED: &str = "Claude 目前沒有音檔辨識入口。";
const REWRITE_UNSUPPORTED: &str = "Claude 目前沒有語音改寫入口。";

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Dictate,
    Wav,
    Rewrite,
}

#[derive(Clone, Copy)]
struct Capabilities {
    /// Canonical explicit locales. Automatic detection is separately verified.
    languages: &'static [&'static str],
    auto_language: bool,
    max_keyterms: usize,
    max_keyterm_bytes: usize,
}

impl Capabilities {
    fn accept(&self, choices: &ClaudeDictation) -> Result<(), &'static str> {
        if (choices.language.is_empty() && !self.auto_language)
            || (!choices.language.is_empty()
                && !self.languages.contains(&choices.language.as_str()))
        {
            return Err("Claude 不支援目前選擇的辨識語言。");
        }
        if choices.keyterms.len() > self.max_keyterms
            || choices.keyterms.iter().map(String::len).sum::<usize>() > self.max_keyterm_bytes
        {
            return Err("Claude 不支援目前設定的專業詞彙數量。");
        }
        Ok(())
    }
}

/// The provider owns its supported auth and secure wire transport. Only explicit provider
/// completion, translated by that transport for the bound server session, may reach the Gate.
trait Approved: Sync {
    fn capabilities(&self) -> Capabilities;
    /// Check local eligibility only, with no network or new authentication flow.
    fn readiness(&self) -> Result<(), &'static str>;
    /// Blocking DNS/auth/upgrade is allowed only here, on the single opener thread.
    /// Use the OpenSignal for bounded operations and abort before vs. after I/O. Return a
    /// movable wire; production polls it without blocking the capture thread. RoundControl
    /// remains available for cancel-aware writes after the opener has handed off the wire.
    fn open(
        &self,
        run: NonZeroU64,
        options: &ClaudeDictation,
        cancel: RoundControl,
        opening: OpenSignal,
    ) -> Result<Box<dyn Transport + Send>, Failure>;
}

/// What a user has to do before this unofficial integration may run at all. Written for the
/// settings page, so it names the controls as they appear there.
pub(crate) const NEEDS_OPT_IN: &str =
    "Claude 語音輸入是非官方整合，預設關閉。請先在「Claude 設定」開啟「使用 Claude Code 的登入」。";

/// How long a handshake check keeps an accepted connection before closing it, long enough to notice
/// a service that hangs up right after the upgrade.
const HANDSHAKE_HOLD: Duration = Duration::from_millis(600);

/// The provider this build will run: the port below, and only while the user's own consent is on.
/// A saved engine choice, a Lab fixture or a local QA listener is not that consent.
fn registered(choices: &ClaudeDictation) -> Option<&'static dyn Approved> {
    choices.use_claude_login.then_some(&VOICE_STREAM)
}

/// This personal branch registers the unofficial provider, so the entry points that ask (`panel`,
/// the tray hint, the draft editor, `--claudio-check`) stay live instead of short-circuiting.
/// Upstream keeps this false until a provider that is allowed in a distributed build exists.
pub(crate) fn product_available() -> bool {
    true
}

/// Claudio's cloud helper (`helper/claudio-voice.ts` at `e89fde0`) as a provider: the sign-in
/// comes from `auth` once per round, the connection and its timers from `claude_transport`.
///
/// The sign-in source is a field so a test can run a round that has no sign-in on purpose. The
/// installed app runs on Claude Code's login, and no unit test reading it could prove anything
/// about the rules while putting the machine's own credentials on a wire.
#[derive(Clone, Copy)]
struct VoiceStream {
    sign_in: &'static dyn auth::Source,
}
static VOICE_STREAM: VoiceStream = VoiceStream {
    sign_in: &auth::CLAUDE_CODE,
};

/// The service's answer to the last upgrade when it refused the sign-in, shown in place of the
/// generic connection error (Claudio: the key icon). Taken once by the round that reports it.
static REFUSED: Mutex<Option<AuthProblem>> = Mutex::new(None);

fn take_refusal() -> Option<AuthProblem> {
    REFUSED.lock().ok()?.take()
}

fn user_agent() -> String {
    // Claudio sends `claudio/1.3 (macOS)`; the port names itself and the platform it runs on.
    format!(
        "tingzi/{} ({})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS
    )
}

impl Approved for VoiceStream {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            // Claude Code always sends a language; Tingzi's settings offer zh-TW as well as en.
            // Whether the service honours zh-TW, and whether it uses the vocabulary hints at all,
            // is part of the real-service acceptance, not something verified here.
            languages: &["en", "zh-TW"],
            auto_language: false,
            max_keyterms: claude_transport::MAX_KEYTERMS,
            max_keyterm_bytes: 2048,
        }
    }

    fn readiness(&self) -> Result<(), &'static str> {
        auth::problem_from(self.sign_in).map_or(Ok(()), |problem| Err(problem.message()))
    }

    fn open(
        &self,
        run: NonZeroU64,
        options: &ClaudeDictation,
        cancel: RoundControl,
        opening: OpenSignal,
    ) -> Result<Box<dyn Transport + Send>, Failure> {
        let bearer = auth::round_from(self.sign_in).map_err(|_| Failure::Transport)?;
        let url =
            claude_transport::voice_stream_url(claude_transport::VOICE_STREAM_URL, &options.language)
                .ok_or(Failure::Protocol)?;
        let agent = user_agent();
        let dial = Dial {
            url: &url,
            bearer: bearer.expose(),
            user_agent: &agent,
            keyterms: &options.keyterms,
        };
        let stopped = || opening.cancelled() || cancel.cancelled();
        match claude_transport::dial(run, &dial, opening.deadline(), &stopped) {
            Ok(stream) => Ok(Box::new(stream)),
            Err(DialError::Refused(status)) => {
                if let (Some(problem), Ok(mut slot)) = (auth::refused(status), REFUSED.lock()) {
                    *slot = Some(problem);
                }
                Err(Failure::Transport)
            }
            Err(other) => Err(other.into()),
        }
    }
}

/// The handshake alone, for `--claudio-check connect`: read this computer's sign-in the way a round
/// does, open the voice stream, wait briefly to see whether the service keeps it, and close. Nothing
/// is recorded and no audio or vocabulary is sent, so the one question it answers is whether the
/// service accepts this login on the wire. Like the login check it reads the sign-in without waiting
/// for the settings switch, because a person typing the command has already asked for this.
pub(crate) fn handshake(language: &str) -> Vec<String> {
    let service = &VOICE_STREAM;
    let bearer = match auth::round_from(service.sign_in) {
        Ok(bearer) => bearer,
        Err(problem) => return vec![format!("沒有可用的登入：{}", problem.message())],
    };
    let language = if language.is_empty() { "zh-TW" } else { language };
    if !service.capabilities().languages.contains(&language) {
        return vec![format!("這個語言代碼不在支援清單中：{language}")];
    }
    let Some(url) = claude_transport::voice_stream_url(claude_transport::VOICE_STREAM_URL, language)
    else {
        return vec!["無法組成語音串流網址。".to_owned()];
    };
    let agent = user_agent();
    let dial = Dial {
        url: &url,
        bearer: bearer.expose(),
        user_agent: &agent,
        keyterms: &[],
    };
    // A cold DNS lookup plus TLS and the upgrade together take longer than one round's connect
    // watchdog, and this check waits for a person, so it gets its own longer budget.
    let started = Instant::now();
    let deadline = started + Duration::from_secs(10);
    let mut stream = match claude_transport::dial(NonZeroU64::MIN, &dial, deadline, &|| false) {
        Ok(stream) => stream,
        Err(DialError::Refused(status)) => {
            return vec![format!("握手被拒（HTTP {status}）：服務不認這份登入或這個要求。")]
        }
        Err(DialError::Tls) => return vec!["加密連線失敗：可能是憑證問題或攔截流量的代理。".to_owned()],
        Err(DialError::Network) => return vec!["連不到主機：網路問題、逾時，或代理未設定。".to_owned()],
        Err(DialError::Address) => return vec!["語音串流網址不合法。".to_owned()],
        Err(DialError::Protocol) => return vec!["握手的要求被協定層擋下。".to_owned()],
        Err(DialError::Cancelled) => return vec!["檢查已取消。".to_owned()],
    };
    let took = started.elapsed().as_millis();
    let observation = stream.observe_handshake(HANDSHAKE_HOLD);
    drop(stream);
    let mut lines = vec![format!("握手成功（{took} ms）：{language} 的升級要求被接受。")];
    lines.push(match observation {
        claude_transport::Observation::PeerEnded =>
            "觀察期間已收到連線結束通知；請先檢查網路，再重新測試。".to_owned(),
        claude_transport::Observation::WorkerFailed =>
            "握手後通訊發生錯誤；請檢查網路，再重新測試。".to_owned(),
        claude_transport::Observation::NoTerminalObserved =>
            "觀察期間未收到連線結束通知；無法證明連線仍正常或對端已確認關閉。".to_owned(),
    });
    lines.push("這項檢查沒有錄音，也沒有送出音訊與專業詞彙。".to_owned());
    lines
}

struct Accepted {
    service: &'static dyn Approved,
    options: ClaudeDictation,
}

fn select(action: Action, choices: &ClaudeDictation) -> Result<Accepted, &'static str> {
    match action {
        Action::Dictate => {}
        Action::Wav => return Err(WAV_UNSUPPORTED),
        Action::Rewrite => return Err(REWRITE_UNSUPPORTED),
    }
    // Consent before the sign-in: a round that was never allowed should say so, not blame the login.
    let service = registered(choices).ok_or(NEEDS_OPT_IN)?;
    let options = choices.clone().checked()?;
    service.capabilities().accept(&options)?;
    service.readiness()?;
    Ok(Accepted { service, options })
}

pub(crate) fn problem(action: Action, choices: &ClaudeDictation) -> Option<&'static str> {
    select(action, choices).err()
}

pub(crate) fn prepare(choices: &ClaudeDictation) -> Result<Admitted, &'static str> {
    let picked = select(Action::Dictate, choices)?;
    Ok(Admitted {
        picked,
        ctl: RoundControl::default(),
    })
}

#[derive(Default, Clone)]
pub(crate) struct RoundControl(Arc<AtomicU8>);
const CONNECTING: u8 = 0;
const RECORDING: u8 = 1;
const STOPPING: u8 = 2;
const CANCELLED: u8 = 3;

impl RoundControl {
    pub(crate) fn recording(&self) -> bool {
        self.0.load(SeqCst) < STOPPING
    }
    fn connecting(&self) -> bool {
        self.0.load(SeqCst) == CONNECTING
    }
    pub(crate) fn stopping(&self) -> bool {
        self.0.load(SeqCst) == STOPPING
    }
    pub(crate) fn cancelled(&self) -> bool {
        self.0.load(SeqCst) == CANCELLED
    }
    pub(crate) fn cancel(&self) {
        self.0.store(CANCELLED, SeqCst);
    }

    fn ready_at(&self, observed: Instant, deadline: Instant) -> bool {
        observed < deadline
            && matches!(
                self.0.compare_exchange(CONNECTING, RECORDING, SeqCst, SeqCst),
                Ok(_) | Err(STOPPING)
            )
    }

    /// A release seals the audio, even while connecting. A second stop explicitly cancels.
    pub(crate) fn toggle(&self) {
        let _ = self.0.fetch_update(SeqCst, SeqCst, |state| {
            Some(if state < STOPPING {
                STOPPING
            } else {
                CANCELLED
            })
        });
    }
}

pub(crate) struct Admitted {
    picked: Accepted,
    ctl: RoundControl,
}

impl Admitted {
    pub(crate) fn control(&self) -> RoundControl {
        self.ctl.clone()
    }

    /// An empty preference is auto-language only when the provider declared support.
    /// "und" is the gate's local language tag, not a forced provider wire parameter.
    pub(crate) fn gate_language(&self) -> &str {
        if self.picked.options.language.is_empty() {
            "und"
        } else {
            &self.picked.options.language
        }
    }
}

static OPEN_SLOT: LazyLock<Arc<OpenSlot>> = LazyLock::new(Arc::default);

struct WorkerProvider<'a> {
    candidate: &'a Admitted,
    connect_by: Instant,
}

impl Provider for WorkerProvider<'_> {
    type Round = Adapter<Opening<Box<dyn Transport + Send>>>;

    fn preflight(&self, _: &str) -> Result<(), Failure> {
        if !self.candidate.ctl.recording()
            || Instant::now() >= self.connect_by
            || !OPEN_SLOT.available()
        {
            return Err(Failure::Transport);
        }
        self.candidate
            .picked
            .service
            .readiness()
            .map_err(|_| Failure::Transport)?;
        if !self.candidate.ctl.recording() || Instant::now() >= self.connect_by {
            return Err(Failure::Transport);
        }
        Ok(())
    }

    fn start_round(&self, run: NonZeroU64, language: &str) -> Result<Self::Round, Failure> {
        let deadline = self.connect_by;
        // No opener exists yet. Do not start a new session for a gesture already released.
        if !self.candidate.ctl.recording() || Instant::now() >= deadline {
            return Err(Failure::Transport);
        }
        let service = self.candidate.picked.service;
        let options = self.candidate.picked.options.clone();
        let cancel = self.candidate.ctl.clone();
        let wire = Opening::start(
            OPEN_SLOT.clone(),
            deadline,
            || {},
            move |opening| {
                if cancel.cancelled() {
                    return Err(Failure::Transport);
                }
                service.open(run, &options, cancel, opening)
            },
        )?;
        Adapter::with_preroll(run, language, wire, CONNECT_SECONDS)
    }
}

#[derive(Default)]
struct SpeakCue {
    capture_seen: bool,
    shown: bool,
}

impl SpeakCue {
    /// True on the first recording tick with native frames and an open service.
    fn tick(&mut self, step: &crate::audio::b2::source::Step, recording: bool) -> bool {
        use crate::audio::b2::source::Step;
        self.capture_seen |= matches!(step, Step::Consumed(n) if *n > 0);
        if self.shown || !self.capture_seen || !recording {
            return false;
        }
        self.shown = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speak_cue_waits_for_native_frames_and_the_service_once() {
        use crate::audio::b2::source::Step;
        let mut mic_first = SpeakCue::default();
        assert!(!mic_first.tick(&Step::Consumed(64), false));
        assert!(mic_first.tick(&Step::Closed, true));
        assert!(!mic_first.tick(&Step::Consumed(64), true));
        let mut network_first = SpeakCue::default();
        assert!(!network_first.tick(&Step::Closed, true));
        assert!(!network_first.tick(&Step::Consumed(0), true));
        assert!(network_first.tick(&Step::Consumed(64), true));
        let mut stopped = SpeakCue::default();
        assert!(!stopped.tick(&Step::Consumed(64), false));
        assert!(!stopped.tick(&Step::Closed, false));
    }

    #[test]
    fn a_saved_choice_without_consent_cannot_start_a_round() {
        let choices = ClaudeDictation {
            language: "zh-TW".into(),
            keyterms: vec!["台大醫院".into()],
            ..Default::default()
        };
        assert_eq!(problem(Action::Dictate, &choices), Some(NEEDS_OPT_IN));
        assert_eq!(prepare(&choices).err(), Some(NEEDS_OPT_IN));
        // Actions this build does not offer stay refused for what they are, consent or not.
        for consent in [false, true] {
            let choices = ClaudeDictation {
                use_claude_login: consent,
                ..choices.clone()
            };
            assert_eq!(problem(Action::Wav, &choices), Some(WAV_UNSUPPORTED));
            assert_eq!(problem(Action::Rewrite, &choices), Some(REWRITE_UNSUPPORTED));
        }
    }

    /// A sign-in source with nothing to give, so no round it admits can reach the network.
    struct SignedOut;
    impl auth::Source for SignedOut {
        fn current(&self) -> Result<auth::SignIn, AuthProblem> {
            Err(AuthProblem::SignedOut)
        }
    }
    static SIGNED_OUT: SignedOut = SignedOut;

    #[test]
    fn the_ported_helper_needs_a_sign_in_before_any_connection() {
        let options = ClaudeDictation {
            language: "zh-TW".into(),
            keyterms: vec!["台大醫院".into()],
            ..ClaudeDictation::default()
        };
        let service = VoiceStream { sign_in: &SIGNED_OUT };
        assert!(service.capabilities().accept(&options).is_ok());
        assert_eq!(service.readiness(), Err(AuthProblem::SignedOut.message()));
        let deadline = Instant::now() + Duration::from_secs(1);
        let slot = Arc::new(OpenSlot::default());
        let mut wire = Opening::start(
            slot,
            deadline,
            || {},
            move |signal| {
                service.open(
                    NonZeroU64::new(1).unwrap(),
                    &options,
                    RoundControl::default(),
                    signal,
                )
            },
        )
        .unwrap();
        let mut answer = Ok(());
        while Instant::now() < deadline && answer.is_ok() {
            answer = wire.wait();
        }
        assert_eq!(answer, Err(Failure::Transport));
        assert!(take_refusal().is_none());
        assert!(user_agent().starts_with("tingzi/"));
    }

    #[test]
    fn the_registered_provider_advertises_the_claude_code_limits() {
        // Vocabulary count is the provider's own, with no built-in words taking part of it.
        let support = VOICE_STREAM.capabilities();
        assert_eq!(support.max_keyterms, claude_transport::MAX_KEYTERMS);
        assert_eq!(support.languages, &["en", "zh-TW"]);
    }

    #[test]
    fn unverified_language_and_terms_are_not_silently_sent_or_ignored() {
        let support = Capabilities {
            languages: &["en"],
            auto_language: false,
            max_keyterms: 1,
            max_keyterm_bytes: 8,
        };
        let mut choices = ClaudeDictation::default();
        assert!(support.accept(&choices).is_err());
        choices.language = "zh-TW".into();
        assert!(support.accept(&choices).is_err());
        choices.language = "en".into();
        assert!(support.accept(&choices).is_ok());
        choices.keyterms = vec!["超過八元組".into()];
        assert!(support.accept(&choices).is_err());
        choices.keyterms = vec!["醫院".into(), "ECG".into()];
        assert!(support.accept(&choices).is_err());
        choices.keyterms.pop();
        assert!(support.accept(&choices).is_ok());
    }

    #[test]
    fn cancel_wins_against_late_ready_and_second_stop() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(2);
        let c = RoundControl::default();
        c.toggle();
        assert!(c.ready_at(now, deadline));
        assert!(c.stopping() && !c.recording());
        c.toggle();
        assert!(!c.ready_at(now, deadline));
        assert!(c.cancelled());
        let c = RoundControl::default();
        assert!(c.ready_at(now, deadline));
        c.toggle();
        assert!(c.stopping() && !c.recording());
        c.toggle();
        assert!(c.cancelled());
    }

    #[test]
    fn elapsed_ready_tick_cannot_activate_recording_after_start_deadline() {
        let before_tick = Instant::now();
        let deadline = before_tick + Duration::from_millis(1);
        // The round was eligible before polling, but Ready processing (which can include
        // a pre-roll write) returned at/after the deadline.
        assert!(before_tick < deadline);
        for observed in [deadline, deadline + Duration::from_millis(1)] {
            let ctl = RoundControl::default();
            assert!(!ctl.ready_at(observed, deadline));
            ctl.toggle();
            assert!(!ctl.ready_at(observed, deadline));
        }
    }
}

pub(crate) enum Update<T> {
    Ready,
    /// A non-fatal service problem (Claudio's warning icon). Recording continues.
    Notice(claude_transport::ServiceNotice),
    Finalizing,
    /// How loud the microphone was, 0.0..1.0, for the pill's bars. Not a recognition event.
    Level(f32),
    Preview(crate::streaming_preview::Preview),
    Done(Option<(T, super::presentation::ConfirmedText)>),
    Recovered(super::session::RecoveredDraft),
    Cancelled,
    Error(String),
}

/// How long a connection may take before the round gives up. Measured on the real service with this
/// computer's Claude Code sign-in (2026-12-01): the upgrade answered in 0.85–1.33 s, so two seconds
/// left no room for a cold lookup or slower link. Bound the captured onset to this same window;
/// a failed or timed-out connection must never deliver a truncated result.
pub(super) const CONNECT_SECONDS: u8 = 4;
const CONNECT_LIMIT: Duration = Duration::from_secs(CONNECT_SECONDS as u64);
const FINALIZATION_LIMIT: Duration = Duration::from_secs(10);
/// The pill's bars are redrawn by the page every frame, so the worker only has to report often
/// enough that a spoken syllable is never missed. The other engines report one value per buffer.
const METER_WINDOW: Duration = Duration::from_millis(40);

impl Admitted {
    /// Owns CPAL and the selected provider off the UI thread for this exact generation.
    /// Completion posts the final result before the independent transport close handshake.
    pub(crate) fn run<T>(
        self,
        id: NonZeroU64,
        target: T,
        microphone: Option<&str>,
        mut emit: impl FnMut(Update<T>),
    ) {
        use super::{
            controls::Status, coordinator::Coordinator, native_coordinator::NativeStartError,
        };
        use crate::audio::b2::source::Step;

        let mut owner = Coordinator::default();
        if !self.ctl.recording() {
            return emit(Update::Cancelled);
        }
        let connect_by = Instant::now() + CONNECT_LIMIT;
        let provider = WorkerProvider {
            candidate: &self,
            connect_by,
        };
        let started = owner.begin_native(
            id,
            Some(&provider),
            target,
            None,
            self.gate_language(),
            microphone,
        );
        if self.ctl.cancelled() || (started.is_err() && self.ctl.stopping()) {
            owner.cancel(id);
            return emit(Update::Cancelled);
        }
        if Instant::now() >= connect_by {
            owner.cancel(id);
            return emit(Update::Error("Claude 連線逾時，未開始辨識。".into()));
        }
        match started {
            Ok(_) => {}
            Err(NativeStartError::Microphone(reason)) => return emit(Update::Error(reason)),
            Err(NativeStartError::Provider(_)) => {
                return emit(Update::Error("無法開始 Claude 語音辨識。".into()))
            }
        };
        let began = Instant::now();
        let mut stop_by = None;
        let mut version = owner.controls().preview.version();
        let mut notices = 0;
        let mut metered = Instant::now();
        let mut speak_cue = SpeakCue::default();
        let mut ready_checked = false;
        loop {
            if let Some((seq, notice)) = claude_transport::latest_notice(id) {
                if seq > notices {
                    notices = seq;
                    emit(Update::Notice(notice));
                }
            }
            if self.ctl.cancelled() {
                owner.cancel(id);
                return emit(Update::Cancelled);
            }
            if !ready_checked && Instant::now() >= connect_by {
                owner.cancel(id);
                return emit(Update::Error("Claude 連線逾時，未開始辨識。".into()));
            }
            // Claudio ends the round when its helper reports `closed` mid-recording.
            if self.ctl.recording() && claude_transport::take_peer_ended(id) {
                self.ctl.toggle();
            }
            if self.ctl.recording()
                && began.elapsed() >= Duration::from_secs(crate::audio::LONGEST_SECONDS as u64)
            {
                self.ctl.toggle();
            }
            if self.ctl.stopping() && stop_by.is_none() {
                owner.stop_preserving_preroll(id);
                stop_by = Some(Instant::now() + FINALIZATION_LIMIT);
                emit(Update::Finalizing);
            }
            if stop_by.is_some_and(|at| Instant::now() >= at) {
                owner.cancel(id);
                return emit(Update::Error("Claude 未在期限內送回同一輪定稿。".into()));
            }
            match owner.tick(id) {
                Ok((_, Some(mut complete))) => {
                    if self.ctl.cancelled() {
                        complete.round.cancel();
                        return emit(Update::Cancelled);
                    }
                    // pump may include a bounded write; do not publish a final that arrived
                    // after the overall stop deadline even if the provider already buffered it.
                    if stop_by.is_some_and(|at| Instant::now() >= at) {
                        complete.round.cancel();
                        return emit(Update::Error("Claude 未在期限內送回同一輪定稿。".into()));
                    }
                    emit(match complete.result {
                        super::controls::RoundEnd::Confirmed(delivery) => Update::Done(delivery),
                        super::controls::RoundEnd::Recovered(draft) => Update::Recovered(draft),
                    });
                    complete.round.finish_close();
                    return;
                }
                Ok((step, None)) => {
                    // The page drives the recording bars from these, exactly as it does for the
                    // other engines. Silence reports zero so the bars settle instead of sticking.
                    if self.ctl.recording() && metered.elapsed() >= METER_WINDOW {
                        metered = Instant::now();
                        emit(Update::Level(owner.take_level().min(1.0)));
                    }
                    let ui = owner.controls();
                    let cue = speak_cue.tick(&step, self.ctl.connecting() && ui.status == Status::Recording);
                    // An early release cannot cue the user to speak, but its pending handshake
                    // must still satisfy the same deadline before the recorded audio can finalize.
                    if !ready_checked && (cue || (self.ctl.stopping()
                        && matches!(ui.status, Status::Recording | Status::Finalizing)))
                    {
                        // Even a nonblocking read may be followed by the Adapter's bounded
                        // pre-roll write. Check again before publishing Ready to the desktop.
                        if !self.ctl.ready_at(Instant::now(), connect_by) {
                            owner.cancel(id);
                            return emit(if self.ctl.cancelled() {
                                Update::Cancelled
                            } else {
                                Update::Error("Claude 連線逾時，未開始辨識。".into())
                            });
                        }
                        ready_checked = true;
                        if cue && self.ctl.recording() {
                            emit(Update::Ready);
                        }
                    }
                    if ui.preview.version() != version {
                        version = ui.preview.version();
                        if !self.ctl.cancelled() {
                            emit(Update::Preview(ui.preview.clone()));
                        }
                    }
                    if !matches!(step, Step::Consumed(_)) {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                }
                Err(_) if self.ctl.cancelled() => return emit(Update::Cancelled),
                Err(Failure::CaptureTimeout) => {
                    return emit(Update::Error("麥克風未正常停止，本輪未交付文字。".into()))
                }
                Err(Failure::MissingFinal) => {
                    return emit(Update::Error("Claude 未送回同一輪定稿。".into()))
                }
                Err(Failure::Protocol) => {
                    return emit(Update::Error(
                        "Claude 語音回傳順序異常，本輪未交付文字。".into(),
                    ))
                }
                Err(Failure::Transport) => {
                    return emit(Update::Error(match take_refusal() {
                        Some(problem) => problem.message().into(),
                        None => "Claude 語音連線或錄音中斷，本輪未交付文字。".into(),
                    }))
                }
            }
        }
    }
}
