// Post-fill secret fence bound to committed main-frame loaderId + navigation history entry id (R3-P1-1),
// pre-fill evaluate taint across all live docs on (threadKey, origin) (R2-P1-2), per-(threadKey, origin)
// serialization gate (R3-P2-2), host-only secret/login/card fill actions (S2-01 + R1-P2-1 + R3-P2-1),
// and observation draft filtering (S2-04).
import { createHash } from "node:crypto";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import {
  relayDeadlinePassed,
  refusal,
  type AutomationPort,
  type AutomationRefusal,
  type FillDeliveryResult,
} from "./AutomationPort.ts";
import type { FillRefusal } from "./AutomationCredentialFill.ts";
import type { CaptureTaint } from "../captureRedactionPolicy.ts";
import type { ActionContext } from "./AutomationActions.ts";
import { elementSubtree, frameOfNode } from "./observationSubtree.ts";

const MAX_FILLED_SECRETS_PER_THREAD = 256;
/** Values captures look for on every page. Past it no capture is taken until the app restarts. */
const MAX_FILLED_VALUES = 4_096;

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
    readonly frameId: string;
    readonly backendNodeId: number;
    readonly parentBackendNodeId: number | null;
    readonly role: string;
    readonly name?: string;
    readonly text?: string;
    readonly field?: unknown;
    readonly href?: string;
    readonly states?: ReadonlyArray<string>;
    readonly sensitive?: boolean;
    readonly omitted?: string;
  },
