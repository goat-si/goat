// Parity-Pair: crates/goat2-client-core/src/composer_subagent/turn_thread_cards.rs
// Parity-Pair: crates/goat2-client-core/src/composer_subagent/feed_thread_titles.rs
// The threads a turn started or messaged, as one card per thread after its answer, and the titles the loaded feed gives
// other threads. The native apps run the same rules in Rust; crates/goat2-client-core/tests/fixtures/cross-thread.json
// holds both to the same answers. Part of the first screen, so it keeps only what the web shows.
import { parseChildCompletionWakeHeader } from "@goat2/client/child-subagents";
import { shortThreadIdLabel } from "@goat2/client/remote-reports";
import { decodeRemoteMachineThreadId } from "@goat2/client/thread-identity";

type Text = string | null | undefined;

/** A turn item, as much of it as a thread call or a thread_created item needs. */
export interface TurnThreadItemInput {
  readonly runId: string | null;
  readonly itemId: string;
  readonly itemType: string;
  readonly status?: Text;
  readonly toolName?: Text;
  readonly input?: unknown;
  /** The output, or the stored outputMeta when the output was left out (outputOmitted). */
  readonly output?: unknown;
  readonly outputOmitted?: boolean | undefined;
  readonly targetThreadId?: Text;
  readonly title?: Text;
  readonly targetMachineName?: Text;
  readonly targetMachineNodeId?: Text;
}

/** What a thread.send said and to which bot; all null for a launch. */
interface Sent {
  /** The bot whose own chat it reached. A thread a bot only started is not one. */
  readonly targetBotId: string | null;
  readonly targetBotName: string | null;
  readonly targetIsBot: boolean;
  /** The host's one-line preview, with secrets taken out. An older host sends none. */
  readonly messagePreview: string | null;
  /** The message as the call's own input has it. */
  readonly sentText: string | null;
}

/** A thread a turn started or messaged, shown as a card at the end of that turn. */
export interface TurnThreadTarget extends Sent {
  readonly runId: string;
  readonly threadId: string;
  readonly title: string | null;
  readonly via: "launch" | "send";
  /** The other machine the thread runs on, by the label the call named it by... */
  readonly host: string | null;
  /** ...and by its node id when the result names the peer (a launch or send over Pen 2). */
  readonly nodeId: string | null;
  /** Whether a whole result said where the thread runs. */
  readonly placed: boolean;
  /** Until then, the call whose kept output says it (get_turn_item). */
  readonly sourceItemId: string | null;
}

interface CalledThread {
  readonly threadId: string;
  readonly host: string | null;
  readonly nodeId: string | null;
  /** The whole result, for a call that asked for no other machine, says the thread runs on this one. */
  readonly isHere: boolean;
  readonly title: string | null;
  /** The title the result gives the thread, also for a send. */
  readonly recordedTitle: string | null;
  /** thread.send: the message it delivered. */
  readonly messageId: string | null;
  readonly sent: Sent;
}

type CallKind = "launch" | "task" | "send";

/** A GOAT tool call that started or messaged other threads, read from its arguments and result. */
export interface GoatThreadCall {
  readonly kind: CallKind;
  readonly threads: readonly CalledThread[];
  /**
   * Whether the result read is the whole result, so host and nodeId say where the threads are. The host keeps a tool's
   * output out of the log (outputOmitted): such a call names no machine for sure until its kept output is read.
   */
  readonly placed: boolean;
}

type JsonObject = Readonly<Record<string, unknown>>;

const THREAD_TOOLS = new Map<string, CallKind | "call">([
  ["thread_launch", "launch"],
  ["create_threads", "launch"],
  ["thread_create_many", "launch"],
  ["ssh_thread_launch", "launch"],
  ["delegate_task", "task"],
  ["task_create", "task"],
  ["thread_start", "task"],
  ["thread_send", "send"],
  ["call", "call"],
]);
/** One leading GOAT server, as engines join it to a tool: goat.x, mcp__goat__x, goat_x. */
const SERVER = /^(?:mcp__|mcp_|mcp-)?(?:goat[-_]?direct|goat|t3[-_]?code|t3)(?:__| · |[-_:/ ])/;

