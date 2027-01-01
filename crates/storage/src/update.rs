//! Hold real, unlinked blocks outside the agent quota while bootc checks
//! space and stages the image. No persistent reservation or cleanup task.
use crate::{RESERVE, refresh};
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io,
    os::fd::AsRawFd,
    process::{Command, ExitCode},
};

fn is_capacity(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
    )
}

fn hold_reserve() -> Result<Option<File>> {
    let status = refresh()?;
    if status.free_bytes <= RESERVE {
        return Ok(None);
    }
    let file = match tempfile::tempfile_in("/var/lib") {
        Ok(file) => file,
        Err(error) if is_capacity(&error) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    // SAFETY: fallocate takes scalar arguments on a live writable file.
    if unsafe { libc::fallocate(file.as_raw_fd(), 0, 0, RESERVE as libc::off_t) } != 0 {
        let err = io::Error::last_os_error();
        if is_capacity(&err) {
            return Ok(None);
        }
        return Err(err.into());
    }
    Ok(Some(file))
}

fn deferred() -> ExitCode {
    eprintln!("PioneerOS update deferred to preserve 5 GiB for system services");
    ExitCode::from(75)
}

pub fn upgrade(apply: bool) -> Result<ExitCode> {
    let _lock = crate::lock("upgrade.lock")?;
    let Some(guard) = hold_reserve()? else {
        return Ok(deferred());
    };
    // Recalculate before bootc starts, then again as soon as the reservation
    // is released. The normal timer keeps running during a long download.
    refresh()?;
    let mut command = Command::new("/usr/bin/bootc");
    command.env("LC_ALL", "C").args(["upgrade", "--quiet"]);
    if apply {
        command.arg("--apply");
    }
    let result = command.output();
    drop(guard);
    refresh()?;
    let output = result.context("start bootc upgrade")?;
    let error = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() && space_failure(&error) {
        return Ok(deferred());
    }
    ensure!(
        output.status.success(),
        "bootc upgrade failed ({}): {error}",
        output.status
    );
    Ok(ExitCode::SUCCESS)
}

fn space_failure(error: &str) -> bool {
    [
        "Insufficient free space",
        "No space left on device",
        "Disk quota exceeded",
    ]
    .iter()
    .any(|s| error.contains(*s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_space_failures_are_deferred() {
        assert!(space_failure("Insufficient free space for image"));
        assert!(space_failure("pull: No space left on device"));
        assert!(is_capacity(&io::Error::from_raw_os_error(libc::ENOSPC)));
        assert!(is_capacity(&io::Error::from_raw_os_error(libc::EDQUOT)));
        assert!(!is_capacity(&io::Error::from_raw_os_error(libc::EIO)));
        assert!(!space_failure("registry authentication failed"));
    }
}
