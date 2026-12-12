//! Looks for a newer version on the project's GitHub Releases page, at most once a day, and
//! installs it only when the user asks. With the check turned off, nothing here touches the network
//! unless the user presses the button to check now.

use crate::{fetch, paths, settings::Settings};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};

const LATEST: &str = "https://api.github.com/repos/skydreamer0/tingzi/releases/latest";
/// Every address taken from the answer must start with one of these, so a changed or forged answer cannot send the user elsewhere.
const PAGES: &str = "https://github.com/skydreamer0/tingzi/releases/";
/// Leads to the latest release's page; read when the API refuses to answer.
const LATEST_PAGE: &str = "https://github.com/skydreamer0/tingzi/releases/latest";
const DOWNLOADS: &str = "https://github.com/skydreamer0/tingzi/releases/download/";
const DAY: u64 = 24 * 60 * 60;
/// How long after start the automatic check waits, so it does not compete with the first dictation.
const SETTLE: Duration = Duration::from_secs(20);
/// The most characters of release notes kept; the page links to the rest.
const LONGEST_NOTES: usize = 4000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// The address of the `.sha256` file published beside the installer.
    pub checksum: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub page: String,
    /// None when the release has no installer for this system; the page is opened instead.
    pub installer: Option<Asset>,
}

/// What the last check found, kept so the settings page can show it without asking again.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Record {
    /// Seconds since 1970 of the last successful check.
    checked: u64,
    /// Seconds since 1970 when the automatic check last asked, whether or not it got an answer.
    #[serde(default)]
    tried: u64,
    latest: Option<Release>,
}

#[derive(Serialize)]
pub struct UpdateState {
    current: &'static str,
    /// Seconds since 1970 of the last successful check; 0 when there has not been one.
    checked: u64,
    /// The newer release, if the last check found one.
    offered: Option<Release>,
    installing: bool,
}

static INSTALLING: AtomicBool = AtomicBool::new(false);

impl UpdateState {
    fn fresh_since(&self, previous: u64) -> bool {
        self.checked != 0 && self.checked != previous
    }
}

/// The numbers of a version such as `v0.8.1`; None for anything else, including pre-releases.
fn parts(version: &str) -> Option<Vec<u64>> {
    let numbers = version.trim().trim_start_matches(['v', 'V']);
    let parts = numbers.split('.').map(|part| part.parse::<u64>().ok()).collect::<Option<Vec<_>>>()?;
    (!parts.is_empty()).then_some(parts)
}

/// Whether `offered` is a later version than `current`; 0.8 and 0.8.0 are the same.
pub fn newer(current: &str, offered: &str) -> bool {
    let (Some(mut current), Some(mut offered)) = (parts(current), parts(offered)) else {
        return false;
    };
    let length = current.len().max(offered.len());
    current.resize(length, 0);
    offered.resize(length, 0);
    offered > current
}

/// Whether a day has passed since `checked`. A clock set back counts as due, so a wrong date cannot stop the checks for good.
fn due(checked: u64, now: u64) -> bool {
    now < checked || now - checked >= DAY
}