function threadTool(toolName: Text): CallKind | "call" | undefined {
  const written = (toolName ?? "").trim().toLowerCase().replaceAll(".", "_").replace(/^run /, "");
  for (let name = written, last = ""; name !== last; name = name.replace(SERVER, "")) {
    const tool = THREAD_TOOLS.get(name);
    if (tool !== undefined) return tool;
    last = name;
  }
  // OpenCode 2 names a server goat-<thread id> and joins it to the tool with "_". Ids can hold "_" too.
  if (!/^(?:mcp__)?(?:goat|t3-code)-/.test(written)) return undefined;
  const known = [...THREAD_TOOLS.keys()].filter((tool) => written.endsWith("_" + tool)).sort((a, b) => b.length - a.length);
  return THREAD_TOOLS.get(known[0] ?? "");
}

const isRecord = (value: unknown): value is JsonObject => typeof value === "object" && value !== null && !Array.isArray(value);
const text = (value: unknown): string | null => (typeof value === "string" ? value.trim() || null : null);

function parsed(value: unknown): unknown {
  if (typeof value !== "string") return value;
  try {
    return JSON.parse(value);
  } catch {
    return null;
  }
}

/** An object, or the JSON text of one, as some engines record a call's arguments. */
function record(value: unknown): JsonObject {
  const read = parsed(value);
  return isRecord(read) ? read : {};
}

const child = (value: unknown): JsonObject => (isRecord(value) ? value : {});

// Tool results arrive as the value itself, an MCP envelope, or JSON text inside one.
function resultValue(output: unknown, depth = 0): unknown {
  if (depth > 4) return null;
  if (typeof output === "string") return resultValue(parsed(output), depth + 1);
  if (!isRecord(output)) return output;
  if (isRecord(output.structuredContent)) return resultValue(output.structuredContent, depth + 1);
  if (output.status === "ok" && "value" in output) return resultValue(output.value, depth + 1);
  if (Array.isArray(output.content)) return resultValue(child(output.content[0]).text ?? null, depth + 1);
  return output;
}

const NOTHING_SENT: Sent = { targetBotId: null, targetBotName: null, targetIsBot: false, messagePreview: null, sentText: null };

function sentTo(thread: JsonObject, result: JsonObject, args: JsonObject): Sent {
  // The stored row says threadKind, botId and botName; the live result says targetKind, targetBotId and targetBotName.
  const field = (row: string, own: string) => text(thread[row]) ?? text(thread[own]) ?? text(result[own]);
  const kind = field("threadKind", "targetKind");
  const said = {
    messagePreview: text(thread.messagePreview) ?? text(result.messagePreview),
    sentText: text(args.text) ?? text(args.message),
  };
  // A kind that says otherwise wins over a bot id: a bot's workers carry its id too.
  if (kind !== null && kind !== "bot") return { ...NOTHING_SENT, ...said };
  const targetBotId = field("botId", "targetBotId");
  return { targetBotId, targetBotName: field("botName", "targetBotName"), targetIsBot: kind !== null || targetBotId !== null, ...said };
}

/** The tool a call ran and its arguments. goat_call names both in its own. */
function calledTool(item: TurnThreadItemInput): readonly [CallKind | "call" | undefined, JsonObject] {
  const input = record(item.input);
  const tool = threadTool(item.toolName);
  if (tool !== "call") return [tool, input];
  const path = text(input.path) ?? text(input.name) ?? text(input.tool) ?? (text(input.resource) ?? "") + "." + (text(input.verb) ?? "");
  return [threadTool(path), record(input.args ?? input.arguments ?? input.input)];
}

/** The thread call a turn item made, or null when it is another tool or has no result yet. */
export function readGoatThreadCall(item: TurnThreadItemInput): GoatThreadCall | null {
  if (item.itemType !== "dynamic_tool" || item.status !== "completed") return null;
  const [kind, args] = calledTool(item);
  if (kind === undefined || kind === "call") return null;
  const result = resultValue(item.output);
  if (!isRecord(result)) return null;
  const placed = item.outputOmitted !== true;
  const rows = Array.isArray(result.threads) ? result.threads.filter(isRecord) : [result];
  const askedHost = text(args.host) ?? text(child(args.target).host);
  const threads = rows.flatMap((thread): CalledThread[] => {
    const started = child(thread.started);
    const nodeId = text(thread.peerNodeId) ?? text(result.peerNodeId);
    const threadId =
      text(thread.threadId) ??
      text(child(thread.thread).threadId) ??
      text(thread.childThreadId) ??
      text(started.childThreadId) ??
      // A task's id is its thread's id, except on another machine or when it continues an earlier task.
      (kind === "task" && nodeId === null && !("continueFrom" in args) ? text(thread.taskId) : null);
    if (threadId === null) return [];
    const recordedTitle = text(thread.title) ?? text(started.title);
    // A local launch's result names this machine without a node id, so it carries no host.
    const host = kind === "send" || nodeId !== null ? (text(thread.host) ?? text(result.host) ?? askedHost) : null;
    return [
      {
        threadId, host, nodeId, recordedTitle,
        isHere: placed && host === null && nodeId === null && askedHost === null,
        title: kind === "send" ? null : rows.length > 1 ? recordedTitle : (text(args.title) ?? recordedTitle),
        messageId: text(thread.messageId) ?? text(result.messageId),
        sent: kind === "send" ? sentTo(thread, result, args) : NOTHING_SENT,
      },
    ];
  });
  return threads.length === 0 ? null : { kind, threads, placed };
}

