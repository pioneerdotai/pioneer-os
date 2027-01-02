//! Linux platform probes shared by the boot gate and the on-demand doctor.
use anyhow::{Context, Result, ensure};
use nix::unistd::{AccessFlags, access};
use serde_json::Value;
use std::{
    fs::{self, File},
    io,
    net::{Ipv4Addr, TcpStream},
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

pub const MSB: &str = "/usr/libexec/pioneer/msb/msb";
pub const MSB_CONFIG: &str = "/usr/libexec/pioneer/msb/gateway.json";
pub const WORKDIR: &str = "/var/lib/pioneer-workdir";

pub fn selinux() -> Result<()> {
    ensure!(
        fs::read_to_string("/sys/fs/selinux/enforce")?.trim() == "1",
        "SELinux must be enforcing"
    );
    Ok(())
}

pub const REQUIRED_CONTROLLERS: [&str; 4] = ["cpu", "memory", "io", "pids"];
pub fn controllers() -> Result<String> {
    fs::read_to_string("/sys/fs/cgroup/cgroup.controllers").context("cgroup v2 required")
}

pub fn landlock_abi() -> Result<i64> {
    // LANDLOCK_CREATE_RULESET_VERSION queries the ABI without installing a policy.
    // SAFETY: Linux takes a null attribute pointer and zero size for this flag.
    let abi = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<u8>(),
            0usize,
            1u32,
        )
    };
    if abi < 0 {
        return Err(io::Error::last_os_error().into());
    }
    ensure!(abi > 0, "Landlock unavailable");
    Ok(abi)
}

pub fn microsandbox() -> Result<()> {
    let config: Value = serde_json::from_slice(&fs::read(MSB_CONFIG)?)?;
    let paths = &config["paths"];
    ensure!(
        paths.as_object().is_some_and(|map| map.len() == 3),
        "unexpected Microsandbox component list"
    );
    for (name, filename) in [
        ("msb", "msb"),
        ("agentd", "agentd"),
        ("libkrunfw", "libkrunfw.so"),
    ] {
        let path = Path::new("/usr/libexec/pioneer/msb").join(filename);
        ensure!(
            paths[name].as_str() == path.to_str(),
            "unexpected Microsandbox path for {name}"
        );
        let meta = fs::metadata(&path)?;
        ensure!(meta.is_file(), "invalid Microsandbox file {name}");
        let mode = if name == "libkrunfw" {
            AccessFlags::R_OK
        } else {
            AccessFlags::X_OK
        };
        access(path.as_path(), mode).with_context(|| format!("unavailable Microsandbox {name}"))?;
    }
    ensure!(
        Command::new("/usr/bin/timeout")
            .args(["-k", "1", "5", MSB, "--version"])
            .env_clear()
            .env("PATH", "/usr/bin")
            .env("HOME", "/var/lib/pioneer-home")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?
            .success(),
        "Microsandbox version probe failed"
    );
    Ok(())
}

pub fn kvm(create_vm: bool) -> Result<()> {
    const KVM_GET_API_VERSION: libc::c_ulong = 0xae00;
    const KVM_CREATE_VM: libc::c_ulong = 0xae01;
    let kvm = File::options().read(true).write(true).open("/dev/kvm")?;
    // SAFETY: both requests take a scalar zero on the open KVM device.
    let api = unsafe { libc::ioctl(kvm.as_raw_fd(), KVM_GET_API_VERSION, 0) };
    ensure!(api == 12, "unexpected KVM API version {api}");
    if create_vm {
        let fd = unsafe { libc::ioctl(kvm.as_raw_fd(), KVM_CREATE_VM, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error().into());
        }
        // SAFETY: a successful KVM_CREATE_VM returns a fresh, owned descriptor.
        drop(unsafe { OwnedFd::from_raw_fd(fd) });
    }
    Ok(())
}

pub fn connect(port: u16, timeout: Duration) -> io::Result<TcpStream> {
    TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), timeout)
}
