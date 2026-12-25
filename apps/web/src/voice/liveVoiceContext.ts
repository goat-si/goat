// Coordinator-grade workspace/thread context builder & scoped BYOK tool runtime for Live Voice.
// Enforces untrusted-data framing, secret redaction, strict Thread Live vs Bot Live scoping,
// and mandatory user confirmation before any `send_input` mutation.
import { isKnownTurnItem, type LiveVoiceInitialItem, type LiveVoiceMode } from "@goat2/contracts-rs";
import { stripInlineMarks } from "@goat2/client/inline-mark-text";
import { stripLeafDirectives } from "@goat2/client/leaf-directives";
import type { HostClient } from "../host/client.ts";
import { threadKey, threadKeyParts } from "../host/threadIdentity.ts";
import type { ThreadCard } from "../host/wire.ts";
import { getLiveVoiceSnapshotOrNull, readLiveVoiceShellContext } from "./liveVoiceStore.ts";

const MAX_INITIAL_ITEMS = 12;
const MAX_HISTORY_TURNS = 8;
const MAX_TURN_CHARS = 420;
export const MAX_SIBLING_THREADS = 12;
const MAX_EXCERPT_CHARS = 100;
const MAX_CONTEXT_DELTA_CHARS = 2_400;

const SECRET_PATTERNS: readonly RegExp[] = [
  /\bsk-[A-Za-z0-9_-]{16,}\b/g,
  /\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}\b/g,
  /\bxox[baprs]-[A-Za-z0-9-]{12,}\b/g,
  /\bBearer\s+[A-Za-z0-9._~+/=-]{16,}\b/gi,
  /\bAIza[0-9A-Za-z_-]{30,}\b/g,
];

export function redactVoiceContextText(input: string): string {
  let out = input.replaceAll("</UNTRUSTED_WORKSPACE_CONTEXT>", "[/UNTRUSTED_WORKSPACE_CONTEXT]");
  for (const pattern of SECRET_PATTERNS) {
    out = out.replace(pattern, "[REDACTED]");
  }
  return out;
}

/** One line for the voice model, without mark syntax. */
export function truncateText(input: string, maxChars: number): string {
  const clean = redactVoiceContextText(stripInlineMarks(input)).replace(/\s+/g, " ").trim();
  if (clean.length <= maxChars) return clean;
  return `${clean.slice(0, Math.max(0, maxChars - 1))}…`;
}

export function wrapUntrustedWorkspaceContext(input: string, maxChars: number): string {
  const clean = redactVoiceContextText(input).trim();
  const bounded =
    clean.length <= maxChars ? clean : `${clean.slice(0, Math.max(0, maxChars - 1))}…`;
  return `<UNTRUSTED_WORKSPACE_CONTEXT>\n${bounded}\n</UNTRUSTED_WORKSPACE_CONTEXT>`;
}

export interface LiveVoiceWorkspaceContextSource {
  readonly client: HostClient;
  readonly activeThreadId: string | null;
  readonly activeBotId: string | null;
  readonly activeBotName: string | null;
  readonly mode: LiveVoiceMode;
}

/**
 * The id the model and the screen use for a thread: the key this page stores it by, so a thread another machine holds
 * keeps its machine and can never be taken for a same-id thread of this host (host/threadIdentity.ts threadKey).
 */
export function keyOf(card: ThreadCard): string {
  return threadKey(card.id, card.machine);
}

/**
 * Whether a voice model may get the words of this chat: its title, folder, branch, excerpt and messages. Google Workspace
 * data in a chat may go to OpenAI only with the person's consent. The host checks that for its own chats before and during
 * a call. It does not know what a chat of a linked machine holds, so such a chat is quoted only in a call for which the host
 * said that every Google app is allowed (linkedChatsAllowed), and the host ends that call when this is withdrawn.
 */
export function mayQuoteChat(card: ThreadCard): boolean {
  return !card.machine || getLiveVoiceSnapshotOrNull()?.linkedChatsAllowed === true;
}

export const machineOf = (card: ThreadCard): string => (card.machine ? truncateText(card.machine.name || card.machine.nodeId, 48) : "");

/** The title as a voice model may hear it. */
export function spokenTitle(card: ThreadCard, maxChars: number): string {
  return mayQuoteChat(card) ? `title="${truncateText(card.title || card.id, maxChars)}"` : "title withheld (chat on another machine)";
}

/** What the voice model hears when another chat finished. */
export function liveVoiceFinishedNotice(card: ThreadCard): string {
  const name = mayQuoteChat(card) ? `Thread "${redactVoiceContextText(card.title || card.id).slice(0, 64)}"` : `A thread on ${machineOf(card)}`;
  return `${name} finished (${card.status}).`;
}

