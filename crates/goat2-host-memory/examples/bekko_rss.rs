//! RSS probe for the Bekko embedder on the host's own path (PERF-P0-01): `BekkoModelManager`
//! prewarm, embeddings through `with_ready_embedder` (8 recall-sized queries, then 1,200-character
//! chunks, the memory chunker's size, in index batches of 32), unload; two cycles, RSS after each step.
//!
//! cargo run -p goat2-host-memory --features semantic-onnx --example bekko_rss --release -- <data dir> <text dir> [chunks]
//!
//! <data dir> holds models/bekko-embedding-v1-a8m/<rev>/ as the host installs it (a copy of a host's
//! data dir; the model files must be regular files); <text dir> is any folder of text/JSONL files
//! (e.g. thread logs) whose string values become chunks. Linux reads /proc/<pid>/status; elsewhere
//! RSS comes from `ps` (no peak), and macOS also prints the worker's physical footprint (vmmap),
//! which leaves out pages malloc freed but the kernel has not taken back.
//! PROBE_TRIM=1 calls malloc_trim(0) before every reading (live set instead of RSS).
//! PROBE_HELPER=<path to goat2-host> runs the session in `goat2-host --memory-embed-worker` (the host's
//! default, PERF-P1-02) and also prints the worker's RSS; unload stops the worker.

use std::path::{Path, PathBuf};

use std::sync::Arc;

use goat2_host_memory::BekkoModelManager;
use goat2_host_memory::embed_helper::{HelperBekkoInferenceBackend, HelperConfig, WorkerCommand};
use goat2_memory::semantic::BekkoInferenceBackend;
use goat2_memory::semantic::OrtBekkoInferenceBackend;

fn status_kb(pid: &str, key: &str) -> u64 {
    if let Ok(status) = std::fs::read_to_string(format!("/proc/{pid}/status")) {
        return status
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())
            .unwrap_or(0);
    }
    if key != "VmRSS:" {
        return 0;
    }
    let pid = if pid == "self" {
        std::process::id().to_string()
    } else {
        pid.to_owned()
    };
    command_stdout("ps", &["-o", "rss=", "-p", &pid])
        .trim()
        .parse()
        .unwrap_or(0)
}

fn command_stdout(program: &str, args: &[&str]) -> String {
    std::process::Command::new(program)
        .args(args)
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_default()
}

fn footprint(pid: &str) -> String {
    if !cfg!(target_os = "macos") {
        return String::new();
    }
    let out = command_stdout("vmmap", &["--summary", pid]);
    let field = |key: &str| {
        out.lines()
            .find_map(|l| l.strip_prefix(key))
            .map_or("?".to_owned(), |v| v.trim().to_owned())
    };
    format!(
        " (footprint {}, peak {})",
        field("Physical footprint:"),
        field("Physical footprint (peak):")
    )
}

fn report(step: &str, helper: Option<&HelperBekkoInferenceBackend>) {
    if std::env::var_os("PROBE_TRIM").is_some() {
        goat2_host_kit::heap::release_free_heap();
    }
    let worker = helper.map_or(String::new(), |h| match h.worker_pid() {
        Some(pid) => format!(
            "  worker {:>8.1} MB rss{}",
            status_kb(&pid.to_string(), "VmRSS:") as f64 / 1024.0,
            footprint(&pid.to_string())
        ),
        None => "  worker   (none)".to_owned(),
    });
    println!(
        "{:>8.1} MB rss {:>8.1} MB peak{worker}  {step}",
        status_kb("self", "VmRSS:") as f64 / 1024.0,
        status_kb("self", "VmHWM:") as f64 / 1024.0
    );
}

fn collect_strings(value: &serde_json::Value, out: &mut String) {
    match value {
        serde_json::Value::String(s) if s.chars().count() > 40 => {
            out.push_str(s);
            out.push('\n');
        }
        serde_json::Value::Array(items) => items.iter().for_each(|v| collect_strings(v, out)),
        serde_json::Value::Object(map) => map.values().for_each(|v| collect_strings(v, out)),
        _ => {}
    }
}

