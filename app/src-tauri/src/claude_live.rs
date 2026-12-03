//! Tauri edge for the shared B2 worker. This never resolves a provider or touches
//! credentials. Registration/preflight are the recogniser's responsibility.
use crate::{
    deliver::{self, Desk, Desktop},
    live_diff,
    recognise::claude::{self, RoundControl, Update},
    settings::{Engine, Settings},
    Session,
};
use std::{collections::VecDeque, num::NonZeroU64, sync::{Arc, Mutex, mpsc}, sync::atomic::{AtomicBool, Ordering::SeqCst}, time::{Duration, Instant}};
use tauri::{AppHandle, Manager};

/// Shown when a live-typed recording ends without its text being finished in the field.
const KEPT_IN_FIELD: &str = "已即時輸入的文字留在欄位";

/// Start the same round for the common shortcut and the optional hold trigger.
pub(crate) fn start_round(app: &AppHandle, prefs: &Settings) -> bool {
    // An optional trigger can outlive an engine selection; it cannot admit an
    // unselected engine, inspect its readiness, or start a network round.
    if prefs.engine() != Engine::Claude {
        return false;
    }
    // Fail closed before reserving generation, target or opening I/O.
    let admitted = match claude::prepare(&prefs.claude_dictation) {
        Ok(candidate) => candidate,
        Err(reason) => {
            crate::claudio_hotkey::mark(app, crate::claudio_hotkey::error_mark(reason));
            crate::show(app, "error", reason, "", false);
            return false;
        }
    };
    if crate::busy(app) {
        return false;
    }
    let session = app.state::<Session>();
    let previous = session
        .run
        .fetch_update(SeqCst, SeqCst, |id| id.checked_add(1));
    let Some(id) = previous.ok().and_then(|id| NonZeroU64::new(id + 1)) else {
        crate::show(app, "error", "無法開始新錄音，請重新啟動聽字。", "", false);
        return false;
    };
    let mut history = crate::history::for_claude(prefs);
    let target = deliver::begin();
    let rule = crate::rule_for(Some(target));
    let here = crate::apps::effective(prefs, rule.as_ref());
    let control = admitted.control();
    *session.claude_live.lock().unwrap() = Some(control.clone());
    // Capture the original caret/selection now, never when a late first result arrives.
    let anchor = (here.mode() == deliver::Mode::Insert).then(|| crate::sys::LiveField::capture(target)).flatten();
    let sound = prefs.claude_dictation.sound;
    crate::claudio_hotkey::mark(app, crate::claudio_hotkey::Mark::Recording);
    // The preview belongs to this round from the press, which is what the recogniser's own
    // contract asks the recording owner to do. Without it the pill has nowhere to show the first
    // interim until the page happens to grow it.
    crate::change_streaming_preview(app, |preview| {
        preview.begin(id.get());
        true
    });
    // Retained audio from an earlier engine is neither reused nor sent to Claude.
    // "錄音中" is what makes the page count the seconds, so the wait for the handshake is visible.
    crate::show(app, "recording", "錄音中，等 Claude 連線", "", false);
    let app = app.clone();
    let microphone = here.microphone_name.clone();
    let (mut sender, receiver) = mailbox();
    let audio_ended = sender.sealed.clone();
    std::thread::spawn(move || {
        admitted.run(id, target, microphone.as_deref(), |update| sender.send(update));
    });
    std::thread::spawn(move || {
        let opened = Instant::now();
        let mut finalizing: Option<Instant> = None;
        let current = || app.state::<Session>().run.load(SeqCst) == id.get();
        let valid = || current() && !control.cancelled() && Desktop::new(target).confirmed_target_current();
        let mut field = Field { anchor, typed: String::new(), unknown: false };
        let slot = Arc::new(Mutex::new(None));
        receiver.drain(|update| {
            if !current() { return; }
            if terminal(&update) { slot.lock().unwrap_or_else(|p| p.into_inner()).take(); }
            match update {
                Update::Ready => {
                    crate::report::note(format!("Claude 可以說話：連線 {}", opened.elapsed().as_millis()));
                    let ready_control = control.clone();
                    post_live(&app, id, &control, move |app| {
                        if ready_control.recording() {
                            crate::show(app, "recording", "Claude 可以說話", "", false);
                            if sound {
                                crate::sys::play_cue(true);
                            }
                        }
                    });
                }
                Update::Finalizing => {
                    finalizing = Some(Instant::now());
                    // Claudio plays "Pop" when the key is released.
                    if sound {
                        crate::sys::play_cue(false);
                    }
                    post_live(&app, id, &control, |app| {
                        crate::show(app, "working", "Claude 定稿中・再點一下取消", "", false);
                    })
                }
                Update::Level(peak) => {
                    let recording = control.recording();
                    post_live(&app, id, &control, move |app| {
                        if recording {
                            crate::publish_level(app, id.get(), peak);
                        }
                    });
                }
                Update::Preview(value) => {
                    if control.cancelled() { return; }
                    if field.anchor.as_ref().is_some_and(|a| a.drafts()) && !crate::sys::modifier_held() {
                        field.write(&live_text(&value, &here), &|| !audio_ended.load(SeqCst) && valid());
                    }
                    // At most one pending snapshot on the UI thread too.
                    let queued = slot.lock().unwrap_or_else(|p| p.into_inner()).replace(value).is_some();
                    if !queued {
                        let pending = slot.clone();
                        let ended = audio_ended.clone();
                        post_live(&app, id, &control, move |app| {
                            let value = pending.lock().unwrap_or_else(|p| p.into_inner()).take();
                            if let Some(value) = value.filter(|_| !ended.load(SeqCst)) {
                                crate::change_streaming_preview(app, |preview| preview.adopt(id.get(), value));
                            }
                        });
                    }
                }
                Update::Done(result) => {
                    if let Some(at) = finalizing {
                        crate::report::note(format!("Claude 定稿抵達：{} ms", at.elapsed().as_millis()));
                    }
                    if control.cancelled() {
                        return post_terminal(&app, id, &control, Terminal::Cancelled, &field.typed, None);
                    }
                    let mut history_final = None;
                    let terminal = match result {
                        Some((spot, mut confirmed)) => {
                            let cleaned = crate::clean(&confirmed.text, &here);
                            confirmed.text = crate::finish_voice_text(&cleaned, &here, rule.as_ref());
                            history_final = history.take().map(|permit| (permit, confirmed.text.clone()));
                            // A directed write needs an EDIT control proved at the original caret, so most
                            // programs never anchor. Nothing was written then, so send it the way the other
                            // engines do. A field that refused or timed out keeps its no-fallback promise.
                            let unanchored = field.anchor.is_none() && field.typed.is_empty() && !field.unknown;
                            if here.mode() == deliver::Mode::Insert && !unanchored {
                                field.finish(confirmed.text, &valid, &control)
                            } else {
                                let visible = confirmed.text.clone();
                                let accepted =
                                    confirmed.deliver(here.mode(), &mut Desktop::new(spot), || {
                                        if control.cancelled() {
                                            0
                                        } else {
                                            app.state::<Session>().run.load(SeqCst)
                                        }
                                    });
                                let text = accepted.preview.unwrap_or(visible);
                                Terminal::from_delivery(accepted.outcome, text)
                            }
                        }
                        None => {
                            if !field.typed.is_empty() { field.write("", &valid); }
                            Terminal::Error("Claude 未辨識到文字。".into())
                        }
                    };
                    post_terminal(&app, id, &control, terminal, &field.typed, history_final);
                }
                // Shown by the live-typing status work; until then the round just continues.
                Update::Notice(_) => {
                    // Claudio shows its warning icon for two seconds on a non-fatal service error.
                    // The service's own words are not shown or logged; recording continues.
                    let (state, warning, usual) = if control.recording() {
                        ("recording", "Claude 回報辨識問題，繼續錄音", "Claude 錄音中")
                    } else {
                        ("working", "Claude 回報辨識問題，仍在定稿", "Claude 定稿中・再點一下取消")
                    };
                    post_live(&app, id, &control, move |app| {
                        // Back to the recording mark if the round is still running then.
                        crate::claudio_hotkey::mark_then(app, crate::claudio_hotkey::Mark::Warning, crate::claudio_hotkey::Mark::Recording);
                        crate::show(app, state, warning, "", false)
                    });
                    let (later, ctl, recording) = (app.clone(), control.clone(), control.recording());
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_secs(2));
                        // Only if the round is still in the same phase; a later status wins.
                        if ctl.recording() == recording && !ctl.cancelled() {
                            post_live(&later, id, &ctl, move |app| crate::show(app, state, usual, "", false));
                        }
                    });
                }
                Update::Recovered(draft) => {
                    let terminal = Terminal::Recovered { draft, kept: !field.typed.is_empty() };
                    post_terminal(&app, id, &control, terminal, &field.typed, None)
                }
                Update::Cancelled => {
                    post_terminal(&app, id, &control, Terminal::Cancelled, &field.typed, None)
                }
                Update::Error(reason) => {
                    post_terminal(&app, id, &control, Terminal::Error(reason), &field.typed, None)
                }
            }
        });
    });
    true
}

