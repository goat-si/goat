// Where Google content goes when a bot answers, and which of the owner's rules applies (2026-12-23). The host decides
// (googleAiTransfer in the connectors snapshot) and this window obeys. A personal plan may train on what it receives, so
// the person confirms they turned that off. The free Gemini API is refused. API and company plans need a plain agreement,
// and a model on this computer sends nothing out. Without a clear answer from the host the fuller question is asked.
// This is the disclosure only. The host's own guard on Google data is separate.
import type { ModelSelection } from "@goat2/contracts-rs";
import type { ServerProviderEntry } from "../providers/wire.ts";

export type AiTransferRule = "personal" | "commercial" | "local" | "blocked";

/** Why Google data may not go to this AI. Only free_gemini is about a free Gemini key: the others never say so. */
export type AiBlockReason = "free_gemini" | "antigravity_personal" | "provider_policy" | "gemini_key_possible" | "unknown";

export interface AiTransfer {
  readonly rule: AiTransferRule;
  /** Set exactly when the rule is "blocked". */
  readonly blocked: AiBlockReason | null;
  /** The host keeps the agreement and enforces it. False: a host from before that, so only this window asks. */
  readonly hostDecides: boolean;
  /** The AI as people call it, and the company the content goes to. Null: this window does not know yet. */
  readonly name: string | null;
  readonly company: string | null;
  /** The provider's own page about turning model training off. Null when GOAT has none it checked. */
  readonly trainingHelpUrl: string | null;
  /** Changes when the AI, its account or its plan changes: the person is asked again. Null: cannot be told. */
  readonly fingerprint: string | null;
  /** The exact provider whose Gemini key the person may declare paid, sent back as the host named it; null when the host takes no such statement. */
  readonly paidKeyProvider: string | null;
}

interface Maker { readonly name: string; readonly company: string; readonly help: string | null }

// Help pages opened and checked on 2026-12-23.
const MAKERS: Readonly<Record<string, Maker>> = {
  codex: { name: "ChatGPT", company: "OpenAI", help: "https://help.openai.com/en/articles/7730893-data-controls-in-chatgpt" },
  claudeAgent: { name: "Claude", company: "Anthropic", help: "https://privacy.claude.com/en/articles/12109829-how-do-i-change-my-model-improvement-privacy-settings" },
  antigravity: { name: "Gemini", company: "Google", help: "https://antigravity.google/docs/settings/" },
  grok: { name: "Grok", company: "xAI", help: null },
  cursor: { name: "Cursor", company: "Cursor", help: null },
};

const GEMINI_MODEL = /gemini|(^|\/)google\//i;

const POLICY_RULE: Readonly<Record<string, AiTransferRule>> = {
  personal_plan_confirm: "personal",
  free_gemini_blocked: "blocked",
  commercial_or_api_confirm: "commercial",
  local_only: "local",
};

const BLOCK_REASON: Readonly<Record<string, AiBlockReason>> = {
  gemini_api_key_unverified_billing: "free_gemini",
  antigravity_personal_telemetry_unverified: "antigravity_personal",
  unverified_provider_training_policy: "provider_policy",
  gemini_key_not_ruled_out: "gemini_key_possible",
  unknown_provider_or_plan: "unknown",
};

/** The host's answer for one AI. Read by hand: a host before it sends nothing, a later one may send more. */
export interface HostAiTransfer {
  readonly policy: string;
  /** The kind of provider ("codex"), and the exact one set up on this computer. */
  readonly providerId: string | null;
  readonly providerInstanceId: string | null;
  readonly planTier: string | null;
  readonly fingerprint: string | null;
  readonly reason: string | null;
  readonly canAttestPaidGeminiKey: boolean;
}

function parseState(raw: unknown): HostAiTransfer | null {
  if (raw === null || typeof raw !== "object") return null;
  const { policy, providerId, providerInstanceId, planTier, fingerprint, reason, canAttestPaidGeminiKey } = raw as Record<string, unknown>;
  const text = (value: unknown) => (typeof value === "string" && value !== "" ? value : null);
  return typeof policy === "string" ? { policy, providerId: text(providerId), providerInstanceId: text(providerInstanceId), planTier: text(planTier), fingerprint: text(fingerprint), reason: text(reason), canAttestPaidGeminiKey: canAttestPaidGeminiKey === true } : null;
}

const at = (map: unknown, key: string | null | undefined): unknown =>
  key && map !== null && typeof map === "object" && Object.hasOwn(map, key) ? (map as Record<string, unknown>)[key] : undefined;

const UNREADABLE: HostAiTransfer = { policy: "unknown", providerId: null, providerInstanceId: null, planTier: null, fingerprint: null, reason: null, canAttestPaidGeminiKey: false };

/**
 * What the snapshot says for this bot, else for the provider it uses, else for this computer. The computer's answer is about
 * its own default AI, so it says nothing about a bot that uses another one. An answer that cannot be read, or is about
 * another AI, leaves nothing to agree to: the question shows and the host's part of it stays unanswered.
 */