fn automatic_check_due(record: &Record, now: u64) -> bool {
    due(record.checked.max(record.tried), now)
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// The release described by GitHub's answer, with the installer for this system when there is one and its checksum is published beside it.
fn read_release(answer: &serde_json::Value, installer: Option<(&str, &str)>) -> Option<Release> {
    let text = |value: &serde_json::Value, key: &str| value.get(key).and_then(serde_json::Value::as_str).map(str::to_owned);
    let version = text(answer, "tag_name")?;
    parts(&version)?;
    let page = text(answer, "html_url").filter(|page| page.starts_with(PAGES))?;
    let notes = text(answer, "body").unwrap_or_default().chars().take(LONGEST_NOTES).collect::<String>().trim().to_owned();
    let assets = answer.get("assets").and_then(serde_json::Value::as_array).cloned().unwrap_or_default();
    let address = |asset: &serde_json::Value| text(asset, "browser_download_url").filter(|url| url.starts_with(DOWNLOADS));
    let installer = installer.and_then(|(starts, ends)| {
        let asset = assets.iter().find(|asset| text(*asset, "name").is_some_and(|name| name.starts_with(starts) && name.ends_with(ends)))?;
        let name = text(asset, "name")?;
        let checksum = assets.iter().find(|other| text(*other, "name").as_deref() == Some(format!("{name}.sha256").as_str())).and_then(address)?;
        let size = asset.get("size").and_then(serde_json::Value::as_u64).filter(|size| *size > 0)?;
        Some(Asset { url: address(asset)?, name, size, checksum })
    });
    Some(Release { version, notes, page, installer })
}

fn record_file() -> PathBuf {
    paths::data().join("update-check.json")
}

fn load() -> Record {
    std::fs::read_to_string(record_file()).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

fn store(record: &Record) {
    let _ = std::fs::create_dir_all(paths::data());
    if let Ok(text) = serde_json::to_string(record) {
        let _ = std::fs::write(record_file(), text);
    }
}

fn user_agent() -> String {
    format!("Tingzi/{}", env!("CARGO_PKG_VERSION"))
}

/// Only a rate-limit response should switch to the public release page.
fn rate_limited(status: u16, headers: &reqwest::header::HeaderMap) -> bool {
    status == 429 || (status == 403 && (
        headers.get("x-ratelimit-remaining").is_some_and(|value| value.as_bytes() == b"0")
        || headers.get(reqwest::header::RETRY_AFTER).and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok()).is_some()
    ))
}

/// Asks GitHub for the latest release.
fn ask() -> Result<Release, String> {
    let failed = "無法檢查更新，請確認網路連線。";
    let answer = fetch::client(LATEST)?
        .get(LATEST)
        .header("User-Agent", user_agent())
        .header("Accept", "application/vnd.github+json")
        .send()
        .map_err(|_| failed)?;
    if !answer.status().is_success() {
        let status = answer.status().as_u16();
        if !rate_limited(status, answer.headers()) {
            return Err(failed.into());
        }
        return from_page(crate::sys::UPDATE_INSTALLER).ok_or_else(|| {
            crate::report::note(format!("檢查更新：GitHub 回應 {status} 且暫時限流，下載頁也讀不到"));
            "GitHub 暫時限制查詢次數，請稍後再檢查。".into()
        });
    }
    let answer = answer.json::<serde_json::Value>().map_err(|_| failed)?;
    read_release(&answer, crate::sys::UPDATE_INSTALLER).ok_or_else(|| "更新資訊的格式不對，請到專案首頁查看。".into())
}

/// The project release page must end in a single numeric version tag.
fn tag_of_page(page: &str) -> Option<String> {
    let tag = page.strip_prefix(PAGES)?.strip_prefix("tag/")?;
    parts(tag)?;
    Some(tag.to_owned())
}

fn from_page(installer: Option<(&str, &str)>) -> Option<Release> {
    let client = fetch::client(LATEST_PAGE).ok()?;
    release_from_page(installer, |url| {
        let answer = client.head(url).header("User-Agent", user_agent()).send().ok()?;
        if !answer.status().is_success() {
            return None;
        }
        let length = answer.headers().get(reqwest::header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok()?.parse().ok());
        Some((answer.url().to_string(), length))
    })
}

fn asset_on_github(destination: &str) -> bool {
    reqwest::Url::parse(destination).ok().is_some_and(|url| {
        url.scheme() == "https" && url.port_or_known_default() == Some(443)
            && url.username().is_empty() && url.password().is_none()
            && match url.host_str() {
                Some("github.com") => destination.starts_with(DOWNLOADS),
                Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com") => true,
                _ => false,
            }
    })
}

fn release_from_page(
    installer: Option<(&str, &str)>,
    mut head: impl FnMut(&str) -> Option<(String, Option<u64>)>,
) -> Option<Release> {
    let (page, _) = head(LATEST_PAGE)?;
    let version = tag_of_page(&page)?;
    let installer = installer.and_then(|(starts, ends)| {
        let name = format!("{starts}{}{ends}", short(&version));
        let url = format!("{DOWNLOADS}{version}/{name}");
        let checksum = format!("{url}.sha256");
        let (asset_destination, size) = head(&url)?;
        let size = size.filter(|size| *size > 0)?;
        let (checksum_destination, _) = head(&checksum)?;
        if !asset_on_github(&asset_destination) || !asset_on_github(&checksum_destination) {
            return None;
        }
        Some(Asset { name, url, size, checksum })
    });
    Some(Release { version, notes: String::new(), page, installer })
}

/// Asks now, keeps the answer, and returns what the page shows.
fn check_now() -> Result<UpdateState, String> {
    let latest = ask()?;
    let checked = now();
    let record = Record { checked, tried: checked, latest: Some(latest) };
    store(&record);
    Ok(state(record))
}

fn state(record: Record) -> UpdateState {
    let current = env!("CARGO_PKG_VERSION");
    let latest = record.latest.filter(|release| record.checked != 0 && parts(&release.version).is_some());
    UpdateState {
        current,
        checked: if latest.is_some() { record.checked } else { 0 },
        offered: latest.filter(|release| newer(current, &release.version)),
        installing: INSTALLING.load(Ordering::Relaxed),
    }
}

/// How often the running app looks at whether a day has passed since the last check.
const LOOK_AGAIN: Duration = Duration::from_secs(60 * 60);
/// How long to wait before asking again while the user is recording or a dictation is being recognised.
const WHILE_BUSY: Duration = Duration::from_secs(30);

/// Automatic updates: at start and then once an hour, a check is made if a day has passed since the
/// last one. A newer version's installer is downloaded and checked in the background; then the user
/// is asked, once per start of the app, whether to install it now. Nothing happens while the check is off.
pub fn start(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(SETTLE);
        let mut asked: Option<String> = None;
        loop {
            // The user may have turned the check off since the app started.
            if Settings::load().check_updates {
                look(&app, &mut asked);
            }
            std::thread::sleep(LOOK_AGAIN);
        }
    });
}

