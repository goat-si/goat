// S5c-C2 (PRD v3 §2.4 B1-B3) for the phone: what a bot thread's lines say about the S5c-C1b bot model policy
// (a refused run held behind its resend request, run.accepted.actualExecution) and the commands the inline dock and
// Settings send. Exposed as goat2.* session methods (the mobile app reads them through the session client, as
// goat2.phoneCapabilities). A one-reply model is send_input.modelOverride under a new clientRequestId and approved
// fallbacks are update_bot.approvedFallbacks, both only to a host whose host_status says botModelPolicy; a host
// without the policy is refused here, never sent a field it would ignore.
import {
  approvedFallbacksFields,
  botApprovedFallbacks,
  modelOverrideFields,
  parseModelUnavailable,
  policyThreadFacts,
  replyModelOverride,
  sameSelection,
  type ModelSelection,
  type PolicyApprovedFallback,
  type PolicyThreadFacts,
} from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import {
  BOT_CHAT_UNAVAILABLE, pinReplyOverrideOwner, replyOverrideClientRequestId, replyOverrideKey, retireReplyOverrideOwner,
} from "../goatBot/availability.ts";
import type { BotChatTarget } from "../operations/commands.ts";
import { applyGoat2BotChanged, getGoat2CachedBots, sameOwner, verifiedBotChatOwner } from "./botMethods.ts";
import { wireThread } from "./remoteThreadIdentity.ts";
import type { CommandBody } from "./frames.ts";
import type { Goat2Wire } from "./threadRegistry.ts";
import { GOAT2_BOT_MODEL_POLICY_METHODS, type Goat2BotBackups, type Goat2PolicyCommandResult, type Goat2ReplyOverrideInput } from "@goat2/client/bot-model-policy";

export { GOAT2_BOT_MODEL_POLICY_METHODS };


type Listener = (facts: PolicyThreadFacts, resolvedClientRequestId?: string) => void;
interface ThreadEntry {
  facts: PolicyThreadFacts;
  signature: string;
  readonly listeners: Set<Listener>;
}

const EMPTY: PolicyThreadFacts = policyThreadFacts([]);
const registries = new WeakMap<object, Map<string, ThreadEntry>>();

function entryFor(wire: Goat2Wire, threadId: string): ThreadEntry {
  let threads = registries.get(wire);
  if (!threads) {
    threads = new Map();
    registries.set(wire, threads);
  }
  let entry = threads.get(threadId);
  if (!entry) {
    entry = { facts: EMPTY, signature: "", listeners: new Set() };
    threads.set(threadId, entry);
  }
  return entry;
}

function signature(facts: PolicyThreadFacts): string {
  const r = facts.refusal;
  const runs = [...facts.executions.keys()].map((runId) => runId + "=" + (facts.lastReplyByRun.get(runId) ?? "")).join(",");
  return (r ? r.runId + "|" + (r.requestId ?? "") + "|" + r.unavailable.reason + "|" + r.inputs.length : "") + "#" + runs;
}

/** Called with a thread's lines whenever its projection syncs; listeners hear only real changes. */
export function recordGoat2BotModelPolicyLines(wire: Goat2Wire, threadId: string, lines: ReadonlyArray<object>): void {
  const facts = policyThreadFacts(lines);
  const threads = registries.get(wire);
  if (!threads?.has(threadId) && facts === EMPTY) return;
  const entry = entryFor(wire, threadId);
  const next = signature(facts);
  if (next === entry.signature) return;
  // A page without the refusal is not proof that a lost acknowledgement landed.
  const held = entry.facts.refusal;
  const resolved = held?.requestId && lines.some(line =>
    "type" in line && line.type === "request.resolved" && "requestId" in line && line.requestId === held.requestId)
    ? replyOverrideClientRequestId(held.runId) : undefined;
  if (resolved) settleOverride(wire, threadId, resolved);
  entry.facts = facts;
  entry.signature = next;
  for (const listener of entry.listeners) listener(facts, resolved);
}

export function getGoat2BotModelPolicyFacts(wire: Goat2Wire, threadId: string): PolicyThreadFacts {
  return registries.get(wire)?.get(threadId)?.facts ?? EMPTY;
}

/** The host's answer: true / false once a host_status arrived (a probe asks for one when none has). */
export function goat2BotModelPolicySupported(wire: Goat2Wire): Effect.Effect<boolean> {
  const read = () => (wire as { botModelPolicy?: () => boolean | null }).botModelPolicy?.() ?? null;
  return Effect.gen(function* () {
    const known = read();
    if (known !== null) return known;
    yield* wire.probe.pipe(Effect.ignore);
    return read() === true;
  });
}


