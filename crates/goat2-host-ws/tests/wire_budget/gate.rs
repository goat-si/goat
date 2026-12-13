//! The four assertions every scenario is held to, the budgets file they read and the JSON report.
//!
//! Ceilings live only in `scripts/metrics/wire/budgets.json` (read at run time, so a budget change
//! needs no rebuild). `pnpm report:wire` runs this test with `WIRE_REPORT_JSON` set and reads the
//! rows back; `node scripts/metrics/wire/run.ts --tighten` lowers ceilings, never raises them.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// One measured scenario.
#[derive(Debug, Clone)]
pub struct Row {
    pub id: u32,
    pub name: &'static str,
    /// `B1`..`B6`.
    pub bucket: &'static str,
    /// `A` in process, `B` loopback WebSocket over a real store, `C` peer codec or the asset route.
    pub ring: &'static str,
    /// Payload bytes as sent (WebSocket message payloads, HTTP bodies; framing and headers excluded).
    pub wire: usize,
    /// The same payloads after decoding (zstd undone); equal to `wire` for identity payloads.
    pub decoded: usize,
    /// Messages (WebSocket frames, HTTP responses) the bytes travelled in.
    pub frames: usize,
    /// Bytes the same payloads would take with per-message zstd (the shipped `peer_ws.zstd/1` codec
    /// for WebSocket frames, `http_wire` for HTTP bodies): the post-P14-3 projection.
    pub projected: usize,
    /// `Ok(what was checked)` when the payload rebuilt the source losslessly or hashed to the
    /// source's SHA-256; `Err(why)` otherwise.
    pub integrity: Result<String, String>,
    /// What was measured, for the report.
    pub path: &'static str,
}

/// A scenario's entry in budgets.json.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Budget {
    pub id: u32,
    pub name: String,
    pub bucket: String,
    pub ring: String,
    pub ceiling_wire: usize,
    pub ceiling_decoded: usize,
    pub floor_ratio: f64,
}

#[derive(Debug, Deserialize)]
struct BudgetsFile {
    scenarios: Vec<Budget>,
}

pub fn budgets_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/metrics/wire/budgets.json")
}

pub fn load_budgets() -> Vec<Budget> {
    let text =
        std::fs::read_to_string(budgets_path()).expect("read scripts/metrics/wire/budgets.json");
    serde_json::from_str::<BudgetsFile>(&text)
        .expect("parse scripts/metrics/wire/budgets.json")
        .scenarios
}

pub fn ratio(row: &Row) -> Option<f64> {
    (row.decoded > 0).then(|| row.wire as f64 / row.decoded as f64)
}