fn look(app: &AppHandle, asked: &mut Option<String>) {
    let mut record = load();
    let last_check = record.checked;
    let earlier = record.latest.as_ref().map(|release| release.version.clone());
    let tried = now();
    let state = if automatic_check_due(&record, tried) {
        record.tried = tried;
        store(&record);
        check_now().unwrap_or_else(|reason| {
            crate::report::note(format!("自動檢查更新失敗：{reason}"));
            state(record)
        })
    } else { state(record) };
    // An open About page needs the successful check time even without an offer.
    if state.fresh_since(last_check) {
        let _ = app.emit("update", &state);
    }
    let Some(offered) = state.offered.clone() else { return };
    if asked.as_deref() == Some(&offered.version) {
        return;
    }
    let Some(installer) = offered.installer.as_ref() else {
        // Without an installer for this system the user can only be told; once per version.
        if earlier.as_deref() != Some(&offered.version) {
            let _ = app.emit("notice", format!("聽字有新版 {}，可到設定的「關於」頁下載", short(&offered.version)));
        }
        *asked = Some(offered.version.clone());
        return;
    };
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return;
    }
    let ready = fetch_installer(app, installer);
    INSTALLING.store(false, Ordering::SeqCst);
    let Ok(file) = ready else { return };
    // Never interrupt a dictation.
    while crate::busy(app) {
        std::thread::sleep(WHILE_BUSY);
    }
    *asked = Some(offered.version.clone());
    let question = format!(
        "聽字新版 {} 已經下載好了。\n\n要現在安裝嗎？安裝時語音浮窗會暫時關閉，裝好後自動開啟；設定、詞表、學習資料與模型都會保留。\n\n按「取消」的話，下次開啟聽字時會再問一次，也可以到設定的「關於」頁安裝。",
        short(&offered.version)
    );
    if crate::dialogs::confirm(0, &question) && !run_installer(&file, true) {
        let _ = app.emit("notice", "無法啟動安裝程式，請到設定的「關於」頁再試一次");
    }
}

fn short(version: &str) -> &str {
    version.trim_start_matches(['v', 'V'])
}

#[tauri::command]
pub fn update_state() -> UpdateState {
    state(load())
}

/// The page's button: asks even when the automatic check is off, because the user pressed it.
#[tauri::command(async)]
pub fn update_check() -> Result<UpdateState, String> {
    check_now()
}

/// The installer's expected SHA-256, the first word of the `.sha256` file.
fn read_checksum(text: &str) -> Option<String> {
    let word = text.split_whitespace().next()?.to_ascii_lowercase();
    (word.len() == 64 && word.chars().all(|letter| letter.is_ascii_hexdigit())).then_some(word)
}

