//! Part 1 demo (PRD part1/index.md "완료 조건"): the seven done criteria, run headless against a
//! real goat2-host with the fake codex replaying v1 recordings. One command:
//! `goat2-parity-part1-demo --v1-root <v1 export> --out docs/part1-demo`. Writes RESULT.md and one
//! evidence file per criterion. No model calls.

mod atime;
mod criteria_startup;
mod criteria_storage;
mod criteria_wake;
mod fixtures;
mod host;
mod workdir;

use std::path::PathBuf;
use std::time::Instant;

use serde_json::{Value, json};

use criteria_startup::{NEAR_EQUAL_MS, STARTUP_LOG_BOUND, c1, c2, c3};
use criteria_storage::{c6, c7};
use criteria_wake::{c4, c5};
use fixtures::read_lines;
use workdir::{head_commit, owned_work_root, remove_owned};

pub struct Criterion {
    pub n: u8,
    pub title: &'static str,
    pub pass: bool,
    pub summary: String,
    pub evidence: Value,
}

pub(crate) struct Ctx {
    pub(crate) root: PathBuf,
    pub(crate) scenarios: PathBuf,
    pub(crate) v1_root: Option<PathBuf>,
}

impl Ctx {
    pub(crate) fn dir(&self, name: &str) -> Result<(PathBuf, PathBuf, PathBuf), String> {
        let base = self.root.join(name);
        let _ = std::fs::remove_dir_all(&base);
        let (data, fake, ws) = (base.join("data"), base.join("fake"), base.join("workspace"));
        for d in [&data, &fake, &ws] {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        Ok((data, fake, ws))
    }

    pub(crate) fn recording(&self, scenario: &str) -> Result<(Vec<Value>, Vec<String>), String> {
        let dir = self.scenarios.join(scenario);
        let sc: Value = serde_json::from_slice(
            &std::fs::read(dir.join("scenario.json")).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let path = sc["streams"]["codex"]["transcript"]
            .as_str()
            .ok_or("no transcript")?;
        let texts = sc["steps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| s["do"] == "send")
            .filter_map(|s| s["text"].as_str().map(str::to_owned))
            .collect();
        Ok((read_lines(&dir.join(path))?, texts))
    }
}

/// Process entry: --out DIR [--v1-root DIR] [--work BASE] [--only N] [--keep-work]. The work
/// directory is a new child of BASE.
pub fn main_with_args(args: &[String]) -> Result<bool, String> {
    let value = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let out = PathBuf::from(value("--out").unwrap_or_else(|| "docs/part1-demo".into()));
    // Arguments are checked before the work dir exists, so a refused run leaves nothing behind.
    let only: Option<u8> = match value("--only") {
        None => None,
        Some(v) => match v.parse::<u8>() {
            Ok(n @ 1..=7) => Some(n),
            _ => return Err(format!("--only takes a criterion number 1 to 7, got {v:?}")),
        },
    };
    let work = owned_work_root(value("--work").map(PathBuf::from))?;
    let ctx = Ctx {
        root: work.clone(),
        scenarios: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scenarios"),
        v1_root: value("--v1-root").map(PathBuf::from),
    };
    // Read before any output is written, so a clean checkout is not reported dirty by our own files.
    let tree = head_commit();
    let started = Instant::now();
    let keep = args.iter().any(|a| a == "--keep-work");
    if keep {
        eprintln!("work directory: {}", work.display());
    }
    let fail = |n: u8, title: &'static str, e: String| Criterion {
        n,
        title,
        pass: false,
        summary: format!("error: {e}"),
        evidence: json!({"error": e}),
    };
    // --only N runs one criterion (diagnostics; 6 needs 4 and runs with it). RESULT.md is written
    // only by a full run.
    let want = |n: u8| only.is_none_or(|o| o == n || (o == 6 && n == 4));
    let mut results = Vec::new();
    if want(1) {
        results.push(c1(&ctx).unwrap_or_else(|e| {
            fail(
                1,
                "Startup reads only cards; 1,000 threads start about as fast as 10",
                e,
            )
        }));
    }
    if want(2) {
        results.push(c2(&ctx).unwrap_or_else(|e| {
            fail(
                2,
                "Three threads at once with cap 2: two Running, one Waiting",
                e,
            )
        }));
    }
    if want(3) {
        results.push(c3(&ctx).unwrap_or_else(|e| {
            fail(
                3,
                "Extra message into a running thread follows the fixed default",
                e,
            )
        }));
    }
    let mut c6_input = None;
    if want(4) {
        match c4(&ctx) {
            Ok((c, data, fake, tp)) => {
                results.push(c);
                c6_input = Some((data, fake, tp))
            }
            Err(e) => results.push(fail(
                4,
                "Main bot starts a worker with MCP thread.start; the result wakes the bot",
                e,
            )),
        }
    }
    if want(5) {
        results.push(c5(&ctx).unwrap_or_else(|e| {
            fail(
                5,
                "kill -9 mid-run: interrupted, nothing re-sent, the waiting bot wakes",
                e,
            )
        }));
    }
    if want(6) {
        results.push(match c6_input {
            Some((d, f, t)) => c6(&d, &f, &t).unwrap_or_else(|e| {
                fail(
                    6,
                    "Delete cards.sqlite; the index is rebuilt with the same cards",
                    e,
                )
            }),
            None => fail(
                6,
                "Delete cards.sqlite; the index is rebuilt with the same cards",
                "needs criterion 4's data dir".into(),
            ),
        });
    }
    if want(7) {
        results.push(c7(&ctx).unwrap_or_else(|e| {
            fail(
                7,
                "Bytes stored per turn, same conversation on GOAT 1 and GOAT 2",
                e,
            )
        }));
    }
    if only.is_some() {
        for c in &results {
            println!(
                "{} {} {}: {}
{}",
                c.n,
                if c.pass { "PASS" } else { "FAIL" },
                c.title,
                c.summary,
                serde_json::to_string_pretty(&c.evidence).unwrap_or_default()
            );
        }
        if !keep {
            remove_owned(&work);
        }
        return Ok(results.iter().all(|c| c.pass));
    }
    results.sort_by_key(|c| c.n);
    let evidence_dir = out.join("evidence");
    std::fs::create_dir_all(&evidence_dir).map_err(|e| e.to_string())?;
    // The work dir sits under the user's temp dir (on macOS a per-user folder name); evidence names
    // it <work> so nothing machine- or user-specific lands in the repository.
    let work_names: Vec<String> = [Some(work.clone()), work.canonicalize().ok()]
        .into_iter()
        .flatten()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let scrub = |text: String| {
        work_names
            .iter()
            .fold(text, |t, w| t.replace(w.as_str(), "<work>"))
    };
    for c in results.iter_mut() {
        c.summary = scrub(std::mem::take(&mut c.summary));
    }
    for c in &results {
        std::fs::write(
            evidence_dir.join(format!("c{}.json", c.n)),
            scrub(serde_json::to_string_pretty(&c.evidence).unwrap_or_default()) + "\n",
        )
        .map_err(|e| e.to_string())?;
    }
    let all = results.iter().all(|c| c.pass);
    let mut md = String::new();
    md.push_str("# Part 1 demo result\n\n");
    md.push_str(&format!("**{}**: {} of 7 done criteria (PRD part1/index.md \"완료 조건\") pass against a real goat2-host.\n\n", if all { "PASS" } else { "FAIL" }, results.iter().filter(|c| c.pass).count()));
    md.push_str(&format!("Run: `scripts/part1-demo.sh --v1-root <v1 export>` (builds `goat2-host` and the parity binaries, then runs this demo) at `{}`, {:.0} s. The host is the real `goat2-host` binary with lane B's Codex driver; the Codex app-server is `goat2-parity-fake-codex` replaying GOAT v1 recordings (no model calls). Evidence per criterion: `evidence/c<N>.json` next to this file.\n\n", tree, started.elapsed().as_secs_f64()));
    md.push_str("| # | Criterion | Result | Numbers | Evidence |\n|---|---|---|---|---|\n");
    for c in &results {
        md.push_str(&format!(
            "| {} | {} | {} | {} | [c{}.json](evidence/c{}.json) |\n",
            c.n,
            c.title,
            if c.pass { "PASS" } else { "FAIL" },
            c.summary.replace('|', "/"),
            c.n,
            c.n
        ));
    }
    md.push_str("\nHow each criterion is measured: the doc comment of its function in `crates/goat2-parity/src/part1_demo/`. ");
    md.push_str("Recordings (GOAT v1 916b5ccc, as parity scenario / v1 fixture): `simple_turn` / `simple` (criteria 1, 2, 4, 5), `live_steer_applied` / `message_steering` and `followup_queued_in_order` / `queued_turn` (3), `restart_idle_resume` / `provider_thread_resume` (5, the bot's resumed session), `part1-demo/bytes_multi_turn` / `multi_turn` (7), composed per criterion with fresh native ids. ");
    md.push_str("In conditions 4 and 5, the replay checks the recorded task text within the registered bot and worker briefs, including the sender and worker IDs. The subsequent wake prompt must equal the stored wake input and contain the worker answer or restart status. ");
    md.push_str("In criteria 4 and 5 the agent's tool call is the fake Codex calling the host's MCP endpoint with the URL and bearer token GOAT passed it in thread/start. ");
    md.push_str(&format!("Criterion 1 counts the goat.jsonl files each start reads from file access times; its limits are +{NEAR_EQUAL_MS} ms and {STARTUP_LOG_BOUND} logs. Criterion 7's GOAT 1 side is v1's orchestration and persistence layer in its replay harness, not a full v1 server.\n"));
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    std::fs::write(out.join("RESULT.md"), md).map_err(|e| e.to_string())?;
    if !keep {
        remove_owned(&work);
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::{
        atime::*, criteria_storage::*, criteria_wake::*, fixtures::*, host::*, workdir::*, *,
    };
    use crate::fake_codex::claim_count;
    use std::{collections::HashSet, process::Command};

    fn simple() -> Vec<Value> {
        read_lines(
            &PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("scenarios/simple_turn/transcripts/codex.ndjson"),
        )
        .unwrap()
    }

    #[test]
    fn remap_gives_each_copy_its_own_native_ids_and_keeps_named_ones() {
        let base = sessions(&simple()).remove(0);
        let original = native_thread(&base).unwrap();
        let a = remap(&base, 1, &HashSet::new());
        let b = remap(&base, 2, &HashSet::new());
        let (ta, tb) = (native_thread(&a).unwrap(), native_thread(&b).unwrap());
        assert!(ta != original && tb != original && ta != tb);
        assert_eq!(turn_text(&a), turn_text(&base), "texts are not ids");
        let kept = remap(&base, 3, &[original.clone()].into());
        assert_eq!(native_thread(&kept).unwrap(), original);
    }

    #[test]
    fn the_mcp_call_comes_right_after_turn_started_and_host_text_marks_turn_start() {
        let base = sessions(&simple()).remove(0);
        let (_, turn) = split_first_turn(&base);
        assert_eq!(turn[0]["frame"]["method"], "turn/start");
        let with = with_mcp_call(&turn, "goat_call", json!({"path": "thread.start"}));
        let at = with
            .iter()
            .position(|r| r["type"] == "goat_mcp_call")
            .unwrap();
        assert_eq!(with[at - 1]["frame"]["method"], "turn/started");
        assert_eq!(with.len(), turn.len() + 1);
        let mut marked = turn.clone();
        host_text(&mut marked, &["x"]);
        assert_eq!(marked[0]["hostTextContains"], json!(["x"]));
        assert!(
            marked[1..]
                .iter()
                .all(|r| r.get("hostTextContains").is_none())
        );
    }

    /// Review r1: --work used to take an existing directory and remove it recursively.
    #[test]
    fn the_work_dir_is_a_new_child_and_cleanup_spares_the_base() {
        let base = std::env::temp_dir().join(format!(
            "goat2-part1-demo-base-{}-{}",
            std::process::id(),
            token()
        ));
        std::fs::create_dir_all(base.join("keep")).unwrap();
        std::fs::write(base.join("keep/user.txt"), "mine").unwrap();
        // An unmarked directory with the demo's name prefix is not ours either.
        std::fs::create_dir_all(base.join("goat2-part1-demo-not-mine")).unwrap();
        let root = owned_work_root(Some(base.clone())).unwrap();
        assert_eq!(root.parent(), Some(base.as_path()));
        std::fs::create_dir_all(root.join("c1-10/data")).unwrap();
        assert!(!remove_owned(&base), "the base has no owner mark");
        assert!(!remove_owned(&base.join("keep")));
        // A run that is still alive keeps its work dir (here: this test process owns it).
        let live = owned_work_root(Some(base.clone())).unwrap();
        assert!(root.exists() && live.exists(), "a live run's dir stays");
        // The next run removes the work dir an earlier, finished run left (scratch is overwritten),
        // and only it: mark root as made by a process that has exited.
        let mut done = Command::new("true").spawn().unwrap();
        let dead = done.id();
        done.wait().unwrap();
        std::fs::write(root.join(OWNER_MARK), dead.to_string()).unwrap();
        let other = owned_work_root(Some(base.clone())).unwrap();
        assert_ne!(root, other);
        assert!(!root.exists() && other.exists() && live.exists());
        assert!(base.join("goat2-part1-demo-not-mine").exists());
        assert_eq!(
            std::fs::read_to_string(base.join("keep/user.txt")).unwrap(),
            "mine"
        );
        assert!(remove_owned(&other));
        assert!(!other.exists());
        assert!(remove_owned(&live));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn initial_briefs_reject_surrogates_and_changed_authored_text() {
        let prompt = "synthetic task";
        let p = "## Standing instructions\nYou are GOAT Bot's working session\n## Standing notes\n(none)\n## Journal\n(none)\n## Recent conversation\n(none)\n## Open work\n(none)\n## Current message\nsynthetic task".to_owned();
        let w = "[GOAT: the agent in GOAT thread \"parent\" sent this message, not the user.]\n\nsynthetic task\n\n---\nThis work came in through GOAT from GOAT as worker thread child.\nLeave the bot's notes unchanged\nthread.report_result\nPersonal data rule: read browser memory or history".to_owned();
        assert!(initial_prompts_ok(
            std::slice::from_ref(&p),
            std::slice::from_ref(&w),
            prompt,
            "parent",
            "child"
        ));
        assert!(!initial_prompts_ok(
            &[prompt.into()],
            std::slice::from_ref(&w),
            prompt,
            "parent",
            "child"
        ));
        assert!(!initial_prompts_ok(
            std::slice::from_ref(&p),
            std::slice::from_ref(&w),
            "different",
            "parent",
            "child"
        ));
        assert!(!initial_prompts_ok(
            std::slice::from_ref(&p),
            &[w.replace("thread.report_result", "missing")],
            prompt,
            "parent",
            "child"
        ));
        assert!(!initial_prompts_ok(
            std::slice::from_ref(&p),
            &[w.replace("Personal data rule:", "missing:")],
            prompt,
            "parent",
            "child"
        ));
        assert!(!initial_prompts_ok(
            &[p],
            &[w],
            prompt,
            "other-parent",
            "child"
        ));
    }

    /// Review r1: a wrong worker result (or wake text) must fail criteria 4 and 5.
    #[test]
    fn a_wake_counts_only_with_the_result_in_the_stored_input_and_the_engine_prompt() {
        let must = [WORKER_RESULT, "finished: completed"];
        let good = format!("[child thread t \"task\" finished: completed]\n{WORKER_RESULT}");
        assert!(wake_reaches_engine(
            &good,
            std::slice::from_ref(&good),
            &must
        ));
        let mutated = "[child thread t \"task\" finished: completed]\nMUTATED WRONG RESULT";
        assert!(!wake_reaches_engine(mutated, &[mutated.to_owned()], &must));
        assert!(
            !wake_reaches_engine(&good, &[mutated.to_owned()], &must),
            "engine got another text"
        );
        assert!(
            !wake_reaches_engine(&good, &[], &must),
            "engine got nothing"
        );
        assert!(!wake_reaches_engine(
            &good,
            &[good.clone(), good.clone()],
            &must
        ));
        assert!(!wake_reaches_engine("", &[String::new()], &must));
    }

    #[test]
    fn the_worker_answer_is_replaced_in_items_and_deltas() {
        let mut worker = sessions(&simple()).remove(0);
        set_answer(&mut worker, RECORDED_ANSWER, WORKER_RESULT);
        let text = serde_json::to_string(&worker).unwrap();
        assert!(!text.contains(&format!("\"{RECORDED_ANSWER}\"")));
        let deltas: String = worker
            .iter()
            .filter(|r| r["frame"]["method"] == "item/agentMessage/delta")
            .filter_map(|r| r["frame"]["params"]["delta"].as_str())
            .collect();
        assert_eq!(deltas, WORKER_RESULT);
        assert!(text.contains(WORKER_RESULT));
        assert_eq!(
            turn_text(&worker),
            turn_text(&sessions(&simple())[0]),
            "the prompt stays"
        );
    }

    /// Review r1: an invalid v1 measurement must not become a zero.
    #[test]
    fn a_v1_measurement_counts_only_when_complete_and_checkpointed() {
        let size = json!({"sends": 1, "dbBytes": 4096, "walBytes": 0, "checkpoint": {"busy": 0, "log": 0, "checkpointed": 0}});
        let trace = json!({"outcome": {"outcome": "ok"}, "incomplete": false, "events": [
            {"kind": "input.accepted"}, {"kind": "run.started"}, {"kind": "run.finished", "status": "done"}]});
        assert_eq!(v1_size(&size, &trace, 1), Ok(4096));
        let mut no_db = size.clone();
        no_db.as_object_mut().unwrap().remove("dbBytes");
        assert!(v1_size(&no_db, &trace, 1).is_err());
        let mut no_wal = size.clone();
        no_wal.as_object_mut().unwrap().remove("walBytes");
        assert!(v1_size(&no_wal, &trace, 1).is_err());
        let mut busy = size.clone();
        busy["checkpoint"]["busy"] = json!(1);
        assert!(v1_size(&busy, &trace, 1).is_err());
        let mut no_cp = size.clone();
        no_cp["checkpoint"] = Value::Null;
        assert!(v1_size(&no_cp, &trace, 1).is_err());
        assert!(v1_size(&size, &trace, 2).is_err(), "turn count");
        let mut incomplete = trace.clone();
        incomplete["incomplete"] = json!(true);
        assert!(v1_size(&size, &incomplete, 1).is_err());
        let mut failed = trace.clone();
        failed["events"][2]["status"] = json!("failed");
        assert!(v1_size(&size, &failed, 1).is_err());
        assert!(v1_size(&size, &Value::Null, 1).is_err());
    }

    #[test]
    fn access_times_show_which_logs_were_read() {
        let dir = std::env::temp_dir().join(format!("goat2-part1-demo-atime-{}", token()));
        for t in ["a", "b"] {
            std::fs::create_dir_all(dir.join("threads").join(t)).unwrap();
            std::fs::write(dir.join("threads").join(t).join("goat.jsonl"), "{}\n").unwrap();
        }
        if !access_times_work(&dir).unwrap() {
            std::fs::remove_dir_all(&dir).unwrap();
            eprintln!("access times not recorded on this volume; skipped");
            return;
        }
        assert_eq!(age_logs(&dir).unwrap(), 2);
        assert!(logs_read(&dir).unwrap().is_empty());
        std::fs::read(dir.join("threads/b/goat.jsonl")).unwrap();
        assert_eq!(logs_read(&dir).unwrap(), ["b"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_composed_transcript_has_one_claim_per_session() {
        let rec = simple();
        let base = sessions(&rec).remove(0);
        let dir =
            std::env::temp_dir().join(format!("goat2-part1-demo-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.ndjson");
        let copies: Vec<Vec<Value>> = (1..=3).map(|c| remap(&base, c, &HashSet::new())).collect();
        write_transcript(&path, &rec[0], &copies, &dir).unwrap();
        let claims = claim_count(&path);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(claims.unwrap(), 3);
    }
}
