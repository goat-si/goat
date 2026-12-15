/**
 * Wire contract between the React Native thread screen and the native thread feed view.
 *
 * The native view owns every row (no React Native views inside the list). React Native sends
 * revisioned row batches; text lanes follow `goat2-client-core` `ChangeBatch` arithmetic
 * (`crates/goat2-client-core/src/changes.rs`): a lane holds `{ base, value }`, where `base` is the
 * stream offset (UTF-16 units) of the first held unit and `base + utf16(value)` is the held end.
 */

export const FEED_ROW_KINDS = [
  "user",
  "assistant",
  "reasoning",
  "tool",
  "diff",
  "plan",
  "approval",
  "subagent",
  "artifact",
  "media",
  "status",
  "separator",
  "botActivity",
  "htmlRender",
  "mcpApp",
] as const;

export type FeedRowKind = (typeof FEED_ROW_KINDS)[number];

/** Kinds drawn by the shared, capped WebView pool; every other kind is a native cell. */
export const WEBVIEW_ROW_KINDS: ReadonlyArray<FeedRowKind> = ["htmlRender", "mcpApp"];

export type TextLaneName = "text" | "output";

/** Lanes a kind may hold. `output` is a tool's command output, independent of its `text` lane. */
export const TEXT_LANES_BY_KIND: Readonly<Record<FeedRowKind, ReadonlyArray<TextLaneName>>> = {
  user: ["text"],
  assistant: ["text"],
  reasoning: ["text"],
  tool: ["output"],
  diff: [],
  plan: [],
  approval: [],
  subagent: [],
  artifact: [],
  media: [],
  status: ["text"],
  separator: [],
  botActivity: [],
  htmlRender: [],
  mcpApp: [],
};

export interface TextLane {
  /** Stream offset, in UTF-16 units, of the first held unit. */
  readonly base: number;
  readonly value: string;
}

export type ApprovalDecision = "accept" | "acceptForSession" | "decline" | "cancel";
export const APPROVAL_DECISIONS: ReadonlyArray<ApprovalDecision> = [
  "accept",
  "acceptForSession",
  "decline",
  "cancel",
];

export type WorkStatus = "running" | "waiting" | "done" | "failed";
export const WORK_STATUSES: ReadonlyArray<WorkStatus> = ["running", "waiting", "done", "failed"];

export type StatusTone = "info" | "warning" | "danger";
export const STATUS_TONES: ReadonlyArray<StatusTone> = ["info", "warning", "danger"];

export type PlanItemState = "pending" | "active" | "done";
export type MediaItemKind = "image" | "video" | "file";

interface RowCommon {
  readonly id: string;
  readonly text?: TextLane;
  readonly output?: TextLane;
}

/** A small button under a message (copy, edit, fork); taps arrive as `onRowAction`. */
export interface MessageAction {
  readonly id: string;
  /** Localized title; also the accessibility label. */
  readonly label: string;
  /** SF Symbol name drawn instead of the title on iOS (Android shows the title). */
  readonly symbol?: string;
}

