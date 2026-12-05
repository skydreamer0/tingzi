//! Sign-in state for independent Claude dictation, ported from the fixed Claudio revision.
//!
//! Claudio decides, at the start of every recording, whether it may open a connection:
//! it asks for the current sign-in, refuses to go on without one, treats a passed expiry
//! as "sign in again", never renews the sign-in itself, and keeps nothing on disk. Those
//! decisions live here, and the sign-in comes from Claude Code's own login on this machine:
//! a token the user handed over in `CLAUDE_CODE_OAUTH_TOKEN`, or the file Claude Code keeps
//! under its settings directory. This app reads that login, never writes or renews it, and
//! sends it only as the bearer of one voice connection — never into a setting, a log, a
//! problem report or a file of its own. Whether the installed app may use it at all is still
//! gated in `recognise::claude::registered`; see issue #98 for the choice that opens it.
#![allow(
    dead_code,
    reason = "The sign-in is asked for only while a Claude round runs."
)]

use std::{
    fmt,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Why a round may not start. `Copy` and free of any account data, so it can be shown,
/// logged and passed to the status display as is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AuthProblem {
    /// The source could not be read (Claudio: the store lookup failed).
    Unreadable,
    /// No sign-in is stored on this computer; the user has to sign in first.
    SignedOut,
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
        matches!(self, Self::SignedOut | Self::Expired | Self::Rejected)
    }

    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Unreadable => "讀不到 Claude Code 的登入狀態，請稍後再試。",
            Self::SignedOut => "這台電腦還沒有 Claude Code 的登入，請先登入 Claude Code 後再試。",
            Self::Malformed => "Claude Code 的登入狀態無法使用，請重新登入 Claude Code。",
            Self::Expired => "Claude Code 的登入已過期，請重新登入後再試。",
            Self::Rejected => "Claude 不接受目前的登入，請重新登入 Claude Code 後再試。",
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

/// Claude Code's own login, read anew for every round the way Claudio reads its store.
///
/// Two sources, in the order Claude Code itself prefers them: a token the user exported as
/// `CLAUDE_CODE_OAUTH_TOKEN` (from `claude setup-token`, valid for a year and stated to belong to
/// the subscription), then the file Claude Code writes under its settings directory. The file
/// holds the logins of every connector as well; only the `claudeAiOauth` object is looked at.
/// Nothing read here is kept: the round hands the bearer to the connection and lets go of it.
/// `pub(super)` only so the provider can name the value below; reading it goes through [`Source`].
pub(super) struct ClaudeCode;

/// The sign-in behind the two sources, decided without touching the machine so the rules stay
/// testable: `token` is the exported one, `store` what reading Claude Code's file produced —
/// `Ok(None)` means no file, so no sign-in on this computer, and `Err` a file that could not be read.
fn from_host(
    token: Option<String>,
    store: impl FnOnce() -> std::io::Result<Option<Vec<u8>>>,
) -> Result<SignIn, AuthProblem> {
    let token = token.filter(|value| !value.trim().is_empty());
    if let Some(token) = token {
        let bearer = Bearer::new(token).ok_or(AuthProblem::Malformed)?;
        return Ok(SignIn::new(bearer, None));
    }
    let store = store().map_err(|_| AuthProblem::Unreadable)?.ok_or(AuthProblem::SignedOut)?;
    let raw = std::str::from_utf8(&store).map_err(|_| AuthProblem::Malformed)?;
    SignIn::from_oauth_json(raw)
}

/// The token the user handed over for Claude Code, when one is exported. A blank export is no
/// export, which is also how [`from_host`] treats the value it is handed.
fn exported_token() -> Option<String> {
    std::env::var("CLAUDE_CODE_OAUTH_TOKEN")
        .ok()
        .filter(|value| !value.trim().is_empty())
}

impl Source for ClaudeCode {
    fn current(&self) -> Result<SignIn, AuthProblem> {
        from_host(exported_token(), crate::sys::claude_code_login)
    }
}

/// The sign-in source the installed app's provider runs on. Whether a round may *use* it at all is
/// the user's choice on the settings page, applied in `recognise::claude::registered` and off until
/// that switch exists (issue #98); this module only knows how to read a sign-in.
pub(super) static CLAUDE_CODE: ClaudeCode = ClaudeCode;

/// Whether the sign-in lets a round start, asked before the microphone opens. Reads the source the
/// way a round would, then lets go of the sign-in. The source is a parameter so a test can examine
/// a round that has no sign-in without reading this computer's.
pub(super) fn problem_from(source: &dyn Source) -> Option<AuthProblem> {
    admit(source, SystemTime::now()).err()
}

/// The sign-in for one round. Called once per round on the thread that opens the
/// connection, so a sign-in renewed since the previous round is picked up.
pub(super) fn round_from(source: &dyn Source) -> Result<Bearer, AuthProblem> {
    admit(source, SystemTime::now())
}

