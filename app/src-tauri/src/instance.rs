//! One running copy of the app, and how a second launch or the Zhuyin text service talks to it.
//!
//! The names match the earlier voice window, so the text service and the Start menu shortcuts
//! work with either program.

use std::path::{Path, PathBuf};

/// Something asked of the running app from outside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Show,
    /// Compatibility signal from the input method. Being available is not a request to show UI.
    WakeOnly,
    Settings,
    Edit,
    /// Recognise this WAV file, or let the user pick one when None.
    OpenWav(Option<PathBuf>),
    /// The Zhuyin input method switched between Chinese and English.
    Chinese,
    English,
    /// Letters and digits switched between full-width and half-width.
    FullWidth,
    HalfWidth,
}

const SIGNALS: [(&str, Request); 9] = [
    ("TingziFloatReveal", Request::WakeOnly),
    ("TingziFloatShow020", Request::Show),
    ("TingziVoiceSettings", Request::Settings),
    ("TingziEditPreview", Request::Edit),
    ("TingziOpenWav", Request::OpenWav(None)),
    ("TingziChinese", Request::Chinese),
    ("TingziEnglish", Request::English),
    ("TingziFullWidth", Request::FullWidth),
    ("TingziHalfWidth", Request::HalfWidth),
];

/// A development build started with TINGZI_RECORD_KEY uses its own names, so it can run beside the installed app.
fn name(base: &str) -> String {
    // A daily or old Dev instance cannot receive requests from this build.
    if crate::preview::ACTIVE { return format!("{base}-B2-{}", crate::preview::SHA); }
    let suffix = if std::env::var_os("TINGZI_RECORD_KEY").is_some() { "Dev" } else { "" };
    format!("{base}{suffix}")
}

const WAV_REQUEST: &str = "open-wav-request.txt";

fn receive(prototype: &Request, dir: &Path) -> Request {
    if !matches!(prototype, Request::OpenWav(_)) {
        return prototype.clone();
    }
    let file = dir.join(WAV_REQUEST);
    let asked = std::fs::read_to_string(&file).ok();
    let _ = std::fs::remove_file(file);
    Request::OpenWav(asked.filter(|path| !path.is_empty()).map(PathBuf::from))
}

/// What the command line asks for. None means the arguments are not understood.
pub fn parse(arguments: &[String]) -> Option<Option<Request>> {
    match arguments {
        [] => Some(None),
        [flag] if flag == "--reveal" => Some(Some(Request::WakeOnly)),
        [flag] if flag == "--show" => Some(Some(Request::Show)),
        [flag] if flag == "--settings" => Some(Some(Request::Settings)),
        [flag] if flag == "--edit" => Some(Some(Request::Edit)),
        [flag] if flag == "--open-wav" => Some(Some(Request::OpenWav(None))),
        [flag, file] if flag == "--open-wav" => Some(Some(Request::OpenWav(Some(std::path::absolute(file).ok()?)))),
        _ => None,
    }
}

/// Claims the single-instance name. False means another copy is already running.
pub fn first() -> std::io::Result<bool> {
    crate::sys::first_instance(&name("TingziFloat020"))
}

/// Passes a request to the copy that is already running. False when it could not be reached.
pub fn forward(request: &Request) -> bool {
    prepare_signal(request, &crate::paths::data()).is_some_and(|signal| crate::sys::signal(&name(signal)))
}

fn prepare_signal(request: &Request, dir: &Path) -> Option<&'static str> {
    if let Request::OpenWav(file) = request {
        let path = file.as_ref().map(|file| file.to_string_lossy()).unwrap_or_default();
        std::fs::create_dir_all(dir).and_then(|()| std::fs::write(dir.join(WAV_REQUEST), path.as_bytes())).ok()?;
    }
    SIGNALS.iter().find(|(_, prototype)| std::mem::discriminant(prototype) == std::mem::discriminant(request)).map(|(signal, _)| *signal)
}

/// Listens for requests for the life of the app and hands each one to `handle`.
pub fn listen(handle: impl Fn(Request) + Send + 'static) {
    let names = SIGNALS.iter().map(|(signal, _)| name(signal)).collect();
    crate::sys::listen(names, move |index| {
        if let Some((_, prototype)) = SIGNALS.get(index) {
            handle(receive(prototype, &crate::paths::data()));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments(list: &[&str]) -> Vec<String> {
        list.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn only_the_wav_receiver_consumes_the_forwarded_path() {
        let dir = std::env::temp_dir().join(format!("tingzi-wav-{}-{:?}", std::process::id(), std::thread::current().id()));
        let request = Request::OpenWav(Some(dir.join("測試 錄音.wav ")));
        let signal = prepare_signal(&request, &dir).unwrap();
        let prototype = &SIGNALS.iter().find(|(s, _)| *s == signal).unwrap().1;
        assert_eq!(signal, "TingziOpenWav");
        assert_eq!(prepare_signal(&Request::WakeOnly, &dir), Some("TingziFloatReveal"));
        assert_eq!(prepare_signal(&Request::English, &dir), Some("TingziEnglish"));
        assert_eq!(receive(&Request::English, &dir), Request::English);
        assert_eq!(receive(prototype, &dir), request);
        assert!(!dir.join(WAV_REQUEST).exists());
        assert_eq!(prepare_signal(&Request::OpenWav(None), &dir), Some(signal));
        assert_eq!(receive(prototype, &dir), Request::OpenWav(None));
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn switching_input_method_never_becomes_an_explicit_show() {
        // Cold process (--reveal) and already-running process (TSF signal) take the same no-UI route.
        // --show and its forwarded signal remain the explicit recovery paths.
        let dir = tempfile::tempdir().unwrap();
        for (flag, signal, request) in [("--reveal", "TingziFloatReveal", Request::WakeOnly), ("--show", "TingziFloatShow020", Request::Show)] {
            assert_eq!(parse(&arguments(&[flag])), Some(Some(request.clone())));
            assert_eq!(prepare_signal(&request, dir.path()), Some(signal));
            let (_, delivered) = SIGNALS.iter().find(|(name, _)| *name == signal).unwrap();
            assert_eq!(receive(delivered, dir.path()), request);
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn preview_names_separate_lock_and_all_signals_from_daily_and_dev() {
        if crate::preview::ACTIVE {
            for base in std::iter::once("TingziFloat020").chain(SIGNALS.iter().map(|(n, _)| *n)) {
                let actual = name(base);
                assert_ne!(actual, base);
                assert_ne!(actual, format!("{base}Dev"));
                assert!(actual.ends_with(crate::preview::SHA));
            }
        } else if std::env::var_os("TINGZI_RECORD_KEY").is_none() {
            assert_eq!(name("TingziFloat020"), "TingziFloat020");
        }
    }

    #[test]
    fn command_line_is_understood() {
        assert_eq!(parse(&[]), Some(None));
        assert_eq!(parse(&arguments(&["--settings"])), Some(Some(Request::Settings)));
        assert_eq!(parse(&arguments(&["--reveal"])), Some(Some(Request::WakeOnly)));
        assert_eq!(parse(&arguments(&["--show"])), Some(Some(Request::Show)));
        assert_eq!(parse(&arguments(&["--open-wav"])), Some(Some(Request::OpenWav(None))));
        assert!(matches!(parse(&arguments(&["--open-wav", "a.wav"])), Some(Some(Request::OpenWav(Some(file)))) if file.is_absolute()));
        assert_eq!(parse(&arguments(&["--unknown"])), None);
        assert_eq!(parse(&arguments(&["--show", "extra"])), None);
    }
}
