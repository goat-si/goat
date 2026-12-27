// Platform-neutral GOAT 2 wire frame helpers, size limits, host frame registry, and phone_hello decoder of
// Web (apps/web/src/host/wire.ts).
import {
  HOST_FRAME_MAX_BYTES,
  type ClientFrame,
  type HostFrame,
  type LogLine,
} from "@goat2/contracts-rs";
import { utf8ByteLength } from "./utf8.ts";

export type FrameOf<U, T extends string> = Extract<U, { type: T }>;

/** Strict command frame union: every ClientFrame carrying a clientRequestId. */
export type ClientRequestCommandFrame = Extract<ClientFrame, { clientRequestId: string }>;
export type ClientRequestCommandType = ClientRequestCommandFrame["type"];
export type ClientRequestCommandBody<T extends ClientRequestCommandType = ClientRequestCommandType> =
  T extends ClientRequestCommandType
    ? Omit<FrameOf<ClientRequestCommandFrame, T>, "reqId" | "clientRequestId">
    : never;

/** The frames HostClient.command sends: every ClientFrame except subscriptions, streams and reads with their own path. */
export type CommandFrame = Exclude<
  ClientFrame,
  { type: "subscribe_cards" | "subscribe_thread" | "subscribe_terminal" | "subscribe_projects" | "subscribe_project_clones" | "subscribe_host_status" | "subscribe_workspace" | "subscribe_fleet" | "subscribe_phones" | "subscribe_pull_request" | "subscribe_pull_request_refreshes" | "subscribe_memory" | "subscribe_usage" | "subscribe_preview_frames" | "subscribe_board" | "unsubscribe_board" | "query_usage" | "terminal_input" | "terminal_resize" | "unsubscribe" | "read_page" | "history_backfill" | "find_in_thread" | "vcs_commits" | "vcs_diff" | "vcs_patch" | "vcs_diff_file_contents" | "checkpoint_restore" | "checkpoint_redo" | "resync_item" | "pong" | "set_client_presence" | "push_seal_key" }
>;
export type CommandType = CommandFrame["type"];
/** A command without the correlation ids; the client adds reqId and clientRequestId. */
export type CommandBody<T extends CommandType = CommandType> = T extends CommandType
  ? Omit<FrameOf<CommandFrame, T>, "reqId" | "clientRequestId">
  : never;

export type CommandResult = FrameOf<HostFrame, "command_result">;
export type ReadFrame = Extract<
  ClientFrame,
  { type: "read_page" | "history_backfill" | "find_in_thread" | "vcs_commits" | "vcs_diff" | "vcs_patch" | "vcs_diff_file_contents" | "checkpoint_restore" | "checkpoint_redo" }
>;
export type ReadBody<T extends ReadFrame["type"] = ReadFrame["type"]> =
  T extends ReadFrame["type"] ? Omit<FrameOf<ReadFrame, T>, "reqId"> : never;

export type SubscribeFrame = Extract<ClientFrame, { type: `subscribe_${string}` }>;
export type SubscribeBody<T extends SubscribeFrame["type"] = SubscribeFrame["type"]> =
  T extends SubscribeFrame["type"] ? Omit<FrameOf<SubscribeFrame, T>, "subId"> : never;

export type TerminalFrame = FrameOf<
  HostFrame,
  "terminal_output" | "terminal_exited" | "terminal_resized" | "terminal_status" | "terminal_resume" | "error"
>;
export type LogType = LogLine["type"];
export type LineOf<T extends LogType> = Extract<LogLine, { type: T }>;
export type PhoneHello = FrameOf<HostFrame, "phone_hello">;

// The host's one unscoped terminal_error of an input overflow episode, after the terminal id
// (goat2-host terminal/ws.rs INPUT_OVERFLOW). Input it gets later in the episode is dropped quietly.
export const TERMINAL_INPUT_OVERFLOW =
  ": input dropped: the terminal core is not keeping up; type or paste it again";

export const PHONE_WIRE_PROTOCOL_VERSION = 1;
export const PHONE_WIRE_MIN_PROTOCOL_VERSION = 1;
// WS_MAX_CLIENT_MESSAGE_BYTES in crates/goat2-contracts/src/limits.rs is not generated in TS.
export const CLIENT_FRAME_MAX_BYTES = 8 * 1024 * 1024;
// The host emits a ping every 30s (goat2-contracts/src/limits.rs PING_INTERVAL_SECS) and waits
// 3x (90s) before dropping a silent peer; match that 90s ceiling so cellular handovers do
// not tear down healthy Pen sockets.
export const HOST_SILENCE_TIMEOUT_MS = 90_000;

// Every UTF-16 code unit encodes to at most 3 UTF-8 bytes, so data.length * 3 <= maxBytes
// proves the frame fits in O(1) without scanning every character on Hermes.
export const exceedsUtf8ByteLimit = (data: string, maxBytes: number): boolean =>
  data.length * 3 > maxBytes &&
  (data.length > maxBytes || utf8ByteLength(data, maxBytes) > maxBytes);