fn admit(source: &dyn Source, now: SystemTime) -> Result<Bearer, AuthProblem> {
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

/// One line for `--claudio-check login` on this computer: which source answers, and whether the
/// sign-in it gives is usable now. Every round reads the source again, so the line is a snapshot.
pub(crate) fn checked(now: SystemTime) -> String {
    let origin = match exported_token() {
        Some(_) => "導出的 CLAUDE_CODE_OAUTH_TOKEN 權杖",
        None => "Claude Code 存下的登入檔",
    };
    describe(origin, CLAUDE_CODE.current(), now)
}

/// The same line written from what a source answered, kept apart from [`checked`] so the wording is
/// testable without reading a machine. It carries no value, no account and no file path: the check
/// saves its output to a file the user may attach to a problem report.
fn describe(origin: &str, sign_in: Result<SignIn, AuthProblem>, now: SystemTime) -> String {
    let sign_in = match sign_in {
        Ok(sign_in) => sign_in,
        Err(problem) => return format!("{origin}：{}", problem.message()),
    };
    let stated = match sign_in.expires {
        None => "沒有寫到期時間，可以使用".to_string(),
        Some(at) => match at.duration_since(now) {
            Ok(left) => format!("還有 {} 分鐘到期", left.as_secs() / 60),
            Err(passed) => format!("已過期 {} 分鐘", passed.duration().as_secs() / 60),
        },
    };
    format!("{origin}：{stated}。")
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
        admit(source, now()).map(|bearer| bearer.expose().to_string())
    }

    fn host(token: Option<&str>, store: std::io::Result<Option<&str>>) -> Result<String, AuthProblem> {
        let store = store.map(|bytes| bytes.map(str::as_bytes).map(<[u8]>::to_vec));
        from_host(token.map(str::to_string), || store).map(|sign_in| sign_in.bearer.expose().to_string())
    }

    #[test]
    fn an_exported_token_is_used_before_the_stored_sign_in() {
        for (token, valid) in [("made-up-exported", true), ("two\nlines", false)] {
            assert_eq!(from_host(Some(token.into()), || panic!("unexpected disk access")).is_ok(), valid);
        }
        let stored = r#"{"claudeAiOauth":{"accessToken":"made-up-stored"}}"#;
        assert_eq!(host(Some("made-up-exported"), Ok(Some(stored))).as_deref(), Ok("made-up-exported"));
        // A blank export is no export; the stored sign-in is read instead.
        assert_eq!(host(Some("   "), Ok(Some(stored))).as_deref(), Ok("made-up-stored"));
        // An export that cannot be a header value is a fault, not a reason to try the file.
        assert_eq!(host(Some("two\nlines"), Ok(Some(stored))), Err(AuthProblem::Malformed));
    }

    #[test]
    fn the_stored_sign_in_is_parsed_with_the_oauth_rules() {
        let fresh = r#"{"claudeAiOauth":{"accessToken":"made-up-stored","expiresAt":1800000060000}}"#;
        assert_eq!(host(None, Ok(Some(fresh))).as_deref(), Ok("made-up-stored"));
        for bad in ["not json", "{}", r#"{"claudeAiOauth":{"accessToken":""}}"#] {
            assert_eq!(host(None, Ok(Some(bad))), Err(AuthProblem::Malformed), "{bad}");
        }
        let bytes = vec![0xff, 0xfe];
        assert_eq!(
            from_host(None, || Ok(Some(bytes))).unwrap_err(),
            AuthProblem::Malformed
        );
    }

    #[test]
    fn no_sign_in_at_all_says_so_rather_than_blaming_the_disk() {
        assert_eq!(host(None, Ok(None)), Err(AuthProblem::SignedOut));
        assert_eq!(host(None, Err(std::io::Error::other("made up"))), Err(AuthProblem::Unreadable));
        assert!(AuthProblem::SignedOut.needs_login());
        assert!(!AuthProblem::Unreadable.needs_login());
    }

    #[test]
    fn the_login_check_names_the_source_and_the_time_left_never_the_value() {
        let bearer = Bearer::new("made-up-value".into()).unwrap();
        let soon = SignIn::new(bearer, Some(now() + Duration::from_secs(120)));
        let line = describe("Claude Code 存下的登入檔", Ok(soon), now());
        assert!(line.starts_with("Claude Code 存下的登入檔：還有 2 分鐘到期"), "{line}");
        assert!(!line.contains("made-up-value"), "{line}");
        let older = SignIn::new(Bearer::new("made-up-value".into()).unwrap(), Some(now() - Duration::from_secs(120)));
        assert!(describe("來源", Ok(older), now()).contains("已過期 2 分鐘"));
        let unstated = SignIn::new(Bearer::new("made-up-value".into()).unwrap(), None);
        assert!(describe("來源", Ok(unstated), now()).contains("沒有寫到期時間"));
        assert_eq!(
            describe("來源", Err(AuthProblem::SignedOut), now()),
            format!("來源：{}", AuthProblem::SignedOut.message())
        );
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
            AuthProblem::Unreadable,
            AuthProblem::SignedOut,
            AuthProblem::Malformed,
            AuthProblem::Expired,
            AuthProblem::Rejected,
        ] {
            let text = problem.message();
            assert!(!text.is_empty() && text.ends_with('。') && text.contains("Claude"));
            assert!(!text.contains("claude auth"));
            let asks_to_sign_in = text.contains("請先登入") || text.contains("請重新登入");
            // A store this app cannot parse hints at re-logging in but stays a fault: the user's
            // own Claude Code may be perfectly signed in, and the round has nothing to show for it.
            assert_eq!(problem.needs_login(), asks_to_sign_in && problem != AuthProblem::Malformed);
        }
    }
}
