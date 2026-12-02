"""Run offline Tingzi QA. Python is a developer tool, not a product dependency."""
import argparse
import json
import os
from pathlib import Path
import platform
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timezone
from uuid import uuid4
import hashlib
import wave

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / ".build/qa"
MANIFEST = "app/src-tauri/Cargo.toml"
LOOPBACK = "app/src-tauri/qa/b2-loopback/Cargo.toml"
DISPOSABLE_EDIT = "sys::win::b2_disposable_edit::confirmed_round_writes_only_the_disposable_process"
SAFE = ("ime", "tsf", "audio", "apps")
LANES = (*SAFE, "install", "rollback", "fixtures", "desktop-preflight")
WINDOWS = sys.platform == "win32"
BASELINE_SHA = "6ec6d9eee8933d9a1e90a27cdbcba82529b81b3165c6d1e7e55d68230b6a427d"
UNVERIFIED = ("real speech recognition, including Claude", "physical microphone",
              "Windows foreground apps, Microsoft Bopomofo and system clipboard",
              "DPI/visual surfaces", "end-user Windows 11 snapshot recovery")


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT, text=True).strip()


def revision():
    return {"commit": git("rev-parse", "HEAD"),
            "dirty": bool(git("status", "--porcelain", "--untracked-files=normal")),
            "platform": platform.system(), "arch": platform.machine(),
            "runner_class": "github-hosted" if os.environ.get("GITHUB_ACTIONS") == "true" and
            os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted" else "local"}


def vswhere():
    return Path(os.environ.get("ProgramFiles(x86)", "")) / "Microsoft Visual Studio/Installer/vswhere.exe"


def hosted():
    return (WINDOWS and os.environ.get("GITHUB_ACTIONS") == "true"
            and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted")


def blocked(reason):
    return {"state": "BLOCKED", "reason": reason}


def execute(args, *, env=None, witness=None):
    before = time.perf_counter()
    # Only run known repository tests. Do not retain raw subprocess output in the receipt.
    proc = subprocess.run(args, cwd=ROOT, env=env, stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, timeout=2400)
    output = proc.stdout.decode("utf-8", errors="replace")
    print(output, end="", flush=True)
    result = {"state": "PASS" if proc.returncode == 0 else "FAIL", "exit": proc.returncode,
              "elapsed_seconds": round(time.perf_counter() - before, 3)}
    if witness in ("rust", "disposable-edit"):
        counts = re.findall(r"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored;", output)
        result["passed"], result["failed"], result["ignored"] = (
            sum(int(c[i]) for c in counts) for i in range(3))
        if not result["passed"] and not proc.returncode:
            result.update(state="FAIL", reason="no executed Rust test witnessed")
        if witness == "disposable-edit":
            result["kind"] = "private hidden Win32 EDIT owned by the test process, not foreground apps or TSF"
            if not proc.returncode and (result["passed"] != 1 or
                                        f"test {DISPOSABLE_EDIT} ... ok" not in output.splitlines()):
                result.update(state="FAIL", reason="missing exact disposable Win32 EDIT test witness")
    if witness == "engine":
        result["assertion_lines_passed"] = sum(line.startswith("PASS ") for line in output.splitlines())
        if not proc.returncode and (not result["assertion_lines_passed"] or "## Word choice" not in output):
            result.update(state="FAIL", reason="missing engine or benchmark witness")
    if witness == "tsf":
        expected = {row.split("\t", 1)[0] for row in (ROOT / "qa/tsf_keys.tsv").read_text(encoding="utf-8").splitlines()
                    if row and not row.startswith("#")}
        observed = re.findall(r"^PASS TSF (x86|x64) ([a-z0-9_]+)\r?$", output, re.MULTILINE)
        result["passed"] = {arch: sum(1 for bits, _ in observed if bits == arch) for arch in ("x64", "x86")}
        result["kind"] = "real product key sink against passive in-process TSF doubles, not an installed TIP"
        if not proc.returncode and (not expected or len(observed) != 2 * len(expected) or
                                    set(observed) != {(a, case) for a in ("x64", "x86") for case in expected}):
            result.update(state="FAIL", reason="missing or repeated TSF fixture result")
    return result


def desktop_preflight():
    if not WINDOWS:
        return blocked("installed Windows TIP and lifecycle verification requires a disposable Windows 11 client")
    native = Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
    proc = subprocess.run([str(native), "-NoProfile", "-NonInteractive", "-File", "qa/desktop-preflight.ps1"],
                          cwd=ROOT, capture_output=True, timeout=30)
    try:
        facts = json.loads(proc.stdout) if proc.returncode == 0 else None
    except ValueError:
        facts = None
    if not isinstance(facts, dict) or not isinstance(facts.get("windows_11_client"), bool):
        return {"state": "FAIL", "reason": "read-only desktop preflight returned no valid result"}
    reason = "external proof of a disposable guest account and restorable snapshot is required"
    if facts.get("client") is False or (facts.get("build", 0) and facts["build"] < 22000):
        reason = "installed desktop QA requires a Windows 11 client, not this Windows edition"
    elif facts.get("interactive_user_session") is False:
        reason = "no interactive Windows user session; installed desktop actions remain disabled"
    return {**blocked(reason),
            "preflight": "PASS", "facts": facts, "snapshot_verified": False, "desktop_matrix": "NOT_RUN"}


def speech_fixtures(offline):
    if not WINDOWS:
        return blocked("this offline speech renderer needs Windows WinRT; no new voices will be installed")
    native = Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
    output = subprocess.run([str(native), "-NoProfile", "-NonInteractive", "-File", "qa/speech-fixtures.ps1"],
                            cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=240)
    if output.returncode != 0:
        return {"state": "FAIL", "reason": "local WinRT render failed", "exit": output.returncode}
    folder = output.stdout.decode("ascii").strip()
    if not re.fullmatch("[0-9a-f]{32}", folder):
        return {"state": "FAIL", "reason": "missing fixture manifest"}
    directory = OUT / "fixtures" / folder
    rows = json.loads((directory / "manifest.json").read_text(encoding="utf-8"))["rows"]
    cases = json.loads((ROOT / "qa/speech_cases.json").read_text(encoding="utf-8"))
    if len(rows) != len(cases) or {r["id"] for r in rows} != {c["id"] for c in cases}:
        return {"state": "FAIL", "reason": "fixture manifest incomplete"}
    generated = 0
    cmd = ["cargo", "run", "--locked", "--quiet"] + (["--offline"] if offline else [])
    cmd += ["--manifest-path", LOOPBACK, "--example", "qa_fixture_pcm"]
    if not shutil.which("cargo"):
        return blocked("cargo needed to verify generated samples through actual B2 PCM")
    for row in rows:
        if row["state"] == "BLOCKED":
            continue
        path = directory / (row["id"] + ".wav")
        with wave.open(str(path), "rb") as wav:
            valid = (wav.getnchannels(), wav.getsampwidth(), wav.getframerate()) == (1, 2, 16000)
            samples = wav.readframes(wav.getnframes())
        if (not valid or not samples or not any(samples)
                or hashlib.sha256(path.read_bytes()).hexdigest() != row["sha256"]):
            return {"state": "FAIL", "reason": "fixture format, content or checksum mismatch"}
        probe = subprocess.run(cmd, input=samples, cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=900)
        if probe.returncode or probe.stdout.strip() != str(len(samples) // 2).encode():
            print(probe.stderr.decode("utf-8", errors="replace"))
            return {"state": "FAIL", "reason": "real Rust PCM fixture mismatch or build failure",
                    "fixture_id": row["id"], "exit": probe.returncode}
        generated += 1
    return {"state": "PASS" if generated == len(cases) else "BLOCKED", "generated": generated,
            "missing": len(cases) - generated, "kind": "synthetic speech, not recognition",
            "manifest": f"fixtures/{folder}/manifest.json"}


def run_lane(lane, offline):
    if lane == "desktop-preflight":
        return desktop_preflight()
    if lane == "fixtures":
        return speech_fixtures(offline)
    if lane in ("ime", "tsf"):
        if not WINDOWS or not vswhere().is_file():
            return blocked("Tingzi C++ Zhuyin requires Windows and Visual Studio x64 C++ tools.")
        # The existing test script clears its build argument; never accept a user-supplied directory.
        # engine_test historically uses a fixed temporary filename, so isolate TEMP/TMP as well.
        with tempfile.TemporaryDirectory(prefix="tingzi-qa-") as tmp:
            env = dict(os.environ, TEMP=tmp, TMP=tmp)
            if lane == "tsf":
                return execute(["cmd.exe", "/d", "/c", r"windows\test_tsf_contract.cmd", str(Path(tmp) / "contract")],
                               env=env, witness="tsf")
            result = execute(["cmd.exe", "/d", "/c", r"windows\test_engine.cmd", str(Path(tmp) / "engine")],
                             env=env, witness="engine")
            bench = Path(tmp) / "engine/benchmark.md"
            if bench.is_file():
                shutil.copyfile(bench, OUT / "benchmark.md")
            return result
    if lane in ("audio", "apps"):
        if not shutil.which("cargo"):
            return blocked("cargo not installed")
        if lane == "apps" and not WINDOWS:
            return blocked("the controlled cross-process EDIT target is Windows-specific")
        cmd = ["cargo", "test", "--locked"] + (["--offline"] if offline else [])
        if lane == "audio":
            # A sandbox can permit bind/listen but prohibit connecting to 127.0.0.1.
            # Avoid hanging an upstream test peer in accept() when this prerequisite is missing.
            try:
                with socket.socket() as listener:
                    listener.bind(("127.0.0.1", 0))
                    listener.listen(1)
                    with socket.create_connection(listener.getsockname(), timeout=2):
                        pass
            except OSError as exc:
                return blocked(f"IPv4 loopback unavailable: {type(exc).__name__} ({exc.errno})")
            cmd += ["--all-targets", "--manifest-path", LOOPBACK]
        else:
            cmd += ["--manifest-path", MANIFEST, DISPOSABLE_EDIT, "--", "--exact"]
        return execute(cmd, witness="rust" if lane == "audio" else "disposable-edit")
    if not hosted():
        return blocked("live install refused; use the existing disposable hosted Windows lifecycle jobs")
    expected_job = {"install": "candidate-lifecycle", "rollback": "published-rollback"}[lane]
    if os.environ.get("GITHUB_JOB") != expected_job or os.environ.get("GITHUB_REPOSITORY", "").lower() != "skydreamer0/tingzi":
        return blocked("only the matching Tingzi hosted lifecycle job may invoke the installer")
    if lane == "rollback" and os.environ.get("GITHUB_EVENT_NAME") != "workflow_dispatch":
        return blocked("pinned published rollback uses the explicit Windows workflow_dispatch job")
    # Only use the existing hosted workflow's files; never download or use a caller-supplied EXE.
    installers = list((ROOT / ".build/release").glob("*-Setup-*-x64.exe"))
    if len(installers) != 1:
        return blocked("expected one previously built candidate artifact")
    native = Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
    cmd = [str(native) if lane == "rollback" else "pwsh", "-NoProfile", "-NonInteractive", "-File", "windows/test_installer.ps1",
           "-Installer", str(installers[0])]
    if lane == "rollback":
        manifests = list((ROOT / ".build/release").glob("*.manifest.json"))
        previous = ROOT / ".build/rollback-baseline/Tingzi-Setup-0.10.0-x64.exe"
        if not previous.is_file() or len(manifests) != 1:
            return blocked("pinned baseline EXE and candidate manifest required")
        cmd += ["-PreviousInstaller", str(previous), "-PreviousSha256", BASELINE_SHA,
                "-CandidateManifest", str(manifests[0])]
    return execute(cmd)


def save(path, obj):
    tmp = path.with_name(path.name + "." + uuid4().hex + ".tmp")
    tmp.write_text(json.dumps(obj, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    os.replace(tmp, path)


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("action", choices=("status", "doctor", "report", "run", *LANES))
    p.add_argument("--offline", action="store_true", help="cargo must use its local cache")
    args = p.parse_args(argv)
    rev = revision()
    if args.action == "doctor":
        print(json.dumps({**rev, "python": platform.python_version(), "cargo": bool(shutil.which("cargo")),
                          "vswhere": vswhere().is_file(), "hosted_disposable": hosted(),
                          "desktop_preflight": "diagnostic only; use desktop-preflight to query Windows",
                          "unverified_by_default": UNVERIFIED}, ensure_ascii=False, indent=2))
        return 0
    if args.action in ("status", "report"):
        reports = {}
        for lane in LANES:
            f = OUT / (lane + ".json")
            if not f.is_file():
                reports[lane] = {"state": "NOT_RUN"}
                continue
            row = json.loads(f.read_text(encoding="utf-8"))
            row["current_clean_candidate"] = not rev["dirty"] and (
                not row["dirty"] and all(row.get(k) == rev[k] for k in ("commit", "platform", "arch", "runner_class")))
            reports[lane] = row
        if args.action == "status":
            for name, row in reports.items():
                print(name, row["state"], ("[not current clean candidate]" if
                      row.get("current_clean_candidate") is False else ""), row.get("reason", ""))
        else:
            print(json.dumps({"checkout": rev, "lanes": reports, "not_covered": UNVERIFIED},
                             ensure_ascii=False, indent=2))
        return 0
    OUT.mkdir(exist_ok=True, parents=True)
    lanes = SAFE if args.action == "run" and WINDOWS else (
        ("audio",) if args.action == "run" else (args.action,))
    code = 0
    for lane in lanes:
        try:
            result = run_lane(lane, args.offline)
        except (OSError, subprocess.SubprocessError) as exc:
            result = {"state": "FAIL", "reason": type(exc).__name__}
        result.update(rev, suite=lane, finished_utc=datetime.now(timezone.utc).isoformat())
        save(OUT / (lane + ".json"), result)
        print(json.dumps(result, ensure_ascii=False))
        code = max(code, {"PASS": 0, "FAIL": 2, "BLOCKED": 1}[result["state"]])
    return code


if __name__ == "__main__":
    sys.stdout.reconfigure(errors="backslashreplace")
    sys.exit(main())
