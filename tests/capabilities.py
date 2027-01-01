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
for name in ("bash", "python3", "msb", "rpm", "bootc"):
    assert tools[name]["path"] == shutil.which(name, path=search_path), name
    assert tools[name]["version"], name
assert "nono" not in tools
assert "python3" in data["runtimes"]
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
):
    assert (name in group) == bool(shutil.which(name, path=search_path)), name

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
assert storage["agent_home"] == account.pw_dir
assert os.access(storage["workspaces"], os.W_OK)
assert storage["project_quotas_configured"]
assert storage["disk_filesystems"] == {"/": "xfs", "/boot": "ext4", "/boot/efi": "vfat"}
print(f"PioneerOS host inventory readable by pioneer, {len(tools)} commands")
