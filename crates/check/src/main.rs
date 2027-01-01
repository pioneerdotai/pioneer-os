use anyhow::{Context, Result};
use std::{thread, time::Duration};

fn main() -> Result<()> {
    os_core::selinux()?;
    os_core::controllers()?;
    os_core::microsandbox()?;
    // udev may still be assigning /dev/kvm to the kvm group.
    for attempt in 1..=30 {
        match os_core::kvm(true) {
            Ok(()) => break,
            Err(e) if attempt < 30 && e.is::<std::io::Error>() => {
                thread::sleep(Duration::from_secs(1))
            }
            Err(e) => return Err(e).context("cannot create KVM VM as pioneer"),
        }
    }
    println!("PioneerOS platform ready");
    Ok(())
}
