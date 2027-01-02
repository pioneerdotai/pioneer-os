"""Disposable CI guest only. Never run on an installed user machine."""
import json
import os
from pathlib import Path
import subprocess
import sys

phase, layout = sys.argv[1:]
state = Path("/run/pioneer-storage/status.json")
snapshot = json.loads(state.read_bytes())
policy = json.loads(Path("/usr/share/pioneer-os/capabilities.json").read_bytes())["storage"]["shared_quota"]
assert snapshot["directories"] == policy["directories"]
assert snapshot["reserve_bytes"] == policy["reserve_bytes"] == 5 * 1024**3
assert snapshot["project_id"] == policy["project_id"] == 41001
assert snapshot["available_bytes"] <= max(0, snapshot["free_bytes"] - snapshot["reserve_bytes"])
assert snapshot["level"] in {"ok", "warning", "critical", "full"}
assert snapshot["unclassified_directories"] == 0
previous = Path("/var/lib/.pioneer-size-before-growth")
if layout == "expanded" and phase == "first":
    previous.write_text(str(snapshot["limit_bytes"]))
if phase == "resized":
    assert snapshot["limit_bytes"] > int(previous.read_text()) + 3 * 1024**3
if layout != "expanded" or phase != "first":
    sys.exit(0)

# Lower only the project limit. XFS may report project exhaustion as ENOSPC.
timer = "pioneer-storage-refresh.timer"
subprocess.run(["systemctl", "stop", timer, "pioneer-storage-refresh.service"], check=True)
try:
    subprocess.run(["/usr/libexec/pioneer/storage", "refresh"], check=True)
    used = json.loads(state.read_bytes())["used_bytes"]
    limit_kib = used // 1024 + 3072
    subprocess.run(["xfs_quota", "-x", "-c", f"limit -p bhard={limit_kib}k 41001", "/sysroot"], check=True)
    subprocess.run(["runuser", "-u", "pioneer", "--", "python3", "-IB", "-"], check=True, text=True, input="""
import errno
import os
from pathlib import Path
import tempfile

# The two allocations fit individually. Together they must hit the shared cap.
with tempfile.TemporaryDirectory(dir="/var/lib/pioneer/apps") as app:
    data = Path(app) / "data"
    data.mkdir()
    with tempfile.TemporaryFile(dir=data) as a, tempfile.TemporaryFile(dir="/var/lib/pioneer-workdir") as b:
        os.posix_fallocate(a.fileno(), 0, 2 * 1024**2)
        try:
            os.posix_fallocate(b.fileno(), 0, 2 * 1024**2)
        except OSError as error:
            assert error.errno in (errno.EDQUOT, errno.ENOSPC), error
            # Prove the same allocation still succeeds on this filesystem
            # outside the project, before releasing any charged blocks.
            with tempfile.TemporaryFile(dir="/var/lib/pioneer") as control:
                assert os.fstat(control.fileno()).st_dev == os.fstat(b.fileno()).st_dev
                os.posix_fallocate(control.fileno(), 0, 2 * 1024**2)
        else:
            raise AssertionError("shared project quota not enforced")
        assert a.read(1) == bytes(1)
        a.truncate(0)
        os.posix_fallocate(b.fileno(), 0, 2 * 1024**2)
""")
finally:
    subprocess.run(["systemctl", "start", "pioneer-storage-refresh.service", timer], check=True)
