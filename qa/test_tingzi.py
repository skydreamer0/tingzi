import contextlib
import io
import json
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import tingzi as q


class QaTests(unittest.TestCase):
    def test_no_lifecycle_or_mic_by_default(self):
        self.assertEqual(q.SAFE, ("ime", "tsf", "audio", "apps"))
        with patch.object(q, "hosted", return_value=False), patch.object(q, "execute") as execute:
            for lane in ("install", "rollback"):
                self.assertEqual(q.run_lane(lane, True)["state"], "BLOCKED")
            execute.assert_not_called()

    def test_loopback_never_counts_zero_tests_as_green(self):
        with patch("subprocess.run") as run:
            run.return_value.returncode = 0
            run.return_value.stdout = b"test result: ok. 0 passed; 0 failed; 1 ignored;"
            self.assertEqual(q.execute([], witness="rust")["state"], "FAIL")
            run.return_value.stdout = b"test result: ok. 2 passed; 0 failed; 1 ignored;"
            self.assertEqual(q.execute([], witness="rust")["passed"], 2)

    def test_tsf_rejects_an_architecture_that_did_not_run(self):
        cases = [row.split("\t")[0] for row in (q.ROOT / "qa/tsf_keys.tsv").read_text(encoding="utf-8").splitlines()
                 if row and not row.startswith("#")]
        with patch("subprocess.run") as run:
            run.return_value.returncode = 0
            x64 = "\n".join(f"PASS TSF x64 {case}" for case in cases)
            x86 = "\n".join(f"PASS TSF x86 {case}" for case in cases)
            run.return_value.stdout = x64.encode()
            self.assertEqual(q.execute([], witness="tsf")["state"], "FAIL")
            run.return_value.stdout = (x64 + "\n" + x86).encode()
            self.assertEqual(q.execute([], witness="tsf")["state"], "PASS")

    def test_win32_edit_receipt_requires_exact_fixture(self):
        with patch("subprocess.run") as run:
            run.return_value.returncode = 0
            counts = "\ntest result: ok. 1 passed; 0 failed; 0 ignored;"
            run.return_value.stdout = ("test some_other_fixture ... ok" + counts).encode()
            self.assertEqual(q.execute([], witness="disposable-edit")["state"], "FAIL")
            run.return_value.stdout = (f"test {q.DISPOSABLE_EDIT} ... ok" + counts).encode()
            self.assertEqual(q.execute([], witness="disposable-edit")["state"], "PASS")

    def test_vm_signature_does_not_unlock_desktop_actions(self):
        with patch.object(q, "WINDOWS", True), patch.dict(q.os.environ, {"SystemRoot": "foo"}), patch("subprocess.run") as run:
            run.return_value.returncode = 0
            run.return_value.stdout = json.dumps({"windows_11_client": True, "interactive_user_session": True,
                                                   "virtual_machine_hint": "vm-signature"}).encode()
            result = q.desktop_preflight()
            self.assertEqual(result["state"], "BLOCKED")
            self.assertFalse(result["snapshot_verified"])
            self.assertEqual(result["desktop_matrix"], "NOT_RUN")

    @unittest.skipUnless(q.WINDOWS, "native Windows PowerShell 5.1 fixture")
    def test_desktop_preflight_handles_wrapped_language_profiles(self):
        shell = Path(q.os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
        result = subprocess.run([str(shell), "-NoProfile", "-NonInteractive", "-File", "qa/test-desktop-language.ps1"],
                                cwd=q.ROOT, capture_output=True, text=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(sum(line.startswith("PASS ") for line in result.stdout.splitlines()), 5)

    def test_stale_and_unrun_remain_visible(self):
        rev = dict(commit="c", dirty=False, platform="Windows", arch="AMD64", runner_class="local")
        with tempfile.TemporaryDirectory() as tmp, patch.object(q, "OUT", Path(tmp)), patch.object(q, "revision", return_value=rev):
            q.save(q.OUT / "audio.json", {**rev, "commit":"old", "state":"PASS"})
            out=io.StringIO()
            with contextlib.redirect_stdout(out):
                self.assertEqual(q.main(["report"]), 0)
            lanes = json.loads(out.getvalue())["lanes"]
            self.assertFalse(lanes["audio"]["current_clean_candidate"])
            self.assertEqual(lanes["install"]["state"], "NOT_RUN")


if __name__ == "__main__":
    unittest.main()
