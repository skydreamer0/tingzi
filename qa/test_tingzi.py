import contextlib
import io
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import tingzi as q


class QaTests(unittest.TestCase):
    def test_no_lifecycle_or_mic_by_default(self):
        self.assertEqual(q.SAFE, ("ime", "audio", "apps"))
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
