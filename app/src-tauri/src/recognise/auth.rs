//! Sign-in state for independent Claude dictation, ported from the fixed Claudio revision.
//!
//! Claudio decides, at the start of every recording, whether it may open a connection:
//! it asks for the current sign-in, refuses to go on without one, treats a passed expiry
//! as "sign in again", never renews the sign-in itself, and keeps nothing on disk. Those
//! decisions live here. Where the sign-in comes from does not: that is a [`Source`], and
//! the installed app registers none. This module never reads another program's stored
//! login, and nothing here opens a connection.
#![allow(
    dead_code,
    reason = "No authorized sign-in source is registered for the installed app."
)]

use std::{
    fmt,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Why a round may not start. `Copy` and free of any account data, so it can be shown,
/// logged and passed to the status display as is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AuthProblem {
    /// No authorized sign-in source exists for this app. Not a user error.
    NoSource,
    /// The source could not be read (Claudio: the store lookup failed).
    Unreadable,
    /// The source answered, but not with a usable sign-in (Claudio: parse failed, or no token).
    Malformed,
    /// The sign-in has passed its expiry and the source could not supply a newer one.
    Expired,
    /// The service refused the sign-in while connecting.
    Rejected,
}

impl AuthProblem {
    /// Claudio shows its key icon for these and its warning icon for the rest.
    pub(crate) fn needs_login(self) -> bool {
        matches!(self, Self::Expired | Self::Rejected)
    }

    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::NoSource => super::adapter::PRODUCT_UNAVAILABLE,
            Self::Unreadable => "讀不到 Claude 的登入狀態，請稍後再試。",
            Self::Malformed => "Claude 的登入狀態無法使用，請重新登入 Claude。",
            Self::Expired => "Claude 的登入已過期，請重新登入 Claude 後再試。",
            Self::Rejected => "Claude 不接受目前的登入，請重新登入 Claude 後再試。",
        }
    }
}

/// The value sent as the bearer of one connection. It cannot be printed, compared, cloned
/// or serialized, and its memory is overwritten when the round lets go of it.
pub(super) struct Bearer(String);

impl Bearer {
    /// Empty, padded or multi-line values are not a sign-in: they would corrupt a header.
    pub(super) fn new(value: String) -> Option<Self> {
        let usable = !value.is_empty()
            && value.len() <= 8192
            && value.bytes().all(|byte| byte.is_ascii_graphic());
        let bearer = Self(value);
        usable.then_some(bearer)
    }

    /// Only the code that writes the connection's authorization header may call this.
    pub(super) fn expose(&self) -> &str {
        &self.0
    }
}

impl Drop for Bearer {
    fn drop(&mut self) {
        // Safety: zero bytes are valid UTF-8, and the string is not read again.
        for byte in unsafe { self.0.as_bytes_mut() } {
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
    }
}

impl fmt::Debug for Bearer {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("Bearer(…)")
    }
}

/// One sign-in as a source reports it.
#[derive(Debug)]
pub(super) struct SignIn {
    bearer: Bearer,
    /// None when the source states no expiry; Claudio's helper then uses it as is.
    expires: Option<SystemTime>,
}

impl SignIn {
    pub(super) fn new(bearer: Bearer, expires: Option<SystemTime>) -> Self {
        Self { bearer, expires }
    }

    /// Claudio's stores count expiry in milliseconds since 1970. A zero or negative
    /// count is a passed expiry, not a missing one.
    pub(super) fn with_expiry_millis(bearer: Bearer, millis: Option<i64>) -> Self {
        let expires = millis
            .map(|at| UNIX_EPOCH + Duration::from_millis(u64::try_from(at).unwrap_or_default()));
        Self::new(bearer, expires)
    }

    /// Claudio's rule exactly: usable strictly before the stated instant, with no margin.
    pub(super) fn expired(&self, now: SystemTime) -> bool {
        self.expires.is_some_and(|at| now >= at)
    }

    /// The shape Claudio's stores hold: a JSON object with a `claudeAiOauth` object inside,
    /// carrying `accessToken` and an `expiresAt` count of milliseconds. This reads a string a
    /// [`Source`] would have in hand; it does not locate, open or read any store itself.
    ///
    /// Where Claudio's two readers disagree, this follows the cloud helper, not the Swift app:
    /// a missing `expiresAt` means "no stated expiry", used as is, rather than a hard failure.
    /// A present but non-integer `expiresAt` is malformed. A missing or unusable token is
    /// malformed. Nothing read here is logged.
    pub(super) fn from_oauth_json(raw: &str) -> Result<Self, AuthProblem> {
        let root: serde_json::Value =
            serde_json::from_str(raw).map_err(|_| AuthProblem::Malformed)?;
        let oauth = root.get("claudeAiOauth").ok_or(AuthProblem::Malformed)?;
        let token = oauth
            .get("accessToken")
            .and_then(serde_json::Value::as_str)
            .ok_or(AuthProblem::Malformed)?;
        let bearer = Bearer::new(token.to_string()).ok_or(AuthProblem::Malformed)?;
        let expires = match oauth.get("expiresAt") {
            None | Some(serde_json::Value::Null) => None,
            Some(value) => Some(value.as_i64().ok_or(AuthProblem::Malformed)?),
        };
        Ok(Self::with_expiry_millis(bearer, expires))
    }
}

