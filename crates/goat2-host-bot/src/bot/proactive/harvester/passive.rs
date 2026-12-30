use super::*;

/// Where a channel without a reading position starts: one day back, as every other source does.
fn first_cursor(source: ProactiveSourceKind, now_ms: i64) -> String {
    const DISCORD_EPOCH_MS: i64 = 1_420_070_400_000;
    let from = now_ms - FIRST_RUN_MS;
    match source {
        ProactiveSourceKind::Discord => ((from - DISCORD_EPOCH_MS).max(0) << 22).to_string(),
        _ => format!("{}.000000", from / 1000),
    }
}

/// A backlog that still is not worked off after [MAX_BEHIND_MS], in checks the platform cut short, is more
/// than it lets through. One that is only deep, after days offline, is read to its end.
/// Reading goes on a day back, so that briefings tell news. What was handled already is not read again.
pub(super) fn give_up_old_backlog(
    wm: &mut SourceWatermark,
    source: ProactiveSourceKind,
    now_ms: i64,
) {
    let (Some(bottom), Some(_)) = (&wm.state_fingerprint, &wm.etag) else {
        return;
    };
    let limit = format!("{}.000000", (now_ms - MAX_BEHIND_MS) / 1000);
    if wm.cursor.as_ref().is_none_or(|cursor| *cursor >= limit) {
        return;
    }
    let from = first_cursor(source, now_ms);
    wm.cursor_tie_ids.clear();
    if *bottom > from {
        wm.cursor = Some(from);
    } else {
        // The gap is all older than that.
        wm.cursor = wm.etag.take().max(Some(from));
        wm.state_fingerprint = None;
    }
}

/// The reading positions of the channels to read now, the one whose last turn is longest ago first. A
/// platform that allows few reads a minute may not get to all of them in one check, and neither a busy
/// channel nor one that fails may keep the others waiting.
fn due_channels(
    store: &ProactiveStore,
    settings: &ProactiveBotSettings,
    source: ProactiveSourceKind,
    now_ms: i64,
) -> Vec<SourceWatermark> {
    let kind = match source {
        ProactiveSourceKind::Discord => "discord_channel",
        _ => "slack_channel",
    };
    let mut due: Vec<SourceWatermark> = settings
        .sources
        .channel_ids(source)
        .iter()
        .filter(|id| settings.reads_channel(source, id))
        .map(|id| {
            let mut wm = store
                .get_watermark(kind, id)
                .ok()
                .flatten()
                .unwrap_or_else(|| SourceWatermark {
                    source_kind: kind.into(),
                    source_id: id.clone(),
                    ..Default::default()
                });
            if wm.cursor.is_none() {
                wm.cursor = Some(first_cursor(source, now_ms));
                wm.state_fingerprint = None;
                wm.etag = None;
            }
            give_up_old_backlog(&mut wm, source, now_ms);
            wm
        })
        .filter(|wm| wm.backoff_until_ms.is_none_or(|until| now_ms >= until))
        .collect();
    due.sort_by_key(|wm| wm.updated_at_ms);
    due
}

// ---------------------------------------------------------------------------
// Source 3A: Slack Passive Context Sweep (oldest-first pagination, read-only)
// ---------------------------------------------------------------------------

/// A Slack channel being read.
struct SlackChannel {
    id: String,
    /// `slack:<id>`, as mutes name it.
    key: String,
    shown: String,
    connection: String,
    draftable: bool,
    /// What the person asked to look out for here.
    rules: Vec<ProactiveWatchRule>,
}

