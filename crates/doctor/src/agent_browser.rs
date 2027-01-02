use crate::{full::isolated, report::Problem};
use anyhow::{Result, ensure};
use tempfile::Builder;

pub fn check() -> Result<String> {
    // Keep the daemon socket, profile and session separate from agent work
    // and from concurrent Doctor runs. The fixture needs no network or files.
    let temp = Builder::new().prefix("doctor-").tempdir_in("/tmp")?;
    let dir = temp.path();
    let session = dir.file_name().unwrap();
    let run = |args: &[&str], seconds| -> Result<Vec<u8>> {
        let output = isolated(dir, seconds, "/usr/bin/agent-browser", &[])
            .env("AGENT_BROWSER_SOCKET_DIR", dir)
            .env("NO_COLOR", "1")
            .arg("--session")
            .arg(session)
            .args(args)
            .output()?;
        ensure!(
            output.status.success(),
            Problem("agent-browser command failed")
        );
        Ok(output.stdout)
    };
    let result = (|| -> Result<()> {
        run(
            &[
                "open",
                r#"data:text/html,<title>Ready</title><button onclick="document.title='Clicked'">Click</button>"#,
            ],
            25,
        )?;
        run(&["click", "button"], 10)?;
        ensure!(
            run(&["get", "title"], 5)?.trim_ascii() == b"Clicked",
            Problem("Button click did not change the title")
        );
        Ok(())
    })();
    let closed = run(&["close"], 5);
    result?;
    closed?;
    temp.close()?;
    Ok("agent-browser clicked the button and changed the page title".into())
}