export const exceedsHostFrameLimit = (data: string): boolean =>
  exceedsUtf8ByteLimit(data, HOST_FRAME_MAX_BYTES);

export const exceedsClientFrameLimit = (data: string): boolean =>
  exceedsUtf8ByteLimit(data, CLIENT_FRAME_MAX_BYTES);

// Recognized host variants; unknown types are counted but never dispatched.
// Every HostFrame variant must be listed: a missing key is a type error (an unlisted frame type is
// counted as unknown and never dispatched). phone_hello is the handshake, handled before dispatch.
const HOST_TYPE_FLAGS: Record<Exclude<HostFrame["type"], "phone_hello">, true> = {
  thread_groups: true,
  agent_cursor: true,
  browser_tab_owner: true,
  browser_tab_owners_caught_up: true,
  appearance_updated: true,
  artifact_updated: true,
  attention: true,
  board_update: true,
  bot_changed: true,
  bot_removed: true,
  bot_work_changed: true,
  proactive_changed: true,
  card_changed: true,
  card_page: true,
  card_removed: true,
  cards_caught_up: true,
  cards_changed: true,
  cards_reset: true,
  close_permission_guide: true,
  command_result: true,
  computer_use_state: true,
  error: true,
  external_jobs: true,
  fleet: true,
  fleet_delta: true,
  fleet_summary: true,
  fleet_usage: true,
  group_rollups: true,
  fleet_usage_delta: true,
  git_action_progress: true,
  history_backfill: true,
  host_status: true,
  inbox: true,
  item_started: true,
  keybindings_updated: true,
  sign_in_changed: true,
  live_view_control_changed: true,
  live_view_remote_changed: true,
  memory_status: true,
  mesh_hello: true,
  thread_find_matches: true,
  notification_dismissed: true,
  phone_alert: true,
  push_seal_key: true,
  page: true,
  phone_pairing: true,
  phone_pairing_ended: true,
  phone_invite_ended: true,
  machine_check_code: true,
  machine_check_ended: true,
  phones: true,
  ping: true,
  client_pong: true,
  preview_frame: true,
  project_clones: true,
  projects: true,
  providers: true,
  pull_request_changed: true,
  pull_request_refreshes: true,
  screen_tab_cancel: true,
  screen_tab_request: true,
  screen_browser_policy: true,
  settings: true,
  show_permission_guide: true,
  storage_cleanup_report: true,
  storage_cleanup_run: true,
  temporary_web_session_alert: true,
  terminal_exited: true,
  terminal_output: true,
  terminal_resized: true,
  terminal_resume: true,
  terminal_status: true,
  text_append: true,
  thread_caught_up: true,
  thread_event: true,
  thread_event_batch: true,
  thread_reset: true,
  thread_usage: true,
  prompt_suggestion: true,
  thread_live_work: true,
  usage: true,
  vcs_branch_changed: true,
  checkpoint_restore: true,
  checkpoint_redo: true,
  vcs_commits: true,
  vcs_diff: true,
  vcs_diff_file_contents: true,
  vcs_patch: true,
  vcs_status_changed: true,
  workspace_changed: true,
  workspace_watching: true,
};
export const HOST_TYPES: ReadonlySet<string> = new Set(Object.keys(HOST_TYPE_FLAGS));

// The host's serde rules, which the JSON Schema only approximates (lane C): machine::valid_id for environmentId,
// machine::clean for label (trimmed of ECMAScript whitespace, then 1..=256 UTF-16 units, no Cc control, no
// U+2028/2029), phone::read_phone_id for phoneId, and MeshHello's reader for hello (minProtocolVersion <=
// protocolVersion, at most MESH_HELLO_MAX_CAPABILITIES capabilities, and hostVersion and each capability refused for
// any control character before trimming). One deliberate difference: the host refuses protocol version 0, the phone
// reads it so acceptPhoneHello can tell the person to update the host (server_too_old). The golden vectors in
// fixtures/golden/phone-hello.json pin the shared rules against the host's own reader.
const MACHINE_ID = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;
const PHONE_ID = /^[a-z2-7]{26}$/;
const PHONE_SCOPE = /^[a-z][a-z0-9:_-]{1,62}[a-z0-9_-]$/;
const MAX_PHONE_SCOPES = 64;
const MESH_HELLO_MAX_CAPABILITIES = 256;
const CONTROL = /[\u0000-\u001f\u007f-\u009f\u2028\u2029]/;
const cleanText = (value: unknown): string | undefined => {
  if (typeof value !== "string") return undefined;
  const text = value.trim();
  return text.length === 0 || text.length > 256 || CONTROL.test(text) ? undefined : text;
};
/** MeshHello text (hostVersion, a capability): no control character anywhere, then cleanText. */
const cleanMeshText = (value: unknown): string | undefined =>
  typeof value === "string" && !CONTROL.test(value) ? cleanText(value) : undefined;