export interface UserRow extends RowCommon {
  readonly kind: "user";
  /** Queued, sending or guest-pending messages draw dimmed until the host confirms them. */
  readonly pending?: boolean;
  readonly timestamp?: string;
  /** Footer text beside the actions ("Pending", a time, a status). */
  readonly meta?: string;
  readonly actions?: ReadonlyArray<MessageAction>;
}
export interface AssistantRow extends RowCommon {
  readonly kind: "assistant";
  readonly streaming?: boolean;
  readonly model?: string;
  readonly meta?: string;
  readonly actions?: ReadonlyArray<MessageAction>;
}
export interface ReasoningRow extends RowCommon {
  readonly kind: "reasoning";
  readonly collapsed?: boolean;
  readonly label?: string;
}
export interface ToolRow extends RowCommon {
  readonly kind: "tool";
  readonly title: string;
  readonly status: WorkStatus;
  readonly summary?: string;
  readonly collapsed?: boolean;
  /** Set once the host finished the output (`ToolOutputFinished`). */
  readonly finished?: boolean;
}
export interface DiffRow extends RowCommon {
  readonly kind: "diff";
  readonly path: string;
  readonly additions: number;
  readonly deletions: number;
  readonly turnId?: string;
}
export interface PlanRow extends RowCommon {
  readonly kind: "plan";
  readonly title: string;
  readonly items: ReadonlyArray<{ readonly text: string; readonly state: PlanItemState }>;
}
export interface ApprovalRow extends RowCommon {
  readonly kind: "approval";
  readonly requestId: string;
  readonly title: string;
  readonly detail?: string;
  readonly command?: string;
  /** Decisions the request offers, in display order. */
  readonly decisions: ReadonlyArray<ApprovalDecision>;
  /** Localized button titles, one per decision (the native side has no strings of its own). */
  readonly labels: ReadonlyArray<string>;
  readonly resolved?: boolean;
}
export interface SubagentRow extends RowCommon {
  readonly kind: "subagent";
  readonly threadId: string;
  readonly title: string;
  readonly status: WorkStatus;
  readonly detail?: string;
  readonly canSteer?: boolean;
  /** Localized Steer button title; no title, no button. */
  readonly steerLabel?: string;
}
export interface ArtifactRow extends RowCommon {
  readonly kind: "artifact";
  readonly artifactId: string;
  readonly title: string;
  readonly subtitle?: string;
  readonly templateId?: string;
  /** Localized "use template" title; shown only with `templateId`. */
  readonly templateLabel?: string;
}
export interface MediaRow extends RowCommon {
  readonly kind: "media";
  readonly items: ReadonlyArray<{
    readonly id: string;
    readonly kind: MediaItemKind;
    readonly label: string;
  }>;
}
export interface StatusRow extends RowCommon {
  readonly kind: "status";
  readonly tone: StatusTone;
}
export interface SeparatorRow extends RowCommon {
  readonly kind: "separator";
  readonly label: string;
}
export interface BotActivityRow extends RowCommon {
  readonly kind: "botActivity";
  readonly threadId: string;
  readonly title: string;
  readonly status: WorkStatus;
  readonly machine?: string;
  readonly detail?: string;
}
export interface HtmlRenderRow extends RowCommon {
  readonly kind: "htmlRender";
  /** Host-served render URL; the host serves it with its strict `HTML_CSP`. */
  readonly uri: string;
  readonly title: string;
  readonly height: number;
  /** Runs at document start (the existing one-shot bridge secret hand-off). */
  readonly preloadScript?: string;
  /** Injected after each load and on theme change (the existing theme bridge). */
  readonly themeScript?: string;
  /** Localized restore control title shown while the row's WebView is evicted. */
  readonly restoreLabel?: string;
}
export interface McpAppRow extends RowCommon {
  readonly kind: "mcpApp";
  readonly title: string;
  /** The exact minted app URL; navigation is limited to it and https `frameDomains` subframes. */
  readonly appUri: string;
  /** The outer document that hosts the sandboxed app iframe and relays secret-wrapped messages. */
  readonly document: string;
  readonly frameDomains: ReadonlyArray<string>;
  readonly height: number;
  readonly restoreLabel?: string;
}

export type FeedRow =
  | UserRow
  | AssistantRow
  | ReasoningRow
  | ToolRow
  | DiffRow
  | PlanRow
  | ApprovalRow
  | SubagentRow
  | ArtifactRow
  | MediaRow
  | StatusRow
  | SeparatorRow
  | BotActivityRow
  | HtmlRenderRow
  | McpAppRow;

export type RowOp =
  /** `afterId: null` inserts at the top of the window. */
  | { readonly op: "insert"; readonly afterId: string | null; readonly rows: ReadonlyArray<FeedRow> }
  /** `TextAppended`: `offset` must be the held end; append, then drop front units up to `base`. */
  | {
      readonly op: "appendText";
      readonly id: string;
      readonly lane: TextLaneName;
      readonly offset: number;
      readonly text: string;
      readonly base: number;
    }
  /** `TextReplaced`: the lane becomes `{ base, value: text }` (first delta, replace, deep cut). */
  | {
      readonly op: "replaceText";
      readonly id: string;
      readonly lane: TextLaneName;
      readonly base: number;
      readonly text: string;
    }
  /** Replaces the row's fields; lanes absent from `row` keep their held text. Kind may not change. */
  | { readonly op: "updateItem"; readonly row: FeedRow }
  | { readonly op: "remove"; readonly ids: ReadonlyArray<string> }
  | { readonly op: "resetWindow"; readonly rows: ReadonlyArray<FeedRow> };