fn gather_text(dir: &Path, out: &mut String, budget: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if out.len() >= budget {
            return;
        }
        if path.is_dir() {
            gather_text(&path, out, budget);
        } else if let Ok(body) = std::fs::read_to_string(&path) {
            for line in body.lines() {
                match serde_json::from_str::<serde_json::Value>(line) {
                    Ok(v) => collect_strings(&v, out),
                    Err(_) => {
                        out.push_str(line);
                        out.push('\n');
                    }
                }
            }
        }
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let data_dir = PathBuf::from(
        args.next()
            .expect("usage: bekko_rss <data dir> <text dir> [chunks]"),
    );
    let text_dir = PathBuf::from(
        args.next()
            .expect("usage: bekko_rss <data dir> <text dir> [chunks]"),
    );
    let chunks: usize = args.next().map_or(2000, |v| v.parse().expect("chunks"));

    let mut corpus = String::new();
    gather_text(&text_dir, &mut corpus, chunks * 1_300);
    let chars: Vec<char> = corpus.chars().collect();
    let texts: Vec<String> = chars
        .chunks(1_200)
        .take(chunks)
        .map(|c| c.iter().collect())
        .collect();
    let queries: Vec<String> = texts
        .iter()
        .take(8)
        .map(|t| t.chars().take(80).collect())
        .collect();
    println!("{} chunks of <= 1200 chars", texts.len());
    let helper = std::env::var_os("PROBE_HELPER").map(|program| {
        Arc::new(HelperBekkoInferenceBackend::new(HelperConfig::new(
            WorkerCommand {
                program: program.into(),
                args: vec![goat2_host_memory::embed_worker::WORKER_FLAG.into()],
            },
        )))
    });
    let helper_ref = helper.as_deref();
    report("start", helper_ref);

    let mgr = BekkoModelManager::new(data_dir, true);
    assert!(
        mgr.is_installed_on_disk(),
        "no installed Bekko model under the data dir"
    );
    let backend: Arc<dyn BekkoInferenceBackend> = match &helper {
        Some(h) => Arc::clone(h) as Arc<dyn BekkoInferenceBackend>,
        None => Arc::new(OrtBekkoInferenceBackend::new()),
    };
    mgr.set_inference_backend(backend);
    let embed = |batch: &[String]| {
        mgr.with_ready_embedder(|emb| emb.expect("warm embedder").embed(batch).expect("embed"));
    };
    for cycle in 1..=2 {
        let t0 = std::time::Instant::now();
        let status = mgr.prewarm();
        assert!(mgr.is_vector_ready(), "prewarm failed: {:?}", status.error);
        report(
            &format!("cycle {cycle}: loaded ({} ms)", t0.elapsed().as_millis()),
            helper_ref,
        );
        embed(&queries);
        report(
            &format!("cycle {cycle}: 8 search queries embedded"),
            helper_ref,
        );
        let t0 = std::time::Instant::now();
        for batch in texts.chunks(32) {
            embed(batch);
        }
        report(
            &format!(
                "cycle {cycle}: {} chunks indexed ({} ms)",
                texts.len(),
                t0.elapsed().as_millis()
            ),
            helper_ref,
        );
        if std::env::var_os("PROBE_REBUILD_TRIM").is_some() {
            // The same call rebuild_vectors_unlocked makes when its embedding work ends.
            goat2_host_kit::heap::release_free_heap();
            report(
                &format!("cycle {cycle}: vector rebuild's closing trim"),
                helper_ref,
            );
        }
        mgr.unload();
        report(&format!("cycle {cycle}: unloaded"), helper_ref);
    }
    #[cfg(target_os = "linux")]
    {
        goat2_host_kit::heap::release_free_heap();
        report("after malloc_trim(0)", helper_ref);
    }
}
