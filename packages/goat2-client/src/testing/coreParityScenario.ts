// Part 3 closing gate (devlog docs/design/devlog/2026-12-10-p3-close-3-web-mobile-parity-gate.md): the four core
// state and contract transitions every client of the GOAT 2 host must read the same way. One scenario list, run by
// @goat2/client (src/coreParity.test.ts), the web (apps/web/src/v1/seam/goat2/coreParity.test.ts) and the phone
// (apps/mobile/src/lib/coreParity.test.ts). Each surface plugs in its own production fold (the web's shared hostStore
// apply and inbox feed, the phone's goat2 threadProjection and decision projection, each one's live-visual fence
// reader), so a fork on one surface fails all of its cases here instead of shipping.
import type { DecisionItem, HostFrame, LogLine } from "@goat2/contracts-rs";
import type { HostStatusFlagEvent, HostStatusFlags } from "../hostStatusFlags.ts";
import type { InboxFrame, InboxPartial, InboxSnapshotStep } from "../inboxSnapshot.ts";

/** A thread as the person sees it: finished lines by seq (ascending, never twice), live text, live tool output. */
export interface ParityThreadView {
  readonly seqs: ReadonlyArray<number>;
  readonly streaming: Readonly<Record<string, string>>;
  readonly toolOutput: Readonly<Record<string, string>>;
}

export interface CoreParityThread {
  /** Opens the thread's subscription, or after a dropped connection opens it again; frames carry this subId. */
  subscribe(subId: string): void;
  /** Folds one host frame; resync is true when the surface asks the host for the item again (resync_item). */
  apply(frame: HostFrame): { readonly resync: boolean };
  view(): ParityThreadView;
  /**
   * The person sent "c-1" and "c-other" optimistically before subscribe; true once the host accepted this key
   * (input.accepted), which stays known after the accepted line itself is trimmed or reset away.
   */
  confirmed(clientRequestId: string): boolean;
}

/** One open inbox row as the decision list and the needs-you badge count it. */
export interface ParityInboxRow {
  readonly id: string;
  readonly source: string;
  readonly approvalKind: string | null;
  readonly title: string;
  readonly context: string;
  readonly requiredProfile: string;
  /** A durable decision's options; a pending request's buttons are each surface's own. */
  readonly decisionOptions: ReadonlyArray<string>;
}

/** A `live-html` fence's info string after the language, as each surface's renderer reads it. */
export interface ParityLiveVisualMeta {
  readonly mode: "inline" | "wide";
  readonly compact: boolean;
  readonly title: string | null;
}

export interface CoreParitySurface {
  readonly thread: (threadId: string) => CoreParityThread;
  readonly foldInboxSnapshot: (partial: InboxPartial | null, frame: InboxFrame) => InboxSnapshotStep;
  /** The open rows a complete inbox list shows. */
  readonly projectInbox: (items: ReadonlyArray<DecisionItem>) => ReadonlyArray<ParityInboxRow>;
  readonly readHostStatusFlags: (status: object | null | undefined, event: HostStatusFlagEvent) => HostStatusFlags;
  readonly liveVisualMeta: (meta: string) => ParityLiveVisualMeta;
}

export interface CoreParityScenario {
  readonly id: "send-stream-settle" | "needs-you-answer" | "reconnect-resync" | "artifact-live-visual";
  readonly name: string;
  /** Every observation, in order; must equal expected on every surface. */
  readonly run: (surface: CoreParitySurface) => ReadonlyArray<unknown>;
  readonly expected: ReadonlyArray<unknown>;
}

const THREAD = "t-parity";
const at = (seq: number) => new Date(Date.UTC(2026, 11, 10, 0, 0, seq)).toISOString();
const line = (seq: number, body: Record<string, unknown>): LogLine => ({ v: 1, seq, at: at(seq), ...body }) as unknown as LogLine;
const runStarted = (seq: number, runId: string) =>
  line(seq, { type: "run.started", runId, inputIds: ["in-1"], generation: 1, engineRef: null });
const accepted = (seq: number, clientRequestId: string) =>
  line(seq, { type: "input.accepted", inputId: "in-1", from: { kind: "user" }, mode: "followup", text: "Say hello", clientRequestId, startsRun: true });
const completed = (seq: number, runId: string, item: Record<string, unknown>) =>
  line(seq, { type: "item.completed", runId, item: { runId, status: "completed", ...item } });
const runFinished = (seq: number, runId: string) => line(seq, { type: "run.finished", runId, outcome: "completed" });

const event = (subId: string, l: LogLine): HostFrame => ({ type: "thread_event", subId, threadId: THREAD, line: l }) as HostFrame;
const batch = (subId: string, lines: LogLine[]): HostFrame => ({ type: "thread_event_batch", subId, threadId: THREAD, lines }) as HostFrame;
const caughtUp = (subId: string, seq: number): HostFrame =>
  ({ type: "thread_caught_up", subId, threadId: THREAD, cursor: { epoch: "ep-1", seq } }) as unknown as HostFrame;
