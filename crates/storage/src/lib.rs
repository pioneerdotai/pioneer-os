//! Shared storage policy and the read-only interface used by Doctor.
mod setup;
mod update;
mod xfs;

use anyhow::{Context, Result, ensure};
use nix::{
    fcntl::{Flock, FlockArg},
    sys::statvfs::statvfs,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, Permissions},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
    time::Duration,
};

pub use setup::initialize;
pub use update::upgrade;

pub const HOME: &str = "/var/lib/pioneer-home";
const STATE: &str = "/var/lib/pioneer";
pub const RESERVE: u64 = 5 * 1024 * 1024 * 1024;
const RUN: &str = "/run/pioneer-storage";
const STATUS: &str = "/run/pioneer-storage/status.json";
const WARNING: u64 = 80;
const CRITICAL: u64 = 95;
const SHARED: &[&str] = &[
    "apps",
    "apps-runtime",
    "app-executions",
    "app-render",
    "plugins",
    "artifacts",
    "models",
    "downloads",
    "package-delivery",
    "skills",
    "cli-runtime",
    "cache",
    "html-preview",
    "previews",
];
// These hold Gateway control state, service recovery records, or diagnostics.
// New top-level directories require explicit classification.
const PRIVATE: &[&str] = &[
    "app-services",
    "diagnostics",
    "mcp-oauth-locks",
    "memory",
    "orchestration",
    "pioneer-avatars",
    "postgres",
    "providers",
    "remote-access",
];

fn roots() -> Vec<String> {
    [HOME.to_owned(), os_core::WORKDIR.to_owned()]
        .into_iter()
        .chain(SHARED.iter().map(|name| format!("{STATE}/{name}")))
        .collect()
}

pub fn policy() -> serde_json::Value {
    serde_json::json!({
        "project_id": xfs::ID, "reserve_bytes": RESERVE, "directories": roots(),
        "warning_percent": WARNING, "critical_percent": CRITICAL,
        "status": STATUS, "gateway_tmpfs_percent": 10
    })
}

fn directory(path: impl AsRef<Path>) -> Result<File> {
    Ok(File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)?)
}

fn unclassified(root: &Path) -> Result<usize> {
    let mut count = 0;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() || kind.is_symlink() {
            let name = entry.file_name();
            if !name
                .to_str()
                .is_some_and(|n| PRIVATE.contains(&n) || SHARED.contains(&n))
            {
                count += 1;
            }
        }
    }
    Ok(count)
}

fn lock(name: &str) -> Result<Flock<File>> {
    let file = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o600)
        .open(Path::new(RUN).join(name))?;
    Flock::lock(file, FlockArg::LockExclusive).map_err(|(_, err)| err.into())
}

fn uptime() -> Result<u64> {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: ts points to a writable timespec.
    if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32).as_secs())
}

#[derive(Serialize, Deserialize)]
pub struct Snapshot {
    pub project_id: u32,
    pub reserve_bytes: u64,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub limit_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub level: String,
    pub unclassified_directories: usize,
    pub directories: Vec<String>,
    pub sampled_at_boot_seconds: u64,
}

fn coverage(mount: &File) -> Result<Vec<String>> {
    let device = mount.metadata()?.dev();
    let state = directory(STATE)?.metadata()?;
    ensure!(state.dev() == device, "unexpected Gateway filesystem");
    let paths = roots();
    for path in &paths {
        let file = directory(path).with_context(|| format!("missing quota root {path}"))?;
        let meta = file.metadata()?;
        ensure!(
            meta.dev() == device && meta.uid() == state.uid() && xfs::inherits(&file)?,
            "invalid quota root {path}"
        );
    }
    Ok(paths)
}

fn capacity(used: u64, free: u64, block: u64) -> u64 {
    // Reclaiming application data increases free space by the same amount.
    // System growth decreases the budget, even below current project usage.
    used.saturating_add(free).saturating_sub(RESERVE) / block * block
}

fn level(used: u64, limit: u64) -> &'static str {
    if used >= limit {
        "full"
    } else if u128::from(used) * 100 >= u128::from(limit) * u128::from(CRITICAL) {
        "critical"
    } else if u128::from(used) * 100 >= u128::from(limit) * u128::from(WARNING) {
        "warning"
    } else {
        "ok"
    }
}

