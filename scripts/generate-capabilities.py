"""Describe the installed PioneerOS host, without probing the build machine.

Schema 1 describes image contents, not live availability or task permissions.
Runtime and browser lists refer to keys in tools. A null version means that
the executable exists without RPM metadata or a known version probe.
"""

from importlib.metadata import version as distribution_version
import json
import os
from pathlib import Path
import platform
import pwd
import re
import subprocess
import tomllib

import yaml


OUTPUT = Path("/usr/share/pioneer-os/capabilities.json")
UNITS = Path("/usr/lib/systemd/system")
MSB = Path("/usr/libexec/pioneer/msb")
# Keep lookup order in sync with pioneer-gateway.service.
BIN_DIRS = (Path("/usr/local/bin"), Path("/usr/bin"))
RUNTIMES = ("python3", "node", "bun", "go", "deno", "ruby", "perl", "java", "php", "lua")
BROWSERS = ("chromium", "chromium-browser", "google-chrome", "firefox")
AUTOMATION = ("agent-browser", "chromedriver", "geckodriver", "playwright")
PLAYWRIGHT = Path("/usr/libexec/pioneer/playwright")
AGENT_BROWSER = Path("/usr/libexec/pioneer/browser/node_modules/@agent-browser/cli-linux-x64-gnu")


def command(*args, stderr=None):
    return subprocess.check_output(
        args, text=True, stderr=stderr, timeout=60,
        env={"PATH": "/usr/bin:/usr/sbin", "LC_ALL": "C", "HOME": "/root"},
    ).strip()


def binary_version(path):
    # Only invoke known image components. Arbitrary commands can have side
    # effects even when passed --version. Never copy raw output into the image.
    flag = "version" if Path(path).name == "go" else "--version"
    output = command(str(path), flag, stderr=subprocess.STDOUT)
    match = re.search(r"\b(?:[vV]|go)?(\d+\.\d+(?:\.\d+)*(?:[-+][\w.-]+)?)", output)
    if not match:
        raise ValueError(f"Cannot determine version of {path}")
    return match[1]


def installed_tools():
    # A single RPM query covers executables and symlink targets outside PATH.
    # The version is the owning package's VERSION, without the distro release.
    commands = {}
    for directory in BIN_DIRS:
        if not directory.is_dir():
            continue
        for path in directory.iterdir():
            if path.is_file() and os.access(path, os.X_OK):
                commands.setdefault(path.name, str(path))

    targets = {path: os.path.realpath(path) for path in commands.values()}
    # The Chromium launcher is ours. Read the shell's RPM version without
    # starting a browser as root on the builder.
    targets["/usr/bin/chromium"] = "/usr/lib64/chromium-browser/headless_shell"
    wanted = set(targets) | set(targets.values())
    files = command("rpm", "-qa", "--qf", r"[%{FILENAMES}\t%{=NAME}\t%{=VERSION}\n]")
    owners = {}
    for line in files.splitlines():
        path, _, metadata = line.partition("\t")
        if path in wanted:
            owners[path] = metadata.split("\t")

    tools = {}
    for name, path in commands.items():
        owner = owners.get(targets[path]) or owners.get(path)
        info = {"path": path, "version": None}
        if owner:
            info["package"], info["version"] = owner
        elif name in ("agent-browser", "playwright"):
            module = AGENT_BROWSER if name == "agent-browser" else PLAYWRIGHT
            info["version"] = json.loads((module / "package.json").read_text())["version"]
        elif name == "vp":
            package = Path(targets[path]).parent.parent / "package.json"
            info["version"] = json.loads(package.read_text())["version"]
        elif name in RUNTIMES + BROWSERS + AUTOMATION or name in ("fnm", "pioneer-os-doctor"):
            info["version"] = binary_version(path)
        tools[name] = info
    # bunx selects a different subcommand by argv[0]. Never run it to
    # discover a version, as it can resolve and download an npm package.
    if "bunx" in tools and "bun" in tools and os.path.samefile(
        tools["bunx"]["path"], tools["bun"]["path"]
    ):
        tools["bunx"]["version"] = tools["bun"]["version"]
    return tools


def font_families():
    # Fontconfig lists aliases and localized names for each installed face.
    listing = command("fc-list", "--format", r"%{family}\n")
    return sorted({name.strip() for line in listing.splitlines()
                   for name in line.split(",") if name.strip()})


def ffmpeg_codecs():
    # Record the compiled codec names, not device availability on the builder.
    table = command("/usr/bin/ffmpeg", "-hide_banner", "-codecs")
    codecs = re.findall(r"^ +([D.])([E.])[VASDT][I.][L.][S.]\s+(\S+)", table, re.MULTILINE)
    if not codecs:
        raise ValueError("Cannot read the FFmpeg codec table")
    return {
        "decode": sorted(name for decode, _, name in codecs if decode == "D"),
        "encode": sorted(name for _, encode, name in codecs if encode == "E"),
    }