/// The capture pump never waits on a desktop/native-window call, even for the final.
struct Sender<T> { events: Arc<Mutex<VecDeque<Update<T>>>>, wake: mpsc::SyncSender<()>, sealed: Arc<AtomicBool> }
struct Receiver<T> { events: Arc<Mutex<VecDeque<Update<T>>>>, wake: mpsc::Receiver<()> }

fn mailbox<T>() -> (Sender<T>, Receiver<T>) {
    let events = Arc::new(Mutex::new(VecDeque::new()));
    let (tx, rx) = mpsc::sync_channel(1);
    (Sender { events: events.clone(), wake: tx, sealed: Arc::new(AtomicBool::new(false)) }, Receiver { events, wake: rx })
}

fn terminal<T>(e: &Update<T>) -> bool {
    matches!(e, Update::Done(_) | Update::Recovered(_) | Update::Error(_) | Update::Cancelled)
}

impl<T> Sender<T> {
    fn send(&mut self, event: Update<T>) {
        if self.sealed.load(SeqCst) { return; }
        let end = terminal(&event);
        if end { self.sealed.store(true, SeqCst); }
        {
            let mut events = self.events.lock().unwrap_or_else(|p| p.into_inner());
            if end { events.clear(); }
            else { events.retain(|old| std::mem::discriminant(old) != std::mem::discriminant(&event)); }
            events.push_back(event);
        }
        // Closed means the consumer is gone. Full means it already has a wakeup.
        let _ = self.wake.try_send(());
    }
}

