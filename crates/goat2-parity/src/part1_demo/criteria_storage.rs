use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use goat2_contracts::{card::ThreadKind, log::InputMode};
use serde_json::{Value, json};

use super::fixtures::{median, model_of, read_lines, sessions, turn_text, write_transcript};
use super::host::{
    Host, HostEnv, WAIT, fake_reports, mismatches, normalized_cards, send_input, start_thread,
    store_open_fields, store_opens,
};
use super::{Criterion, Ctx};

const V1_MEASURED: &str = "GOAT 1 = v1 OrchestratorV2 with its SQLite persistence (statev2.sqlite on a file), driven by v1's provider replay harness (crates/goat2-parity/v1-runner, GOAT2_PARITY_MEASURE_BYTES); not a full v1 server";

/// Criterion 6: On criterion 4's data dir: cards before, delete cards.sqlite (+ WAL/SHM), restart; the
/// store reports a rebuilt index and the cards are the same (cardSeq and epoch excluded).
pub(super) fn c6(data: &Path, fake: &Path, tp: &Path) -> Result<Criterion, String> {
    let env = HostEnv {
        data,
        fake,
        transcript: tp,
        max_runs: None,
        hold: false,
    };
    let mut host = Host::start(&env)?;
    if !host.pump(WAIT, |h| h.cards_caught_up.is_some()) {
        return Err("no cards before deleting the index".into());
    }
    let before = normalized_cards(&host);
    host.stop()?;
    let folders = std::fs::read_dir(data.join("threads"))
        .map(|d| d.count())
        .unwrap_or(0);
    let mut removed = Vec::new();
    for f in ["cards.sqlite", "cards.sqlite-wal", "cards.sqlite-shm"] {
        if std::fs::remove_file(data.join(f)).is_ok() {
            removed.push(f);
        }
    }
    let mut host = Host::start(&env)?;
    if !host.pump(WAIT, |h| h.cards_caught_up.is_some()) {
        return Err("no cards after the rebuild".into());
    }
    let after = normalized_cards(&host);
    host.stop()?;
    let open = store_opens(data).last().cloned().unwrap_or(Value::Null);
    let index = store_open_fields(&open)["index"].clone();
    let rebuilt = index.to_string().to_lowercase().contains("rebuilt");
    let keys: std::collections::BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    let differ: Vec<String> = keys
        .into_iter()
        .filter(|k| before.get(*k) != after.get(*k))
        .cloned()
        .collect();
    let pass =
        removed.contains(&"cards.sqlite") && rebuilt && differ.is_empty() && !before.is_empty();
    Ok(Criterion {
        n: 6,
        title: "Delete cards.sqlite; the restart rebuilds the index from the thread folders with the same cards",
        pass,
        summary: format!(
            "{folders} thread folders; removed {removed:?}; store_open index {index}; {} cards before, {} after, {} differ",
            before.len(),
            after.len(),
            differ.len()
        ),
        evidence: json!({"threadFolders": folders, "removed": removed, "storeOpen": open, "cardsBefore": before, "cardsAfter": after, "differing": differ}),
    })
}

fn folder_bytes(dir: &Path) -> (u64, BTreeMap<String, u64>) {
    let mut files = BTreeMap::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if let Ok(m) = e.metadata()
            && m.is_file()
        {
            files.insert(e.file_name().to_string_lossy().into_owned(), m.len());
        }
    }
    let counted = files.get("goat.jsonl").copied().unwrap_or(0)
        + files.get("card.json").copied().unwrap_or(0);
    (counted, files)
}

