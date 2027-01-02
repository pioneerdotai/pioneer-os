mod limits;
use crate::report::Problem;
use crate::{
    output,
    report::{
        Report,
        Severity::{Advisory, Required},
    },
};
use anyhow::{Context, Result, ensure};
use nix::{
    sys::statvfs::statvfs,
    unistd::{AccessFlags, access, getuid},
};
use os_core::WORKDIR;
use serde_json::Value;
use std::{
    fs,
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::Path,
    time::Duration,
};

fn active(unit: &str) -> Result<String> {
    ensure!(
        output("systemctl", &["is-active", unit])? == "active",
        Problem("Inactive")
    );
    Ok("active".into())
}

fn mount(target: &str, kind: &str) -> Result<String> {
    let actual = output("findmnt", &["-rn", "-M", target, "-o", "FSTYPE"])?;
    ensure!(actual == kind, Problem("Unexpected filesystem"));
    Ok(format!("{target} {kind}"))
}

fn enforced(options: &str) -> bool {
    let mut flags = options.split(',');
    flags
        .clone()
        .any(|flag| matches!(flag, "prjquota" | "pquota"))
        && !flags.any(|flag| matches!(flag, "noquota" | "pqnoenforce" | "prjquotaoff"))
}

fn shared_quota(report: &mut Report) {
    let mut sample = None;
    report.probe(
        "disk.shared_quota",
        Required,
        "Inspect pioneer-storage and pioneer-storage-refresh. Check project inheritance.",
        || {
            let data = storage::inspect()?;
            let detail = format!(
                "{} directories, {} of {} bytes used, {} available, {} bytes on filesystem",
                data.directories.len(),
                data.used_bytes,
                data.limit_bytes,
                data.available_bytes,
                data.total_bytes
            );
            sample = Some(data);
            Ok(detail)
        },
    );
    let Some(data) = sample else {
        return;
    };
    report.probe(
        "disk.reserve",
        Required,
        "Expand the disk or release unneeded files to restore the reserve.",
        || {
            ensure!(
                data.free_bytes >= data.reserve_bytes,
                Problem("Less than 5 GiB free")
            );
            Ok(format!(
                "{} bytes free, {} reserved for services",
                data.free_bytes, data.reserve_bytes
            ))
        },
    );
    let severity = if data.level == "full" {
        Required
    } else {
        Advisory
    };
    report.probe(
        "disk.pressure",
        severity,
        "Remove disposable files or expand storage. Moving between shared roots will not help.",
        || match data.level.as_str() {
            "ok" => Ok("below 80%".into()),
            "warning" => anyhow::bail!(Problem("Warning at 80% or more")),
            "critical" => anyhow::bail!(Problem("Critical at 95% or more")),
            _ => anyhow::bail!(Problem("Shared quota exhausted")),
        },
    );
    report.probe(
        "disk.coverage",
        Advisory,
        "Classify new Gateway directories in the PioneerOS storage policy.",
        || {
            ensure!(
                data.unclassified_directories == 0,
                Problem("Unclassified Gateway directories")
            );
            Ok("all top-level directories classified".into())
        },
    );
    report.storage = Some(data);
}

