// Parity-Pair: crates/goat2-client-core/src/composer_subagent/turn_thread_cards.rs
// Parity-Pair: crates/goat2-client-core/src/composer_subagent/feed_thread_titles.rs
// The threads a turn started or messaged, as one card per thread after its answer, and the titles the loaded feed gives
// other threads. The native apps run the same rules in Rust; crates/goat2-client-core/tests/fixtures/cross-thread.json
// holds both to the same answers.
import { parseChildCompletionWakeHeader } from "@goat2/client/child-subagents";
import { shortThreadIdLabel } from "@goat2/client/remote-reports";
import { redactSecretText } from "@goat2/client/secret-text";
import { decodeRemoteMachineThreadId } from "@goat2/client/thread-identity";
import { goatCallTarget } from "@goat2/contracts/agentSurface/callArguments";

import { resolveGoatMcpItemCall, resolveGoatMcpShippedToolId } from "./goatMcpToolPresentationBase.ts";

/** A turn item, as much of it as a thread call or a thread_created item needs. */
export interface TurnThreadItemInput {
  readonly runId: string | null;
  readonly itemId: string;
  readonly itemType: string;
  readonly status?: string | null | undefined;
  readonly toolName?: string | null | undefined;
  readonly input?: unknown;
  /** The output, or the stored outputMeta when the output was left out (outputOmitted). */
  readonly output?: unknown;
  readonly outputOmitted?: boolean | undefined;
  readonly targetThreadId?: string | null | undefined;
  readonly title?: string | null | undefined;
  readonly targetModel?: string | null | undefined;
  readonly targetProviderInstanceId?: string | null | undefined;
  readonly targetMachineName?: string | null | undefined;
  readonly targetMachineNodeId?: string | null | undefined;
  /** thread_created: how it was launched. delegate_task makes it a subagent. */
  readonly launchedVia?: string | null | undefined;
}

export type GoatThreadCallKind = "launch" | "create_many" | "ssh_launch" | "task" | "send";

/** A thread a turn started or messaged, shown as a card at the end of that turn. */
export interface TurnThreadTarget {
  readonly runId: string;
  readonly threadId: string;
  readonly title: string | null;
  readonly via: "launch" | "send";
  readonly callKind: GoatThreadCallKind | null;
  readonly isSubagent: boolean;
  /** The other machine the thread runs on, by the label the call named it by... */
  readonly host: string | null;
  /** ...and by its node id when the result names the peer (a launch or send over Pen 2). */
  readonly nodeId: string | null;
  /** Whether a whole result said where the thread runs. */
  readonly placed: boolean;
  /** Until then, the call whose kept output says it (get_turn_item). */
  readonly sourceItemId: string | null;
  readonly modelLabel: string | null;
  readonly providerLabel: string | null;
  readonly targetBotId: string | null;
  readonly targetBotName: string | null;
  /** The thread is a bot's own chat. A thread a bot only started is not one. */
  readonly targetIsBot: boolean;
  /** The latest message the run sent there, on one line without secrets. */
  readonly messagePreview: string | null;
  /** That message as the call's own input has it, for a card that is opened. */
  readonly sentText: string | null;
}

interface CalledThread {
  readonly threadId: string;
  readonly host: string | null;
  readonly nodeId: string | null;
  readonly title: string | null;
  /** The whole result, for a call that asked for no other machine, says the thread runs on this one. */
  readonly isHere: boolean;
  /** The title the result gives the thread, also for a send. */
  readonly recordedTitle: string | null;
  /** thread.send: the message it delivered. */
  readonly messageId: string | null;
  readonly modelLabel: string | null;
  readonly providerLabel: string | null;
  readonly targetBotId: string | null;
  readonly targetBotName: string | null;
  readonly targetIsBot: boolean;
  readonly messagePreview: string | null;
  readonly sentText: string | null;
}