/// Turns one message into an item when it matters. False for one that says nothing: a bot's, or empty.
fn take_slack_message(
    batch: &mut HarvestBatch,
    channel: &SlackChannel,
    ts: &str,
    msg: &serde_json::Value,
    now_ms: i64,
) -> bool {
    // Skip bots/apps.
    if msg.get("botId").is_some() || msg.get("isBot").and_then(|v| v.as_bool()).unwrap_or(false) {
        return false;
    }
    let raw_text = msg.get("text").and_then(|v| v.as_str()).unwrap_or("");
    let safe_text = neutralize_channel_text(raw_text);
    if safe_text.trim().is_empty() {
        return false;
    }
    let Some(found) = signal(&safe_text, &channel.rules) else {
        return true;
    };
    let author = msg
        .get("user")
        .or_else(|| msg.get("author"))
        .and_then(|v| v.as_str())
        .unwrap_or("teammate");
    let (channel_id, shown) = (&channel.id, &channel.shown);
    let state_hash = sha256_hex(format!("slack:{channel_id}:{ts}").as_bytes());
    let cause_key = format!("slack_msg:{channel_id}:{ts}:{}", &state_hash[..8]);
    let draft_id = (found.needs_draft && channel.draftable).then(|| {
        let id = format!("drf_{}", uuid::Uuid::new_v4().simple());
        let thread_ts = msg.get("threadTs").and_then(|v| v.as_str()).unwrap_or(ts);
        batch.drafts.push(ProactiveDraft {
            id: id.clone(),
            briefing_id: String::new(),
            platform: ProactiveDraftPlatform::Slack,
            connection_id: channel.connection.clone(),
            channel_id: channel_id.clone(),
            channel_name: shown.clone(),
            thread_ts: Some(thread_ts.to_owned()),
            reply_to_message_id: Some(ts.to_owned()),
            author_label: author.to_owned(),
            source_excerpt: truncate_chars(&safe_text, 220),
            draft_text: suggest_private_draft(&safe_text),
            status: ProactiveDraftStatus::Pending,
            external_message_id: None,
            error_message: None,
            created_at_ms: now_ms,
            spent_at_ms: None,
        });
        id
    });
    batch.items.push(ProactiveBriefingItem {
        cause_key,
        source_kind: ProactiveSourceKind::Slack,
        urgency: found.urgency,
        title: format!("Slack {shown}: message from {author}"),
        summary: truncate_chars(&safe_text, 200),
        source_label: format!("Slack {shown}"),
        mute_source_id: channel.key.clone(),
        updated_at_ms: now_ms,
        thread_id: None,
        external_url: None,
        repo: None,
        project_id: None,
        draft_id,
        why_surfaced: found.why,
        watch: found.watch,
    });
    true
}

/// How a walk over a channel's new messages ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Walk {
    /// Down to the reading position.
    Whole,
    /// [MAX_SLACK_BACKLOG_PAGES] read, and there are more.
    TooDeep,
    /// Slack let no more pages through.
    Missed(PageMiss),
}

