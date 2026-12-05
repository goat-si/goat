// Bot model policy (Clean-Slate Bot PRD v3 §2.4 B1-B3, Wave 5 S5c-C2): the client half of the S5c-C1b wire
// contract (crates/goat2-contracts/src/model_policy.rs). Hand-written and narrowed on purpose: a host before S5c-C1b
// sends none of these fields, and the generated types gain them only when S5c-C1b lands, so every reader here takes
// `unknown` and checks the shape, and every writer adds a field only when the host advertises the policy
// (`host_status.botModelPolicy` or the hello capability `bot_model_policy/1`). Names carry a `Policy` prefix so they
// never clash with the generated `ModelUnavailable`, `ActualExecution`, ... re-exported from this package.
import type { ModelSelection, ProviderOptionSelection } from "./generated/index.ts";

/** The hello capability a host with the policy on advertises (BOT_MODEL_POLICY_CAPABILITY). */
export const BOT_MODEL_POLICY_HELLO_CAPABILITY = "bot_model_policy/1";
/** At most this many backup models per bot (generated limits.ts BOT_APPROVED_FALLBACKS_MAX once S5c-C1b lands). */
export const APPROVED_FALLBACKS_LIMIT = 4;

export type PolicyRefusalReason =
  | "unauthenticated"
  | "not_installed"
  | "model_unavailable"
  | "options_unsupported"
  | "worker_only_model"
  | "offline"
  | "unknown"
  | "cross_provider_unsupported";

/** `ModelUnavailable`: the model that was checked and the one cause it cannot run. `reason` is an open enum. */
export interface PolicyModelUnavailable {
  readonly reason: PolicyRefusalReason | (string & {});
  readonly selection: ModelSelection;
  readonly unsupportedOptions?: ReadonlyArray<string>;
  readonly checkedAt?: string;
}

/** `ExecutionText`: one fact about a reply, confirmed or explicitly unknown. */
export type PolicyExecutionText = { readonly status: "confirmed"; readonly value: string } | { readonly status: "unknown" };
export type PolicyExecutionOptions =
  | { readonly status: "confirmed"; readonly value: ReadonlyArray<ProviderOptionSelection> }
  | { readonly status: "unknown" };

export interface PolicyFallbackReason {
  readonly kind: "approved_fallback" | "reply_override" | (string & {});
  readonly defaultSelection: ModelSelection;
  readonly unavailable?: PolicyModelUnavailable;
}

/** `run.accepted.actualExecution`. `requested` is what the host asked for, never proof of what ran. */
export interface PolicyActualExecution {
  readonly requested: ModelSelection;
  readonly provider: PolicyExecutionText;
  readonly model: PolicyExecutionText;
  readonly options: PolicyExecutionOptions;
  readonly machine: PolicyExecutionText;
  readonly fallbackReason?: PolicyFallbackReason;
}

export interface PolicyConsent {
  readonly fromProvider: string;
  readonly selection: ModelSelection;
  readonly consentedAt: string;
  readonly scope: "bot_fallback" | "one_reply" | (string & {});
}

export interface PolicyApprovedFallback {
  readonly selection: ModelSelection;
  readonly consent?: PolicyConsent;
}

export interface PolicyReplyOverride {
  readonly selection: ModelSelection;
  readonly consent?: PolicyConsent;
}

const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const nonEmpty = (v: unknown): v is string => typeof v === "string" && v.length > 0;

function parseOptions(v: unknown): ProviderOptionSelection[] | null {
  if (!Array.isArray(v)) return null;
  const out: ProviderOptionSelection[] = [];
  for (const o of v) {
    if (!isRecord(o) || !nonEmpty(o.id) || (typeof o.value !== "string" && typeof o.value !== "boolean")) return null;
    out.push({ id: o.id, value: o.value });
  }
  return out;
}

/** A `ModelSelection` on the wire, or null when the shape is wrong. */
export function parsePolicySelection(v: unknown): ModelSelection | null {
  if (!isRecord(v) || !nonEmpty(v.instanceId) || !nonEmpty(v.model)) return null;
  if (v.options === undefined || v.options === null) return { instanceId: v.instanceId, model: v.model };
  const options = parseOptions(v.options);
  return options === null ? null : { instanceId: v.instanceId, model: v.model, options };
}