/** A GOAT tool call that started or messaged other threads, read from its arguments and result. */
export interface GoatThreadCall {
  readonly kind: GoatThreadCallKind;
  readonly threads: readonly CalledThread[];
  /**
   * Whether the result read is the whole result, so host and nodeId say where the threads are. The host keeps a tool's
   * output out of the log (outputOmitted): such a call names no machine for sure until its kept output is read.
   */
  readonly placed: boolean;
}

type JsonObject = Readonly<Record<string, unknown>>;

const KIND_BY_TOOL: Readonly<Record<string, GoatThreadCallKind>> = {
  goat_thread_launch: "launch",
  create_threads: "create_many",
  goat_ssh_thread_launch: "ssh_launch",
  delegate_task: "task",
  goat_thread_start: "task",
  goat_thread_send: "send",
  t3_thread_launch: "launch",
  t3_ssh_thread_launch: "ssh_launch",
  t3_thread_send: "send",
  // The names in the tool catalog, which an engine can record as they are.
  "thread.launch": "launch",
  thread_launch: "launch",
  "thread.create_many": "create_many",
  thread_create_many: "create_many",
  "ssh.thread_launch": "ssh_launch",
  ssh_thread_launch: "ssh_launch",
  "task.create": "task",
  task_create: "task",
  "thread.start": "task",
  thread_start: "task",
  "thread.send": "send",
  thread_send: "send",
};
const GOAT_SERVER = /^(?:mcp__)?(?:goat|goat[-_]?direct)(?:__|[.:/])/;

function kindOf(toolName: string | null | undefined): GoatThreadCallKind | undefined {
  const tool = resolveGoatMcpShippedToolId(toolName) ?? toolName?.trim().toLowerCase().replace(GOAT_SERVER, "");
  return tool !== undefined && Object.hasOwn(KIND_BY_TOOL, tool) ? KIND_BY_TOOL[tool] : undefined;
}

const isRecord = (value: unknown): value is JsonObject => typeof value === "object" && value !== null && !Array.isArray(value);
const record = (value: unknown): JsonObject | undefined => (isRecord(value) ? value : undefined);
const text = (value: unknown): string | null => (typeof value === "string" ? value.trim() || null : null);

function parsed(json: string): unknown {
  try {
    return JSON.parse(json);
  } catch {
    return null;
  }
}

// Tool results arrive as the value itself, an MCP envelope, or JSON text inside one.
function resultValue(output: unknown, depth = 0): unknown {
  if (depth > 4) return null;
  if (typeof output === "string") return resultValue(parsed(output), depth + 1);
  if (!isRecord(output)) return output;
  if (isRecord(output.structuredContent)) return resultValue(output.structuredContent, depth + 1);
  if (output.status === "ok" && "value" in output) return resultValue(output.value, depth + 1);
  if (Array.isArray(output.content)) return resultValue(record(output.content[0])?.text ?? null, depth + 1);
  return output;
}

const modelOf = (source: JsonObject | undefined): string | null =>
  text(source?.model) ?? text(record(source?.modelSelection)?.model) ?? text(record(source?.target)?.model);

function providerOf(source: JsonObject | undefined): string | null {
  const nested = (value: unknown) => text(record(value)?.providerInstanceId) ?? text(record(value)?.instanceId);
  return text(source?.providerInstanceId) ?? nested(source?.modelSelection) ?? nested(source?.target) ?? text(source?.provider);
}

function firstOf<T>(sources: readonly (JsonObject | undefined)[], read: (source: JsonObject | undefined) => T | null): T | null {
  for (const source of sources) {
    const found = read(source);
    if (found !== null) return found;
  }
  return null;
}

const MESSAGE_PREVIEW_CHARS = 160;

/** goat2_contracts::message_preview: the text on one line, at most 160 characters. */
function messagePreviewOf(value: string | null): string | null {
  const line = (value ?? "").split(/[\p{White_Space}\p{Cc}]+/u).filter(Boolean).join(" ");
  if (line === "") return null;
  const chars = Array.from(line);
  if (chars.length <= MESSAGE_PREVIEW_CHARS) return line;
  return chars.slice(0, MESSAGE_PREVIEW_CHARS - 1).join("").replace(/[ \u200d]+$/, "") + "…";
}

