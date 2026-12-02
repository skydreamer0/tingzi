"""Verify that an actual built candidate blocks disabled Claude entry points."""
import subprocess
import sys
from pathlib import Path

app = Path(sys.argv[1]).resolve(strict=True)
for mode in ("login", "connect", "keys"):
    # Do not pass any token, real audio, target address, or fixture credentials.
    result = subprocess.run(
        [str(app), "--claudio-check", mode],
        capture_output=True,
        timeout=8,
        check=False,
    )
    if result.returncode != 2:
        raise SystemExit(f"Claude {mode}: expected disabled exit 2, got {result.returncode}")
    print(f"Claude {mode}: blocked (exit 2)")