const reset = (subId: string): HostFrame => ({ type: "thread_reset", subId, threadId: THREAD, reason: "too_far_behind", epoch: "ep-2" }) as HostFrame;
const text = (subId: string, itemId: string, offset: number, chunk: string, streamKind = "assistant_text"): HostFrame =>
  ({ type: "text_append", subId, threadId: THREAD, runId: "r-1", itemId, streamKind, offset, text: chunk }) as unknown as HostFrame;

function observe(thread: CoreParityThread, frame: HostFrame) {
  const { resync } = thread.apply(frame);
  return { resync, ...thread.view() };
}

const sendStreamSettle: CoreParityScenario = {
  id: "send-stream-settle",
  name: "a send is confirmed by its key, its reply streams without repeats and settles when the turn ends",
  run(surface) {
    const thread = surface.thread(THREAD);
    thread.subscribe("s-1");
    const out: unknown[] = [];
    out.push({ confirmedBeforeAccept: thread.confirmed("c-1") });
    out.push(observe(thread, event("s-1", accepted(1, "c-1"))));
    out.push({ confirmed: thread.confirmed("c-1"), unknownKey: thread.confirmed("c-other") });
    out.push(observe(thread, event("s-1", runStarted(2, "r-1"))));
    out.push(observe(thread, text("s-1", "m-1", 0, "Hel")));
    out.push(observe(thread, text("s-1", "m-1", 3, "lo")));
    // A replayed first chunk never shortens or repeats the held text.
    out.push(observe(thread, text("s-1", "m-1", 0, "Hel")));
    // A chunk past the held end is a gap: ask the host again, keep what is shown.
    out.push(observe(thread, text("s-1", "m-1", 9, "!")));
    out.push(observe(thread, text("s-1", "cmd-1", 0, "ok\n", "command_output")));
    out.push(observe(thread, event("s-1", completed(3, "r-1", { id: "m-1", type: "assistant_message", text: "Hello" }))));
    // A late chunk of the finished reply does not bring the live row back.
    out.push(observe(thread, text("s-1", "m-1", 5, " again")));
    out.push(observe(thread, event("s-1", runFinished(4, "r-1"))));
    return out;
  },
  expected: [
    { confirmedBeforeAccept: false },
    { resync: false, seqs: [1], streaming: {}, toolOutput: {} },
    { confirmed: true, unknownKey: false },
    { resync: false, seqs: [1, 2], streaming: {}, toolOutput: {} },
    { resync: false, seqs: [1, 2], streaming: { "m-1": "Hel" }, toolOutput: {} },
    { resync: false, seqs: [1, 2], streaming: { "m-1": "Hello" }, toolOutput: {} },
    { resync: false, seqs: [1, 2], streaming: { "m-1": "Hello" }, toolOutput: {} },
    { resync: true, seqs: [1, 2], streaming: { "m-1": "Hello" }, toolOutput: {} },
    { resync: false, seqs: [1, 2], streaming: { "m-1": "Hello" }, toolOutput: { "cmd-1": "ok\n" } },
    { resync: false, seqs: [1, 2, 3], streaming: {}, toolOutput: { "cmd-1": "ok\n" } },
    { resync: false, seqs: [1, 2, 3], streaming: {}, toolOutput: { "cmd-1": "ok\n" } },
    { resync: false, seqs: [1, 2, 3, 4], streaming: {}, toolOutput: { "cmd-1": "ok\n" } },
  ],
};

const decision = (id: string, body: Partial<DecisionItem>): DecisionItem => ({
  id,
  source: "decision",
  counted: true,
  from: { threadId: THREAD, threadTitle: "Parity thread" },
  title: "Pick a plan",
  context: "Two ways forward",
  options: [],
  recommended: null,
  expiresAt: null,
  status: "open",
  answer: null,
  answeredBy: null,
  createdAt: at(1),
  updatedAt: at(1),
  humanRequired: true,
  ...body,
}) as DecisionItem;

const approval = (id: string, requestId: string, kind: string, status: DecisionItem["status"] = "open") =>
  decision(id, {
    source: "pending_request",
    kind: "approval",
    title: "  Approve " + kind + "  ",
    context: "",
    status,
    pending: { threadId: THREAD, requestId, questions: [], approval: { kind, prompt: "Run it?" } },
  } as Partial<DecisionItem>);

const plan = (status: DecisionItem["status"], answer: string | null) =>
  decision("d-plan", {
    options: [
      { id: "fast", label: "Fast", consequence: "Ships today" },
      { id: "safe", label: "Safe", consequence: "Ships Friday" },
    ],
    recommended: "safe",
    humanRequired: false,
    status,
    answer,
    answeredBy: answer === null ? null : "person",
    updatedAt: at(answer === null ? 1 : 9),
  } as Partial<DecisionItem>);