/// Wait until card.json has applied every log line seen (card writes are batched).
fn wait_card_flushed(host: &mut Host, folder: &Path, thread: &str) -> bool {
    let card_seq = |p: &Path| {
        std::fs::read(p.join("card.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v["card"]["appliedSeq"].as_u64())
    };
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        let _ = host.pump(Duration::from_millis(200), |_| false);
        let last = host.logs.get(thread).and_then(|m| m.keys().last().copied());
        if last.is_some() && card_seq(folder) == last {
            return true;
        }
    }
    false
}

/// Criterion 7: Bytes stored per turn for the same two-turn v1 recording. GOAT 2: the thread folder's
/// goat.jsonl + card.json after each turn (turn 1 includes creating the folder). GOAT 1: the
/// recording through v1 OrchestratorV2 on a file database, replayed with 0, 1 and 2 turns,
/// statev2.sqlite + WAL after a TRUNCATE checkpoint (turn 1 includes creating the thread).
/// GOAT 1 here is v1's orchestration and persistence layer driven by its own replay harness, not
/// a full v1 server (no web socket clients, projections served to a UI, or provider processes).
pub(super) fn c7(ctx: &Ctx) -> Result<Criterion, String> {
    let scen = ctx
        .scenarios
        .parent()
        .ok_or("no crate dir")?
        .join("part1-demo/bytes_multi_turn");
    let rec = read_lines(&scen.join("transcripts/codex.ndjson"))?;
    let texts = turn_text(&sessions(&rec)[0]);
    let (data, fake, ws) = ctx.dir("c7")?;
    let tp = fake.join("transcript.ndjson");
    write_transcript(&tp, &rec[0], &sessions(&rec), &ws)?;
    let env = HostEnv {
        data: &data,
        fake: &fake,
        transcript: &tp,
        max_runs: None,
        hold: false,
    };
    let mut host = Host::start(&env)?;
    let t = start_thread(
        &mut host,
        "c7",
        ThreadKind::User,
        None,
        &model_of(&rec[0]),
        &ws,
        Some(&texts[0]),
    )?;
    host.subscribe(&t)?;
    host.wait_for("run.finished", &t, |l| l["type"] == "run.finished")?;
    let folder = data.join("threads").join(&t);
    let flushed1 = wait_card_flushed(&mut host, &folder, &t);
    let (b1, files1) = folder_bytes(&folder);
    send_input(&mut host, "c7-2", &t, &texts[1], InputMode::Followup)?;
    if !host.pump(WAIT, |h| h.count(&t, "run.finished") == 2) {
        return Err("second turn did not finish".into());
    }
    let flushed2 = wait_card_flushed(&mut host, &folder, &t);
    let (b2, files2) = folder_bytes(&folder);
    let lines = host.logs.get(&t).map_or(0, |m| m.len());
    host.stop()?;
    let mm = mismatches(&fake_reports(&fake));
    let goat2 = [b1 as f64, b2 as f64 - b1 as f64];
    let mut v1 = Value::Null;
    let mut v1_turns: Option<[f64; 2]> = None;
    if let Some(root) = &ctx.v1_root {
        let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("v1-runner/run-v1.sh");
        let mut sizes = Vec::new();
        let mut s = Vec::new();
        for n in 0..=2 {
            let out = ctx.root.join(format!("c7-v1-bytes-{n}.json"));
            let trace = ctx.root.join(format!("c7-v1-trace-{n}.json"));
            let log = std::fs::File::create(ctx.root.join(format!("c7-v1-{n}.log")))
                .map_err(|e| e.to_string())?;
            let status = crate::locked::status(
                Command::new("sh")
                    .arg(&script)
                    .arg("--v1-root")
                    .arg(root)
                    .arg("--scenario")
                    .arg(&scen)
                    .arg("--out")
                    .arg(&trace)
                    .env("GOAT2_PARITY_MEASURE_BYTES", &out)
                    .env("GOAT2_PARITY_MEASURE_SENDS", n.to_string())
                    .stdout(Stdio::null())
                    .stderr(log),
            )
            .map_err(|e| e.to_string())?;
            let read_json = |p: &Path| -> Value {
                std::fs::read(p)
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok())
                    .unwrap_or(Value::Null)
            };
            let m = read_json(&out);
            if !status.success() {
                return Err(format!("v1 measurement with {n} turns failed ({status})"));
            }
            let bytes = v1_size(&m, &read_json(&trace), n)
                .map_err(|e| format!("v1 measurement with {n} turns: {e}"))?;
            s.push(bytes as f64);
            sizes.push(m);
        }
        v1_turns = Some([s[1] - s[0], s[2] - s[1]]);
        v1 = json!({"measurements": sizes, "perTurnBytes": [s[1] - s[0], s[2] - s[1]], "what": V1_MEASURED, "note": "page-granular (4096-byte pages); turn 1 includes creating the thread; each measurement counts only after its replay trace is complete (one accepted input and one finished run per replayed turn) and its WAL checkpoint was not busy"});
    }
    let g2m = median(goat2.to_vec());
    let (pass, summary) = match v1_turns {
        Some(v) => {
            let v1m = median(v.to_vec());
            (
                flushed1 && flushed2 && mm.is_empty() && g2m > 0.0,
                format!(
                    "median bytes per turn: GOAT 1 {v1m:.0} (statev2.sqlite + WAL after checkpoint, from v1's orchestration and persistence layer in its replay harness, not a full v1 server; turns {:.0}, {:.0}), GOAT 2 {g2m:.0} (goat.jsonl + card.json from the real host; turns {:.0}, {:.0}); GOAT 1 / GOAT 2 = {:.1}x",
                    v[0],
                    v[1],
                    goat2[0],
                    goat2[1],
                    v1m / g2m
                ),
            )
        }
        None => (
            false,
            format!("GOAT 2 median {g2m:.0} bytes per turn; GOAT 1 NOT RUN (no --v1-root)"),
        ),
    };
    Ok(Criterion {
        n: 7,
        title: "Bytes stored per turn, same conversation on GOAT 1 and GOAT 2",
        pass,
        summary,
        evidence: json!({"recording": "apps/server/src/orchestration-v2/testkit/fixtures/multi_turn/codex_transcript.ndjson (v1 916b5ccc), two user turns", "goat2": {"thread": t, "perTurnBytes": goat2, "afterTurn1": files1, "afterTurn2": files2, "logLines": lines, "cardFlushed": [flushed1, flushed2], "counted": "goat.jsonl + card.json; turn 1 includes creating the thread folder"}, "goat1": v1, "fakeMismatches": mm}),
    })
}