impl<T> Receiver<T> {
    fn drain(self, mut handle: impl FnMut(Update<T>)) {
        while self.wake.recv().is_ok() {
            loop {
                // Never hold the queue lock while applying a desktop operation.
                let next = self.events.lock().unwrap_or_else(|p| p.into_inner()).pop_front();
                let Some(event) = next else { break };
                let end = terminal(&event);
                handle(event);
                if end { return; }
            }
        }
    }
}

/// Refusal/uncertainty permanently revokes writes for this recording. Never fall back to
/// a paste or a second insertion: a timed-out operation might already have been applied.
struct Field { anchor: Option<crate::sys::LiveField>, typed: String, unknown: bool }
impl Field {
    fn write(&mut self, text: &str, valid: &dyn Fn() -> bool) -> bool {
        let Some(a) = self.anchor.as_ref() else { return false };
        match a.apply(&self.typed, text, valid) {
            deliver::ConfirmedWrite::Inserted => { self.typed.clear(); self.typed.push_str(text); true }
            why => { self.unknown = why == deliver::ConfirmedWrite::Unknown; self.anchor = None; false }
        }
    }

    fn finish(&mut self, text: String, valid: &dyn Fn() -> bool, control: &RoundControl) -> Terminal {
        // Directed Edit messages are not keyboard events and do not interpret held modifiers.
        if control.cancelled() { return Terminal::Cancelled; }
        let inserted = self.write(&text, valid);
        let message = if inserted { "已輸入文字" } else if self.unknown {
            "無法確認欄位是否已輸入，請先檢查；不會自動重送"
        } else if self.typed.is_empty() { "無法確認原欄位或游標，完整結果在預覽" }
        else { "欄位保留先前的文字，完整結果在預覽" };
        Terminal::Done {
            outcome: deliver::Outcome { copied: false, inserted, cancelled: false, expand: !inserted, message },
            text: if inserted { String::new() } else { text },
        }
    }
}