function sentTo(thread: JsonObject, result: JsonObject, args: JsonObject) {
  // The stored row says threadKind, botId and botName; the live result says targetKind, targetBotId and targetBotName.
  const field = (row: string, own: string) => text(thread[row]) ?? text(thread[own]) ?? text(result[own]);
  const kind = field("threadKind", "targetKind");
  // A kind that says otherwise wins over a bot id: a bot's workers carry its id too.
  const mayBeBot = kind === null || kind === "bot";
  const targetBotId = mayBeBot ? field("botId", "targetBotId") : null;
  const sentText = text(args.text) ?? text(args.message);
  // The host's preview has every registered secret removed. An older host sends none; then the call's own text stands in.
  const hostPreview = text(thread.messagePreview) ?? text(result.messagePreview);
  return {
    messageId: text(thread.messageId) ?? text(result.messageId),
    targetBotId,
    targetBotName: mayBeBot ? field("botName", "targetBotName") : null,
    targetIsBot: mayBeBot && (kind !== null || targetBotId !== null),
    messagePreview: messagePreviewOf(hostPreview ?? (sentText === null ? null : redactSecretText(sentText))),
    sentText,
  };
}

const NOT_SENT = { messageId: null, targetBotId: null, targetBotName: null, targetIsBot: false, messagePreview: null, sentText: null };

/** The kind and arguments of a call to a tool that starts or messages threads. */
function calledTool(item: TurnThreadItemInput): { readonly kind: GoatThreadCallKind; readonly input: unknown } | null {
  const call = resolveGoatMcpItemCall({ toolName: item.toolName, input: item.input });
  const kind = kindOf(call.toolName);
  if (kind !== undefined) return { kind, input: call.input };
  // A path that the tool list does not show, such as thread.start.
  if (resolveGoatMcpShippedToolId(call.toolName) !== "goat_call") return null;
  const { path, args } = goatCallTarget(item.input);
  const inner = typeof path === "string" ? kindOf(path) : undefined;
  return inner === undefined ? null : { kind: inner, input: args };
}

/** The thread call a turn item made, or null when it is another tool or has no result yet. */
export function readGoatThreadCall(item: TurnThreadItemInput): GoatThreadCall | null {
  if (item.itemType !== "dynamic_tool" || item.status !== "completed") return null;
  const call = calledTool(item);
  if (call === null) return null;
  const { kind } = call;
  const result = resultValue(item.output);
  if (!isRecord(result)) return null;
  const args = record(typeof call.input === "string" ? parsed(call.input) : call.input) ?? {};
  const records = Array.isArray(result.threads) ? result.threads.filter(isRecord) : [result];
  // create_threads names each thread in its arguments. Rows pair up only when none was dropped.
  const asked = Array.isArray(args.threads) && args.threads.length === records.length && args.threads.every(isRecord) ? args.threads : null;
  const threads = records.flatMap((thread, row): CalledThread[] => {
    const started = record(thread.started);
    const nodeId = text(thread.peerNodeId) ?? text(result.peerNodeId);
    // A task's id is its thread's id, except on another machine or when it continues an earlier task.
    const taskIsThread = kind === "task" && nodeId === null && !("continueFrom" in args);
    const threadId =
      text(thread.threadId) ??
      text(record(thread.thread)?.threadId) ??
      text(thread.childThreadId) ??
      text(started?.childThreadId) ??
      (taskIsThread ? text(thread.taskId) : null);
    if (threadId === null) return [];
    const recordedTitle = text(thread.title) ?? text(started?.title);
    const sources = [thread, started, asked?.[row], args];
    const askedHost = text(args.host) ?? text(record(args.target)?.host);
    // A local launch's result names this machine without a node id, so it carries no host.
    const host = kind === "send" || nodeId !== null ? (text(thread.host) ?? text(result.host) ?? askedHost) : null;
    return [
      {
        threadId,
        host,
        nodeId,
        isHere: item.outputOmitted !== true && host === null && nodeId === null && askedHost === null,
        title: kind === "send" ? null : records.length > 1 ? recordedTitle : (text(args.title) ?? recordedTitle),
        recordedTitle,
        modelLabel: firstOf(sources, modelOf),
        providerLabel: firstOf(sources, providerOf),
        ...(kind === "send" ? sentTo(thread, result, args) : NOT_SENT),
      },
    ];
  });
  return threads.length === 0 ? null : { kind, threads, placed: item.outputOmitted !== true };
}