>(
  elements: ReadonlyArray<T>,
  /** scopeFrameId: the frame scopeNodeId is in (node ids repeat across processes); default: the first that has it. */
  opts: { readonly scopeNodeId?: number | null; readonly scopeFrameId?: string; readonly interactiveOnly?: boolean; readonly fullPage?: boolean },
): ReadonlyArray<T> {
  let out = elements;
  if (opts.scopeNodeId !== undefined) {
    out = opts.scopeNodeId === null ? [] : elementSubtree(out, opts.scopeNodeId, opts.scopeFrameId ?? frameOfNode(out, opts.scopeNodeId));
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

/** observe({ query }) on the delivered observation (finalized and admitted as a whole, so masked first):
 * withheld elements never match name or text. */
export function filterObservationByQuery<T extends { readonly elements: ReadonlyArray<{ readonly role: string; readonly name?: string | undefined; readonly text?: string | undefined; readonly omitted?: string | undefined }> }>(
  observation: T,
  query: { readonly text?: string; readonly role?: string; readonly name?: string } | undefined,
): T {
  if (!query || (query.text === undefined && query.name === undefined && query.role === undefined)) return observation;
  const has = (value: string | undefined, needle: string | undefined): boolean =>
    needle === undefined || (value ?? "").toLowerCase().includes(needle.toLowerCase());
  const elements = observation.elements.filter((el) =>
    has(el.role, query.role) &&
    ((query.text === undefined && query.name === undefined) || el.omitted === undefined) &&
    has(el.name, query.name) && has((el.name ?? "") + " " + (el.text ?? ""), query.text));
  return { ...observation, elements };
}

export interface DocIdentity {
  readonly loaderId: string | null;
  readonly historyEntryId: number | null;
}

export type DocIdentityReader = (runtimeTabId: string) => Promise<DocIdentity>;

interface DocRecord {
  failClosed: boolean;
  readonly loaderIds: Set<string>;
  readonly historyEntryIds: Set<number>;
}

interface TabFenceRecord {
  readonly runtimeTabId: string;
  readonly threadKey: string;
  readonly origins: Set<string>;
  readonly doc: DocRecord;
  readonly filledNodes: Map<number, DocRecord>;
}

export interface SecretFence {
  withOriginGate<T>(threadKey: string, origin: string | null, work: () => Promise<T>, filling?: boolean): Promise<T>;
  recordFill(input: {
    readonly runtimeTabId: string;
    readonly threadKey: string;
    readonly origin: string;
    readonly failClosed: boolean;
    readonly loaderIds: ReadonlyArray<string>;
    readonly historyEntryIds: ReadonlyArray<number>;
    readonly backendNodeId?: number;
    readonly secrets: ReadonlyArray<string>;
  }): void;
  recordEvaluate(input: {
    readonly threadKey: string;
    readonly origin: string | null;
    readonly runtimeTabId: string;
    readonly historyWired?: boolean;
    readonly docs: ReadonlyArray<{ readonly runtimeTabId: string; readonly loaderId: string | null; readonly historyEntryId: number | null }>;
  }): void;
  hasTabFence(runtimeTabId: string): boolean;
  /** Learns current doc's loaderId/historyEntryId symmetrically without mutating failClosed on read errors. */
  learnCurrentDoc(runtimeTabId: string, readDoc: DocIdentityReader): Promise<void>;
  /** Called on tab close: removes all fence & taint state for this tab. */
  onTabClosed(runtimeTabId: string): void;
  /** Called on guest_replaced: clears old guest's loaderIds & failClosed while preserving session historyEntryIds. */
  onGuestReplaced(runtimeTabId: string): void;
  isFenced(
    runtimeTabId: string,
    threadKey: string,
    liveOrigin: string | null,
    readDoc: DocIdentityReader,
    historyWired?: boolean,
  ): Promise<boolean>;
  isOriginTainted(
    runtimeTabId: string,
    threadKey: string,
    origin: string,
    readDoc: DocIdentityReader,
    historyWired?: boolean,
  ): Promise<boolean>;
  isNodeSecretFilled(
    runtimeTabId: string,
    backendNodeId: number,
    readDoc: DocIdentityReader,
    historyWired?: boolean,
  ): Promise<boolean>;
  secretsForThread(threadKey: string): ReadonlyArray<string>;
  /** Every secret filled in any thread this session (the hibernation poster matches them all: fail closed). */
  allFilledSecrets(): ReadonlyArray<string>;
  /** Called right before secrets are typed, so no capture can run between a value and its record. */
  beginFill(runtimeTabId: string, threadKey: string, origin: string, secrets: ReadonlyArray<string>): void;
  /** What a filled secret keeps screened in captures, whatever the person's setting (captureRedactionPolicy.ts). */
  captureTaint(runtimeTabId: string, threadKey: string | undefined): CaptureTaint;
  /** Fires synchronously whenever a new filled secret is registered so live recordings go private immediately. */
  onSecretsChanged(listener: () => void): () => void;
  clear(): void;
}

const newDocRecord = (): DocRecord => ({ failClosed: false, loaderIds: new Set(), historyEntryIds: new Set() });

function mergeDocRecord(
  target: DocRecord,
  add: { readonly failClosed: boolean; readonly loaderIds: ReadonlyArray<string>; readonly historyEntryIds: ReadonlyArray<number> },
): void {
  if (add.failClosed) target.failClosed = true;
  for (const id of add.loaderIds) if (id.length > 0) target.loaderIds.add(id);
  for (const id of add.historyEntryIds) if (Number.isSafeInteger(id)) target.historyEntryIds.add(id);
}

/**
 * Evaluates whether a persistent fence/taint record currently applies to runtimeTabId without
 * deleting loaderIds or historyEntryIds (so bfcache restores and back/forward history returns re-engage it!),
 * and symmetrically learns new loaderIds (on historyEntryId match) and historyEntryIds (on loaderId match) (R4-P1-1, R5-P1-1).
 */
async function isRecordCurrentlyActive(
  runtimeTabId: string,
  record: DocRecord,
  readDoc: DocIdentityReader,
): Promise<boolean> {
  if (record.failClosed) return true;
  let current: DocIdentity;
  try {
    current = await readDoc(runtimeTabId);
  } catch {
    return true;
  }
  if (current.loaderId === null || current.loaderId.length === 0) return true;
  if (record.loaderIds.has(current.loaderId)) {
    if (current.historyEntryId !== null) record.historyEntryIds.add(current.historyEntryId);
    return true;
  }
  if (record.historyEntryIds.size > 0) {
    if (current.historyEntryId === null) return true;
    if (record.historyEntryIds.has(current.historyEntryId)) {
      record.loaderIds.add(current.loaderId);
      return true;
    }
  }
  return false;
}

function learnIntoRecord(record: DocRecord, current: DocIdentity): void {
  if (current.loaderId === null || current.loaderId.length === 0) return;
  if (record.loaderIds.has(current.loaderId)) {
    if (current.historyEntryId !== null) record.historyEntryIds.add(current.historyEntryId);
  } else if (current.historyEntryId !== null && record.historyEntryIds.has(current.historyEntryId)) {
    record.loaderIds.add(current.loaderId);
  }
}

const originKey = (threadKey: string, origin: string): string => `${threadKey}\u0000${origin}`;

/**
 * Tracks persistent post-fill fences (loaderIds + historyEntryIds), pre-fill evaluate taint across all
 * live docs on (threadKey, origin), per-(threadKey, origin) serialization gates, and bounded filled secrets.
 */
export function createSecretFence(): SecretFence {
  const tabFences = new Map<string, TabFenceRecord>();
  const threadSecrets = new Map<string, Set<string>>();
  const secretListeners = new Set<() => void>();
  const filledTabs = new Set<string>();
  const filledThreads = new Set<string>();
  const filledOrigins = new Set<string>();
  const filledValues = new Set<string>();
  const allFilledSecrets = (): ReadonlyArray<string> => [...new Set([...filledValues, ...[...threadSecrets.values()].flatMap((set) => [...set])])];
  const notifySecretListeners = (): void => {
    for (const listener of [...secretListeners]) {
      try {
        listener();
      } catch {
        // Listener errors never block secret fencing.
      }
    }
  };
  const taintedByOrigin = new Map<string, Map<string, DocRecord>>();
  const taintedByTab = new Map<string, DocRecord>();
  const gates = new Map<string, Promise<void>>();
  const fillingOrigins = new Set<string>();

  const addTaintToMap = (map: Map<string, DocRecord>, tabId: string, doc: DocIdentity, historyWired: boolean) => {
    let rec = map.get(tabId);
    if (!rec) {
      rec = newDocRecord();
      map.set(tabId, rec);
    }
    mergeDocRecord(rec, {
      failClosed: doc.loaderId === null || (historyWired && doc.historyEntryId === null),
      loaderIds: doc.loaderId !== null ? [doc.loaderId] : [],
      historyEntryIds: doc.historyEntryId !== null ? [doc.historyEntryId] : [],
    });
  };

  const recordsForTab = (runtimeTabId: string): DocRecord[] => {
    const out: DocRecord[] = [];
    const fence = tabFences.get(runtimeTabId);
    if (fence) {
      out.push(fence.doc);
      for (const nodeRec of fence.filledNodes.values()) out.push(nodeRec);
    }
    const tabTaint = taintedByTab.get(runtimeTabId);
    if (tabTaint) out.push(tabTaint);
    for (const map of taintedByOrigin.values()) {
      const rec = map.get(runtimeTabId);
      if (rec) out.push(rec);
    }
    return out;
  };

  return {
    async withOriginGate<T>(threadKey: string, origin: string | null, work: () => Promise<T>, filling?: boolean): Promise<T> {
      const key = `${threadKey}\u0000${origin ?? "*"}`;
      const prev = gates.get(key) ?? Promise.resolve();
      let release: () => void = () => undefined;
      const next = new Promise<void>((resolve) => {
        release = resolve;
      });
      const tail = prev.then(() => next);
      gates.set(key, tail);
      await prev;
      if (filling) fillingOrigins.add(key);
      try {
        return await work();
      } finally {
        if (filling) fillingOrigins.delete(key);
        release();
        if (gates.get(key) === tail) gates.delete(key);
      }
    },

    beginFill(runtimeTabId, threadKey, origin, secrets): void {
      const known = filledTabs.has(runtimeTabId) && filledThreads.has(threadKey) && filledOrigins.has(origin) && secrets.every((secret) => filledValues.has(secret));
      for (const secret of secrets) if (secret.length > 0 && filledValues.size <= MAX_FILLED_VALUES) filledValues.add(secret);
      filledTabs.add(runtimeTabId);
      filledThreads.add(threadKey);
      filledOrigins.add(origin);
      if (!known) notifySecretListeners();
    },

    captureTaint: (runtimeTabId, threadKey) => ({
      tab: filledValues.size > MAX_FILLED_VALUES || filledTabs.has(runtimeTabId) || (threadKey !== undefined && filledThreads.has(threadKey)),
      origins: filledOrigins,
      values: allFilledSecrets(),
      forgot: filledValues.size > MAX_FILLED_VALUES,
    }),

    recordFill(input): void {
      let entry = tabFences.get(input.runtimeTabId);
      if (!entry || entry.threadKey !== input.threadKey) {
        entry = {
          runtimeTabId: input.runtimeTabId,
          threadKey: input.threadKey,
          origins: new Set(),
          doc: newDocRecord(),
          filledNodes: new Map(),
        };
        tabFences.set(input.runtimeTabId, entry);
      }
      entry.origins.add(input.origin);
      mergeDocRecord(entry.doc, input);
      if (input.backendNodeId !== undefined) {
        let nodeRec = entry.filledNodes.get(input.backendNodeId);
        if (!nodeRec) {
          nodeRec = newDocRecord();
          entry.filledNodes.set(input.backendNodeId, nodeRec);
        }
        mergeDocRecord(nodeRec, input);
      }
      if (input.secrets.length > 0) {
        let set = threadSecrets.get(input.threadKey);
        if (!set) {
          set = new Set();
          threadSecrets.set(input.threadKey, set);
        }
        let addedAny = false;
        for (const secret of input.secrets) {
          if (secret.length === 0) continue;
          if (!set.has(secret)) addedAny = true;
          set.delete(secret);
          set.add(secret);
          while (set.size > MAX_FILLED_SECRETS_PER_THREAD) {
            const oldest = set.values().next().value;
            if (typeof oldest === "string") set.delete(oldest);
            else break;
          }
        }
        if (addedAny) notifySecretListeners();
      }
    },

    recordEvaluate(input): void {
      const historyWired = input.historyWired ?? false;
      const docs =
        input.docs.length > 0
          ? input.docs
          : [{ runtimeTabId: input.runtimeTabId, loaderId: null, historyEntryId: null }];
      for (const doc of docs) {
        addTaintToMap(taintedByTab, doc.runtimeTabId, doc, historyWired);
      }
      if (input.origin !== null) {
        const key = originKey(input.threadKey, input.origin);
        let map = taintedByOrigin.get(key);
        if (!map) {
          map = new Map();
          taintedByOrigin.set(key, map);
        }
        for (const doc of docs) {
          addTaintToMap(map, doc.runtimeTabId, doc, historyWired);
        }
      }
    },

    hasTabFence(runtimeTabId: string): boolean {
      return tabFences.has(runtimeTabId) || taintedByTab.has(runtimeTabId);
    },

    async learnCurrentDoc(runtimeTabId: string, readDoc: DocIdentityReader): Promise<void> {
      const recs = recordsForTab(runtimeTabId);
      if (recs.length === 0) return;
      let current: DocIdentity;
      try {
        current = await readDoc(runtimeTabId);
      } catch {
        return;
      }
      for (const rec of recs) learnIntoRecord(rec, current);
    },

    onTabClosed(runtimeTabId: string): void {
      tabFences.delete(runtimeTabId);
      filledTabs.delete(runtimeTabId);
      taintedByTab.delete(runtimeTabId);
      for (const [key, map] of [...taintedByOrigin.entries()]) {
        map.delete(runtimeTabId);
        if (map.size === 0) taintedByOrigin.delete(key);
      }
    },

    onGuestReplaced(runtimeTabId: string): void {
      const fence = tabFences.get(runtimeTabId);
      if (fence) {
        fence.doc.loaderIds.clear();
        fence.doc.failClosed = false;
        for (const [nodeId, nodeRec] of [...fence.filledNodes.entries()]) {
          nodeRec.loaderIds.clear();
          nodeRec.failClosed = false;
          if (nodeRec.historyEntryIds.size === 0) fence.filledNodes.delete(nodeId);
        }
        if (fence.doc.historyEntryIds.size === 0) tabFences.delete(runtimeTabId);
      }
      const tabTaint = taintedByTab.get(runtimeTabId);
      if (tabTaint) {
        tabTaint.loaderIds.clear();
        tabTaint.failClosed = false;
        if (tabTaint.historyEntryIds.size === 0) taintedByTab.delete(runtimeTabId);
      }
      for (const [key, map] of [...taintedByOrigin.entries()]) {
        const rec = map.get(runtimeTabId);
        if (!rec) continue;
        rec.loaderIds.clear();
        rec.failClosed = false;
        if (rec.historyEntryIds.size === 0) map.delete(runtimeTabId);
        if (map.size === 0) taintedByOrigin.delete(key);
      }
    },

    async isFenced(
      runtimeTabId: string,
      threadKey: string,
      liveOrigin: string | null,
      readDoc: DocIdentityReader,
    ): Promise<boolean> {
      if (liveOrigin !== null && fillingOrigins.has(originKey(threadKey, liveOrigin))) return true;
      const own = tabFences.get(runtimeTabId);
      if (own !== undefined && (await isRecordCurrentlyActive(runtimeTabId, own.doc, readDoc))) return true;
      if (liveOrigin !== null) {
        for (const [id, entry] of [...tabFences.entries()]) {
          if (entry.threadKey !== threadKey || !entry.origins.has(liveOrigin)) continue;
          if (await isRecordCurrentlyActive(id, entry.doc, readDoc)) return true;
        }
      }
      return false;
    },

    async isOriginTainted(
      runtimeTabId: string,
      threadKey: string,
      origin: string,
      readDoc: DocIdentityReader,
    ): Promise<boolean> {
      const own = taintedByTab.get(runtimeTabId);
      if (own !== undefined && (await isRecordCurrentlyActive(runtimeTabId, own, readDoc))) return true;
      const map = taintedByOrigin.get(originKey(threadKey, origin));
      if (map) {
        for (const [docTabId, rec] of [...map.entries()]) {
          if (await isRecordCurrentlyActive(docTabId, rec, readDoc)) return true;
        }
      }
      return false;
    },

    async isNodeSecretFilled(
      runtimeTabId: string,
      backendNodeId: number,
      readDoc: DocIdentityReader,
    ): Promise<boolean> {
      const entry = tabFences.get(runtimeTabId);
      const nodeRec = entry?.filledNodes.get(backendNodeId);
      if (!nodeRec) return false;
      return isRecordCurrentlyActive(runtimeTabId, nodeRec, readDoc);
    },

    secretsForThread(threadKey: string): ReadonlyArray<string> {
      const set = threadSecrets.get(threadKey);
      return set ? [...set] : [];
    },

    allFilledSecrets,

    onSecretsChanged(listener: () => void): () => void {
      secretListeners.add(listener);
      return () => {
        secretListeners.delete(listener);
      };
    },

    clear(): void {
      tabFences.clear();
      threadSecrets.clear();
      filledTabs.clear();
      filledThreads.clear();
      filledOrigins.clear();
      filledValues.clear();
      secretListeners.clear();
      taintedByOrigin.clear();
      taintedByTab.clear();
      gates.clear();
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

export function createDocIdentityReader(tabs: ActionContext["tabs"]): DocIdentityReader {
  return async (runtimeTabId: string): Promise<DocIdentity> => {
    const [loaderId, historyEntryId] = await Promise.all([
      tabs.mainFrameLoaderId ? tabs.mainFrameLoaderId(runtimeTabId).catch(() => null) : Promise.resolve(null),
      tabs.mainFrameHistoryEntryId ? tabs.mainFrameHistoryEntryId(runtimeTabId).catch(() => null) : Promise.resolve(null),
    ]);
    return { loaderId, historyEntryId };
  };
}

function checkLiveOrigin(state: DesktopPreviewTabState, fallbackUrl: string | null, expectedOrigin: string): AutomationRefusal | null {
  const actualOrigin = liveOriginOf(state, fallbackUrl);
  if (actualOrigin === null || actualOrigin !== expectedOrigin) {
    return refusal("origin_mismatch", "The live tab origin does not match the requested origin.");
  }
  return null;
}

/**
 * The origin of the page a fill runs on, or why nothing may be typed. A field of the page itself must be on the
 * credential's origin. A field in an observed frame can belong to another one: hasProvenOrigin
 * (AutomationCredentialFill.ts) proves the origin of the document that holds it right before typing.
 */
function fillPageOrigin(
  state: DesktopPreviewTabState,
  fallbackUrl: string | null,
  target: { readonly origin: string; readonly frameId?: string },
): string | AutomationRefusal {
  const pageOrigin = liveOriginOf(state, fallbackUrl);
  if (pageOrigin !== null && target.frameId !== undefined) return pageOrigin;
  return checkLiveOrigin(state, fallbackUrl, target.origin) ?? target.origin;
}

/**
 * Runs a fill while no script runs on the page (evaluate waits on the page's origin) or on the origin of the field's
 * frame. Every fill takes its gates in the same order, so two of them never wait for each other.
 */
function withFillGates<T>(fence: SecretFence, threadKey: string, pageOrigin: string, fieldOrigin: string, work: () => Promise<T>): Promise<T> {
  const [first = pageOrigin, second] = [...new Set([pageOrigin, fieldOrigin])].sort();
  return fence.withOriginGate(threadKey, first, () =>
    second === undefined ? work() : fence.withOriginGate(threadKey, second, work, true), true);
}

/**
 * Whether a login fill may have put the password on the page. Only a fill that lists the username and nothing else is
 * known not to have (a sign-in page that asks for the password on its next step).
 */
const mayHoldPassword = (outcome: { readonly delivery: string; readonly filledFields: ReadonlyArray<string> }): boolean =>
  outcome.delivery !== "none" && (outcome.filledFields.length === 0 || outcome.filledFields.some((field) => field !== "username"));

const hashSecret = (parts: ReadonlyArray<string>): string =>
  createHash("sha256").update(parts.join("\u0000")).digest("hex");

const TARGET_GONE_MSG = "The target is no longer on the page. Observe again and pick the field again.";

function mapFillStatus(
  status: "ok" | Exclude<FillRefusal, "unknown_after_effect">,
  tabId: string,
): AutomationRefusal | null {
  if (status === "ok") return null;
  if (status === "target_gone") return refusal("params_not_allowed", TARGET_GONE_MSG);
  if (status === "origin_mismatch") return refusal("origin_mismatch", "The target element's frame origin does not match the secret's bound origin.");
  if (status === "field_mismatch") return refusal("field_mismatch", "The target element does not match the requested secret control.");
  if (status === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
  if (status === null) return refusal("tab_closed", `Tab ${tabId} has no live page.`);
  return refusal("unavailable", "The secret fill could not be completed; try again.");
}

/** No target (the focused field), a node, or a node with the frame it was observed in; a frame alone names no field. */
function isFillTarget(target: { readonly backendNodeId?: number; readonly frameId?: string }): boolean {
  if (target.backendNodeId === undefined) return target.frameId === undefined;
  if (!Number.isSafeInteger(target.backendNodeId) || target.backendNodeId <= 0) return false;
  return target.frameId === undefined || (typeof target.frameId === "string" && target.frameId.length > 0);
}

const fillTargetKey = (target: { readonly backendNodeId?: number; readonly frameId?: string }): string =>
  `${target.frameId !== undefined ? `${target.frameId}:` : ""}${target.backendNodeId ?? "active"}`;

const TAINT_REFUSAL_MSG =
  "Secret fill is refused on a page or origin where evaluate has already run until every evaluated document is replaced or closed.";

function combinePrePostDoc(
  preDoc: DocIdentity,
  postDoc: DocIdentity,
  forceFailClosed: boolean,
  historyWired: boolean,
): {
  readonly failClosed: boolean;
  readonly loaderIds: ReadonlyArray<string>;
  readonly historyEntryIds: ReadonlyArray<number>;
} {
  const loaderIds = [preDoc.loaderId, postDoc.loaderId].filter((v): v is string => v !== null && v.length > 0);
  const historyEntryIds = [preDoc.historyEntryId, postDoc.historyEntryId].filter(
    (v): v is number => v !== null && Number.isSafeInteger(v),
  );
  const missingHistory = historyWired && (preDoc.historyEntryId === null || postDoc.historyEntryId === null);
  const failClosed =
    forceFailClosed || missingHistory || preDoc.loaderId === null || postDoc.loaderId === null || preDoc.loaderId !== postDoc.loaderId;
  return { failClosed, loaderIds, historyEntryIds };
}

export function createSecretFillActions(
  ctx: ActionContext,
): Pick<AutomationPort, "fillSecret" | "fillLogin" | "fillCard"> {
  const readDoc = createDocIdentityReader(ctx.tabs);
  const historyWired = typeof ctx.tabs.mainFrameHistoryEntryId === "function";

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
        !isFillTarget(target)
      ) {
        return refusal("params_not_allowed", "fill_secret requires a valid origin, non-empty secret value, kind, and optional target.");
      }
      const pageOrigin = fillPageOrigin(checked.state, checked.tab.url, target);
      if (typeof pageOrigin !== "string") return pageOrigin;
      if (!ctx.tabs.fillSecretField) return refusal("unavailable", "fill_secret is not wired on this desktop build.");
      return withFillGates(ctx.fence, ctx.threadKey, pageOrigin, target.origin, async () => {
        if (await ctx.fence.isOriginTainted(ref.tabId, ctx.threadKey, target.origin, readDoc, historyWired)) {
          return refusal("redaction_refused", TAINT_REFUSAL_MSG);
        }
        if (!ctx.sessions.remember(ctx.threadKey, [value], [])) {
          return refusal("redaction_history_lost", "The masking memory for this thread exceeded its bounds.");
        }
        const fingerprint = `fill_secret|${ref.tabId}|${target.origin}|${fillKind}|${fillTargetKey(target)}|${hashSecret([value])}`;
        const reservation = ctx.ledger().reserve(requestId, fingerprint);
        if (reservation.kind !== "new") return reservation.receipt;
        if (relayDeadlinePassed(requestId, target.deadlineAt)) {
          return ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted."));
        }
        const rechecked = ctx.live(ref);
        if ("kind" in rechecked) return ctx.ledger().settle(requestId, rechecked);
        const recheckOrigin = checkLiveOrigin(rechecked.state, rechecked.tab.url, pageOrigin);
        if (recheckOrigin) return ctx.ledger().settle(requestId, recheckOrigin);
        const preDoc = await readDoc(ref.tabId);
        // A cancel or the deadline can land while the document is read: check again right before filling.
        if (relayDeadlinePassed(requestId, target.deadlineAt)) return ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted."));
        const last = ctx.live(ref);
        if ("kind" in last) return ctx.ledger().settle(requestId, last);
        ctx.fence.beginFill(ref.tabId, ctx.threadKey, target.origin, [value]);
        const recordPost = async (forceFailClosed: boolean) => {
          const postDoc = await readDoc(ref.tabId).catch(() => ({ loaderId: null, historyEntryId: null }));
          ctx.fence.recordFill({
            runtimeTabId: ref.tabId,
            threadKey: ctx.threadKey,
            origin: target.origin,
            ...combinePrePostDoc(preDoc, postDoc, forceFailClosed, historyWired),
            ...(target.backendNodeId !== undefined ? { backendNodeId: target.backendNodeId } : {}),
            secrets: [value],
          });
        };
        try {
          const fillFn = ctx.tabs.fillSecretField;
          if (!fillFn) return ctx.ledger().settle(requestId, refusal("unavailable", "fill_secret is not wired on this desktop build."));
          const status = await fillFn(ref.tabId, target.backendNodeId, value, target.origin, fillKind, target.frameId);
          if (status === "unknown_after_effect") throw new Error("fill outcome unknown");
          if (status === "ok" || status === "unavailable") await recordPost(status === "unavailable");
          const mapped = mapFillStatus(status, ref.tabId);
          if (mapped) return ctx.ledger().settle(requestId, mapped);
          return ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
        } catch {
          ctx.collabGuards?.latchUnknownEffect(ref.tabId, requestId, "fillSecret", ctx.now());
          await recordPost(true);
          return ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" });
        }
      });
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
        !isFillTarget(target)
      ) {
        return { receipt: refusal("params_not_allowed", "fill_login requires an origin and at least username or password.") };
      }
      const pageOrigin = fillPageOrigin(checked.state, checked.tab.url, target);
      if (typeof pageOrigin !== "string") return { receipt: pageOrigin };
      if (!ctx.tabs.fillLoginFields) return { receipt: refusal("unavailable", "fill_login is not wired on this desktop build.") };
      const secrets = hasPass && credentials.password ? [credentials.password] : [];
      return withFillGates(ctx.fence, ctx.threadKey, pageOrigin, target.origin, async () => {
        if (await ctx.fence.isOriginTainted(ref.tabId, ctx.threadKey, target.origin, readDoc, historyWired)) {
          return { receipt: refusal("redaction_refused", TAINT_REFUSAL_MSG) };
        }
        if (secrets.length > 0 && !ctx.sessions.remember(ctx.threadKey, secrets, [])) {
          return { receipt: refusal("redaction_history_lost", "The masking memory for this thread exceeded its bounds.") };
        }
        const fingerprint = `fill_login|${ref.tabId}|${target.origin}|${fillTargetKey(target)}|${hashSecret([credentials.username ?? "", credentials.password ?? ""])}`;
        const reservation = ctx.ledger().reserve(requestId, fingerprint);
        if (reservation.kind !== "new") return { receipt: reservation.receipt };
        if (relayDeadlinePassed(requestId, target.deadlineAt)) {
          return { receipt: ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted.")) };
        }
        const rechecked = ctx.live(ref);
        if ("kind" in rechecked) return { receipt: ctx.ledger().settle(requestId, rechecked) };
        const recheckOrigin = checkLiveOrigin(rechecked.state, rechecked.tab.url, pageOrigin);
        if (recheckOrigin) return { receipt: ctx.ledger().settle(requestId, recheckOrigin) };
        const preDoc = await readDoc(ref.tabId);
        // A cancel or the deadline can land while the document is read: check again right before filling.
        if (relayDeadlinePassed(requestId, target.deadlineAt)) return { receipt: ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted.")) };
        const last = ctx.live(ref);
        if ("kind" in last) return { receipt: ctx.ledger().settle(requestId, last) };
        ctx.fence.beginFill(ref.tabId, ctx.threadKey, target.origin, secrets);
        const recordPost = async (forceFailClosed: boolean) => {
          const postDoc = await readDoc(ref.tabId).catch(() => ({ loaderId: null, historyEntryId: null }));
          ctx.fence.recordFill({
            runtimeTabId: ref.tabId,
            threadKey: ctx.threadKey,
            origin: target.origin,
            ...combinePrePostDoc(preDoc, postDoc, forceFailClosed, historyWired),
            ...(target.backendNodeId !== undefined ? { backendNodeId: target.backendNodeId } : {}),
            secrets,
          });
        };
        try {
          const fillFn = ctx.tabs.fillLoginFields;
          if (!fillFn) return { receipt: ctx.ledger().settle(requestId, refusal("unavailable", "fill_login is not wired on this desktop build.")) };
          const res = await fillFn(ref.tabId, target.backendNodeId, credentials, target.origin, target.frameId);
          if (res === "unknown_after_effect") throw new Error("fill outcome unknown");
          if (res === "target_gone") return { receipt: ctx.ledger().settle(requestId, refusal("params_not_allowed", TARGET_GONE_MSG)) };
          if (res === "origin_mismatch") {
            return { receipt: ctx.ledger().settle(requestId, refusal("origin_mismatch", "The target element's frame origin does not match the secret's bound origin.")) };
          }
          if (res === "field_mismatch") {
            return { receipt: ctx.ledger().settle(requestId, refusal("field_mismatch", "The target element does not match a login password field.")) };
          }
          if (res === "devtools_open") return { receipt: ctx.ledger().settle(requestId, refusal("devtools_open", "DevTools holds this tab's debugger.")) };
          if (res === null) return { receipt: ctx.ledger().settle(requestId, refusal("tab_closed", `Tab ${ref.tabId} has no live page.`)) };
          if (res === "unavailable") {
            await recordPost(true);
            return { receipt: ctx.ledger().settle(requestId, refusal("unavailable", "fill_login could not be completed.")) };
          }
          if (mayHoldPassword(res)) await recordPost(false);
          const receipt = ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
          return { receipt, delivery: res.delivery, filledFields: res.filledFields };
        } catch {
          ctx.collabGuards?.latchUnknownEffect(ref.tabId, requestId, "fill", ctx.now());
          await recordPost(true);
          return { receipt: ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" }) };
        }
      });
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
        !isFillTarget(target)
      ) {
        return { receipt: refusal("params_not_allowed", "fill_card requires an origin and at least one card field.") };
      }
      const pageOrigin = fillPageOrigin(checked.state, checked.tab.url, target);
      if (typeof pageOrigin !== "string") return { receipt: pageOrigin };
      if (!ctx.tabs.fillCardFields) return { receipt: refusal("unavailable", "fill_card is not wired on this desktop build.") };
      const secrets = [card.number, card.cvc].filter((v): v is string => typeof v === "string" && v.length > 0);
      return withFillGates(ctx.fence, ctx.threadKey, pageOrigin, target.origin, async () => {
        if (await ctx.fence.isOriginTainted(ref.tabId, ctx.threadKey, target.origin, readDoc, historyWired)) {
          return { receipt: refusal("redaction_refused", TAINT_REFUSAL_MSG) };
        }
        if (secrets.length > 0 && !ctx.sessions.remember(ctx.threadKey, secrets, [])) {
          return { receipt: refusal("redaction_history_lost", "The masking memory for this thread exceeded its bounds.") };
        }
        const fingerprint = `fill_card|${ref.tabId}|${target.origin}|${fillTargetKey(target)}|${hashSecret([card.number ?? "", card.expMonth ?? "", card.expYear ?? "", card.cvc ?? "", card.name ?? ""])}`;
        const reservation = ctx.ledger().reserve(requestId, fingerprint);
        if (reservation.kind !== "new") return { receipt: reservation.receipt };
        if (relayDeadlinePassed(requestId, target.deadlineAt)) {
          return { receipt: ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted.")) };
        }
        const rechecked = ctx.live(ref);
        if ("kind" in rechecked) return { receipt: ctx.ledger().settle(requestId, rechecked) };
        const recheckOrigin = checkLiveOrigin(rechecked.state, rechecked.tab.url, pageOrigin);
        if (recheckOrigin) return { receipt: ctx.ledger().settle(requestId, recheckOrigin) };
        const preDoc = await readDoc(ref.tabId);
        // A cancel or the deadline can land while the document is read: check again right before filling.
        if (relayDeadlinePassed(requestId, target.deadlineAt)) return { receipt: ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted.")) };
        const last = ctx.live(ref);
        if ("kind" in last) return { receipt: ctx.ledger().settle(requestId, last) };
        ctx.fence.beginFill(ref.tabId, ctx.threadKey, target.origin, secrets);
        const recordPost = async (forceFailClosed: boolean) => {
          const postDoc = await readDoc(ref.tabId).catch(() => ({ loaderId: null, historyEntryId: null }));
          ctx.fence.recordFill({
            runtimeTabId: ref.tabId,
            threadKey: ctx.threadKey,
            origin: target.origin,
            ...combinePrePostDoc(preDoc, postDoc, forceFailClosed, historyWired),
            ...(target.backendNodeId !== undefined ? { backendNodeId: target.backendNodeId } : {}),
            secrets,
          });
        };
        try {
          const fillFn = ctx.tabs.fillCardFields;
          if (!fillFn) return { receipt: ctx.ledger().settle(requestId, refusal("unavailable", "fill_card is not wired on this desktop build.")) };
          const res = await fillFn(ref.tabId, target.backendNodeId, card, target.origin, target.frameId);
          if (res === "unknown_after_effect") throw new Error("fill outcome unknown");
          if (res === "target_gone") return { receipt: ctx.ledger().settle(requestId, refusal("params_not_allowed", TARGET_GONE_MSG)) };
          if (res === "origin_mismatch") {
            return { receipt: ctx.ledger().settle(requestId, refusal("origin_mismatch", "The target element's frame origin does not match the secret's bound origin.")) };
          }
          if (res === "field_mismatch") {
            return { receipt: ctx.ledger().settle(requestId, refusal("field_mismatch", "The target element does not match a card input field.")) };
          }
          if (res === "devtools_open") return { receipt: ctx.ledger().settle(requestId, refusal("devtools_open", "DevTools holds this tab's debugger.")) };
          if (res === null) return { receipt: ctx.ledger().settle(requestId, refusal("tab_closed", `Tab ${ref.tabId} has no live page.`)) };
          if (res === "unavailable") {
            await recordPost(true);
            return { receipt: ctx.ledger().settle(requestId, refusal("unavailable", "fill_card could not be completed.")) };
          }
          if (res.delivery !== "none") await recordPost(false);
          const receipt = ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
          return { receipt, delivery: res.delivery, filledFields: res.filledFields };
        } catch {
          ctx.collabGuards?.latchUnknownEffect(ref.tabId, requestId, "fill", ctx.now());
          await recordPost(true);
          return { receipt: ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" }) };
        }
      });
    },
  };
}
