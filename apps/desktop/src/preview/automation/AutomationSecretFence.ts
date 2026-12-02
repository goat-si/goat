// Post-fill secret fence (R1-P1-1), host-only secret/login/card fill actions (S2-01 + R1-P2-1),
// and observation draft filtering (S2-04) extracted to keep AutomationPorts.ts and AutomationActions.ts < 950 lines.
import { createHash } from "node:crypto";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import {
  deadlineClock,
  refusal,
  type AgentTabRef,
  type AutomationPort,
  type AutomationRefusal,
  type FillDeliveryResult,
} from "./AutomationPort.ts";
import type { ActionContext } from "./AutomationActions.ts";

const MAX_FILLED_SECRETS_PER_THREAD = 256;

const INTERACTIVE_ROLES: ReadonlySet<string> = new Set([
  "button",
  "link",
  "textbox",
  "searchbox",
  "combobox",
  "checkbox",
  "radio",
  "switch",
  "slider",
  "spinbutton",
  "tab",
  "menuitem",
  "menuitemcheckbox",
  "menuitemradio",
  "option",
  "treeitem",
  "gridcell",
]);

export function filterDraftElements<
  T extends {
    readonly backendNodeId: number;
    readonly parentBackendNodeId: number | null;
    readonly role: string;
    readonly field?: unknown;
    readonly href?: string;
    readonly states?: ReadonlyArray<string>;
    readonly sensitive?: boolean;
    readonly omitted?: string;
  },
>(
  elements: ReadonlyArray<T>,
  opts: { readonly scopeNodeId?: number | null; readonly interactiveOnly?: boolean; readonly fullPage?: boolean },
): ReadonlyArray<T> {
  let out = elements;
  if (opts.scopeNodeId !== undefined) {
    if (opts.scopeNodeId === null) {
      out = [];
    } else {
      const childrenByParent = new Map<number, number[]>();
      for (const el of out) {
        if (el.parentBackendNodeId !== null) {
          const list = childrenByParent.get(el.parentBackendNodeId);
          if (list) list.push(el.backendNodeId);
          else childrenByParent.set(el.parentBackendNodeId, [el.backendNodeId]);
        }
      }
      const allowed = new Set<number>([opts.scopeNodeId]);
      const stack = [opts.scopeNodeId];
      while (stack.length > 0) {
        const current = stack.pop();
        if (current === undefined) continue;
        const children = childrenByParent.get(current);
        if (!children) continue;
        for (const childId of children) {
          if (!allowed.has(childId)) {
            allowed.add(childId);
            stack.push(childId);
          }
        }
      }
      out = out.filter((el) => allowed.has(el.backendNodeId));
    }
  }
  if (opts.interactiveOnly === true) {
    out = out.filter(
      (el) =>
        el.sensitive === true ||
        el.omitted === "sensitive" ||
        INTERACTIVE_ROLES.has(el.role) ||
        el.field !== undefined ||
        el.href !== undefined ||
        (el.states?.includes("pointer") ?? false) ||
        (el.states?.includes("focused") ?? false),
    );
  }
  if (opts.fullPage === false) {
    out = out.filter((el) => !(el.states?.includes("offscreen") ?? false));
  }
  return out;
}

export interface SecretFenceEntry {
  readonly threadKey: string;
  readonly origin: string;
  readonly surfaceGeneration: number;
}

export interface SecretFence {
  recordFill(input: {
    readonly runtimeTabId: string;
    readonly threadKey: string;
    readonly origin: string;
    readonly surfaceGeneration: number;
    readonly secrets: ReadonlyArray<string>;
  }): void;
  onTabReset(runtimeTabId: string): void;
  isFenced(runtimeTabId: string, threadKey: string, liveOrigin: string | null, currentSurfaceGeneration: number): boolean;
  secretsForThread(threadKey: string): ReadonlyArray<string>;
  clear(): void;
}