const namesMachine = (target: TurnThreadTarget): boolean => target.host !== null || target.nodeId !== null;

// Two mentions of one thread id are one card unless both name machines and the machines differ. A launch that names no
// machine is the same thread as a launch in this run that names one.
function sameTarget(existing: TurnThreadTarget, next: TurnThreadTarget): boolean {
  if (existing.threadId !== next.threadId) return false;
  if (existing.placed && next.placed) {
    const sameMachine = existing.nodeId === next.nodeId && (existing.nodeId !== null || existing.host === next.host);
    return sameMachine || (existing.via === "launch" && next.via === "launch" && namesMachine(existing) !== namesMachine(next));
  }
  if (!existing.placed && !next.placed) return existing.nodeId === null || next.nodeId === null || existing.nodeId === next.nodeId;
  const placed = existing.placed ? existing : next;
  return placed.via === "launch" || !namesMachine(placed);
}

function mergeTarget(existing: TurnThreadTarget, next: TurnThreadTarget): TurnThreadTarget {
  const placedBy = existing.placed && (!next.placed || namesMachine(existing)) ? existing : next.placed ? next : null;
  // Text and preview belong to one message: the later send that carries either brings both.
  const said = next.messagePreview === null && next.sentText === null ? existing : next;
  return {
    runId: existing.runId,
    threadId: existing.threadId,
    title: existing.title ?? next.title,
    // A launch outranks a send to the same thread, whichever came first.
    via: existing.via === "launch" || next.via === "launch" ? "launch" : "send",
    callKind: existing.callKind ?? next.callKind,
    isSubagent: existing.isSubagent || next.isSubagent,
    // Until a whole result places the thread, whatever machine either mention names is the best label there is.
    host: placedBy === null ? (existing.host ?? next.host) : placedBy.host,
    nodeId: placedBy === null ? (existing.nodeId ?? next.nodeId) : placedBy.nodeId,
    placed: placedBy !== null,
    sourceItemId: placedBy === null ? (existing.sourceItemId ?? next.sourceItemId) : null,
    modelLabel: existing.modelLabel ?? next.modelLabel,
    providerLabel: existing.providerLabel ?? next.providerLabel,
    targetBotId: existing.targetBotId ?? next.targetBotId,
    targetBotName: existing.targetBotName ?? next.targetBotName,
    targetIsBot: existing.targetIsBot || next.targetIsBot,
    messagePreview: said.messagePreview,
    sentText: said.sentText,
  };
}

function createdTarget(runId: string, item: TurnThreadItemInput): TurnThreadTarget[] {
  const threadId = text(item.targetThreadId);
  if (threadId === null) return [];
  const host = text(item.targetMachineName);
  const nodeId = text(item.targetMachineNodeId);
  const { messageId: _messageId, ...notSent } = NOT_SENT;
  return [
    {
      runId, threadId, title: text(item.title), via: "launch", callKind: null, isSubagent: text(item.launchedVia) === "delegate_task",
      host, nodeId, placed: host !== null || nodeId !== null, sourceItemId: null,
      modelLabel: text(item.targetModel), providerLabel: text(item.targetProviderInstanceId), ...notSent,
    },
  ];
}