fn hash_of(file: &Path) -> Option<String> {
    let mut source = std::fs::File::open(file).ok()?;
    let mut hash = Sha256::new();
    std::io::copy(&mut source, &mut hash).ok()?;
    Some(hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}

/// The offered installer on this computer, checked against its published SHA-256: one downloaded
/// earlier is used again if it still matches, otherwise it is downloaded, carrying on from a part
/// left by an interrupted try.
fn fetch_installer(app: &AppHandle, installer: &Asset) -> Result<PathBuf, String> {
    let client = fetch::client(&installer.url)?;
    let checksum = client
        .get(&installer.checksum)
        .header("User-Agent", user_agent())
        .send()
        .ok()
        .filter(|answer| answer.status().is_success())
        .and_then(|answer| answer.text().ok())
        .and_then(|text| read_checksum(&text))
        .ok_or("無法取得新版的檢查碼，請稍後再試。")?;
    let folder = paths::data().join("updates");
    std::fs::create_dir_all(&folder).map_err(|_| "無法建立下載資料夾，請確認磁碟空間。")?;
    let file = folder.join(&installer.name);
    let part = folder.join(format!("{}.part", installer.name));
    // Earlier versions' installers are not needed again; a part of this one is kept so the download carries on.
    if let Ok(entries) = std::fs::read_dir(&folder) {
        for entry in entries.flatten().filter(|entry| entry.path() != file && entry.path() != part) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    if hash_of(&file).as_deref() == Some(checksum.as_str()) {
        return Ok(file);
    }
    let tell = |stage: &'static str, have: u64| {
        let _ = app.emit("update-progress", (stage, have, installer.size));
    };
    fetch::download(&client, &installer.url, installer.size, &checksum, &part, fetch::CHUNK, &|| false, &tell)?;
    std::fs::rename(&part, &file).map_err(|_| "無法寫入下載的檔案，請確認磁碟空間。")?;
    Ok(file)
}

/// Starts the installer. `quiet` shows only its progress, for an update the user agreed to in one
/// question; otherwise its usual pages. Windows asks for administrator permission either way.
fn run_installer(file: &Path, quiet: bool) -> bool {
    let mut command = Command::new(file);
    if quiet {
        command.args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART"]);
    }
    // Should the system refuse to start it directly, opening it the usual way still asks for permission and shows its pages.
    command.spawn().is_ok() || crate::dialogs::open(&file.to_string_lossy())
}

/// The page's button: downloads the offered installer (or uses the one already downloaded), checks
/// it and starts it; the installer closes this window and opens the new one. Without an installer
/// for this system, opens the release page. Returns what the page tells the user.
#[tauri::command(async)]
pub fn update_install(app: AppHandle) -> Result<String, String> {
    let offered = state(load()).offered.ok_or("目前已是最新版。")?;
    let Some(installer) = offered.installer else {
        return if crate::dialogs::open(&offered.page) {
            Ok("已開啟下載頁，請依頁面說明安裝新版。".into())
        } else {
            Err("無法開啟下載頁。".into())
        };
    };
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return Err("新版正在下載，請稍候。".into());
    }
    let ready = fetch_installer(&app, &installer);
    INSTALLING.store(false, Ordering::SeqCst);
    let ready = ready.inspect_err(|reason| crate::report::note(format!("下載新版 {} 失敗：{reason}", offered.version)))?;
    if !run_installer(&ready, false) {
        crate::report::note("無法啟動安裝程式");
        return Err("無法啟動安裝程式。".into());
    }
    crate::report::note(format!("開啟新版 {} 的安裝程式", offered.version));
    Ok("安裝程式已開啟。依畫面完成安裝後，語音浮窗會自動換成新版。".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn versions_compare_by_number() {
        assert!(newer("0.7.7", "v0.7.8"));
        assert!(newer("0.7.7", "v0.8"));
        assert!(newer("0.7.9", "v0.7.10"));
        assert!(newer("0.9.9", "v1.0.0"));
        assert!(!newer("0.7.7", "v0.7.7"));
        assert!(!newer("0.8.0", "v0.8"));
        assert!(!newer("0.8.0", "v0.7.10"));
        assert!(!newer("0.7.7", "v0.8.0-rc1"));
        assert!(!newer("0.7.7", "latest"));
        assert!(!newer("0.7.7", ""));
    }

    #[test]
    fn checks_at_most_once_a_day() {
        assert!(due(0, 1_800_000_000));
        assert!(!due(1_800_000_000, 1_800_000_000 + DAY - 1));
        assert!(due(1_800_000_000, 1_800_000_000 + DAY));
        assert!(due(1_800_000_000, 1_700_000_000));
    }

    #[test]
    fn a_failed_automatic_check_waits_a_day() {
        let mut record: Record = serde_json::from_value(json!({ "checked": DAY, "latest": null })).unwrap();
        assert_eq!(record.tried, 0);
        assert!(!automatic_check_due(&record, 2 * DAY - 1));
        record.tried = 2 * DAY;
        assert!(!automatic_check_due(&record, 3 * DAY - 1));
        assert!(automatic_check_due(&record, 3 * DAY));
    }

    #[test]
    fn an_open_settings_page_gets_the_first_success_even_without_a_new_version() {
        let unchanged = state(Record::default());
        assert!(!unchanged.fresh_since(0));
        let latest = read_release(&answer(json!([])), None);
        let checked = state(Record { checked: DAY, latest, ..Record::default() });
        assert!(checked.offered.is_none());
        assert!(checked.fresh_since(0));
        assert!(!checked.fresh_since(DAY));
    }

    #[test]
    fn a_date_without_a_valid_release_is_not_a_confirmed_update_result() {
        assert_eq!(state(Record { checked: DAY, ..Record::default() }).checked, 0);
        let mut release = read_release(&answer(json!([])), None).unwrap();
        release.version = "unknown".into();
        assert_eq!(state(Record { checked: DAY, latest: Some(release), ..Record::default() }).checked, 0);
    }

    fn answer(assets: serde_json::Value) -> serde_json::Value {
        json!({
            "tag_name": "v0.8.0",
            "html_url": "https://github.com/skydreamer0/tingzi/releases/tag/v0.8.0",
            "body": "## 這一版改了什麼\n- 檢查更新\n",
            "assets": assets,
        })
    }

    fn asset(name: &str, size: u64) -> serde_json::Value {
        json!({ "name": name, "size": size, "browser_download_url": format!("{DOWNLOADS}v0.8.0/{name}") })
    }

    const WINDOWS: Option<(&str, &str)> = Some(("Tingzi-Setup-", "-x64.exe"));

    #[test]
    fn finds_the_installer_and_its_checksum() {
        let release = read_release(
            &answer(json!([
                asset("Tingzi-0.8.0-windows-x64.zip", 9),
                asset("Tingzi-Setup-0.8.0-x64.exe", 1234),
                asset("Tingzi-Setup-0.8.0-x64.exe.sha256", 90),
            ])),
            WINDOWS,
        )
        .unwrap();
        assert_eq!(release.version, "v0.8.0");
        assert_eq!(release.notes, "## 這一版改了什麼\n- 檢查更新");
        let installer = release.installer.unwrap();
        assert_eq!(installer.name, "Tingzi-Setup-0.8.0-x64.exe");
        assert_eq!(installer.size, 1234);
        assert!(installer.checksum.ends_with("/Tingzi-Setup-0.8.0-x64.exe.sha256"));
    }

    #[test]
    fn an_installer_without_a_checksum_or_from_elsewhere_is_not_offered() {
        let unchecked = read_release(&answer(json!([asset("Tingzi-Setup-0.8.0-x64.exe", 1234)])), WINDOWS).unwrap();
        assert_eq!(unchecked.installer, None);
        let mut elsewhere = asset("Tingzi-Setup-0.8.0-x64.exe", 1234);
        elsewhere["browser_download_url"] = json!("https://example.com/Tingzi-Setup-0.8.0-x64.exe");
        let moved = read_release(&answer(json!([elsewhere, asset("Tingzi-Setup-0.8.0-x64.exe.sha256", 90)])), WINDOWS).unwrap();
        assert_eq!(moved.installer, None);
        // macOS has no installer yet, so the page is offered.
        let mac = read_release(&answer(json!([asset("Tingzi-Setup-0.8.0-x64.exe", 1234), asset("Tingzi-Setup-0.8.0-x64.exe.sha256", 90)])), None).unwrap();
        assert_eq!(mac.installer, None);
    }

    #[test]
    fn an_answer_pointing_elsewhere_is_ignored() {
        let mut moved = answer(json!([]));
        moved["html_url"] = json!("https://example.com/tingzi");
        assert_eq!(read_release(&moved, WINDOWS), None);
        let mut unnamed = answer(json!([]));
        unnamed["tag_name"] = json!("nightly");
        assert_eq!(read_release(&unnamed, WINDOWS), None);
    }

    #[test]
    fn reads_the_version_from_the_release_page() {
        assert_eq!(tag_of_page("https://github.com/skydreamer0/tingzi/releases/tag/v0.9.0").as_deref(), Some("v0.9.0"));
        // Without releases, `latest` stays on the list of releases.
        assert_eq!(tag_of_page("https://github.com/skydreamer0/tingzi/releases"), None);
        assert_eq!(tag_of_page("https://github.com/skydreamer0/tingzi/releases/tag/nightly"), None);
        assert_eq!(tag_of_page("https://example.com/skydreamer0/tingzi/releases/tag/v0.9.0"), None);
    }

    #[test]
    fn only_rate_limits_fall_back() {
        let mut headers = reqwest::header::HeaderMap::new();
        assert!(!rate_limited(403, &headers));
        assert!(rate_limited(429, &headers));
        headers.insert("x-ratelimit-remaining", "0".parse().unwrap());
        assert!(rate_limited(403, &headers));
        assert!(!rate_limited(404, &headers));
        assert!(!rate_limited(503, &headers));
        headers.insert("x-ratelimit-remaining", "20".parse().unwrap());
        headers.insert(reqwest::header::RETRY_AFTER, "60".parse().unwrap());
        assert!(rate_limited(403, &headers));
        assert!(!rate_limited(503, &headers));
    }

    #[test]
    fn fallback_only_offers_a_checked_project_asset() {
        let page = format!("{PAGES}tag/v0.9.0");
        let asset = format!("{DOWNLOADS}v0.9.0/Tingzi-Setup-0.9.0-x64.exe");
        let checksum = format!("{asset}.sha256");
        let cdn = "https://release-assets.githubusercontent.com/github-production-release-asset/mock";
        let head = |url: &str| {
            if url == LATEST_PAGE { Some((page.clone(), None)) }
            else if url == asset { Some((cdn.to_owned(), Some(123))) }
            else if url == checksum { Some((cdn.to_owned(), None)) }
            else { None }
        };
        let release = release_from_page(WINDOWS, head).unwrap();
        assert_eq!(release.version, "v0.9.0");
        assert!(release.notes.is_empty());
        let installer = release.installer.unwrap();
        assert_eq!(installer.size, 123);
        assert_eq!(installer.url, asset);
        assert_eq!(installer.checksum, checksum);
        for missing in [&asset, &checksum] {
            assert!(release_from_page(WINDOWS, |url| {
                if url == missing { None } else { head(url) }
            }).unwrap().installer.is_none());
        }
        assert!(release_from_page(WINDOWS, |url| {
            if url == asset { Some((cdn.to_owned(), None)) } else { head(url) }
        }).unwrap().installer.is_none());
        assert!(release_from_page(WINDOWS, |url| {
            if url == checksum { Some(("https://example.com/checksum".into(), None)) } else { head(url) }
        }).unwrap().installer.is_none());
        assert!(release_from_page(WINDOWS, |_| Some(("https://example.com/tag/v0.9.0".into(), None))).is_none());
        assert!(release_from_page(None, |url| {
            assert_eq!(url, LATEST_PAGE);
            head(url)
        }).unwrap().installer.is_none());
    }

    #[test]
    fn reads_the_checksum_file() {
        let sha = "ab".repeat(32);
        assert_eq!(read_checksum(&format!("{sha}  Tingzi-Setup-0.8.0-x64.exe\n")), Some(sha.clone()));
        assert_eq!(read_checksum(&sha.to_uppercase()), Some(sha));
        assert_eq!(read_checksum("not a checksum"), None);
        assert_eq!(read_checksum(""), None);
    }
}
