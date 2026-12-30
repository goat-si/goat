use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::fake_codex::claim_count;

use super::fixtures::{
    brief, host_text, native_thread, remap, replace_str, sessions, set_answer, split_first_turn,
    turn_text, with_mcp_call, write_transcript,
};
use super::host::{
    Host, HostEnv, WAIT, child_of, fake_reports, mismatches, release, start_main_bot, store_opens,
};
use super::{Criterion, Ctx};

const TASK_NOTE: &str = "worker task: the v1 simple_turn prompt, so the worker replays that recording; its recorded answer is replaced with WORKER_RESULT so the result that reaches the bot cannot be confused with the task title";

/// The worker's answer in criteria 4 and 5 (the simple_turn answer, renamed): it must reach the
/// bot's wake input and the engine prompt of the bot's next turn.
pub(super) const WORKER_RESULT: &str = "part1 demo worker result 7f3a: fixture simple ok";
/// The simple_turn recording's answer.
pub(super) const RECORDED_ANSWER: &str = "fixture simple ok";

struct ChildWake {
    parent_session: Vec<Value>,
    worker: Vec<Value>,
    parent_native: String,
    header: Value,
    prompt: String,
}

fn child_wake_fixture(ctx: &Ctx, second_parent_turn: bool) -> Result<ChildWake, String> {
    let (simple, _) = ctx.recording("simple_turn")?;
    let base = sessions(&simple).remove(0);
    let prompt = turn_text(&base).remove(0);
    let parent = remap(&base, 10, &HashSet::new());
    let parent_native = native_thread(&parent).ok_or("no native thread")?;
    let (pre, mut turn) = split_first_turn(&parent);
    host_text(
        &mut turn,
        &[
            "## Standing instructions",
            "You are GOAT Bot's working session",
            "## Current message",
            &prompt,
        ],
    );
    let call = json!({"path": "thread.start", "args": {"task": prompt, "mode": "async", "clientRequestId": "part1-demo-worker"}});
    let mut parent_session = pre;
    parent_session.extend(with_mcp_call(&turn, "goat_call", call));
    if second_parent_turn {
        let keep: HashSet<String> = [parent_native.clone()].into();
        let mut turn2 = remap(&turn, 11, &keep);
        host_text(&mut turn2, &[WORKER_RESULT, "finished: completed"]);
        parent_session.extend(turn2);
    }
    let mut worker = remap(&base, 20, &HashSet::new());
    set_answer(&mut worker, RECORDED_ANSWER, WORKER_RESULT);
    host_text(
        &mut worker,
        &[
            &prompt,
            "This work came in through GOAT",
            "Leave the bot's notes unchanged",
            "thread.report_result",
        ],
    );
    Ok(ChildWake {
        parent_session,
        worker,
        parent_native,
        header: simple[0].clone(),
        prompt,
    })
}

/// The texts the host sent for turns marked host-written, over all fake processes.
fn host_texts(reports: &[Value]) -> Vec<String> {
    reports
        .iter()
        .flat_map(|r| r["hostTexts"].as_array().cloned().unwrap_or_default())
        .filter_map(|t| t.as_str().map(str::to_owned))
        .collect()
}

fn report_texts(reports: &[Value], file: &str) -> Vec<String> {
    reports
        .iter()
        .filter(|r| r["file"] == file)
        .flat_map(|r| host_texts(std::slice::from_ref(r)))
        .collect()
}

pub(super) fn initial_prompts_ok(
    parent: &[String],
    worker: &[String],
    prompt: &str,
    parent_id: &str,
    child_id: &str,
) -> bool {
    let Some(p) = parent.first() else {
        return false;
    };
    let Some(w) = worker.first() else {
        return false;
    };
    let headings = [
        "## Standing instructions",
        "## Standing notes",
        "## Journal",
        "## Recent conversation",
        "## Open work",
        "## Current message",
    ];
    let ordered_sections = p.lines().filter(|line| headings.contains(line));
    ordered_sections.eq(headings) && p.contains("You are GOAT Bot's working session")
        && p.ends_with(&format!("## Current message\n{prompt}"))
        && w.contains(&format!("[GOAT: the agent in GOAT thread \"{parent_id}\" sent this message, not the user.]\n\n{prompt}\n\n---\nThis work came in through GOAT from GOAT as worker thread {child_id}."))
        && w.contains("Leave the bot's notes unchanged")
        && w.contains("thread.report_result")
        && w.contains("Personal data rule: read browser memory or history")
}

/// A wake carries the result when the stored wake input has it and the one host-written engine
/// prompt of the run is exactly that input.
pub(super) fn wake_reaches_engine(wake_text: &str, sent: &[String], must: &[&str]) -> bool {
    !wake_text.is_empty()
        && must.iter().all(|m| wake_text.contains(m))
        && sent.len() == 1
        && sent[0] == wake_text
}

