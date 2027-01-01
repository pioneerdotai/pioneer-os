//! Linux XFS UAPI. Use a mount fd so device names and bind mounts do not
//! influence the target. Q_X* block counts are always in 512-byte units.
use anyhow::{Context, Result, ensure};
use linux_raw_sys::{
    general::{FS_XFLAG_PROJINHERIT, fsxattr},
    ioctl::{FS_IOC_FSGETXATTR, FS_IOC_FSSETXATTR},
};
use std::{fs::File, io, os::fd::AsRawFd};

pub const ID: u32 = 41001;
const PRJQUOTA: u32 = 2;
const BASIC: u64 = 512;

// linux/dqblk_xfs.h, fs_disk_quota_t v1. Unused timers, warnings,
// and realtime counters after d_icount remain zero on SET.
#[repr(C)]
#[derive(Default)]
struct DiskQuota {
    version: i8,
    flags: i8,
    fields: u16,
    id: u32,
    hard: u64,
    soft: u64,
    inode_hard: u64,
    inode_soft: u64,
    blocks: u64,
    inodes: u64,
    tail: [u64; 7],
}
const _: () = assert!(size_of::<DiskQuota>() == 112);

#[repr(C)]
struct StatV {
    version: i8,
    pad: u8,
    flags: u16,
    count: u32,
    tail: [u64; 19],
}
const _: () = assert!(size_of::<StatV>() == 160);

fn checked(result: libc::c_long) -> io::Result<()> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

// SAFETY: the caller supplies the v1 structure corresponding to the command.
unsafe fn control<T>(mount: &File, op: u32, id: u32, data: &mut T) -> io::Result<()> {
    let command = ((('X' as u32) << 8 | op) << 8) | PRJQUOTA;
    checked(unsafe {
        libc::syscall(
            libc::SYS_quotactl_fd,
            mount.as_raw_fd(),
            command,
            id,
            data as *mut T,
        )
    })
}

pub fn enforced(mount: &File) -> Result<()> {
    let mut state = StatV {
        version: 1,
        pad: 0,
        flags: 0,
        count: 0,
        tail: [0; 19],
    };
    // SAFETY: Q_XGETQSTATV writes a v1 fs_quota_statv.
    unsafe { control(mount, 8, 0, &mut state) }.context("read XFS quota status")?;
    ensure!(
        state.flags & 0x30 == 0x30,
        "XFS project accounting and enforcement required"
    );
    Ok(())
}

pub fn usage(mount: &File) -> Result<(u64, u64)> {
    let mut quota = DiskQuota::default();
    // SAFETY: Q_XGETQUOTA writes a v1 fs_disk_quota.
    unsafe { control(mount, 3, ID, &mut quota) }.context("read Pioneer project quota")?;
    ensure!(
        quota.id == ID && quota.version == 1,
        "unexpected project quota"
    );
    Ok((
        quota.blocks.checked_mul(BASIC).context("invalid usage")?,
        quota.hard.checked_mul(BASIC).context("invalid limit")?,
    ))
}

pub fn limit(mount: &File, bytes: u64) -> Result<()> {
    ensure!(bytes >= BASIC && bytes % BASIC == 0, "invalid hard limit");
    let mut quota = DiskQuota {
        version: 1,
        flags: 2,
        id: ID,
        fields: (1 << 2) | (1 << 3), // FS_DQ_BSOFT | FS_DQ_BHARD
        hard: bytes / BASIC,
        ..Default::default()
    };
    // SAFETY: Q_XSETQLIM reads only the fields selected above.
    unsafe { control(mount, 4, ID, &mut quota) }.context("set Pioneer project quota")
}

fn attributes(file: &File) -> io::Result<fsxattr> {
    // SAFETY: fsxattr is an integer-only UAPI struct, initialized before use.
    let mut attr: fsxattr = unsafe { std::mem::zeroed() };
    checked(unsafe { libc::ioctl(file.as_raw_fd(), FS_IOC_FSGETXATTR as _, &mut attr) } as _)?;
    Ok(attr)
}

pub fn inherits(file: &File) -> Result<bool> {
    let attr = attributes(file)?;
    Ok(attr.fsx_projid == ID && attr.fsx_xflags & FS_XFLAG_PROJINHERIT != 0)
}

pub fn assign(file: &File, directory: bool) -> Result<()> {
    let mut attr = attributes(file)?;
    ensure!(
        matches!(attr.fsx_projid, 0 | ID),
        "refusing to replace another XFS project"
    );
    if attr.fsx_projid == ID && (!directory || attr.fsx_xflags & FS_XFLAG_PROJINHERIT != 0) {
        return Ok(());
    }
    attr.fsx_projid = ID;
    if directory {
        attr.fsx_xflags |= FS_XFLAG_PROJINHERIT;
    }
    // SAFETY: pass back the attributes read from this same open inode.
    checked(unsafe { libc::ioctl(file.as_raw_fd(), FS_IOC_FSSETXATTR as _, &attr) } as _)?;
    let saved = attributes(file)?;
    ensure!(
        saved.fsx_projid == ID && (!directory || saved.fsx_xflags & FS_XFLAG_PROJINHERIT != 0),
        "project assignment failed"
    );
    Ok(())
}