/// Reads the listed Slack channels. A reading position has three parts:
/// - `cursor`: everything up to here was handled.
/// - `state_fingerprint`: while a backlog is worked off, the next walk starts below this message. Slack
///   answers newest first, so each walk narrows the gap down to `cursor` without skipping any.
/// - `etag`: everything from `state_fingerprint` up to this message was handled already, in walks Slack
///   cut short. Once the gap is closed, reading goes on from here.
pub(super) async fn harvest_slack_passive(
    host: &Host,
    store: &ProactiveStore,
    settings: &ProactiveBotSettings,
    now_ms: i64,
    batch: &mut HarvestBatch,
) {
    let platforms = channels::platforms(host);
    let running = platforms.connections(host, ProactiveSourceKind::Slack);
    if running.is_empty() {
        return;
    }
    batch.sources_scanned.push("slack".into());
    // Connections that let nothing more through for now.
    let mut held_back: Vec<String> = Vec::new();

    for wm in due_channels(store, settings, ProactiveSourceKind::Slack, now_ms) {
        let id = wm.source_id.clone();
        let key = format!("slack:{id}");
        let sources = &settings.sources;
        let slack = ProactiveSourceKind::Slack;
        let connection = channels::reader(host, slack, sources, &id, &running).await;
        let Some(connection) = connection.filter(|c| !held_back.contains(c)) else {
            // Its turn comes first the next time, because its row is not touched.
            batch.incomplete_sources.push(key);
            continue;
        };
        let channel = SlackChannel {
            shown: label(sources, slack, &id),
            draftable: can_draft(host, slack, &connection),
            rules: rules_for(settings, &key, now_ms),
            id,
            key,
            connection,
        };

        let mut by_ts: BTreeMap<String, serde_json::Value> = BTreeMap::new();
        let mut next_page: Option<String> = None;
        let mut walk = Walk::TooDeep;
        for _ in 0..MAX_SLACK_BACKLOG_PAGES {
            let mut params = serde_json::json!({ "channelId": channel.id, "limit": 30 });
            for (name, value) in [
                ("oldest", &wm.cursor),
                ("latest", &wm.state_fingerprint),
                ("cursor", &next_page),
            ] {
                if let Some(value) = value {
                    params[name] = serde_json::Value::from(value.as_str());
                }
            }
            let page = platforms
                .slack_page(host, &channel.connection, params)
                .await;
            let page = match page {
                Ok(page) => page,
                Err(miss) => {
                    walk = Walk::Missed(miss);
                    break;
                }
            };
            for msg in page["messages"].as_array().into_iter().flatten() {
                if let Some(ts) = msg["ts"].as_str() {
                    by_ts.insert(ts.to_owned(), msg.clone());
                }
            }
            next_page = page["nextCursor"].as_str().map(ToOwned::to_owned);
            if page["hasMore"] != true || next_page.is_none() {
                walk = Walk::Whole;
                break;
            }
        }
        if walk != Walk::Whole {
            batch.incomplete_sources.push(channel.key.clone());
        }
        if walk == Walk::Missed(PageMiss::Later) {
            held_back.push(channel.connection.clone());
        }

        let mark = SourceWatermark {
            consecutive_failures: 0,
            backoff_until_ms: None,
            updated_at_ms: now_ms,
            ..wm.clone()
        };
        let drain_latest = || {
            next_slack_drain_latest(
                by_ts.keys().next().map(String::as_str),
                wm.state_fingerprint.as_deref(),
            )
        };
        let mark = match walk {
            Walk::Missed(miss) if by_ts.is_empty() => {
                let failures = wm.consecutive_failures.saturating_add(1);
                let (wait_ms, turn_ms) = match miss {
                    PageMiss::Refused => (REFUSED_WAIT_MS, now_ms),
                    // Its turn comes before that of the channels read in this check, and after that
                    // of those that were not asked.
                    PageMiss::Failed | PageMiss::Later => {
                        ((5_000i64 << failures.min(6)).min(300_000), now_ms - 1)
                    }
                };
                SourceWatermark {
                    consecutive_failures: failures,
                    backoff_until_ms: Some(now_ms + wait_ms),
                    updated_at_ms: turn_ms,
                    ..wm
                }
            }
            // These messages are read again, oldest first, once the bottom is reached.
            Walk::TooDeep if wm.etag.is_none() => SourceWatermark {
                state_fingerprint: drain_latest(),
                ..mark
            },
            // Slack may let only one short page through a minute, so what was read counts right away
            // and is not asked for again.
            Walk::Missed(_) | Walk::TooDeep => {
                for (ts, msg) in &by_ts {
                    take_slack_message(batch, &channel, ts, msg, now_ms);
                }
                SourceWatermark {
                    etag: wm.etag.clone().max(by_ts.keys().next_back().cloned()),
                    state_fingerprint: drain_latest(),
                    ..mark
                }
            }
            Walk::Whole => {
                let mut processed = 0usize;
                let mut capped = false;
                let mut last_ts = wm.cursor.clone();
                let mut tie_ids = wm.cursor_tie_ids.clone();
                for (ts, msg) in &by_ts {
                    if wm.cursor.as_ref() == Some(ts) && wm.cursor_tie_ids.contains(ts) {
                        continue;
                    }
                    if processed >= MAX_MESSAGES_PER_CHANNEL {
                        capped = true;
                        batch.incomplete_sources.push(channel.key.clone());
                        break;
                    }
                    if take_slack_message(batch, &channel, ts, msg, now_ms) {
                        processed += 1;
                    }
                    advance_iso_cursor(&mut last_ts, &mut tie_ids, ts, ts);
                }
                if capped {
                    // The rest of this window is read in the next check.
                    SourceWatermark {
                        cursor: last_ts,
                        cursor_tie_ids: tie_ids,
                        ..mark
                    }
                } else {
                    if let Some(top) = &wm.etag {
                        advance_iso_cursor(&mut last_ts, &mut tie_ids, top, top);
                    }
                    SourceWatermark {
                        cursor: last_ts,
                        cursor_tie_ids: tie_ids,
                        state_fingerprint: None,
                        etag: None,
                        ..mark
                    }
                }
            }
        };
        batch.pending_watermarks.push(mark);
    }
}

// ---------------------------------------------------------------------------
// Source 3B: Discord Passive Context Sweep (REST v10, ascending snowflake)
// ---------------------------------------------------------------------------

