"""Check installed Rust utilities and Doctor inside the disposable CI machine."""

import json
from pathlib import Path
import subprocess


doctor = "/usr/bin/pioneer-os-doctor"
helpers = ("check", "grow-storage", "storage", "init-postgres", "provision", "wait-listener")
for binary in [Path(doctor), *(Path("/usr/libexec/pioneer") / name for name in helpers)]:
    with binary.open("rb") as handle:
        assert handle.read(4) == b"\x7fELF", binary
    assert binary.stat().st_uid == 0 and binary.stat().st_mode & 0o022 == 0, binary


def invoke(*args, prefix=()):
    result = subprocess.run(
        [*prefix, doctor, *args], text=True, capture_output=True, stdin=subprocess.DEVNULL,
        timeout=270, env={"PATH": "/usr/bin:/usr/sbin", "DOCTOR_SECRET": "test-redaction-sentinel"},
    )
    assert "test-redaction-sentinel" not in result.stdout + result.stderr
    return result


def report(result, mode, blocked=False):
    data = json.loads(result.stdout)
    assert data["scope"] == "host" and data["schema_version"] == 1
    assert data["mode"] == mode
    assert data["status"] in (("blocked",) if blocked else ("ready", "degraded")), data
    assert result.returncode == {"ready": 0, "degraded": 1, "blocked": 2}[data["status"]]
    storage = data["storage"]
    assert storage["project_id"] == 41001 and storage["reserve_bytes"] == 5 * 1024**3
    assert storage["available_bytes"] <= storage["limit_bytes"] - storage["used_bytes"]
    assert storage["level"] == "ok"
    checks = {check["id"]: check for check in data["checks"]}
    assert len(checks) == len(data["checks"])
    for check in checks.values():
        assert check["status"] in ("pass", "warn", "fail")
        assert check.get("detail") if check["status"] == "pass" else check.get("remedy")
    assert checks["identity"]["detail"] == "pioneer"
    assert checks["service.gateway"]["detail"] == "not installed"
    for service in ("postgres", "kividb", "livekit"):
        fields = subprocess.check_output(
            ["systemctl", "show", "--property=ActiveState,SubState,NRestarts,Result,ExecMainStatus",
             f"pioneer-{service}.service"], text=True,
        ).splitlines()
        detail = checks[f"service.{service}"]["detail"].split()
        assert len(fields) == 5 and set(fields).issubset(detail), detail
    return checks


assert invoke("--invalid").returncode == 64
text = invoke()
assert text.returncode in (0, 1) and "Result: " in text.stdout, text.stdout
quick = report(invoke("--json"), "quick")
for name in ("system.image", "system.boot", "tools.available", "workdir.access", "disk.shared_quota", "disk.reserve", "disk.coverage",
             "security.landlock", "security.selinux", "disk.project_quotas", "isolation.kvm",
             "isolation.microsandbox", "service.postgres", "service.kividb", "service.livekit"):
    assert quick[name]["status"] == "pass", quick[name]
deep = {"workdir.io", "browser.render", "isolation.microvm", "tools.agent-browser",
        "tools.playwright", "tools.git", "tools.python", "tools.node"}
assert not deep.intersection(quick)
full = report(invoke("--full", "--json", prefix=("runuser", "-u", "pioneer", "--")), "full")
for name in ("resources.open_files", "resources.inotify", "resources.processes"):
    for checks in (quick, full):
        assert checks[name]["status"] == "pass", checks[name]
assert int(Path("/proc/sys/fs/inotify/max_user_watches").read_text()) >= 65536
assert all(full[name]["status"] == "pass" for name in deep)
assert "changed the page title" in full["tools.agent-browser"]["detail"]

# The units stay active outside this namespace. Test the real listeners,
# failure exit code and continued reporting without stopping any service.
offline = report(invoke("--json", prefix=("unshare", "--net", "--")), "quick", blocked=True)
assert offline["network.route"]["status"] == "warn"
for name in ("service.postgres", "service.kividb", "service.livekit"):
    assert offline[name]["status"] == "fail", name
assert offline["tools.available"]["status"] == "pass"
print("PioneerOS Doctor quick, full and isolated-network reports verified")
