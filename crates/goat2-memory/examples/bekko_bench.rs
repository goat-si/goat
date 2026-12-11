//! Speed, RSS and vector-agreement probe for the Bekko ONNX backend, as the embedding worker runs
//! it (the worker process holds only this session and its tokenizer). Portable: RSS comes from
//! `ps -o rss=`, sampled every 20 ms for the peak.
//!
//! cargo run -p goat2-memory --features semantic-onnx --example bekko_bench --release -- <model dir> <text dir> [chunks] [out.vec]
//! cargo run -p goat2-memory --features semantic-onnx --example bekko_bench --release -- --compare <a.vec> <b.vec>
//!
//! <model dir> holds model.onnx and tokenizer.json; <text dir> is any folder of text files whose
//! lines become 1,200-character chunks (the memory chunker's size). Steps: load, 16 single-query
//! embeds (the search path), then every chunk in batches of 16 (the vector rebuild's batch).
//! out.vec stores the query and chunk vectors; --compare reports per-vector cosine and how often
//! the top-10 chunks for each query (the 16 queries plus the first 100 chunks) stay the same.
//! On macOS, run it with `MallocLargeCache=0` to match the worker's environment (the host sets it
//! when it starts `goat2-host --memory-embed-worker`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use goat2_memory::semantic::{BekkoInferenceBackend, OrtBekkoInferenceBackend};

fn rss_kb(pid: u32) -> u64 {
    std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

fn mb(kb: u64) -> f64 {
    kb as f64 / 1024.0
}

/// macOS physical footprint and its peak (what Activity Monitor shows): RSS there still counts
/// pages malloc freed but the kernel has not taken back yet. Empty elsewhere.
fn footprint(pid: u32) -> String {
    if !cfg!(target_os = "macos") {
        return String::new();
    }
    let out = std::process::Command::new("vmmap")
        .args(["--summary", &pid.to_string()])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .unwrap_or_default();
    let field = |key: &str| {
        out.lines()
            .find_map(|l| l.strip_prefix(key))
            .map_or("?".to_owned(), |v| v.trim().to_owned())
    };
    format!(
        " [footprint {}, peak {}]",
        field("Physical footprint:"),
        field("Physical footprint (peak):")
    )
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
            out.push_str(&body);
            out.push('\n');
        }
    }
}

fn write_vectors(path: &Path, queries: usize, vectors: &[Vec<f32>]) {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&(queries as u32).to_le_bytes());
    bytes.extend_from_slice(&(vectors.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&(vectors[0].len() as u32).to_le_bytes());
    for v in vectors {
        for x in v {
            bytes.extend_from_slice(&x.to_le_bytes());
        }
    }
    std::fs::write(path, bytes).expect("write vectors");
}

fn read_vectors(path: &Path) -> (usize, Vec<Vec<f32>>) {
    let bytes = std::fs::read(path).expect("read vectors");
    let word = |i: usize| u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()) as usize;
    let (queries, count, dim) = (word(0), word(1), word(2));
    let vectors = (0..count)
        .map(|v| {
            (0..dim)
                .map(|d| f32::from_bits(word(3 + v * dim + d) as u32))
                .collect()
        })
        .collect();
    (queries, vectors)
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn top10(query: &[f32], chunks: &[Vec<f32>]) -> Vec<usize> {
    let mut ranked: Vec<(usize, f32)> = chunks.iter().map(|c| dot(query, c)).enumerate().collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    ranked.into_iter().take(10).map(|(i, _)| i).collect()
}

