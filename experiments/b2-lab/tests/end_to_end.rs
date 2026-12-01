use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Output, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};
struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn run(scenario: &str, client_args: &[&str]) -> Output {
    let mut server = Server(
        Command::new(env!("CARGO_BIN_EXE_server"))
            .args(["--port", "0", "--scenario", scenario, "--once"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn mock server"),
    );
    let out = server.0.stdout.take().expect("server stdout");
    let (tx, rx) = mpsc::channel();
    let reader = thread::spawn(move || {
        let mut out = BufReader::new(out);
        let mut first = String::new();
        let ok = out.read_line(&mut first).is_ok();
        let _ = tx.send((ok, first));
        let _ = std::io::copy(&mut out, &mut std::io::sink());
    });
    let (ok, first) = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("mock server ready");
    assert!(ok);
    let port: u16 = first
        .trim()
        .strip_prefix("LISTEN ")
        .expect("bound loopback port")
        .parse()
        .expect("numeric port");
    assert_ne!(port, 0);
    let mut client = Command::new(env!("CARGO_BIN_EXE_client"))
        .args(["--port", &port.to_string()])
        .args(client_args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn Rust client");
    let started = std::time::Instant::now();
    loop {
        if client.try_wait().expect("client status").is_some() {
            break;
        }
        if started.elapsed() > Duration::from_secs(10) {
            let _ = client.kill();
            let _ = client.wait();
            panic!("client exceeded integration deadline");
        }
        thread::sleep(Duration::from_millis(10));
    }
    let output = client.wait_with_output().expect("client output");
    drop(server);
    reader.join().expect("join mock server output");
    output
}

fn combined(out: &Output) -> String {
    [out.stdout.as_slice(), out.stderr.as_slice()]
        .iter()
        .map(|bytes| String::from_utf8_lossy(bytes))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn normal_emits_ordered_events_exactly_one_final_delivery() {
    let out = run("normal", &[]);
    let text = combined(&out);
    assert!(out.status.success(), "{text}");
    let lines: Vec<_> = text.lines().collect();
    let idx = |prefix: &str| {
        lines
            .iter()
            .position(|line| line.starts_with(prefix))
            .unwrap_or_else(|| panic!("missing {prefix} in {text}"))
    };
    assert!(
        idx("READY") < idx("INTERIM ")
            && idx("INTERIM ") < idx("SEGMENT ")
            && idx("SEGMENT ") < idx("DELIVER "),
        "{text}"
    );
    assert_eq!(
        lines.iter().filter(|l| l.starts_with("DELIVER ")).count(),
        1,
        "{text}"
    );
    assert_eq!(lines[idx("DELIVER ")], "DELIVER 測試一二三，B2 Lab。");
}

#[test]
fn cancel_never_delivers_text() {
    let out = run("normal", &["--cancel"]);
    let text = combined(&out);
    assert!(
        out.status.success() && text.lines().any(|l| l == "CANCELLED"),
        "{text}"
    );
    assert!(!text.contains("DELIVER "), "{text}");
}

fn rejects(scenario: &str, args: &[&str], expected: &str) {
    let out = run(scenario, args);
    let text = combined(&out);
    assert!(!out.status.success(), "{text}");
    assert!(
        text.lines().any(|line| line.starts_with(expected)),
        "{text}"
    );
    assert!(!text.contains("DELIVER "), "{text}");
}
#[test]
fn missing_bearer_is_401() {
    rejects("normal", &["--auth", "missing"], "ERROR auth_401");
}
#[test]
fn invalid_bearer_is_401() {
    rejects("normal", &["--auth", "invalid"], "ERROR auth_401");
}
#[test]
fn rejected_scope_is_403() {
    rejects("normal", &["--auth", "deny"], "ERROR auth_403");
}
#[test]
fn timeout_does_not_deliver() {
    rejects("timeout", &[], "ERROR timeout");
}
#[test]
fn disconnect_does_not_deliver() {
    rejects("disconnect", &[], "ERROR disconnect");
}
#[test]
fn service_error_does_not_deliver() {
    rejects("error", &[], "ERROR service_error");
}

fn scripted_final(final_text: &'static str, complete: Option<&'static str>) -> Output {
    use std::net::TcpListener;
    use tungstenite::{accept, Message};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let fixture = thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut ws = accept(socket).unwrap();
        let send = |ws: &mut tungstenite::WebSocket<_>, kind, s, text| {
            let mut value = serde_json::json!({"type":kind,"session":s});
            if let Some(text) = text {
                value["text"] = serde_json::json!(text);
            }
            ws.send(Message::text(value.to_string())).unwrap();
        };
        send(&mut ws, "ready", "lab-session", None);
        assert_eq!(ws.read().unwrap().into_data().len(), 640);
        send(&mut ws, "interim", "lab-session", Some("首字"));
        assert_eq!(ws.read().unwrap().into_data().len(), 640);
        send(&mut ws, "segment", "lab-session", Some("分段"));
        assert!(ws.read().unwrap().to_text().unwrap().contains("stop"));
        send(&mut ws, "final", "lab-session", Some(final_text));
        if let Some(session) = complete {
            send(&mut ws, "completed", session, None);
        }
        // Intentionally omit the normal closing handshake in this failure-oriented fixture.
    });
    let out = Command::new(env!("CARGO_BIN_EXE_client"))
        .args(["--port", &port.to_string()])
        .output()
        .expect("run client");
    fixture.join().unwrap();
    out
}

#[test]
fn final_followed_by_disconnect_never_delivers() {
    let out = scripted_final("不可回寫", None);
    let text = combined(&out);
    assert!(
        !out.status.success() && text.contains("ERROR disconnect"),
        "{text}"
    );
    assert!(!text.contains("DELIVER "), "{text}");
}

#[test]
fn completion_from_a_different_round_never_delivers() {
    let out = scripted_final("不可回寫", Some("wrong-round"));
    let text = combined(&out);
    assert!(
        !out.status.success() && text.contains("ERROR protocol"),
        "{text}"
    );
    assert!(!text.contains("DELIVER "), "{text}");
}

#[test]
fn confirmed_silence_clears_preview_without_delivering_whitespace() {
    for value in ["　 ", ""] {
        let out = scripted_final(value, Some("lab-session"));
        let text = combined(&out);
        assert!(out.status.success(), "{text}");
        assert!(text.lines().any(|l| l == "NO_TEXT"), "{text}");
        assert!(!text.lines().any(|l| l.starts_with("DELIVER")), "{text}");
    }
}