function calledTargets(runId: string, item: TurnThreadItemInput): TurnThreadTarget[] {
  const call = readGoatThreadCall(item);
  if (call === null) return [];
  return call.threads.map(({ messageId: _messageId, recordedTitle: _recordedTitle, isHere: _isHere, ...thread }) => ({
    ...thread, runId, via: call.kind === "send" ? "send" : "launch", callKind: call.kind, isSubagent: call.kind === "task",
    placed: call.placed, sourceItemId: call.placed ? null : item.itemId,
  }));
}

/** What one loaded feed row says about another thread. */
export interface FeedThreadName {
  readonly threadId: string;
  readonly title: string | null;
  readonly host?: string | null | undefined;
  readonly nodeId?: string | null | undefined;
  /** The title is only what a message calls its sender. A real title goes before it. */
  readonly isSenderLabel?: boolean | undefined;
}

/** One loaded feed row, in feed order. Rows that say nothing about another thread can be left out. */
export type CrossThreadFeedEntry =
  | { readonly type: "item"; readonly value: TurnThreadItemInput }
  /** Text the host or an agent wrote. Never a person's message: a person can paste a report header. */
  | { readonly type: "hostMessage"; readonly value: string }
  /** A row the app already read, such as a subagent, a bot card or the sender of a message. */
  | { readonly type: "name"; readonly value: FeedThreadName };

/** The thread's id on its own machine, and that machine when the id names it. */
function rawThread(threadId: string): { readonly id: string; readonly nodeId: string | null } {
  const trimmed = threadId.trim();
  const separator = trimmed.indexOf("::");
  const id = separator < 0 ? trimmed : trimmed.slice(separator + 2).trim();
  const remote = decodeRemoteMachineThreadId(id);
  return remote === null ? { id, nodeId: null } : { id: remote.threadId, nodeId: remote.nodeId };
}

/**
 * Which machine a row or a card means. Two machines can hold the same thread id, so a title belongs to an id and a place.
 * "here" is the machine this feed's thread runs on; null is unknown.
 */
type Place = "here" | { readonly host: string | null; readonly nodeId: string | null } | null;

function namedPlace(host: string | null | undefined, nodeId: string | null | undefined): Place {
  const named = { host: text(host)?.toLowerCase() ?? null, nodeId: text(nodeId) };
  return named.host === null && named.nodeId === null ? null : named;
}

/** Whether both are one machine, or null when that cannot be told. */
function samePlace(a: Place, b: Place): boolean | null {
  if (a === null || b === null) return null;
  if (a === "here" || b === "here") return a === b;
  if (a.nodeId !== null && b.nodeId !== null) return a.nodeId === b.nodeId;
  return a.host !== null && b.host !== null ? a.host === b.host : null;
}

const placeKey = (place: Place): string => (place === null || place === "here" ? String(place) : JSON.stringify([place.host, place.nodeId]));

interface PositionedName {
  readonly position: number;
  readonly title: string;
}

/** The newest names one place gives a thread. */
interface PlacedNames {
  readonly place: Place;
  title?: PositionedName;
  senderLabel?: PositionedName;
}

const newestOf = (names: readonly (PositionedName | undefined)[]): string | undefined =>
  names.reduce((newest, name) => (name !== undefined && (newest === undefined || name.position >= newest.position) ? name : newest), undefined)?.title;

/** The titles the loaded feed gives other threads, so a missing title never costs a request. */
export class FeedThreadTitleIndex {
  readonly #names = new Map<string, Map<string, PlacedNames>>();

  constructor(entries: readonly CrossThreadFeedEntry[]) {
    for (const [position, entry] of entries.entries()) {
      if (entry.type === "name") {
        const { threadId, title, host, nodeId, isSenderLabel } = entry.value;
        this.#add(position, threadId, title, namedPlace(host, nodeId), isSenderLabel === true);
      } else if (entry.type === "hostMessage") {
        const report = parseChildCompletionWakeHeader(entry.value.trimStart());
        if (report !== null) this.#add(position, report.childThreadId, report.title, null);
      } else if (entry.value.itemType === "thread_created") {
        const { targetThreadId, title, targetMachineName, targetMachineNodeId } = entry.value;
        if (targetThreadId != null) this.#add(position, targetThreadId, title, namedPlace(targetMachineName, targetMachineNodeId));
      } else {
        for (const thread of readGoatThreadCall(entry.value)?.threads ?? []) {
          const place = thread.isHere ? "here" : namedPlace(thread.host, thread.nodeId);
          this.#add(position, thread.threadId, thread.title ?? thread.recordedTitle, place);
        }
      }
    }
  }

