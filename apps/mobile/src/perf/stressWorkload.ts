/**
 * Deterministic Part 12 stress workload: one coordinator thread with a 28,000-line transcript, 47 child threads (20
 * of them active), 15 tool operations, a 100-chunk streamed reply whose chunk boundaries split UTF-16 sequences
 * (surrogate pairs, ZWJ emoji, flags, skin tones, variation selectors, decomposed Hangul, combining marks) and GOAT
 * Bot followed-thread updates. The same seed always yields the same workload, so Vitest baselines and device replay
 * runs measure the same input.
 */

export const STRESS_WORKLOAD_SHAPE = {
  threadLines: 28_000,
  children: 47,
  activeChildren: 20,
  toolOps: 15,
  streamChunks: 100,
  followedThreads: 6,
} as const;

export const DEFAULT_STRESS_SEED = 0x5eed_0012;

/** Where a chunk boundary falls inside a sequence that must not be split when rendered. */
export type StressSplitCase =
  | "surrogate-pair"
  | "zwj-sequence"
  | "regional-indicator"
  | "skin-tone"
  | "variation-selector"
  | "hangul-jamo"
  | "combining-mark"
  | "crlf"
  | "tag-sequence"
  | "keycap";

/** Each case: the sequence and the UTF-16 index inside it where a chunk ends. */
const SPLIT_SEQUENCES: ReadonlyArray<readonly [StressSplitCase, string, number]> = [
  ["surrogate-pair", "\u{1F600}", 1],
  ["zwj-sequence", "\u{1F469}\u200D\u{1F469}\u200D\u{1F467}\u200D\u{1F466}", 3],
  ["regional-indicator", "\u{1F1F0}\u{1F1F7}", 2],
  ["skin-tone", "\u{1F44D}\u{1F3FD}", 2],
  ["variation-selector", "\u2764\uFE0F", 1],
  ["hangul-jamo", "\u1112\u1161\u11AB", 1],
  ["combining-mark", "e\u0301", 1],
  ["crlf", "\r\n", 1],
  // England flag: black flag, five tag characters (each a surrogate pair) and the cancel tag.
  ["tag-sequence", "\u{1F3F4}\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}", 4],
  ["keycap", "1\uFE0F\u20E3", 2],
];
/** The split sequences that stay on one line, mixed into transcript lines. */
const INLINE_SEQUENCES = SPLIT_SEQUENCES.filter(([splitCase]) => splitCase !== "crlf").map(([, value]) => value);

const KOREAN_WORDS = ["안녕하세요", "스레드", "에이전트", "빌드", "테스트", "검토", "완료", "진행 중", "한국어", "줄바꿈"];
const ENGLISH_WORDS = ["thread", "agent", "build", "review", "stream", "frame", "budget", "child", "tool", "replay"];
const EMOJI = ["\u{1F680}", "\u2705", "\u{1F525}", "\u{1F410}", "\u{1F4A1}", "\u26A0\uFE0F", "\u{1F389}"];
const CHILD_STATUSES = ["completed", "failed", "stopped"] as const;
const ACTIVE_STATUSES = ["running", "waiting"] as const;

export type StressChildStatus = (typeof CHILD_STATUSES)[number] | (typeof ACTIVE_STATUSES)[number];

export interface StressMessage {
  readonly id: string;
  readonly role: "user" | "assistant";
  readonly text: string;
  readonly lineCount: number;
}

export interface StressChild {
  readonly id: string;
  readonly parentThreadId: string;
  readonly title: string;
  readonly status: StressChildStatus;
  readonly active: boolean;
}

interface EventBase {
  /** Logical milliseconds from the start of the replay. */
  readonly atMs: number;
  /** Order of the event in the replay (ties on atMs keep this order). */
  readonly seq: number;
}

export type StressReplayEvent =
  | (EventBase & { readonly kind: "child.tick"; readonly childId: string; readonly status: StressChildStatus; readonly excerpt: string })
  | (EventBase & { readonly kind: "tool.start"; readonly toolId: string; readonly name: string; readonly title: string })
  | (EventBase & { readonly kind: "tool.progress"; readonly toolId: string; readonly output: string })
  | (EventBase & { readonly kind: "tool.finish"; readonly toolId: string; readonly ok: boolean })
  | (EventBase & {
      readonly kind: "stream.chunk";
      readonly messageId: string;
      readonly index: number;
      /** UTF-16 offset of this chunk in the streamed reply. */
      readonly utf16Offset: number;
      readonly text: string;
      /** The sequence this chunk's end splits, if any. */
      readonly splits: StressSplitCase | null;
    })
  | (EventBase & {
      readonly kind: "bot.followedThread";
      readonly botId: string;
      readonly threadId: string;
      readonly status: StressChildStatus;
      readonly excerpt: string;
    });

