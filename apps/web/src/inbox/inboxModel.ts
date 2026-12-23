// Pure inbox view-model helpers: category classification, search/filter, decision/approval/question
// payload enrichment (merging SubscribeInbox with live watched thread data), and host command submission.
import { previewPrefix } from "@goat2/client/goat-bot-preview-text";
import { CODEX_HOOKS_REQUEST_SUMMARY_PREFIX } from "@goat2/client";
import { inboxRequestKind, matchOpenRequest } from "@goat2/client/inbox-requests";
import type { DecisionItem as HostDecisionItem, MachineRef } from "@goat2/contracts-rs";
import type { DecisionItem } from "../lib/decisionInboxAtoms";
import type { HostClient } from "../host/client.ts";
import { threadKeyParts } from "../host/threadIdentity.ts";
import { webT, type WebTranslationKey } from "../i18n/index.ts";
import {
  DECISION_QUESTION_ID,
  HANDOFF_QUESTION_ID,
  RESEND_QUESTION_ID,
  SECRET_QUESTION_ID,
  SIGNIN_QUESTION_ID,
  type Goat2OpenRequest,
} from "../dock/requests.ts";
import {
  hasAuthoritativeHostRequestId,
  hostInboxItemForDecision,
  hostInboxItemForPending,
  hostInboxMachineForThread,
  type InboxCardRow,
} from "./feed.ts";
import {
  currentGoat2InboxPort,
  type Goat2InboxResolve,
  type Goat2InboxSource,
} from "./source.ts";

export type InboxFilter = "all" | "decisions" | "approvals" | "questions";
export type WebTranslate = (
  key: WebTranslationKey,
  vars?: Readonly<Record<string, string | number>>,
) => string;

export type InboxEntry =
  | { readonly kind: "item"; readonly key: string; readonly item: DecisionItem }
  | { readonly kind: "card"; readonly key: string; readonly row: InboxCardRow };

export interface InboxItemMeta {
  readonly threadId: string;
  readonly requestId: string;
  readonly machine: MachineRef | undefined;
  readonly hostItem: HostDecisionItem | undefined;
  readonly truncated: boolean;
}

export interface InboxDecisionOption {
  readonly id: string;
  readonly label: string;
  readonly description: string;
  readonly recommended: boolean;
}

export interface InboxDecisionView {
  readonly requestId: string;
  readonly title: string;
  readonly context: string;
  readonly requiredProfile: string | null;
  readonly options: ReadonlyArray<InboxDecisionOption>;
  readonly recommendedId: string | null;
  readonly allowFreeText: boolean;
  readonly truncated: boolean;
}

const KIND_LABEL_KEY: Record<DecisionItem["kind"], WebTranslationKey> = {
  approval: "inbox.kind.approval",
  user_input: "inbox.kind.question",
  decision: "inbox.kind.decision",
  handoff: "inbox.kind.handoff",
};

const DOCK_QUESTION_LABEL_KEY: Record<string, WebTranslationKey> = {
  [DECISION_QUESTION_ID]: "inbox.kind.decision",
  [RESEND_QUESTION_ID]: "inbox.kind.resend",
  [SIGNIN_QUESTION_ID]: "inbox.kind.signin",
  [SECRET_QUESTION_ID]: "inbox.kind.secret",
  [HANDOFF_QUESTION_ID]: "inbox.kind.handoff",
};

export function decisionAge(createdAt: string, t: WebTranslate, nowMs: number = Date.now()): string {
  const timestamp = Date.parse(createdAt);
  if (!Number.isFinite(timestamp)) return t("inbox.age.unknown");
  const minutes = Math.max(0, Math.floor((nowMs - timestamp) / 60000));
  if (minutes === 0) return t("inbox.age.justNow");
  if (minutes < 60) return t("inbox.age.minutes", { count: minutes });
  if (minutes < 1440) return t("inbox.age.hours", { count: Math.floor(minutes / 60) });
  return t("inbox.age.days", { count: Math.floor(minutes / 1440) });
}

export function itemKindLabel(item: DecisionItem, t: WebTranslate): string {
  // The Codex engine's hook trust notice: its own kind, or its summary on a plain permission (another machine's item).
  // A label only: the detail checks the request kind before it offers hook actions.
  if (item.kind === "approval") {
    const kind: string = item.request.requestKind;
    if (kind === "codex-hooks" || (kind === "permission" && item.request.detail?.startsWith(CODEX_HOOKS_REQUEST_SUMMARY_PREFIX))) {
      return t("inbox.kind.codexHooks");
    }
  }
  if (item.kind === "user_input" && item.request.questions.length === 1) {
    const firstQuestion = item.request.questions[0];
    const key = firstQuestion ? DOCK_QUESTION_LABEL_KEY[firstQuestion.id] : undefined;
    if (key) return t(key);
  }
  return t(KIND_LABEL_KEY[item.kind]);
}

