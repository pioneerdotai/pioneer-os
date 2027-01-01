use anyhow::{Result, ensure};
use std::{env, process::ExitCode};

fn main() -> Result<ExitCode> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args == ["policy"] {
        println!("{}", storage::policy());
        return Ok(ExitCode::SUCCESS);
    }
    ensure!(nix::unistd::geteuid().is_root(), "requires root");
    match args.first().map(String::as_str) {
        Some("init") if args.len() == 1 => storage::initialize()?,
        Some("refresh") if args.len() == 1 => (),
        Some("upgrade") if args.len() == 1 || args == ["upgrade", "--apply"] => {
            return storage::upgrade(args.len() == 2);
        }
        _ => anyhow::bail!("usage: storage init | refresh | policy | upgrade [--apply]"),
    }
    let status = storage::refresh()?;
    if status.level != "ok" || status.unclassified_directories > 0 || args == ["init"] {
        println!(
            "Pioneer disk {}: {} of {} bytes used, {} available, {} unclassified directories",
            status.level,
            status.used_bytes,
            status.limit_bytes,
            status.available_bytes,
            status.unclassified_directories
        );
    }
    Ok(ExitCode::SUCCESS)
}