/** `CommandError.details` or `run.finished.modelUnavailable` as a refusal, or null when it is not one. */
export function parseModelUnavailable(v: unknown): PolicyModelUnavailable | null {
  if (!isRecord(v) || !nonEmpty(v.reason)) return null;
  const selection = parsePolicySelection(v.selection);
  if (selection === null) return null;
  const unsupported = Array.isArray(v.unsupportedOptions) ? v.unsupportedOptions.filter(nonEmpty) : [];
  return {
    reason: v.reason,
    selection,
    ...(unsupported.length > 0 ? { unsupportedOptions: unsupported } : {}),
    ...(nonEmpty(v.checkedAt) ? { checkedAt: v.checkedAt } : {}),
  };
}

function parseText(v: unknown): PolicyExecutionText | null {
  if (!isRecord(v)) return null;
  if (v.status === "confirmed") return nonEmpty(v.value) ? { status: "confirmed", value: v.value } : null;
  return v.status === "unknown" ? { status: "unknown" } : null;
}

function parseExecOptions(v: unknown): PolicyExecutionOptions | null {
  if (!isRecord(v)) return null;
  if (v.status === "confirmed") {
    const value = parseOptions(v.value);
    return value === null ? null : { status: "confirmed", value };
  }
  return v.status === "unknown" ? { status: "unknown" } : null;
}

/** `run.accepted.actualExecution`, or null when absent or malformed (nothing is shown then). */
export function parseActualExecution(v: unknown): PolicyActualExecution | null {
  if (!isRecord(v)) return null;
  const requested = parsePolicySelection(v.requested);
  const provider = parseText(v.provider);
  const model = parseText(v.model);
  const options = parseExecOptions(v.options);
  const machine = parseText(v.machine);
  if (!requested || !provider || !model || !options || !machine) return null;
  let fallbackReason: PolicyFallbackReason | undefined;
  if (v.fallbackReason !== undefined && v.fallbackReason !== null) {
    const f = v.fallbackReason;
    const defaultSelection = isRecord(f) ? parsePolicySelection(f.defaultSelection) : null;
    if (!isRecord(f) || !nonEmpty(f.kind) || defaultSelection === null) return null;
    const unavailable = parseModelUnavailable(f.unavailable);
    fallbackReason = { kind: f.kind, defaultSelection, ...(unavailable ? { unavailable } : {}) };
  }
  return { requested, provider, model, options, machine, ...(fallbackReason ? { fallbackReason } : {}) };
}

function parseConsent(v: unknown): PolicyConsent | null {
  if (!isRecord(v) || !nonEmpty(v.fromProvider) || !nonEmpty(v.consentedAt) || !nonEmpty(v.scope)) return null;
  const selection = parsePolicySelection(v.selection);
  return selection ? { fromProvider: v.fromProvider, selection, consentedAt: v.consentedAt, scope: v.scope } : null;
}

/** `BotProfile.approvedFallbacks` as the host sent it; absent or malformed reads as none (the default posture). */
export function parseApprovedFallbacks(v: unknown): PolicyApprovedFallback[] {
  if (!Array.isArray(v)) return [];
  const out: PolicyApprovedFallback[] = [];
  for (const entry of v) {
    if (!isRecord(entry)) continue;
    const selection = parsePolicySelection(entry.selection);
    if (!selection) continue;
    const consent = entry.consent === undefined || entry.consent === null ? null : parseConsent(entry.consent);
    out.push(consent ? { selection, consent } : { selection });
  }
  return out;
}

/** Reads a bot profile's backup models without depending on the generated field (absent before S5c-C1b). */
export const botApprovedFallbacks = (bot: object | null | undefined): PolicyApprovedFallback[] =>
  parseApprovedFallbacks(bot ? (bot as { approvedFallbacks?: unknown }).approvedFallbacks : undefined);

/** `host_status.botModelPolicy`: true / false once a status arrived, null before. */
export function hostStatusBotModelPolicy(status: object | null | undefined): boolean | null {
  if (!status) return null;
  return (status as { botModelPolicy?: unknown }).botModelPolicy === true;
}

const sameOptions = (a: ModelSelection["options"], b: ModelSelection["options"]): boolean => {
  const x = [...(a ?? [])].sort((p, q) => p.id.localeCompare(q.id));
  const y = [...(b ?? [])].sort((p, q) => p.id.localeCompare(q.id));
  return x.length === y.length && x.every((o, i) => o.id === y[i]?.id && o.value === y[i]?.value);
};

export const sameSelection = (a: ModelSelection, b: ModelSelection): boolean =>
  a.instanceId === b.instanceId && a.model === b.model && sameOptions(a.options, b.options);

