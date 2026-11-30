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
                    crate::change_streaming_preview(app, |preview| {
                        *preview = value;
                        true
                    });
                }),
                Update::Done(result) => {
                    if control.cancelled() {
                        return post(&app, id, |app| {
                            finish(app, "idle", "已取消", String::new(), false)
                        });
                    }
                    if let Some((spot, mut confirmed)) = result {
                        let raw = std::mem::take(&mut confirmed.text);
                        confirmed.text = crate::correct(&crate::clean(&raw, &here), &here);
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
                        let result = accepted.outcome;
                        post(&app, id, move |app| {
                            if result.cancelled {
                                finish(app, "idle", "已取消", String::new(), false);
                            } else {
                                finish(app, "done", result.message, text, result.expand);
                            }
                        });
                    } else {
                        post(&app, id, |app| {
                            finish(app, "error", "Claude 未辨識到文字。", String::new(), false)
                        });
                    }
                }
                Update::Cancelled => post(&app, id, |app| {
                    finish(app, "idle", "已取消", String::new(), false)
                }),
                Update::Error(reason) => post(&app, id, move |app| {
                    finish(app, "error", reason, String::new(), false)
                }),
            }
        });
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
