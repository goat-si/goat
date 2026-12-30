use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use goat2_contracts::{card::ThreadKind, log::InputMode};
use serde_json::{Value, json};

use super::atime::{access_times_work, age_logs, copy_tree, logs_read, machine};
use super::fixtures::{brief, median, model_of, remap, sessions, turn_text, write_transcript};
use super::host::{
    Host, HostEnv, WAIT, fake_reports, main_bot, mismatches, ms, release, running_queued,
    send_input, start_thread, store_open_fields, store_opens, user_start,
};
use super::{Criterion, Ctx};

/// Criterion 1 thresholds. "Near equal": the 1,000-thread median time to the first cards frame is
/// within NEAR_EQUAL_MS of the 10-thread one (100 ms, the usual limit for a response to feel
/// instant). "Reads only cards": no start reads more goat.jsonl files than the host's fixed bound
/// for rebuilding send de-duplication from recent threads (crates/goat2-host/src/core/commands.rs
/// rebuild_dedupe, 50), so what a start reads does not grow with the number of threads.
pub(super) const NEAR_EQUAL_MS: f64 = 100.0;
pub(super) const STARTUP_LOG_BOUND: u64 = 50;
/// Runs left open by the crash in criterion 1's second case (owner: reads may grow by these only).
const OPEN_RUNS: usize = 5;
/// Clean-shutdown restarts per thread count in criterion 1, taken in alternating pairs.
const RESTART_PAIRS: usize = 7;

/// One start of the host: every goat.jsonl aged first; once the first cards arrive, file access
/// times tell which logs the start read (the host settles and rebuilds before its ready line).
fn measure_start(env: &HostEnv, fixture_ids: &HashSet<&str>) -> Result<Value, String> {
    let logs = age_logs(env.data)?;
    let mut host = Host::start(env)?;
    if !host.pump(WAIT, |h| h.cards_caught_up.is_some()) {
        return Err(format!("{}: no cards_caught_up", env.data.display()));
    }
    let read = logs_read(env.data)?;
    let start = json!({
        "readyMs": host.ready_ms,
        "logs": logs,
        "logsRead": read.len(),
        "logsReadSample": read.iter().take(5).collect::<Vec<_>>(),
        "firstCardsFrameMs": ms(host.first_card.unwrap() - host.spawned),
        "cardsCaughtUpMs": ms(host.cards_caught_up.unwrap() - host.spawned),
        "cards": host.cards.len(),
        "createdThreadCards": host.cards.keys().filter(|id| fixture_ids.contains(id.as_str())).count(),
    });
    host.stop()?;
    let open = store_opens(env.data).last().cloned().unwrap_or(Value::Null);
    let report = store_open_fields(&open);
    Ok(
        json!({"start": start, "storeOpen": {"threads": report["threads"], "logsOpened": report["logsOpened"], "settled": report["settled"].as_array().map_or(0, Vec::len), "settledRuns": report["settled"], "index": report["index"], "timings": report["timings"]}}),
    )
}

fn median_of(samples: &[Value], key: &str) -> f64 {
    median(
        samples
            .iter()
            .map(|s| s["start"][key].as_f64().unwrap_or(f64::NAN))
            .collect(),
    )
}

fn most_read(samples: &[Value]) -> u64 {
    samples
        .iter()
        .map(|s| s["start"]["logsRead"].as_u64().unwrap_or(u64::MAX))
        .max()
        .unwrap_or(u64::MAX)
}

