"""Exercise the installed tools offline, once on a fresh disposable guest."""

import os
from pathlib import Path
import pwd
import subprocess
import tempfile

from PIL import Image
import yaml


assert pwd.getpwuid(os.getuid()).pw_name == "pioneer"


def run(*args):
    return subprocess.check_output(
        args, cwd=work, env=env, text=True, timeout=45, stdin=subprocess.DEVNULL
    ).strip()


with tempfile.TemporaryDirectory(dir="/var/lib/pioneer-workspaces") as directory:
    work = Path(directory)
    env = {
        "PATH": "/usr/local/bin:/usr/bin",
        "HOME": directory,
        "LANG": "C.UTF-8",
        "CI": "1",
        "GOTOOLCHAIN": "local",
        "UV_OFFLINE": "1",
    }
    assert not run("ip", "route", "show", "default")
    (work / "tools.yml").write_text(yaml.safe_dump({"tool": "PioneerOS"}))
    assert run("yq", ".tool", "tools.yml") == "PioneerOS"
    assert run("sqlite3", ":memory:", "select 21 * 2;") == "42"
    run("python3", "-m", "venv", "venv")
    run("venv/bin/python", "-m", "pip", "--version")
    run("uv", "venv", "--python", "/usr/bin/python3", "uv-env")
    assert run("node", "-p", "process.versions.node.split('.')[0]") == "24"
    assert run("bun", "-e", "console.log(21 * 2)") == "42"
    for tool in ("npm", "npx", "pnpm", "vp", "fnm", "cargo", "rustfmt", "cmake", "ninja"):
        run(tool, "--version")
    run("cargo", "clippy", "--version")
    run("pkg-config", "--exists", "libsecret-1")
    headers = run("python3", "-c", "import sysconfig; print(sysconfig.get_path('include'))")
    assert (Path(headers) / "Python.h").is_file()

    # Link tiny programs to catch missing system headers, standard libraries
    # and linkers that --version alone would miss.
    (work / "hello.c").write_text('#include <stdio.h>\nint main(void) { puts("ok"); }\n')
    (work / "hello.rs").write_text('fn main() { println!("ok"); }\n')
    (work / "hello.go").write_text('package main\nimport "fmt"\nfunc main() { fmt.Println("ok") }\n')
    for compiler, language in (("gcc", "c"), ("g++", "c++"), ("clang", "c")):
        run(compiler, "-x", language, "hello.c", "-o", compiler + "-hello")
        assert run("./" + compiler + "-hello") == "ok"
    run("rustc", "hello.rs", "-o", "rust-hello")
    assert run("./rust-hello") == "ok"
    assert run("go", "run", "hello.go") == "ok"

    Image.new("RGB", (64, 64), "green").save(work / "frame.png")
    run("magick", "frame.png", "frame.ppm")
    run("ffmpeg", "-v", "error", "-i", "frame.ppm", "-c:v", "ffv1", "clip.mkv")
    assert run("ffprobe", "-v", "error", "-show_entries", "stream=codec_name",
               "-of", "csv=p=0", "clip.mkv") == "ffv1"
    run("ffmpeg", "-v", "error", "-i", "clip.mkv", "-f", "null", "-")

    (work / "sample.txt").write_text("PioneerOS document probe\n")
    run("libreoffice", "--headless", "-env:UserInstallation=" + (work / "profile").as_uri(),
        "--convert-to", "pdf", "sample.txt")
    assert "PioneerOS" in run("pdftotext", "sample.pdf", "-")
    print("Offline tools passed as pioneer")