export function itemSummary(item: DecisionItem, t: WebTranslate): string {
  if (item.kind === "approval") {
    return item.request.detail ?? item.request.reason ?? t("inbox.kind.approval");
  }
  if (item.kind === "user_input") {
    const question = item.request.questions[0]?.question;
    return question === undefined ? t("inbox.kind.question") : previewPrefix(question).split("\n", 1)[0] ?? "";
  }
  if (item.kind === "decision") {
    return item.decision.title;
  }
  return t("inbox.kind.handoff");
}

export function isDecisionItem(item: DecisionItem): boolean {
  if (item.kind === "decision") return true;
  if (item.kind === "user_input" && item.request.questions.length === 1) {
    return item.request.questions[0]?.id === DECISION_QUESTION_ID;
  }
  return false;
}

export function classifyInboxItemCategory(
  item: DecisionItem,
): Exclude<InboxFilter, "all"> {
  if (isDecisionItem(item)) return "decisions";
  if (item.kind === "approval") return "approvals";
  return "questions";
}

export function resolveInboxItemMeta(
  item: DecisionItem,
  source: Goat2InboxSource,
): InboxItemMeta {
  const threadId = item.ref.threadId;
  let hostItem: HostDecisionItem | undefined;
  let requestId: string;
  if (item.kind === "decision") {
    hostItem = hostInboxItemForDecision(source, item.decision.id);
    requestId =
      hostItem?.dock?.requestId ??
      hostItem?.pending?.requestId ??
      item.decision.id;
  } else if (item.kind === "handoff") {
    requestId = item.handoff.handoffId;
    hostItem = hostInboxItemForPending(source, threadId, requestId);
  } else {
    requestId = item.request.requestId;
    hostItem = hostInboxItemForPending(source, threadId, requestId);
  }
  const machine =
    source.cards[threadId]?.machine ??
    hostItem?.machine ??
    hostInboxMachineForThread(source, threadId);
  return {
    threadId,
    requestId,
    machine,
    hostItem,
    truncated: hostItem?.truncated === true,
  };
}

/**
 * The thread's own open request behind an inbox item. Another machine's ask is listed as a summary without a request
 * id, so it is the thread's open request of the same kind: the one the card already shows while it is open, else the
 * newest with the same summary, else the newest (the host lists the thread's newest ask and shortens a long summary).
 * The card shows that request's own words, so an approval or decision is never answered from its summary.
 */
export function liveRequestForItem(
  item: DecisionItem,
  meta: InboxItemMeta,
  open: ReadonlyArray<Goat2OpenRequest>,
  shownRequestId: string | null = null,
): Goat2OpenRequest | null {
  const own = open.find((r) => r.requestId === meta.requestId);
  if (own) return own;
  const { hostItem } = meta;
  if (item.kind === "handoff" || hostItem === undefined || hasAuthoritativeHostRequestId(hostItem)) return null;
  const kind = inboxRequestKind(hostItem.kind ?? "");
  if (kind === null) return null;
  const sameKind = open.filter((request) => request.kind === hostItem.kind);
  const match = matchOpenRequest(
    { requestId: null, kind, words: [hostItem.title] },
    sameKind.map((request) => ({ requestId: request.requestId, kind, texts: [request.summary], request })),
    shownRequestId,
  );
  return match?.request ?? null;
}

export function cardRowCategory(
  row: InboxCardRow,
  source: Goat2InboxSource,
): Exclude<InboxFilter, "all"> | null {
  const kind = source.cards[row.key]?.needsYou?.kind;
  if (kind === "decision") return "decisions";
  if (kind === "approval") return "approvals";
  if (kind === "question" || kind === "signin" || kind === "secret" || kind === "handoff" || kind === "resend") {
    return "questions";
  }
  return null;
}

export interface InboxFilterCounts {
  readonly all: number;
  readonly decisions: number;
  readonly approvals: number;
  readonly questions: number;
}

