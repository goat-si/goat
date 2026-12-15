//! Channel routes are references to the original connector. Installing them in
//! the local connector's database would replay old notifications on startup.
use super::*;
use crate::api::WsHost;
use goat2_contracts::ReplyAddress;
use rusqlite::{Connection, OpenFlags, OptionalExtension};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub machine: String,
    pub source_thread: ThreadId,
    pub connection: String,
    pub conversation: String,
    pub notified_seq: u64,
    pub slack_address: Option<ReplyAddress>,
    pub receipts: Vec<Receipt>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub key: String,
    pub status: String,
    pub external_id: Option<String>,
}

const MAX_RECEIPTS: usize = 16384;
pub type Bindings = BTreeMap<ThreadId, Binding>;

/// Lookup for the Hub coordinator only. It still has to prove the current
/// generation and contact the owning machine before using the route.
pub fn references(host: &Host, id: &BotId) -> ResultOf<Bindings> {
    if !valid(id.as_str()) {
        return Err("invalid Hub channel bot".into());
    }
    let root = &host.options().data_dir;
    let path = registry::bot_dir(root, id).join("hub-channels.json");
    match scoped(root, &path)? {
        None => Ok(BTreeMap::new()),
        Some(bytes) => {
            serde_json::from_slice(&bytes).map_err(|_| "invalid Hub channel references".into())
        }
    }
}

pub(super) fn install(
    host: &Host,
    bot: &BotId,
    bindings: &Bindings,
    map: &Mapping,
) -> ResultOf<()> {
    if bindings.is_empty() {
        return Ok(());
    }
    let root = &host.options().data_dir;
    let dir = directory(root, &registry::bot_dir(root, bot), true)?;
    let bindings: Bindings = bindings
        .iter()
        .map(|(id, b)| (map.threads[id].clone(), b.clone()))
        .collect();
    publish(&dir.join("hub-channels.json"), &canonical(&bindings)?)
}

pub(super) fn validate(bindings: &Bindings) -> ResultOf<()> {
    for b in bindings.values() {
        let prefix = format!("reply:{}:", b.source_thread);
        if !history::channel(&b.source_thread)
            || !valid(b.source_thread.as_str())
            || !valid(&b.machine)
            || b.connection.is_empty()
            || b.receipts.len() > MAX_RECEIPTS
            || b.receipts.iter().any(|r| !r.key.starts_with(&prefix))
        {
            return Err("invalid channel reference".into());
        }
    }
    Ok(())
}

pub(super) fn capture(host: &Host, id: &ThreadId) -> ResultOf<Option<Binding>> {
    let machine = host
        .this_machine()
        .ok_or("unknown connector owner")?
        .node_id;
    let Some(binding) = snapshot(&host.options().data_dir, id, machine)? else {
        return Ok(None);
    };
    if binding != clean(host, &binding)? {
        return Err("nonportable channel identity".into());
    }
    Ok(Some(binding))
}

fn snapshot(root: &Path, id: &ThreadId, machine: String) -> ResultOf<Option<Binding>> {
    let (platform, table, external) = if id.as_str().starts_with("thr_slack_") {
        ("slack", "slack_conversations", "slack_message_ts")
    } else if id.as_str().starts_with("thr_discord_") {
        ("discord", "discord_conversations", "discord_message_id")
    } else if id.as_str().starts_with("thr_telegram_") {
        ("telegram", "telegram_conversations", "telegram_message_id")
    } else {
        return Err("unsupported channel thread".into());
    };
    // SQLite NOFOLLOW also checks ancestors. Resolve the configured data root
    // once (including macOS's /var alias), then require physical descendants.
    let root = root
        .canonicalize()
        .map_err(|_| "channel root unavailable")?;
    let dir = directory(&root, &root.join("channels").join(platform), false)?;
    let mut missing = false;
    #[cfg(windows)]
    let mut pins = Vec::new();
    for name in [
        "state.sqlite",
        "state.sqlite-shm",
        "state.sqlite-wal",
        "state.sqlite-journal",
    ] {
        match dir.join(name).symlink_metadata() {
            Ok(meta) if meta.is_file() && !missing => {
                #[cfg(unix)]
                if std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
                    return Err("linked channel state".into());
                }
                #[cfg(windows)]
                pins.push(
                    goat2_host_kit::durable_fs::windows_links::pin_unique(&dir.join(name))
                        .map_err(|_| "linked channel state")?,
                );
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                missing |= name == "state.sqlite";
            }
            _ => return Err("unsafe channel state".into()),
        }
    }
    if missing {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(
        dir.join("state.sqlite"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| "channel state unavailable")?;
    #[cfg(windows)]
    drop(pins);
    conn.execute_batch("PRAGMA trusted_schema=OFF; BEGIN;")
        .map_err(|_| "channel state snapshot failed")?;
    let address = if platform == "slack" {
        "reply_address_json"
    } else {
        "NULL"
    };
    let select = format!(
        "SELECT connection_id,conversation_key,notified_seq,{address} FROM {table} WHERE thread_id=?1"
    );
    let read_row = |r: &rusqlite::Row<'_>| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, Option<String>>(3)?,
        ))
    };
    let mut row = conn
        .query_row(&select, [id.as_str()], read_row)
        .optional()
        .map_err(|_| "cannot read channel mapping")?;
    if row.is_none() && platform == "slack" {
        let sql = "SELECT connection_id,thread_id,notified_seq,reply_address_json
            FROM slack_managed_conversations WHERE thread_id=?1";
        row = conn
            .query_row(sql, [id.as_str()], read_row)
            .optional()
            .map_err(|_| "cannot read managed channel mapping")?;
    }
    let Some((connection, conversation, notified_seq, address)) = row else {
        return Ok(None);
    };
    let slack_address = address
        .map(|s| serde_json::from_str::<ReplyAddress>(&s))
        .transpose()
        .map_err(|_| "invalid channel reply address")?;
    // Only reply receipts scoped by both connector and original conversation.
    // No text, credential tables, unrelated deliveries, lease or retry payload.
    let sql = format!(
        "SELECT idempotency_key,status,CAST({external} AS TEXT) FROM {platform}_outbox WHERE connection_id=?1 AND substr(idempotency_key,1,length(?2))=?2 ORDER BY idempotency_key LIMIT ?3"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|_| "channel receipt store missing")?;
    let receipts = stmt
        .query_map(
            rusqlite::params![&connection, format!("reply:{id}:"), MAX_RECEIPTS as i64 + 1],
            |r| {
                Ok(Receipt {
                    key: r.get(0)?,
                    status: r.get(1)?,
                    external_id: r.get(2)?,
                })
            },
        )
        .map_err(|_| "cannot query channel receipts")?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "invalid channel receipts")?;
    let binding = Binding {
        machine,
        source_thread: id.clone(),
        connection,
        conversation,
        notified_seq: u64::try_from(notified_seq).map_err(|_| "invalid channel cursor")?,
        slack_address,
        receipts,
    };
    Ok(Some(binding))
}