const usageLimit = decision("u-1", { kind: "usage_limit", source: "pending_request", title: "Usage limit" } as Partial<DecisionItem>);

const inbox = (items: DecisionItem[], part?: { snapshotId: string; index: number; last: boolean }): InboxFrame =>
  ({ type: "inbox", subId: "inbox-1", items, ...(part ? { part } : {}) }) as unknown as InboxFrame;

const needsYouAnswer: CoreParityScenario = {
  id: "needs-you-answer",
  name: "a request opens, counts on the badge, and clears once answered",
  run(surface) {
    let partial: InboxPartial | null = null;
    const out: unknown[] = [];
    const step = (frame: InboxFrame) => {
      const next = surface.foldInboxSnapshot(partial, frame);
      if (next.kind === "partial") {
        partial = next.partial;
        out.push({ step: "partial", held: next.partial.items.length });
        return;
      }
      partial = null;
      if (next.kind === "resync") {
        out.push({ step: "resync" });
        return;
      }
      const rows = surface.projectInbox(next.items);
      out.push({ step: "complete", badge: rows.length, rows });
    };
    step(inbox([]));
    // A split snapshot: nothing shows until its last part, and the usage limit never shows as a request.
    step(inbox([approval("p-cmd", "req-1", "command"), usageLimit], { snapshotId: "snap-1", index: 0, last: false }));
    step(inbox([approval("p-net", "req-2", "network"), plan("open", null)], { snapshotId: "snap-1", index: 1, last: true }));
    // The person answered the plan and the command; the host sends the list again.
    step(inbox([approval("p-cmd", "req-1", "command", "answered"), approval("p-net", "req-2", "network"), plan("answered", "safe")]));
    // A part out of order cannot be trusted: subscribe again.
    step(inbox([approval("p-net", "req-2", "network")], { snapshotId: "snap-2", index: 1, last: true }));
    step(inbox([approval("p-net", "req-2", "network", "answered")]));
    return out;
  },
  expected: [
    { step: "complete", badge: 0, rows: [] },
    { step: "partial", held: 2 },
    {
      step: "complete",
      badge: 3,
      rows: [
        { id: "p-cmd", source: "pending_request", approvalKind: "command", title: "Approve command", context: "", requiredProfile: "person", decisionOptions: [] },
        { id: "p-net", source: "pending_request", approvalKind: "permission", title: "Approve network", context: "", requiredProfile: "person", decisionOptions: [] },
        { id: "d-plan", source: "decision", approvalKind: null, title: "Pick a plan", context: "Two ways forward", requiredProfile: "agent", decisionOptions: ["fast", "safe"] },
      ],
    },
    {
      step: "complete",
      badge: 1,
      rows: [
        { id: "p-net", source: "pending_request", approvalKind: "permission", title: "Approve network", context: "", requiredProfile: "person", decisionOptions: [] },
      ],
    },
    { step: "resync" },
    { step: "complete", badge: 0, rows: [] },
  ],
};

const reconnectResync: CoreParityScenario = {
  id: "reconnect-resync",
  name: "a dropped connection resumes from the replay without repeating a line or a character",
  run(surface) {
    const thread = surface.thread(THREAD);
    const out: unknown[] = [];
    thread.subscribe("s-1");
    thread.apply(batch("s-1", [accepted(1, "c-1"), runStarted(2, "r-1")]));
    thread.apply(caughtUp("s-1", 2));
    out.push(observe(thread, text("s-1", "m-1", 0, "Hello wor")));
    // The socket drops; the client subscribes again from its cursor and the host replays from an older point.
    thread.subscribe("s-2");
    out.push(observe(thread, batch("s-2", [accepted(1, "c-1"), runStarted(2, "r-1"), completed(3, "r-1", { id: "x-1", type: "reasoning", text: "Thinking" })])));
    out.push(observe(thread, text("s-2", "m-1", 0, "Hello world")));
    out.push(observe(thread, text("s-2", "m-1", 11, "!")));
    out.push(observe(thread, caughtUp("s-2", 3)));
    // The same line live after its replay.
    out.push(observe(thread, event("s-2", completed(3, "r-1", { id: "x-1", type: "reasoning", text: "Thinking" }))));
    // Too far behind: the host resets the thread and replays from a checkpoint.
    out.push(observe(thread, reset("s-2")));
    out.push(observe(thread, batch("s-2", [runStarted(2, "r-1"), completed(3, "r-1", { id: "x-1", type: "reasoning", text: "Thinking" })])));
    out.push(observe(thread, text("s-2", "m-1", 0, "Hello world!")));
    out.push({ confirmedAfterReplay: thread.confirmed("c-1") });
    return out;
  },
  expected: [
    { resync: false, seqs: [1, 2], streaming: { "m-1": "Hello wor" }, toolOutput: {} },
    { resync: false, seqs: [1, 2, 3], streaming: { "m-1": "Hello wor" }, toolOutput: {} },
    { resync: false, seqs: [1, 2, 3], streaming: { "m-1": "Hello world" }, toolOutput: {} },
    { resync: false, seqs: [1, 2, 3], streaming: { "m-1": "Hello world!" }, toolOutput: {} },
    { resync: false, seqs: [1, 2, 3], streaming: { "m-1": "Hello world!" }, toolOutput: {} },
    { resync: false, seqs: [1, 2, 3], streaming: { "m-1": "Hello world!" }, toolOutput: {} },
    { resync: false, seqs: [], streaming: {}, toolOutput: {} },
    { resync: false, seqs: [2, 3], streaming: {}, toolOutput: {} },
    { resync: false, seqs: [2, 3], streaming: { "m-1": "Hello world!" }, toolOutput: {} },
    { confirmedAfterReplay: true },
  ],
};