const refused = (error: unknown): Goat2PolicyCommandResult => {
  const e = error as { message?: unknown; details?: unknown };
  return {
    ok: false,
    message: typeof e?.message === "string" && e.message ? e.message : "The host did not take this.",
    unavailable: parseModelUnavailable(e?.details),
  };
};

const NOT_SUPPORTED: Goat2PolicyCommandResult = {
  ok: false,
  message: "This host can't switch the model for one reply. Update GOAT on it to use this.",
  unavailable: null,
};

// Suppress a stale dock tap until the thread projection catches up. Only the last
// acknowledgement on this wire is needed, independent of the number of past sends.
const lastResolved = new WeakMap<Goat2Wire, string>();
const attemptRegistries = new WeakMap<object, Map<string, ModelSelection>>();
function attemptsFor(wire: Goat2Wire): Map<string, ModelSelection> {
  let attempts = attemptRegistries.get(wire);
  if (!attempts) {
    attempts = new Map();
    attemptRegistries.set(wire, attempts);
  }
  return attempts;
}

function settleOverride(wire: Goat2Wire, threadId: string, clientRequestId: string) {
  lastResolved.set(wire, replyOverrideKey(threadId, clientRequestId));
  attemptRegistries.get(wire)?.delete(clientRequestId);
  retireReplyOverrideOwner(threadId, clientRequestId);
}

/** The first attempted model while this session still has an unsettled reply. */
export function goat2ReplyOverrideAttempt(wire: Goat2Wire, clientRequestId: string): ModelSelection | null {
  return attemptRegistries.get(wire)?.get(clientRequestId) ?? null;
}

const UNKNOWN: Goat2PolicyCommandResult = {
  ok: false,
  message: "The connection dropped before the computer answered. Try again: it is sent at most once.",
  unavailable: null,
};

function run(wire: Goat2Wire, body: CommandBody, clientRequestId?: string): Effect.Effect<Goat2PolicyCommandResult> {
  return wire.command(body, clientRequestId ? { clientRequestId } : undefined).pipe(
    Effect.map((): Goat2PolicyCommandResult => ({ ok: true })),
    Effect.catch((error: unknown) =>
      Effect.succeed((error as { _tag?: unknown } | null)?._tag === "Goat2ResultUnknownError" ? UNKNOWN : refused(error)),
    ),
  );
}

/**
 * Sends the held text once more with send_input.modelOverride under the caller's stable clientRequestId, and only after
 * the host took it answers the refused run's resend request with Drop. A refused or unknown send leaves the hold (and
 * the dock) in place, and a retry with the same clientRequestId is deduplicated by the host, never sent twice. The new
 * input waits behind the hold until the Drop lands, so the reply still runs once, on the override model.
 */
export function sendGoat2ReplyOverride(wire: Goat2Wire, input: Goat2ReplyOverrideInput & BotChatTarget): Effect.Effect<Goat2PolicyCommandResult> {
  return Effect.gen(function* () {
    if (!(yield* goat2BotModelPolicySupported(wire))) return NOT_SUPPORTED;
    const override = replyModelOverride(input.selection, input.threadProvider);
    if (!override) return NOT_SUPPORTED;
    // A replacement wire must honor the same hold, even if the previous acknowledgement was lost.
    const hello = yield* wire.hello.pipe(Effect.catch(() => Effect.succeed(null)));
    if (!hello) return UNKNOWN;
    if (lastResolved.get(wire) === replyOverrideKey(input.threadId, input.clientRequestId)) {
      return { ok: false, message: BOT_CHAT_UNAVAILABLE, unavailable: null };
    }
    const pinned = pinReplyOverrideOwner(input.threadId, input.clientRequestId, () =>
      input.botChat === null ? null : input.botChat?.expectedPoolOwner);
    const owner = yield* verifiedBotChatOwner(wire, input.botChat);
    if (pinned === null || owner === null || !sameOwner(pinned, owner)) {
      return { ok: false, message: BOT_CHAT_UNAVAILABLE, unavailable: null };
    }
    // A different model under the same key would be an idempotency conflict on the host.
    const attempts = attemptsFor(wire);
    const first = attempts.get(input.clientRequestId);
    if (first && !sameSelection(first, input.selection)) {
      return { ok: false, message: "This reply was already sent on " + first.model + ". Try again with that model.", unavailable: null };
    }
    attempts.set(input.clientRequestId, input.selection);
    const target = owner ? wireThread(input.threadId, wire) : { threadId: input.threadId };
    const sent = yield* run(
      wire,
      { type: "send_input", ...target, text: input.text, mode: "followup",
        ...(owner ? { expectedPoolOwner: owner } : {}), ...modelOverrideFields(true, override) } as CommandBody,
      input.clientRequestId,
    );
    if (!sent.ok || !input.requestId) return sent;
    const resolved = yield* run(wire, { type: "resolve_request", ...target, requestId: input.requestId, outcome: "dropped" } as CommandBody);
    if (resolved.ok) settleOverride(wire, input.threadId, input.clientRequestId);
    return resolved;
  });
}