export function hostAiTransfer(snapshot: unknown, botId: string | null, instanceId: string | null = null): HostAiTransfer | null {
  if (snapshot === null || typeof snapshot !== "object") return null;
  const { googleAiTransfer, googleAiTransferPerBot, googleAiTransferPerProvider } = snapshot as Record<string, unknown>;
  const own = at(googleAiTransferPerBot, botId) ?? at(googleAiTransferPerProvider, instanceId);
  const read = parseState(own);
  if (read !== null) return read;
  const shared = parseState(googleAiTransfer);
  if (shared === null) return own === undefined && (googleAiTransfer === undefined || googleAiTransfer === null) ? null : UNREADABLE;
  if (own !== undefined) return UNREADABLE;
  // A refusal that does not name its AI still refuses. Only one about another AI says nothing here.
  const unnamedRefusal = shared.providerInstanceId === null && POLICY_RULE[shared.policy] === "blocked";
  return instanceId === null || shared.providerInstanceId === instanceId || unnamedRefusal ? shared : UNREADABLE;
}

/** A lighter rule counts only when the host also says which AI and plan it is about. */
function hostRule(host: HostAiTransfer): AiTransferRule {
  const rule = POLICY_RULE[host.policy] ?? "personal";
  return (rule === "commercial" || rule === "local") && (host.providerId === null || host.planTier === null) ? "personal" : rule;
}

/** FNV-1a, 32 bit: enough to notice a change, and an account address cannot be read back from storage. */
function hash(text: string): string {
  let value = 0x811c9dc5;
  for (let i = 0; i < text.length; i += 1) value = Math.imul(value ^ text.charCodeAt(i), 0x01000193) >>> 0;
  return value.toString(16);
}

export function aiTransfer(host: HostAiTransfer | null, selection: ModelSelection | null | undefined, entries: readonly ServerProviderEntry[] | null): AiTransfer {
  const wanted = host?.providerInstanceId ?? host?.providerId ?? selection?.instanceId ?? null;
  const entry = entries?.find((candidate) => candidate.instanceId === wanted) ?? entries?.find((candidate) => candidate.driver === wanted) ?? null;
  const maker = MAKERS[entry?.driver ?? host?.providerId ?? wanted ?? ""];
  const name = maker?.name ?? entry?.displayName ?? null;
  const who = { name, company: maker?.company ?? name, trainingHelpUrl: maker?.help ?? null };
  if (host !== null) {
    const rule = hostRule(host);
    // A reason this window does not know is still a refusal, said without guessing which one.
    const blocked = rule === "blocked" ? BLOCK_REASON[host.reason ?? ""] ?? "unknown" : null;
    const canAttest = blocked === "free_gemini" && host.canAttestPaidGeminiKey && host.fingerprint !== null;
    return { ...who, rule, blocked, hostDecides: true, fingerprint: host.fingerprint, paidKeyProvider: canAttest ? host.providerInstanceId : null };
  }
  const old = { ...who, hostDecides: false, paidKeyProvider: null };
  if (entry === null) return { ...old, rule: "personal", blocked: null, fingerprint: null };
  // A host that sends no rule yet: still never offer to send Google data to a Gemini key, which may be a free one.
  const auth = entry.probe.auth;
  const geminiModel = GEMINI_MODEL.test(selection?.model ?? "");
  const blocked = auth.source === "byok_api_key" && (entry.driver === "antigravity" || geminiModel) ? "free_gemini"
    // These run models with keys they keep themselves, so the kind of key cannot be read here.
    : geminiModel && (entry.driver === "opencode" || entry.driver === "pi") ? "gemini_key_possible" : null;
  return {
    ...old,
    blocked,
    rule: blocked === null ? "personal" : "blocked",
    fingerprint: hash([entry.driver, entry.instanceId, auth.source ?? "", auth.planTier ?? "", auth.label ?? "", auth.email ?? "", auth.workspaceId ?? ""].join("|")),
  };
}

const STORAGE_KEY = "goat2.googleAiAgreement.v2";
const listeners = new Set<() => void>();

/** Which AI the person agreed to for each Google app, on this device: agreeing for the calendar says nothing about mail. */
function readAgreements(): Record<string, string> {
  try {
    const raw: unknown = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "{}");
    return raw !== null && typeof raw === "object" ? Object.fromEntries(Object.entries(raw).filter((entry): entry is [string, string] => typeof entry[1] === "string")) : {};
  } catch {
    return {};
  }
}

export function agreedFingerprint(appId: string): string | null {
  const agreements = readAgreements();
  return Object.hasOwn(agreements, appId) ? agreements[appId] ?? null : null;
}

/** Null forgets it: the app was disconnected, or the host says it has no agreement. */
export function recordAgreement(appId: string, fingerprint: string | null): void {
  const { [appId]: _previous, ...rest } = readAgreements();
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(fingerprint === null ? rest : { ...rest, [appId]: fingerprint }));
  } catch {
    // Private storage refused: the person is asked again next time.
  }
  for (const listener of listeners) listener();
}

export function subscribeAgreement(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/**
 * Whether a connected Google app has to be confirmed again: another AI, account or plan answers now. When the host cannot
 * tell them apart every new connection asks, and nothing here could settle a repeated question.
 */
export function needsNewAgreement(ai: AiTransfer, agreed: string | null): boolean {
  return ai.rule === "blocked" || (ai.rule !== "local" && ai.fingerprint !== null && ai.fingerprint !== agreed);
}

/** Whether signing in again has to go through the question first. An AI that cannot be told apart is asked every time. */
export function asksBeforeSignIn(ai: AiTransfer, agreed: string | null): boolean {
  return needsNewAgreement(ai, agreed) || (ai.rule !== "local" && ai.fingerprint === null);
}