/** Tracks active post-fill fences per tab and per (threadKey, origin) plus bounded filled secrets per thread. */
export function createSecretFence(): SecretFence {
  const tabFences = new Map<string, SecretFenceEntry>();
  const threadSecrets = new Map<string, Set<string>>();

  return {
    recordFill(input): void {
      tabFences.set(input.runtimeTabId, {
        threadKey: input.threadKey,
        origin: input.origin,
        surfaceGeneration: input.surfaceGeneration,
      });
      if (input.secrets.length > 0) {
        let set = threadSecrets.get(input.threadKey);
        if (!set) {
          set = new Set();
          threadSecrets.set(input.threadKey, set);
        }
        for (const secret of input.secrets) {
          if (secret.length === 0) continue;
          set.delete(secret);
          set.add(secret);
          while (set.size > MAX_FILLED_SECRETS_PER_THREAD) {
            const oldest = set.values().next().value;
            if (typeof oldest === "string") set.delete(oldest);
            else break;
          }
        }
      }
    },
    onTabReset(runtimeTabId: string): void {
      tabFences.delete(runtimeTabId);
    },
    isFenced(runtimeTabId: string, threadKey: string, liveOrigin: string | null, currentSurfaceGeneration: number): boolean {
      const own = tabFences.get(runtimeTabId);
      if (own !== undefined) {
        if (own.surfaceGeneration === currentSurfaceGeneration) return true;
        tabFences.delete(runtimeTabId);
      }
      if (liveOrigin !== null) {
        for (const entry of tabFences.values()) {
          if (entry.threadKey === threadKey && entry.origin === liveOrigin) return true;
        }
      }
      return false;
    },
    secretsForThread(threadKey: string): ReadonlyArray<string> {
      const set = threadSecrets.get(threadKey);
      return set ? [...set] : [];
    },
    clear(): void {
      tabFences.clear();
      threadSecrets.clear();
    },
  };
}

export function liveOriginOf(state: DesktopPreviewTabState, fallbackUrl: string | null): string | null {
  const liveUrl = state.navStatus.kind === "Idle" ? (fallbackUrl ?? "") : state.navStatus.url;
  try {
    const origin = new URL(liveUrl).origin;
    return origin === "null" ? null : origin;
  } catch {
    return null;
  }
}

function checkLiveOrigin(state: DesktopPreviewTabState, fallbackUrl: string | null, expectedOrigin: string): AutomationRefusal | null {
  const actualOrigin = liveOriginOf(state, fallbackUrl);
  if (actualOrigin === null || actualOrigin !== expectedOrigin) {
    return refusal("origin_mismatch", "The live tab origin does not match the requested origin.");
  }
  return null;
}

const hashSecret = (parts: ReadonlyArray<string>): string =>
  createHash("sha256").update(parts.join("\u0000")).digest("hex");