export function buildInboxEntries(
  items: ReadonlyArray<DecisionItem>,
  cardRows: ReadonlyArray<InboxCardRow>,
  source: Goat2InboxSource,
  filter: InboxFilter,
  query: string,
  t: WebTranslate,
): {
  readonly entries: ReadonlyArray<InboxEntry>;
  readonly counts: InboxFilterCounts;
  readonly totalRequests: number;
} {
  let decisions = 0;
  let approvals = 0;
  let questions = 0;
  const totalRequests =
    items.length + cardRows.reduce((sum, row) => sum + row.asks, 0);

  for (const item of items) {
    const cat = classifyInboxItemCategory(item);
    if (cat === "decisions") decisions += 1;
    else if (cat === "approvals") approvals += 1;
    else questions += 1;
  }
  for (const row of cardRows) {
    const cat = cardRowCategory(row, source);
    if (cat === "decisions") decisions += 1;
    else if (cat === "approvals") approvals += 1;
    else if (cat === "questions") questions += 1;
  }

  const normalizedQuery = query.trim().toLowerCase();
  const entries: InboxEntry[] = [];

  for (const item of items) {
    const category = classifyInboxItemCategory(item);
    if (filter !== "all" && category !== filter) continue;
    if (normalizedQuery.length > 0) {
      const meta = resolveInboxItemMeta(item, source);
      const card = source.cards[meta.threadId];
      const title = card?.title ?? item.routing.threadTitle ?? "";
      const parentTitle = item.routing.parentTitle ?? "";
      const machineName = meta.machine ? meta.machine.name || meta.machine.nodeId : "";
      const summary = itemSummary(item, t);
      const kindText = itemKindLabel(item, t);
      const contextText =
        item.kind === "decision"
          ? `${item.decision.context} ${item.decision.options.map((o) => `${o.label} ${o.consequence}`).join(" ")}`
          : item.kind === "user_input"
            ? item.request.questions
                .map((q) => `${q.header} ${q.question} ${q.options.map((o) => `${o.label} ${o.description}`).join(" ")}`)
                .join(" ")
            : item.kind === "approval"
              ? `${item.request.detail ?? ""} ${item.request.reason ?? ""}`
              : "";
      const haystack = `${title} ${summary} ${kindText} ${machineName} ${parentTitle} ${contextText}`.toLowerCase();
      if (!haystack.includes(normalizedQuery)) continue;
    }
    entries.push({ kind: "item", key: item.id, item });
  }

  for (const row of cardRows) {
    const category = cardRowCategory(row, source);
    if (filter !== "all" && category !== filter) continue;
    if (normalizedQuery.length > 0) {
      const haystack = `${row.title} ${row.summary} ${row.machineName ?? ""}`.toLowerCase();
      if (!haystack.includes(normalizedQuery)) continue;
    }
    entries.push({ kind: "card", key: `card:${row.key}`, row });
  }

  return {
    entries,
    counts: {
      all: items.length + cardRows.length,
      decisions,
      approvals,
      questions,
    },
    totalRequests,
  };
}

function splitTitleAndContext(text: string): { readonly title: string; readonly context: string } {
  const idx = text.indexOf("\n\n");
  if (idx === -1) return { title: text.trim(), context: "" };
  return {
    title: text.slice(0, idx).trim(),
    context: text.slice(idx + 2).trim(),
  };
}

function extractProfileFromHeader(header: string): string | null {
  const parts = header.split("·");
  if (parts.length < 2) return null;
  const profile = parts.slice(1).join("·").trim();
  return profile.length > 0 ? profile : null;
}

/**
 * Normalizes a decision item from live thread open requests + SubscribeInbox / DecisionItem,
 * preserving full options, descriptions, recommended tag, requiredProfile, and free-text support.
 */
