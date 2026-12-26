// Parity-Pair: crates/goat2-client-core/src/domains/bot_session/exchange.rs
// Bot-to-bot conversations as a screen shows them: one card per exchange, where it stands in the chat, what it says and
// which buttons it has. States, counts and actions are the host's. A state or reason of a newer host asks the person to
// look, and never hides the card.
import type { BotExchangeLeg, BotExchangeParty, BotExchangeSummary } from "@goat2/contracts-rs";

/** A machine the client knows, to name it. */
export interface BotExchangeMachine {
  readonly nodeId: string;
  readonly name: string;
}

/** A bot_exchange.changed line of the chat. */
export interface BotExchangeLine {
  readonly seq: number;
  readonly firstSeq?: number | undefined;
  readonly exchange: BotExchangeSummary;
  /** Messages of the chat the card stands for. */
  readonly inputIds?: readonly string[] | undefined;
}

export interface BotExchangeCardsInput {
  /** The machine of the chat. */
  readonly machineId: string;
  readonly lines: readonly BotExchangeLine[];
  /** The last answer of bot_exchange_list. Null: not read yet. */
  readonly listed: readonly BotExchangeSummary[] | null;
  readonly machines: readonly BotExchangeMachine[];
}

export interface BotExchangeRowsInput {
  readonly legs: readonly BotExchangeLeg[];
  readonly maxHops: number;
  readonly machines: readonly BotExchangeMachine[];
}

/** How a state looks. needs: the person should look. */
export type BotExchangeTone = "running" | "needs" | "done" | "stopped";

/** One side of a request. */
export interface BotExchangeSide {
  /** Null: a conversation that is no bot's. */
  readonly botId: string | null;
  readonly name: string;
  readonly threadId: string;
  /** Null: the machine of the chat. */
  readonly machineId: string | null;
  readonly machineName: string | null;
}

/** Why it is where it is: the code of the text and what the text names. */
export interface BotExchangeWhy {
  readonly code: BotExchangeWhyCode;
  readonly bot: string;
  readonly machine: string;
  readonly count: number;
}

/** The answer in one line, and where the whole of it is. */
export interface BotExchangeAnswer {
  readonly text: string;
  readonly messageId: string | null;
  readonly threadId: string;
  /** Null: the machine of the chat. */
  readonly machineId: string | null;
}

export interface BotExchangeButton {
  readonly action: "stop" | "continue" | "resend";
  /** The request that resend sends once more. */
  readonly legId: string | null;
}

export interface BotExchangeCard {
  /** <machineId>::<exchangeId>. It never changes, so a card keeps its place and stays open. */
  readonly key: string;
  readonly exchangeId: string;
  readonly revision: number;
  /** The line of the chat the card stands at. Null: before everything that is loaded. */
  readonly seq: number | null;
  /** The newest request. */
  readonly from: BotExchangeSide;
  readonly to: BotExchangeSide;
  /** Bots that take part besides these two. */
  readonly extraCount: number;
  readonly purpose: BotExchangePurpose;
  /** What the newest request is about. */
  readonly line: string;
  /** How it was answered. */
  readonly answer: BotExchangeAnswer | null;
  /** Messages of the chat the card stands for. */
  readonly inputIds: readonly string[];
  readonly state: BotExchangeCardState;
  readonly tone: BotExchangeTone;
  readonly why: BotExchangeWhy | null;
  readonly hop: number;
  readonly maxHops: number;
  readonly legCount: number;
  readonly buttons: readonly BotExchangeButton[];
  /** Bots the person can write to from here. */
  readonly redirectTo: readonly BotExchangeSide[];
}

/** One request in the panel. */
export interface BotExchangeRow {
  readonly legId: string;
  readonly hop: number;
  readonly from: BotExchangeSide;
  readonly to: BotExchangeSide;
  readonly purpose: BotExchangePurpose;
  readonly line: string;
  /** The message itself, when line is only its subject. */
  readonly preview: string | null;
  readonly answer: BotExchangeAnswer | null;
  readonly state: BotExchangeRowState;
  readonly tone: BotExchangeTone;
  readonly why: BotExchangeWhy | null;
  readonly canResend: boolean;
  readonly createdAtMs: number;
}