fn compare(a: &Path, b: &Path) {
    let (qa, va) = read_vectors(a);
    let (qb, vb) = read_vectors(b);
    assert_eq!((qa, va.len()), (qb, vb.len()), "different vector sets");
    assert!(
        va.iter().chain(&vb).all(|v| v.len() == va[0].len()),
        "different vector dimensions"
    );
    let cos: Vec<f32> = va.iter().zip(&vb).map(|(x, y)| dot(x, y)).collect();
    let min = cos.iter().copied().fold(f32::INFINITY, f32::min);
    let mean = cos.iter().sum::<f32>() / cos.len() as f32;
    let (chunks_a, chunks_b) = (&va[qa..], &vb[qb..]);
    let probes: Vec<usize> = (0..qa).chain(qa..(qa + 100).min(va.len())).collect();
    let (mut same_set, mut same_order, mut overlap) = (0, 0, 0usize);
    for &p in &probes {
        let (ta, tb) = (top10(&va[p], chunks_a), top10(&vb[p], chunks_b));
        overlap += ta.iter().filter(|i| tb.contains(i)).count();
        same_order += usize::from(ta == tb);
        let (mut sa, mut sb) = (ta.clone(), tb.clone());
        sa.sort_unstable();
        sb.sort_unstable();
        same_set += usize::from(sa == sb);
    }
    println!(
        "{} vectors: cosine min {min:.6} mean {mean:.6}; top-10 over {} probes: same set {same_set}, same order {same_order}, overlap {:.4}",
        cos.len(),
        probes.len(),
        overlap as f64 / (probes.len() * 10) as f64
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--compare") {
        compare(Path::new(&args[1]), Path::new(&args[2]));
        return;
    }
    let usage = "usage: bekko_bench <model dir> <text dir> [chunks] [out.vec]";
    let model_dir = PathBuf::from(args.first().expect(usage));
    let text_dir = PathBuf::from(args.get(1).expect(usage));
    let chunks: usize = args.get(2).map_or(600, |v| v.parse().expect("chunks"));
    let out = args.get(3).map(PathBuf::from);

    let mut corpus = String::new();
    gather_text(&text_dir, &mut corpus, chunks * 1_300 * 4);
    let chars: Vec<char> = corpus
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect();
    let texts: Vec<String> = chars
        .chunks(1_200)
        .take(chunks)
        .map(|c| c.iter().collect())
        .collect();
    let queries: Vec<String> = texts
        .iter()
        .step_by((texts.len() / 16).max(1))
        .take(16)
        .map(|t| t.chars().skip(200).take(60).collect())
        .collect();

    let pid = std::process::id();
    let peak = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let sampler = {
        let (peak, stop) = (Arc::clone(&peak), Arc::clone(&stop));
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                peak.fetch_max(rss_kb(pid), Ordering::Relaxed);
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        })
    };
    let start_kb = rss_kb(pid);

    let backend = OrtBekkoInferenceBackend::new();
    let t0 = Instant::now();
    backend
        .load(
            &model_dir.join("model.onnx"),
            &model_dir.join("tokenizer.json"),
        )
        .expect("load");
    let load_ms = t0.elapsed().as_millis();
    let loaded_kb = rss_kb(pid);
    let loaded_fp = footprint(pid);

    let mut vectors = Vec::new();
    let mut query_ms = Vec::new();
    for q in &queries {
        let t = Instant::now();
        vectors.extend(backend.embed_batch(std::slice::from_ref(q)).expect("query"));
        query_ms.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    query_ms.sort_by(f64::total_cmp);
    peak.store(0, Ordering::Relaxed);
    let t0 = Instant::now();
    for batch in texts.chunks(16) {
        vectors.extend(backend.embed_batch(batch).expect("embed"));
    }
    let index_ms = t0.elapsed().as_millis();
    let indexed_kb = rss_kb(pid);
    let indexed_fp = footprint(pid);
    stop.store(true, Ordering::Relaxed);
    sampler.join().expect("sampler");

    println!(
        "{} chunks, {} queries | rss start {:.1} MB, loaded {:.1} MB{loaded_fp}, indexing peak {:.1} MB, after {:.1} MB{indexed_fp} | load {load_ms} ms, query p50 {:.1} ms max {:.1} ms, index {index_ms} ms ({:.1} chunks/s)",
        texts.len(),
        queries.len(),
        mb(start_kb),
        mb(loaded_kb),
        mb(peak.load(Ordering::Relaxed).max(indexed_kb)),
        mb(indexed_kb),
        query_ms[query_ms.len() / 2],
        query_ms[query_ms.len() - 1],
        texts.len() as f64 / (index_ms as f64 / 1000.0)
    );
    if let Some(path) = out {
        write_vectors(&path, queries.len(), &vectors);
    }
}