/// Every way `rows` break `budgets`: the four assertions per scenario, plus a scenario without a
/// budget, a budget without a scenario, and a budget whose id, bucket or ring disagree.
pub fn violations(rows: &[Row], budgets: &[Budget]) -> Vec<String> {
    let mut out = Vec::new();
    for row in rows {
        let Some(budget) = budgets.iter().find(|b| b.name == row.name) else {
            out.push(format!(
                "#{} {}: no budget in scripts/metrics/wire/budgets.json",
                row.id, row.name
            ));
            continue;
        };
        if (budget.id, budget.bucket.as_str(), budget.ring.as_str())
            != (row.id, row.bucket, row.ring)
        {
            out.push(format!(
                "#{} {}: budget says #{} {} ring {}, the scenario is #{} {} ring {}",
                row.id,
                row.name,
                budget.id,
                budget.bucket,
                budget.ring,
                row.id,
                row.bucket,
                row.ring
            ));
        }
        if row.wire > budget.ceiling_wire {
            out.push(format!(
                "#{} {}: wire {} B > ceilingWire {} B",
                row.id, row.name, row.wire, budget.ceiling_wire
            ));
        }
        if row.decoded > budget.ceiling_decoded {
            out.push(format!(
                "#{} {}: decoded {} B > ceilingDecoded {} B",
                row.id, row.name, row.decoded, budget.ceiling_decoded
            ));
        }
        if let Some(r) = ratio(row)
            && r < budget.floor_ratio
        {
            out.push(format!(
                "#{} {}: wire/decoded {r:.4} < floorRatio {} (content dropped or a guard bypassed?)",
                row.id, row.name, budget.floor_ratio
            ));
        }
        if let Err(why) = &row.integrity {
            out.push(format!("#{} {}: integrity: {why}", row.id, row.name));
        }
    }
    for budget in budgets {
        if !rows.iter().any(|r| r.name == budget.name) {
            out.push(format!(
                "#{} {}: budgeted but not measured",
                budget.id, budget.name
            ));
        }
    }
    out
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// `Ok` naming the hash when `got` hashes to `expected`'s SHA-256 (both canonical bytes built
/// independently: the payload's rebuild and the source).
pub fn same_sha(what: &str, got: &[u8], expected: &[u8]) -> Result<String, String> {
    let (a, b) = (sha256_hex(got), sha256_hex(expected));
    if a == b {
        Ok(format!("sha256 {what} {}", &a[..16]))
    } else {
        Err(format!(
            "{what}: sha256 {} != source {}",
            &a[..16],
            &b[..16]
        ))
    }
}

/// `Ok(what)` when `ok`, else `Err(why)`.
pub fn lossless(ok: bool, what: &str, why: impl FnOnce() -> String) -> Result<String, String> {
    if ok {
        Ok(format!("lossless {what}"))
    } else {
        Err(why())
    }
}

pub fn report_json(rows: &[Row], budgets: &[Budget]) -> Value {
    let rows: Vec<Value> = rows
        .iter()
        .map(|row| {
            let budget = budgets.iter().find(|b| b.name == row.name);
            json!({
                "id": row.id,
                "name": row.name,
                "bucket": row.bucket,
                "ring": row.ring,
                "wire": row.wire,
                "decoded": row.decoded,
                "ratio": ratio(row),
                "frames": row.frames,
                "projectedZstd": row.projected,
                "integrity": match &row.integrity { Ok(what) => json!({"ok": true, "what": what}), Err(why) => json!({"ok": false, "why": why}) },
                "path": row.path,
                "ceilingWire": budget.map(|b| b.ceiling_wire),
                "ceilingDecoded": budget.map(|b| b.ceiling_decoded),
                "floorRatio": budget.map(|b| b.floor_ratio),
            })
        })
        .collect();
    json!({
        "schema": 1,
        "source": "crates/goat2-host-ws/tests/wire_budget.rs",
        "rows": rows,
    })
}

pub fn print_table(rows: &[Row]) {
    eprintln!(
        "| # | scenario | ring | frames | wire B | decoded B | wire/decoded | zstd projection B | integrity |"
    );
    eprintln!("|---:|---|---|---:|---:|---:|---:|---:|---|");
    for row in rows {
        eprintln!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            row.id,
            row.name,
            row.ring,
            row.frames,
            row.wire,
            row.decoded,
            ratio(row).map_or("-".to_owned(), |r| format!("{r:.3}")),
            row.projected,
            match &row.integrity {
                Ok(what) => what.clone(),
                Err(why) => format!("FAILED: {why}"),
            }
        );
    }
}

/// Per-message zstd with the shipped `client_ws.zstd/1` dictionary codec (`Dict`): what a
/// negotiated client sends/receives for these text frames.
pub fn projected_ws(texts: &[String]) -> usize {
    use goat2_host_ws::ws::client_compression::{self, ClientWsZstdMode};
    texts
        .iter()
        .map(|t| {
            client_compression::encode_outbound(t, ClientWsZstdMode::Dict)
                .map_or(t.len(), |packed| packed.len())
        })
        .sum()
}

/// What `http_wire::snapshot` would send for this body (zstd level 5 from 512 bytes, kept when
/// smaller), used as the projection for HTTP bodies that do not compress today.
pub fn projected_http(body: &[u8], compressible: bool) -> usize {
    if !compressible || body.len() < goat2_host_ws::http_wire::MIN_COMPRESS_BYTES {
        return body.len();
    }
    zstd::encode_all(body, 5).map_or(body.len(), |packed| packed.len().min(body.len()))
}
