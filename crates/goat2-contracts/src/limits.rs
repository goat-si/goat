//! Fixed bounds from the Part 1 design. Hosts enforce them; contracts only name them.
//!
//! Format freeze (owner, 2026-11-28): format v1 of `goat.jsonl` lines and `card.json` freezes at the
//! goat2 merge where lane A's store first writes these files (`cards.sqlite` is a cache and may
//! change freely). Before that, contract changes need no legacy readers. After it, persisted shapes
//! change only additively (new optional fields, new event types that readers skip, see
//! [crate::log::parse_log_line]) or bump the format version with a reader for the old one. The
//! `frozen_v1` test pins a sample log and card file so a breaking change fails CI.

/// Format version written on every `goat.jsonl` line (`v`). Readers understand older versions;
/// the log is never migrated.
/// New values of persisted closed enums, including `RequestKind` and `RequestOutcome`, are
/// additive under the no-downgrade rule: an older build must not read data written by a newer one.
/// Step 3h-2 adds `RequestKind` `secret` / `usage_limit`, `RequestOutcome` `expired` / `withdrawn` /
/// `saved`
/// and the open enums `RequestOrigin`, `GoatBotAlerts` and `ChannelAttentionKind`, under that rule.
pub const LOG_FORMAT_VERSION: u32 = 1;

/// `v` of a `provider.switched` line (C5-24): one above [LOG_FORMAT_VERSION], so a reader that
/// does not fold the move stops at it (unsupported line: the thread reads as written by a newer
/// build) instead of skipping it and folding later lines, such as the next `run.started` and its
/// engine ref, under the old instance. A `checkpoint` whose fold holds a pending handoff is written
/// at this version too, so the fence survives compaction (the switch moved into a sealed segment,
/// the hot log starting at that checkpoint). A reader that folds `provider.switched` reads a line
/// whose `v` equals its event's `LogEvent::line_version`; every other line stays at
/// [LOG_FORMAT_VERSION].
pub const PROVIDER_SWITCHED_LINE_VERSION: u32 = 2;

/// Goal events and checkpoints holding a goal fence readers predating the goal fold, including
/// readers that already support the version 2 provider handoff.
pub const GOAL_LINE_VERSION: u32 = 3;

/// Session-cleared events (`session.cleared`) fence readers predating the session-clear fold so
/// older builds do not skip the event and continue resuming the cleared native provider session.
pub const SESSION_CLEARED_LINE_VERSION: u32 = 4;

/// Branch-switched events (`branch.switched`) and checkpoints whose fold holds `branchState` fence
/// readers predating the branch fold so older builds never skip a rewind/branch switch or resume
/// a diverged native provider session.
pub const BRANCH_LINE_VERSION: u32 = 5;

/// Bot instructions limit in characters (Unicode scalar values), checked by serde and by the JSON
/// Schema `maxLength` alike (v1 `BotInstructions`).
pub const BOT_INSTRUCTIONS_MAX_CHARS: usize = 16384;
/// v1 `BotInstructions` also caps UTF-8 bytes. JSON Schema cannot express a byte limit, so the
/// contract does not carry it; the host's bot store enforces it when it writes `bots/<botId>.json`.
pub const BOT_INSTRUCTIONS_MAX_BYTES: usize = 16384;
/// `BotProfile.approvedFallbacks`: at most this many backup models per bot (S5c-C1b).
pub const BOT_APPROVED_FALLBACKS_MAX: usize = 4;
/// `RequestOpened.context`, in characters (lane P2-E; v1 decision context has no cap).
pub const REQUEST_CONTEXT_MAX_CHARS: usize = 4000;