/** Fence info strings after `live-html`, as agents write them. */
export const LIVE_VISUAL_META_CASES: ReadonlyArray<readonly [string, ParityLiveVisualMeta]> = [
  ["", { mode: "inline", compact: false, title: null }],
  ["wide", { mode: "wide", compact: false, title: null }],
  ["mode=wide density=compact", { mode: "wide", compact: true, title: null }],
  ["widescreen compactness", { mode: "inline", compact: false, title: null }],
  ['compact title="Sales by region"', { mode: "inline", compact: true, title: "Sales by region" }],
  ["title='Q4 plan' WIDE", { mode: "wide", compact: false, title: "Q4 plan" }],
  ["title=Report", { mode: "inline", compact: false, title: "Report" }],
  ['title="  Padded  "', { mode: "inline", compact: false, title: "Padded" }],
  ['title="   "', { mode: "inline", compact: false, title: null }],
];

const remoteStatus = { type: "host_status", remoteArtifacts: true, remoteMemory: "yes" };

const artifactLiveVisual: CoreParityScenario = {
  id: "artifact-live-visual",
  name: "artifact capabilities and live visual fences read the same on every surface",
  run(surface) {
    const flags = (status: object | null, event: HostStatusFlagEvent) => {
      const read = surface.readHostStatusFlags(status, event);
      return { event, remoteArtifacts: read.remoteArtifacts, remoteMemory: read.remoteMemory, caps: read.remoteCaps?.remoteArtifacts ?? null };
    };
    return [
      flags(null, "reset"),
      flags(remoteStatus, "status"),
      flags({ type: "host_status" }, "status"),
      flags(remoteStatus, "error"),
      ...LIVE_VISUAL_META_CASES.map(([meta]) => ({ meta, read: surface.liveVisualMeta(meta) })),
    ];
  },
  expected: [
    { event: "reset", remoteArtifacts: false, remoteMemory: false, caps: null },
    { event: "status", remoteArtifacts: true, remoteMemory: false, caps: true },
    { event: "status", remoteArtifacts: false, remoteMemory: false, caps: false },
    { event: "error", remoteArtifacts: false, remoteMemory: false, caps: null },
    ...LIVE_VISUAL_META_CASES.map(([meta, read]) => ({ meta, read })),
  ],
};

export const CORE_PARITY_SCENARIOS: ReadonlyArray<CoreParityScenario> = [
  sendStreamSettle,
  needsYouAnswer,
  reconnectResync,
  artifactLiveVisual,
];

/** A view's live tool output as plain text by item id (each surface keeps its own record shape). */
export function parityToolOutputText(
  output: Readonly<Record<string, { readonly text: string }>> | undefined,
): Record<string, string> {
  const texts: Record<string, string> = {};
  for (const [itemId, value] of Object.entries(output ?? {})) texts[itemId] = value.text;
  return texts;
}

/** The fields of a projected decision (the v1 DecisionItem shape both the web feed and the phone produce) a row shows. */
export interface ParityProjectedDecision {
  readonly id: string;
  readonly source: string;
  readonly title: string;
  readonly context: string;
  readonly requiredProfile: string;
  readonly options: ReadonlyArray<{ readonly id: string }>;
  readonly pending?: { readonly approval?: { readonly kind: string } | undefined } | undefined;
}

export function parityInboxRow(item: ParityProjectedDecision): ParityInboxRow {
  return {
    id: item.id,
    source: item.source,
    approvalKind: item.pending?.approval?.kind ?? null,
    title: item.title,
    context: item.context,
    requiredProfile: item.requiredProfile,
    decisionOptions: item.source === "decision" ? item.options.map((option) => option.id) : [],
  };
}