/** Answers a refused run's resend request with Resend: the host checks the model again before sending. */
export function resendGoat2HeldInput(wire: Goat2Wire, input: { readonly threadId: string; readonly requestId: string }): Effect.Effect<Goat2PolicyCommandResult> {
  return Effect.gen(function* () {
    const held = getGoat2BotModelPolicyFacts(wire, input.threadId).refusal;
    const result = yield* run(wire, { type: "resolve_request", threadId: input.threadId, requestId: input.requestId, outcome: "resend" } as CommandBody);
    if (result.ok && held?.requestId === input.requestId) {
      settleOverride(wire, input.threadId, replyOverrideClientRequestId(held.runId));
    }
    return result;
  });
}


export function readGoat2BotBackups(wire: Goat2Wire, input: { readonly botId: string }): Effect.Effect<Goat2BotBackups> {
  return Effect.gen(function* () {
    const supported = yield* goat2BotModelPolicySupported(wire);
    const bot = getGoat2CachedBots(wire).find((b) => b.botId === input.botId) ?? null;
    return { supported, botSelection: bot?.defaultModelSelection ?? null, approvedFallbacks: botApprovedFallbacks(bot) };
  });
}

/** update_bot with the whole list (an empty list clears it); refused here on a host without the policy. */
export function writeGoat2BotBackups(
  wire: Goat2Wire,
  input: { readonly botId: string; readonly approvedFallbacks: ReadonlyArray<PolicyApprovedFallback> },
): Effect.Effect<Goat2PolicyCommandResult> {
  return Effect.gen(function* () {
    if (!(yield* goat2BotModelPolicySupported(wire))) {
      return { ok: false, message: "This host can't keep backup models. Update GOAT on it to choose them.", unavailable: null } as const;
    }
    return yield* wire.command({ type: "update_bot", botId: input.botId, ...approvedFallbacksFields(true, input.approvedFallbacks) } as CommandBody).pipe(
      Effect.map((value): Goat2PolicyCommandResult => {
        const bot = (value as { bot?: Parameters<typeof applyGoat2BotChanged>[1] } | undefined)?.bot;
        if (bot) applyGoat2BotChanged(wire, bot);
        return { ok: true };
      }),
      Effect.catch((error: unknown) => Effect.succeed(refused(error))),
    );
  });
}

const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null;
const str = (v: unknown): string | null => (typeof v === "string" && v.length > 0 ? v : null);

/** The session methods (session.ts goat2Methods). Inputs are checked; a bad one fails like an unknown method. */
export const registerGoat2BotModelPolicyMethods = () => ({
  [GOAT2_BOT_MODEL_POLICY_METHODS.status]: (wire: Goat2Wire) => goat2BotModelPolicySupported(wire),
  [GOAT2_BOT_MODEL_POLICY_METHODS.watchThread]: (wire: Goat2Wire, input: unknown) =>
    Effect.sync(() => {
      const threadId = isRecord(input) ? str(input.threadId) : null;
      const onChange = isRecord(input) && typeof input.onChange === "function" ? (input.onChange as Listener) : null;
      if (!threadId || !onChange) return { facts: EMPTY, stop: () => {} };
      const entry = entryFor(wire, threadId);
      entry.listeners.add(onChange);
      return { facts: entry.facts, stop: () => { entry.listeners.delete(onChange); } };
    }),
  [GOAT2_BOT_MODEL_POLICY_METHODS.replyOverride]: (wire: Goat2Wire, input: unknown) =>
    sendGoat2ReplyOverride(wire, input as Goat2ReplyOverrideInput),
  [GOAT2_BOT_MODEL_POLICY_METHODS.resend]: (wire: Goat2Wire, input: unknown) =>
    resendGoat2HeldInput(wire, input as { threadId: string; requestId: string }),
  [GOAT2_BOT_MODEL_POLICY_METHODS.approvedFallbacks]: (wire: Goat2Wire, input: unknown) =>
    readGoat2BotBackups(wire, input as { botId: string }),
  [GOAT2_BOT_MODEL_POLICY_METHODS.setApprovedFallbacks]: (wire: Goat2Wire, input: unknown) =>
    writeGoat2BotBackups(wire, input as { botId: string; approvedFallbacks: ReadonlyArray<PolicyApprovedFallback> }),
});