// Wire bounds of one `DecisionItem` (C5-21, lane E): applied by `DecisionItem::clamp_for_wire`
// when a host builds an item for the inbox feed or an agent tool, so one item always fits an inbox
// part and a WebSocket message. Characters are Unicode scalar values. v1 bounded only the request
// input (1 to 20 options, decisions.ts:112) and the reasons (2,000); the rest are GOAT 2's choice.
/// Options of one decision (v1 `DecisionRequestInput`, decisions.ts:112).
pub const DECISION_OPTIONS_MAX: usize = 20;
/// Questions of one projected engine request kept on the item.
pub const DECISION_QUESTIONS_MAX: usize = 4;
/// Options of one projected question kept on the item.
pub const DECISION_QUESTION_OPTIONS_MAX: usize = 8;
/// An item's `title`.
pub const DECISION_TITLE_MAX_CHARS: usize = 500;
/// A question's text.
pub const DECISION_QUESTION_MAX_CHARS: usize = 1000;
/// An option label or a question header.
pub const DECISION_LABEL_MAX_CHARS: usize = 200;
/// An option's consequence or description, a question's initial answer, an option preview.
pub const DECISION_DETAIL_MAX_CHARS: usize = 300;
/// A thread title, `answeredBy`, `answeredByLabel`, `escalation.by`.
pub const DECISION_NAME_MAX_CHARS: usize = 200;
/// The shown `answer`.
pub const DECISION_ANSWER_MAX_CHARS: usize = 4000;
/// A projected approval's `prompt` (a command or a file change summary).
pub const DECISION_PROMPT_MAX_CHARS: usize = 4000;
/// An option or question id: never cut; a longer one leaves its option or question out.
pub const DECISION_ID_MAX_CHARS: usize = 256;
/// A question option's `value` (the answer sent back): never cut; a longer one leaves the
/// option out.
pub const DECISION_VALUE_MAX_CHARS: usize = 256;
/// Most bytes of JSON one clamped `DecisionItem` serializes to, with every field at its bound
/// (host-made ids and timestamps included, each at most [DECISION_ID_MAX_CHARS]) and every
/// character escaped as `\u00XX`; half of [INBOX_PART_MAX_BYTES].
pub const DECISION_ITEM_MAX_BYTES: usize = 512 * 1024;

/// Format version of `card.json` (`CardFile.v`).
pub const CARD_FILE_FORMAT_VERSION: u32 = 1;
/// `CardFile.v` while its fold holds a pending handoff (C5-24): a cache an older store cannot use
/// (its decoder takes only [CARD_FILE_FORMAT_VERSION]), so it rebuilds from the log and stops at
/// the v 2 switch or checkpoint line ([PROVIDER_SWITCHED_LINE_VERSION]) instead of trusting a card
/// at the log tail and dropping the pending handoff. Covers `card.json` and the card index row,
/// which stores the same document. A reader with the fold takes a card file whose `v` is
/// [crate::CardFile::version_for] its fold.
pub const CARD_FILE_PENDING_HANDOFF_VERSION: u32 = 2;

/// A cached card holding a goal must be rejected by older stores and rebuilt from the fenced log.
pub const CARD_FILE_GOAL_VERSION: u32 = 3;

/// A cached card holding `fold.branchState` must be rejected by older stores and rebuilt from the
/// fenced log (`BRANCH_LINE_VERSION`). Takes precedence over goal and pending-handoff versions.
pub const CARD_FILE_BRANCH_VERSION: u32 = 4;

/// u64 counters on the wire (seq, cardSeq, generation, sizes, offsets, durations, token counts)
/// stay at or below this so JavaScript numbers are exact. Generated JSON Schemas carry it as
/// `maximum` on every `uint64`.
pub const MAX_SAFE_WIRE_INTEGER: u64 = (1 << 53) - 1;