/// Criterion 1: Startup reads only cards: time to the first cards frame with 1,000 threads vs 10, five
/// restarts each after a clean shutdown, and five starts of the 1,000 threads after a SIGKILL that
/// left 5 runs open. Which goat.jsonl files each start reads is measured from file access times
/// (every log aged before the start; read ones have a newer time once the first cards arrive; the
/// host settles and rebuilds before its ready line). The store's own startup report
/// (logs/stalls.ndjson store_open logsOpened) is recorded too, but it counts only the store's open.
pub(super) fn c1(ctx: &Ctx) -> Result<Criterion, String> {
    if !access_times_work(&ctx.root)? {
        return Err("this volume does not record reads in file access times, so the goat.jsonl files a start reads cannot be measured".into());
    }
    let machine_before = machine();
    let (simple, _) = ctx.recording("simple_turn")?;
    let model = model_of(&simple[0]);
    let mut evidence = serde_json::Map::new();
    let mut first = BTreeMap::new();
    let mut reads = BTreeMap::new();
    let mut ok = true;
    // Create both data sets first, then restart them alternately (10, 1,000, 10, 1,000, ...), so a
    // change in machine load hits both sides alike; "near equal" is the median of the paired
    // differences (review r3: back-to-back sets let a load swing decide the comparison).
    struct Set {
        n: usize,
        data: PathBuf,
        fake: PathBuf,
        ws: PathBuf,
        tp: PathBuf,
        refused: usize,
        ids: Vec<String>,
        create_ms: f64,
    }
    let mut sets = Vec::new();
    for n in [10usize, 1000] {
        let (data, fake, ws) = ctx.dir(&format!("c1-{n}"))?;
        let tp = fake.join("transcript.ndjson");
        write_transcript(&tp, &simple[0], &sessions(&simple), &ws)?;
        let env = HostEnv {
            data: &data,
            fake: &fake,
            transcript: &tp,
            max_runs: None,
            hold: false,
        };
        let mut host = Host::start(&env)?;
        let created = Instant::now();
        for chunk in (0..n).collect::<Vec<_>>().chunks(100) {
            for i in chunk {
                host.send_frame(&user_start(
                    &format!("c1-{i}"),
                    format!("startup thread {i}"),
                    &model,
                    &ws,
                    None,
                ))?;
            }
            let want: Vec<String> = chunk.iter().map(|i| format!("c1-{i}")).collect();
            if !host.pump(WAIT, |h| want.iter().all(|r| h.results.contains_key(r))) {
                return Err(format!("creating {n} threads timed out"));
            }
        }
        let refused = host.results.values().filter(|r| r["ok"] != true).count();
        let ids: Vec<String> = (0..n)
            .filter_map(|i| {
                host.results[&format!("c1-{i}")]["value"]["threadId"]
                    .as_str()
                    .map(str::to_owned)
            })
            .collect();
        let create_ms = ms(created.elapsed());
        // A clean shutdown: stdin closes and the host exits by itself.
        host.stop()?;
        sets.push(Set {
            n,
            data,
            fake,
            ws,
            tp,
            refused,
            ids,
            create_ms,
        });
    }
    let mut samples: Vec<Vec<Value>> = vec![Vec::new(), Vec::new()];
    for _ in 0..RESTART_PAIRS {
        for (k, s) in sets.iter().enumerate() {
            let env = HostEnv {
                data: &s.data,
                fake: &s.fake,
                transcript: &s.tp,
                max_runs: None,
                hold: false,
            };
            let fixture_ids = s.ids.iter().map(String::as_str).collect();
            samples[k].push(measure_start(&env, &fixture_ids)?);
        }
    }
    let paired: Vec<f64> = samples[0]
        .iter()
        .zip(&samples[1])
        .map(|(small, large)| {
            large["start"]["firstCardsFrameMs"]
                .as_f64()
                .unwrap_or(f64::NAN)
                - small["start"]["firstCardsFrameMs"]
                    .as_f64()
                    .unwrap_or(f64::NAN)
        })
        .collect();
    let paired_median = median(paired.clone());
    for (s, samples) in sets.iter().zip(&samples) {
        let n = s.n;
        let all_cards = samples
            .iter()
            .all(|x| x["start"]["createdThreadCards"].as_u64() == Some(n as u64));
        let store_card_only = samples
            .iter()
            .all(|x| x["storeOpen"]["logsOpened"].as_u64() == Some(0));
        ok &= s.refused == 0 && all_cards && s.ids.len() == n;
        reads.insert(n, most_read(samples));
        first.insert(n, median_of(samples, "firstCardsFrameMs"));
        evidence.insert(format!("threads{n}"), json!({"shutdown": "clean", "created": n, "refused": s.refused, "createMs": s.create_ms, "restarts": samples, "medianReadyMs": median_of(samples, "readyMs"), "medianFirstCardsFrameMs": first[&n], "medianCardsCaughtUpMs": median_of(samples, "cardsCaughtUpMs"), "medianStoreOpenTotalMs": median(samples.iter().map(|x| x["storeOpen"]["timings"]["totalMs"].as_f64().unwrap_or(f64::NAN)).collect()), "everyCardRead": all_cards, "storeOpenOpenedNoLog": store_card_only, "mostLogsReadAtOneStart": reads[&n]}));
    }
    evidence.insert("pairedFirstCardsDifferenceMs".into(), json!({"order": "10 then 1,000 threads, alternately", "differences": paired, "median": paired_median}));
    let big_set = sets.pop().ok_or("no 1,000-thread data")?;
    let big = Some((big_set.data, big_set.ws, big_set.ids));
    // The second case: the same 1,000 threads, 5 of them with a run open when the host is killed
    // (SIGKILL, no settling). Each of 5 starts runs on a fresh copy of that crashed data dir, so
    // every start finds the 5 open runs.
    let (big_data, big_ws, ids) = big.ok_or("no 1,000-thread data")?;
    let (cdata, cfake, _) = ctx.dir("c1-crash")?;
    std::fs::remove_dir_all(&cdata).map_err(|e| e.to_string())?;
    copy_tree(&big_data, &cdata)?;
    let base = sessions(&simple).remove(0);
    let prompt = turn_text(&base).remove(0);
    let copies: Vec<Vec<Value>> = (1..=OPEN_RUNS as u32)
        .map(|c| remap(&base, 50 + c, &HashSet::new()))
        .collect();
    let ctp = cfake.join("transcript.ndjson");
    write_transcript(&ctp, &simple[0], &copies, &big_ws)?;
    let crash_env = HostEnv {
        data: &cdata,
        fake: &cfake,
        transcript: &ctp,
        // No fixed cap: the host admits runs while its pressure is not critical (goat2 8389a75,
        // GOAT2_MAX_RUNS is 1..=4 now, so it cannot hold 5 open runs).
        max_runs: None,
        hold: true,
    };
    let mut host = Host::start(&crash_env)?;
    let targets: Vec<String> = ids.iter().take(OPEN_RUNS).cloned().collect();
    for (k, t) in targets.iter().enumerate() {
        send_input(
            &mut host,
            &format!("c1-open-{k}"),
            t,
            &prompt,
            InputMode::Followup,
        )?;
        host.subscribe(t)?;
    }
    if !host.pump(WAIT, |h| {
        targets
            .iter()
            .all(|t| h.has(t, |l| l["type"] == "run.accepted"))
    }) {
        return Err("the 5 runs to leave open did not start (the host queues new runs while its pressure is critical; see the host_status frame)".into());
    }
    host.kill9();
    release(&cfake, u64::MAX);
    std::thread::sleep(Duration::from_millis(500));
    let fixture_ids = ids.iter().map(String::as_str).collect();
    let mut crash = Vec::new();
    for k in 0..5 {
        let sdir = ctx.root.join(format!("c1-crash-start-{k}"));
        let (sdata, sfake) = (sdir.join("data"), sdir.join("fake"));
        copy_tree(&cdata, &sdata)?;
        std::fs::create_dir_all(&sfake).map_err(|e| e.to_string())?;
        let env = HostEnv {
            data: &sdata,
            fake: &sfake,
            transcript: &ctp,
            max_runs: None,
            hold: false,
        };
        crash.push(measure_start(&env, &fixture_ids)?);
    }
    let crash_read = most_read(&crash);
    let crash_settled = crash.iter().all(|s| {
        let settled = s["storeOpen"]["settledRuns"].as_array();
        s["start"]["createdThreadCards"].as_u64() == Some(1000)
            && settled.is_some_and(|runs| {
                runs.len() == OPEN_RUNS
                    && targets.iter().all(|id| {
                        runs.iter()
                            .any(|r| r["threadId"] == *id && r["outcome"] == "interrupted")
                    })
            })
    });
    let crash_ok = crash_settled && crash_read <= STARTUP_LOG_BOUND + OPEN_RUNS as u64;
    evidence.insert("threads1000OpenRuns5".into(), json!({"shutdown": "SIGKILL with 5 runs open", "openRunThreads": targets, "restarts": crash, "mostLogsReadAtOneStart": crash_read, "medianFirstCardsFrameMs": median_of(&crash, "firstCardsFrameMs"), "everyStartSettledTheOpenRuns": crash_settled, "withinReadLimit": crash_read <= STARTUP_LOG_BOUND + OPEN_RUNS as u64}));
    let (a, b) = (first[&10], first[&1000]);
    let near = paired_median <= NEAR_EQUAL_MS;
    let read_1000 = reads[&1000];
    let card_only = read_1000 <= STARTUP_LOG_BOUND;
    evidence.insert("machine".into(), json!({"before": machine_before, "after": machine(), "note": "absolute times are reported, not gated"}));
    evidence.insert("rule".into(), json!(format!("pass (owner-approved): after a clean shutdown, every restart shows every created thread's card and no start with 1,000 threads reads more than {STARTUP_LOG_BOUND} goat.jsonl files (file access times; the host's fixed bound for rebuilding send de-duplication, crates/goat2-host/src/core/commands.rs rebuild_dedupe); after a SIGKILL with {OPEN_RUNS} of the 1,000 threads mid-run, every start settles those {OPEN_RUNS} runs and reads at most {STARTUP_LOG_BOUND} + {OPEN_RUNS} logs (reads grow only with threads that need settling); and, over {RESTART_PAIRS} alternating restart pairs (10 then 1,000 threads), the median of the paired differences in time from spawning the host to its first cards frame is within {NEAR_EQUAL_MS} ms")));
    evidence.insert("note".into(), json!("store_open logsOpened counts only the store's own open; the access times also count what goat2-host's start reads to settle runs and child results (crates/goat2-host/src/core/settle.rs) and to rebuild send de-duplication (commands.rs rebuild_dedupe)."));
    Ok(Criterion {
        n: 1,
        title: "Startup reads only cards; 1,000 threads start about as fast as 10",
        pass: ok && near && card_only && crash_ok,
        summary: format!(
            "spawn to first cards frame after a clean shutdown ({RESTART_PAIRS} alternating restart pairs): median 10 threads {a:.1} ms, 1,000 threads {b:.1} ms, median paired difference +{paired_median:.1} ms (limit +{NEAR_EQUAL_MS} ms); goat.jsonl files read at start (most of any start): 10 threads {}, 1,000 threads {read_1000} (limit {STARTUP_LOG_BOUND}), 1,000 threads after a SIGKILL with {OPEN_RUNS} runs open {crash_read} (limit {}; all {OPEN_RUNS} open runs settled at every start: {crash_settled}); machine {} {} cpus, load {}",
            reads[&10],
            STARTUP_LOG_BOUND + OPEN_RUNS as u64,
            machine_before["model"]
                .as_str()
                .unwrap_or(std::env::consts::ARCH),
            machine_before["cpus"],
            machine_before["loadAverage"].as_str().unwrap_or("?"),
        ),
        evidence: Value::Object(evidence),
    })
}

