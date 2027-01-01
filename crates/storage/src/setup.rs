//! Run once per boot before the Gateway and before unprivileged workloads.
use crate::{HOME, STATE, directory, roots, xfs};
use anyhow::{Context, Result, ensure};
use nix::unistd::User;
use std::{
    fs::{self, File, Permissions},
    io::{self, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::Command,
};

const OLD_HOME: &str = "/var/lib/pioneer-agents";
const OLD_WORK: &str = "/var/lib/pioneer-workspaces";

fn migrate(old: &Path, new: &Path, uid: u32) -> Result<()> {
    if !old.try_exists()? {
        return Ok(());
    }
    let old_dir = directory(old)?;
    ensure!(
        old_dir.metadata()?.uid() == uid,
        "unexpected legacy directory owner"
    );
    if new.try_exists()? {
        let destination = directory(new)?;
        ensure!(
            destination.metadata()?.uid() == uid,
            "unexpected new directory owner"
        );
        // tmpfiles may have created an empty destination. rename(2) refuses
        // to overwrite a populated directory, even if it changes after this check.
        ensure!(
            fs::read_dir(new)?.next().is_none(),
            "both {} and {} exist, refusing to merge",
            old.display(),
            new.display()
        );
    }
    fs::rename(old, new)?;
    Ok(())
}

fn account() -> Result<User> {
    User::from_name("pioneer")?.context("pioneer account missing")
}

fn migrate_account(user: &User) -> Result<()> {
    let uid = user.uid.as_raw();
    ensure!(
        user.dir == Path::new(OLD_HOME) || user.dir == Path::new(HOME),
        "unexpected pioneer home"
    );
    migrate(Path::new(OLD_HOME), Path::new(HOME), uid)?;
    migrate(Path::new(OLD_WORK), Path::new(os_core::WORKDIR), uid)?;
    // sysusers does not change the home field of an existing account.
    if user.dir == Path::new(OLD_HOME) {
        ensure!(
            Command::new("/usr/sbin/usermod")
                .args(["--home", HOME, "pioneer"])
                .status()?
                .success(),
            "cannot migrate pioneer home"
        );
        ensure!(account()?.dir == Path::new(HOME), "pioneer home unchanged");
    }
    Ok(())
}

fn fd_path(file: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

// Anchor traversal to open descriptors. Never follow links into Gateway state,
// open device nodes, or cross filesystems. The live refresh never walks trees.
fn assign_tree(dir: &File, device: u64) -> Result<()> {
    ensure!(
        dir.metadata()?.dev() == device,
        "nested filesystem in quota tree"
    );
    // Mark a legacy directory only after the complete subtree is assigned.
    // An interrupted migration resumes on boot. Inherited subtrees require
    // no recurring scan of every dependency, artifact, or VM layer.
    if xfs::inherits(dir)? {
        return Ok(());
    }
    for entry in fs::read_dir(fd_path(dir))? {
        let path = entry?.path();
        let handle = File::options()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
            .open(&path)?;
        let meta = handle.metadata()?;
        ensure!(meta.dev() == device, "unexpected filesystem in quota tree");
        if meta.is_dir() {
            assign_tree(&File::open(fd_path(&handle))?, device)?;
        } else if meta.is_file() {
            xfs::assign(&File::open(fd_path(&handle))?, false)?;
        }
    }
    xfs::assign(dir, true)
}

fn anchor(device: u64) -> Result<()> {
    let block = nix::sys::statvfs::statvfs("/var")?.fragment_size();
    ensure!((512..=65536).contains(&block), "unsupported block size");
    let mut file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open("/var/lib/.pioneer-quota-anchor")?;
    let meta = file.metadata()?;
    ensure!(
        meta.dev() == device
            && meta.uid() == 0
            && meta.is_file()
            && meta.nlink() == 1
            && meta.mode() & 0o077 == 0,
        "invalid quota anchor"
    );
    if meta.len() == 0 {
        file.write_all(&vec![0; block as usize])?;
        file.sync_all()?;
    }
    ensure!(
        file.metadata()?.len() == block && file.metadata()?.blocks() * 512 >= block,
        "invalid anchor allocation"
    );
    xfs::assign(&file, false)
}

pub fn initialize() -> Result<()> {
    let mount = directory("/var")?;
    xfs::enforced(&mount)?;
    let device = mount.metadata()?.dev();
    let user = account()?;
    migrate_account(&user)?;
    let state = directory(STATE)?;
    ensure!(
        state.metadata()?.dev() == device && state.metadata()?.uid() == user.uid.as_raw(),
        "unexpected Gateway state directory"
    );
    anchor(device)?;
    for path in roots() {
        let root = Path::new(&path);
        let target = if let Ok(name) = root.strip_prefix(STATE) {
            fd_path(&state).join(name)
        } else {
            root.to_owned()
        };
        let created = match fs::create_dir(&target) {
            Ok(()) => true,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
            Err(e) => return Err(e.into()),
        };
        let dir = directory(&target)?;
        if created {
            nix::unistd::fchown(&dir, Some(user.uid), Some(user.gid))?;
            dir.set_permissions(Permissions::from_mode(0o700))?;
        }
        ensure!(
            dir.metadata()?.uid() == user.uid.as_raw(),
            "wrong owner for {path}"
        );
        assign_tree(&dir, device).with_context(|| format!("configure {path}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn migration_keeps_both_trees_on_conflict_and_is_repeatable() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("old");
        let new = tmp.path().join("new");
        let uid = nix::unistd::getuid().as_raw();
        for dir in [&old, &new] {
            fs::create_dir(dir).unwrap();
            fs::write(dir.join("keep"), b"data").unwrap();
        }
        assert!(migrate(&old, &new, uid).is_err());
        assert!(old.join("keep").exists() && new.join("keep").exists());
        fs::remove_file(new.join("keep")).unwrap();
        migrate(&old, &new, uid).unwrap();
        migrate(&old, &new, uid).unwrap();
        assert_eq!(fs::read(new.join("keep")).unwrap(), b"data");
    }
}
