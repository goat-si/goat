//! The last log lines of one app. The caller redacts and shortens them.

use goat2_phone::PhoneToolError;
use serde_json::{Value, json};

use super::refused;
use super::run::{ToolRunner, shell, simctl};

const DEFAULT_SINCE_MS: u64 = 5 * 60 * 1000;
const MAX_SINCE_MS: u64 = 60 * 60 * 1000;
/// Lines of the whole phone looked through for those of the app.
const ANDROID_WINDOW: &str = "20000";
/// Below this Android user ID the system and its services share IDs, so a filter by ID would show
/// what other parts of the phone wrote.
const FIRST_APP_UID: u32 = 10_000;
/// Android gives every user of the phone a block of IDs.
const USER_BLOCK: u32 = 100_000;

fn reply(found: Vec<&str>, lines: usize) -> Value {
    let skipped = found.len().saturating_sub(lines);
    json!({ "lines": found[skipped..], "truncated": skipped > 0 })
}

/// `package:com.example uid:10123`, for exactly that package. The phone also lists longer names.
fn parse_uid(listing: &str, bundle_id: &str) -> Option<u32> {
    listing.lines().find_map(|line| {
        let mut words = line.trim().strip_prefix("package:")?.split_whitespace();
        if words.next()? != bundle_id {
            return None;
        }
        words.next()?.strip_prefix("uid:")?.parse().ok()
    })
}

/// The user ID in a log line. Android writes names of up to five letters in place of the number:
/// `shell`, `radio`, and `u0_a7` for one of the first apps.
fn parse_writer(word: &str) -> Option<u32> {
    if let Ok(uid) = word.parse() {
        return Some(uid);
    }
    let (user, app) = word.strip_prefix('u')?.split_once("_a")?;
    let (user, app): (u32, u32) = (user.parse().ok()?, app.parse().ok()?);
    user.checked_mul(USER_BLOCK)?
        .checked_add(FIRST_APP_UID + app)
}

/// A line of `logcat -v epoch -v uid`: seconds, then the process owner that wrote it.
fn parse_line(line: &str) -> Option<(f64, u32)> {
    let mut words = line.split_whitespace();
    let at = words.next()?.parse().ok()?;
    Some((at, parse_writer(words.next()?)?))
}

/// The lines of one app. Android repeats the head on every line of a longer message, so a line
/// whose writer cannot be read is never taken for one of the app.
fn lines_of(log: &str, uid: u32, from: f64) -> Vec<&str> {
    log.lines()
        .filter(|line| parse_line(line).is_some_and(|(at, writer)| writer == uid && at >= from))
        .collect()
}

/// Selects by user ID: after a crash the process is gone, and its number may belong to another app.
pub(super) async fn android(
    runner: &dyn ToolRunner,
    serial: &str,
    bundle_id: &str,
    lines: usize,
    since_ms: Option<u64>,
) -> Result<Value, PhoneToolError> {
    let listing = shell(
        runner,
        serial,
        // Of all users, one line would name several IDs.
        &[
            "cmd", "package", "list", "packages", "-U", "--user", "current", bundle_id,
        ],
    )
    .await
    .ok_or(refused("log_unavailable"))?;
    let uid = parse_uid(&listing, bundle_id).ok_or(refused("app_not_found"))?;
    if uid % USER_BLOCK < FIRST_APP_UID {
        return Err(refused("log_app_unsupported"));
    }
    let since_ms = since_ms.unwrap_or(DEFAULT_SINCE_MS).min(MAX_SINCE_MS);
    // The clock of the phone, which can differ from the one here.
    let now: f64 = shell(runner, serial, &["date", "+%s"])
        .await
        .and_then(|raw| raw.trim().parse().ok())
        .ok_or(refused("log_unavailable"))?;
    let log = shell(
        runner,
        serial,
        &[
            "logcat",
            "-d",
            "-b",
            "main,crash",
            "-v",
            "epoch",
            "-v",
            "uid",
            "-t",
            ANDROID_WINDOW,
        ],
    )
    .await
    .ok_or(refused("log_unavailable"))?;
    Ok(reply(
        lines_of(&log, uid, now - since_ms as f64 / 1000.0),
        lines,
    ))
}

/// Selects by the folder of the app, because the name of its process is not its bundle ID.
pub(super) async fn simulator(
    runner: &dyn ToolRunner,
    udid: &str,
    bundle_id: &str,
    lines: usize,
    since_ms: Option<u64>,
) -> Result<Value, PhoneToolError> {
    let folder = simctl(runner, &["get_app_container", udid, bundle_id, "app"])
        .await
        .ok_or(refused("app_not_found"))?;
    let folder = folder.trim();
    // The path becomes part of a predicate, so nothing in it may end the quotes.
    if !folder.starts_with('/') || folder.contains(['"', '\\', '\n']) {
        return Err(refused("log_unavailable"));
    }
    let since_ms = since_ms.unwrap_or(DEFAULT_SINCE_MS).min(MAX_SINCE_MS);
    let last = format!("{}s", since_ms.div_ceil(1000).max(1));
    let predicate = format!("processImagePath BEGINSWITH \"{folder}/\"");
    let log = simctl(
        runner,
        &[
            "spawn",
            udid,
            "log",
            "show",
            "--style",
            "compact",
            "--last",
            &last,
            "--predicate",
            &predicate,
        ],
    )
    .await
    .ok_or(refused("log_unavailable"))?;
    let found = log
        .lines()
        .filter(|line| !line.starts_with("Timestamp ") && !line.trim().is_empty())
        .collect();
    Ok(reply(found, lines))
}