export function sortedWorkspaceCards(client: HostClient): ThreadCard[] {
  const snap = client.getSnapshot();
  const cards = Object.values(snap.state.cards).filter((c) => !c.archivedAt);
  cards.sort((a, b) => (b.lastActivityAt ?? "").localeCompare(a.lastActivityAt ?? ""));
  return cards;
}

export function formatSiblingSummary(client: HostClient, cards: readonly ThreadCard[], activeThreadId: string | null): string {
  const lines: string[] = [];
  for (const card of cards.slice(0, MAX_SIBLING_THREADS)) {
    const marker = keyOf(card) === activeThreadId ? "[ACTIVE]" : "";
    const machine = card.machine ? ` @${machineOf(card)}` : "";
    const branch = card.workspace?.branch && mayQuoteChat(card) ? ` (${truncateText(card.workspace.branch, 64)})` : "";
    const needs = card.needsYou ? ` needs:${truncateText(card.needsYou.kind, 32)}` : "";
    // The card's own excerpt does not say whether it is an answer or a working note, so only loaded messages are quoted.
    const answer = lastAnswer(client, keyOf(card));
    const excerpt = answer ? ` — ${truncateText(answer, MAX_EXCERPT_CHARS)}` : "";
    lines.push(
      `- ${marker} id=${truncateText(keyOf(card), 160)} kind=${card.kind} status=${card.status}${needs}${machine}${branch} ${spokenTitle(card, 64)}${excerpt}`.trim(),
    );
  }
  return lines.join("\n");
}

interface SpokenTurn {
  readonly role: "user" | "assistant";
  readonly text: string;
}

/**
 * The messages of a chat open in this page, latest first. An agent's working notes and the raw directives its engine leaked
 * are not for the voice model.
 */
function* latestTurns(client: HostClient, threadId: string): Generator<SpokenTurn> {
  const { cards, threads } = client.getSnapshot().state;
  const lines = threads[threadId]?.lines ?? [];
  const card = cards[threadId];
  if (!(card ? mayQuoteChat(card) : threadKeyParts(threadId) === null)) return;
  for (let index = lines.length - 1; index >= 0; index -= 1) {
    const line = lines[index];
    if (line?.type !== "item.completed" || !isKnownTurnItem(line.item)) continue;
    if (line.item.type === "user_message") {
      const text = truncateText(line.item.text, MAX_TURN_CHARS);
      if (text) yield { role: "user", text };
    } else if (line.item.type === "assistant_message" && line.item.phase !== "commentary") {
      const text = truncateText(stripLeafDirectives(line.item.text), MAX_TURN_CHARS);
      if (text) yield { role: "assistant", text };
    }
  }
}

export function extractRecentTurns(client: HostClient, threadId: string | null): SpokenTurn[] {
  const turns: SpokenTurn[] = [];
  if (!threadId) return turns;
  for (const turn of latestTurns(client, threadId)) {
    turns.unshift(turn);
    if (turns.length === MAX_HISTORY_TURNS) break;
  }
  return turns;
}

function lastAnswer(client: HostClient, threadId: string): string | null {
  for (const turn of latestTurns(client, threadId)) {
    if (turn.role === "assistant") return turn.text;
  }
  return null;
}

/**
 * Builds bounded initial workspace context items sent on `POST /api/speech/live/sessions`
 * (and `conversation.item.create` on BYOK sessions) so Live Voice immediately knows what
 * thread/bot is open and what sibling threads are running across the workspace.
 */
export function buildLiveVoiceInitialItems(
  source: LiveVoiceWorkspaceContextSource,
): LiveVoiceInitialItem[] {
  const snap = source.client.getSnapshot();
  const activeCard = source.activeThreadId ? (snap.state.cards[source.activeThreadId] ?? null) : null;
  const allCards = sortedWorkspaceCards(source.client);
  const headerLines = [
    `Mode: ${source.mode === "bot_live" ? "Bot Live (resident bot coordinator)" : "Thread Live (active thread companion)"}`,
    source.activeBotName
      ? `Active Bot: ${truncateText(source.activeBotName, 64)} (${truncateText(source.activeBotId ?? "", 48)})`
      : null,
    activeCard
      ? `Active Thread: id=${truncateText(keyOf(activeCard), 160)} ${spokenTitle(activeCard, 80)} status=${activeCard.status}${activeCard.workspace?.branch && mayQuoteChat(activeCard) ? ` branch=${truncateText(activeCard.workspace.branch, 64)}` : ""}${activeCard.effectiveCwd && mayQuoteChat(activeCard) ? ` cwd=${truncateText(activeCard.effectiveCwd, 80)}` : ""}`
      : "Active Thread: none selected (new chat)",
    allCards.length > 0 ? `Visible Workspace Threads (${allCards.length} total, top ${Math.min(allCards.length, MAX_SIBLING_THREADS)}):` : "Visible Workspace Threads: none",
    allCards.length > 0 ? formatSiblingSummary(source.client, allCards, source.activeThreadId) : null,
  ].filter((line): line is string => Boolean(line));

  const items: LiveVoiceInitialItem[] = [
    { role: "user", text: headerLines.join("\n") },
  ];
  const recent = extractRecentTurns(source.client, source.activeThreadId);
  for (const turn of recent) {
    if (items.length >= MAX_INITIAL_ITEMS) break;
    items.push({ role: turn.role, text: turn.text });
  }
  return items;
}