// ---------------------------------------------------------------------------------------------------------------
// Writers: a field goes on a frame only when the host runs the policy (an older host ignores it and would run the
// thread's own model, the very silent switch B1 forbids).

/** The consent a person gives when a backup or one reply leaves the bot's provider. */
export function providerConsent(
  fromProvider: string,
  selection: ModelSelection,
  scope: "bot_fallback" | "one_reply",
  now: Date,
): PolicyConsent {
  return { fromProvider, selection, consentedAt: now.toISOString(), scope };
}

/** `send_input.modelOverride` for one reply; another provider needs the person's one_reply consent. */
export function replyModelOverride(selection: ModelSelection, threadProvider: string, consent?: PolicyConsent): PolicyReplyOverride | null {
  if (selection.instanceId === threadProvider) return { selection };
  if (!consent || consent.scope !== "one_reply" || consent.fromProvider !== threadProvider || !sameSelection(consent.selection, selection)) return null;
  return { selection, consent };
}

/** The extra `send_input` fields: `{ modelOverride }` only on a policy host, else none. */
export function modelOverrideFields(supported: boolean | null, override: PolicyReplyOverride | null | undefined): { modelOverride?: PolicyReplyOverride } {
  return supported === true && override ? { modelOverride: override } : {};
}

/** The extra `update_bot` / `create_bot` fields: `{ approvedFallbacks }` only on a policy host, else none. */
export function approvedFallbacksFields(
  supported: boolean | null,
  list: ReadonlyArray<PolicyApprovedFallback> | undefined,
): { approvedFallbacks?: PolicyApprovedFallback[] } {
  return supported === true && list !== undefined ? { approvedFallbacks: [...list] } : {};
}

/** Why this list of backup models cannot be saved for a bot on `botSelection`, or null (the host checks the same). */
export function approvedFallbacksProblem(
  botSelection: ModelSelection,
  list: ReadonlyArray<PolicyApprovedFallback>,
): "too_many" | "duplicate" | "same_as_bot" | "consent_missing" | null {
  if (list.length > APPROVED_FALLBACKS_LIMIT) return "too_many";
  for (const [i, entry] of list.entries()) {
    if (sameSelection(entry.selection, botSelection)) return "same_as_bot";
    if (list.findIndex((other) => sameSelection(other.selection, entry.selection)) !== i) return "duplicate";
    if (entry.selection.instanceId !== botSelection.instanceId) {
      const c = entry.consent;
      if (!c || c.scope !== "bot_fallback" || c.fromProvider !== botSelection.instanceId || !sameSelection(c.selection, entry.selection)) {
        return "consent_missing";
      }
    }
  }
  return null;
}

// ---------------------------------------------------------------------------------------------------------------
// Readers over a thread's log lines.

interface LineLike {
  readonly type: string;
  readonly [key: string]: unknown;
}

export interface PolicyHeldInput {
  readonly inputId: string;
  readonly text: string;
  /** Files or context the one-reply resend could not carry along, or an input whose line is not loaded (its text is
   * unknown): either way the held inputs cannot be sent again in full, so no one-reply resend is offered. */
  readonly extras: boolean;
}

/** A bot reply the policy refused before anything was sent (`run.finished.modelUnavailable`), still unanswered. */
export interface PolicyRunRefusal {
  readonly runId: string;
  readonly unavailable: PolicyModelUnavailable;
  /** The resend request holding the inputs; null when none was seen (an older line set). */
  readonly requestId: string | null;
  readonly inputs: ReadonlyArray<PolicyHeldInput>;
}

export interface PolicyThreadFacts {
  /** `run.accepted.actualExecution` by run id. */
  readonly executions: ReadonlyMap<string, PolicyActualExecution>;
  /** The last assistant message of each run, where its execution caption goes. */
  readonly lastReplyByRun: ReadonlyMap<string, string>;
  /** The newest run's refusal while its resend request is open and no later run started; else null. */
  readonly refusal: PolicyRunRefusal | null;
}

const EMPTY_FACTS: PolicyThreadFacts = { executions: new Map(), lastReplyByRun: new Map(), refusal: null };