  #add(position: number, threadId: string, name: string | null | undefined, named: Place, isSenderLabel = false): void {
    const { id, nodeId } = rawThread(threadId);
    const title = text(name);
    // An id in place of a title is what a row shows when it has none.
    if (id === "" || title === null || title === id || title === shortThreadIdLabel(id)) return;
    const place = named ?? namedPlace(null, nodeId);
    const places = this.#names.get(id) ?? new Map<string, PlacedNames>();
    this.#names.set(id, places);
    const held: PlacedNames = places.get(placeKey(place)) ?? { place };
    places.set(placeKey(place), held);
    held[isSenderLabel ? "senderLabel" : "title"] = { position, title };
  }

  /**
   * The newest title the feed gives the thread. The id can carry its machine (env::id, goat2-remote:node:id). When the
   * feed knows the id from different machines, only the asked machine's own names count, and a question that names no
   * machine has no answer: the titles of two threads never mix.
   */
  titleOf(threadId: string, host: string | null = null, nodeId: string | null = null): string | null {
    return this.titleAt(threadId, namedPlace(host, nodeId));
  }

  titleAt(threadId: string, named: Place): string | null {
    const raw = rawThread(threadId);
    const asked = named ?? namedPlace(null, raw.nodeId);
    const places = [...(this.#names.get(raw.id)?.values() ?? [])];
    const mixed = places.some(
      ({ place }, at) => samePlace(place, asked) === false || places.slice(at + 1).some((next) => samePlace(place, next.place) === false),
    );
    const held = mixed ? places.filter(({ place }) => samePlace(place, asked) === true) : places;
    return newestOf(held.map((names) => names.title)) ?? newestOf(held.map((names) => names.senderLabel)) ?? null;
  }
}

/**
 * The threads each run started or messaged, first mention first and one per thread, with every title the loaded feed can
 * give. A client calls this once for its feed.
 */
export function collectCrossThreadTargets(entries: readonly CrossThreadFeedEntry[]): readonly TurnThreadTarget[] {
  const byRun = new Map<string, TurnThreadTarget[]>();
  for (const entry of entries) {
    if (entry.type !== "item") continue;
    const item = entry.value;
    const runId = text(item.runId);
    if (runId === null) continue;
    for (const next of item.itemType === "thread_created" ? createdTarget(runId, item) : calledTargets(runId, item)) {
      const targets = byRun.get(runId) ?? [];
      const index = targets.findIndex((existing) => sameTarget(existing, next));
      const existing = targets[index];
      if (existing === undefined) targets.push(next);
      else targets[index] = mergeTarget(existing, next);
      byRun.set(runId, targets);
    }
  }
  const targets = [...byRun.values()].flat();
  if (targets.every((target) => target.title !== null)) return targets;
  const titles = new FeedThreadTitleIndex(entries);
  return targets.map((target) =>
    target.title === null
      ? { ...target, title: titles.titleAt(target.threadId, namedPlace(target.host, target.nodeId) ?? (target.placed ? "here" : null)) }
      : target,
  );
}

/** Where a thread runs, as the kept output of the call that reached it says: null when it is not whole or names no such thread. */
export function keptTurnThreadResultPlace(
  threadId: string,
  item: TurnThreadItemInput,
): { readonly threadId: string; readonly host: string | null; readonly nodeId: string | null } | null {
  const call = readGoatThreadCall(item);
  const thread = call?.placed ? call.threads.find((called) => called.threadId === threadId) : undefined;
  return thread === undefined ? null : { threadId, host: thread.host, nodeId: thread.nodeId };
}
