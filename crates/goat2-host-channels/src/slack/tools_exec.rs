//! Runs one `slack.*` tool on one connection ([super::tools]): argument checks, the caller and
//! conversation preconditions, the helper calls, and untrusted framing of what Slack returns.

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use goat2_contracts::{SlackToolGate, SlackToolOptIns, SlackToolTier};
use goat2_host_kit::inline_marks::strip_inline_marks;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::tools::{
    SlackToolCall, SlackToolError, SlackToolErrorKind, SlackToolIo, UPLOAD_MAX_BYTES, untrusted,
};
use crate::fenced_upload::{self, HELD_FILE, HeldFile, Refused};
use crate::slack_agent::{GOAT_ICON, Target};
use goat2_host_kit::fenced_files::{FencedCaller, VAULT_FENCE_REASON};

const READ_TIMEOUT: Duration = Duration::from_secs(30);
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplyArgs {
    text: String,
    /// The router keeps the key; this side only accepts it.
    #[serde(rename = "clientRequestId")]
    _client_request_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ReadArgs {
    limit: Option<u32>,
    channel_id: Option<String>,
    thread_ts: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ReactArgs {
    name: String,
    message_ts: Option<String>,
    #[serde(default)]
    remove: bool,
    #[serde(rename = "clientRequestId")]
    _client_request_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UploadArgs {
    path: String,
    title: Option<String>,
    comment: Option<String>,
    #[serde(rename = "clientRequestId")]
    _client_request_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ChannelsArgs {
    query: Option<String>,
    types: Option<Vec<String>>,
    limit: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SendArgs {
    channel_id: Option<String>,
    user_id: Option<String>,
    text: String,
    thread_ts: Option<String>,
    #[serde(rename = "clientRequestId")]
    _client_request_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct JoinArgs {
    channel_id: String,
    #[serde(rename = "clientRequestId")]
    _client_request_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct MembersArgs {
    channel_id: Option<String>,
    limit: Option<u32>,
    cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct LookupArgs {
    user_id: Option<String>,
    email: Option<String>,
    query: Option<String>,
    #[serde(default)]
    include_bots: bool,
    #[serde(default)]
    include_deleted: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct HistoryArgs {
    channel_id: String,
    limit: Option<u32>,
    oldest: Option<String>,
    latest: Option<String>,
    cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
    query: String,
    count: Option<u32>,
}

fn decode<T: DeserializeOwned>(args: Value) -> Result<T, SlackToolError> {
    serde_json::from_value(args).map_err(|err| SlackToolError::invalid(err.to_string()))
}

fn bounded(value: Option<u32>, default: u32, max: u32) -> Result<u32, SlackToolError> {
    match value.unwrap_or(default) {
        n if (1..=max).contains(&n) => Ok(n),
        n => Err(SlackToolError::invalid(format!("{n} is outside 1..={max}"))),
    }
}

fn non_empty(field: &str, value: &str, max_chars: usize) -> Result<String, SlackToolError> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().count() > max_chars {
        return Err(SlackToolError::invalid(format!(
            "{field} must be 1 to {max_chars} characters"
        )));
    }
    Ok(trimmed.to_owned())
}

/// A Slack id: an uppercase letter from `first` then 8 to 31 uppercase letters or digits.
fn slack_id(field: &str, value: &str, first: &[u8]) -> Result<String, SlackToolError> {
    let id = value.trim();
    let ok = (9..=32).contains(&id.len())
        && first.contains(&id.as_bytes()[0])
        && id
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
    if !ok {
        return Err(SlackToolError::invalid(format!(
            "{field} must be a Slack id starting with one of {}",
            String::from_utf8_lossy(first)
        )));
    }
    Ok(id.to_owned())
}

fn slack_ts(field: &str, value: &str) -> Result<String, SlackToolError> {
    let ts = value.trim();
    let ok = ts.split_once('.').is_some_and(|(s, f)| {
        (1..=12).contains(&s.len())
            && (1..=9).contains(&f.len())
            && s.bytes().chain(f.bytes()).all(|b| b.is_ascii_digit())
    });
    if !ok {
        return Err(SlackToolError::invalid(format!(
            "{field} must be a Slack message timestamp"
        )));
    }
    Ok(ts.to_owned())
}

/// The Slack conversation types for `slack.channels_list`.
fn conversation_types(types: Option<Vec<String>>) -> Result<String, SlackToolError> {
    let Some(types) = types else {
        return Ok("public_channel,private_channel,mpim,im".into());
    };
    let mut out: Vec<&str> = Vec::new();
    for t in &types {
        let slack = match t.as_str() {
            "public" => "public_channel",
            "private" => "private_channel",
            "dm" => "im",
            "group_dm" => "mpim",
            other => {
                return Err(SlackToolError::invalid(format!(
                    "{other} is not one of public, private, dm, group_dm"
                )));
            }
        };
        if !out.contains(&slack) {
            out.push(slack);
        }
    }
    if out.is_empty() {
        return Err(SlackToolError::invalid("types must name at least one type"));
    }
    Ok(out.join(","))
}

/// Runs one Slack tool call. Every precondition fails closed before anything reaches Slack.
pub async fn run(
    io: &dyn SlackToolIo,
    call: &SlackToolCall<'_>,
    path: &str,
    args: Value,
) -> Result<Value, SlackToolError> {
    let Some(tier) = SlackToolTier::of_path(path) else {
        return Err(SlackToolError::invalid(format!(
            "{path} is not a Slack tool"
        )));
    };
    let gate = SlackToolGate::new(true, call.opt_ins, call.user_token.is_some());
    let refusal = if call.owner {
        gate.refusal(tier)
    } else {
        gate.external_refusal(tier)
    };
    if let Some(refusal) = refusal {
        return Err(SlackToolError::refused(refusal.code, refusal.message));
    }
    let exec = Exec { io, call, path };
    match path {
        "slack.reply" => exec.reply(decode(args)?).await,
        "slack.thread_read" => exec.thread_read(decode(args)?).await,
        "slack.react" => exec.react(decode(args)?).await,
        "slack.upload" => exec.upload(decode(args)?).await,
        "slack.channels_list" => exec.channels_list(decode(args)?).await,
        "slack.send" => exec.send(decode(args)?).await,
        "slack.join" => exec.join(decode(args)?).await,
        "slack.members_list" => exec.members_list(decode(args)?).await,
        "slack.user_lookup" => exec.user_lookup(decode(args)?).await,
        "slack.history" => exec.history(decode(args)?).await,
        "slack.search" => exec.search(decode(args)?).await,
        _ => Err(SlackToolError::invalid(format!(
            "{path} is not a Slack tool"
        ))),
    }
}

/// A caller who is not the owner reads a channel only by thread; a direct message is one
/// conversation either way.
fn thread_readable(owner: bool, channel: &str, thread_ts: Option<&str>) -> bool {
    owner || channel.starts_with('D') || thread_ts.is_some()
}

/// Channel history of a caller who is not the owner stays on the connection's allowlist.
fn history_listed(owner: bool, opt_ins: &SlackToolOptIns, channel: &str) -> bool {
    owner || opt_ins.history_channel_ids.iter().any(|id| id == channel)
}

/// The read tools [run] accepts on a connected workspace for the conversation of `target` itself.
/// The member check before a disclosure never applies here: the answer goes to the room it is
/// read from ([Exec::check_disclosure]).
pub fn own_read_tools(
    target: &Target,
    opt_ins: &SlackToolOptIns,
    owner: bool,
) -> Vec<&'static str> {
    let gate = SlackToolGate::new(true, opt_ins, false);
    let open = |tier| {
        let refusal = if owner {
            gate.refusal(tier)
        } else {
            gate.external_refusal(tier)
        };
        refusal.is_none()
    };
    let channel = target.channel_id.as_str();
    let mut tools = Vec::new();
    if open(SlackToolTier::Connected) && thread_readable(owner, channel, target.thread_ts()) {
        tools.push("slack.thread_read");
    }
    if open(SlackToolTier::History)
        && slack_id("channelId", channel, b"CGD").is_ok()
        && history_listed(owner, opt_ins, channel)
    {
        tools.push("slack.history");
    }
    tools
}

/// Opens the upload of an agent behind the Vault fence.
async fn open_fenced(caller: &FencedCaller, file: &Path) -> Result<std::fs::File, SlackToolError> {
    let (caller, path) = (caller.clone(), file.to_path_buf());
    let opened = tokio::task::spawn_blocking(move || fenced_upload::open(&caller, &path));
    let opened = opened
        .await
        .map_err(|_| SlackToolError::invalid("reading the file was interrupted"))?;
    let (real, opened) = opened.map_err(|refused| match refused {
        Refused::Fence(rule) => SlackToolError::refused(VAULT_FENCE_REASON, rule.text()),
        Refused::Unreadable => {
            SlackToolError::invalid(format!("{} cannot be read", file.display()))
        }
    })?;
    goat2_host_secrets::check_outbound_upload_path(&real)
        .map_err(|err| SlackToolError::refused(err.code, err.message))?;
    Ok(opened)
}

struct Exec<'a, 'c> {
    io: &'a dyn SlackToolIo,
    call: &'a SlackToolCall<'c>,
    path: &'a str,
}

impl Exec<'_, '_> {
    async fn ask(
        &self,
        method: &str,
        extra: Value,
        timeout: Duration,
    ) -> Result<Value, SlackToolError> {
        let mut params =
            json!({"connectionId": self.call.connection_id, "leaseSeq": self.call.lease_seq});
        if let (Some(p), Some(e)) = (params.as_object_mut(), extra.as_object()) {
            p.extend(e.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        self.io
            .request(method, params, timeout)
            .await
            .map_err(|err| SlackToolError::transport(self.path, err))
    }

    fn target(&self) -> Result<&Target, SlackToolError> {
        self.call.target.ok_or_else(|| {
            SlackToolError::refused(
                "slack_conversation_required",
                "This works only in a thread that answers a Slack conversation; pass channelId (and threadTs) to name one.",
            )
        })
    }

    fn owner_only(&self) -> Result<(), SlackToolError> {
        if self.call.owner {
            Ok(())
        } else {
            Err(SlackToolError::owner_only())
        }
    }

    /// Text with the bound bot's name: as the post's `username`, or before the text when the
    /// workspace refuses `chat:write.customize`.
    fn named(&self, params: &mut Value, text: String) {
        match (self.call.bot_name, self.call.no_customize) {
            (Some(name), false) => {
                params["username"] = json!(name);
                params["iconUrl"] = json!(GOAT_ICON);
                params["text"] = json!(text);
            }
            (Some(name), true) => params["text"] = json!(format!("{name}: {text}")),
            (None, _) => params["text"] = json!(text),
        }
    }

    async fn post(&self, mut params: Value) -> Result<Value, SlackToolError> {
        let channel = params["channelId"].as_str().unwrap_or_default();
        if let Some(text) = params["text"].as_str() {
            goat2_host_secrets::scan_outbound_egress("slack_tool", channel, text.as_bytes())
                .map_err(|hold| SlackToolError::refused(hold.code, hold.confirmation_prompt))?;
        }
        match self
            .ask("slack/tool_post", params.clone(), READ_TIMEOUT)
            .await
        {
            // The name could not be set: post once more with it before the text.
            Err(err) if err.code == "slack_missing_scope" && params.get("username").is_some() => {
                let name = params["username"].as_str().unwrap_or_default().to_owned();
                let text = params["text"].as_str().unwrap_or_default().to_owned();
                if let Some(p) = params.as_object_mut() {
                    p.remove("username");
                    p.remove("iconUrl");
                }
                params["text"] = json!(format!("{name}: {text}"));
                self.ask("slack/tool_post", params, READ_TIMEOUT).await
            }
            other => other,
        }
    }

    async fn reply(&self, args: ReplyArgs) -> Result<Value, SlackToolError> {
        let target = self.target()?;
        let text = non_empty("text", &strip_inline_marks(&args.text), 12_000)?;
        let mut params = json!({"channelId": target.channel_id});
        if let Some(ts) = target.thread_ts() {
            params["threadTs"] = json!(ts);
        }
        self.named(&mut params, text);
        let posted = self.post(params).await?;
        Ok(json!({"posted": true, "channelId": target.channel_id, "ts": posted["ts"]}))
    }

    async fn thread_read(&self, args: ReadArgs) -> Result<Value, SlackToolError> {
        let limit = bounded(args.limit, 50, 200)?;
        let (channel, thread_ts) = match (args.channel_id, args.thread_ts) {
            (None, None) => {
                let target = self.target()?;
                (
                    target.channel_id.clone(),
                    target.thread_ts().map(str::to_owned),
                )
            }
            (None, Some(_)) => return Err(SlackToolError::invalid("threadTs needs channelId")),
            (Some(channel), ts) => {
                let channel = slack_id("channelId", &channel, b"CGD")?;
                let ts = ts.map(|t| slack_ts("threadTs", &t)).transpose()?;
                let own = self
                    .call
                    .target
                    .is_some_and(|t| t.channel_id == channel && ts.as_deref() == t.thread_ts());
                if !own {
                    self.owner_only()?;
                }
                (channel, ts)
            }
        };
        if !thread_readable(self.call.owner, &channel, thread_ts.as_deref()) {
            return Err(SlackToolError::refused(
                "slack_thread_required",
                "This command has no Slack thread. Use slack.history for an allowed channel.",
            ));
        }
        let mut params = json!({"channelId": channel, "limit": limit});
        if let Some(ts) = thread_ts {
            params["threadTs"] = json!(ts);
        }
        let read = self.ask("slack/thread_read", params, READ_TIMEOUT).await?;
        Ok(untrusted("slack.thread_read", &read))
    }

    async fn react(&self, args: ReactArgs) -> Result<Value, SlackToolError> {
        let target = self.target()?;
        let name = args.name.trim().trim_matches(':').to_owned();
        let valid = !name.is_empty()
            && name.len() <= 100
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_+'-".contains(&b));
        if !valid {
            return Err(SlackToolError::invalid("name must be an emoji name"));
        }
        let ts = args
            .message_ts
            .map(|ts| ts.trim().to_owned())
            .unwrap_or_else(|| target.message_ts.clone());
        // Only a message of this conversation: the one being answered, the thread root, or one
        // the thread itself lists (a plain DM is the conversation).
        let known = [
            Some(target.message_ts.as_str()),
            target.inbound_thread_ts.as_deref(),
            target.conversation_thread_ts.as_deref(),
        ];
        let in_conversation = known.contains(&Some(ts.as_str()))
            || match target.thread_ts() {
                None => target.is_dm,
                Some(thread) => {
                    let read =
                        json!({"channelId": target.channel_id, "threadTs": thread, "limit": 200});
                    let read = self.ask("slack/thread_read", read, READ_TIMEOUT).await?;
                    read["messages"]
                        .as_array()
                        .is_some_and(|m| m.iter().any(|m| m["ts"] == ts.as_str()))
                }
            };
        if !in_conversation {
            return Err(SlackToolError::refused(
                "slack_message_outside_conversation",
                "That message is not in this Slack conversation.",
            ));
        }
        let action = if args.remove { "remove" } else { "add" };
        let params = json!({"action": action, "channelId": target.channel_id, "timestamp": ts, "name": name});
        let done = self.ask("slack/react", params, READ_TIMEOUT).await?;
        Ok(json!({"action": action, "name": name, "ts": ts, "changed": done["changed"]}))
    }

    async fn upload(&self, args: UploadArgs) -> Result<Value, SlackToolError> {
        let target = self.target()?;
        let file = Path::new(args.path.trim());
        if !file.is_absolute() {
            return Err(SlackToolError::invalid("path must be absolute"));
        }
        // First, because the other checks can tell whether a name in a hidden folder exists.
        let held = match self.call.fenced {
            Some(caller) => Some(open_fenced(caller, file).await?),
            None => None,
        };
        goat2_host_secrets::check_outbound_upload_path(file)
            .map_err(|err| SlackToolError::refused(err.code, err.message))?;
        let meta = match &held {
            Some(held) => held.metadata(),
            None => std::fs::metadata(file),
        };
        let meta = meta.map_err(|err| {
            SlackToolError::invalid(format!("{} cannot be read: {err}", file.display()))
        })?;
        if !meta.is_file() {
            return Err(SlackToolError::invalid(format!(
                "{} is not a file",
                file.display()
            )));
        }
        if meta.len() == 0 || meta.len() > UPLOAD_MAX_BYTES {
            return Err(SlackToolError::invalid(format!(
                "the file must hold 1 byte to {UPLOAD_MAX_BYTES} bytes"
            )));
        }
        if held.is_none() {
            // The sender checks the bytes of a held file, because it reads them only then.
            goat2_host_secrets::check_outbound_upload_file(file)
                .map_err(|err| SlackToolError::refused(err.code, err.message))?;
        }
        let mut params = json!({
            "channelId": target.channel_id,
            "path": file.display().to_string(),
            "maxBytes": UPLOAD_MAX_BYTES,
        });
        if let Some(ts) = target.thread_ts() {
            params["threadTs"] = json!(ts);
        }
        if let Some(title) = args.title {
            let clean_title = non_empty("title", &title, 250)?;
            goat2_host_secrets::check_outbound_upload_text(&clean_title)
                .map_err(|err| SlackToolError::refused(err.code, err.message))?;
            params["title"] = json!(clean_title);
        }
        if let Some(comment) = args.comment {
            let clean_comment = non_empty("comment", &strip_inline_marks(&comment), 4000)?;
            goat2_host_secrets::check_outbound_upload_text(&clean_comment)
                .map_err(|err| SlackToolError::refused(err.code, err.message))?;
            params["comment"] = json!(clean_comment);
        }
        let held = held.map(HeldFile::new);
        if let Some(held) = &held {
            params[HELD_FILE] = json!(held.id);
        }
        let uploaded = self.ask("slack/upload", params, UPLOAD_TIMEOUT).await?;
        Ok(json!({"uploaded": true, "fileId": uploaded["fileId"], "bytes": meta.len()}))
    }

    async fn channels_list(&self, args: ChannelsArgs) -> Result<Value, SlackToolError> {
        if !self.call.owner {
            let target = self.target()?;
            let mut channel = self
                .ask(
                    "slack/channel_info",
                    json!({"channelId":target.channel_id}),
                    READ_TIMEOUT,
                )
                .await?;
            if channel["id"] != target.channel_id {
                return Err(super::tools::workspace_mismatch());
            }
            channel["teamId"] = json!(target.team_id);
            let types = conversation_types(args.types)?;
            bounded(args.limit, 200, 1000)?;
            let kind = if target.is_dm {
                "im"
            } else if channel["isMpim"] == true {
                "mpim"
            } else if channel["isPrivate"] == true {
                "private_channel"
            } else {
                "public_channel"
            };
            channel["kind"] = json!(match kind {
                "im" => "dm",
                "mpim" => "group_dm",
                "private_channel" => "private",
                _ => "public",
            });
            let query = args
                .query
                .map(|q| non_empty("query", &q, 100))
                .transpose()?
                .unwrap_or_default()
                .to_lowercase();
            let matches = types.split(',').any(|ty| ty == kind)
                && (channel["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_lowercase()
                    .contains(&query)
                    || target.channel_id.to_lowercase().contains(&query));
            let channels: Vec<_> = matches.then_some(channel).into_iter().collect();
            return Ok(untrusted(
                "slack.channels_list",
                &json!({"connectionId":target.connection_id,"channels":channels,"truncated":false,"currentConversationOnly":true}),
            ));
        }
        let mut params = json!({
            "types": conversation_types(args.types)?,
            "limit": bounded(args.limit, 200, 1000)?,
        });
        if let Some(query) = args.query {
            params["query"] = json!(non_empty("query", &query, 100)?);
        }
        let mut found = self
            .ask("slack/channels_list", params, READ_TIMEOUT)
            .await?;
        found["connectionId"] = json!(self.call.connection_id);
        Ok(untrusted("slack.channels_list", &found))
    }

    async fn send(&self, args: SendArgs) -> Result<Value, SlackToolError> {
        self.owner_only()?;
        let text = non_empty("text", &strip_inline_marks(&args.text), 12_000)?;
        let thread_ts = args
            .thread_ts
            .map(|t| slack_ts("threadTs", &t))
            .transpose()?;
        let channel = match (args.channel_id, args.user_id) {
            (Some(channel), None) => {
                let channel = slack_id("channelId", &channel, b"CGD")?;
                let direct = channel.starts_with('D');
                if !crate::channel_scope::channel_in_scope(
                    self.call.scope_listed,
                    self.call.allowed_channel_ids,
                    direct,
                    &channel,
                    None,
                ) {
                    return Err(SlackToolError::refused(
                        "slack_channel_not_in_scope",
                        format!(
                            "{channel} is outside this Slack connection's channel list. Add it under Settings > Channels > Slack, or send to a person by userId."
                        ),
                    ));
                }
                channel
            }
            (None, Some(user)) => {
                let user = slack_id("userId", &user, b"UW")?;
                let opened = self
                    .ask("slack/open_dm", json!({"userId": user}), READ_TIMEOUT)
                    .await?;
                let Some(channel) = opened["channelId"].as_str() else {
                    return Err(SlackToolError::new(
                        SlackToolErrorKind::Failed,
                        "slack_failed",
                        "Slack opened no direct message channel",
                    ));
                };
                channel.to_owned()
            }
            _ => {
                return Err(SlackToolError::invalid(
                    "pass exactly one of channelId or userId",
                ));
            }
        };
        let mut params = json!({"channelId": channel});
        if let Some(ts) = &thread_ts {
            params["threadTs"] = json!(ts);
        }
        self.named(&mut params, text);
        let posted = self.post(params).await?;
        Ok(json!({
            "posted": true,
            "connectionId": self.call.connection_id,
            "channelId": channel,
            "ts": posted["ts"],
        }))
    }

    async fn join(&self, args: JoinArgs) -> Result<Value, SlackToolError> {
        self.owner_only()?;
        let channel = slack_id("channelId", &args.channel_id, b"C")?;
        let done = self
            .ask("slack/join", json!({"channelId": channel}), READ_TIMEOUT)
            .await?;
        Ok(json!({"joined": true, "channelId": channel, "alreadyIn": done["alreadyIn"]}))
    }

    async fn members_list(&self, args: MembersArgs) -> Result<Value, SlackToolError> {
        let channel = match args.channel_id {
            Some(id) => slack_id("channelId", &id, b"CGD")?,
            None => self.target()?.channel_id.clone(),
        };
        if !self.call.owner {
            self.check_disclosure(&channel).await?;
        }
        let mut params = json!({"channelId": channel, "limit": bounded(args.limit, 100, 200)?});
        if let Some(cursor) = args.cursor {
            params["cursor"] = json!(non_empty("cursor", &cursor, 512)?);
        }
        let found = self.ask("slack/members", params, READ_TIMEOUT).await?;
        Ok(untrusted("slack.members_list", &found))
    }

    async fn user_lookup(&self, args: LookupArgs) -> Result<Value, SlackToolError> {
        let mut params = match (args.user_id, args.email, args.query) {
            (Some(id), None, None) => json!({"userId": slack_id("userId", &id, b"UW")?}),
            (None, Some(email), None) => json!({"email": non_empty("email", &email, 254)?}),
            (None, None, Some(query)) => json!({"query": non_empty("query", &query, 100)?}),
            _ => {
                return Err(SlackToolError::invalid(
                    "pass exactly one of userId, email or query",
                ));
            }
        };
        params["includeBots"] = json!(args.include_bots);
        params["includeDeleted"] = json!(args.include_deleted);
        let found = self.ask("slack/user_lookup", params, READ_TIMEOUT).await?;
        Ok(untrusted("slack.user_lookup", &found))
    }

    async fn history(&self, args: HistoryArgs) -> Result<Value, SlackToolError> {
        let channel = slack_id("channelId", &args.channel_id, b"CGD")?;
        if !self.call.owner {
            if !history_listed(self.call.owner, self.call.opt_ins, &channel) {
                return Err(SlackToolError::refused(
                    "slack_channel_not_allowed",
                    format!(
                        "{channel} is not on the channel history allowlist (Settings > Channels > Slack)."
                    ),
                ));
            }
            self.check_disclosure(&channel).await?;
        }
        let mut params = json!({"channelId": channel, "limit": bounded(args.limit, 50, 200)?});
        for (key, value) in [("oldest", args.oldest), ("latest", args.latest)] {
            if let Some(value) = value {
                params[key] = json!(non_empty(key, &value, 32)?);
            }
        }
        if let Some(cursor) = args.cursor {
            params["cursor"] = json!(non_empty("cursor", &cursor, 512)?);
        }
        let read = self
            .ask("slack/channel_history", params, READ_TIMEOUT)
            .await?;
        Ok(untrusted("slack.history", &read))
    }

    async fn search(&self, args: SearchArgs) -> Result<Value, SlackToolError> {
        if !self.call.search_ok {
            return Err(SlackToolError::refused(
                "slack_search_owner_dm_only",
                "Slack search runs only in the owner's GOAT conversations or the owner's own direct messages with the bot.",
            ));
        }
        let Some(token) = self.call.user_token else {
            return Err(SlackToolError::refused(
                "slack_search_opt_in_required",
                "Search has no user token. Add one in Settings > Channels > Slack.",
            ));
        };
        let params = json!({
            "userToken": token,
            "teamId": self.call.team_id,
            "query": non_empty("query", &args.query, 500)?,
            "count": bounded(args.count, 20, 50)?,
        });
        let found = self.ask("slack/search", params, READ_TIMEOUT).await?;
        Ok(untrusted("slack.search", &found))
    }

    /// The members of `channel`, only from a complete, well-formed answer: anything else cannot
    /// prove who would see the answer.
    async fn member_ids(&self, channel: &str) -> Result<HashSet<String>, SlackToolError> {
        let got = self
            .ask(
                "slack/member_ids",
                json!({"channelId": channel}),
                READ_TIMEOUT,
            )
            .await?;
        let ids: Option<HashSet<String>> = (got["truncated"] == false)
            .then(|| got["memberIds"].as_array())
            .flatten()
            .and_then(|ids| ids.iter().map(|v| v.as_str().map(str::to_owned)).collect());
        ids.filter(|ids| !ids.is_empty()).ok_or_else(|| {
            SlackToolError::refused(
                "slack_disclosure_unverifiable",
                format!("Slack did not list every member of {channel}, so who would see the answer is unknown."),
            )
        })
    }

    /// An external caller reads another channel only when the person asking is in it and everyone
    /// in the conversation that sees the answer can already read it.
    async fn check_disclosure(&self, channel: &str) -> Result<(), SlackToolError> {
        let Some(source) = self.call.target else {
            return Err(SlackToolError::refused(
                "slack_disclosure_unverifiable",
                "Only a thread that answers a Slack conversation can read another channel for people writing in Slack.",
            ));
        };
        if source.channel_id == channel {
            return Ok(());
        }
        let readers = self.member_ids(channel).await?;
        if !readers.contains(&source.user_id) {
            return Err(SlackToolError::refused(
                "slack_disclosure_refused",
                "The person asking is not a member of that channel.",
            ));
        }
        if source.is_dm {
            return Ok(());
        }
        let audience = self.member_ids(&source.channel_id).await?;
        if !audience.is_subset(&readers) {
            return Err(SlackToolError::refused(
                "slack_disclosure_refused",
                "Some people in this conversation are not members of that channel, so the answer would show it to them.",
            ));
        }
        // Public channels can have readers beyond the enumerated members.
        let info = self
            .ask(
                "slack/channel_info",
                json!({"channelId":source.channel_id}),
                READ_TIMEOUT,
            )
            .await?;
        if info["id"] != source.channel_id || info["isPrivate"] != true {
            return Err(SlackToolError::refused(
                "slack_disclosure_refused",
                "A shared channel must be private to show information from another channel.",
            ));
        }
        Ok(())
    }
}