/// What the field shows while the user speaks: the preview's committed segments and tail joined
/// as Claudio does, in the script the user chose. Tidying, the user's words and program rules
/// wait for the final, whose diff then rewrites only what they changed.
fn live_text(view: &crate::streaming_preview::Preview, prefs: &Settings) -> String {
    let committed = view.segments.min(view.sentences.len());
    let tail = view.sentences.get(committed).map(String::as_str);
    let text = live_diff::target_of(&view.sentences[..committed], tail);
    deliver::convert_script(&text, prefs.simplified)
}

enum Terminal {
    Cancelled,
    Error(String),
    Recovered {
        draft: crate::recognise::session::RecoveredDraft,
        kept: bool,
    },
    Done {
        outcome: deliver::Outcome,
        text: String,
    },
}

impl Terminal {
    fn inserted(&self) -> bool {
        matches!(self, Self::Done { outcome, .. } if outcome.inserted)
    }

    fn may_keep_final(&self, control: &RoundControl) -> bool {
        !control.cancelled() && matches!(self, Self::Done { outcome, .. } if !outcome.cancelled)
    }

    fn from_delivery(outcome: deliver::Outcome, text: String) -> Self {
        if !outcome.cancelled || outcome.inserted || outcome.copied {
            Self::Done { outcome, text }
        } else {
            Self::Cancelled
        }
    }

    // Recheck *at main-thread application*, not just posting. Escape may clear the
    // view after a completion/error was already queued. Report a confirmed earlier
    // side effect honestly, but do not reopen editable text or errors on cancel.
    fn apply(self, control: &RoundControl) -> (&'static str, String, String, bool) {
        if control.cancelled() {
            match self {
                Self::Done { outcome, .. } if outcome.inserted || outcome.copied => {
                    let message = if outcome.cancelled && outcome.copied && !outcome.inserted {
                        "已複製文字，已停止後續操作"
                    } else {
                        outcome.message
                    };
                    return ("done", message.into(), String::new(), false);
                }
                _ => return ("idle", "已取消".into(), String::new(), false),
            }
        }
        match self {
            Self::Cancelled => ("idle", "已取消".into(), String::new(), false),
            Self::Error(reason) => ("error", reason, String::new(), false),
            Self::Recovered { draft, kept } => {
                use crate::recognise::session::RecoveryReason;
                let reason = match draft.reason {
                    RecoveryReason::NoData => "服務沒有回傳確認定稿",
                    RecoveryReason::Deadline => "等待服務定稿逾時",
                    RecoveryReason::PeerClosed => "連線中斷",
                };
                let suffix = if kept { format!("・{KEPT_IN_FIELD}") } else { String::new() };
                ("done", format!("{reason}，僅保留回復稿{suffix}"), draft.text, true)
            }
            Self::Done { outcome, text } => ("done", outcome.message.into(), text, outcome.expand),
        }
    }
}