/// `ThreadCard.title`, in characters (Unicode scalar values).
pub const CARD_TITLE_MAX_CHARS: usize = 200;
/// `ThreadCard.needsYou.summary` and `request.opened.summary`, in characters.
pub const NEEDS_YOU_SUMMARY_MAX_CHARS: usize = 200;
/// `ThreadCard.lastExcerpt`, in characters.
pub const CARD_EXCERPT_MAX_CHARS: usize = 280;
/// `ThreadCard.latestRunReason`, in characters.
pub const LATEST_RUN_REASON_MAX_CHARS: usize = 280;
/// Maximum wire-only linked pull requests projected on one `ThreadCard`.
pub const CARD_PULL_REQUESTS_MAX: usize = 32;
/// `child.reported.summary`, in UTF-8 bytes (8 KB).
pub const CHILD_SUMMARY_MAX_BYTES: usize = 8 * 1024;
/// Item bodies above this many UTF-8 bytes go to `blobs/<itemId>.txt`.
pub const BLOB_THRESHOLD_BYTES: usize = 64 * 1024;
/// A tool's kept output (command_execution / dynamic_tool, `ItemCompleted.blob`), in UTF-8 bytes
/// with [TOOL_OUTPUT_TRUNCATED_MARKER] included (owner 2026-12-01; v1 `WireProjection.ts`
/// `MAX_ON_DEMAND_BYTES`).
pub const TOOL_OUTPUT_BLOB_MAX_BYTES: usize = 256 * 1024;
/// The largest tool output that is kept (a dynamic tool's strings and keys counted): the secret
/// ruleset reads an output whole before it is cut, so a rule never misses a secret for want of
/// context; a larger output is not kept (no blob, `outputOmitted` stays).
pub const TOOL_OUTPUT_READ_MAX_BYTES: usize = 64 * 1024 * 1024;
/// Ends a dynamic tool's kept output that was cut: its start is kept, as v1's detail view kept it
/// (`WireProjection.ts` `truncateDetail`).
pub const TOOL_OUTPUT_TRUNCATED_MARKER: &str = "\n… output truncated";
/// Starts a command's kept output that was cut: its end is kept, as v1 kept a command's persisted
/// output (`CommandOutputHub.ts` `persistedCommandOutput`); the same line as the Codex driver's.
pub const TOOL_OUTPUT_EARLIER_MARKER: &str = "[earlier output not kept]\n";

/// Upper bound for the GOAT2_MAX_RUNS override; the host default has no fixed run cap.
pub const MAX_CONCURRENT_RUNS: usize = 4;
/// Concurrent agent process starts.
pub const MAX_CONCURRENT_STARTS: usize = 2;
/// Concurrent children per bot thread.
pub const MAX_CHILDREN_PER_BOT: usize = 4;
/// Child depth. A worker thread may not start another child.
pub const MAX_CHILD_DEPTH: usize = 1;

