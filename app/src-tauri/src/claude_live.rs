//! Tauri edge for the shared B2 worker. This never resolves a provider or touches
//! credentials. Registration/preflight are the recogniser's responsibility.
use crate::{
    deliver::{self, Desktop},
    recognise::claude::{self, RoundControl, Update},
    settings::Settings,
    Session,
};
use std::{num::NonZeroU64, sync::atomic::Ordering::SeqCst};
use tauri::{AppHandle, Manager};

pub(crate) fn start(app: &AppHandle, prefs: &Settings) {
    // Fail closed before reserving generation, target or opening I/O.
    let admitted = match claude::prepare(&prefs.claude_dictation) {
        Ok(candidate) => candidate,
        Err(reason) => return crate::show(app, "error", reason, "", false),
    };
    if crate::busy(app) {
        return;
    }
    let session = app.state::<Session>();
    let previous = session
        .run
        .fetch_update(SeqCst, SeqCst, |id| id.checked_add(1));
    let Some(id) = previous.ok().and_then(|id| NonZeroU64::new(id + 1)) else {
        return crate::show(app, "error", "無法開始新錄音，請重新啟動聽字。", "", false);
    };
    let target = deliver::begin();
    let rule = crate::rule_for(Some(target));
    let here = crate::apps::effective(prefs, rule.as_ref());
    let control = admitted.control();
    *session.claude_live.lock().unwrap() = Some(control.clone());
    // Retained audio from an earlier engine is neither reused nor sent to Claude.
    crate::show(
        app,
        "recording",
        "正在連線 Claude，取消不會交付文字",
        "",
        false,
    );
    let app = app.clone();
    std::thread::spawn(move || {
        let current = || app.state::<Session>().run.load(SeqCst) == id.get();
        admitted.run(id, target, here.microphone_name.as_deref(), |update| {
            if !current() {
                return;
            }
            match update {
                Update::Ready => post_live(&app, id, &control, |app| {
                    crate::show(app, "recording", "Claude 錄音中", "", false);
                }),
                Update::Finalizing => post_live(&app, id, &control, |app| {
                    crate::show(app, "working", "Claude 定稿中・再點一下取消", "", false);
                }),
                Update::Preview(value) => post_live(&app, id, &control, move |app| {
                    crate::change_streaming_preview(app, |preview| preview.adopt(id.get(), value));
                }),
                Update::Done(result) => {
                    if control.cancelled() {
                        return post_terminal(&app, id, &control, Terminal::Cancelled);
                    }
                    let terminal = if let Some((spot, mut confirmed)) = result {
                        let raw = std::mem::take(&mut confirmed.text);
                        confirmed.text = format_final(&raw, &here, rule.as_ref());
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
                    } else {
                        Terminal::Error("Claude 未辨識到文字。".into())
                    };
                    post_terminal(&app, id, &control, terminal);
                }
                Update::Cancelled => post_terminal(&app, id, &control, Terminal::Cancelled),
                Update::Error(reason) => post_terminal(&app, id, &control, Terminal::Error(reason)),
            }
        });
    });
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

fn post_terminal(app: &AppHandle, id: NonZeroU64, control: &RoundControl, terminal: Terminal) {
    let ctl = control.clone();
    post(app, id, move |app| {
        let (state, message, text, expand) = terminal.apply(&ctl);
        finish(app, state, message, text, expand);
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
) {
    app.state::<Session>().claude_live.lock().unwrap().take();
    deliver::end();
    crate::show(app, state, message, text, expand);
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
