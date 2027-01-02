use crate::{
    output,
    report::{
        Problem, Report,
        Severity::{Advisory, Required},
    },
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    fs::OpenOptions,
    io::Read,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

#[derive(Deserialize)]
struct Startup {
    version: String,
    invocation: String,
    checks: Checks,
}

#[derive(Deserialize)]
struct Checks {
    nono_workspace: Option<String>,
    nono_private: Option<bool>,
    microsandbox_sdk: Option<bool>,
    listen: Option<SocketAddr>,
}

fn startup(data: &str, file: impl Read) -> Result<Startup> {
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 4096, Problem("Oversized startup report"));
    let snapshot: Startup = serde_json::from_slice(&bytes)?;
    ensure!(
        snapshot.invocation.len() == 32
            && snapshot.invocation.bytes().all(|b| b.is_ascii_hexdigit())
            && data.lines().any(
                |line| line.strip_prefix("InvocationID=") == Some(snapshot.invocation.as_str())
            ),
        Problem("Gateway startup report belongs to another invocation")
    );
    ensure!(
        snapshot.version.starts_with(|c: char| c.is_ascii_digit())
            && snapshot.version.len() <= 64
            && snapshot
                .version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b)),
        Problem("Invalid Gateway version")
    );
    Ok(snapshot)
}

fn endpoint(mut addr: SocketAddr, path: &str) -> Result<String> {
    if addr.ip().is_unspecified() {
        addr.set_ip(if addr.is_ipv4() {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        } else {
            IpAddr::V6(Ipv6Addr::LOCALHOST)
        });
    }
    // Bind to loopback even when Gateway listens on a specific local address.
    // Ignore user curl configuration, proxies and redirects.
    let response = output(
        "/usr/bin/curl",
        &[
            "--disable",
            "--silent",
            "--noproxy",
            "*",
            "--interface",
            "if!lo",
            "--max-time",
            "3",
            "--max-filesize",
            "65536",
            "--write-out",
            "\n%{response_code}",
            &format!("http://{addr}/{path}"),
        ],
    )?;
    validate_response(path, &response)
}

fn validate_response(path: &str, response: &str) -> Result<String> {
    let (body, code) = response
        .rsplit_once('\n')
        .context(Problem("Invalid Gateway response"))?;
    if path == "health" {
        ensure!(code == "200" && body == "ok", Problem("Unhealthy Gateway"));
        return Ok("responding".into());
    }
    ensure!(code == "200", Problem("Gateway is not ready"));
    let ready: serde_json::Value = serde_json::from_str(body)?;
    ensure!(
        ready["acceptingNewTurns"] == true,
        Problem("Gateway is not accepting new turns")
    );
    Ok("accepting new turns".into())
}

fn diagnostics(report: &mut Report, checks: &Checks, active: bool) {
    let quota = checks.nono_workspace.as_deref() == Some("quota_exceeded");
    report.probe(
        "isolation.nono_workspace",
        if quota { Advisory } else { Required },
        "Check workspace permissions and the shared quota at Gateway startup.",
        || {
            ensure!(
                !quota,
                Problem("Workspace quota exhausted at startup, only /tmp write verified")
            );
            ensure!(
                checks.nono_workspace.as_deref() == Some("writable"),
                Problem("Workspace write not verified")
            );
            Ok("sandboxed write verified at startup".into())
        },
    );
    report.probe(
        "isolation.nono_private",
        Required,
        "Inspect Gateway startup and the Nono rules for private state.",
        || {
            ensure!(
                checks.nono_private == Some(true),
                Problem("Private state protection not verified")
            );
            Ok("read and write denied at startup".into())
        },
    );
    report.probe(
        "isolation.microsandbox_sdk",
        Required,
        "Check Gateway startup and the packaged Microsandbox runtime version and paths.",
        || {
            ensure!(
                checks.microsandbox_sdk == Some(true),
                Problem("Gateway SDK compatibility not verified")
            );
            Ok("SDK accepted the system runtime at startup".into())
        },
    );
    if active {
        for (id, path) in [("gateway.health", "health"), ("gateway.ready", "ready")] {
            report.probe(
                id,
                Required,
                "Check the local Gateway listener and startup journal.",
                || {
                    endpoint(
                        checks
                            .listen
                            .context(Problem("Gateway has not bound its listener"))?,
                        path,
                    )
                },
            );
        }
    }
}

