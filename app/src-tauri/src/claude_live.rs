//! Tauri edge for the shared B2 worker. This never resolves a provider or touches
//! credentials. Registration/preflight are the recogniser's responsibility.
use crate::{
    deliver::{self, Desk, Desktop},
    live_diff::{self, Shown, Typist},
    recognise::claude::{self, RoundControl, Update},
    settings::Settings,
    Session,
};
use std::{num::NonZeroU64, sync::atomic::Ordering::SeqCst, time::Duration};
use tauri::{AppHandle, Manager};

/// Shown when a live-typed recording ends without its text being finished in the field.
const KEPT_IN_FIELD: &str = "已即時輸入的文字留在欄位";

pub(crate) fn start(app: &AppHandle, prefs: &Settings) {
    start_with(app, prefs, false);
}

/// Starts a Claude recording. `restore_space` is set when Claudio's held Space trigger already
/// typed a space and took it back; if the recording then types nothing, the space is put back
/// (Claudio `resolveFinalize`). False when no recording started.
pub(crate) fn start_with(app: &AppHandle, prefs: &Settings, restore_space: bool) -> bool {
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
    // Claudio types into the focused field while the user speaks. Here that happens only when
    // this recording's text is to be inserted and recording started from a known place.
    let live = here.mode() == deliver::Mode::Insert && target.window != 0;
    let sound = prefs.claude_dictation.sound;
    crate::claudio_hotkey::mark(app, crate::claudio_hotkey::Mark::Recording);
    // Retained audio from an earlier engine is neither reused nor sent to Claude.
    crate::show(
        app,
        "recording",
        "準備中…",
        "",
        false,
    );
    let app = app.clone();
    std::thread::spawn(move || {
        let current = || app.state::<Session>().run.load(SeqCst) == id.get();
        let mut typist = Typist::new(live);
        let mut keys = FieldKeys(Desktop::new(target));
        admitted.run(id, target, here.microphone_name.as_deref(), |update| {
            if !current() {
                typist.stop();
                return;
            }
            match update {
                Update::Ready => {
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
                    // Claudio plays "Pop" when the key is released.
                    if sound {
                        crate::sys::play_cue(false);
                    }
                    post_live(&app, id, &control, |app| {
                        crate::show(app, "working", "Claude 定稿中・再點一下取消", "", false);
                    })
                }
                Update::Preview(value) => {
                    if !control.cancelled() {
                        let shown = live_text(&value, &here);
                        typist.show(&shown, &mut keys);
                    }
                    post_live(&app, id, &control, move |app| {
                        crate::change_streaming_preview(app, |preview| preview.adopt(id.get(), value));
                    })
                }
                Update::Done(result) => {
                    if control.cancelled() {
                        typist.stop();
                        return post_terminal(&app, id, &control, Terminal::Cancelled, typist.typed(), None);
                    }
                    let mut history_final = None;
                    let terminal = match result {
                        Some((spot, mut confirmed)) => {
                            let raw = std::mem::take(&mut confirmed.text);
                            confirmed.text = format_final(&raw, &here, rule.as_ref());
                            history_final = history.take().map(|permit| (permit, confirmed.text.clone()));
                            if typist.live() || !typist.typed().is_empty() {
                                finish_live(&mut typist, &mut keys, confirmed.text, &control)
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
                            // Claudio renders the final over the live text; an empty final clears it.
                            if typist.live() && !typist.typed().is_empty() {
                                wait_for_keys_up(&control);
                                typist.show("", &mut keys);
                            }
                            Terminal::Error("Claude 未辨識到文字。".into())
                        }
                    };
                    if restore_space && !terminal.inserted() {
                        put_back_space(&typist, &mut keys);
                    }
                    post_terminal(&app, id, &control, terminal, typist.typed(), history_final);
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
                Update::Cancelled => {
                    typist.stop();
                    if restore_space {
                        put_back_space(&typist, &mut keys);
                    }
                    post_terminal(&app, id, &control, Terminal::Cancelled, typist.typed(), None)
                }
                Update::Error(reason) => {
                    typist.stop();
                    if restore_space {
                        put_back_space(&typist, &mut keys);
                    }
                    post_terminal(&app, id, &control, Terminal::Error(reason), typist.typed(), None)
                }
            }
        });
    });
    true
}

/// The keys of the real desktop, aimed at the field recording started from.
struct FieldKeys(Desktop);

impl live_diff::Keys for FieldKeys {
    fn here(&mut self) -> bool {
        self.0.still_there()
    }
    fn held(&mut self) -> bool {
        crate::sys::modifier_held()
    }
    fn backspaces(&mut self, count: usize) -> bool {
        crate::sys::press_backspaces(count)
    }
    fn type_text(&mut self, text: &str) -> bool {
        crate::sys::type_text(text)
    }
}

/// Claudio types one space when a recording ends with nothing typed, giving back the space its
/// held trigger produced. Only into the field recording started from.
fn put_back_space(typist: &Typist, keys: &mut FieldKeys) {
    use live_diff::Keys;
    if typist.typed().is_empty() && keys.here() {
        keys.type_text(" ");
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

/// A shortcut held to talk is still down for a moment after release; Ctrl or Alt with Backspace
/// would be a shortcut in the user's program, so wait as the paste path does.
fn wait_for_keys_up(control: &RoundControl) {
    for _ in 0..40 {
        if !crate::sys::modifier_held() || control.cancelled() {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Claudio's final: the last render turns the live text into the confirmed text in place, and
/// nothing is pasted. When that cannot happen, the field keeps what was typed and the whole
/// result opens in the preview, without the clipboard.
fn finish_live(typist: &mut Typist, keys: &mut FieldKeys, text: String, control: &RoundControl) -> Terminal {
    if typist.live() {
        wait_for_keys_up(control);
        if control.cancelled() {
            typist.stop();
            return Terminal::Cancelled;
        }
        if typist.show(&text, keys) == Shown::Typed {
            return Terminal::Done {
                outcome: deliver::Outcome {
                    copied: false,
                    inserted: true,
                    cancelled: false,
                    expand: false,
                    message: "已即時輸入文字",
                },
                text: String::new(),
            };
        }
        typist.stop();
    }
    Terminal::Done {
        outcome: deliver::Outcome {
            copied: false,
            inserted: false,
            cancelled: false,
            expand: true,
            message: "輸入位置已變更，已即時輸入的文字留在欄位，完整結果在預覽",
        },
        text,
    }
}

fn format_final(heard: &str, prefs: &Settings, rule: Option<&crate::apps::AppRule>) -> String {
    crate::apps::finish(&crate::correct(&crate::clean(heard, prefs), prefs), rule)
}

enum Terminal {
    Cancelled,
    Error(String),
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
            Self::Done { outcome, text } => ("done", outcome.message.into(), text, outcome.expand),
        }
    }
}

fn post_terminal(app: &AppHandle, id: NonZeroU64, control: &RoundControl, terminal: Terminal, typed: &str, history: Option<(crate::history::ClaudePermit, String)>) {
    let ctl = control.clone();
    let kept = !typed.is_empty();
    post(app, id, move |app| {
        let inserted = terminal.inserted() && !ctl.cancelled();
        // post() already checked the round on the UI thread. Never persist a draft, a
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
    post(app, id, move |app| {
        if !ctl.cancelled() {
            update(app);
        }
    });
}

fn post(app: &AppHandle, id: NonZeroU64, update: impl FnOnce(&AppHandle) + Send + 'static) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if handle.state::<Session>().run.load(SeqCst) == id.get() {
            update(&handle);
        }
    });
}

fn finish(
    app: &AppHandle,
    state: &'static str,
    message: impl Into<String>,
    text: String,
    expand: bool,
    inserted: bool,
) {
    app.state::<Session>().claude_live.lock().unwrap().take();
    crate::claudio_hotkey::ended();
    let message = message.into();
    crate::claudio_hotkey::mark(
        app,
        if state == "error" { crate::claudio_hotkey::error_mark(&message) } else { crate::claudio_hotkey::Mark::Idle },
    );
    deliver::end();
    if inserted {
        crate::show_inserted(app, text);
    } else {
        crate::show(app, state, message, text, expand);
    }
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
        assert_eq!(
            format_final("臺大醫院 ECG。", &prefs, Some(&rules)),
            "臺大醫院 ECG"
        );
        assert_eq!(
            format_final("臺大醫院 ECG。", &prefs, None),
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