type UnsequencedEvent = StressReplayEvent extends infer E ? (E extends StressReplayEvent ? Omit<E, "seq"> : never) : never;

export interface StressWorkload {
  readonly seed: number;
  readonly threadId: string;
  readonly botId: string;
  readonly transcript: ReadonlyArray<StressMessage>;
  readonly children: ReadonlyArray<StressChild>;
  readonly followedThreadIds: ReadonlyArray<string>;
  readonly streamMessageId: string;
  /** The streamed reply after every chunk: the concatenation of the stream.chunk texts. */
  readonly streamedText: string;
  readonly events: ReadonlyArray<StressReplayEvent>;
  readonly durationMs: number;
}

/** mulberry32: small, fast and identical on Hermes and Node. */
function createRandom(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function pick<T>(random: () => number, items: ReadonlyArray<T>): T {
  const item = items[Math.floor(random() * items.length)];
  if (item === undefined) throw new Error("stress workload: pick from an empty list");
  return item;
}

function words(random: () => number, count: number): string {
  const out: Array<string> = [];
  for (let index = 0; index < count; index += 1) {
    out.push(random() < 0.5 ? pick(random, KOREAN_WORDS) : pick(random, ENGLISH_WORDS));
  }
  return out.join(" ");
}

function transcriptLine(random: () => number, lineNumber: number): string {
  const roll = random();
  if (roll < 0.08) return "";
  if (roll < 0.3) return `    const value${lineNumber} = compute("${pick(random, ENGLISH_WORDS)}", ${lineNumber});`;
  if (roll < 0.45) return `- ${words(random, 4)} ${pick(random, EMOJI)}`;
  if (roll < 0.5) return `${words(random, 40)} ${pick(random, INLINE_SEQUENCES)}`;
  if (roll < 0.6) return `${pick(random, EMOJI)} ${pick(random, INLINE_SEQUENCES)} ${words(random, 3)}`;
  return words(random, 6 + Math.floor(random() * 10));
}

function createTranscript(random: () => number): Array<StressMessage> {
  const messages: Array<StressMessage> = [];
  let linesLeft = STRESS_WORKLOAD_SHAPE.threadLines;
  let lineNumber = 0;
  while (linesLeft > 0) {
    const role = messages.length % 2 === 0 ? "user" : "assistant";
    const wanted = role === "user" ? 2 + Math.floor(random() * 6) : 40 + Math.floor(random() * 120);
    const lineCount = Math.min(wanted, linesLeft);
    const lines: Array<string> = [];
    for (let index = 0; index < lineCount; index += 1) {
      lines.push(transcriptLine(random, lineNumber));
      lineNumber += 1;
    }
    messages.push({ id: `stress-message-${messages.length}`, role, text: lines.join("\n"), lineCount });
    linesLeft -= lineCount;
  }
  return messages;
}

function createChildren(random: () => number, threadId: string): Array<StressChild> {
  const children: Array<StressChild> = [];
  for (let index = 0; index < STRESS_WORKLOAD_SHAPE.children; index += 1) {
    const active = index < STRESS_WORKLOAD_SHAPE.activeChildren;
    children.push({
      id: `stress-child-${String(index).padStart(2, "0")}`,
      parentThreadId: threadId,
      title: `${words(random, 3)} ${pick(random, EMOJI)} #${index}`,
      status: active ? pick(random, ACTIVE_STATUSES) : pick(random, CHILD_STATUSES),
      active,
    });
  }
  return children;
}

/** Chunk WHITESPACE_CHUNK carries only line breaks: an empty-chunk filter must not drop it. */
const WHITESPACE_CHUNK = 50;

/**
 * 100 chunks; every seventh chunk from the fourth ends inside one of the split sequences, cycling the cases, and
 * the next chunk starts with the rest of that sequence.
 */
function createStreamChunks(random: () => number): Array<{ text: string; splits: StressSplitCase | null }> {
  const chunks: Array<{ text: string; splits: StressSplitCase | null }> = [];
  let carry = "";
  let caseIndex = 0;
  for (let index = 0; index < STRESS_WORKLOAD_SHAPE.streamChunks; index += 1) {
    const last = index === STRESS_WORKLOAD_SHAPE.streamChunks - 1;
    const baseText =
      index === WHITESPACE_CHUNK ? `${carry}\n\n` : `${carry}${words(random, 1 + Math.floor(random() * 4))} `;
    carry = "";
    let splits: StressSplitCase | null = null;
    let suffix = "";
    if (!last && index % 7 === 3) {
      const sequence = SPLIT_SEQUENCES[caseIndex % SPLIT_SEQUENCES.length];
      if (sequence === undefined) throw new Error("stress workload: split case out of range");
      const [splitCase, value, at] = sequence;
      suffix = value.slice(0, at);
      carry = value.slice(at);
      splits = splitCase;
      caseIndex += 1;
    } else if (random() < 0.2) {
      suffix = "\n";
    }
    chunks.push({ text: `${baseText}${suffix}`, splits });
  }
  return chunks;
}

/** 32-bit FNV-1a over UTF-16 code units, as 8 hex digits: a cheap identity for a workload. */
export function fnv1aHex(parts: Iterable<string>): string {
  let hash = 0x811c9dc5;
  for (const part of parts) {
    for (let index = 0; index < part.length; index += 1) {
      hash ^= part.charCodeAt(index);
      hash = Math.imul(hash, 0x01000193) >>> 0;
    }
    hash ^= 0xff;
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, "0");
}

export function createStressWorkload(seed: number = DEFAULT_STRESS_SEED): StressWorkload {
  const random = createRandom(seed);
  const threadId = "stress-coordinator";
  const botId = "stress-goat-bot";
  const streamMessageId = "stress-streamed-reply";
  const transcript = createTranscript(random);
  const children = createChildren(random, threadId);
  const activeChildren = children.filter((child) => child.active);
  const followedThreadIds = [threadId, ...activeChildren.slice(0, STRESS_WORKLOAD_SHAPE.followedThreads - 1).map((child) => child.id)];
  const events: Array<UnsequencedEvent> = [];

  // Streamed reply: one chunk every 24 ms from 200 ms, so several chunks often land in one 120 Hz frame batch.
  let utf16Offset = 0;
  createStreamChunks(random).forEach((chunk, index) => {
    events.push({
      kind: "stream.chunk",
      atMs: 200 + index * 24 + Math.floor(random() * 8),
      messageId: streamMessageId,
      index,
      utf16Offset,
      text: chunk.text,
      splits: chunk.splits,
    });
    utf16Offset += chunk.text.length;
  });
  const streamEndMs = 200 + STRESS_WORKLOAD_SHAPE.streamChunks * 24;

  // Every active child ticks about every 250 ms while the reply streams.
  for (const [childIndex, child] of activeChildren.entries()) {
    for (let atMs = 100 + childIndex * 11; atMs < streamEndMs; atMs += 230 + Math.floor(random() * 40)) {
      events.push({ kind: "child.tick", atMs, childId: child.id, status: child.status, excerpt: words(random, 5) });
    }
  }

  // Tool operations: start, two progress updates, then finish, staggered across the stream.
  for (let index = 0; index < STRESS_WORKLOAD_SHAPE.toolOps; index += 1) {
    const toolId = `stress-tool-${String(index).padStart(2, "0")}`;
    const startMs = 150 + index * 150;
    events.push({ kind: "tool.start", atMs: startMs, toolId, name: pick(random, ["shell", "edit", "read", "search"]), title: words(random, 3) });
    events.push({ kind: "tool.progress", atMs: startMs + 40, toolId, output: words(random, 8) });
    events.push({ kind: "tool.progress", atMs: startMs + 90, toolId, output: `${words(random, 4)} ${pick(random, EMOJI)}` });
    events.push({ kind: "tool.finish", atMs: startMs + 130, toolId, ok: index % 5 !== 4 });
  }

  // The GOAT Bot follows the coordinator and five active children; it hears about each every ~500 ms.
  for (const [followIndex, followedId] of followedThreadIds.entries()) {
    const status = children.find((child) => child.id === followedId)?.status ?? "running";
    for (let atMs = 250 + followIndex * 37; atMs < streamEndMs; atMs += 480 + Math.floor(random() * 60)) {
      events.push({ kind: "bot.followedThread", atMs, botId, threadId: followedId, status, excerpt: words(random, 6) });
    }
  }

  const sequenced: Array<StressReplayEvent> = events
    .map((event, order) => ({ event, order }))
    .sort((left, right) => left.event.atMs - right.event.atMs || left.order - right.order)
    .map(({ event }, seq) => ({ ...event, seq }) as StressReplayEvent);
  const streamedText = sequenced.flatMap((event) => (event.kind === "stream.chunk" ? [event.text] : [])).join("");
  const lastEvent = sequenced[sequenced.length - 1];

  return {
    seed,
    threadId,
    botId,
    transcript,
    children,
    followedThreadIds,
    streamMessageId,
    streamedText,
    events: sequenced,
    durationMs: lastEvent === undefined ? 0 : lastEvent.atMs,
  };
}

/** A workload's identity: every transcript text, child and event, in order. */
export function stressWorkloadFingerprint(workload: StressWorkload): string {
  return fnv1aHex([
    String(workload.seed),
    ...workload.transcript.map((message) => message.text),
    ...workload.children.map((child) => JSON.stringify(child)),
    ...workload.events.map((event) => JSON.stringify(event)),
  ]);
}
