// Headless tab ops beside the core set (tabActions.ts): observe query parsing, emulate and
// clear_storage. Emulation is cell-scoped like on the desktop: the host sends emulate { reset: true }
// when the cell ends, and a reset puts back the context's own 1440x900 viewport and media defaults.
import type { DomObserveQuery } from "./domScripts.ts";
import { redactUrl, type Observation, type ScreenTabOutcome } from "./observation.ts";
import type { PageLike } from "./pageAdapter.ts";
import { dispatchedOk, refused, type LiveTabHandle } from "./tabActions.ts";

/** The viewport every helper context opens with; an emulate reset returns to it. */
export const DEFAULT_VIEWPORT = { width: 1440, height: 900 } as const;
const DEFAULT_MEDIA = { colorScheme: "light", reducedMotion: "no-preference" } as const;
const VIEWPORT_MIN = 100;
const VIEWPORT_MAX = 4096;
const LATENCY_MAX_MS = 10_000;
const TOUCH_POINTS = 5;
const QUERY_MAX_CHARS = 256;

export interface EmulatedViewport {
  readonly width: number;
  readonly height: number;
  readonly deviceScaleFactor?: number;
  readonly isMobile?: boolean;
  readonly hasTouch?: boolean;
}

/** What is emulated on a tab now; null when nothing is. */
export interface TabEmulationState {
  readonly viewport?: EmulatedViewport;
  readonly colorScheme?: "light" | "dark" | "no-preference";
  readonly reducedMotion?: "reduce" | "no-preference";
  readonly offline?: boolean;
  readonly latencyMs?: number;
}

type EmulationRequest = { readonly reset: true } | TabEmulationState;

const isPlainObject = (value: unknown): value is Record<string, unknown> =>
  value !== null && typeof value === "object" && !Array.isArray(value);

/** observe({ query }): undefined when absent, null when malformed (refused), else the checked query. */
export function parseObserveQuery(raw: unknown): DomObserveQuery | undefined | null {
  if (raw === undefined) return undefined;
  if (!isPlainObject(raw)) return null;
  const keys = Object.keys(raw);
  if (keys.length === 0 || keys.some((key) => key !== "text" && key !== "role" && key !== "name")) return null;
  const out: { text?: string; role?: string; name?: string } = {};
  for (const key of keys as Array<"text" | "role" | "name">) {
    const value = raw[key];
    if (typeof value !== "string" || value.trim().length === 0 || value.length > QUERY_MAX_CHARS) return null;
    out[key] = value;
  }
  return out;
}

function parseViewport(raw: unknown): EmulatedViewport | null {
  if (!isPlainObject(raw)) return null;
  if (Object.keys(raw).some((key) => !["width", "height", "deviceScaleFactor", "isMobile", "hasTouch"].includes(key))) return null;
  const { width, height, deviceScaleFactor, isMobile, hasTouch } = raw;
  const edge = (v: unknown): v is number => Number.isSafeInteger(v) && (v as number) >= VIEWPORT_MIN && (v as number) <= VIEWPORT_MAX;
  if (!edge(width) || !edge(height)) return null;
  if (deviceScaleFactor !== undefined && (typeof deviceScaleFactor !== "number" || !Number.isFinite(deviceScaleFactor) || deviceScaleFactor < 0.5 || deviceScaleFactor > 4)) return null;
  if ((isMobile !== undefined && typeof isMobile !== "boolean") || (hasTouch !== undefined && typeof hasTouch !== "boolean")) return null;
  return {
    width,
    height,
    ...(typeof deviceScaleFactor === "number" ? { deviceScaleFactor } : {}),
    ...(typeof isMobile === "boolean" ? { isMobile } : {}),
    ...(typeof hasTouch === "boolean" ? { hasTouch } : {}),
  };
}

/** The checked emulate request (the contract's bounds, again), or null: nothing is sent for a null. */
export function parseEmulation(raw: unknown): EmulationRequest | null {
  if (!isPlainObject(raw)) return null;
  const keys = Object.keys(raw);
  const allowed = ["viewport", "colorScheme", "reducedMotion", "offline", "latencyMs", "reset"];
  if (keys.length === 0 || keys.some((key) => !allowed.includes(key))) return null;
  if ("reset" in raw) return raw["reset"] === true && keys.length === 1 ? { reset: true } : null;
  const out: { -readonly [K in keyof TabEmulationState]: TabEmulationState[K] } = {};
  if (raw["viewport"] !== undefined) {
    const viewport = parseViewport(raw["viewport"]);
    if (!viewport) return null;
    out.viewport = viewport;
  }
  const scheme = raw["colorScheme"];
  if (scheme !== undefined) {
    if (scheme !== "light" && scheme !== "dark" && scheme !== "no-preference") return null;
    out.colorScheme = scheme;
  }
  const motion = raw["reducedMotion"];
  if (motion !== undefined) {
    if (motion !== "reduce" && motion !== "no-preference") return null;
    out.reducedMotion = motion;
  }
  if (raw["offline"] !== undefined) {
    if (typeof raw["offline"] !== "boolean") return null;
    out.offline = raw["offline"];
  }
  const latency = raw["latencyMs"];
  if (latency !== undefined) {
    if (!Number.isSafeInteger(latency) || (latency as number) < 0 || (latency as number) > LATENCY_MAX_MS) return null;
    out.latencyMs = latency as number;
  }
  return out;
}

