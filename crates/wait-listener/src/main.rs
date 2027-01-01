use anyhow::{Context, Result, ensure};
use std::{
    env, thread,
    time::{Duration, Instant},
};

fn main() -> Result<()> {
    let port: u16 = env::args().nth(1).context("expected TCP port")?.parse()?;
    ensure!(port != 0, "invalid TCP port");
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if os_core::connect(port, Duration::from_secs(1)).is_ok() {
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "timed out waiting for 127.0.0.1:{port}"
        );
        thread::sleep(Duration::from_millis(100));
    }
}
