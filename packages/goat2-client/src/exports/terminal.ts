// Terminal lifecycle, OSC scanning, Needs-you gating and the chat bridge (Part 7 MUX-3).
export {
  createOscScanner,
  MAX_OSC_PAYLOAD,
  MAX_TERMINAL_TITLE_CHARS,
  parseOsc7Uri,
  sanitizeOscTitle,
  stripAnsi,
  type OscScanner,
  type TerminalOscEvent,
} from "../terminalOsc.ts";
export {
  applyOsc7,
  decideRemoteSpawn,
  EMPTY_TERMINAL_CWD,
  homeFromPath,
  isMissingFolderError,
  normalizeOscHost,
  spawnCwdChain,
  splitCwd,
  type RemoteSpawnDecision,
  type SpawnCwdStep,
  type TerminalCwdState,
  type TerminalHostReach,
} from "../terminalCwd.ts";
export {
  acceptsTerminalInput,
  shouldFoldIdleTerminal,
  spawnSpinnerVisible,
  TERMINAL_IDLE_FOLD_MS,
  TERMINAL_SPAWN_SPINNER_DELAY_MS,
  terminalSidebarGroup,
  terminalTitle,
  terminalUxState,
  type TerminalIdleInput,
  type TerminalTitleInput,
  type TerminalUxInput,
  type TerminalUxState,
} from "../terminalLifecycle.ts";
export {
  resolveTerminalToggle,
  type TerminalToggleAction,
  type TerminalToggleContext,
  type TogglePaneRef,
  type ToggleTerminalRef,
} from "../terminalToggle.ts";
export {
  evaluateNeedsYou,
  isWaitingForInputLine,
  NEEDS_YOU_BURST_LIMIT,
  NEEDS_YOU_BURST_MUTE_MS,
  NEEDS_YOU_BURST_WINDOW_MS,
  NEEDS_YOU_COMMAND_MIN_MS,
  NEEDS_YOU_COOLDOWN_MS,
  NEEDS_YOU_DEDUP_MS,
  NEEDS_YOU_INITIAL,
  NEEDS_YOU_QUIET_MS,
  type NeedsYouContext,
  type NeedsYouDecision,
  type NeedsYouDrop,
  type NeedsYouPaneState,
  type NeedsYouReason,
  type NeedsYouSignal,
} from "../terminalNeedsYou.ts";
export {
  bracketedPaste,
  buildTerminalContextChip,
  lastTerminalLines,
  TERMINAL_CHIP_MAX_BYTES,
  TERMINAL_CHIP_MAX_LINES,
  terminalPasteData,
  utf8Length,
  type TerminalChipSource,
  type TerminalContextChip,
  type TerminalPaste,
} from "../terminalChatBridge.ts";
export {
  MAX_PENDING_PREDICTIONS,
  PREDICT_OFF_RTT_MS,
  PREDICT_ON_RTT_MS,
  PREDICTION_MIN_DEADLINE_MS,
  RTT_EWMA_ALPHA,
  TerminalPredictiveEcho,
} from "../terminalPredictiveEcho.ts";
export {
  createStreamingUtf8Decoder,
  decodeTerminalBinaryFrame,
  isTerminalBinaryFrame,
  TERMINAL_SEQ_CAP,
  TERMINAL_WS_BINARY_CAP,
  type BinaryTerminalOutputFrame,
  type StreamingUtf8Decoder,
} from "../terminalBinaryFrame.ts";
export {
  classifyTerminalPaste,
  sanitizeTerminalPaste,
  type PasteHazardKind,
  type PasteHazardReport,
} from "../terminalPasteHazard.ts";
export { terminalPastePreview } from "../terminalPastePreview.ts";
