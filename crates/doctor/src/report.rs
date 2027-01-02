use anyhow::Result;
use serde::Serialize;

// Only explicit, static descriptions and error categories may leave the probe.
// Command output, error chains and service responses can contain private data.
#[derive(Debug)]
pub struct Problem(pub &'static str);

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

fn describe(error: &anyhow::Error) -> String {
    if let Some(problem) = error.downcast_ref::<Problem>() {
        problem.0.to_owned()
    } else if let Some(io) = error.downcast_ref::<std::io::Error>() {
        io.kind().to_string()
    } else if let Some(errno) = error.downcast_ref::<nix::errno::Errno>() {
        errno.desc().to_owned()
    } else if error.is::<serde_json::Error>() {
        "Invalid JSON".into()
    } else {
        "Check failed".into()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Pass,
    Warn,
    Fail,
}

pub enum Severity {
    Required,
    Advisory,
}

#[derive(Serialize)]
struct Check {
    id: &'static str,
    status: Status,
    detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    remedy: Option<&'static str>,
}

#[derive(Serialize)]
pub struct Report {
    schema_version: u8,
    scope: &'static str,
    mode: &'static str,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub storage: Option<storage::Snapshot>,
    checks: Vec<Check>,
}

impl Report {
    pub fn new(full: bool) -> Self {
        Self {
            schema_version: 1,
            scope: "host",
            mode: if full { "full" } else { "quick" },
            status: "ready",
            storage: None,
            checks: Vec::new(),
        }
    }

    pub fn probe(
        &mut self,
        id: &'static str,
        severity: Severity,
        remedy: &'static str,
        run: impl FnOnce() -> Result<String>,
    ) -> bool {
        self.record(id, severity, remedy, run(), None)
    }

    pub fn record(
        &mut self,
        id: &'static str,
        severity: Severity,
        remedy: &'static str,
        result: Result<String>,
        context: Option<&str>,
    ) -> bool {
        let (status, mut detail) = match (result, severity) {
            (Ok(detail), _) => (Status::Pass, detail),
            (Err(error), Severity::Advisory) => (Status::Warn, describe(&error)),
            (Err(error), Severity::Required) => (Status::Fail, describe(&error)),
        };
        if let Some(context) = context {
            detail.push_str(" | ");
            detail.push_str(context);
        }
        self.checks.push(Check {
            id,
            status,
            detail,
            remedy: (status != Status::Pass).then_some(remedy),
        });
        match status {
            Status::Fail => self.status = "blocked",
            Status::Warn if self.status == "ready" => self.status = "degraded",
            _ => {}
        }
        status == Status::Pass
    }

    pub fn exit_code(&self) -> u8 {
        match self.status {
            "ready" => 0,
            "degraded" => 1,
            _ => 2,
        }
    }

    pub fn print(&self, json: bool) {
        if json {
            println!(
                "{}",
                serde_json::to_string(self).expect("report is plain JSON")
            );
            return;
        }
        println!("PioneerOS host ({})", self.mode);
        for check in &self.checks {
            let label = match check.status {
                Status::Pass => "PASS",
                Status::Warn => "WARN",
                Status::Fail => "FAIL",
            };
            println!("{label:4}  {:<26} {}", check.id, check.detail);
            if let Some(remedy) = check.remedy {
                println!("      {remedy}");
            }
        }
        println!("Result: {}", self.status);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_win_and_raw_errors_never_reach_json() {
        let mut report = Report::new(true);
        report.probe("one", Severity::Required, "fix", || Ok("ok".into()));
        assert_eq!(report.exit_code(), 0);
        report.probe("two", Severity::Advisory, "check network", || {
            anyhow::bail!("private data")
        });
        assert_eq!(report.exit_code(), 1);
        report.probe("three", Severity::Required, "fix", || {
            anyhow::bail!("private data")
        });
        report.probe("four", Severity::Advisory, "inspect", || Ok("ok".into()));
        assert_eq!(report.exit_code(), 2);
        let data = serde_json::to_value(report).unwrap();
        assert_eq!(data["status"], "blocked");
        assert_eq!(data["checks"][1]["remedy"], "check network");
        assert!(!data.to_string().contains("private data"));
    }
}
