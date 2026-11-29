// Wire types for the host WebSocket API. Everything comes from @goat2/contracts-rs (generated from
// crates/goat2-contracts, structure/30_wire.md); this file only narrows the unions for local use.
export type {
  BotFace, BotProfile, CardCursor, ChatAttachment, ClientFrame, CommandError, CommandValue, DecisionOption,
  Fold, ModelSelection, HostFrame, InputId, InputMode, InputModeKnown, ItemId, LogLine, QueuedInput, RequestId, RequestKind,
  RequestOpened, RequestOutcome, RequestOutcomeKnown, RunOutcome, ThreadCard, ThreadCursor, ThreadId, ThreadStatus, TurnItem,
  ContentStreamKind, ThreadTokenUsageSnapshot, HostSettings, HostPressureLevel, HostPressureSignal, HostPressureReasonLevel, HostPressure, HostPressureReason, HostDiskPressure, HostAdmission, TerminalCursor, TerminalSummary,
} from "@goat2/contracts-rs";
import type { ClientFrame, HostFrame, LogLine } from "@goat2/contracts-rs";

export type FrameOf<U, T extends string> = Extract<U, { type: T }>;
export type CommandFrame = Exclude<
  ClientFrame,
  { type: "subscribe_cards" | "subscribe_thread" | "subscribe_terminal" | "subscribe_projects" | "subscribe_host_status" | "terminal_input" | "terminal_resize" | "unsubscribe" | "read_page" | "resync_item" | "pong" }
>;
export type CommandType = CommandFrame["type"];
/** A command without the correlation ids; the client adds reqId and clientRequestId. */
export type CommandBody<T extends CommandType = CommandType> = T extends CommandType
  ? Omit<FrameOf<CommandFrame, T>, "reqId" | "clientRequestId">
  : never;
export type CommandResult = FrameOf<HostFrame, "command_result">;
export type TerminalFrame = FrameOf<HostFrame, "terminal_output" | "terminal_exited" | "error">;
// The host identifies a stopped input queue in the unscoped terminal_error message.
export const TERMINAL_INPUT_OVERFLOW = ": input stopped: the terminal core is not keeping up; open the terminal view again";
export const TERMINAL_INPUT_STOPPED = ": input stopped after an overflow; open the terminal view again";
export type LogType = LogLine["type"];
export type LineOf<T extends LogType> = Extract<LogLine, { type: T }>;