fn post_terminal(app: &AppHandle, id: NonZeroU64, control: &RoundControl, terminal: Terminal, typed: &str, history: Option<(crate::history::ClaudePermit, String)>) {
    let ctl = control.clone();
    let kept = !typed.is_empty();
    crate::post_voice_round(app, id.get(), move |app| {
        let inserted = terminal.inserted() && !ctl.cancelled();
        // The shared UI dispatcher already checked the round. Never persist a draft, a
        // cancelled delivery (even if partially copied) or a terminal from a prior round.
        if terminal.may_keep_final(&ctl) {
            if let Some((permit, confirmed)) = history {
                permit.save(&confirmed, inserted);
            }
        }
        let (state, mut message, text, expand) = terminal.apply(&ctl);
        // Text typed while speaking is not taken back on cancel or failure, as in Claudio.
        if kept && matches!(state, "idle" | "error") {
            message = format!("{message}・{KEPT_IN_FIELD}");
        }
        crate::report::note(format!("Claude 送出：插入 {inserted}，{message}"));
        finish(app, state, message, text, expand, inserted);
    });
}

// A queued draft/Ready is obsolete if the user cancelled after it was posted.
fn post_live(
    app: &AppHandle,
    id: NonZeroU64,
    control: &RoundControl,
    update: impl FnOnce(&AppHandle) + Send + 'static,
) {
    let ctl = control.clone();
    crate::post_voice_round(app, id.get(), move |app| {
        if !ctl.cancelled() && app.state::<Session>().claude_live.lock().unwrap().is_some() {
            update(app);
        }
    });
}

fn finish(
    app: &AppHandle,
    state: &'static str,
    message: String,
    text: String,
    expand: bool,
    inserted: bool,
) {
    app.state::<Session>().claude_live.lock().unwrap().take();
    crate::claudio_hotkey::ended();
    crate::claudio_hotkey::mark(
        app,
        if state == "error" { crate::claudio_hotkey::error_mark(&message) } else { crate::claudio_hotkey::Mark::Idle },
    );
    deliver::end();
    crate::show_voice_terminal(app, state, message, text, expand, inserted);
}