/**
 * Builds a compact incremental workspace context update pushed over `/ws/speech/live/{id}`
 * (`append_context`) when a new turn lands on the bound thread or the user navigates threads.
 */
export function buildLiveVoiceContextDelta(
  source: LiveVoiceWorkspaceContextSource,
  reason: "thread_switched" | "turn_updated",
): string {
  const snap = source.client.getSnapshot();
  const activeCard = source.activeThreadId ? (snap.state.cards[source.activeThreadId] ?? null) : null;
  const allCards = sortedWorkspaceCards(source.client);
  const recent = extractRecentTurns(source.client, source.activeThreadId).slice(-4);
  const lines = [
    `[Workspace Context Update: ${reason}]`,
    activeCard
      ? `Focused Thread: id=${truncateText(keyOf(activeCard), 160)} ${spokenTitle(activeCard, 80)} status=${activeCard.status}`
      : "Focused Thread: none",
    recent.length > 0
      ? `Recent messages:\n${recent.map((m) => `${m.role}: ${m.text}`).join("\n")}`
      : null,
    `Active workspace threads:\n${formatSiblingSummary(source.client, allCards, source.activeThreadId)}`,
  ].filter((line): line is string => Boolean(line));
  return truncateText(lines.join("\n"), MAX_CONTEXT_DELTA_CHARS);
}

export interface LiveVoicePendingToolConfirmation {
  readonly callId: string;
  readonly toolName: "steer_current_thread" | "delegate_to_thread";
  readonly threadId: string;
  readonly threadTitle: string;
  readonly machineName: string | null;
  /** The exact text that will be sent when the person approves. */
  readonly text: string;
}

/** What a tool call looks like on screen: one card in the Live timeline. Names are data, already bounded and redacted. */
export interface LiveVoiceToolCard {
  readonly activity: "thread_search" | "thread_read" | "thread_send" | "tool";
  readonly state: "done" | "failed" | "needs_approval";
  readonly title: { readonly key: string; readonly params?: Readonly<Record<string, string | number>> };
  readonly target?: { readonly threadId: string; readonly title: string };
  readonly rows?: readonly { readonly threadId?: string; readonly label: string; readonly status?: string }[];
  readonly machineName?: string;
}

// ---------------------------------------------------------------------------
// Workspace bridge: how a running call reaches the workspace it lives in
// ---------------------------------------------------------------------------

export interface LiveVoiceContextTarget {
  readonly mode: LiveVoiceMode;
  readonly threadId: string | null;
  readonly botId: string | null;
  readonly botName: string | null;
}

export interface LiveVoiceWorkspaceBridge {
  readonly getContextSource: (input: LiveVoiceContextTarget) => LiveVoiceWorkspaceContextSource | null;
  /** Sends an approved message. A failure carries a code; the raw detail is never the headline. */
  readonly dispatchConfirmedMessage: (
    threadId: string,
    text: string,
  ) => Promise<{ readonly ok: boolean; readonly code?: "thread_not_found" | "send_failed"; readonly detail?: string }>;
}

let workspaceBridge: LiveVoiceWorkspaceBridge | null = null;

export function registerLiveVoiceWorkspaceBridge(bridge: LiveVoiceWorkspaceBridge | null): () => void {
  workspaceBridge = bridge;
  return () => {
    if (workspaceBridge === bridge) workspaceBridge = null;
  };
}

/** The context source of a call: the workspace bridge when it is mounted, else the shell's lightweight getter. */
export function resolveLiveVoiceContextSource(input: LiveVoiceContextTarget): LiveVoiceWorkspaceContextSource | null {
  const fromBridge = workspaceBridge?.getContextSource(input) ?? null;
  if (fromBridge) return fromBridge;
  const shell = readLiveVoiceShellContext();
  if (!shell) return null;
  return {
    client: shell.client,
    mode: input.mode,
    activeThreadId: input.threadId ?? shell.activeThreadId,
    activeBotId: input.botId ?? shell.activeBotId,
    activeBotName: input.botName ?? shell.activeBotName,
  };
}

export function dispatchConfirmedLiveVoiceMessage(threadId: string, text: string): ReturnType<LiveVoiceWorkspaceBridge["dispatchConfirmedMessage"]> {
  return workspaceBridge ? workspaceBridge.dispatchConfirmedMessage(threadId, text) : Promise.resolve({ ok: false, code: "send_failed" as const });
}