export function extractDecisionView(input: {
  readonly item: DecisionItem;
  readonly meta: InboxItemMeta;
  readonly liveOpen: Goat2OpenRequest | null;
  readonly decisionFreeText?: boolean;
}): InboxDecisionView | null {
  const { item, meta, liveOpen } = input;
  if (!isDecisionItem(item)) return null;

  const liveIsDecision = liveOpen !== null && liveOpen.kind === "decision";
  const allowFreeText = input.decisionFreeText !== false;

  if (liveIsDecision) {
    const rawOptions = liveOpen.options ?? [];
    const recommendedId = liveOpen.recommended ?? null;
    const requiredProfile =
      typeof liveOpen.requiredProfile === "string" && liveOpen.requiredProfile.trim().length > 0
        ? liveOpen.requiredProfile.trim()
        : item.kind === "decision" && item.decision.requiredProfile.trim().length > 0
          ? item.decision.requiredProfile.trim()
          : null;
    return {
      requestId: liveOpen.requestId,
      title: liveOpen.summary.trim(),
      context: (liveOpen.context ?? "").trim(),
      requiredProfile,
      options: rawOptions.map((o) => ({
        id: o.id,
        label: o.label,
        description: o.consequence,
        recommended: recommendedId === o.id,
      })),
      recommendedId,
      allowFreeText,
      truncated: false,
    };
  }

  if (item.kind === "decision") {
    const d = item.decision;
    const recommendedId = d.recommended ?? meta.hostItem?.recommended ?? null;
    const sourceOptions =
      d.options.length > 0
        ? d.options
        : (meta.hostItem?.options ?? []);
    const requiredProfile =
      d.requiredProfile.trim().length > 0 ? d.requiredProfile.trim() : null;
    return {
      requestId: meta.requestId,
      title: d.title.trim(),
      context: d.context.trim(),
      requiredProfile,
      options: sourceOptions.map((o) => ({
        id: o.id,
        label: o.label,
        description: o.consequence,
        recommended: recommendedId === o.id,
      })),
      recommendedId,
      allowFreeText,
      truncated: meta.truncated,
    };
  }

  if (item.kind === "user_input") {
    const q = item.request.questions[0];
    if (!q || q.id !== DECISION_QUESTION_ID) return null;
    const { title, context } = splitTitleAndContext(q.question);
    const recommendedSuffix = webT("dock.decision.recommended", { consequence: "" }).trim();
    const recommendedId = meta.hostItem?.recommended ?? null;
    const options: InboxDecisionOption[] = q.options.map((o) => {
      const id = o.value ?? o.label;
      let description = o.description ?? "";
      let recommended = recommendedId === id;
      if (!recommended && recommendedSuffix.length > 0 && description.endsWith(recommendedSuffix)) {
        recommended = true;
        description = description.slice(0, description.length - recommendedSuffix.length).trim();
      } else if (recommended && recommendedSuffix.length > 0 && description.endsWith(recommendedSuffix)) {
        description = description.slice(0, description.length - recommendedSuffix.length).trim();
      }
      return { id, label: o.label, description, recommended };
    });
    return {
      requestId: item.request.requestId,
      title,
      context,
      requiredProfile: extractProfileFromHeader(q.header),
      options,
      recommendedId: options.find((o) => o.recommended)?.id ?? recommendedId,
      allowFreeText,
      truncated: meta.truncated,
    };
  }

  return null;
}

export function nextSelectionAfterResolve(
  entries: ReadonlyArray<InboxEntry>,
  resolvedKey: string,
): string | null {
  const index = entries.findIndex((entry) => entry.key === resolvedKey);
  if (index === -1) return entries[0]?.key ?? null;
  const remaining = entries.filter((entry) => entry.key !== resolvedKey);
  if (remaining.length === 0) return null;
  return remaining[Math.min(index, remaining.length - 1)]?.key ?? null;
}

export async function resolveInboxSubmission(input: {
  readonly threadId: string;
  readonly requestId: string;
  readonly machine: MachineRef | undefined;
  readonly body:
    | { readonly outcome: string }
    | { readonly outcome: "answered"; readonly answers: Record<string, string | string[]> }
    | { readonly outcome: "answered"; readonly text: string }
    | { readonly outcome: "decided"; readonly optionId: string };
  readonly hostClient: HostClient | null;
  readonly t: WebTranslate;
}): Promise<{ readonly ok: true } | { readonly ok: false; readonly message: string }> {
  const { threadId, requestId, machine, body, hostClient, t } = input;
  const port = currentGoat2InboxPort();
  if (port !== null) {
    const payload = { threadId, requestId, ...body } as Goat2InboxResolve;
    return port.resolve(payload);
  }
  if (hostClient !== null && typeof hostClient.command === "function") {
    const command = {
      type: "resolve_request" as const,
      threadId,
      requestId,
      ...body,
      ...(machine ? { machine } : {}),
    } as Parameters<HostClient["command"]>[0];
    const result = await hostClient.command(command);
    if (result.ok) return { ok: true };
    const remote = machine ?? hostClient.getSnapshot().state.cards[threadId]?.machine;
    if (result.error?.reason === "remote_outdated" && (remote || threadKeyParts(threadId))) {
      return {
        ok: false,
        message: t("inbox.updateRemote", {
          machine: remote?.name || remote?.nodeId || threadKeyParts(threadId)?.nodeId || "",
        }),
      };
    }
    return {
      ok: false,
      message: result.error?.message ?? t("inbox.error.submitFailed"),
    };
  }
  return { ok: false, message: t("inbox.error.notConnected") };
}