/// One v1 byte measurement counts only when its replay passed: the trace is complete with one
/// accepted input and one finished (done) run per replayed turn, the size file names that many
/// turns and real sizes, and the TRUNCATE checkpoint was not busy (so the database file holds
/// every committed page). Returns database + WAL bytes.
pub(super) fn v1_size(m: &Value, trace: &Value, turns: usize) -> Result<u64, String> {
    if m["sends"].as_u64() != Some(turns as u64) {
        return Err(format!("size file names {} turns", m["sends"]));
    }
    let db = m["dbBytes"]
        .as_u64()
        .filter(|b| *b > 0)
        .ok_or("no database size")?;
    let wal = m["walBytes"].as_u64().ok_or("no WAL size")?;
    if m["checkpoint"]["busy"].as_u64() != Some(0) {
        return Err(format!(
            "WAL checkpoint busy or missing: {}",
            m["checkpoint"]
        ));
    }
    if trace["outcome"]["outcome"] != "ok" || trace["incomplete"] != false {
        return Err(format!(
            "replay trace not complete: outcome {}, incomplete {}",
            trace["outcome"], trace["incomplete"]
        ));
    }
    let events = trace["events"]
        .as_array()
        .ok_or("replay trace has no events")?;
    let count = |pred: &dyn Fn(&Value) -> bool| events.iter().filter(|e| pred(e)).count();
    let accepted = count(&|e| e["kind"] == "input.accepted");
    let done = count(&|e| e["kind"] == "run.finished" && e["status"] == "done");
    if accepted != turns || done != turns {
        return Err(format!(
            "replay trace has {accepted} accepted inputs and {done} finished runs for {turns} turns"
        ));
    }
    Ok(db + wal)
}