def microsandbox(tools):
    paths = json.loads((MSB / "gateway.json").read_text())["paths"]
    if set(paths) != {"msb", "agentd", "libkrunfw"}:
        raise ValueError("Unexpected Microsandbox component list")
    for name, filename in (("msb", "msb"), ("agentd", "agentd"), ("libkrunfw", "libkrunfw.so")):
        path = MSB / filename
        access = os.R_OK if name == "libkrunfw" else os.R_OK | os.X_OK
        if paths[name] != str(path) or not path.is_file() or not os.access(path, access):
            raise ValueError(f"Invalid Microsandbox component: {name}")
    if Path(tools["msb"]["path"]).resolve() != MSB / "msb":
        raise ValueError("msb does not point to the system runtime")
    version = binary_version(MSB / "msb")
    tools["msb"]["version"] = version
    return {"version": version, "paths": paths, "requires": ["/dev/kvm"]}


def service(name):
    unit = UNITS / f"pioneer-{name}.service"
    # Extract just the executable, never arguments or the unit environment.
    starts = re.findall(r"^ExecStart=(/\S+)", unit.read_text(), re.MULTILINE)
    if len(starts) != 1:
        raise ValueError(f"Expected one absolute ExecStart in {unit}")
    path = starts[0]
    return {"unit": unit.name, "path": path, "version": binary_version(path)}


def storage(kargs):
    layout = yaml.safe_load(Path("/usr/lib/image-builder/bootc/disk.yaml").read_text())
    filesystems = {}
    for partition in layout["partition_table"]["partitions"]:
        if partition.get("payload_type") == "filesystem":
            payload = partition["payload"]
            filesystems[payload["mountpoint"]] = payload["type"]

    home = pwd.getpwnam("pioneer").pw_dir
    workdir = "/var/lib/pioneer-workdir"
    entries = Path("/usr/lib/tmpfiles.d/pioneer.conf").read_text().splitlines()
    dirs = {fields[1] for line in entries if (fields := line.split()) and fields[0] == "d"}
    if not {home, workdir} <= dirs:
        raise ValueError("Missing PioneerOS agent directories in tmpfiles")

    return {
        "disk_filesystems": filesystems,
        "project_quotas_configured": (
            filesystems["/"] == "xfs" and "prjquota" in kargs.get("rootflags", "").split(",")
        ),
        "agent_home": home,
        "workdir": workdir,
        "shared_quota": json.loads(command("/usr/libexec/pioneer/storage", "policy")),
    }


def inventory():
    release = platform.freedesktop_os_release()
    version = Path("/usr/lib/pioneer-os-version").read_text().strip()
    if not version or release["IMAGE_VERSION"] != version:
        raise ValueError("Inconsistent PioneerOS image version")
    config = tomllib.loads(Path("/usr/lib/bootc/kargs.d/10-pioneer.toml").read_text())
    kargs = dict(arg.split("=", 1) for arg in config["kargs"] if "=" in arg)
    lsms = kargs["lsm"].split(",")
    tools = installed_tools()
    if not tools["python3"]["version"] or not tools["rpm"]["version"]:
        raise ValueError("Missing RPM version metadata for core commands")
    runtime = microsandbox(tools)
    required = Path("/run/agent-tools.txt").read_text().split()
    missing = [name for name in required if not tools.get(name, {}).get("version")]
    if missing:
        raise ValueError(f"Missing agent tools or versions: {missing}")
    return {
        "schema_version": 1,
        "scope": "host_image",
        "system": {
            "name": release["NAME"],
            "version": version,
            "architecture": command("rpm", "-q", "--qf", "%{ARCH}", "rpm"),
            "base": release["ID"],
            "base_version": release["VERSION_ID"],
            "type": "headless-bootc",
        },
        "tools": tools,
        "agent_tools": required,
        "diagnostics": {
            "command": tools["pioneer-os-doctor"]["path"],
            "options": ["--json", "--full"],
            "report_schema_version": 1,
            "exit_codes": {"ready": 0, "degraded": 1, "blocked": 2},
        },
        "runtimes": [name for name in RUNTIMES if name in tools],
        "python_packages": {name: distribution_version(name) for name in ("Pillow", "PyYAML")},
        "ffmpeg_codecs": ffmpeg_codecs(),
        "fonts": {"families": font_families()},
        "browser": {
            "headless": True,
            "executable_path": tools["chromium"]["path"],
            "playwright_module": str(PLAYWRIGHT),
            "binaries": [name for name in BROWSERS if name in tools],
            "automation": [name for name in AUTOMATION if name in tools],
        },
        "isolation": {
            "landlock_configured": "landlock" in lsms,
            "selinux_enforcing_configured": "selinux" in lsms and kargs.get("enforcing") == "1",
            "microsandbox": runtime,
        },
        "services": {
            "postgresql": service("postgres"),
            "kividb": service("kividb"),
            "livekit": service("livekit"),
        },
        "storage": storage(kargs),
        "execution": {
            "gateway_installed": (
                os.access("/usr/lib/pioneer/pioneer", os.X_OK)
                and (UNITS / "pioneer-gateway.service").is_file()
            ),
            "gateway_requirements": {
                "native": ["nono-sdk", "landlock"],
                "microvm": ["microsandbox", "kvm"],
            },
        },
    }


if __name__ == "__main__":
    OUTPUT.write_text(json.dumps(inventory(), indent=2, sort_keys=True) + "\n", encoding="utf-8")
    OUTPUT.chmod(0o644)