const namesMachine = (target: TurnThreadTarget): boolean => target.host !== null || target.nodeId !== null;

/** One card per machine and thread in a run: the collector keeps these keys unique, so a list can use them as they are. */
export const turnThreadTargetKey = ({ threadId, host, nodeId }: Pick<TurnThreadTarget, "threadId" | "host" | "nodeId">): string =>
  JSON.stringify([nodeId ?? host ?? "", threadId]);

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
    ...existing,
    title: existing.title ?? next.title,
    // A launch outranks a send to the same thread, whichever came first.
    via: existing.via === "launch" ? "launch" : next.via,
    // Until a whole result places the thread, whatever machine either mention names is the best label there is.
    host: placedBy === null ? (existing.host ?? next.host) : placedBy.host,
    nodeId: placedBy === null ? (existing.nodeId ?? next.nodeId) : placedBy.nodeId,
    placed: placedBy !== null,
    sourceItemId: placedBy === null ? (existing.sourceItemId ?? next.sourceItemId) : null,
    targetBotId: existing.targetBotId ?? next.targetBotId,
    targetBotName: existing.targetBotName ?? next.targetBotName,
    targetIsBot: existing.targetIsBot || next.targetIsBot,
    messagePreview: said.messagePreview,
    sentText: said.sentText,
  };
}

function targetsOf(runId: string, item: TurnThreadItemInput): TurnThreadTarget[] {
  if (item.itemType !== "thread_created") {
    const call = readGoatThreadCall(item);
    return (call?.threads ?? []).map(({ threadId, title, host, nodeId, sent }) => ({
      ...sent, runId, threadId, title, host, nodeId, via: call?.kind === "send" ? "send" : "launch",
      placed: call?.placed === true, sourceItemId: call?.placed ? null : item.itemId,
    }));
  }
  const threadId = text(item.targetThreadId);
  const host = text(item.targetMachineName);
  const nodeId = text(item.targetMachineNodeId);
  const placed = host !== null || nodeId !== null;
  return threadId === null
    ? []
    : [{ ...NOTHING_SENT, runId, threadId, title: text(item.title), via: "launch", host, nodeId, placed, sourceItemId: null }];
}