fn storage(report: &mut Report) {
    shared_quota(report);
    for (id, target, kind) in [
        ("disk.boot", "/boot", "ext4"),
        ("disk.efi", "/boot/efi", "vfat"),
        ("disk.root", "/sysroot", "xfs"),
    ] {
        report.probe(
            id,
            Required,
            "Inspect the mounted boot disk layout with findmnt.",
            || mount(target, kind),
        );
    }
    report.probe(
        "disk.project_quotas",
        Required,
        "Check the live XFS mount for prjquota and quota enforcement.",
        || {
            let fs_type = output("findmnt", &["-rn", "-T", "/var", "-o", "FSTYPE"])?;
            let options = output("findmnt", &["-rn", "-T", "/var", "-o", "FS-OPTIONS"])?;
            ensure!(
                fs_type == "xfs" && enforced(&options),
                Problem("Project quotas unavailable")
            );
            Ok("XFS project quotas enabled on /var".into())
        },
    );
    report.probe(
        "disk.space",
        Required,
        "Check free blocks and inodes on /var before scheduling work.",
        || {
            let stat = statvfs("/var")?;
            let free = stat.blocks_available().saturating_mul(stat.fragment_size());
            ensure!(
                free > 0 && stat.files_free() > 0,
                Problem("No free blocks or inodes")
            );
            Ok(format!("{} MiB available on /var", free / 1048576))
        },
    );
    report.probe(
        "workdir.access",
        Required,
        "Check the owner and mode of the pioneer working directory.",
        || {
            let meta = fs::symlink_metadata(WORKDIR)?;
            ensure!(
                meta.is_dir() && meta.uid() == getuid().as_raw() && meta.mode() & 0o7777 == 0o700,
                Problem("Invalid working directory")
            );
            access(
                WORKDIR,
                AccessFlags::R_OK | AccessFlags::W_OK | AccessFlags::X_OK,
            )?;
            Ok("private and writable".into())
        },
    );
}

fn resources(report: &mut Report) {
    limits::check(report);
    report.probe(
        "security.selinux",
        Required,
        "Check the enforcing state and boot arguments.",
        || {
            os_core::selinux()?;
            Ok("enforcing".into())
        },
    );
    report.probe(
        "security.landlock",
        Required,
        "Check kernel Landlock support and the active LSM list.",
        || Ok(format!("ABI {}", os_core::landlock_abi()?)),
    );
    report.probe(
        "resources.cgroups",
        Required,
        "Inspect the CPU, memory, I/O and task controllers on cgroup v2.",
        || {
            let list = os_core::controllers()?;
            for name in os_core::REQUIRED_CONTROLLERS {
                ensure!(
                    list.split_whitespace().any(|item| name == item),
                    Problem("Missing controller")
                );
            }
            Ok("cgroup v2 CPU, memory, I/O and task controllers".into())
        },
    );
    report.probe(
        "resources.cpu",
        Required,
        "Check CPU affinity and the current cgroup CPU limit.",
        || {
            Ok(format!(
                "{} available CPUs",
                std::thread::available_parallelism()?
            ))
        },
    );
    report.probe(
        "resources.memory",
        Required,
        "Check host memory pressure before starting more work.",
        || {
            let info = fs::read_to_string("/proc/meminfo")?;
            let available: u64 = info
                .lines()
                .find_map(|s| s.strip_prefix("MemAvailable:"))
                .and_then(|s| s.split_whitespace().next())
                .context("missing memory statistics")?
                .parse()?;
            ensure!(available > 0, Problem("No available memory"));
            Ok(format!("{} MiB available on host", available / 1024))
        },
    );
    report.probe(
        "isolation.kvm",
        Required,
        "Check nested virtualization and pioneer access to /dev/kvm.",
        || {
            os_core::kvm(false)?;
            Ok("KVM API 12".into())
        },
    );
    report.probe(
        "isolation.microsandbox",
        Required,
        "Check the packaged msb runtime, agentd and libkrunfw paths.",
        || {
            os_core::microsandbox()?;
            Ok("system runtime available".into())
        },
    );
}

fn network(report: &mut Report) {
    report.probe(
        "network.route",
        Advisory,
        "Check NetworkManager and the default route if external access is needed.",
        || {
            for family in ["-4", "-6"] {
                if !output("ip", &[family, "route", "show", "default"])?.is_empty() {
                    return Ok("default route present".into());
                }
            }
            anyhow::bail!(Problem("No default route"))
        },
    );
    report.probe(
        "network.dns",
        Advisory,
        "Check DNS if this host needs public name resolution.",
        || {
            ensure!(
                !output("getent", &["ahosts", "example.com"])?.is_empty(),
                Problem("No addresses")
            );
            Ok("example.com resolved".into())
        },
    );
    report.probe(
        "network.clock",
        Advisory,
        "Check chronyd synchronization and time sources.",
        || {
            ensure!(
                output("timedatectl", &["show", "-p", "NTPSynchronized", "--value"])? == "yes",
                Problem("Unsynchronized")
            );
            Ok("clock synchronized".into())
        },
    );
}