const CARD_TONES = {
  active: "running",
  waiting_person: "needs",
  completed: "done",
  limit_reached: "needs",
  stopping: "running",
  stopped: "stopped",
  attention: "needs",
} as const satisfies Record<string, BotExchangeTone>;
export type BotExchangeCardState = keyof typeof CARD_TONES;

const ROW_TONES = {
  queued: "running",
  sent: "running",
  working: "running",
  waiting_person: "needs",
  answered: "done",
  ended_without_answer: "stopped",
  not_sent: "needs",
  delivery_unknown: "needs",
  stopping: "running",
  stopped: "stopped",
  attention: "needs",
} as const satisfies Record<string, BotExchangeTone>;
export type BotExchangeRowState = keyof typeof ROW_TONES;

const PURPOSES = ["question", "handoff", "status", "answer"] as const;
export type BotExchangePurpose = (typeof PURPOSES)[number];

const WHY_CODES = [
  "hop_limit", "request_limit", "ring", "crossed", "external_boundary", "permission", "approval_needed",
  "machine_offline", "remote_outdated", "delivery_unknown", "bot_unavailable",
] as const;
export type BotExchangeWhyCode = (typeof WHY_CODES)[number];

const knownKey = <T extends object>(table: T, key: string): keyof T | null => (Object.hasOwn(table, key) ? (key as keyof T) : null);

const order = (a: string | number, b: string | number): number => (a < b ? -1 : a > b ? 1 : 0);

/** The cards of a chat, in the order they stand in it. */
export function projectBotExchangeCards(input: BotExchangeCardsInput): BotExchangeCard[] {
  const shown = new Map<string, { seq: number | null; newest: BotExchangeSummary; inputs: readonly string[]; inputsAt: number }>();
  for (const line of input.lines) {
    const at = line.firstSeq ?? line.seq;
    const known = shown.get(line.exchange.exchangeId);
    if (!known) {
      shown.set(line.exchange.exchangeId, { seq: at, newest: line.exchange, inputs: line.inputIds ?? [], inputsAt: line.exchange.revision });
      continue;
    }
    known.seq = Math.min(known.seq ?? at, at);
    if (line.exchange.revision > known.newest.revision) known.newest = line.exchange;
    if (line.exchange.revision > known.inputsAt) [known.inputs, known.inputsAt] = [line.inputIds ?? [], line.exchange.revision];
  }
  for (const exchange of input.listed ?? []) {
    const known = shown.get(exchange.exchangeId);
    if (!known) shown.set(exchange.exchangeId, { seq: null, newest: exchange, inputs: [], inputsAt: 0 });
    else if (exchange.revision > known.newest.revision) known.newest = exchange;
  }
  const kept = input.listed && new Set(input.listed.map((e) => e.exchangeId));
  return [...shown.values()]
    .flatMap((s) => card(input, s.newest, s, kept !== null && !kept.has(s.newest.exchangeId)) ?? [])
    .sort((a, b) => order(a.seq ?? -1, b.seq ?? -1) || order(a.exchangeId, b.exchangeId));
}

function card(
  input: BotExchangeCardsInput,
  exchange: BotExchangeSummary,
  at: { readonly seq: number | null; readonly inputs: readonly string[] },
  gone: boolean,
): BotExchangeCard | null {
  const leg = exchange.latestLeg;
  if (!leg) return null;
  const told = knownKey(CARD_TONES, exchange.state) ?? "attention";
  // The host has forgotten it, so nothing works on it any more, whatever the last line says.
  const state = gone && CARD_TONES[told] === "running" ? "attention" : told;
  const to = side(leg.to, input.machines);
  return {
    key: input.machineId + "::" + exchange.exchangeId,
    exchangeId: exchange.exchangeId,
    revision: exchange.revision,
    seq: at.seq,
    from: side(leg.from, input.machines),
    to,
    extraCount: Math.max(exchange.participantCount - 2, 0),
    purpose: purposeOf(leg),
    line: leg.subject,
    answer: answerOf(leg),
    inputIds: at.inputs,
    state,
    tone: CARD_TONES[state],
    why: why(exchange.reason, to, exchange.maxHops),
    hop: exchange.hop,
    maxHops: exchange.maxHops,
    legCount: exchange.legCount,
    buttons: gone ? [] : exchange.actions.flatMap((action) => button(action, leg) ?? []),
    redirectTo: exchange.participants
      .filter((p) => p.botId !== undefined && !(p.threadId === exchange.origin.threadId && p.machine === exchange.origin.machine))
      .map((p) => side(p, input.machines)),
  };
}