const u32 = (value: unknown): value is number =>
  Number.isInteger(value) && (value as number) >= 0 && (value as number) <= 0xffffffff;
const isValidPhoneScope = (value: unknown): value is string =>
  typeof value === "string" && value.includes(":") && PHONE_SCOPE.test(value);

/**
 * Where the phone registers its native push token for this machine (Pen `/v1/push/devices`). Additive and
 * absent-only on the host; read tolerantly here: a malformed value is dropped and the hello is still accepted.
 * The mobile push registrar validates the URL scheme and account id before using it.
 */
export interface PhoneHelloPush {
  readonly baseUrl: string;
  readonly accountId: string;
  /**
   * The relay entitlement JWT the phone sends as Authorization: Bearer when it registers there (entitlement-enforcing
   * Pen relays refuse push requests without one). A secret: kept in memory only, never logged or stored.
   */
  readonly entitlement?: string;
}
export type DecodedPhoneHello = PhoneHello & { readonly push?: PhoneHelloPush };

const MAX_PUSH_FIELD = 2048;
// A compact JWT; Pen relays accept at most 8192 bytes.
const MAX_PUSH_ENTITLEMENT = 8192;
const PUSH_ENTITLEMENT = /^[A-Za-z0-9_.-]+$/;
function decodePhoneHelloPush(value: unknown): PhoneHelloPush | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return undefined;
  const { baseUrl, accountId, entitlement } = value as Record<string, unknown>;
  if (typeof baseUrl !== "string" || typeof accountId !== "string") return undefined;
  if (
    baseUrl.length === 0 ||
    accountId.length === 0 ||
    baseUrl.length > MAX_PUSH_FIELD ||
    accountId.length > MAX_PUSH_FIELD
  ) {
    return undefined;
  }
  const validEntitlement =
    typeof entitlement === "string" &&
    entitlement.length <= MAX_PUSH_ENTITLEMENT &&
    PUSH_ENTITLEMENT.test(entitlement);
  return { baseUrl, accountId, ...(validEntitlement ? { entitlement } : {}) };
}

export function decodePhoneHello(value: unknown): DecodedPhoneHello | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return undefined;
  const v = value as Record<string, unknown>;
  if (v.type !== "phone_hello") return undefined;
  if (typeof v.environmentId !== "string" || v.environmentId.length > 256 || !MACHINE_ID.test(v.environmentId)) {
    return undefined;
  }
  if (typeof v.phoneId !== "string" || !PHONE_ID.test(v.phoneId)) return undefined;
  const label = cleanText(v.label);
  if (label === undefined) return undefined;
  const h = v.hello;
  if (!h || typeof h !== "object" || Array.isArray(h)) return undefined;
  const hello = h as Record<string, unknown>;
  const hostVersion = cleanMeshText(hello.hostVersion);
  if (
    !u32(hello.protocolVersion) ||
    !u32(hello.minProtocolVersion) ||
    hello.minProtocolVersion > hello.protocolVersion ||
    hostVersion === undefined
  ) {
    return undefined;
  }
  if (!Array.isArray(hello.capabilities) || hello.capabilities.length > MESH_HELLO_MAX_CAPABILITIES) {
    return undefined;
  }
  const capabilities: Array<string> = [];
  for (const entry of hello.capabilities) {
    const capability = cleanMeshText(entry);
    if (capability === undefined) return undefined;
    capabilities.push(capability);
  }
  let trustLevel: "owner" | "temporary_web_session" | undefined;
  if ("trustLevel" in v) {
    if (v.trustLevel !== "owner" && v.trustLevel !== "temporary_web_session") return undefined;
    trustLevel = v.trustLevel;
  }
  let scopes: Array<string> | undefined;
  if ("scopes" in v) {
    if (!Array.isArray(v.scopes) || v.scopes.length > MAX_PHONE_SCOPES) return undefined;
    const seen = new Set<string>();
    const parsed: Array<string> = [];
    for (const entry of v.scopes) {
      if (!isValidPhoneScope(entry) || seen.has(entry)) return undefined;
      seen.add(entry);
      parsed.push(entry);
    }
    scopes = parsed;
  }
  const push = decodePhoneHelloPush(v.push);
  return {
    type: "phone_hello",
    environmentId: v.environmentId,
    label,
    phoneId: v.phoneId,
    hello: {
      protocolVersion: hello.protocolVersion,
      minProtocolVersion: hello.minProtocolVersion,
      capabilities,
      hostVersion,
    },
    ...(trustLevel !== undefined ? { trustLevel } : {}),
    ...(scopes !== undefined ? { scopes } : {}),
    ...(push !== undefined ? { push } : {}),
  };
}
