//! A fake machine for the service tests: it records every command, answers probes from a script, keeps a clock that only
//! moves when the code under test sleeps (so no test waits in real time), and never runs a real service manager.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;

use super::{Answer, Mode, Os, Sys};

pub(super) struct Fake {
    pub os: Os,
    pub user_home: PathBuf,
    pub env: RefCell<BTreeMap<String, String>>,
    pub exe: PathBuf,
    pub managers: bool,
    /// Every command run, as "name arg arg".
    pub cmds: RefCell<Vec<String>>,
    /// Commands (by prefix) that fail, with their text.
    pub fails: RefCell<Vec<(String, String)>>,
    /// Outputs (by prefix).
    pub outputs: RefCell<Vec<(String, String)>>,
    /// What the control socket answers now.
    pub answer: RefCell<Answer>,
    /// After a command with this prefix runs, the control socket answers this (the n-th match only: 1 is the first).
    pub answer_after: RefCell<Vec<(String, usize, Answer)>>,
    /// Requests sent on checked connections.
    pub calls: RefCell<Vec<serde_json::Value>>,
    /// What a call does to the answer (a stop makes the daemon go away).
    pub stop_ends_daemon: bool,
    start: Instant,
    pub elapsed: Cell<Duration>,
}

impl Fake {
    pub fn new(os: Os, user_home: PathBuf) -> Fake {
        Fake {
            os,
            user_home,
            env: RefCell::new(BTreeMap::new()),
            exe: PathBuf::from("/opt/goat/bin/goat2-pen-rust"),
            managers: true,
            cmds: RefCell::new(Vec::new()),
            fails: RefCell::new(Vec::new()),
            outputs: RefCell::new(Vec::new()),
            answer: RefCell::new(Answer::None),
            answer_after: RefCell::new(Vec::new()),
            calls: RefCell::new(Vec::new()),
            stop_ends_daemon: true,
            start: Instant::now(),
            elapsed: Cell::new(Duration::ZERO),
        }
    }
    pub fn set_env(&self, k: &str, v: &str) {
        self.env.borrow_mut().insert(k.into(), v.into());
    }
    pub fn fail(&self, prefix: &str, why: &str) {
        self.fails.borrow_mut().push((prefix.into(), why.into()));
    }
    pub fn output_for(&self, prefix: &str, out: &str) {
        self.outputs.borrow_mut().push((prefix.into(), out.into()));
    }
    pub fn answers_after(&self, prefix: &str, nth: usize, a: Answer) {
        self.answer_after.borrow_mut().push((prefix.into(), nth, a));
    }
    pub fn cmds(&self) -> Vec<String> {
        self.cmds.borrow().clone()
    }
    fn record(&self, name: &str, args: &[&str]) -> String {
        let line = std::iter::once(name)
            .chain(args.iter().copied())
            .collect::<Vec<_>>()
            .join(" ");
        self.cmds.borrow_mut().push(line.clone());
        for (prefix, nth, a) in self.answer_after.borrow().iter() {
            if line.starts_with(prefix.as_str()) {
                let seen = self
                    .cmds
                    .borrow()
                    .iter()
                    .filter(|c| c.starts_with(prefix.as_str()))
                    .count();
                if seen == *nth {
                    *self.answer.borrow_mut() = a.clone();
                }
            }
        }
        line
    }
}

/// A fresh node home of the release channel in a scratch folder (the folder the service code reads and writes).
pub(super) fn scratch_home() -> (tempfile::TempDir, Home) {
    let dir = tempfile::tempdir().unwrap();
    let pen = dir.path().join("pen");
    let home = Home::open_dir(ChannelTag::Release, &pen).unwrap();
    (dir, home)
}

impl Sys for Fake {
    fn os(&self) -> Os {
        self.os
    }
    fn user_home(&self) -> Option<PathBuf> {
        Some(self.user_home.clone())
    }
    fn env(&self, name: &str) -> Option<String> {
        self.env.borrow().get(name).cloned()
    }
    fn exe(&self) -> Result<PathBuf, String> {
        Ok(self.exe.clone())
    }
    fn uid(&self) -> Result<String, String> {
        Ok("501".into())
    }
    fn account(&self) -> Result<String, String> {
        Ok(r"PC\jun".into())
    }
    fn run(&self, name: &str, args: &[&str]) -> Result<(), String> {
        let line = self.record(name, args);
        for (prefix, why) in self.fails.borrow().iter() {
            if line.starts_with(prefix.as_str()) {
                return Err(why.clone());
            }
        }
        Ok(())
    }
    fn output(&self, name: &str, args: &[&str]) -> Result<String, String> {
        let line = self.record(name, args);
        for (prefix, why) in self.fails.borrow().iter() {
            if line.starts_with(prefix.as_str()) {
                return Err(why.clone());
            }
        }
        for (prefix, out) in self.outputs.borrow().iter() {
            if line.starts_with(prefix.as_str()) {
                return Ok(out.clone());
            }
        }
        Err(format!("{line}: exit status 1"))
    }
    fn manager_found(&self, _mode: Mode) -> bool {
        self.managers
    }
    fn probe(&self, _home: &Home) -> Answer {
        self.answer.borrow().clone()
    }
    fn call(
        &self,
        _home: &Home,
        req: &serde_json::Value,
        _within: Duration,
    ) -> Result<serde_json::Value, String> {
        self.calls.borrow_mut().push(req.clone());
        if req["op"] == "stop" && self.stop_ends_daemon {
            *self.answer.borrow_mut() = Answer::None;
        }
        Ok(serde_json::json!({"ok": true}))
    }
    fn now(&self) -> Instant {
        self.start + self.elapsed.get()
    }
    fn pause(&self, d: Duration) {
        self.elapsed.set(self.elapsed.get() + d);
    }
    fn wait_exit(&self, _pid: i64, _d: Duration) -> bool {
        true
    }
    fn random_id(&self) -> Result<String, String> {
        Ok("0123456789abcdef".into())
    }
}