/** What a thread's lines say about the bot model policy. Lines from a host without the policy give empty facts. */
export function policyThreadFacts(lines: ReadonlyArray<object> | null | undefined): PolicyThreadFacts {
  if (!lines || lines.length === 0) return EMPTY_FACTS;
  const executions = new Map<string, PolicyActualExecution>();
  const lastReplyByRun = new Map<string, string>();
  const inputs = new Map<string, PolicyHeldInput>();
  const runInputs = new Map<string, ReadonlyArray<string>>();
  const resendByRun = new Map<string, string>();
  const resolved = new Set<string>();
  let latestRun: string | null = null;
  let candidate: { runId: string; unavailable: PolicyModelUnavailable } | null = null;
  for (const raw of lines) {
    const line = raw as LineLike;
    switch (line.type) {
      case "input.accepted":
        if (nonEmpty(line.inputId) && typeof line.text === "string") {
          const extras = (Array.isArray(line.attachments) && line.attachments.length > 0) || (Array.isArray(line.contextRecords) && line.contextRecords.length > 0);
          inputs.set(line.inputId, { inputId: line.inputId, text: line.text, extras });
        }
        break;
      case "run.started":
        if (nonEmpty(line.runId)) {
          latestRun = line.runId;
          runInputs.set(line.runId, Array.isArray(line.inputIds) ? line.inputIds.filter(nonEmpty) : []);
        }
        break;
      case "run.accepted": {
        const execution = nonEmpty(line.runId) ? parseActualExecution(line.actualExecution) : null;
        if (execution && nonEmpty(line.runId)) executions.set(line.runId, execution);
        break;
      }
      case "item.completed": {
        const item = line.item;
        if (nonEmpty(line.runId) && isRecord(item) && item.type === "assistant_message" && nonEmpty(item.id)) lastReplyByRun.set(line.runId, item.id);
        break;
      }
      case "run.finished": {
        const unavailable = nonEmpty(line.runId) ? parseModelUnavailable(line.modelUnavailable) : null;
        if (unavailable && nonEmpty(line.runId)) candidate = { runId: line.runId, unavailable };
        else if (candidate && line.runId === candidate.runId) candidate = null;
        break;
      }
      case "request.opened":
        if (line.kind === "resend" && nonEmpty(line.runId) && nonEmpty(line.requestId)) resendByRun.set(line.runId, line.requestId);
        break;
      case "request.resolved":
        if (nonEmpty(line.requestId)) resolved.add(line.requestId);
        break;
      default:
        break;
    }
  }
  let refusal: PolicyRunRefusal | null = null;
  if (candidate && candidate.runId === latestRun) {
    const requestId = resendByRun.get(candidate.runId) ?? null;
    if (requestId === null || !resolved.has(requestId)) {
      // Every held input, including one whose input.accepted line is outside the loaded history (paged or bounded):
      // that one counts as not resendable, so the hold is never dropped for a subset of what it holds.
      const held = (runInputs.get(candidate.runId) ?? []).map((id) => inputs.get(id) ?? { inputId: id, text: "", extras: true });
      refusal = { runId: candidate.runId, unavailable: candidate.unavailable, requestId, inputs: held };
    }
  }
  if (executions.size === 0 && refusal === null) return EMPTY_FACTS;
  return { executions, lastReplyByRun, refusal };
}

// ---------------------------------------------------------------------------------------------------------------
// What a reply ran on: confirmed facts only.

export interface ConfirmedExecution {
  /** The model a driver confirmed; never `requested.model`. */
  readonly model: string | null;
  readonly provider: string | null;
  readonly machine: string | null;
  readonly fallback: "approved_fallback" | "reply_override" | null;
}

export function confirmedExecution(execution: PolicyActualExecution): ConfirmedExecution {
  const kind = execution.fallbackReason?.kind;
  return {
    model: execution.model.status === "confirmed" ? execution.model.value : null,
    provider: execution.provider.status === "confirmed" ? execution.provider.value : null,
    machine: execution.machine.status === "confirmed" ? execution.machine.value : null,
    fallback: kind === "approved_fallback" ? "approved_fallback" : kind === "reply_override" ? "reply_override" : null,
  };
}

/**
 * The caption parts under a reply: the confirmed model (or, without it, the confirmed provider), then the confirmed
 * machine. Unknown facts are left out, never filled from what was requested. Empty when nothing is confirmed.
 */
export function executionCaptionParts(
  execution: PolicyActualExecution,
  label: { readonly provider: (instanceId: string) => string; readonly machine: (nodeId: string) => string },
): string[] {
  const c = confirmedExecution(execution);
  const parts: string[] = [];
  if (c.model !== null) parts.push(c.model);
  else if (c.provider !== null) parts.push(label.provider(c.provider));
  if (c.machine !== null) parts.push(label.machine(c.machine));
  return parts;
}