/// A thread idle this many seconds has lost its engine process and prompt cache (bot briefs read
/// it); an idle resumable engine stops earlier ([ENGINE_IDLE_RECLAIM_FOCUSED_SECS]).
pub const ENGINE_IDLE_STOP_SECS: u64 = 10 * 60;
/// Part 4 P4-D: the one focused thread (the most recently used thread someone watches) keeps its
/// idle, resumable engine this many seconds after its last run; the next turn then resumes it.
pub const ENGINE_IDLE_RECLAIM_FOCUSED_SECS: u64 = 120;
/// Part 4 P4-D: every other idle, resumable engine is stopped after this many seconds. An engine
/// that cannot resume, or that still runs background work, is never stopped for idleness.
pub const ENGINE_IDLE_RECLAIM_UNFOCUSED_SECS: u64 = 30;
/// Part 4 P4-D (PERF-P1-03): a thread actor whose idle engine was stopped, with nothing in flight,
/// leaves host memory after this many more seconds; its next message starts a fresh one.
/// Perf-R2: one minute (was ten): the actor holds no engine by then, and a fresh one is cheap.
pub const ACTOR_IDLE_RETENTION_SECS: u64 = 60;
/// Perf-R2: a terminal nobody watches (no live subscriber) compresses its scrollback buffer after
/// this many seconds without output; the next output or read decompresses it.
/// `GOAT2_TERMINAL_IDLE_SUSPEND_SECS` overrides it on a machine (`0` turns suspending off).
pub const TERMINAL_HISTORY_IDLE_SUSPEND_SECS: u64 = 60;
/// Perf-R2: an ended terminal (its last output kept readable) compresses its scrollback buffer this
/// many seconds after it ended, watched or not.
pub const TERMINAL_HISTORY_EXITED_SUSPEND_SECS: u64 = 5;
/// An opted-in stdio MCP server (`HostSettings.mcp_lazy_start_servers`) is stopped after this many seconds with
/// nothing in flight, and started again on the next call (PERF-P0-09).
pub const MCP_LAZY_IDLE_RECLAIM_SECS: u64 = 2 * 60;
/// `collect` follow-ups that arrive within this window become one run.
pub const COLLECT_WINDOW_MS: u64 = 500;
/// Children that report within this window wake the parent once.
pub const CHILD_WAKE_COALESCE_MS: u64 = 500;
/// Subscribers further behind than this many events get a checkpoint snapshot.
pub const REPLAY_MAX_EVENTS: usize = 128;
/// Subscribers further behind than this many bytes get a checkpoint snapshot.
pub const REPLAY_MAX_BYTES: usize = 1024 * 1024;
/// Default turns a compact mobile fresh replay opens with.
pub const COMPACT_REPLAY_MAX_TURNS: usize = 3;
/// Default raw JSONL byte budget for a compact mobile fresh replay (including the latest turn).
pub const COMPACT_REPLAY_MAX_BYTES: usize = 128 * 1024;
/// Maximum finished log lines packed into one `thread_event_batch` replay frame.
pub const REPLAY_BATCH_MAX_EVENTS: usize = 128;
/// Target raw JSONL byte cap for one `thread_event_batch` replay frame (always at least one line).
pub const REPLAY_BATCH_MAX_BYTES: usize = 64 * 1024;
/// The live tail the host keeps of one streaming `command_output` item, in UTF-16 units (v1
/// `TERMINAL_OUTPUT_TAIL_CHARS`, packages/shared/src/terminalOutput.ts:42 at 916b5ccc1b2). A host
/// limit, not a wire rule: earlier output is dropped from memory and a snapshot sends at most this
/// many units, starting at the tail's base (`text_append` `replace`). The UI may keep the same
/// bound.
pub const COMMAND_OUTPUT_TAIL_UTF16: usize = 64 * 1024;
/// Streaming `command_output` items the host keeps a tail for at once (v1 `MAX_LIVE_COMMANDS`);
/// past it the least recently written loses its tail (its length is kept, so offsets stay right).
pub const COMMAND_OUTPUT_LIVE_MAX: usize = 64;
/// A subscriber whose unsent `command_output` text for one item grows past this many UTF-16 units
/// gets the item's tail again (a `replace` append) instead of the appends (v1
/// `COMMAND_OUTPUT_MAX_APPEND_CHARS`).
pub const COMMAND_OUTPUT_BEHIND_UTF16: usize = 16 * 1024;
/// Most bytes of JSON the `items` of one `inbox` part serialize to (C5-20, lane E): a host splits
/// a larger inbox into parts for a subscription that set `acceptParts`. The one exception is a part
/// that holds a single item whose JSON alone is larger (the host never cuts an item; see
/// `HostFrame::Inbox`), so a client must not refuse a bigger part. Not checked by serde.
pub const INBOX_PART_MAX_BYTES: usize = 1024 * 1024;
/// Most thread ids an `inbox` frame's `unreadable` names (C5-31); its `total` counts the rest.
pub const INBOX_UNREADABLE_IDS_MAX: usize = 64;
/// Most presets in [crate::HostSettings::snooze_presets] (v1 `MAX_SNOOZE_PRESETS`, snoozePresets.ts:5).
pub const MAX_SNOOZE_PRESETS: usize = 8;
/// Longest `after` snooze preset, in minutes: 30 days (v1 `MAX_SNOOZE_PRESET_MINUTES`,
/// snoozePresets.ts:4).
pub const MAX_SNOOZE_PRESET_MINUTES: u32 = 30 * 24 * 60;
/// Longest `InboxPart.snapshotId`, in characters (ASCII only).
pub const INBOX_SNAPSHOT_ID_MAX_CHARS: usize = 64;
/// Maximum UTF-16 units in a client frame request or subscription id.
pub const CLIENT_FRAME_ID_MAX_UTF16: usize = 256;
/// Largest client WebSocket message (and frame) the host accepts. Client frames carry text only;
/// attachment bytes travel as blob references, so this bounds a pasted prompt.
pub const WS_MAX_CLIENT_MESSAGE_BYTES: usize = 8 * 1024 * 1024;
/// Largest frame (one serialized JSON message) a host sends (C5-28; M-A and R-D for the phone and
/// relay paths, lane E): the mirror of [WS_MAX_CLIENT_MESSAGE_BYTES]. A host never sends a frame
/// above it.
/// 1. Each producer keeps its frames under the cap by its own budget: `read_page` and the replay
///    on subscribe stop at [REPLAY_MAX_BYTES] of encoded lines, inbox parts at
///    [INBOX_PART_MAX_BYTES], file contents at [WORKSPACE_FILE_CONTENTS_MAX_BYTES], git status at
///    [WORKSPACE_GIT_STATUS_MAX_PATH_BYTES], command output goes as a tail in pieces, and an
///    item's text above [BLOB_THRESHOLD_BYTES] is kept in a blob. These budgets have documented
///    exceptions: a page's first line and an inbox part's single item may be larger than their
///    budget, replay over its budget falls back to a snapshot, and only item text fields are
///    blobbed (other large event fields are not). Rules 2 and 3 catch whatever still exceeds the
///    cap.
/// 2. A frame that would still be over the cap is never sent truncated. A subscription's frame
///    becomes an `error` frame for that `subId` with code `payload_too_large` and fixed text; the
///    subscription stays open and continues with its next frame where it can. A command's answer
///    becomes `command_result` with `resource_exhausted` / `payload_too_large`. A reply to a
///    request answered by its own frame (`read_page`'s `page`, `vcs_diff`, `vcs_patch`) becomes an
///    `error` frame carrying that `reqId` with code `payload_too_large`, which settles the request.
///    The host logs it.
/// 3. A single unit over the cap (one log line, one item) is refused the same way and never cut.
/// 4. In a multi-part sequence (inbox parts, C5-20), a part over the cap ends that snapshot with the
///    error frame and no later part of it is sent, so "never a skipped part" holds; as C5-20 says
///    for any part a host cannot send, that `acceptParts` subscription then ends (the client
///    subscribes again with a new `subId`).
pub const HOST_FRAME_MAX_BYTES: usize = 8 * 1024 * 1024;
/// Maximum serialized worktree inventory, leaving half a host frame for its envelope.
pub const WORKTREE_INVENTORY_MAX_BYTES: usize = 4 * 1024 * 1024;
/// Terminal grid bounds for `terminal_open`, `subscribe_terminal` and `terminal_resize`
/// (v1 `packages/contracts/src/terminal.ts:164-169` @916b5ccc1b2).
pub const TERMINAL_COLS_MAX: u16 = 1000;
pub const TERMINAL_ROWS_MAX: u16 = 500;
/// `terminal_input.data`: non-empty and at most this many UTF-16 code units, as v1's
/// `Schema.isMaxLength(65_536)` on a JavaScript string (`terminal.ts:230`).
pub const TERMINAL_INPUT_MAX_UTF16: usize = 65_536;
/// `subscribe_workspace.directories`: open folders one Files tab may watch at once (lane P3-F).
/// Each costs one OS watch (inotify, FSEvents path, ReadDirectoryChangesW handle).
pub const WORKSPACE_WATCH_DIRS_MAX: usize = 1024;
/// `workspace_read_file` / `workspace_write_file` / `workspace_asset_url` `relativePath`: at most
/// this many UTF-16 code units (raised from 512 to 4096 to accommodate deep absolute/worktree paths).
pub const WORKSPACE_FILE_PATH_MAX_UTF16: usize = 4096;
/// Most UTF-8 bytes of file text one frame carries (lane P3-F): `workspace_write_file.contents`, a
/// read's returned `contents` and a read range's `length`; also v1's whole-file read cap
/// (`PROJECT_READ_FILE_MAX_BYTES`, WorkspaceFileSystem.ts:70). Worst case on the wire every byte is
/// a control character JSON writes as six bytes (`\u0001`): 6 MiB plus the frame envelope stays
/// under [WS_MAX_CLIENT_MESSAGE_BYTES] (8 MiB), for a write frame and a read answer alike. Larger
/// files are read in pages (`range` / `nextOffset`).
pub const WORKSPACE_FILE_CONTENTS_MAX_BYTES: usize = 1024 * 1024;
/// A file `version` (and `expectedVersion`): opaque, at most this many bytes.
pub const WORKSPACE_FILE_VERSION_MAX_BYTES: usize = 128;
/// `browse_directory` `partialPath` and `cwd`, in UTF-16 units after trimming (v1
/// `FILESYSTEM_PATH_MAX_LENGTH`, filesystem.ts:4 @ 916b5ccc1b2).
pub const BROWSE_PATH_MAX_UTF16: usize = 512;
/// Entries in one `directoryBrowse` answer; past it the host sets `truncated` (GOAT 2; v1 had
/// no bound).
pub const BROWSE_ENTRIES_MAX: usize = 1000;
/// `workspace_git_status` (lane P3-F): most changed paths one answer carries, and most UTF-8 bytes of
/// paths among them (so the answer stays far under one frame). Past either the answer is
/// `truncated`: the tree colours what it got.
pub const WORKSPACE_GIT_STATUS_MAX_ENTRIES: usize = 5000;
pub const WORKSPACE_GIT_STATUS_MAX_PATH_BYTES: usize = 1024 * 1024;
/// `workspace_search_entries` / `workspace_search_contents` (lane P3-F): most bytes of serialized
/// entries or matches one answer carries, half a host frame (as [WORKTREE_INVENTORY_MAX_BYTES]), so
/// 500 long lines of escaped text with many ranges still fit; past it the answer is `truncated`.
pub const WORKSPACE_SEARCH_RESULT_MAX_BYTES: usize = 4 * 1024 * 1024;
/// C5-36 attachment upload (v1 @916b5ccc1b2): an upload URL works this long (assets.ts:110
/// `ATTACHMENT_UPLOAD_URL_TTL_MS`).
pub const ATTACHMENT_UPLOAD_URL_TTL_MS: u64 = 10 * 60_000;
/// An uploaded attachment no input names is removed after this long (v1 attachmentStore.ts:26
/// `PENDING_ATTACHMENT_MAX_AGE_MS`).
pub const PENDING_ATTACHMENT_MAX_AGE_MS: u64 = 24 * 60 * 60 * 1000;
/// Largest image a client may upload (v1 chatAttachment.ts:15 `PROVIDER_SEND_TURN_MAX_IMAGE_BYTES`).
pub const ATTACHMENT_IMAGE_MAX_BYTES: u64 = 10 * 1024 * 1024;
/// Largest file a client may upload (v1 chatAttachment.ts:17 `PROVIDER_SEND_TURN_MAX_FILE_BYTES`).
pub const ATTACHMENT_FILE_MAX_BYTES: u64 = 50 * 1024 * 1024;
/// An attachment name's most UTF-16 units after trimming (v1 assets.ts:117).
pub const ATTACHMENT_NAME_MAX_CHARS: usize = 255;
/// A file attachment's MIME type's most UTF-16 units after trimming (v1 assets.ts:128).
pub const ATTACHMENT_FILE_MIME_TYPE_MAX_CHARS: usize = 100;
/// Most attachments one input carries (v1 chatAttachment.ts:14 `PROVIDER_SEND_TURN_MAX_ATTACHMENTS`).
pub const ATTACHMENTS_PER_INPUT_MAX: usize = 100;
/// Most image bytes one input carries, counting files whose MIME type is a supported image type (v1
/// chatAttachment.ts:16 `PROVIDER_SEND_TURN_MAX_TOTAL_IMAGE_BYTES`, checked at :222).
pub const ATTACHMENT_IMAGE_BYTES_PER_INPUT_MAX: u64 = 80 * 1024 * 1024;
/// UI connection ping interval.
pub const PING_INTERVAL_SECS: u64 = 30;
/// A host linking a peer waits at most this long for the peer stream's first frame, mesh_hello (R-D).
pub const MESH_HELLO_WAIT_SECS: u64 = 10;
/// Agent commands run under `nice -n` this value.
pub const AGENT_NICE: i32 = 10;