function button(action: string, leg: BotExchangeLeg): BotExchangeButton | null {
  if (action === "stop" || action === "continue") return { action, legId: null };
  return action === "resend" && leg.canResend ? { action, legId: leg.legId } : null;
}

/**
 * The requests of an exchange for its panel, the oldest first. Pages that were read again bring newer states of requests
 * already here.
 */
export function projectBotExchangeRows(input: BotExchangeRowsInput): BotExchangeRow[] {
  const newest = new Map<string, BotExchangeLeg>();
  for (const leg of input.legs) {
    const known = newest.get(leg.legId);
    if (!known || leg.updatedAtMs >= known.updatedAtMs) newest.set(leg.legId, leg);
  }
  return [...newest.values()]
    .sort((a, b) => a.createdAtMs - b.createdAtMs || a.hop - b.hop || order(a.legId, b.legId))
    .map((leg) => {
      const to = side(leg.to, input.machines);
      const state = knownKey(ROW_TONES, leg.state) ?? "attention";
      return {
        legId: leg.legId,
        hop: leg.hop,
        from: side(leg.from, input.machines),
        to,
        purpose: purposeOf(leg),
        line: leg.subject,
        preview: leg.preview ?? null,
        answer: answerOf(leg),
        state,
        tone: rowTone(leg, state),
        why: why(leg.reason, to, input.maxHops),
        canResend: leg.canResend ?? false,
        createdAtMs: leg.createdAtMs,
      };
    });
}

function answerOf(leg: BotExchangeLeg): BotExchangeAnswer | null {
  if (!leg.result) return null;
  // The bot sent it back as a message, so it is in the conversation that asked.
  const at = leg.result.threadId === leg.from.threadId ? leg.from : leg.to;
  return { text: leg.result.preview, messageId: leg.result.messageId ?? null, threadId: at.threadId, machineId: at.machine ?? null };
}

function rowTone(leg: BotExchangeLeg, state: BotExchangeRowState): BotExchangeTone {
  if (state !== "sent") return ROW_TONES[state];
  // The machine cannot say how it goes on. A note asks for nothing.
  if (leg.reason !== undefined) return "needs";
  return purposeOf(leg) === "status" ? "done" : "running";
}

/** Whether a screen reader says the new state aloud: once for each change, and not when work goes on. */
export function announcesBotExchange(shown: string | null, state: string): boolean {
  return shown !== null && shown !== state && state !== "active" && state !== "stopping";
}

function side(party: BotExchangeParty, machines: readonly BotExchangeMachine[]): BotExchangeSide {
  const id = party.machine;
  return {
    botId: party.botId ?? null,
    name: party.name,
    threadId: party.threadId,
    machineId: id ?? null,
    machineName: id === undefined ? null : (machines.find((m) => m.nodeId === id && m.name !== "")?.name ?? id),
  };
}

function purposeOf(leg: BotExchangeLeg): BotExchangePurpose {
  return PURPOSES.find((p) => p === leg.purpose) ?? "handoff";
}

function why(reason: string | undefined, to: BotExchangeSide, maxHops: number): BotExchangeWhy | null {
  const code = WHY_CODES.find((c) => c === reason);
  return code === undefined ? null : { code, bot: to.name, machine: to.machineName ?? "", count: maxHops };
}