pub(super) async fn harvest_discord_passive(
    host: &Host,
    store: &ProactiveStore,
    settings: &ProactiveBotSettings,
    now_ms: i64,
    batch: &mut HarvestBatch,
) {
    let platforms = channels::platforms(host);
    let running = platforms.connections(host, ProactiveSourceKind::Discord);
    if running.is_empty() {
        return;
    }
    batch.sources_scanned.push("discord".into());

    for wm in due_channels(store, settings, ProactiveSourceKind::Discord, now_ms) {
        let channel_id = &wm.source_id.clone();
        let mute_key = format!("discord:{channel_id}");
        let shown = label(&settings.sources, ProactiveSourceKind::Discord, channel_id);
        let Some(connection_id) = channels::reader(
            host,
            ProactiveSourceKind::Discord,
            &settings.sources,
            channel_id,
            &running,
        )
        .await
        else {
            batch.incomplete_sources.push(mute_key);
            continue;
        };
        let draftable = can_draft(host, ProactiveSourceKind::Discord, &connection_id);
        let rules = rules_for(settings, &mute_key, now_ms);

        let messages = match platforms
            .discord_messages(
                host,
                &connection_id,
                channel_id,
                wm.cursor.as_deref(),
                MAX_MESSAGES_PER_CHANNEL as u8,
            )
            .await
        {
            Some(m) => m,
            None => {
                batch.incomplete_sources.push(mute_key);
                let failures = wm.consecutive_failures.saturating_add(1);
                let backoff_ms = (5_000i64 << failures.min(6)).min(300_000);
                batch.pending_watermarks.push(SourceWatermark {
                    consecutive_failures: failures,
                    backoff_until_ms: Some(now_ms + backoff_ms),
                    updated_at_ms: now_ms,
                    ..wm
                });
                continue;
            }
        };

        let mut last_snowflake = wm.cursor.clone();
        for msg in messages.iter().take(MAX_MESSAGES_PER_CHANNEL) {
            if msg.author_is_bot {
                if last_snowflake
                    .as_deref()
                    .is_none_or(|prev| compare_snowflakes(&msg.id, prev).is_gt())
                {
                    last_snowflake = Some(msg.id.clone());
                }
                continue;
            }
            let safe_text = neutralize_channel_text(&msg.content);
            if safe_text.trim().is_empty() {
                last_snowflake = Some(msg.id.clone());
                continue;
            }

            if let Some(found) = signal(&safe_text, &rules) {
                let state_hash = sha256_hex(format!("discord:{channel_id}:{}", msg.id).as_bytes());
                let cause_key = format!("discord_msg:{channel_id}:{}:{}", msg.id, &state_hash[..8]);
                let draft_id = if found.needs_draft && draftable {
                    let id = format!("drf_{}", uuid::Uuid::new_v4().simple());
                    batch.drafts.push(ProactiveDraft {
                        id: id.clone(),
                        briefing_id: String::new(),
                        platform: ProactiveDraftPlatform::Discord,
                        connection_id: connection_id.clone(),
                        channel_id: channel_id.clone(),
                        channel_name: shown.clone(),
                        thread_ts: None,
                        reply_to_message_id: Some(msg.id.clone()),
                        author_label: msg.author_username.clone(),
                        source_excerpt: truncate_chars(&safe_text, 220),
                        draft_text: suggest_private_draft(&safe_text),
                        status: ProactiveDraftStatus::Pending,
                        external_message_id: None,
                        error_message: None,
                        created_at_ms: now_ms,
                        spent_at_ms: None,
                    });
                    Some(id)
                } else {
                    None
                };

                batch.items.push(ProactiveBriefingItem {
                    cause_key,
                    source_kind: ProactiveSourceKind::Discord,
                    urgency: found.urgency,
                    title: format!("Discord {shown}: message from {}", msg.author_username),
                    summary: truncate_chars(&safe_text, 200),
                    source_label: format!("Discord {shown}"),
                    mute_source_id: mute_key.clone(),
                    updated_at_ms: parse_rfc3339_ms(&msg.timestamp).unwrap_or(now_ms),
                    thread_id: None,
                    external_url: None,
                    repo: None,
                    project_id: None,
                    draft_id,
                    why_surfaced: found.why,
                    watch: found.watch,
                });
            }

            last_snowflake = Some(msg.id.clone());
        }

        if messages.len() >= MAX_MESSAGES_PER_CHANNEL {
            batch.incomplete_sources.push(mute_key);
        }

        batch.pending_watermarks.push(SourceWatermark {
            source_kind: "discord_channel".into(),
            source_id: channel_id.clone(),
            epoch: None,
            cursor: last_snowflake,
            cursor_tie_ids: Vec::new(),
            etag: None,
            state_fingerprint: None,
            open_pr_fps_json: None,
            consecutive_failures: 0,
            backoff_until_ms: None,
            updated_at_ms: now_ms,
        });
    }
}