export interface RowBatch {
  /** The revision this batch applies on top of (0 before the first batch). */
  readonly fromRevision: number;
  readonly revision: number;
  readonly ops: ReadonlyArray<RowOp>;
  readonly hasMore: boolean;
}

export type RowBatchRejection =
  | "revision_gap"
  | "offset_mismatch"
  | "unknown_id"
  | "duplicate_id"
  | "invalid";

/** What changed in the list, for the native list update (ids in a stable, deterministic order). */
export interface RowBatchDiff {
  readonly reset: boolean;
  /** New rows, in their new order. */
  readonly inserted: ReadonlyArray<string>;
  /** Rows gone, in their old order. */
  readonly removed: ReadonlyArray<string>;
  /** Rows whose kind changed (their cell type changes), in new order. */
  readonly reloaded: ReadonlyArray<string>;
  /** Rows whose fields changed (same cell, reconfigured), in new order. */
  readonly updated: ReadonlyArray<string>;
  /** `id:lane` of lanes whose text changed in place, in new order. */
  readonly text: ReadonlyArray<string>;
}

export type RowBatchResult =
  | { readonly accepted: true; readonly revision: number; readonly diff: RowBatchDiff }
  | {
      readonly accepted: false;
      readonly revision: number;
      readonly reason: RowBatchRejection;
      readonly opIndex: number;
    };

/** Events the native feed sends back to React Native. */
export interface FeedEvents {
  readonly onApprovalDecision: {
    readonly rowId: string;
    readonly requestId: string;
    readonly decision: ApprovalDecision;
  };
  readonly onSteer: { readonly rowId: string; readonly threadId: string };
  readonly onOpenThread: { readonly rowId: string; readonly threadId: string };
  readonly onOpenArtifact: { readonly rowId: string; readonly artifactId: string };
  readonly onUseArtifactTemplate: { readonly rowId: string; readonly templateId: string };
  readonly onOpenFileLink: { readonly rowId: string; readonly path: string };
  readonly onOpenLink: { readonly rowId: string; readonly url: string };
  readonly onOpenMedia: { readonly rowId: string; readonly itemId: string };
  readonly onOpenTurnDiff: { readonly rowId: string; readonly turnId: string };
  readonly onCopyCode: { readonly rowId: string; readonly code: string };
  readonly onToggleRow: { readonly rowId: string; readonly collapsed: boolean };
  readonly onWebViewMessage: { readonly rowId: string; readonly data: string };
  /** Sent only when the pin state or the near-bottom state changes, never per frame. */
  readonly onScrollPositionChange: { readonly pinned: boolean; readonly nearBottom: boolean };
  /** First and last rows at least partly visible; sent when scrolling settles or a batch lands, only on change. */
  readonly onVisibleRangeChange: {
    readonly firstRowId?: string | null;
    readonly lastRowId?: string | null;
    readonly revision?: number;
  };
  /** A tap on empty feed space (no row under it). */
  readonly onBackgroundTap: Record<string, never>;
  /** A footer action under a user or assistant message. */
  readonly onRowAction: { readonly rowId: string; readonly actionId: string };
}

export const FEED_EVENT_NAMES = [
  "onApprovalDecision",
  "onSteer",
  "onOpenThread",
  "onOpenArtifact",
  "onUseArtifactTemplate",
  "onOpenFileLink",
  "onOpenLink",
  "onOpenMedia",
  "onOpenTurnDiff",
  "onCopyCode",
  "onToggleRow",
  "onWebViewMessage",
  "onScrollPositionChange",
  "onVisibleRangeChange",
  "onBackgroundTap",
  "onRowAction",
] as const satisfies ReadonlyArray<keyof FeedEvents>;

/** Where `scrollToRow` places the row in the viewport. */
export type RowScrollPosition = "top" | "center" | "bottom";

export type KeyboardDismissMode = "none" | "interactive" | "onDrag";
/** `persistent` while sending; otherwise `whenAtEnd` (the current feed's keyboard lift). */
export type KeyboardLiftMode = "persistent" | "whenAtEnd";