/// Criterion 2: Three threads sent at once with a run cap of 2 (GOAT2_MAX_RUNS=2): two run, one waits, as
/// the cards stream shows. The fake holds each turn open until released.
pub(super) fn c2(ctx: &Ctx) -> Result<Criterion, String> {
    let (simple, _) = ctx.recording("simple_turn")?;
    let base = sessions(&simple).remove(0);
    let prompt = turn_text(&base).remove(0);
    let (data, fake, ws) = ctx.dir("c2")?;
    let tp = fake.join("transcript.ndjson");
    let copies: Vec<Vec<Value>> = (1..=3).map(|c| remap(&base, c, &HashSet::new())).collect();
    write_transcript(&tp, &simple[0], &copies, &ws)?;
    let env = HostEnv {
        data: &data,
        fake: &fake,
        transcript: &tp,
        max_runs: Some(2),
        hold: true,
    };
    let mut host = Host::start(&env)?;
    let model = model_of(&simple[0]);
    for i in 0..3 {
        host.send_frame(&user_start(
            &format!("c2-{i}"),
            format!("cap thread {i}"),
            &model,
            &ws,
            Some(prompt.clone()),
        ))?;
    }
    if !host.pump(WAIT, |h| {
        (0..3).all(|i| h.results.contains_key(&format!("c2-{i}")))
    }) {
        return Err("start_thread results timed out".into());
    }
    let ids: Vec<String> = (0..3)
        .map(|i| {
            host.results[&format!("c2-{i}")]["value"]["threadId"]
                .as_str()
                .unwrap_or("")
                .to_owned()
        })
        .collect();
    for id in &ids {
        host.subscribe(id)?;
    }
    let seen = host.pump(WAIT, |h| running_queued(h, &ids) == (2, 1));
    let snapshot: BTreeMap<String, Value> = ids
        .iter()
        .map(|i| {
            (
                i.clone(),
                host.cards
                    .get(i)
                    .map(|c| json!({"status": c["status"], "appliedSeq": c["appliedSeq"], "cardSeq": c["cardSeq"]}))
                    .unwrap_or(Value::Null),
            )
        })
        .collect();
    // The log as the host streamed it at that moment (input.accepted / run.started per thread).
    let logs_then: BTreeMap<String, Vec<Value>> = ids
        .iter()
        .map(|i| (i.clone(), host.events(i).iter().map(brief).collect()))
        .collect();
    let _ = host.pump(Duration::from_millis(500), |_| false);
    let still = running_queued(&host, &ids) == (2, 1);
    release(&fake, u64::MAX);
    let done = host.pump(WAIT, |h| {
        ids.iter().all(|i| h.count(i, "run.finished") == 1)
            && ids
                .iter()
                .all(|i| h.cards.get(i).is_some_and(|c| c["status"] == "idle"))
    });
    let mut current: BTreeMap<String, String> = BTreeMap::new();
    let mut max_running = 0;
    for (_, id, st) in &host.status_trail {
        if ids.contains(id) {
            current.insert(id.clone(), st.clone());
            max_running = max_running.max(current.values().filter(|s| *s == "running").count());
        }
    }
    let completed = ids.iter().all(|i| {
        host.has(i, |l| {
            l["type"] == "run.finished" && l["outcome"] == "completed"
        })
    });
    let trail: Vec<Value> = host
        .status_trail
        .iter()
        .filter(|(_, id, _)| ids.contains(id))
        .map(|(t, id, st)| json!({"ms": t, "thread": id, "status": st}))
        .collect();
    host.stop()?;
    let reports = fake_reports(&fake);
    let mm = mismatches(&reports);
    let pass = seen && still && done && completed && max_running == 2 && mm.is_empty();
    Ok(Criterion {
        n: 2,
        title: "Three threads at once with cap 2: two Running, one Waiting",
        pass,
        summary: format!(
            "cards stream: {} (2 running + 1 waiting, status queued){}; most running at once {max_running}; all 3 then finished completed: {completed}",
            if seen { "seen" } else { "NOT seen" },
            if still { ", held 500 ms" } else { "" }
        ),
        evidence: json!({"cap": 2, "snapshotWhenTwoRunOneWaits": snapshot, "streamedLogAtSnapshot": logs_then, "heldAfter500ms": still, "maxRunningAtOnce": max_running, "allCompleted": completed, "statusTrail": trail, "fakeMismatches": mm, "fakeReports": reports}),
    })
}