// ---------------------------------------------------------------------------------------------------------------
// The inline dock above a bot's composer: one verified cause, one action.

export type ModelDockCause =
  | { readonly kind: "checking" }
  | { readonly kind: "machine_offline"; readonly machineName: string | null; readonly lastCheckedAt: string | null }
  | { readonly kind: "refusal"; readonly unavailable: PolicyModelUnavailable };

export type ModelDockAction =
  | "sign_in"
  | "setup_guide"
  | "use_for_reply"
  | "view_models"
  | "choose_chat_model"
  | "bot_settings"
  | "reconnect_machine"
  | "check_again";

export interface ModelDockPlan {
  /** Which copy the surface shows. `refusal_other` is a reason this build does not know. */
  readonly variant: PolicyRefusalReason | "checking" | "machine_offline" | "refusal_other";
  readonly primary: ModelDockAction | null;
  readonly secondary: ModelDockAction | null;
  /** True while nothing should go out from the composer (the draft stays in it). */
  readonly holdsDraft: boolean;
}

/**
 * The dock's plan. `canOverride`: the host runs the policy and a same-provider model is there to use for one reply.
 * `hasMachine`: the bot is pinned to a machine this surface can ask to reconnect.
 */
export function modelDockPlan(cause: ModelDockCause, ctx: { readonly canOverride: boolean; readonly hasMachine: boolean }): ModelDockPlan {
  if (cause.kind === "checking") return { variant: "checking", primary: "check_again", secondary: null, holdsDraft: true };
  if (cause.kind === "machine_offline") {
    return { variant: "machine_offline", primary: ctx.hasMachine ? "reconnect_machine" : "check_again", secondary: null, holdsDraft: true };
  }
  const reason = cause.unavailable.reason;
  switch (reason) {
    case "unauthenticated":
      return { variant: "unauthenticated", primary: "sign_in", secondary: null, holdsDraft: false };
    case "not_installed":
      return { variant: "not_installed", primary: "setup_guide", secondary: null, holdsDraft: false };
    case "model_unavailable":
    case "options_unsupported": {
      const variant = reason === "model_unavailable" ? "model_unavailable" : "options_unsupported";
      return ctx.canOverride
        ? { variant, primary: "use_for_reply", secondary: "view_models", holdsDraft: false }
        : { variant, primary: "view_models", secondary: null, holdsDraft: false };
    }
    case "worker_only_model":
      return { variant: "worker_only_model", primary: "choose_chat_model", secondary: null, holdsDraft: false };
    case "cross_provider_unsupported":
      return { variant: "cross_provider_unsupported", primary: "bot_settings", secondary: null, holdsDraft: false };
    case "offline":
      // The provider is turned off on the machine or its last check failed (C1b ModelUnavailableReason::Offline): the
      // machine itself may be fine, so the action is a fresh check, never Reconnect machine.
      return { variant: "offline", primary: "check_again", secondary: null, holdsDraft: false };
    case "unknown":
      return { variant: "unknown", primary: "check_again", secondary: null, holdsDraft: true };
    default:
      return { variant: "refusal_other", primary: "view_models", secondary: null, holdsDraft: false };
  }
}

/**
 * Models one reply may use instead of the refused one, same provider only (another provider is refused as
 * `cross_provider_unsupported` today): the bot's approved backups on that provider first, then the provider's other
 * models, and for `options_unsupported` the same model without the options it does not offer.
 */
export function replyOverrideCandidates(
  unavailable: PolicyModelUnavailable,
  approved: ReadonlyArray<PolicyApprovedFallback>,
  catalogModels: ReadonlyArray<string>,
): ModelSelection[] {
  const refused = unavailable.selection;
  const out: ModelSelection[] = [];
  const add = (s: ModelSelection) => {
    if (s.instanceId !== refused.instanceId || sameSelection(s, refused)) return;
    if (out.some((o) => sameSelection(o, s))) return;
    out.push(s);
  };
  if (unavailable.reason === "options_unsupported") {
    const drop = new Set(unavailable.unsupportedOptions ?? []);
    const kept = (refused.options ?? []).filter((o) => !drop.has(o.id));
    add(kept.length > 0 ? { instanceId: refused.instanceId, model: refused.model, options: kept } : { instanceId: refused.instanceId, model: refused.model });
  }
  for (const entry of approved) add(entry.selection);
  if (unavailable.reason === "model_unavailable") {
    for (const model of catalogModels) if (model !== refused.model) add({ instanceId: refused.instanceId, model });
  }
  return out;
}