/** What one loaded feed row says about another thread. */
export interface FeedThreadName {
  readonly threadId: string;
  readonly title: string | null;
  readonly host?: Text;
  readonly nodeId?: Text;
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

/**
 * Which machine a row or a card means. Two machines can hold the same thread id, so a title belongs to an id and a place.
 * "here" is the machine this feed's thread runs on; null is unknown.
 */
type Place = "here" | { readonly host: string | null; readonly nodeId: string | null } | null;

export function namedPlace(hostName: Text, node: Text): Place {
  const host = text(hostName)?.toLowerCase() ?? null;
  const nodeId = text(node);
  return host === null && nodeId === null ? null : { host, nodeId };
}

/** Whether both are one machine, or null when that cannot be told. */
function samePlace(a: Place, b: Place): boolean | null {
  if (a === null || b === null) return null;
  if (a === "here" || b === "here") return a === b;
  if (a.nodeId !== null && b.nodeId !== null) return a.nodeId === b.nodeId;
  return a.host !== null && b.host !== null ? a.host === b.host : null;
}

/** The thread's id on its own machine, and that machine when the id names it (env::id, goat2-remote:node:id). */
function rawThread(written: string, named: Place): readonly [id: string, place: Place] {
  const id = written.trim().replace(/^.*?::/, "").trim();
  const remote = decodeRemoteMachineThreadId(id);
  return remote === null ? [id, named] : [remote.threadId, named ?? namedPlace(null, remote.nodeId)];
}

/** The newest title and the newest sender's label one place gives a thread, each with its position in the feed. */
interface PlacedNames {
  readonly place: Place;
  readonly names: [title?: readonly [number, string], label?: readonly [number, string]];
}

/**
 * The titles the loaded feed gives other threads, so a missing title never costs a request: a lookup of the newest one.
 * When the feed knows an id from different machines, only the asked machine's own names count, and a lookup that names no
 * machine finds nothing: the titles of two threads never mix.
 */
export function feedThreadTitles(entries: readonly CrossThreadFeedEntry[]): (threadId: string, asked: Place) => string | null {
  const byThread = new Map<string, Map<string, PlacedNames>>();
  const add = (position: number, threadId: string, name: Text, named: Place, kind: 0 | 1 = 0) => {
    const [id, place] = rawThread(threadId, named);
    const title = text(name);
    // An id in place of a title is what a row shows when it has none.
    if (id === "" || title === null || title === id || title === shortThreadIdLabel(id)) return;
    const places = byThread.get(id) ?? new Map<string, PlacedNames>();
    const held = places.get(JSON.stringify(place)) ?? { place, names: [] };
    held.names[kind] = [position, title];
    byThread.set(id, places.set(JSON.stringify(place), held));
  };
  entries.forEach(({ type, value }, position) => {
    if (type === "name") {
      add(position, value.threadId, value.title, namedPlace(value.host, value.nodeId), value.isSenderLabel ? 1 : 0);
    } else if (type === "hostMessage") {
      const report = parseChildCompletionWakeHeader(value.trimStart());
      if (report !== null) add(position, report.childThreadId, report.title, null);
    } else if (value.itemType === "thread_created") {
      add(position, value.targetThreadId ?? "", value.title, namedPlace(value.targetMachineName, value.targetMachineNodeId));
    } else {
      for (const { threadId, title, recordedTitle, isHere, host, nodeId } of readGoatThreadCall(value)?.threads ?? []) {
        add(position, threadId, title ?? recordedTitle, isHere ? "here" : namedPlace(host, nodeId));
      }
    }
  });
  return (threadId, named) => {
    const [id, asked] = rawThread(threadId, named);
    const places = [...(byThread.get(id)?.values() ?? [])];
    const mixed = places.some(({ place }, at) => [asked, ...places.slice(at + 1).map((next) => next.place)].some((other) => samePlace(place, other) === false));
    const held = mixed ? places.filter(({ place }) => samePlace(place, asked)) : places;
    for (const kind of [0, 1] as const) {
      const [newest] = held.flatMap(({ names }) => (names[kind] ? [names[kind]] : [])).sort((a, b) => b[0] - a[0]);
      if (newest) return newest[1];
    }
    return null;
  };
}

/**
 * The threads each run started or messaged, first mention first and one per thread, with every title the loaded feed can
 * give. A client calls this once for its feed.
 */
export function collectCrossThreadTargets(entries: readonly CrossThreadFeedEntry[]): readonly TurnThreadTarget[] {
  const byRun = new Map<string, TurnThreadTarget[]>();
  for (const { type, value } of entries) {
    const runId = type === "item" ? text(value.runId) : null;
    if (type !== "item" || runId === null) continue;
    for (const next of targetsOf(runId, value)) {
      const targets = byRun.get(runId) ?? [];
      // The card of the same machine goes first: joining a looser match could give two cards one key.
      const key = turnThreadTargetKey(next);
      const exact = targets.findIndex((existing) => turnThreadTargetKey(existing) === key);
      const index = exact >= 0 ? exact : targets.findIndex((existing) => sameTarget(existing, next));
      const existing = targets[index];
      if (existing === undefined) targets.push(next);
      else targets[index] = mergeTarget(existing, next);
      byRun.set(runId, targets);
    }
  }
  const targets = [...byRun.values()].flat();
  if (targets.every((target) => target.title !== null)) return targets;
  const titleOf = feedThreadTitles(entries);
  return targets.map((target) => ({
    ...target,
    title: target.title ?? titleOf(target.threadId, namedPlace(target.host, target.nodeId) ?? (target.placed ? "here" : null)),
  }));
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