/// Criterion 4: The main bot's turn calls MCP thread.start (the fake Codex calls the host's MCP endpoint
/// with the bearer GOAT gave it); the worker finishes; its result wakes the bot into a new run
/// that answers. Returns criterion 6's data dir.
pub(super) fn c4(ctx: &Ctx) -> Result<(Criterion, PathBuf, PathBuf, PathBuf), String> {
    let fx = child_wake_fixture(ctx, true)?;
    let (data, fake, ws) = ctx.dir("c4")?;
    let tp = fake.join("transcript.ndjson");
    write_transcript(
        &tp,
        &fx.header,
        &[fx.parent_session.clone(), fx.worker.clone()],
        &ws,
    )?;
    let env = HostEnv {
        data: &data,
        fake: &fake,
        transcript: &tp,
        max_runs: None,
        hold: false,
    };
    let mut host = Host::start(&env)?;
    let (bot, parent) = start_main_bot(&mut host, &fx.header, &fx.prompt)?;
    host.wait_for("child.started", &parent, |l| l["type"] == "child.started")?;
    let child = child_of(&host, &parent);
    host.subscribe(&child)?;
    if !host.pump(WAIT, |h| h.count(&parent, "run.finished") == 2) {
        return Err("the parent did not finish a second run after the child result".into());
    }
    let plog = host.events(&parent);
    let reported = plog
        .iter()
        .find(|l| l["type"] == "child.reported")
        .cloned()
        .unwrap_or(Value::Null);
    let wake = plog
        .iter()
        .find(|l| l["type"] == "input.accepted" && l["from"]["kind"] == "child")
        .cloned()
        .unwrap_or(Value::Null);
    let runs: Vec<&Value> = plog.iter().filter(|l| l["type"] == "run.started").collect();
    let woken = runs.get(1).is_some_and(|r| {
        r["inputIds"]
            .as_array()
            .is_some_and(|a| a.contains(&wake["inputId"]))
    });
    let run2 = runs
        .get(1)
        .and_then(|r| r["runId"].as_str())
        .unwrap_or("")
        .to_owned();
    let answered = plog.iter().any(|l| {
        l["type"] == "item.completed"
            && l["runId"] == run2.as_str()
            && l["item"]["type"] == "assistant_message"
    });
    let child_done = host.has(&child, |l| {
        l["type"] == "run.finished" && l["outcome"] == "completed"
    });
    let logs = json!({"parent": plog.iter().map(brief).collect::<Vec<_>>(), "worker": host.events(&child).iter().map(brief).collect::<Vec<_>>()});
    host.stop()?;
    let reports = fake_reports(&fake);
    let mm = mismatches(&reports);
    let mcp: Vec<Value> = reports
        .iter()
        .flat_map(|r| r["mcpCalls"].as_array().cloned().unwrap_or_default())
        .collect();
    let wake_text = wake["text"].as_str().unwrap_or("").to_owned();
    let parent_texts = report_texts(&reports, "report-0.json");
    let worker_texts = report_texts(&reports, "report-1.json");
    let prompts_ok = initial_prompts_ok(&parent_texts, &worker_texts, &fx.prompt, &parent, &child);
    let sent = parent_texts.iter().skip(1).cloned().collect::<Vec<_>>();
    let must = [WORKER_RESULT, "finished: completed"];
    let result_delivered =
        reported["summary"] == WORKER_RESULT && wake_reaches_engine(&wake_text, &sent, &must);
    let pass = !child.is_empty()
        && prompts_ok
        && child_done
        && reported["status"] == "completed"
        && result_delivered
        && woken
        && answered
        && mcp.len() == 1
        && mm.is_empty();
    Ok((
        Criterion {
            n: 4,
            title: "Main bot starts a worker with MCP thread.start; the worker's result wakes the bot, which answers",
            pass,
            summary: format!(
                "bot turn called MCP goat_call thread.start on the host ({} call ok); worker finished {}; its answer reached the bot's wake input and run 2's engine prompt word for word: {result_delivered}; bot woke into run 2: {woken}, answered in run 2: {answered}",
                mcp.len(),
                reported["status"].as_str().unwrap_or("?")
            ),
            evidence: json!({"parentThread": parent, "botId": bot, "workerThread": child, "expectedAuthoredText": fx.prompt, "parentInitialPrompt": parent_texts.first(), "workerInitialPrompt": worker_texts.first(), "promptsOk": prompts_ok, "parentNative": fx.parent_native, "note": TASK_NOTE, "workerResult": WORKER_RESULT, "mcpCalls": mcp, "childReported": reported, "wakeInputText": wake_text, "engineReceivedWake": sent, "resultDelivered": result_delivered, "wakeInput": brief(&wake), "logs": logs, "fakeMismatches": mm}),
        },
        data,
        fake,
        tp,
    ))
}