function mapFillStatus(
  status: "ok" | "field_mismatch" | "origin_mismatch" | "devtools_open" | "unavailable" | null,
  tabId: string,
): AutomationRefusal | null {
  if (status === "ok") return null;
  if (status === "origin_mismatch") return refusal("origin_mismatch", "The target element's frame origin does not match the secret's bound origin.");
  if (status === "field_mismatch") return refusal("field_mismatch", "The target element does not match the requested secret control.");
  if (status === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
  if (status === null) return refusal("tab_closed", `Tab ${tabId} has no live page.`);
  return refusal("unavailable", "The secret fill could not be completed; try again.");
}

export function createSecretFillActions(
  ctx: ActionContext,
): Pick<AutomationPort, "fillSecret" | "fillLogin" | "fillCard"> {
  return {
    async fillSecret(requestId, ref, target, value) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      const fillKind = target.kind ?? "secret";
      if (
        typeof target.origin !== "string" ||
        target.origin.length === 0 ||
        typeof value !== "string" ||
        value.length === 0 ||
        (fillKind !== "secret" && fillKind !== "one_time_code") ||
        (target.backendNodeId !== undefined && (!Number.isSafeInteger(target.backendNodeId) || target.backendNodeId <= 0))
      ) {
        return refusal("params_not_allowed", "fill_secret requires a valid origin, non-empty secret value, kind, and optional target.");
      }
      const originError = checkLiveOrigin(checked.state, checked.tab.url, target.origin);
      if (originError) return originError;
      if (!ctx.tabs.fillSecretField) return refusal("unavailable", "fill_secret is not wired on this desktop build.");
      if (!ctx.sessions.remember(ctx.threadKey, [value], [])) {
        return refusal("redaction_history_lost", "The masking memory for this thread exceeded its bounds.");
      }
      const fingerprint = `fill_secret|${ref.tabId}|${target.origin}|${fillKind}|${target.backendNodeId ?? "active"}|${hashSecret([value])}`;
      const reservation = ctx.ledger().reserve(requestId, fingerprint);
      if (reservation.kind !== "new") return reservation.receipt;
      if (target.deadlineAt !== undefined && deadlineClock() >= target.deadlineAt) {
        return ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted."));
      }
      const rechecked = ctx.live(ref);
      if ("kind" in rechecked) return ctx.ledger().settle(requestId, rechecked);
      const recheckOrigin = checkLiveOrigin(rechecked.state, rechecked.tab.url, target.origin);
      if (recheckOrigin) return ctx.ledger().settle(requestId, recheckOrigin);
      const record = () =>
        ctx.fence.recordFill({
          runtimeTabId: ref.tabId,
          threadKey: ctx.threadKey,
          origin: target.origin,
          surfaceGeneration: rechecked.tab.surfaceGeneration,
          secrets: [value],
        });
      try {
        const status = await ctx.tabs.fillSecretField(ref.tabId, target.backendNodeId, value, target.origin, fillKind);
        if (status === "ok" || status === "unavailable") record();
        const mapped = mapFillStatus(status, ref.tabId);
        if (mapped) return ctx.ledger().settle(requestId, mapped);
        return ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
      } catch {
        // Fail-closed: secret may have been written to the page before channel failure.
        record();
        return ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" });
      }
    },

    async fillLogin(requestId, ref, target, credentials): Promise<FillDeliveryResult> {
      const checked = ctx.live(ref);
      if ("kind" in checked) return { receipt: checked };
      const hasUser = typeof credentials.username === "string" && credentials.username.length > 0;
      const hasPass = typeof credentials.password === "string" && credentials.password.length > 0;
      if (
        typeof target.origin !== "string" ||
        target.origin.length === 0 ||
        (!hasUser && !hasPass) ||
        (target.backendNodeId !== undefined && (!Number.isSafeInteger(target.backendNodeId) || target.backendNodeId <= 0))
      ) {
        return { receipt: refusal("params_not_allowed", "fill_login requires an origin and at least username or password.") };
      }
      const originError = checkLiveOrigin(checked.state, checked.tab.url, target.origin);
      if (originError) return { receipt: originError };
      if (!ctx.tabs.fillLoginFields) return { receipt: refusal("unavailable", "fill_login is not wired on this desktop build.") };
      const secrets = hasPass && credentials.password ? [credentials.password] : [];
      if (secrets.length > 0 && !ctx.sessions.remember(ctx.threadKey, secrets, [])) {
        return { receipt: refusal("redaction_history_lost", "The masking memory for this thread exceeded its bounds.") };
      }
      const fingerprint = `fill_login|${ref.tabId}|${target.origin}|${target.backendNodeId ?? "active"}|${hashSecret([credentials.username ?? "", credentials.password ?? ""])}`;
      const reservation = ctx.ledger().reserve(requestId, fingerprint);
      if (reservation.kind !== "new") return { receipt: reservation.receipt };
      if (target.deadlineAt !== undefined && deadlineClock() >= target.deadlineAt) {
        return { receipt: ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted.")) };
      }
      const rechecked = ctx.live(ref);
      if ("kind" in rechecked) return { receipt: ctx.ledger().settle(requestId, rechecked) };
      const recheckOrigin = checkLiveOrigin(rechecked.state, rechecked.tab.url, target.origin);
      if (recheckOrigin) return { receipt: ctx.ledger().settle(requestId, recheckOrigin) };
      const record = () =>
        ctx.fence.recordFill({
          runtimeTabId: ref.tabId,
          threadKey: ctx.threadKey,
          origin: target.origin,
          surfaceGeneration: rechecked.tab.surfaceGeneration,
          secrets,
        });
      try {
        const res = await ctx.tabs.fillLoginFields(ref.tabId, target.backendNodeId, credentials, target.origin);
        if (res === "origin_mismatch") {
          return { receipt: ctx.ledger().settle(requestId, refusal("origin_mismatch", "The target element's frame origin does not match the secret's bound origin.")) };
        }
        if (res === "field_mismatch") {
          return { receipt: ctx.ledger().settle(requestId, refusal("field_mismatch", "The target element does not match a login password field.")) };
        }
        if (res === "devtools_open") return { receipt: ctx.ledger().settle(requestId, refusal("devtools_open", "DevTools holds this tab's debugger.")) };
        if (res === null) return { receipt: ctx.ledger().settle(requestId, refusal("tab_closed", `Tab ${ref.tabId} has no live page.`)) };
        if (res === "unavailable") {
          record();
          return { receipt: ctx.ledger().settle(requestId, refusal("unavailable", "fill_login could not be completed.")) };
        }
        if (res.delivery !== "none") record();
        const receipt = ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
        return { receipt, delivery: res.delivery, filledFields: res.filledFields };
      } catch {
        record();
        return { receipt: ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" }) };
      }
    },

    async fillCard(requestId, ref, target, card): Promise<FillDeliveryResult> {
      const checked = ctx.live(ref);
      if ("kind" in checked) return { receipt: checked };
      const entries = [card.number, card.expMonth, card.expYear, card.cvc, card.name].filter(
        (v): v is string => typeof v === "string" && v.length > 0,
      );
      if (
        typeof target.origin !== "string" ||
        target.origin.length === 0 ||
        entries.length === 0 ||
        (target.backendNodeId !== undefined && (!Number.isSafeInteger(target.backendNodeId) || target.backendNodeId <= 0))
      ) {
        return { receipt: refusal("params_not_allowed", "fill_card requires an origin and at least one card field.") };
      }
      const originError = checkLiveOrigin(checked.state, checked.tab.url, target.origin);
      if (originError) return { receipt: originError };
      if (!ctx.tabs.fillCardFields) return { receipt: refusal("unavailable", "fill_card is not wired on this desktop build.") };
      const secrets = [card.number, card.cvc].filter((v): v is string => typeof v === "string" && v.length > 0);
      if (secrets.length > 0 && !ctx.sessions.remember(ctx.threadKey, secrets, [])) {
        return { receipt: refusal("redaction_history_lost", "The masking memory for this thread exceeded its bounds.") };
      }
      const fingerprint = `fill_card|${ref.tabId}|${target.origin}|${target.backendNodeId ?? "active"}|${hashSecret([card.number ?? "", card.expMonth ?? "", card.expYear ?? "", card.cvc ?? "", card.name ?? ""])}`;
      const reservation = ctx.ledger().reserve(requestId, fingerprint);
      if (reservation.kind !== "new") return { receipt: reservation.receipt };
      if (target.deadlineAt !== undefined && deadlineClock() >= target.deadlineAt) {
        return { receipt: ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted.")) };
      }
      const rechecked = ctx.live(ref);
      if ("kind" in rechecked) return { receipt: ctx.ledger().settle(requestId, rechecked) };
      const recheckOrigin = checkLiveOrigin(rechecked.state, rechecked.tab.url, target.origin);
      if (recheckOrigin) return { receipt: ctx.ledger().settle(requestId, recheckOrigin) };
      const record = () =>
        ctx.fence.recordFill({
          runtimeTabId: ref.tabId,
          threadKey: ctx.threadKey,
          origin: target.origin,
          surfaceGeneration: rechecked.tab.surfaceGeneration,
          secrets,
        });
      try {
        const res = await ctx.tabs.fillCardFields(ref.tabId, target.backendNodeId, card, target.origin);
        if (res === "origin_mismatch") {
          return { receipt: ctx.ledger().settle(requestId, refusal("origin_mismatch", "The target element's frame origin does not match the secret's bound origin.")) };
        }
        if (res === "field_mismatch") {
          return { receipt: ctx.ledger().settle(requestId, refusal("field_mismatch", "The target element does not match a card input field.")) };
        }
        if (res === "devtools_open") return { receipt: ctx.ledger().settle(requestId, refusal("devtools_open", "DevTools holds this tab's debugger.")) };
        if (res === null) return { receipt: ctx.ledger().settle(requestId, refusal("tab_closed", `Tab ${ref.tabId} has no live page.`)) };
        if (res === "unavailable") {
          record();
          return { receipt: ctx.ledger().settle(requestId, refusal("unavailable", "fill_card could not be completed.")) };
        }
        if (res.delivery !== "none") record();
        const receipt = ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
        return { receipt, delivery: res.delivery, filledFields: res.filledFields };
      } catch {
        record();
        return { receipt: ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" }) };
      }
    },
  };
}
