//! Lifetime of the local whisper-cli process and the recording written for it.
//! No process lookup by name or PID: we only terminate the Child returned by our spawn.
use super::CANCELED;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus, Stdio};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(super) const TIMEOUT: &str = "本機辨識逾時，請縮短錄音或改用較小的模型";
pub(super) const UNCERTAIN: &str = "尚未確認本機辨識程式退出，暫停新的本機辨識";

#[derive(Debug)]
pub(super) enum Failure {
    Engine(&'static str), // The GPU program itself failed: a CPU retry is appropriate.
    Stop(&'static str),
    Unreaped(Child),
}
impl Failure {
    pub(super) fn message(self) -> String {
        match self {
            Self::Engine(s) | Self::Stop(s) => s.into(),
            Self::Unreaped(child) => { defer_cleanup(child, None); UNCERTAIN.into() }
        }
    }
}

// Closing the app is distinct from hiding its window. Do not exit the Tauri loop
// while another thread still owns a local child or its temporary recording.
struct Active { closing: bool, jobs: usize, reaping: usize }
static ACTIVE: Mutex<Active> = Mutex::new(Active { closing: false, jobs: 0, reaping: 0 });
static IDLE: Condvar = Condvar::new();
pub(super) struct Run;
impl Run {
    pub(super) fn begin() -> Result<Self, Failure> {
        let mut state = ACTIVE.lock().unwrap_or_else(|p| p.into_inner());
        if state.closing { return Err(Failure::Stop(CANCELED)); }
        if state.reaping != 0 { return Err(Failure::Stop(UNCERTAIN)); }
        state.jobs += 1;
        Ok(Self)
    }
}
impl Drop for Run {
    fn drop(&mut self) {
        let mut state = ACTIVE.lock().unwrap_or_else(|p| p.into_inner());
        state.jobs -= 1;
        if state.jobs == 0 { IDLE.notify_all(); }
    }
}
pub(super) fn close() {
    if !close_within(Duration::from_secs(3)) {
        eprintln!("本機辨識未在結束期限內完成清理；下次啟動將檢查逾期的本輪暫存檔");
    }
}
fn close_within(limit: Duration) -> bool {
    let mut state = ACTIVE.lock().unwrap_or_else(|p| p.into_inner());
    state.closing = true;
    let (state, _) = IDLE.wait_timeout_while(state, limit, |s| s.jobs != 0 || s.reaping != 0)
        .unwrap_or_else(|p| p.into_inner());
    state.jobs == 0 && state.reaping == 0
}
pub(super) fn check(cancelled: &dyn Fn() -> bool, deadline: Instant) -> Result<(), Failure> {
    if cancelled() || ACTIVE.lock().unwrap_or_else(|p| p.into_inner()).closing { return Err(Failure::Stop(CANCELED)); }
    if Instant::now() >= deadline { return Err(Failure::Stop(TIMEOUT)); }
    Ok(())
}

struct OwnedChild(Option<Child>);
impl OwnedChild {
    // Do not call blocking wait() on the recognition or exit path: the OS may
    // deny kill or keep a child in a driver wait even after accepting kill.
    fn stop(&mut self) -> Option<Child> {
        let mut child = self.0.take()?;
        let _ = child.kill();
        let limit = Instant::now() + Duration::from_millis(750);
        loop {
            if let Ok(Some(_)) = child.try_wait() { return None; }
            if Instant::now() >= limit { return Some(child); }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Drop for OwnedChild {
    fn drop(&mut self) {
        if let Some(child) = self.stop() { defer_cleanup(child, None); }
    }
}
// Only for an OS-level termination/reap failure. Preserve the exact child
// and, on the ordinary error path, the recording's lease until it exits.
pub(super) fn defer_cleanup(mut child: Child, mut scratch: Option<Scratch>) {
    if let Some(dir) = &mut scratch { dir.remove_on_drop = false; }
    { ACTIVE.lock().unwrap_or_else(|p| p.into_inner()).reaping += 1; }
    let reaped = || {
        let mut state = ACTIVE.lock().unwrap_or_else(|p| p.into_inner());
        state.reaping -= 1;
        IDLE.notify_all();
    };
    if std::thread::Builder::new().name("whisper-reap".into()).spawn(move || {
        if child.wait().is_ok() {
            if let Some(dir) = scratch { let _ = dir.finish(); }
            reaped();
        } else {
            // No proof that this child exited. Fail closed for the rest of this process.
            eprintln!("無法確認本機辨識程序退出；本次執行不再啟動新辨識");
        }
    }).is_err() {
        eprintln!("無法建立本機辨識清理作業；本次執行不再啟動新辨識");
    }
}
pub(super) fn wait(child: Child, cancelled: &dyn Fn() -> bool, deadline: Instant, files: &[(&Path, usize)]) -> Result<(), Failure> {
    wait_with(child, cancelled, deadline, files, Child::try_wait)
}
fn wait_with(child: Child, cancelled: &dyn Fn() -> bool, deadline: Instant, files: &[(&Path, usize)],
             mut poll: impl FnMut(&mut Child) -> io::Result<Option<ExitStatus>>) -> Result<(), Failure> {
    let mut owned = OwnedChild(Some(child));
    let mut next_size_check = Instant::now();
    let outcome = loop {
        if let Err(reason) = check(cancelled, deadline) { break Err(reason); }
        if Instant::now() >= next_size_check {
            if files.iter().any(|(path, limit)| fs::metadata(path).is_ok_and(|m| m.len() > *limit as u64)) {
                break Err(Failure::Stop("本機辨識輸出超出大小限制"));
            }
            next_size_check = Instant::now() + Duration::from_millis(250);
        }
        match poll(owned.0.as_mut().expect("owned until reaped")) {
            Ok(Some(status)) => {
                owned.0.take(); // try_wait already reaped this child
                return if status.success() { Ok(()) } else { Err(Failure::Engine("本機辨識程式異常結束，請檢查模型")) };
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(40).min(deadline.saturating_duration_since(Instant::now()))),
            Err(_) => break Err(Failure::Stop("無法確認本機辨識程式狀態，已停止本輪辨識")),
        }
    };
    match owned.stop() { Some(child) => Err(Failure::Unreaped(child)), None => outcome }
}

// Release after child wait; after a crash the OS releases the exclusive owner lock.
// A marker is published only AFTER the lock is held, BEFORE writing any user audio.
pub(super) struct Scratch { pub(super) path: PathBuf, owner: Option<File>, remove_on_drop: bool }
fn root() -> PathBuf { std::env::temp_dir().join("TingziVoice").join("whisper-runs-v1") }
impl Scratch {
    pub(super) fn new() -> io::Result<Self> {
        let root = root();
        fs::create_dir_all(&root)?;
        Self::recover_if_due();
        Self::in_root(&root)
    }
    pub(super) fn recover_if_due() {
        const DAY: Duration = Duration::from_secs(24 * 3600);
        static LAST: Mutex<Option<Instant>> = Mutex::new(None);
        let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
        if last.is_some_and(|t| t.elapsed() < DAY) { return; }
        *last = Some(Instant::now());
        drop(last);
        reclaim(&root(), DAY, SystemTime::now());
    }
    fn in_root(root: &Path) -> io::Result<Self> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let path = root.join(format!("run-{}-{stamp}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir(&path)?; // never adopt an existing run
        let mut scratch = Self { path, owner: None, remove_on_drop: true };
        let owner = File::create_new(scratch.path.join("owner"))?;
        owner.try_lock()?;
        scratch.owner = Some(owner);
        File::create_new(scratch.path.join("ready"))?;
        Ok(scratch)
    }

    // An empty stdin still reads EOF. On macOS the duplicated file description also
    // keeps the advisory lock while whisper-cli is alive if the parent is force-killed.
    pub(super) fn stdin(&self) -> io::Result<Stdio> {
        self.owner.as_ref().expect("owner held until clear").try_clone().map(Stdio::from)
    }
    fn clear(&mut self) -> io::Result<()> {
        for name in ["input.wav", "result.txt", "log.txt", "ready"] {
            match fs::remove_file(self.path.join(name)) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                other => other?,
            }
        }
        self.owner.take();
        match fs::remove_file(self.path.join("owner")) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            other => other?,
        }
        fs::remove_dir(&self.path)
    }
    pub(super) fn finish(mut self) -> io::Result<()> {
        let result = self.clear();
        self.remove_on_drop = result.is_err();
        result
    }
}
impl Drop for Scratch {
    fn drop(&mut self) { if self.remove_on_drop { let _ = self.clear(); } }
}
fn reclaim(root: &Path, min_age: Duration, now: SystemTime) {
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let path = entry.path();
        if !entry.file_type().is_ok_and(|t| t.is_dir()) || !entry.file_name().to_string_lossy().starts_with("run-")
            || !fs::symlink_metadata(path.join("ready")).is_ok_and(|m| m.is_file()
                && m.modified().ok().and_then(|t| now.duration_since(t).ok()).is_some_and(|age| age >= min_age))
            || !fs::symlink_metadata(path.join("owner")).is_ok_and(|m| m.is_file()) { continue; }
        let Ok(owner) = File::options().read(true).write(true).open(path.join("owner")) else { continue; };
        if owner.try_lock().is_ok() { drop(Scratch { path, owner: Some(owner), remove_on_drop: true }); }
    }
}

pub(super) fn bounded(file: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(file)?.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit { return Err(io::ErrorKind::InvalidData.into()); }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn helper_child() {
        let Some(path) = std::env::var_os("TINGZI_R02_TEST_CHILD") else { return };
        let path = PathBuf::from(path);
        let token = File::options().read(true).write(true).open(path.join("token")).unwrap();
        token.lock().unwrap();
        fs::write(path.join("started"), b"1").unwrap();
        // Parent retains an unwritten pipe. No timeout/natural exit races with
        // kill-on-close assertions; an unexpected parent exit releases stdin.
        let mut byte = [0];
        let _ = std::io::stdin().read(&mut byte).unwrap();
    }

    fn child() -> (Scratch, OwnedChild) {
        let dir = Scratch::in_root(&std::env::temp_dir()).unwrap();
        File::create(dir.path.join("token")).unwrap();
        let mut process = OwnedChild(Some(Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "recognise::whisper_job::tests::helper_child"])
            .env("TINGZI_R02_TEST_CHILD", &dir.path).stdin(Stdio::piped())
            .stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()));
        let until = Instant::now() + Duration::from_secs(5);
        while !dir.path.join("started").is_file() {
            assert!(Instant::now() < until);
            assert!(process.0.as_mut().unwrap().try_wait().unwrap().is_none());
            std::thread::sleep(Duration::from_millis(10));
        }
        (dir, process)
    }

    #[test]
    fn timeout_cancel_and_wait_failure_reap_only_the_owned_child() {
        let (other, mut unrelated) = child();
        for mode in 0..4 {
            let (run, mut owned) = child();
            let limit = Instant::now() + if mode == 0 { Duration::from_millis(30) } else { Duration::from_secs(3) };
            let oversized_path = run.path.join("result.txt");
            let limits = [(oversized_path.as_path(), 8)];
            if mode == 3 { fs::write(&oversized_path, b"over limit").unwrap(); }
            let outcome = wait_with(owned.0.take().unwrap(), &|| mode == 1, limit, &limits, |process| {
                if mode == 2 { Err(io::ErrorKind::Other.into()) } else { process.try_wait() }
            });
            assert!(matches!(outcome, Err(Failure::Stop(_))));
            if mode == 0 { assert!(matches!(outcome, Err(Failure::Stop(TIMEOUT)))); }
            if mode == 1 { assert!(matches!(outcome, Err(Failure::Stop(CANCELED)))); }
            if mode == 3 { assert!(matches!(outcome, Err(Failure::Stop("本機辨識輸出超出大小限制")))); }
            // Released by the OS only once the child exits (no PID lookup).
            let token = File::options().read(true).write(true).open(run.path.join("token")).unwrap();
            token.try_lock().unwrap();
            drop(token);
            assert!(unrelated.0.as_mut().unwrap().try_wait().unwrap().is_none());
            for name in ["token", "started"] { fs::remove_file(run.path.join(name)).unwrap(); }
            let dir = run.path.clone();
            run.finish().unwrap();
            assert!(!dir.exists());
        }
        drop(unrelated);
        for name in ["token", "started"] { fs::remove_file(other.path.join(name)).unwrap(); }
        other.finish().unwrap();
    }

    #[test]
    fn orderly_exit_reaps_a_live_child_and_refuses_new_jobs() {
        // close() is intentionally irreversible for the application; run it in
        // a fresh test process, never sharing the suite's global shutdown flag.
        if std::env::var_os("TINGZI_R02_TEST_EXIT").is_none() {
            let child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "recognise::whisper_job::tests::orderly_exit_reaps_a_live_child_and_refuses_new_jobs"])
                .env("TINGZI_R02_TEST_EXIT", "1").stdout(Stdio::null()).spawn().unwrap();
            wait(child, &|| false, Instant::now() + Duration::from_secs(5), &[]).unwrap();
            return;
        }
        let (dir, mut process) = child();
        let started = Run::begin().unwrap();
        let stuck = Run::begin().unwrap();
        let thread = std::thread::spawn(move || {
            let _permit = started;
            wait(process.0.take().unwrap(), &|| false, Instant::now() + Duration::from_secs(10), &[])
        });
        // Even a worker stuck in OS I/O cannot hold application exit indefinitely.
        assert!(!close_within(Duration::from_millis(30)));
        drop(stuck);
        close();
        assert!(Run::begin().is_err());
        assert!(matches!(thread.join().unwrap(), Err(Failure::Stop(CANCELED))));
        for name in ["token", "started"] { fs::remove_file(dir.path.join(name)).unwrap(); }
        dir.finish().unwrap();
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "explicit Windows job-object check; a host denying nested assignment cannot qualify"]
    fn windows_job_close_terminates_only_its_assigned_child() {
        let (dir, mut owned) = child();
        let (other, mut untouched) = child();
        let proc = owned.0.as_mut().unwrap();
        let job = crate::sys::whisper_lifetime(proc).expect("host did not grant a private job; forced exit NOT validated");
        assert!(proc.try_wait().unwrap().is_none());
        assert!(proc.stdin.is_some()); // unwritten: helper cannot exit on its own
        drop(job);
        let until = Instant::now() + Duration::from_secs(2);
        loop {
            if proc.try_wait().unwrap().is_some() { break; }
            assert!(Instant::now() < until, "private job did not stop this child");
            std::thread::sleep(Duration::from_millis(10));
        }
        // Windows can report status 0 for job-object termination. The evidence
        // is the signalled process handle while its input is still held open.
        owned.0.take();
        assert!(untouched.0.as_mut().unwrap().try_wait().unwrap().is_none());
        drop(untouched);
        for dir in [dir, other] {
            for name in ["token", "started"] { fs::remove_file(dir.path.join(name)).unwrap(); }
            dir.finish().unwrap();
        }
    }

    #[test]
    fn scratch_recovery_requires_published_ownership_age_and_released_lock() {
        // A sibling test can fork at the instant this test drops its lock;
        // until its exec the sibling legitimately holds the same description.
        // Create the lease after exec in a process without sibling tests so
        // the "no remaining owners" observation below is deterministic.
        if std::env::var_os("TINGZI_R02_TEST_LEASE").is_none() {
            let child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "recognise::whisper_job::tests::scratch_recovery_requires_published_ownership_age_and_released_lock"])
                .env("TINGZI_R02_TEST_LEASE", "1").stdout(Stdio::null()).spawn().unwrap();
            wait(child, &|| false, Instant::now() + Duration::from_secs(5), &[]).unwrap();
            return;
        }
        let group = Scratch::in_root(&std::env::temp_dir()).unwrap();
        let mut lost = Scratch::in_root(&group.path).unwrap();
        fs::write(lost.path.join("input.wav"), b"test").unwrap();
        let unmarked = group.path.join("run-not-ours");
        fs::create_dir(&unmarked).unwrap();
        let created = fs::metadata(lost.path.join("ready")).unwrap().modified().unwrap();
        let tomorrow = created + Duration::from_secs(86401);
        reclaim(&group.path, Duration::from_secs(86400), tomorrow);
        assert!(lost.path.join("input.wav").is_file());
        let child_lock = lost.stdin().unwrap();
        lost.owner.take(); // simulate the OS releasing the parent's handle
        #[cfg(target_os = "macos")]
        {
            reclaim(&group.path, Duration::from_secs(86400), tomorrow);
            assert!(lost.path.join("input.wav").is_file()); // child still holds duplicated description
        }
        drop(child_lock);
        reclaim(&group.path, Duration::from_secs(86400), created);
        assert!(lost.path.join("input.wav").is_file());
        reclaim(&group.path, Duration::from_secs(86400), tomorrow);
        assert!(!lost.path.exists());
        assert!(unmarked.exists());
        fs::remove_dir(unmarked).unwrap();
        group.finish().unwrap();
    }

    #[test]
    fn output_must_fit_and_a_success_is_distinct_from_an_engine_error() {
        let run = Scratch::in_root(&std::env::temp_dir()).unwrap();
        let file = run.path.join("result.txt");
        fs::write(&file, b"12345").unwrap();
        assert_eq!(bounded(&file, 5).unwrap(), b"12345");
        assert_eq!(bounded(&file, 4).unwrap_err().kind(), io::ErrorKind::InvalidData);
        for (args, ok) in [("--list", true), ("--not-a-rust-test-option", false)] {
            let child = Command::new(std::env::current_exe().unwrap()).arg(args)
                .stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
            let got = wait(child, &|| false, Instant::now() + Duration::from_secs(5), &[]);
            assert_eq!(got.is_ok(), ok);
            if !ok { assert!(matches!(got, Err(Failure::Engine(_)))); }
        }
    }
}