// XFS treats a zero hard limit as unlimited. One block always belongs to
// the root-owned anchor. Exclude it from every user-visible calculation.
pub fn refresh() -> Result<Snapshot> {
    let _lock = lock("refresh.lock")?;
    let mount = directory("/var")?;
    xfs::enforced(&mount)?;
    let directories = coverage(&mount)?;
    // Do not count a concurrent application allocation both as project usage
    // and as free disk space. A conservative sample heals on the next tick.
    let (before, _) = xfs::usage(&mount)?;
    let stat = statvfs("/var")?;
    let block = stat.fragment_size();
    ensure!(block >= 512, "invalid XFS block size");
    let (charged, previous) = xfs::usage(&mount)?;
    let used = charged
        .min(before)
        .checked_sub(block)
        .context("missing quota anchor")?;
    let free = stat
        .blocks_available()
        .min(statvfs("/var")?.blocks_available())
        .saturating_mul(block);
    let target = capacity(used, free, block)
        .checked_add(block)
        .context("limit overflow")?;
    if previous != target {
        xfs::limit(&mount, target)?;
    }
    let (charged, actual) = xfs::usage(&mount)?;
    ensure!(
        actual == target,
        "XFS did not retain the requested hard limit"
    );
    let used = charged.checked_sub(block).context("missing quota anchor")?;
    let limit = actual - block;
    let available = limit.saturating_sub(used).min(free.saturating_sub(RESERVE));
    let status = Snapshot {
        project_id: xfs::ID,
        reserve_bytes: RESERVE,
        total_bytes: stat.blocks().saturating_mul(block),
        free_bytes: free,
        limit_bytes: limit,
        used_bytes: used,
        available_bytes: available,
        level: level(used, used.saturating_add(available)).into(),
        unclassified_directories: unclassified(Path::new(STATE))?,
        directories,
        sampled_at_boot_seconds: uptime()?,
    };
    let mut tmp = tempfile::NamedTempFile::new_in(RUN)?;
    serde_json::to_writer(&mut tmp, &status)?;
    tmp.as_file()
        .set_permissions(Permissions::from_mode(0o644))?;
    tmp.persist(STATUS)?;
    Ok(status)
}

/// Doctor runs without CAP_SYS_ADMIN. Only accept fresh, root-owned samples
/// from this boot and recheck inheritance on every directory as pioneer.
pub fn inspect() -> Result<Snapshot> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(STATUS)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.uid() == 0 && meta.mode() & 0o022 == 0 && meta.len() < 16384,
        "unsafe quota status"
    );
    let mut snapshot: Snapshot = serde_json::from_reader(file)?;
    ensure!(
        uptime()?
            .checked_sub(snapshot.sampled_at_boot_seconds)
            .is_some_and(|age| age <= 90),
        "stale quota status"
    );
    ensure!(
        snapshot.project_id == xfs::ID
            && snapshot.reserve_bytes == RESERVE
            && snapshot.directories == coverage(&directory("/var")?)?,
        "quota policy mismatch"
    );
    snapshot.unclassified_directories = unclassified(Path::new(STATE))?;
    let stat = statvfs("/var")?;
    snapshot.free_bytes = stat.blocks_available().saturating_mul(stat.fragment_size());
    // XFS reports project limits on a PROJINHERIT directory to unprivileged
    // callers. Catch a disabled or replaced limit between timer samples.
    let project = statvfs(os_core::WORKDIR)?;
    let block = project.fragment_size();
    ensure!(
        project.blocks().saturating_mul(block) == snapshot.limit_bytes.saturating_add(block),
        "live project limit differs from the last host sample"
    );
    let remaining = project.blocks_free().saturating_mul(block);
    if remaining > 0 {
        snapshot.used_bytes = snapshot.limit_bytes.saturating_sub(remaining);
    } else {
        snapshot.used_bytes = snapshot.used_bytes.max(snapshot.limit_bytes);
    }
    snapshot.available_bytes = remaining.min(snapshot.free_bytes.saturating_sub(RESERVE));
    snapshot.level = level(
        snapshot.used_bytes,
        snapshot.used_bytes.saturating_add(snapshot.available_bytes),
    )
    .into();
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    const G: u64 = 1 << 30;
    #[test]
    fn storage_budget_tracks_other_writers_and_growth() {
        for (used, free, limit) in [
            (0, 4, 0),
            (0, 5, 0),
            (0, 10, 5),
            (2, 8, 5),
            (5, 5, 5),
            (5, 3, 3),
            (2, 18, 15),
        ] {
            assert_eq!(capacity(used * G, free * G, 4096), limit * G);
        }
        assert_eq!(capacity(0, RESERVE + 4095, 4096), 0);
    }
    #[test]
    fn thresholds_are_inclusive() {
        for (used, expected) in [
            (79, "ok"),
            (80, "warning"),
            (94, "warning"),
            (95, "critical"),
            (100, "full"),
            (101, "full"),
        ] {
            assert_eq!(level(used, 100), expected);
        }
        assert_eq!(level(0, 0), "full");
    }
    #[test]
    fn unexpected_gateway_storage_requires_review() {
        let tmp = tempfile::tempdir().unwrap();
        for dir in SHARED.iter().chain(PRIVATE) {
            fs::create_dir(tmp.path().join(dir)).unwrap();
        }
        assert_eq!(unclassified(tmp.path()).unwrap(), 0);
        fs::create_dir(tmp.path().join("future-store")).unwrap();
        assert_eq!(unclassified(tmp.path()).unwrap(), 1);
    }
}