fn expect_reply(port: u16, request: &[u8], expected: &[u8]) -> Result<()> {
    let timeout = Duration::from_secs(2);
    let mut stream = os_core::connect(port, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    stream.write_all(request)?;
    let mut reply = vec![0; expected.len()];
    stream.read_exact(&mut reply)?;
    ensure!(reply == expected, Problem("Unexpected service response"));
    Ok(())
}

// systemctl does not guarantee property order. Only expose state identifiers
// and numeric counters, never unit descriptions, command lines or journal text.
fn service_state(data: &str) -> Result<(bool, String)> {
    let field = |key: &str| {
        data.lines()
            .find_map(|line| line.strip_prefix(key))
            .context("missing systemd property")
    };
    let state = |key: &str| -> Result<&str> {
        let value = field(key)?;
        ensure!(
            !value.is_empty()
                && value.len() <= 48
                && value.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'),
            Problem("Invalid systemd state")
        );
        Ok(value)
    };
    let active = state("ActiveState=")?;
    let sub = state("SubState=")?;
    let restarts: u32 = field("NRestarts=")?.parse()?;
    let result = state("Result=")?;
    let status: i32 = field("ExecMainStatus=")?.parse()?;
    Ok((
        active == "active",
        format!(
            "ActiveState={active} SubState={sub} NRestarts={restarts} Result={result} ExecMainStatus={status}"
        ),
    ))
}

fn service(
    report: &mut Report,
    id: &'static str,
    unit: &str,
    remedy: &'static str,
    probe: impl FnOnce() -> Result<String>,
) {
    let mut detail = None;
    let result = (|| {
        let data = output(
            "systemctl",
            &[
                "show",
                "--property=LoadState,ActiveState,SubState,NRestarts,Result,ExecMainStatus",
                unit,
            ],
        )?;
        // A standalone OS image does not yet ship Gateway.
        if unit == "pioneer-gateway.service"
            && data.lines().any(|s| s == "LoadState=not-found")
            && !Path::new("/usr/lib/pioneer/pioneer").try_exists()?
        {
            return Ok("not installed".into());
        }
        let (active, snapshot) = service_state(&data)?;
        detail = Some(snapshot);
        ensure!(active, Problem("Inactive"));
        probe()
    })();
    report.record(id, Required, remedy, result, detail.as_deref());
}

fn services(report: &mut Report) {
    service(
        report,
        "service.gateway",
        "pioneer-gateway.service",
        "Inspect pioneer-gateway and its journal.",
        || Ok("running".into()),
    );
    service(
        report,
        "service.postgres",
        "pioneer-postgres.service",
        "Check pioneer-postgres and its listener on 127.0.0.1:5432.",
        || {
            output(
                "/usr/pgsql-19/bin/pg_isready",
                &[
                    "-h",
                    "127.0.0.1",
                    "-p",
                    "5432",
                    "-U",
                    "pioneer",
                    "-d",
                    "pioneer",
                    "-t",
                    "2",
                ],
            )?;
            Ok("accepting connections".into())
        },
    );
    service(
        report,
        "service.kividb",
        "pioneer-kividb.service",
        "Inspect pioneer-kividb and its authentication requirement.",
        || {
            expect_reply(6379, b"*2\r\n$3\r\nGET\r\n$5\r\nprobe\r\n", b"-NOAUTH")?;
            Ok("authentication required".into())
        },
    );
    service(
        report,
        "service.livekit",
        "pioneer-livekit.service",
        "Check pioneer-livekit and its loopback HTTP endpoint.",
        || {
            expect_reply(
                7880,
                b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
                b"HTTP/1.1 200",
            )?;
            Ok("HTTP ready".into())
        },
    );
}

fn inventory(report: &mut Report) {
    const TOOLS: &str = include_str!("../agent-tools.txt");
    report.probe(
        "system.image",
        Required,
        "Check the installed OS version and capabilities manifest.",
        || {
            let version = fs::read_to_string("/usr/lib/pioneer-os-version")?;
            let version = version.trim();
            ensure!(
                !version.is_empty()
                    && version.len() <= 64
                    && version
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b)),
                Problem("Invalid version")
            );
            let manifest: Value =
                serde_json::from_slice(&fs::read("/usr/share/pioneer-os/capabilities.json")?)?;
            ensure!(
                manifest["schema_version"] == 1
                    && manifest["scope"] == "host_image"
                    && manifest["system"]["version"] == version,
                Problem("Inventory mismatch")
            );
            for name in TOOLS.split_whitespace() {
                ensure!(
                    manifest["tools"][name]["version"].is_string(),
                    Problem("Missing tool version")
                );
            }
            Ok(format!("PioneerOS {version}"))
        },
    );
    let mut count = 0;
    for name in TOOLS.split_whitespace() {
        let path = Path::new("/usr/bin").join(name);
        if !path.is_file() || access(path.as_path(), AccessFlags::X_OK).is_err() {
            report.probe(
                name,
                Required,
                "Restore the missing executable from the OS image.",
                || anyhow::bail!(Problem("Executable missing or inaccessible")),
            );
        } else {
            count += 1;
        }
    }
    report.probe(
        "tools.available",
        Required,
        "Check the individual missing tool entries.",
        || {
            ensure!(
                count == TOOLS.split_whitespace().count(),
                Problem("Missing tools")
            );
            Ok(format!("{count} commands executable"))
        },
    );
}

