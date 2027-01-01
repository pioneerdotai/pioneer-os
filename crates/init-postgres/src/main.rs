use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tempfile::NamedTempFile;

const STAGING: &str = ".initializing";

fn run(command: &mut Command) -> Result<()> {
    let status = command.status()?;
    ensure!(
        status.success(),
        "{} failed with {status}",
        command.get_program().to_string_lossy()
    );
    Ok(())
}

fn psql(host: &str, passfile: &Path, database: &str, args: &[&str], input: &[u8]) -> Result<()> {
    let mut child = Command::new("/usr/pgsql-19/bin/psql")
        .env("PGHOST", host)
        .env("PGUSER", "pioneer")
        .env("PGPASSFILE", passfile)
        .args(["-Xw", "-v", "ON_ERROR_STOP=1", "-d", database])
        .args(args)
        .stdin(Stdio::piped())
        .spawn()?;
    let sent = child
        .stdin
        .take()
        .context("missing psql pipe")?
        .write_all(input);
    let status = child.wait()?;
    sent?;
    ensure!(status.success(), "psql failed with {status}");
    Ok(())
}

fn setup(host: &str, passfile: &Path, credentials: &Path) -> Result<()> {
    psql(host, passfile, "postgres", &[], include_bytes!("setup.sql"))?;
    // Let psql encrypt the reader password. Keep plaintext out of SQL and argv.
    let reader = fs::read_to_string(credentials.join("postgres-reader"))?;
    let reader = reader.trim_end();
    psql(
        host,
        passfile,
        "pioneer",
        &["-c", r"\password pioneer_reader"],
        format!("{reader}\n{reader}\n").as_bytes(),
    )
}

fn main() -> Result<()> {
    env::set_current_dir("/var/lib/pioneer-postgres")?;
    let data = Path::new("data");
    ensure!(data.symlink_metadata()?.is_dir(), "invalid PGDATA");
    let version = data.join("PG_VERSION");
    if version.try_exists()? {
        ensure!(
            fs::read_to_string(version)?.trim_end() == "19",
            "PostgreSQL major version mismatch"
        );
        return Ok(());
    }
    ensure!(
        fs::read_dir(data)?.next().is_none(),
        "refusing to initialize nonempty PGDATA"
    );
    let credentials = PathBuf::from(env::var("CREDENTIALS_DIRECTORY")?);
    let host = env::var("RUNTIME_DIRECTORY")?;
    ensure!(
        host == "/run/pioneer-postgres-init",
        "unexpected initialization socket directory"
    );
    let password = credentials.join("postgres");
    if Path::new(STAGING).try_exists()? {
        fs::remove_dir_all(STAGING)?;
    }
    run(Command::new("/usr/pgsql-19/bin/initdb")
        .args([
            "-D",
            STAGING,
            "-U",
            "pioneer",
            "--encoding=UTF8",
            "--locale=C.UTF-8",
            "--auth=scram-sha-256",
        ])
        .arg(format!("--pwfile={}", password.display())))?;

    let mut passfile = NamedTempFile::new_in(&host)?;
    writeln!(
        passfile,
        "{host}:5432:*:pioneer:{}",
        fs::read_to_string(password)?.trim_end()
    )?;
    let mut ctl = Command::new("/usr/pgsql-19/bin/pg_ctl");
    ctl.args(["-D", STAGING, "-w", "-o"]).arg(format!(
        "-c listen_addresses='' -k {host} -p 5432 -c logging_collector=off"
    ));
    run(ctl.arg("start"))?;
    let result = setup(&host, passfile.path(), &credentials);
    run(Command::new("/usr/pgsql-19/bin/pg_ctl").args(["-D", STAGING, "-m", "fast", "-w", "stop"]))?;
    result?;
    fs::rename(STAGING, data)?;
    run(Command::new("/usr/bin/sync").args(["-f", "."]))
}
