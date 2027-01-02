//! `goat2 doctor`: what its checks report, and the checks that need only the data folder (this module and
//! [data_dir]). The CLI adds the running host, the providers and the machine (goat2-host-cli
//! `cli/domains/doctor_check.rs`). No check changes anything, and all of them work with the host stopped.

use serde::{Deserialize, Serialize};

pub mod data_dir;
pub mod hook_footprint;
pub mod hook_validation;
pub mod prompt_audit;

/// How a check ended, best to worst.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    /// Not checked here, and why; says nothing about the machine's health.
    Skipped,
    Ok,
    /// Works, but something will or may go wrong.
    Warn,
    /// Something a person needs does not work.
    Fail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Area {
    Host,
    Databases,
    Providers,
    Machine,
    /// `goat2 doctor prompt-audit` ([prompt_audit]).
    Prompt,
    /// `goat2 doctor hook-footprint` ([hook_footprint]).
    Hooks,
}

impl Area {
    const ALL: [Self; 6] = [
        Self::Host,
        Self::Databases,
        Self::Providers,
        Self::Machine,
        Self::Prompt,
        Self::Hooks,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Host => "GOAT",
            Self::Databases => "Databases",
            Self::Providers => "Providers",
            Self::Machine => "This machine",
            Self::Prompt => "What a session starts with",
            Self::Hooks => "Hooks",
        }
    }
}

/// One finding: a stable id for scripts, one sentence, and for a warning or failure what to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub id: String,
    pub area: Area,
    pub status: Status,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
}

impl Check {
    pub fn new(
        area: Area,
        id: impl Into<String>,
        status: Status,
        summary: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            area,
            status,
            summary: summary.into(),
            fix: None,
        }
    }

    #[must_use]
    pub fn fix(mut self, fix: impl Into<String>) -> Self {
        self.fix = Some(fix.into());
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub version: String,
    pub data_dir: String,
    /// The worst status of the checks that ran.
    pub health: Status,
    pub checks: Vec<Check>,
}

impl Report {
    pub fn new(version: String, data_dir: String, checks: Vec<Check>) -> Self {
        let worst = checks.iter().map(|check| check.status).max();
        Self {
            version,
            data_dir,
            health: worst.unwrap_or(Status::Ok).max(Status::Ok),
            checks,
        }
    }

    /// The report for a person: one line per check, a fix under those that need one.
    pub fn render(&self) -> String {
        let mut lines = vec![
            format!("GOAT 2 {}", self.version),
            format!("Data folder: {}", self.data_dir),
        ];
        for area in Area::ALL {
            let mut checks = self.checks.iter().filter(|c| c.area == area).peekable();
            if checks.peek().is_none() {
                continue;
            }
            lines.push(String::new());
            lines.push(area.title().to_owned());
            for check in checks {
                let mark = match check.status {
                    Status::Skipped => "-",
                    Status::Ok => "ok",
                    Status::Warn => "warn",
                    Status::Fail => "FAIL",
                };
                lines.push(format!("  {mark:<4}  {}", check.summary));
                if let Some(fix) = &check.fix {
                    lines.push(format!("        Fix: {fix}"));
                }
            }
        }
        lines.push(String::new());
        let count = |status| self.checks.iter().filter(|c| c.status == status).count();
        lines.push(match (count(Status::Fail), count(Status::Warn)) {
            (0, 0) => "No problems found.".to_owned(),
            (fail, warn) => format!("{fail} failed, {warn} to look at."),
        });
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_is_the_worst_check_that_ran() {
        let check = |status| Check::new(Area::Host, "x", status, "x");
        for (statuses, expected) in [
            (&[][..], Status::Ok),
            (&[Status::Skipped], Status::Ok),
            (&[Status::Ok, Status::Warn, Status::Skipped], Status::Warn),
            (&[Status::Fail, Status::Warn], Status::Fail),
        ] {
            let checks = statuses.iter().map(|status| check(*status)).collect();
            let report = Report::new("1".into(), "~/.goat2".into(), checks);
            assert_eq!(report.health, expected, "{statuses:?}");
        }
    }

    #[test]
    fn a_person_reads_each_area_with_its_fixes() {
        let report = Report::new(
            "1.2.3".into(),
            "~/.goat2".into(),
            vec![
                Check::new(
                    Area::Machine,
                    "machine.node",
                    Status::Warn,
                    "Node.js is missing.",
                )
                .fix("Install Node.js 18 or newer."),
                Check::new(Area::Host, "host.process", Status::Ok, "GOAT is running."),
            ],
        );
        assert_eq!(
            report.render(),
            "GOAT 2 1.2.3\nData folder: ~/.goat2\n\nGOAT\n  ok    GOAT is running.\n\nThis machine\n  warn  Node.js is missing.\n        Fix: Install Node.js 18 or newer.\n\n0 failed, 1 to look at."
        );
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["health"], "warn");
        assert_eq!(json["checks"][0]["area"], "machine");
        assert_eq!(json["checks"][1].get("fix"), None);
    }
}
