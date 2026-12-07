//! RSS probe for the host Usage Ledger (PERF-P0-02): builds a synthetic CLI-log fixture shaped like
//! a busy owner machine (Claude + Codex sessions over ~120 days), drives [UsageLedgerService] the way
//! the host does (subscribe, fresh scan, drop the subscriber) and prints process RSS after each step.
//!
//! cargo run -p goat2-host-engines --example usage_ledger_rss --release -- <scratch dir> [claude_files] [codex_files] [events_per_file]
//!
//! Linux only (reads /proc/self/status). The fixture is regenerated when its parameters change.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_host_engines::providers::usage_ledger::{
    UsageLedger, UsageLedgerConfig, UsageLedgerService,
};

fn rss_kb() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    status
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))
        .and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())
        .unwrap_or(0)
}

/// PROBE_TRIM=1 calls glibc malloc_trim(0) before every reading, so the number is the live set
/// rather than live set plus freed-but-retained heap.
fn report(step: &str) {
    #[cfg(target_os = "linux")]
    if std::env::var_os("PROBE_TRIM").is_some() {
        goat2_host_kit::heap::release_free_heap();
    }
    println!("{:>9.1} MB  {step}", rss_kb() as f64 / 1024.0);
}

/// Small deterministic generator (xorshift) so every run builds the same fixture.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

const CLAUDE_MODELS: [&str; 3] = [
    "claude-opus-4-5-20251101",
    "claude-sonnet-4-5-20250929",
    "claude-haiku-4-5-20251001",
];
const CODEX_MODELS: [&str; 2] = ["gpt-5.1-codex", "gpt-5.1-codex-max"];
const DAY_MS: i64 = 86_400_000;

