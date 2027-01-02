mod agent_browser;
mod full;
mod host;
mod report;

use anyhow::{Result, ensure};
use nix::unistd::{self, User};
use report::{Problem, Report, Severity};
use std::{
    env,
    process::{Command, ExitCode, Stdio},
};

const HELP: &str = "Usage: pioneer-os-doctor [--json] [--full]
Check PioneerOS as pioneer (root drops privileges). No Gateway required.
--json   Emit a versioned report for automation
--full   Also write a temporary file in the working directory, exercise tools, use
         agent-browser and Playwright, and run a disposable 512 MiB microVM
Exit: 0 ready, 1 degraded, 2 blocked, 64 invalid arguments";

// Only report values computed by the probes. Never forward child output,
// inherited credentials, shell configuration or project paths into reports.
fn command(seconds: u32, program: &str, args: &[&str]) -> Command {
    let mut command = Command::new("/usr/bin/timeout");
    command
        .env_clear()
        .env("PATH", "/usr/bin:/usr/sbin")
        .env("LC_ALL", "C")
        .current_dir("/")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .args(["-k", "3"])
        .arg(seconds.to_string())
        .arg(program)
        .args(args);
    command
}

fn output(program: &str, args: &[&str]) -> Result<String> {
    let out = command(4, program, args).output()?;
    ensure!(out.status.code() != Some(124), Problem("Probe timed out"));
    ensure!(
        out.status.success(),
        Problem(match program {
            "/usr/bin/curl" => "Gateway request failed",
            "systemctl" => "Unit or system unavailable",
            "getent" => "Name resolution failed",
            "findmnt" => "Mount unavailable",
            "/usr/pgsql-19/bin/pg_isready" => "Database not accepting connections",
            _ => "Probe command failed",
        })
    );
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

fn service_identity() -> Result<()> {
    let account =
        User::from_name("pioneer")?.ok_or_else(|| anyhow::anyhow!("missing pioneer account"))?;
    if unistd::geteuid().is_root() {
        unistd::initgroups(c"pioneer", account.gid)?;
        unistd::setgid(account.gid)?;
        unistd::setuid(account.uid)?;
    }
    ensure!(
        unistd::getuid() == account.uid && unistd::geteuid() == account.uid,
        "wrong account"
    );
    Ok(())
}

fn main() -> ExitCode {
    let mut json = false;
    let mut full = false;
    for arg in env::args_os().skip(1) {
        match arg.to_str() {
            Some("--version") => {
                println!("pioneer-os-doctor {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            Some("--json") => json = true,
            Some("--full") => full = true,
            Some("--help" | "-h") => {
                println!("{HELP}");
                return ExitCode::SUCCESS;
            }
            _ => {
                eprintln!("{HELP}");
                return ExitCode::from(64);
            }
        }
    }
    let mut report = Report::new(full);
    nix::sys::stat::umask(nix::sys::stat::Mode::from_bits_truncate(0o077));
    if report.probe(
        "identity",
        Severity::Required,
        "Run as pioneer or use sudo to drop to the service account.",
        || {
            service_identity()?;
            Ok("pioneer".into())
        },
    ) {
        host::check(&mut report);
        if full {
            full::check(&mut report);
        }
    }
    report.print(json);
    ExitCode::from(report.exit_code())
}