/// Criterion 3: A message into a running thread, sent with the card's followUpMode as the composer does:
/// a person steers, a bot requests followup but is effectively steered, and an explicit
/// followup on a non-bot starts a second run.
pub(super) fn c3(ctx: &Ctx) -> Result<Criterion, String> {
    let (steer_rec, steer_texts) = ctx.recording("live_steer_applied")?;
    let (queue_rec, queue_texts) = ctx.recording("followup_queued_in_order")?;
    let person = sessions(&steer_rec).remove(0);
    let mut bot = remap(&sessions(&steer_rec).remove(0), 40, &HashSet::new());
    // The bot fast tier decorates its first human input; compare the entire engine input.
    let hint = "[Quick message: if this conversation already answers it, reply now with one goat_send_to_user {kind: \"result\"} and no other tool calls.]";
    for record in &mut bot {
        if record["type"] == "expect_outbound" && record["frame"]["method"] == "turn/start" {
            record["frame"]["params"]["input"][0]["text"] =
                json!(format!("{hint}\n\n{}", steer_texts[0]));
        }
    }
    let queued = remap(&sessions(&queue_rec).remove(0), 41, &HashSet::new());
    let (data, fake, ws) = ctx.dir("c3")?;
    let tp = fake.join("transcript.ndjson");
    write_transcript(&tp, &steer_rec[0], &[person, bot, queued], &ws)?;
    let env = HostEnv {
        data: &data,
        fake: &fake,
        transcript: &tp,
        max_runs: None,
        hold: true,
    };
    let mut host = Host::start(&env)?;
    let p = start_thread(
        &mut host,
        "c3-person",
        ThreadKind::User,
        None,
        &model_of(&steer_rec[0]),
        &ws,
        Some(&steer_texts[0]),
    )?;
    host.subscribe(&p)?;
    host.wait_for("run.accepted", &p, |l| l["type"] == "run.accepted")?;
    if !host.pump(WAIT, |h| {
        h.cards
            .get(&p)
            .is_some_and(|c| c["followUpMode"] == "steer")
    }) {
        return Err("person's steer card did not arrive".into());
    }
    let person_mode = host.cards[&p]["followUpMode"].clone();
    let sent = send_input(
        &mut host,
        "c3-person-2",
        &p,
        &steer_texts[1],
        InputMode::Steer,
    )?;
    let input = sent["inputId"].as_str().unwrap_or("").to_owned();
    host.wait_for("input.delivered", &p, |l| {
        l["type"] == "input.delivered" && l["inputId"] == input.as_str()
    })?;
    release(&fake, 1);
    host.wait_for("run.finished", &p, |l| l["type"] == "run.finished")?;
    let person_delivery = host
        .events(&p)
        .into_iter()
        .find(|l| l["type"] == "input.delivered" && l["inputId"] == input.as_str())
        .unwrap_or(Value::Null);
    let person_runs = host.count(&p, "run.started");
    let bot_id = main_bot(&mut host)?;
    let b = start_thread(
        &mut host,
        "c3-bot",
        ThreadKind::Bot,
        Some(&bot_id),
        &model_of(&steer_rec[0]),
        &ws,
        Some(&steer_texts[0]),
    )?;
    host.subscribe(&b)?;
    host.wait_for("run.accepted", &b, |l| l["type"] == "run.accepted")?;
    if !host.pump(WAIT, |h| {
        h.cards
            .get(&b)
            .is_some_and(|c| c["followUpMode"] == "followup")
    }) {
        return Err("bot's followup card did not arrive".into());
    }
    let bot_mode = host.cards[&b]["followUpMode"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let sent = send_input(
        &mut host,
        "c3-bot-2",
        &b,
        &steer_texts[1],
        InputMode::Followup,
    )?;
    let bot_input = sent["inputId"].as_str().unwrap_or("").to_owned();
    host.wait_for("bot input.delivered", &b, |l| {
        l["type"] == "input.delivered" && l["inputId"] == bot_input.as_str()
    })?;
    let bot_accepted = host
        .events(&b)
        .into_iter()
        .find(|l| l["type"] == "input.accepted" && l["inputId"] == bot_input.as_str())
        .unwrap_or(Value::Null);
    let bot_delivery = host
        .events(&b)
        .into_iter()
        .find(|l| l["type"] == "input.delivered" && l["inputId"] == bot_input.as_str())
        .unwrap_or(Value::Null);
    release(&fake, 2);
    host.wait_for("bot run.finished", &b, |l| l["type"] == "run.finished")?;

    let q = start_thread(
        &mut host,
        "c3-queued",
        ThreadKind::User,
        None,
        &model_of(&queue_rec[0]),
        &ws,
        Some(&queue_texts[0]),
    )?;
    host.subscribe(&q)?;
    host.wait_for("queued run.accepted", &q, |l| l["type"] == "run.accepted")?;
    let sent = send_input(
        &mut host,
        "c3-queued-2",
        &q,
        &queue_texts[1],
        InputMode::Followup,
    )?;
    let queued_input = sent["inputId"].as_str().unwrap_or("").to_owned();
    host.wait_for("queued input.accepted", &q, |l| {
        l["type"] == "input.accepted" && l["inputId"] == queued_input.as_str()
    })?;
    release(&fake, 4);
    if !host.pump(WAIT, |h| h.count(&q, "run.finished") == 2) {
        return Err("queued thread: second run did not finish".into());
    }
    let queued_runs: Vec<Value> = host
        .events(&q)
        .into_iter()
        .filter(|l| l["type"] == "run.started")
        .collect();
    let second_takes_it = queued_runs
        .get(1)
        .is_some_and(|r| r["inputIds"] == json!([queued_input]));
    let person_log: Vec<Value> = host.events(&p).iter().map(brief).collect();
    let bot_log: Vec<Value> = host.events(&b).iter().map(brief).collect();
    let queue_log: Vec<Value> = host.events(&q).iter().map(brief).collect();
    let bot_runs = host.count(&b, "run.started");
    let bot_completed = host.has(&b, |l| {
        l["type"] == "run.finished" && l["outcome"] == "completed"
    });
    let queue_completed = host
        .events(&q)
        .iter()
        .filter(|l| l["type"] == "run.finished" && l["outcome"] == "completed")
        .count()
        == 2;
    host.stop()?;
    let reports = fake_reports(&fake);
    let mm = mismatches(&reports);
    let consumed = reports.len() == 3
        && reports.iter().all(|r| {
            r["significantTotal"]
                .as_u64()
                .is_some_and(|n| n > 0 && r["significantConsumed"].as_u64() == Some(n))
        });
    let person_ok = person_mode == "steer"
        && person_delivery["as"] == "steer"
        && person_delivery["outcome"] == "accepted"
        && person_runs == 1;
    let bot_ok = bot_mode == "followup"
        && bot_accepted["mode"] == "steer"
        && bot_delivery["as"] == "steer"
        && bot_delivery["outcome"] == "accepted"
        && bot_runs == 1
        && bot_completed;
    Ok(Criterion {
        n: 3,
        title: "Running thread input: person steer, bot followup overridden to steer, explicit user followup queued",
        pass: person_ok
            && bot_ok
            && second_takes_it
            && queue_completed
            && mm.is_empty()
            && consumed,
        summary: format!(
            "person default {person_mode}: accepted steer in {person_runs} run; bot default {bot_mode}, requested followup, recorded mode {}, effective {} ({}), {bot_runs} completed run: {bot_completed}; user explicit followup starts second run: {second_takes_it}, both completed: {queue_completed}",
            bot_accepted["mode"], bot_delivery["as"], bot_delivery["outcome"]
        ),
        evidence: json!({"person": {"thread": p, "followUpMode": person_mode, "delivery": person_delivery, "runs": person_runs, "log": person_log}, "bot": {"thread": b, "botId": bot_id, "followUpMode": bot_mode, "requestedMode": "followup", "recordedInput": brief(&bot_accepted), "delivery": bot_delivery, "runs": bot_runs, "completed": bot_completed, "log": bot_log}, "queuedUser": {"thread": q, "requestedMode": "followup", "secondRunInputs": queued_runs.get(1).map(|r| r["inputIds"].clone()), "bothCompleted": queue_completed, "log": queue_log}, "fakeMismatches": mm, "fakeConsumed": consumed, "fakeReports": reports}),
    })
}