/// Memory limit for one thread's engine process group (8 GiB); over it, only that thread stops.
pub const ENGINE_GROUP_MEMORY_LIMIT_BYTES: u64 = 8 * 1024 * 1024 * 1024;
/// How often the host samples engine process-group memory.
pub const ENGINE_MEMORY_SAMPLE_SECS: u64 = 10;
/// Warn when a process group passes this share of [ENGINE_GROUP_MEMORY_LIMIT_BYTES].
pub const ENGINE_MEMORY_WARN_PERCENT: u8 = 80;

/// Owner defaults for worktree cleanup (C5-37).
pub const DEFAULT_WORKTREE_KEEP_RECENT: u32 = 15;
pub const DEFAULT_WORKTREE_AFTER_DAYS: u32 = 7;
pub const DEFAULT_WORKTREE_SNAPSHOT_DAYS: u32 = 30;
/// Hours after which a build tool's debug output in an idle worktree goes. A host does not store this
/// value or the next one when somebody chose exactly it: a new default changes those hosts too.
pub const DEFAULT_WORKTREE_BUILD_OUTPUT_HOURS: u32 = 24;
/// GiB of it idle worktrees may hold before the oldest goes sooner.
pub const DEFAULT_WORKTREE_BUILD_OUTPUT_BUDGET_GIB: u32 = 50;