pub(crate) fn control(session: &Session) -> Option<RoundControl> {
    session.claude_live.lock().unwrap().clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(inserted: bool, copied: bool) -> deliver::Outcome {
        deliver::Outcome {
            inserted,
            copied,
            cancelled: false,
            expand: true,
            message: "完成",
        }
    }

    #[test]
    fn recovered_results_stay_in_preview_and_are_not_history_eligible() {
        use crate::recognise::session::{RecoveredDraft, RecoveryReason};
        let payload = || RecoveredDraft { reason: RecoveryReason::PeerClosed, text: "保留這份稿".into() };
        let control = RoundControl::default();
        assert!(terminal(&Update::<()>::Recovered(payload())));
        let recovered = || Terminal::Recovered { draft: payload(), kept: true };
        assert!(!recovered().inserted());
        assert!(!recovered().may_keep_final(&control));
        let (state, label, preview, expand) = recovered().apply(&control);
        assert_eq!(state, "done");
        assert!(label.contains("回復稿") && label.contains(KEPT_IN_FIELD));
        assert_eq!(preview, "保留這份稿");
        assert!(expand);
        control.cancel();
        assert_eq!(recovered().apply(&control), ("idle", "已取消".into(), String::new(), false));
    }

    #[test]
    fn slow_desktop_does_not_backpressure_audio_or_replay_drafts_after_terminal() {
        let (mut tx, rx) = mailbox::<()>();
        let (entered, blocked) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let sealed = tx.sealed.clone();
        let worker = std::thread::spawn(move || {
            let mut seen = Vec::new();
            rx.drain(|u| match u {
                Update::Ready => {
                    entered.send(()).unwrap();
                    resume.recv_timeout(Duration::from_secs(2)).unwrap();
                    assert!(sealed.load(SeqCst)); // delayed desktop must not start an obsolete edit
                    seen.push("ready");
                }
                Update::Done(None) => seen.push("terminal"),
                _ => panic!("pending draft/status survived terminal"),
            });
            seen
        });
        tx.send(Update::Ready);
        blocked.recv_timeout(Duration::from_secs(2)).unwrap();
        for n in 0..128 {
            let mut preview = crate::streaming_preview::Preview::default();
            preview.sentences.push(n.to_string());
            tx.send(Update::Preview(preview));
        }
        {
            let q = tx.events.lock().unwrap();
            assert_eq!(q.len(), 1);
            assert!(matches!(&q[0], Update::Preview(p) if p.sentences == ["127"]));
        }
        tx.send(Update::Done(None));
        tx.send(Update::Preview(Default::default()));
        tx.send(Update::Cancelled);
        release.send(()).unwrap();
        assert_eq!(worker.join().unwrap(), ["ready", "terminal"]);
    }

    // Only the caller decides to fall back to a paste; finish itself never touches the desktop.
    #[test]
    fn finish_without_anchor_keeps_the_complete_final_without_touching_the_desktop() {
        let mut field = Field { anchor: None, typed: String::new(), unknown: false };
        let c = RoundControl::default();
        let result = field.finish("原輪定稿".into(), &|| panic!("no desktop probe"), &c);
        assert!(matches!(result, Terminal::Done { outcome, text } if outcome.expand && !outcome.inserted && !outcome.copied && text == "原輪定稿"));
        c.cancel();
        assert!(matches!(field.finish("不重送".into(), &|| panic!("no probe"), &c), Terminal::Cancelled));
    }

    #[test]
    fn only_an_uncancelled_confirmed_terminal_may_reach_history() {
        let control = RoundControl::default();
        let final_text = Terminal::from_delivery(output(false, false), "完整預覽".into());
        assert!(final_text.may_keep_final(&control));
        assert!(!Terminal::Error("測試".into()).may_keep_final(&control));
        assert!(!Terminal::Cancelled.may_keep_final(&control));
        let partial = deliver::Outcome { cancelled: true, ..output(false, true) };
        assert!(!Terminal::from_delivery(partial, "曾複製".into()).may_keep_final(&control));
        control.cancel();
        assert!(!final_text.may_keep_final(&control));
    }

    #[test]
    fn final_respects_the_original_apps_punctuation_preference() {
        let rules = crate::apps::AppRule {
            drop_final_stop: true,
            ..Default::default()
        };
        let prefs = Settings {
            tidy: false,
            use_phrases: false,
            learn_fixes: false,
            use_replacements: false,
            ..Default::default()
        };
        let cleaned = crate::clean(" 臺大醫院 ECG。 ", &prefs);
        assert_eq!(
            crate::finish_voice_text(&cleaned, &prefs, Some(&rules)),
            "臺大醫院 ECG"
        );
        assert_eq!(
            crate::finish_voice_text(&cleaned, &prefs, None),
            "臺大醫院 ECG。"
        );
    }

    #[test]
    fn queued_final_and_error_observe_escape_before_main_thread_application() {
        let control = RoundControl::default();
        let queued_final = Terminal::from_delivery(output(false, false), "不能再顯示".into());
        let queued_error = Terminal::Error("不能蓋掉取消".into());
        control.cancel();
        for update in [queued_final, queued_error] {
            assert_eq!(
                update.apply(&control),
                ("idle", "已取消".into(), String::new(), false)
            );
        }
    }

    #[test]
    fn escape_during_clipboard_write_reports_already_performed_copy() {
        let control = RoundControl::default();
        control.cancel();
        let partial = deliver::Outcome {
            message: "已取消",
            cancelled: true,
            ..output(false, true)
        };
        let pending = Terminal::from_delivery(partial, "不顯示".into());
        assert_eq!(
            pending.apply(&control),
            (
                "done",
                "已複製文字，已停止後續操作".into(),
                String::new(),
                false
            )
        );
    }

    #[test]
    fn cancelled_after_real_delivery_does_not_claim_no_side_effect_or_reopen_preview() {
        let control = RoundControl::default();
        for (inserted, copied) in [(true, false), (false, true)] {
            let queued_final = Terminal::from_delivery(output(inserted, copied), "不重開".into());
            control.cancel();
            assert_eq!(
                queued_final.apply(&control),
                ("done", "完成".into(), String::new(), false)
            );
        }
    }
}