interface CdpStep {
  readonly method: string;
  readonly params: Record<string, unknown>;
}

/** The CDP calls that move the tab from one emulation to the next; only what changed is sent. */
export function emulationSteps(previous: TabEmulationState | null, next: TabEmulationState | null): ReadonlyArray<CdpStep> {
  const before = previous ?? {};
  const after = next ?? {};
  const steps: CdpStep[] = [];
  const vb = before.viewport;
  const va = after.viewport;
  const sameViewport = vb === va || (vb !== undefined && va !== undefined && JSON.stringify(vb) === JSON.stringify(va));
  if (!sameViewport) {
    const view = va ?? { width: DEFAULT_VIEWPORT.width, height: DEFAULT_VIEWPORT.height, deviceScaleFactor: 1, isMobile: false };
    steps.push({
      method: "Emulation.setDeviceMetricsOverride",
      params: { width: view.width, height: view.height, deviceScaleFactor: view.deviceScaleFactor ?? (va ? 0 : 1), mobile: view.isMobile === true, screenWidth: view.width, screenHeight: view.height },
    });
  }
  if ((vb?.hasTouch === true) !== (va?.hasTouch === true)) {
    steps.push({ method: "Emulation.setTouchEmulationEnabled", params: va?.hasTouch === true ? { enabled: true, maxTouchPoints: TOUCH_POINTS } : { enabled: false } });
  }
  if (before.colorScheme !== after.colorScheme || before.reducedMotion !== after.reducedMotion) {
    steps.push({
      method: "Emulation.setEmulatedMedia",
      params: {
        media: "",
        features: [
          { name: "prefers-color-scheme", value: after.colorScheme ?? DEFAULT_MEDIA.colorScheme },
          { name: "prefers-reduced-motion", value: after.reducedMotion ?? DEFAULT_MEDIA.reducedMotion },
        ],
      },
    });
  }
  const offline = { before: before.offline === true, after: after.offline === true };
  const latency = { before: before.latencyMs ?? 0, after: after.latencyMs ?? 0 };
  if (offline.before !== offline.after || latency.before !== latency.after) {
    steps.push({ method: "Network.emulateNetworkConditions", params: { offline: offline.after, latency: latency.after, downloadThroughput: -1, uploadThroughput: -1 } });
  }
  return steps;
}

async function serveEmulate(tab: LiveTabHandle, requestId: string, request: Readonly<Record<string, unknown>>, expired: () => boolean): Promise<ScreenTabOutcome> {
  const parsed = parseEmulation(request["emulation"]);
  if (parsed === null) return refused("params_not_allowed");
  const page = tab.page;
  if (typeof page.sendCdp !== "function" || !tab.emulation) return refused("unsupported_op");
  const isReset = "reset" in parsed;
  if (!isReset && tab.pendingDialog !== null) return refused("unavailable");
  const previous = tab.emulation.current;
  const next = isReset ? null : (() => {
    const merged = { ...(previous ?? {}), ...parsed };
    return Object.keys(merged).length > 0 ? merged : null;
  })();
  const steps = emulationSteps(previous, next);
  if (expired()) return refused("expired");
  // Recorded before sending, so a later reset clears whatever part of the plan landed.
  tab.emulation.current = next;
  for (const [index, step] of steps.entries()) {
    try {
      await page.sendCdp(step.method, step.params);
    } catch {
      return index === 0 ? refused("unavailable") : { kind: "unknown", reason: "lost_channel" };
    }
  }
  return dispatchedOk(requestId, { emulation: next ?? {} });
}

const STORAGE_KINDS = ["cookies", "local_storage", "session_storage", "indexed_db", "cache_storage", "service_workers"] as const;
type StorageKind = (typeof STORAGE_KINDS)[number];
const CDP_STORAGE_TYPE: Readonly<Record<Exclude<StorageKind, "session_storage">, string>> = {
  cookies: "cookies",
  local_storage: "local_storage",
  indexed_db: "indexeddb",
  cache_storage: "cache_storage",
  service_workers: "service_workers",
};

/** The storage kinds to clear: every kind when absent, else 1..6 distinct known kinds; null when malformed. */
export function parseStorageKinds(raw: unknown): ReadonlyArray<StorageKind> | null {
  if (raw === undefined) return STORAGE_KINDS;
  if (!Array.isArray(raw) || raw.length === 0 || raw.length > STORAGE_KINDS.length) return null;
  const kinds: StorageKind[] = [];
  for (const item of raw) {
    const kind = STORAGE_KINDS.find((known) => known === item);
    if (kind === undefined || kinds.includes(kind)) return null;
    kinds.push(kind);
  }
  return kinds;
}

