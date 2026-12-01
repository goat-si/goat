// Wire types for the host WebSocket API. Everything comes from @goat2/contracts-rs (generated from
// crates/goat2-contracts, structure/30_wire.md); this file only narrows the unions for local use.
export type {
  BotFace, BotProfile, CardCursor, ChatAttachment, ClientFrame, CommandError, CommandValue, DecisionOption,
  Fold, NativeAgentSummary, ModelSelection, HostFrame, InputId, InputMode, InputModeKnown, ItemId, LogLine, QueuedInput, RequestId, RequestKind,
  RequestOpened, RequestOutcome, RequestOutcomeKnown, RunOutcome, ThreadCard, ThreadCursor, ThreadId, ThreadStatus, TurnItem,
  ContentStreamKind, ThreadTokenUsageSnapshot, HostSettings, HostPressureLevel, HostPressureSignal, HostPressureReasonLevel, HostPressure, HostPressureReason, HostDiskPressure, HostAdmission, TerminalCursor, TerminalSummary,
  AgentToolListing, BuiltInSkillName, GlobalSkillEntry, GlobalSkillsInventory, McpSecretInput, McpSecretSlot, McpSecretSource, McpServerConfig, McpServerInput,
  WorkspaceEntry, WorkspaceEntryKind, WorkspaceListing,
  DiffFileStat, DiffList, DiffListState, DiffPatch, DiffScope, TurnCheckpoint,
} from "@goat2/contracts-rs";
import type { ClientFrame, HostFrame, LogLine } from "@goat2/contracts-rs";

export type FrameOf<U, T extends string> = Extract<U, { type: T }>;
export type CommandFrame = Exclude<
  ClientFrame,
  { type: "subscribe_cards" | "subscribe_thread" | "subscribe_terminal" | "subscribe_projects" | "subscribe_host_status" | "subscribe_workspace" | "subscribe_fleet" | "subscribe_phones" | "terminal_input" | "terminal_resize" | "unsubscribe" | "read_page" | "vcs_diff" | "vcs_patch" | "resync_item" | "pong" }
>;
export type CommandType = CommandFrame["type"];
/** A command without the correlation ids; the client adds reqId and clientRequestId. */
export type CommandBody<T extends CommandType = CommandType> = T extends CommandType
  ? Omit<FrameOf<CommandFrame, T>, "reqId" | "clientRequestId">
  : never;
export type CommandResult = FrameOf<HostFrame, "command_result">;
export type TerminalFrame = FrameOf<HostFrame, "terminal_output" | "terminal_exited" | "error">;
// The host's one unscoped terminal_error of an input overflow episode, after the terminal id
// (goat2-host terminal/ws.rs INPUT_OVERFLOW). Input it gets later in the episode is dropped quietly.
export const TERMINAL_INPUT_OVERFLOW = ": input dropped: the terminal core is not keeping up; type or paste it again";
export type LogType = LogLine["type"];
export type LineOf<T extends LogType> = Extract<LogLine, { type: T }>;

// C5-37 storage cleanup (lane C contract; P5-W serves it).
export type { StorageCleanupReport, StorageCleanupSettingsPatch } from "@goat2/contracts-rs";