pub fn check(report: &mut Report) {
    inventory(report);
    report.probe(
        "system.boot",
        Advisory,
        "Review systemctl --failed for failed units.",
        || {
            ensure!(
                output("systemctl", &["is-system-running"])? == "running",
                Problem("Not running")
            );
            Ok("running".into())
        },
    );
    for unit in [
        "pioneer-grow-storage.service",
        "pioneer-storage.service",
        "pioneer-storage-refresh.timer",
        "pioneer-platform-check.service",
        "pioneer-provision.service",
    ] {
        report.probe(
            unit,
            Required,
            "Inspect this unit in the current boot journal.",
            || active(unit),
        );
    }
    resources(report);
    storage(report);
    network(report);
    services(report);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_state_reports_restarts_without_treating_them_as_failures() {
        let data = "Result=success\nDescription=private text\nExecMainStatus=0\nNRestarts=42\nSubState=running\nActiveState=active";
        let (active, detail) = service_state(data).unwrap();
        assert!(active);
        assert_eq!(
            detail,
            "ActiveState=active SubState=running NRestarts=42 Result=success ExecMainStatus=0"
        );
        assert!(service_state(&data.replace("42", "private")).is_err());
        assert!(service_state(&data.replace("running", "private text")).is_err());
        assert!(service_state(&data.replace("Result=", "Missing=")).is_err());
    }

    #[test]
    fn restart_diagnostics_survive_a_failed_check() {
        let data = "ActiveState=activating\nSubState=auto-restart\nNRestarts=2\nResult=exit-code\nExecMainStatus=23";
        let (active, detail) = service_state(data).unwrap();
        assert!(!active);
        let mut report = Report::new(false);
        report.record(
            "service.gateway",
            Required,
            "inspect",
            Err(anyhow::anyhow!("private message")),
            Some(&detail),
        );
        assert_eq!(report.exit_code(), 2);
        let json = serde_json::to_value(report).unwrap();
        assert_eq!(
            json["checks"][0]["detail"],
            "Check failed | ActiveState=activating SubState=auto-restart NRestarts=2 Result=exit-code ExecMainStatus=23"
        );
    }

    #[test]
    fn checks_live_enforcement_not_only_accounting() {
        assert!(enforced("rw,prjquota,attr2"));
        assert!(enforced("rw,pquota"));
        assert!(!enforced("rw,pqnoenforce"));
        assert!(!enforced("rw,noquota"));
        assert!(!enforced("rw,uquota"));
    }
}
