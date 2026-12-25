//! goat2 usage receipt: what the stored usage ledger holds for a window, with a digest that shows
//! later changes. Needs no host and no network.
//!
//! The digest shows accidental changes only. It is not a signature: anyone can make a receipt.
//!
//! This command prints its own output. A later change, also by the general output redaction, would
//! break the receipt's digest, so that is not used: every field is a number, a fixed word, a time, a
//! digest, or a model name that is redacted before the digest is made.

use std::io::Read;
use std::path::Path;

use chrono::{DateTime, SecondsFormat, Utc};
use goat2_contracts::UsageLedgerWindow;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::cli::args::ReceiptCommand;
use crate::cli::output::redact_output_text;
use crate::cli::{CliOutcome, CliOutput, EXIT_OK, output};
use crate::providers::usage_ledger::stored_receipt::{
    StoredUsage, StoredUsageError, read_stored_usage,
};
use crate::providers::usage_ledger::{UsageAggregate, UsageWindow};

const KIND: &str = "goat2.usage-receipt";
const VERSION: u64 = 1;
const DIGEST: &str = "receiptSha256";
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const NOTE: &str = "The digest shows whether this receipt was changed by accident. It is not a signature, and it does not compare the receipt with the ledger.";

pub async fn execute_output(data_dir: &Path, command: &ReceiptCommand, json: bool) -> CliOutput {
    let (data_dir, command) = (data_dir.to_owned(), command.clone());
    let done = tokio::task::spawn_blocking(move || match command {
        ReceiptCommand::Create { window } => create(&data_dir, &window, Utc::now(), json),
        ReceiptCommand::Verify { file } => verify(&file, json),
    });
    match done.await {
        Ok(output) => output,
        Err(_) => refuse("receipt_failed", "The receipt could not be made.", json),
    }
}

fn refuse(code: &str, message: &str, json: bool) -> CliOutput {
    output::format_outcome(&CliOutcome::error(code, message), None, json)
}

fn create(
    data_dir: &Path,
    window: &UsageLedgerWindow,
    now: DateTime<Utc>,
    json: bool,
) -> CliOutput {
    let (name, window) = match window {
        UsageLedgerWindow::Today => ("today", UsageWindow::Today),
        UsageLedgerWindow::Week7d => ("7d", UsageWindow::Week7d),
        UsageLedgerWindow::Month30d => ("30d", UsageWindow::Month30d),
        UsageLedgerWindow::Quarter90d => ("90d", UsageWindow::Quarter90d),
        UsageLedgerWindow::All => ("all", UsageWindow::All),
    };
    let usage = match read_stored_usage(data_dir, window, now) {
        Ok(usage) => usage,
        Err(error) => {
            let (code, message) = match error {
                StoredUsageError::Missing => (
                    "no_usage_ledger",
                    "There is no usage ledger in this data folder yet. The GOAT host writes it when it first reads usage.",
                ),
                StoredUsageError::OtherVersion => (
                    "ledger_version",
                    "The usage ledger was written by another version of GOAT.",
                ),
                StoredUsageError::Unreadable => (
                    "ledger_unreadable",
                    "The usage ledger could not be opened. SQLite needs a writable data folder even to read it.",
                ),
                StoredUsageError::Damaged => (
                    "ledger_damaged",
                    "The usage ledger could not be read to its end.",
                ),
            };
            return refuse(code, message, json);
        }
    };
    let receipt = receipt(name, &usage, now);
    let stdout = if json {
        let mut shown = Map::new();
        shown.insert("status".into(), json!("ok"));
        shown.extend(receipt.as_object().cloned().unwrap_or_default());
        Value::Object(shown).to_string()
    } else {
        human(&receipt)
    };
    CliOutput {
        stdout,
        stderr: String::new(),
        exit_code: EXIT_OK,
    }
}

/// Whole micro-dollars: a fraction could read back as another number and change the digest.
fn micro_usd(usd: f64) -> u64 {
    // A float to integer cast saturates, and makes 0 of NaN.
    (usd.max(0.0) * 1_000_000.0).round() as u64
}

fn row(total: &UsageAggregate) -> Map<String, Value> {
    let fields = [
        ("events", total.event_count),
        ("inputTokens", total.input_tokens),
        ("cacheReadTokens", total.cache_read_tokens),
        ("cacheWriteTokens", total.cache_write_tokens),
        ("outputTokens", total.output_tokens),
        ("reasoningTokens", total.reasoning_tokens),
        ("totalTokens", total.total_tokens),
        ("costMicroUsd", micro_usd(total.effective_cost_usd)),
        ("unpricedEvents", total.unpriced_event_count),
    ];
    (fields.into_iter())
        .map(|(name, value)| (name.to_owned(), json!(value)))
        .collect()
}

/// One printable line of a model name, with secret patterns masked.
fn model_name(name: &str) -> String {
    let line: String = (name.chars())
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(200)
        .collect();
    redact_output_text(&line)
}