/// Maximum steps retained, newest kept, in a subagent activity reply.
pub const SUBAGENT_ACTIVITY_MAX_STEPS: usize = 200;
/// Maximum UTF-16 units of redacted step text, including the truncation marker.
pub const SUBAGENT_STEP_TEXT_MAX_UTF16: usize = 4096;
/// Maximum serialized bytes of a subagent activity reply.
pub const SUBAGENT_ACTIVITY_MAX_BYTES: usize = 256 * 1024;

// Memory layer and Pen 2 multi-device memory sync bounds.
pub const MEMORY_L1_FILE_MAX_BYTES: usize = 8 * 1024;
pub const MEMORY_PAGE_MAX_BYTES: usize = 64 * 1024;
pub const MEMORY_EPISODIC_SHARD_MAX_BYTES: usize = 256 * 1024;
pub const MEMORY_HISTORY_MAX_VERSIONS: usize = 20;
pub const MEMORY_HISTORY_MAX_BYTES_PER_FILE: usize = 512 * 1024;
pub const MEMORY_FILES_TARGET_BYTES: u64 = 32 * 1024 * 1024;
pub const MEMORY_FILES_HARD_BYTES: u64 = 64 * 1024 * 1024;
pub const MEMORY_SHRINK_GATE_MIN_BYTES: usize = 4 * 1024;
pub const MEMORY_SHRINK_GATE_MAX_DROP_PERCENT: usize = 50;
pub const MEMORY_INJECT_L1_MAX_LINES: usize = 60;
pub const MEMORY_INJECT_L1_MAX_CHARS: usize = 2_500;
pub const MEMORY_SYNC_JOURNAL_TARGET_BYTES: u64 = 16 * 1024 * 1024;
pub const MEMORY_SYNC_JOURNAL_HARD_BYTES: u64 = 32 * 1024 * 1024;
pub const MEMORY_SYNC_INBOX_MAX_OPS: usize = 4_096;
pub const MEMORY_SYNC_INBOX_MAX_BYTES: u64 = 8 * 1024 * 1024;
pub const MEMORY_SYNC_INBOX_MAX_PER_ORIGIN: usize = 1_024;
pub const MEMORY_SYNC_INBOX_TTL_SECS: u64 = 3_600;
pub const MEMORY_SYNC_PEER_LIVE_WINDOW_SECS: u64 = 14 * 24 * 3_600;
pub const MEMORY_SYNC_GC_BATCH_ROWS: usize = 512;
pub const MEMORY_SYNC_VACUUM_PAGES: u32 = 512;
pub const MEMORY_SYNC_SNAPSHOT_MAX_BYTES: u64 = 64 * 1024 * 1024;
pub const MEMORY_SEARCH_DEFAULT_LIMIT: usize = 20;
pub const MEMORY_SEARCH_MAX_LIMIT: usize = 100;
pub const MEMORY_STATUS_DEBOUNCE_MS: u64 = 500;

