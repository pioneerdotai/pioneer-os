use crate::report::Problem;
use crate::{
    command,
    report::{Report, Severity::Required},
};
use anyhow::{Result, ensure};
use os_core::{MSB, MSB_CONFIG, WORKDIR};
use std::{
    fs,
    os::unix::fs::symlink,
    path::Path,
    process::{Command, Stdio},
};
use tempfile::Builder;

fn workspace() -> Result<String> {
    let temp = Builder::new().prefix(".doctor-").tempdir_in(WORKDIR)?;
    let file = temp.path().join("probe");
    fs::write(&file, b"pioneer")?;
    ensure!(fs::read(&file)? == b"pioneer", Problem("Readback mismatch"));
    fs::remove_file(file)?;
    temp.close()?;
    Ok("create, read and remove".into())
}

pub(crate) fn isolated(dir: &Path, seconds: u32, program: &str, args: &[&str]) -> Command {
    let mut cmd = command(seconds, program, args);
    cmd.current_dir(dir)
        .env("HOME", dir)
        .env("TMPDIR", dir)
        .env("LC_ALL", "C.UTF-8");
    cmd
}

fn run(program: &str, args: &[&str], seconds: u32) -> Result<String> {
    let temp = Builder::new().prefix("doctor-").tempdir_in("/tmp")?;
    let status = isolated(temp.path(), seconds, program, args)
        .stdout(Stdio::null())
        .status()?;
    ensure!(status.success(), Problem("Execution failed"));
    temp.close()?;
    Ok("execution succeeded".into())
}

fn browser() -> Result<String> {
    // Exercise the Node API agents use. Keep the document and both captures in memory.
    run(
        "/usr/bin/node",
        &[
            "-e",
            r#"
        const { chromium } = require('/usr/libexec/pioneer/playwright');
        const assert = require('node:assert/strict');
        (async () => {
            const browser = await chromium.launch({
                executablePath: '/usr/bin/chromium', headless: true, chromiumSandbox: true
            });
            try {
                const page = await browser.newPage();
                await page.setContent('<button onclick="this.textContent=42">Run</button>');
                const button = page.locator('button');
                await button.click();
                assert.equal(await button.textContent(), '42');
                assert.equal((await page.screenshot()).subarray(1,4).toString(), 'PNG');
                assert.equal((await page.pdf()).subarray(0,5).toString(), '%PDF-');
            } finally { await browser.close(); }
        })().catch(() => { process.exitCode = 1; });
    "#,
        ],
        45,
    )?;
    Ok("Chromium click, PNG and PDF".into())
}

fn microvm() -> Result<String> {
    os_core::kvm(true)?;
    let temp = Builder::new().prefix("doctor-").tempdir_in("/tmp")?;
    let home = temp.path().join("msb");
    let root = temp.path().join("rootfs");
    for dir in ["run/agent", "run/sandboxes", "sandboxes", "snapshots"] {
        fs::create_dir_all(home.join(dir))?;
    }
    for dir in [
        "bin", "dev", "proc", "sys", "tmp", "etc", "run", "var", "usr/bin", "usr/sbin", "root",
        "home", "lib", "sbin",
    ] {
        fs::create_dir_all(root.join(dir))?;
    }
    fs::copy("/usr/bin/busybox.musl.static", root.join("bin/busybox"))?;
    symlink("busybox", root.join("bin/sh"))?;
    fs::write(root.join("etc/passwd"), "root:x:0:0:root:/root:/bin/sh\n")?;
    fs::write(root.join("etc/group"), "root:x:0:\n")?;

    // A private runtime home and local rootfs avoid shared VM state and OCI pulls.
    let host = fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
    let output = isolated(
        temp.path(),
        120,
        MSB,
        &[
            "run",
            "--name",
            "probe",
            "--no-tty",
            "--no-stdin",
            "-c",
            "1",
            "-m",
            "512M",
        ],
    )
    .env("MSB_HOME", &home)
    .env("MSB_CONFIG_PATH", MSB_CONFIG)
    .arg(&root)
    .args([
        "--",
        "/bin/sh",
        "-ec",
        r#"guest=$(/bin/busybox cat /proc/sys/kernel/random/boot_id)
               test -n "$guest" && test "$guest" != "$1" && echo pioneer-guest-ok"#,
        "sh",
        host.trim(),
    ])
    .output()?;
    ensure!(
        output.status.success()
            && String::from_utf8_lossy(&output.stdout)
                .lines()
                .any(|s| s.trim() == "pioneer-guest-ok"),
        Problem("Guest did not confirm execution")
    );
    ensure!(
        !home.join("bin/msb").try_exists()?,
        Problem("Unexpected private runtime")
    );
    if home.join("lib").try_exists()? {
        for file in fs::read_dir(home.join("lib"))? {
            ensure!(
                !file?
                    .file_name()
                    .as_encoded_bytes()
                    .starts_with(b"libkrunfw.so"),
                Problem("Unexpected private firmware")
            );
        }
    }
    temp.close()?;
    Ok("guest executed with an independent boot ID".into())
}

pub fn check(report: &mut Report) {
    report.probe(
        "workdir.io",
        Required,
        "Check available space, permissions and quota limits.",
        workspace,
    );
    let commands: &[(&str, &str, &[&str])] = &[
        ("tools.git", "/usr/bin/git", &["--version"]),
        (
            "tools.python",
            "/usr/bin/python3",
            &["-IB", "-c", "import PIL, yaml; assert 6 * 7 == 42"],
        ),
        (
            "tools.node",
            "/usr/bin/node",
            &["-e", "require('node:assert/strict').equal(6*7,42)"],
        ),
        ("tools.playwright", "/usr/bin/playwright", &["--version"]),
    ];
    for &(id, program, args) in commands {
        report.probe(
            id,
            Required,
            "Check the packaged tool and its runtime libraries.",
            || run(program, args, 10),
        );
    }
    report.probe(
        "tools.agent-browser",
        Required,
        "Check agent-browser, its socket directory and system Chromium.",
        crate::agent_browser::check,
    );
    report.probe(
        "browser.render",
        Required,
        "Check headless Chromium, the sandbox and Playwright compatibility.",
        browser,
    );
    report.probe(
        "isolation.microvm",
        Required,
        "Check KVM access, the system runtime and free memory for a 512 MiB guest.",
        microvm,
    );
}