fn receipt(window: &str, usage: &StoredUsage, now: DateTime<Utc>) -> Value {
    let time = |at: DateTime<Utc>| at.to_rfc3339_opts(SecondsFormat::Secs, true);
    let providers: Vec<Value> = (usage.bucket.by_provider.iter())
        .map(|provider| {
            let mut fields = row(&provider.aggregate);
            fields.insert("provider".into(), json!(provider.provider.as_str()));
            Value::Object(fields)
        })
        .collect();
    let models: Vec<Value> = (usage.bucket.by_model.iter())
        .map(|model| {
            let mut fields = row(&model.aggregate);
            fields.insert("provider".into(), json!(model.provider.as_str()));
            fields.insert("model".into(), json!(model_name(&model.model)));
            Value::Object(fields)
        })
        .collect();
    let mut receipt = json!({
        "kind": KIND, "version": VERSION, "window": window,
        "from": usage.from.map(time), "generatedAt": time(now),
        "totals": row(&usage.bucket.totals), "providers": providers, "models": models,
        "eventsSha256": usage.events_sha256, "note": NOTE,
    });
    receipt[DIGEST] = json!(digest(&receipt));
    receipt
}

/// SHA-256 of the receipt as compact JSON with sorted keys, without its own digest and without
/// the status that --json output adds.
fn digest(receipt: &Value) -> String {
    fn write(value: &Value, out: &mut String) {
        match value {
            Value::Object(fields) => {
                let mut names: Vec<&String> = fields.keys().collect();
                names.sort();
                out.push('{');
                for (at, name) in names.into_iter().enumerate() {
                    if at > 0 {
                        out.push(',');
                    }
                    out.push_str(&json!(name).to_string());
                    out.push(':');
                    write(&fields[name], out);
                }
                out.push('}');
            }
            Value::Array(items) => {
                out.push('[');
                for (at, item) in items.iter().enumerate() {
                    if at > 0 {
                        out.push(',');
                    }
                    write(item, out);
                }
                out.push(']');
            }
            scalar => out.push_str(&scalar.to_string()),
        }
    }
    let mut body = receipt.clone();
    if let Some(fields) = body.as_object_mut() {
        fields.remove(DIGEST);
        fields.remove("status");
    }
    let mut text = String::new();
    write(&body, &mut text);
    format!("{:x}", Sha256::digest(text))
}

/// Prints only its own words: the file could hold anything.
fn verify(file: &Path, json: bool) -> CliOutput {
    let mut text = String::new();
    let read = std::fs::File::open(file)
        .and_then(|file| file.take(MAX_FILE_BYTES + 1).read_to_string(&mut text));
    if read.is_err() || text.len() as u64 > MAX_FILE_BYTES {
        return refuse(
            "receipt_unreadable",
            "The file could not be read as a receipt.",
            json,
        );
    }
    let receipt: Value = match serde_json::from_str(&text) {
        Ok(receipt) => receipt,
        Err(_) => Value::Null,
    };
    if receipt["kind"] != KIND || receipt["version"] != VERSION {
        return refuse(
            "not_a_receipt",
            "The file is not a usage receipt this version of GOAT knows. Save one with --json.",
            json,
        );
    }
    let intact = receipt[DIGEST].as_str() == Some(digest(&receipt).as_str());
    if !intact {
        return refuse(
            "receipt_changed",
            "The receipt does not match its digest: it was changed after GOAT made it.",
            json,
        );
    }
    let stdout = if json {
        json!({"status": "ok", "intact": true, "note": NOTE}).to_string()
    } else {
        format!("The receipt matches its digest.\n{NOTE}")
    };
    CliOutput {
        stdout,
        stderr: String::new(),
        exit_code: EXIT_OK,
    }
}

fn human(receipt: &Value) -> String {
    let line = |name: &str, fields: &Value| {
        let number = |key: &str| fields[key].as_u64().unwrap_or(0);
        let cost = number("costMicroUsd") as f64 / 1_000_000.0;
        let unpriced = match number("unpricedEvents") {
            0 => String::new(),
            count => format!(" ({count} events without a known price)"),
        };
        format!(
            "{name}: {} tokens in {} events, ${cost:.2}{unpriced}",
            number("totalTokens"),
            number("events"),
        )
    };
    let text = |key: &str| receipt[key].as_str().unwrap_or("-").to_owned();
    let mut lines = vec![
        format!("Usage receipt ({})", text("window")),
        format!(
            "From: {}",
            receipt["from"]
                .as_str()
                .unwrap_or("the first recorded event")
        ),
        format!("Made: {}", text("generatedAt")),
        line("Total", &receipt["totals"]),
    ];
    for model in receipt["models"].as_array().into_iter().flatten() {
        let name = |key: &str| model[key].as_str().unwrap_or("-");
        lines.push(line(
            &format!("  {} {}", name("provider"), name("model")),
            model,
        ));
    }
    lines.push(format!("Events SHA-256: {}", text("eventsSha256")));
    lines.push(format!("Receipt SHA-256: {}", text(DIGEST)));
    lines.push(NOTE.to_owned());
    lines.push("To keep a receipt that can be checked later, save the --json output.".to_owned());
    lines.join("\n")
}

#[cfg(test)]
#[path = "receipt_cmd_tests.rs"]
mod tests;