// Memory v2 bounds (folder-first L1 slots, per-turn recall, bounded history, Bekko semantic, dreaming).
pub const MEMORY_USER_L1_MAX_CHARS: usize = 2_000;
pub const MEMORY_RULES_L1_MAX_CHARS: usize = 2_500;
pub const MEMORY_BOT_L1_MAX_CHARS: usize = 2_000;

/// Live desktop computer-use preview frame bounds (v1 `PREVIEW_SESSION_FRAME_LIMITS` @ `916b5ccc1b2`).
pub const PREVIEW_FRAME_MIN_WIDTH: u32 = 16;
pub const PREVIEW_FRAME_MAX_WIDTH: u32 = 480;
/// Live browser preview frame width cap (interactive phone/web viewer; byte cap stays 256 KiB).
pub const PREVIEW_FRAME_BROWSER_MAX_WIDTH: u32 = 960;
pub const PREVIEW_FRAME_MIN_INTERVAL_MS: u32 = 500;
/// Live browser preview frame minimum interval (ms) — caps capture at 10 fps while desktop CUA stays >= 500 ms.
pub const PREVIEW_FRAME_BROWSER_MIN_INTERVAL_MS: u32 = 100;
pub const PREVIEW_FRAME_MAX_BYTES: usize = 256 * 1024;
pub const PREVIEW_FRAME_STALE_MS: u32 = 3_000;
pub const MEMORY_RECALL_MAX_HITS: usize = 5;
pub const MEMORY_RECALL_MAX_CHARS: usize = 2_400;
pub const MEMORY_RECALL_DEADLINE_MS: u64 = 120;
pub const MEMORY_HISTORY_GLOBAL_MAX_BYTES: u64 = 16 * 1024 * 1024;
pub const MEMORY_HISTORY_AUTOSAVE_COALESCE_SECS: u64 = 300;
pub const MEMORY_WATCHER_DEBOUNCE_MS: u64 = 750;
/// Bekko unloads this long after its last embedding call, even while engine sessions run
/// (PERF-P0-01: loaded it held 245 MB live on Linux, 600+ MB with ONNX Runtime's arena).
pub const MEMORY_SEMANTIC_IDLE_UNLOAD_SECS: u64 = 180;
pub const MEMORY_DREAM_INTERVAL_SECS: u64 = 24 * 3_600;
pub const MEMORY_DREAM_MIN_SESSIONS: u32 = 5;
pub const MEMORY_DREAM_MAX_ENTRIES_PER_RUN: usize = 200;

/// Maximum UTF-8 byte budget for a single inline or streaming HTML widget fragment
/// (aligned with [TOOL_OUTPUT_BLOB_MAX_BYTES]).
pub const WIDGET_STREAM_MAX_BYTES: usize = 256 * 1024;
/// Maximum JSON byte budget for widget state persistence (`goat/state-write`).
pub const WIDGET_STATE_MAX_BYTES: usize = 16 * 1024;

/// Most threads one mark_read_many marks. A client splits a longer list.
pub const MARK_READ_MANY_MAX: usize = 500;
