fn main() {
    if std::env::var_os("CARGO_FEATURE_B2_PREVIEW").is_some() {
        println!("cargo:rerun-if-env-changed=TINGZI_BUILD_SHA");
        assert_eq!(std::env::var("CARGO_CFG_TARGET_OS").as_deref(), Ok("windows"), "B2 preview is Windows-only");
        let expected = std::env::var("TINGZI_BUILD_SHA").expect("use windows/build_b2_preview.ps1");
        assert!(expected.len() == 40 && expected.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)), "expected a full lowercase Git SHA");
        let git = |args: &[&str]| {
            let result = std::process::Command::new("git").args(args).output().expect("Git must be available");
            assert!(result.status.success(), "preview checkout verification failed");
            String::from_utf8(result.stdout).expect("Git output must be UTF-8")
        };
        assert_eq!(git(&["rev-parse", "HEAD"]).trim(), expected, "preview SHA differs from checkout");
        assert!(git(&["status", "--porcelain", "--untracked-files=no"]).is_empty(), "preview requires clean tracked sources");
        println!("cargo:rustc-env=TINGZI_PREVIEW_SHA={expected}");
    }
    tauri_build::build()
}