function currentOrigin(page: PageLike): string | null {
  try {
    const url = new URL(page.url());
    return url.protocol === "http:" || url.protocol === "https:" ? url.origin : null;
  } catch {
    return null;
  }
}

async function serveClearStorage(tab: LiveTabHandle, requestId: string, request: Readonly<Record<string, unknown>>, expired: () => boolean): Promise<ScreenTabOutcome> {
  const kinds = parseStorageKinds(request["storages"]);
  if (kinds === null) return refused("params_not_allowed");
  const page = tab.page;
  if (typeof page.sendCdp !== "function") return refused("unsupported_op");
  if (tab.pendingDialog !== null) return refused("unavailable");
  const origin = currentOrigin(page);
  if (origin === null) return refused("params_not_allowed");
  if (expired()) return refused("expired");
  const storageTypes = kinds.flatMap((kind) => (kind === "session_storage" ? [] : [CDP_STORAGE_TYPE[kind]]));
  let started = false;
  try {
    if (storageTypes.length > 0) {
      started = true;
      await page.sendCdp("Storage.clearDataForOrigin", { origin, storageTypes: storageTypes.join(",") });
    }
    if (kinds.includes("session_storage")) {
      started = true;
      // The tab's own origin only: the page may have navigated meanwhile, so the origin is checked in the page.
      const expression = "(function(o){try{if(location.origin!==o)return false;sessionStorage.clear();return true;}catch(e){return false;}})(" + JSON.stringify(origin) + ")";
      const res = (await page.sendCdp("Runtime.evaluate", { expression, returnByValue: true, silent: true })) as { result?: { value?: unknown } } | undefined;
      if (res?.result?.value !== true) return { kind: "unknown", reason: "lost_channel" };
    }
  } catch {
    return started ? { kind: "unknown", reason: "lost_channel" } : refused("unavailable");
  }
  return dispatchedOk(requestId, { cleared: [...kinds], origin: redactUrl(origin) });
}

/** The ops this module serves; anything else is refused unsupported_op with nothing sent. */
export function executeTabExtraOp(input: {
  readonly tab: LiveTabHandle;
  readonly op: string;
  readonly requestId: string;
  readonly request: Readonly<Record<string, unknown>>;
  readonly expired: () => boolean;
}): Promise<ScreenTabOutcome> {
  const { tab, op, requestId, request, expired } = input;
  if (op === "emulate") return serveEmulate(tab, requestId, request, expired);
  if (op === "clear_storage") return serveClearStorage(tab, requestId, request, expired);
  return Promise.resolve(refused("unsupported_op"));
}

/** open / open_with_profile: the thread's context, a throwaway incognito one, or a refusal. A named
 * profile has no headless equivalent, so it is refused unsupported_op rather than opened elsewhere. */
export function openProfileOf(request: Readonly<Record<string, unknown>>): "default" | "incognito" | ScreenTabOutcome {
  if (request["op"] !== "open_with_profile") return "default";
  const profile = request["profile"];
  if (!isPlainObject(profile) || Object.keys(profile).some((key) => key !== "profileId" && key !== "incognito")) return refused("params_not_allowed");
  if (profile["incognito"] === true && profile["profileId"] === undefined) return "incognito";
  if (typeof profile["profileId"] === "string" && profile["incognito"] !== true) return refused("unsupported_op");
  return refused("params_not_allowed");
}

/** observe({ query }) on the delivered observation: the reply was redacted and admitted by the thread's
 * delivery fence as a whole first, so neither the fence verdict nor which elements come back depends on a
 * guess; an element whose withheld or redacted content held the guess never matches. */
export function filterObservedByQuery(obs: Observation, query: DomObserveQuery | undefined): Observation {
  if (!query || (query.text === undefined && query.name === undefined && query.role === undefined)) return obs;
  const has = (value: string | undefined, needle: string | undefined): boolean =>
    needle === undefined || (value ?? "").toLowerCase().includes(needle.trim().toLowerCase());
  const elements = obs.elements.filter((el) => {
    if ((query.text !== undefined || query.name !== undefined) && el.omitted !== undefined) return false;
    return has(el.role, query.role) && has(el.name, query.name) && has((el.name ?? "") + " " + (el.text ?? ""), query.text);
  });
  return { ...obs, elements };
}

/** The reply of an observe with a query, filtered after the delivery fence; any other reply is unchanged. */
export function filterQueryReply(op: string, request: Readonly<Record<string, unknown>>, outcome: ScreenTabOutcome): ScreenTabOutcome {
  if (op !== "observe" || outcome.kind !== "ok") return outcome;
  const query = parseObserveQuery(request["query"]);
  const value = outcome.value as Observation | undefined;
  if (!query || !value || !Array.isArray(value.elements)) return outcome;
  return { ...outcome, value: filterObservedByQuery(value, query) };
}
