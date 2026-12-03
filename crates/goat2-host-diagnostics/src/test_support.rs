//! Test helpers shared by this crate's tests and the goat2-host diagnostics tests that need a
//! whole host (enabled by the `test-support` feature).

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Mutex;

use crate::strays::{ProcessInspector, ProcessRow};

#[derive(Clone, Copy)]
pub enum FakeBehavior {
    ExitOnTerm,
    IgnoreTerm,
    ReusePidBeforeTerm,
    ReusePidBeforeKill,
    ExitBeforeTerm,
}

struct FakeProcess {
    row: ProcessRow,
    alive: bool,
    behavior: FakeBehavior,
    seen_list_count: usize,
}

pub struct MockInspector {
    supported: bool,
    uid: Option<u32>,
    procs: Mutex<HashMap<u32, FakeProcess>>,
    term_calls: Mutex<Vec<u32>>,
    kill_calls: Mutex<Vec<u32>>,
}

impl MockInspector {
    pub fn new(uid: u32, initial: Vec<(ProcessRow, FakeBehavior)>) -> Self {
        let mut map = HashMap::new();
        for (row, behavior) in initial {
            map.insert(
                row.pid,
                FakeProcess {
                    row,
                    alive: true,
                    behavior,
                    seen_list_count: 0,
                },
            );
        }
        Self {
            supported: true,
            uid: Some(uid),
            procs: Mutex::new(map),
            term_calls: Mutex::new(Vec::new()),
            kill_calls: Mutex::new(Vec::new()),
        }
    }

    pub fn term_calls(&self) -> Vec<u32> {
        self.term_calls.lock().unwrap().clone()
    }

    pub fn kill_calls(&self) -> Vec<u32> {
        self.kill_calls.lock().unwrap().clone()
    }
}

impl ProcessInspector for MockInspector {
    fn supported(&self) -> bool {
        self.supported
    }

    fn self_uid(&self) -> Option<u32> {
        self.uid
    }

    fn list_processes(&self) -> Result<Vec<ProcessRow>, String> {
        let mut procs = self.procs.lock().unwrap();
        let mut out = Vec::new();
        for proc in procs.values_mut() {
            proc.seen_list_count += 1;
            if proc.seen_list_count == 2 {
                match proc.behavior {
                    FakeBehavior::ReusePidBeforeTerm => {
                        // Simulate PID reuse between initial scan and pre-SIGTERM check.
                        proc.row.started_at_ms += 60_000;
                        proc.row.command = "/usr/bin/unrelated-app".to_owned();
                    }
                    FakeBehavior::ExitBeforeTerm => {
                        proc.alive = false;
                    }
                    _ => {}
                }
            }
            if proc.alive {
                out.push(proc.row.clone());
            }
        }
        Ok(out)
    }

    fn send_term(&self, pid: u32) -> Result<(), String> {
        self.term_calls.lock().unwrap().push(pid);
        let mut procs = self.procs.lock().unwrap();
        if let Some(proc) = procs.get_mut(&pid) {
            match proc.behavior {
                FakeBehavior::ExitOnTerm => {
                    proc.alive = false;
                }
                FakeBehavior::ReusePidBeforeKill => {
                    // Process exits and a new unrelated process reuses the PID right after SIGTERM.
                    proc.row.started_at_ms += 90_000;
                    proc.row.command = "/bin/new-unrelated-process".to_owned();
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn send_kill(&self, pid: u32) -> Result<(), String> {
        self.kill_calls.lock().unwrap().push(pid);
        let mut procs = self.procs.lock().unwrap();
        if let Some(proc) = procs.get_mut(&pid) {
            proc.alive = false;
        }
        Ok(())
    }

    fn is_alive(&self, pid: u32) -> bool {
        self.procs
            .lock()
            .unwrap()
            .get(&pid)
            .is_some_and(|p| p.alive)
    }
}

pub fn seed_data_dir(root: &Path) {
    fs::create_dir_all(root.join("threads/t1")).unwrap();
    fs::write(root.join("threads/t1/events.jsonl"), "thread-data").unwrap();

    fs::create_dir_all(root.join("blobs")).unwrap();
    fs::write(root.join("blobs/b1.bin"), vec![1u8; 64]).unwrap();

    fs::create_dir_all(root.join("logs")).unwrap();
    fs::write(root.join("logs/host.jsonl"), "active-log-line\n").unwrap();
    fs::write(root.join("logs/host.jsonl.1"), "rotated-log-1\n").unwrap();
    fs::write(root.join("logs/stalls.ndjson.old"), "rotated-old\n").unwrap();

    fs::create_dir_all(root.join("tmp/scratch")).unwrap();
    fs::write(root.join("tmp/scratch/a.tmp"), vec![2u8; 128]).unwrap();

    fs::write(root.join("cards.sqlite"), vec![3u8; 32]).unwrap();
    fs::write(root.join("cards.sqlite-wal"), vec![3u8; 16]).unwrap();

    fs::write(root.join("search.sqlite"), vec![4u8; 40]).unwrap();

    fs::create_dir_all(root.join("mcp-keys")).unwrap();
    fs::write(root.join("mcp-keys/k1.json"), "{}").unwrap();

    fs::create_dir_all(root.join("worktrees/w1")).unwrap();
    fs::write(root.join("worktrees/w1/file.txt"), "wt").unwrap();

    fs::write(root.join("misc.txt"), "other").unwrap();
}