/// Where a sign-in comes from. An implementation states what it is entitled to read; the
/// rules in [`admit`] are the same for all of them.
pub(super) trait Source: Sync {
    /// The sign-in as it stands now, without prompting the user and without network I/O.
    fn current(&self) -> Result<SignIn, AuthProblem>;

    /// A newer sign-in after `stale` expired. Claudio has no renewal of its own: the
    /// program that owns the sign-in renews it, and the next recording reads the result.
    /// The default keeps that behaviour. A source that owns its sign-in may renew here —
    /// that goes beyond Claudio's behaviour and is an extension point, not a ported step.
    fn renew(&self, stale: SignIn) -> Result<SignIn, AuthProblem> {
        drop(stale);
        Err(AuthProblem::Expired)
    }
}

/// The sign-in source of the installed app.
fn registered() -> Option<&'static dyn Source> {
    // None until a supported way for an independent app to sign in to this service exists.
    // The stored login of Claude Code or of any other program is not such a source.
    //
    // A source would read its platform's secret store (on macOS the keychain, on Windows the
    // credential manager — the two hold the login under different names) and hand the bytes to
    // `SignIn::from_oauth_json`. That read is the external condition this module stops short of:
    // the parsing and the per-round rules above are in place and tested, but no store is read
    // and no login is sent anywhere. See issue #98 for the access condition that gates it.
    None
}

/// Whether a round may start, asked before the microphone opens. Reads the source the
/// way a round would, then lets go of the sign-in.
pub(crate) fn problem() -> Option<AuthProblem> {
    admit(registered(), SystemTime::now()).err()
}

/// The sign-in for one round. Called once per round on the thread that opens the
/// connection, so a sign-in renewed since the previous round is picked up.
pub(super) fn for_round() -> Result<Bearer, AuthProblem> {
    admit(registered(), SystemTime::now())
}

fn admit(source: Option<&dyn Source>, now: SystemTime) -> Result<Bearer, AuthProblem> {
    let source = source.ok_or(AuthProblem::NoSource)?;
    let mut sign_in = source.current()?;
    if sign_in.expired(now) {
        sign_in = source.renew(sign_in)?;
        if sign_in.expired(now) {
            return Err(AuthProblem::Expired);
        }
    }
    Ok(sign_in.bearer)
}