fn ts(ms: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms)
        .expect("timestamp")
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn gen_fixture(home: &Path, claude_files: usize, codex_files: usize, per_file: usize) {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let filler = "x".repeat(400);
    for f in 0..claude_files {
        let dir = home
            .join(".claude/projects")
            .join(format!("-home-dev-project-{}", f % 40));
        std::fs::create_dir_all(&dir).expect("claude dir");
        let session = format!(
            "{:08x}-{:04x}-4000-8000-{:012x}",
            rng.next() as u32,
            f,
            rng.next() & 0xffff_ffff_ffff
        );
        let start = now_ms - (rng.below(120) as i64) * DAY_MS - rng.below(DAY_MS as u64) as i64;
        let model = CLAUDE_MODELS[f % CLAUDE_MODELS.len()];
        let mut out = String::new();
        for e in 0..per_file {
            let t = ts(start + (e as i64) * 20_000);
            let _ = writeln!(
                out,
                r#"{{"type":"user","sessionId":"{session}","timestamp":"{t}","message":{{"role":"user","content":"{filler}"}}}}"#
            );
            let mid = format!("msg_01{:022x}", rng.next() as u128 * 7 + e as u128);
            let rid = format!("req_011C{:020x}", rng.next());
            let (inp, out_t, cr, cw) = (
                rng.below(4000) + 3,
                rng.below(2000) + 1,
                rng.below(150_000),
                rng.below(20_000),
            );
            // Claude Code writes one line per content block of a message: same id, growing output.
            for (block, out_tok) in [(0, out_t / 2), (1, out_t)] {
                if block == 1 && e % 3 != 0 {
                    continue;
                }
                let _ = writeln!(
                    out,
                    r#"{{"type":"assistant","sessionId":"{session}","requestId":"{rid}","timestamp":"{t}","message":{{"id":"{mid}","model":"{model}","role":"assistant","content":[{{"type":"text","text":"{filler}"}}],"usage":{{"input_tokens":{inp},"cache_read_input_tokens":{cr},"cache_creation_input_tokens":{cw},"output_tokens":{out_tok}}}}}}}"#
                );
            }
        }
        std::fs::write(dir.join(format!("{session}.jsonl")), out).expect("claude file");
    }
    for f in 0..codex_files {
        let start = now_ms - (rng.below(120) as i64) * DAY_MS - rng.below(DAY_MS as u64) as i64;
        let day = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(start).expect("day");
        let dir = home
            .join(".codex/sessions")
            .join(day.format("%Y/%m/%d").to_string());
        std::fs::create_dir_all(&dir).expect("codex dir");
        let session = format!(
            "019a{:04x}-{:04x}-7000-8000-{:012x}",
            f,
            rng.next() as u16,
            rng.next() & 0xffff_ffff_ffff
        );
        let model = CODEX_MODELS[f % CODEX_MODELS.len()];
        let mut out = String::new();
        let _ = writeln!(
            out,
            r#"{{"timestamp":"{}","type":"session_meta","payload":{{"id":"{session}","timestamp":"{}","cwd":"/home/dev/project","originator":"codex_cli_rs","cli_version":"0.63.0","instructions":"{filler}"}}}}"#,
            ts(start),
            ts(start)
        );
        let _ = writeln!(
            out,
            r#"{{"timestamp":"{}","type":"turn_context","payload":{{"cwd":"/home/dev/project","approval_policy":"never","model":"{model}","effort":"high"}}}}"#,
            ts(start)
        );
        let (mut ti, mut tc, mut to, mut tr) = (0u64, 0u64, 0u64, 0u64);
        for e in 0..per_file {
            let t = ts(start + (e as i64) * 30_000);
            let (li, lc, lo, lr) = (
                rng.below(30_000) + 100,
                rng.below(20_000),
                rng.below(3000) + 1,
                rng.below(1000),
            );
            let lc = lc.min(li);
            ti += li;
            tc += lc;
            to += lo;
            tr += lr;
            let _ = writeln!(
                out,
                r#"{{"timestamp":"{t}","type":"response_item","payload":{{"type":"message","role":"assistant","content":[{{"type":"output_text","text":"{filler}"}}]}}}}"#
            );
            let _ = writeln!(
                out,
                r#"{{"timestamp":"{t}","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{ti},"cached_input_tokens":{tc},"output_tokens":{to},"reasoning_output_tokens":{tr},"total_tokens":{}}},"last_token_usage":{{"input_tokens":{li},"cached_input_tokens":{lc},"output_tokens":{lo},"reasoning_output_tokens":{lr},"total_tokens":{}}},"model_context_window":272000}}}}}}"#,
                ti + to,
                li + lo
            );
        }
        std::fs::write(
            dir.join(format!(
                "rollout-{}-{session}.jsonl",
                day.format("%Y-%m-%dT%H-%M-%S")
            )),
            out,
        )
        .expect("codex file");
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().expect(
        "usage: usage_ledger_rss <scratch dir> [claude_files] [codex_files] [events_per_file]",
    ));
    let claude_files: usize = args
        .next()
        .map_or(1200, |v| v.parse().expect("claude_files"));
    let codex_files: usize = args.next().map_or(400, |v| v.parse().expect("codex_files"));
    let per_file: usize = args
        .next()
        .map_or(80, |v| v.parse().expect("events_per_file"));

    let home = root.join("home");
    let data = root.join("data");
    let stamp = root.join("fixture.params");
    let params = format!("{claude_files} {codex_files} {per_file} v1");
    if std::fs::read_to_string(&stamp).ok().as_deref() != Some(params.as_str()) {
        let _ = std::fs::remove_dir_all(&root);
        gen_fixture(&home, claude_files, codex_files, per_file);
        std::fs::write(&stamp, &params).expect("stamp");
    }
    // Every run starts cold, like a host restart with no cursor file (the scan reads every log once).
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(&data).expect("data dir");

    println!(
        "fixture: {claude_files} claude files + {codex_files} codex files x {per_file} events"
    );
    report("start");

    let idle = Duration::from_secs(
        std::env::var("PROBE_IDLE_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(200),
    );
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("runtime");
    rt.block_on(async {
        let mut config = UsageLedgerConfig::new(home.clone(), Some(data.clone()));
        config.pricing_url = String::new();
        // Host defaults: 60 s refresh while subscribed, the service's own release policy.
        let service = UsageLedgerService::new(config);
        service.start_background();
        let rx = service.subscribe();
        let snap = service.query(true).await;
        println!(
            "all-window events: {}, 30d sessions on the wire: {}",
            snap.all.totals.event_count,
            snap.month_30d.by_session.len()
        );
        report("usage screen open: first (cold) scan");
        let _ = service.query(true).await;
        report("usage screen open: incremental scan");
        drop(rx);
        tokio::time::sleep(idle).await;
        report(&format!("usage screen closed {} s ago", idle.as_secs()));
        let _ = service.query(true).await;
        report("peer /mesh/usage?refresh=true (no subscriber)");
        tokio::time::sleep(idle).await;
        report(&format!("{} s after the peer query", idle.as_secs()));
        service.shutdown();
        drop(service);
    });
    drop(rt);
    report("service and runtime dropped");
    #[cfg(target_os = "linux")]
    {
        goat2_host_kit::heap::release_free_heap();
        report("after malloc_trim(0)");
    }
    if let Ok(meta) = std::fs::metadata(data.join("usage-ledger-cursor.json")) {
        println!("cursor file: {:.1} MB", meta.len() as f64 / 1_048_576.0);
    }
    if let Ok(meta) = std::fs::metadata(data.join("usage-ledger-cursor.sqlite3")) {
        println!("ledger database: {:.1} MB", meta.len() as f64 / 1_048_576.0);
    }

    // Host restart: the ledger reopens its store, rescans, and builds a snapshot. (Counting
    // raw_events() here would load the whole history from the database: it is a diagnostic API.)
    let mut config = UsageLedgerConfig::new(home, Some(data));
    config.pricing_url = String::new();
    report("restart: before open");
    let mut ledger = UsageLedger::open(config);
    let store = ledger.cursor_store();
    report(&format!(
        "restart: ledger opened ({} file cursors, database: {})",
        store.files.len() + store.archived_files.len(),
        ledger.uses_database()
    ));
    let _ = ledger.scan();
    report("restart: rescan");
    let snap = ledger.snapshot_local();
    report(&format!(
        "restart: snapshot built ({} all-window events)",
        snap.all.totals.event_count
    ));
    drop(snap);
    drop(ledger);
    report("restart: ledger dropped");
}
