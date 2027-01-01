"""Check the image inventory as the unprivileged Gateway account in a CI guest."""

import json
import os
from pathlib import Path
import platform
import pwd
import shutil
import subprocess


account = pwd.getpwuid(os.getuid())
assert account.pw_name == "pioneer"
manifest = Path("/usr/share/pioneer-os/capabilities.json")
assert manifest.stat().st_uid == 0 and (manifest.stat().st_mode & 0o022) == 0
data = json.loads(manifest.read_text())
assert data["schema_version"] == 1 and data["scope"] == "host_image"
assert data["system"]["version"] == Path("/usr/lib/pioneer-os-version").read_text().strip()
assert data["system"]["architecture"] == platform.machine()

tools = data["tools"]
search_path = "/usr/local/bin:/usr/bin"
required = data["agent_tools"]
assert {"pioneer-os-doctor", "msb", "bash", "chromium", "agent-browser", "playwright", "git", "node", "python3"} <= set(required)
assert data["diagnostics"] == {
    "command": "/usr/bin/pioneer-os-doctor",
    "options": ["--json", "--full"],
    "report_schema_version": 1,
    "exit_codes": {"ready": 0, "degraded": 1, "blocked": 2},
}
for name in required:
    assert name in tools, f"Missing command in capabilities.json: {name}"
    assert tools[name]["path"] == shutil.which(name, path=search_path), name
    assert tools[name]["version"], name
assert not {"nono", "claude", "codex", "opencode", "t3", "tailscale", "Xvnc", "Xvfb"} & tools.keys()
assert {"python3", "node", "bun", "go"} <= set(data["runtimes"])
assert tools["bunx"]["version"] == tools["bun"]["version"]
assert tools["psql"]["version"].split(".")[0] == data["services"]["postgresql"]["version"].split(".")[0]
assert all(data["python_packages"][name] for name in ("Pillow", "PyYAML"))
for direction in ("encode", "decode"):
    assert "ffv1" in data["ffmpeg_codecs"][direction]
assert tools["python3"]["version"] == subprocess.check_output(
    ["rpm", "-qf", "--qf", "%{VERSION}", os.path.realpath(tools["python3"]["path"])],
    text=True, timeout=15,
).strip()
for group in (data["runtimes"], data["browser"]["binaries"], data["browser"]["automation"]):
    assert set(group) <= tools.keys()
for name, group in (
    ("node", data["runtimes"]),
    ("chromium", data["browser"]["binaries"]),
    ("agent-browser", data["browser"]["automation"]),
    ("playwright", data["browser"]["automation"]),
):
    assert (name in group) == bool(shutil.which(name, path=search_path)), name

browser = data["browser"]
assert browser["headless"] and browser["executable_path"] == tools["chromium"]["path"]
assert tools["chromium"]["package"] == "chromium-headless"
module = Path(browser["playwright_module"])
assert json.loads((module / "package.json").read_text())["version"] == tools["playwright"]["version"]
families = data["fonts"]["families"]
assert families == sorted(set(families))
required_fonts = {
    "Inter", "Geist", "Geist Mono", "Noto Sans", "Noto Serif", "Noto Sans Mono",
    "Noto Color Emoji", "Noto Sans CJK JP", "Noto Sans CJK KR", "Noto Sans CJK SC",
    "Noto Sans CJK TC", "Noto Sans CJK HK", "Liberation Sans", "Liberation Serif",
    "Liberation Mono", "DejaVu Sans", "DejaVu Serif", "DejaVu Sans Mono", "Unifont",
}
assert not (missing := required_fonts.difference(families)), missing

isolation = data["isolation"]
assert isolation["landlock_configured"] and isolation["selinux_enforcing_configured"]
msb = isolation["microsandbox"]
assert msb["paths"] == json.loads(Path("/usr/libexec/pioneer/msb/gateway.json").read_text())["paths"]
assert msb["version"] == tools["msb"]["version"]
assert "/dev/kvm" in msb["requires"]
assert "nono-sdk" in data["execution"]["gateway_requirements"]["native"]
assert data["execution"]["gateway_installed"] == (
    os.access("/usr/lib/pioneer/pioneer", os.X_OK)
    and Path("/usr/lib/systemd/system/pioneer-gateway.service").is_file()
)
assert set(data["services"]) == {"postgresql", "kividb", "livekit"}
for service in data["services"].values():
    assert (Path("/usr/lib/systemd/system") / service["unit"]).is_file()
    assert os.access(service["path"], os.X_OK) and service["version"]

storage = data["storage"]
assert storage["agent_home"] == account.pw_dir == "/var/lib/pioneer-home"
assert storage["workdir"] == "/var/lib/pioneer-workdir"
quota = storage["shared_quota"]
assert quota["warning_percent"] == 80 and quota["critical_percent"] == 95
assert quota["gateway_tmpfs_percent"] == 10
expected = {"apps", "apps-runtime", "app-executions", "app-render", "plugins", "artifacts",
            "models", "downloads", "package-delivery", "skills", "cli-runtime", "cache",
            "html-preview", "previews"}
assert set(quota["directories"]) == {storage["agent_home"], storage["workdir"]} | {
    "/var/lib/pioneer/" + name for name in expected
}
assert all(os.access(path, os.W_OK) for path in quota["directories"])
assert os.access(storage["workdir"], os.W_OK)
assert storage["project_quotas_configured"]
assert storage["disk_filesystems"] == {"/": "xfs", "/boot": "ext4", "/boot/efi": "vfat"}
print(f"PioneerOS host inventory readable by pioneer, {len(tools)} commands")