pub(super) fn check(report: &mut Report) {
    let mut detail = None;
    let result = (|| {
        let data = output(
            "systemctl",
            &[
                "show",
                "--property=LoadState,ActiveState,SubState,NRestarts,Result,ExecMainStatus,InvocationID",
                "pioneer-gateway.service",
            ],
        )?;
        if data.lines().any(|s| s == "LoadState=not-found")
            && !Path::new("/usr/lib/pioneer/pioneer").try_exists()?
        {
            return Ok("not installed".into());
        }
        let (active, state) = super::service_state(&data)?;
        detail = Some(state);
        let snapshot = OpenOptions::new()
            .read(true)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
            .open("/run/pioneer-gateway/doctor.json")
            .context(Problem("Gateway startup report unavailable"));
        if !active && snapshot.is_err() {
            anyhow::bail!(Problem("Inactive"));
        }
        let snapshot = startup(&data, snapshot?)?;
        diagnostics(report, &snapshot.checks, active);
        ensure!(active, Problem("Inactive"));
        Ok(format!("Gateway {}", snapshot.version))
    })();
    report.record(
        "service.gateway",
        Required,
        "Inspect pioneer-gateway and its journal.",
        result,
        detail.as_deref(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNIT: &str = "InvocationID=0123456789abcdef0123456789abcdef";
    const SNAPSHOT: &str = r#"{
        "invocation":"0123456789abcdef0123456789abcdef",
        "version":"1.16.0-dev.7",
        "checks":{"nono_workspace":"writable","nono_private":true,
                  "microsandbox_sdk":true,"listen":"0.0.0.0:18779"}
    }"#;

    #[test]
    fn only_the_current_launch_can_supply_the_version_and_listener() {
        let current = startup(UNIT, SNAPSHOT.as_bytes()).unwrap();
        assert_eq!(current.version, "1.16.0-dev.7");
        assert_eq!(current.checks.listen.unwrap().port(), 18779);
        assert!(startup(&UNIT.replace('a', "b"), SNAPSHOT.as_bytes()).is_err());
        assert!(startup(UNIT, SNAPSHOT.replace("1.16", "1 /secret").as_bytes()).is_err());
        assert!(startup(UNIT, &b"{}"[..]).is_err());
        assert!(startup(UNIT, format!("{SNAPSHOT:4097}").as_bytes()).is_err());
    }

    #[test]
    fn quota_fallback_warns_and_unverified_isolation_blocks() {
        let mut checks = startup(UNIT, SNAPSHOT.as_bytes()).unwrap().checks;
        let status = |checks: &Checks| {
            let mut report = Report::new(false);
            diagnostics(&mut report, checks, false);
            report.exit_code()
        };
        assert_eq!(status(&checks), 0);
        checks.nono_workspace = Some("quota_exceeded".into());
        assert_eq!(status(&checks), 1);
        checks.nono_private = Some(false);
        assert_eq!(status(&checks), 2);
        checks.nono_private = Some(true);
        checks.microsandbox_sdk = None;
        assert_eq!(status(&checks), 2);
        checks.microsandbox_sdk = Some(false);
        assert_eq!(status(&checks), 2);
    }

    #[test]
    fn health_and_readiness_require_the_gateway_response_contract() {
        assert!(validate_response("health", "ok\n200").is_ok());
        assert!(validate_response("health", "ok\n503").is_err());
        assert!(validate_response("health", "wrong service\n200").is_err());
        let accepting = r#"{"acceptingNewTurns":true}"#;
        assert!(validate_response("ready", &format!("{accepting}\n200")).is_ok());
        assert!(validate_response("ready", &format!("{accepting}\n503")).is_err());
        assert!(validate_response("ready", "{\"acceptingNewTurns\":false}\n200").is_err());
        assert!(validate_response("ready", "ok\n200").is_err());
        assert!(validate_response("ready", "{}\n200").is_err());
    }
}