/// Criterion 5: kill -9 while the worker's turn runs (fake holds its completion): after the restart the
/// worker's run is interrupted, nothing is re-sent to its engine, and the bot, waiting on it,
/// wakes with the host's interrupted_by_restart result in a resumed engine session.
pub(super) fn c5(ctx: &Ctx) -> Result<Criterion, String> {
    let fx = child_wake_fixture(ctx, false)?;
    let (resume_rec, _) = ctx.recording("restart_idle_resume")?;
    let resume = sessions(&resume_rec).remove(1);
    let recorded = native_thread(&resume).ok_or("resume session has no thread")?;
    let keep: HashSet<String> = [recorded.clone()].into();
    let mut resume = remap(&resume, 30, &keep);
    replace_str(&mut resume, &recorded, &fx.parent_native);
    host_text(&mut resume, &["finished: interrupted_by_restart"]);
    let (data, fake, ws) = ctx.dir("c5")?;
    let tp = fake.join("transcript.ndjson");
    write_transcript(
        &tp,
        &fx.header,
        &[fx.parent_session.clone(), fx.worker.clone(), resume],
        &ws,
    )?;
    let claims = claim_count(&tp)?;
    let env = HostEnv {
        data: &data,
        fake: &fake,
        transcript: &tp,
        max_runs: None,
        hold: true,
    };
    release(&fake, 1);
    let mut host = Host::start(&env)?;
    let (bot, parent) = start_main_bot(&mut host, &fx.header, &fx.prompt)?;
    host.wait_for("child.started", &parent, |l| l["type"] == "child.started")?;
    let child = child_of(&host, &parent);
    host.subscribe(&child)?;
    host.wait_for("worker run.accepted", &child, |l| {
        l["type"] == "run.accepted"
    })?;
    host.wait_for("parent run.finished", &parent, |l| {
        l["type"] == "run.finished"
    })?;
    let _ = host.pump(Duration::from_millis(300), |_| false);
    if host.has(&child, |l| l["type"] == "run.finished") {
        return Err("the worker finished before the kill (completion hold failed)".into());
    }
    let requests = |fake: &Path| {
        fake_reports(fake)
            .iter()
            .find(|r| r["file"] == "report-1.json")
            .and_then(|r| r["outboundChecked"].as_u64())
            .unwrap_or(0)
    };
    let before = requests(&fake);
    host.kill9();
    std::thread::sleep(Duration::from_millis(1000));
    release(&fake, u64::MAX);
    let mut host = Host::start(&env)?;
    host.subscribe(&parent)?;
    host.subscribe(&child)?;
    let woke = host.pump(WAIT, |h| h.count(&parent, "run.finished") == 2);
    let _ = host.pump(Duration::from_millis(1500), |_| false);
    let plog = host.events(&parent);
    let clog = host.events(&child);
    let interrupted = clog
        .iter()
        .any(|l| l["type"] == "run.finished" && l["outcome"] == "interrupted");
    let child_runs = clog.iter().filter(|l| l["type"] == "run.started").count();
    let reported = plog
        .iter()
        .find(|l| l["type"] == "child.reported")
        .cloned()
        .unwrap_or(Value::Null);
    let wake = plog
        .iter()
        .find(|l| l["type"] == "input.accepted" && l["from"]["kind"] == "child")
        .cloned()
        .unwrap_or(Value::Null);
    let wake_text = wake["text"].as_str().unwrap_or("").to_owned();
    let opens = store_opens(&data);
    host.stop()?;
    let after = requests(&fake);
    let extra_session = fake.join(format!("report-{claims}.json")).exists();
    let reports = fake_reports(&fake);
    let mm = mismatches(&reports);
    let parent_texts = report_texts(&reports, "report-0.json");
    let worker_texts = report_texts(&reports, "report-1.json");
    let prompts_ok = initial_prompts_ok(&parent_texts, &worker_texts, &fx.prompt, &parent, &child);
    let sent = report_texts(&reports, "report-2.json");
    let wake_delivered =
        wake_reaches_engine(&wake_text, &sent, &["finished: interrupted_by_restart"]);
    let not_resent = child_runs == 1 && after == before && !extra_session;
    let pass = prompts_ok
        && interrupted
        && not_resent
        && reported["status"] == "interrupted_by_restart"
        && wake_delivered
        && woke
        && mm.is_empty();
    Ok(Criterion {
        n: 5,
        title: "kill -9 mid-run: the run is interrupted, nothing is re-sent, the waiting bot wakes with 'interrupted by restart'",
        pass,
        summary: format!(
            "after SIGKILL and restart the worker's run ended interrupted: {interrupted}; worker runs {child_runs}, worker engine requests {before} before and {after} after (no re-send, watched 1.5 s after the wake); bot got child.reported {} and woke into a new run: {woke}; its resumed engine session received that wake word for word: {wake_delivered}",
            reported["status"].as_str().unwrap_or("?")
        ),
        evidence: json!({"parentThread": parent, "botId": bot, "workerThread": child, "expectedAuthoredText": fx.prompt, "parentInitialPrompt": parent_texts.first(), "workerInitialPrompt": worker_texts.first(), "promptsOk": prompts_ok, "storeOpenAfterRestart": opens.last(), "childReported": reported, "wakeInputText": wake_text, "engineReceivedWake": sent, "wakeDelivered": wake_delivered, "noResendWatchMs": 1500, "workerRunsStarted": child_runs, "workerEngineRequestsBeforeKill": before, "workerEngineRequestsAfter": after, "extraEngineSession": extra_session, "logs": {"parent": plog.iter().map(brief).collect::<Vec<_>>(), "worker": clog.iter().map(brief).collect::<Vec<_>>()}, "fakeMismatches": mm}),
    })
}