/// What the connection attempt reported, for the two answers that concern the sign-in.
/// Other statuses stay transport failures.
pub(super) fn refused(http_status: u16) -> Option<AuthProblem> {
    matches!(http_status, 401 | 403).then_some(AuthProblem::Rejected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    const NOW: Duration = Duration::from_millis(1_800_000_000_000);

    fn now() -> SystemTime {
        UNIX_EPOCH + NOW
    }

    fn sign_in(value: &str, expires_in_ms: Option<i64>) -> SignIn {
        let at = expires_in_ms.map(|delta| NOW.as_millis() as i64 + delta);
        SignIn::with_expiry_millis(Bearer::new(value.into()).unwrap(), at)
    }

    /// A made-up source. `renewed` is what a renewal would hand back, if anything.
    struct Fixture {
        current: Result<(&'static str, Option<i64>), AuthProblem>,
        renewed: Option<(&'static str, Option<i64>)>,
        reads: AtomicUsize,
    }

    impl Fixture {
        fn new(current: Result<(&'static str, Option<i64>), AuthProblem>) -> Self {
            Self {
                current,
                renewed: None,
                reads: AtomicUsize::new(0),
            }
        }
    }

    impl Source for Fixture {
        fn current(&self) -> Result<SignIn, AuthProblem> {
            self.reads.fetch_add(1, SeqCst);
            self.current.map(|(value, expiry)| sign_in(value, expiry))
        }

        fn renew(&self, stale: SignIn) -> Result<SignIn, AuthProblem> {
            drop(stale);
            self.renewed
                .map(|(value, expiry)| sign_in(value, expiry))
                .ok_or(AuthProblem::Expired)
        }
    }

    fn outcome(source: &Fixture) -> Result<String, AuthProblem> {
        admit(Some(source), now()).map(|bearer| bearer.expose().to_string())
    }

    #[test]
    fn the_installed_app_has_no_sign_in_source() {
        assert_eq!(problem(), Some(AuthProblem::NoSource));
        assert_eq!(for_round().err(), Some(AuthProblem::NoSource));
        assert_eq!(
            AuthProblem::NoSource.message(),
            super::super::adapter::PRODUCT_UNAVAILABLE
        );
        assert!(!AuthProblem::NoSource.needs_login());
    }

    #[test]
    fn expiry_is_judged_at_the_stated_instant_without_a_margin() {
        assert!(!sign_in("made-up", Some(1)).expired(now()));
        assert!(sign_in("made-up", Some(0)).expired(now()));
        assert!(sign_in("made-up", Some(-1)).expired(now()));
        assert!(!sign_in("made-up", None).expired(now()));
        let epoch = SignIn::with_expiry_millis(Bearer::new("made-up".into()).unwrap(), Some(-5));
        assert!(epoch.expired(now()));
    }

    #[test]
    fn a_current_sign_in_is_used_and_an_expired_one_asks_for_login() {
        assert_eq!(
            outcome(&Fixture::new(Ok(("made-up-a", Some(60_000))))).as_deref(),
            Ok("made-up-a")
        );
        assert_eq!(
            outcome(&Fixture::new(Ok(("made-up-a", None)))).as_deref(),
            Ok("made-up-a")
        );
        let expired = outcome(&Fixture::new(Ok(("made-up-a", Some(-1))))).unwrap_err();
        assert_eq!(expired, AuthProblem::Expired);
        assert!(expired.needs_login());
    }

    #[test]
    fn a_renewal_must_itself_be_current() {
        let mut source = Fixture::new(Ok(("made-up-old", Some(-1))));
        source.renewed = Some(("made-up-new", Some(60_000)));
        assert_eq!(outcome(&source).as_deref(), Ok("made-up-new"));
        source.renewed = Some(("made-up-new", Some(0)));
        assert_eq!(outcome(&source), Err(AuthProblem::Expired));
    }

    #[test]
    fn every_round_reads_the_source_again() {
        let source = Fixture::new(Ok(("made-up-a", Some(60_000))));
        for _ in 0..3 {
            outcome(&source).unwrap();
        }
        assert_eq!(source.reads.load(SeqCst), 3);
    }

    #[test]
    fn read_and_format_failures_are_faults_not_login_prompts() {
        for fault in [AuthProblem::Unreadable, AuthProblem::Malformed] {
            assert_eq!(outcome(&Fixture::new(Err(fault))), Err(fault));
            assert!(!fault.needs_login());
        }
    }

    #[test]
    fn only_sign_in_refusals_become_login_prompts() {
        for status in [401, 403] {
            assert!(refused(status).is_some_and(AuthProblem::needs_login));
        }
        for status in [101, 200, 400, 404, 429, 500, 503] {
            assert_eq!(refused(status), None);
        }
    }

    #[test]
    fn the_oauth_shape_is_parsed_with_the_helpers_lenient_expiry_rule() {
        // Made-up values; no real store is read and nothing is sent.
        let with_expiry = r#"{"claudeAiOauth":{"accessToken":"made-up-token","expiresAt":1800000060000}}"#;
        let parsed = SignIn::from_oauth_json(with_expiry).unwrap();
        assert_eq!(parsed.bearer.expose(), "made-up-token");
        assert!(!parsed.expired(now()));

        // Helper rule: no expiresAt means no stated expiry, not a failure (Swift would reject).
        let no_expiry = r#"{"claudeAiOauth":{"accessToken":"made-up-token"}}"#;
        assert!(!SignIn::from_oauth_json(no_expiry).unwrap().expired(now()));
        let null_expiry = r#"{"claudeAiOauth":{"accessToken":"made-up-token","expiresAt":null}}"#;
        assert!(SignIn::from_oauth_json(null_expiry).unwrap().expires.is_none());

        // A stated expiry already in the past is honoured as expired.
        let stale = r#"{"claudeAiOauth":{"accessToken":"made-up-token","expiresAt":1}}"#;
        assert!(SignIn::from_oauth_json(stale).unwrap().expired(now()));
    }

    #[test]
    fn a_malformed_or_tokenless_oauth_shape_is_rejected() {
        for bad in [
            "not json",
            "{}",
            r#"{"claudeAiOauth":{}}"#,
            r#"{"claudeAiOauth":{"accessToken":""}}"#,
            r#"{"claudeAiOauth":{"accessToken":"has space"}}"#,
            r#"{"claudeAiOauth":{"accessToken":123}}"#,
            r#"{"claudeAiOauth":{"accessToken":"made-up-token","expiresAt":"soon"}}"#,
        ] {
            assert_eq!(SignIn::from_oauth_json(bad).unwrap_err(), AuthProblem::Malformed, "{bad}");
        }
    }

    #[test]
    fn a_bearer_is_one_printable_line_and_never_shows_its_value() {
        for bad in ["", " padded", "two\nlines", "tab\there", "非ASCII"] {
            assert!(Bearer::new(bad.into()).is_none(), "{bad:?}");
        }
        assert!(Bearer::new("x".repeat(8193)).is_none());
        let kept = sign_in("made-up-value", Some(1));
        let shown = format!("{kept:?}");
        assert!(!shown.contains("made-up-value"), "{shown}");
    }

    #[test]
    fn messages_never_name_a_command_or_carry_account_data() {
        for problem in [
            AuthProblem::NoSource,
            AuthProblem::Unreadable,
            AuthProblem::Malformed,
            AuthProblem::Expired,
            AuthProblem::Rejected,
        ] {
            let text = problem.message();
            assert!(!text.is_empty() && text.ends_with('。') && !text.contains("claude auth"));
            assert_eq!(problem.needs_login(), text.contains("重新登入") && problem != AuthProblem::Malformed);
        }
    }
}
