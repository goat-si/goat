// Post-fill secret fence bound to committed main-frame loaderId (R2-P1-1), pre-fill evaluate taint
// across all live documents on (threadKey, origin) (R2-P1-2), host-only secret/login/card fill actions
// (S2-01 + R1-P2-1), and observation draft filtering (S2-04).
import { createHash } from "node:crypto";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import {
  deadlineClock,
  refusal,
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

export type LoaderIdReader = (runtimeTabId: string) => Promise<string | null>;

export interface SecretFenceEntry {
  readonly runtimeTabId: string;
  readonly threadKey: string;
  readonly origin: string;
  readonly loaderId: string | null;
  readonly filledNodes: Set<number>;
}

export interface SecretFence {
  recordFill(input: {
    readonly runtimeTabId: string;
    readonly threadKey: string;
    readonly origin: string;
    readonly loaderId: string | null;
    readonly backendNodeId?: number;
    readonly secrets: ReadonlyArray<string>;
  }): void;
  recordEvaluate(input: {
    readonly threadKey: string;
    readonly origin: string | null;
    readonly runtimeTabId: string;
    readonly docs: ReadonlyArray<{ readonly runtimeTabId: string; readonly loaderId: string | null }>;
  }): void;
  /** Called ONLY when a tab closes or its guest is replaced (never on pending/same-doc navigation). */
  onTabGone(runtimeTabId: string): void;
  isFenced(
    runtimeTabId: string,
    threadKey: string,
    liveOrigin: string | null,
    readLoaderId: LoaderIdReader,
  ): Promise<boolean>;
  isOriginTainted(
    runtimeTabId: string,
    threadKey: string,
    origin: string,
    readLoaderId: LoaderIdReader,
  ): Promise<boolean>;
  isNodeSecretFilled(
    runtimeTabId: string,
    backendNodeId: number,
    readLoaderId: LoaderIdReader,
  ): Promise<boolean>;
  secretsForThread(threadKey: string): ReadonlyArray<string>;
  clear(): void;
}

/**
 * Returns true if the recorded document is still alive (fail-closed on null/unreadable loaderId).
 * Returns false ONLY when Chromium confirms a different non-empty committed main-frame loaderId.
 */
async function isDocStillActive(
  runtimeTabId: string,
  recordedLoaderId: string | null,
  readLoaderId: LoaderIdReader,
): Promise<boolean> {
  if (recordedLoaderId === null) return true;
  try {
    const current = await readLoaderId(runtimeTabId);
    if (typeof current === "string" && current.length > 0 && current !== recordedLoaderId) {
      return false;
    }
    return true;
  } catch {
    return true;
  }
}

const originKey = (threadKey: string, origin: string): string => `${threadKey}\u0000${origin}`;

/**
 * Tracks active post-fill fences (committed loaderId-bound), pre-fill evaluate taint across all live
 * documents on (threadKey, origin), secret-filled node ids, and bounded filled secrets per thread.
 */
export function createSecretFence(): SecretFence {
  const tabFences = new Map<string, SecretFenceEntry>();
  const threadSecrets = new Map<string, Set<string>>();
  /** (threadKey, origin) -> map of evaluated runtimeTabId -> committed loaderId (null = fail-closed until tab gone). */
  const taintedByOrigin = new Map<string, Map<string, string | null>>();
  /** Per-tab taint fallback (covers null-origin or evaluated tab navigating across origins). */
  const taintedByTab = new Map<string, string | null>();

  const rememberTaintOnTab = (tabId: string, loaderId: string | null) => {
    // Keep null (strictest fail-closed) if already recorded as null on this tab.
    if (taintedByTab.has(tabId) && taintedByTab.get(tabId) === null) return;
    taintedByTab.set(tabId, loaderId);
  };

  return {
    recordFill(input): void {
      const existing = tabFences.get(input.runtimeTabId);
      const keepNodes =
        existing !== undefined && existing.loaderId === input.loaderId
          ? new Set(existing.filledNodes)
          : new Set<number>();
      if (input.backendNodeId !== undefined) keepNodes.add(input.backendNodeId);
      const effectiveLoaderId =
        existing !== undefined && existing.loaderId === null ? null : input.loaderId;
      tabFences.set(input.runtimeTabId, {
        runtimeTabId: input.runtimeTabId,
        threadKey: input.threadKey,
        origin: input.origin,
        loaderId: effectiveLoaderId,
        filledNodes: keepNodes,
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

    recordEvaluate(input): void {
      const docs = input.docs.length > 0 ? input.docs : [{ runtimeTabId: input.runtimeTabId, loaderId: null }];
      for (const doc of docs) {
        rememberTaintOnTab(doc.runtimeTabId, doc.loaderId);
      }
      if (input.origin !== null) {
        const key = originKey(input.threadKey, input.origin);
        let map = taintedByOrigin.get(key);
        if (!map) {
          map = new Map();
          taintedByOrigin.set(key, map);
        }
        for (const doc of docs) {
          if (map.has(doc.runtimeTabId) && map.get(doc.runtimeTabId) === null) continue;
          map.set(doc.runtimeTabId, doc.loaderId);
        }
      }
    },

    onTabGone(runtimeTabId: string): void {
      tabFences.delete(runtimeTabId);
      taintedByTab.delete(runtimeTabId);
      for (const [key, map] of [...taintedByOrigin.entries()]) {
        map.delete(runtimeTabId);
        if (map.size === 0) taintedByOrigin.delete(key);
      }
    },

    async isFenced(
      runtimeTabId: string,
      threadKey: string,
      liveOrigin: string | null,
      readLoaderId: LoaderIdReader,
    ): Promise<boolean> {
      const own = tabFences.get(runtimeTabId);
      if (own !== undefined) {
        if (await isDocStillActive(runtimeTabId, own.loaderId, readLoaderId)) return true;
        tabFences.delete(runtimeTabId);
      }
      if (liveOrigin !== null) {
        for (const [id, entry] of [...tabFences.entries()]) {
          if (entry.threadKey !== threadKey || entry.origin !== liveOrigin) continue;
          if (await isDocStillActive(id, entry.loaderId, readLoaderId)) return true;
          tabFences.delete(id);
        }
      }
      return false;
    },

    async isOriginTainted(
      runtimeTabId: string,
      threadKey: string,
      origin: string,
      readLoaderId: LoaderIdReader,
    ): Promise<boolean> {
      if (taintedByTab.has(runtimeTabId)) {
        const recorded = taintedByTab.get(runtimeTabId) ?? null;
        if (await isDocStillActive(runtimeTabId, recorded, readLoaderId)) return true;
        taintedByTab.delete(runtimeTabId);
      }
      const key = originKey(threadKey, origin);
      const map = taintedByOrigin.get(key);
      if (map) {
        for (const [docTabId, recorded] of [...map.entries()]) {
          if (await isDocStillActive(docTabId, recorded, readLoaderId)) return true;
          map.delete(docTabId);
          if (taintedByTab.has(docTabId) && taintedByTab.get(docTabId) === recorded) {
            taintedByTab.delete(docTabId);
          }
        }
        if (map.size === 0) taintedByOrigin.delete(key);
      }
      return false;
    },

    async isNodeSecretFilled(
      runtimeTabId: string,
      backendNodeId: number,
      readLoaderId: LoaderIdReader,
    ): Promise<boolean> {
      const entry = tabFences.get(runtimeTabId);
      if (!entry || !entry.filledNodes.has(backendNodeId)) return false;
      if (await isDocStillActive(runtimeTabId, entry.loaderId, readLoaderId)) return true;
      tabFences.delete(runtimeTabId);
      return false;
    },

    secretsForThread(threadKey: string): ReadonlyArray<string> {
      const set = threadSecrets.get(threadKey);
      return set ? [...set] : [];
    },

    clear(): void {
      tabFences.clear();
      threadSecrets.clear();
      taintedByOrigin.clear();
      taintedByTab.clear();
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

const TAINT_REFUSAL_MSG =
  "Secret fill is refused on a page or origin where evaluate has already run until every evaluated document is replaced or closed.";

export function createSecretFillActions(
  ctx: ActionContext,
): Pick<AutomationPort, "fillSecret" | "fillLogin" | "fillCard"> {
  const readLoaderId: LoaderIdReader = (tabId) =>
    ctx.tabs.mainFrameLoaderId ? ctx.tabs.mainFrameLoaderId(tabId) : Promise.resolve(null);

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
      if (await ctx.fence.isOriginTainted(ref.tabId, ctx.threadKey, target.origin, readLoaderId)) {
        return refusal("redaction_refused", TAINT_REFUSAL_MSG);
      }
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
      if (await ctx.fence.isOriginTainted(ref.tabId, ctx.threadKey, target.origin, readLoaderId)) {
        return ctx.ledger().settle(requestId, refusal("redaction_refused", TAINT_REFUSAL_MSG));
      }
      const loaderId = await readLoaderId(ref.tabId);
      const record = () =>
        ctx.fence.recordFill({
          runtimeTabId: ref.tabId,
          threadKey: ctx.threadKey,
          origin: target.origin,
          loaderId,
          ...(target.backendNodeId !== undefined ? { backendNodeId: target.backendNodeId } : {}),
          secrets: [value],
        });
      try {
        const status = await ctx.tabs.fillSecretField(ref.tabId, target.backendNodeId, value, target.origin, fillKind);
        if (status === "ok" || status === "unavailable") record();
        const mapped = mapFillStatus(status, ref.tabId);
        if (mapped) return ctx.ledger().settle(requestId, mapped);
        return ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
      } catch {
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
      if (await ctx.fence.isOriginTainted(ref.tabId, ctx.threadKey, target.origin, readLoaderId)) {
        return { receipt: refusal("redaction_refused", TAINT_REFUSAL_MSG) };
      }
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
      if (await ctx.fence.isOriginTainted(ref.tabId, ctx.threadKey, target.origin, readLoaderId)) {
        return { receipt: ctx.ledger().settle(requestId, refusal("redaction_refused", TAINT_REFUSAL_MSG)) };
      }
      const loaderId = await readLoaderId(ref.tabId);
      const record = () =>
        ctx.fence.recordFill({
          runtimeTabId: ref.tabId,
          threadKey: ctx.threadKey,
          origin: target.origin,
          loaderId,
          ...(target.backendNodeId !== undefined ? { backendNodeId: target.backendNodeId } : {}),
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
      if (await ctx.fence.isOriginTainted(ref.tabId, ctx.threadKey, target.origin, readLoaderId)) {
        return { receipt: refusal("redaction_refused", TAINT_REFUSAL_MSG) };
      }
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
      if (await ctx.fence.isOriginTainted(ref.tabId, ctx.threadKey, target.origin, readLoaderId)) {
        return { receipt: ctx.ledger().settle(requestId, refusal("redaction_refused", TAINT_REFUSAL_MSG)) };
      }
      const loaderId = await readLoaderId(ref.tabId);
      const record = () =>
        ctx.fence.recordFill({
          runtimeTabId: ref.tabId,
          threadKey: ctx.threadKey,
          origin: target.origin,
          loaderId,
          ...(target.backendNodeId !== undefined ? { backendNodeId: target.backendNodeId } : {}),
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
