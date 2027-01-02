use crate::{
    output,
    report::{Problem, Report, Severity::Advisory},
};
use anyhow::{Context, Result, ensure};
use nix::sys::inotify::{AddWatchFlags, InitFlags, Inotify};
use std::{fs, path::Path};

const SERVICE: &str = "/sys/fs/cgroup/system.slice/pioneer-gateway.service";

// The standalone Doctor can run before Gateway is installed. Never report
// the diagnostic process's inherited limits as the running service's limits.
fn process_limits() -> Result<(&'static str, String)> {
    if Path::new(SERVICE).try_exists()? {
        let pid: u32 = output(
            "systemctl",
            &[
                "show",
                "pioneer-gateway.service",
                "-p",
                "MainPID",
                "--value",
            ],
        )?
        .parse()?;
        if pid != 0 {
            return Ok((
                "Gateway",
                fs::read_to_string(format!("/proc/{pid}/limits"))?,
            ));
        }
    }
    Ok(("Doctor", fs::read_to_string("/proc/self/limits")?))
}

fn limits(data: &str, key: &str) -> Result<(u64, u64)> {
    let mut values = data
        .lines()
        .find_map(|line| line.strip_prefix(key))
        .context("missing process limit")?
        .split_whitespace();
    let mut next = || -> Result<u64> {
        match values.next() {
            Some("unlimited") => Ok(u64::MAX),
            Some(value) => Ok(value.parse()?),
            None => anyhow::bail!("missing limit value"),
        }
    };
    Ok((next()?, next()?))
}

fn display(value: u64) -> String {
    if value == u64::MAX {
        "unlimited".into()
    } else {
        value.to_string()
    }
}

fn open_files(scope: &str, data: &str) -> Result<String> {
    let (soft, hard) = limits(data, "Max open files")?;
    ensure!(
        scope != "Gateway" || soft >= 65536,
        Problem("Gateway soft open file limit below 65536")
    );
    ensure!(soft > 0, Problem("Zero open file limit"));
    Ok(format!(
        "{scope} open files soft {}, hard {}",
        display(soft),
        display(hard)
    ))
}

fn inotify() -> Result<String> {
    let read = |name: &str| -> Result<u64> {
        Ok(
            fs::read_to_string(Path::new("/proc/sys/fs/inotify").join(name))?
                .trim()
                .parse()?,
        )
    };
    let watches = read("max_user_watches")?;
    let instances = read("max_user_instances")?;
    let queue = read("max_queued_events")?;
    ensure!(
        watches >= 65536,
        Problem("Inotify user watch limit below 65536")
    );
    ensure!(
        instances >= 2,
        Problem("Fewer than two inotify instances allowed per user")
    );
    ensure!(queue > 0, Problem("Inotify queue disabled"));
    // Verify the two operations separately. EMFILE on init is ambiguous.
    let probe = Inotify::init(InitFlags::IN_CLOEXEC)
        .map_err(|_| anyhow::anyhow!(Problem("Cannot create inotify instance")))?;
    probe
        .add_watch("/sys/fs/cgroup", AddWatchFlags::IN_MODIFY)
        .map_err(|_| anyhow::anyhow!(Problem("Cannot register inotify watch on cgroup v2")))?;
    Ok(format!(
        "Per user {instances} instances, {watches} watches, queue {queue} per instance"
    ))
}

fn processes(scope: &str, data: &str) -> Result<String> {
    let (soft, hard) = limits(data, "Max processes")?;
    ensure!(soft > 0, Problem("Zero process limit"));
    let mut detail = format!(
        "{scope} NPROC soft {}, hard {} (per real UID)",
        display(soft),
        display(hard)
    );
    for (name, dir) in [
        (
            "system.slice",
            Path::new(SERVICE).parent().unwrap().to_owned(),
        ),
        ("Gateway", Path::new(SERVICE).to_owned()),
        ("work", Path::new(SERVICE).join("work")),
    ] {
        if !dir.join("pids.max").try_exists()? {
            continue;
        }
        let current = fs::read_to_string(dir.join("pids.current"))?
            .trim()
            .parse::<u64>()?;
        let max = fs::read_to_string(dir.join("pids.max"))?;
        let max = max.trim();
        ensure!(
            max == "max" || current < max.parse::<u64>()?,
            Problem("Task limit reached in Gateway cgroup hierarchy")
        );
        detail.push_str(&format!(", {name} tasks {current}/{max}"));
    }
    Ok(detail)
}

pub(super) fn check(report: &mut Report) {
    let sample = process_limits();
    let snapshot = || {
        sample
            .as_ref()
            .map_err(|_| anyhow::anyhow!(Problem("Cannot read process limits")))
    };
    report.probe(
        "resources.open_files",
        Advisory,
        "Check /proc/<pid>/limits and LimitNOFILE in pioneer-gateway.service.",
        || {
            let (scope, data) = snapshot()?;
            open_files(scope, data)
        },
    );
    report.probe(
        "resources.inotify",
        Advisory,
        "Inspect fs.inotify limits, open descriptors and the platform check journal. Release unused watches.",
        inotify,
    );
    report.probe(
        "resources.processes",
        Advisory,
        "Check LimitNPROC and pids.current against pids.max in the Gateway hierarchy. Stop unused work.",
        || {
            let (scope, data) = snapshot()?;
            processes(scope, data)
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguish_standalone_from_gateway() {
        let data =
            "Max open files     1024  524288 files\nMax processes  15122 unlimited processes";
        assert!(open_files("Doctor", data).is_ok());
        assert!(open_files("Gateway", data).is_err());
        assert!(open_files("Gateway", "Max open files 65536 524288 files").is_ok());
        assert_eq!(limits(data, "Max processes").unwrap(), (15122, u64::MAX));
        assert!(limits("Max processes broken", "Max processes").is_err());
        assert!(
            open_files("Gateway", "Max open files unlimited unlimited")
                .unwrap()
                .contains("hard unlimited")
        );
    }
}
