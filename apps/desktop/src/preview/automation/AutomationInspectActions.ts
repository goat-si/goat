// Port methods for the browser test ops (2026-12-09): emulateTab (tab.emulate), networkLog (tab.network), wsFrames
// (tab.wsFrames) and siteSnapshot (tab.analyze). Every debugger call goes through the tab's own session here, never
// the lease allowlist. Reads refuse redaction_refused on a page fenced by a secret fill (like evaluate) and pass the
// whole reply through the thread's masking session before it leaves the desktop.
import {
  emulationPlan,
  mergeEmulation,
  type PreviewColorScheme,
  type TabEmulationRequest,
  type TabEmulationState,
} from "../../screen/ScreenTabEmulate.ts";
import { createClearStorageAction, type StorageKind } from "./AutomationClearStorage.ts";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import { refusal, type AgentTabRef, type AutomationReceipt, type AutomationRefusal } from "./AutomationPort.ts";
import type { ActionContext } from "./AutomationActions.ts";
import { EMULATION_STEP_TIMEOUT_MS, runEmulationPlan, setAgentMedia } from "./AutomationEmulation.ts";
import type { NetworkIdleTracker } from "./AutomationNetworkIdle.ts";
import type { HttpEntry, NetworkQuery, NetworkRecorder, WsEntry, WsQuery } from "./AutomationNetworkRecorder.ts";
import type { AutomationLeapfrogPort } from "./AutomationLeapfrogActions.ts";
import type { AutomationCdpSession } from "./AutomationPortsContract.ts";
import { EffectRefusedError } from "./AutomationRoutes.ts";
import { createDocIdentityReader, liveOriginOf } from "./AutomationSecretFence.ts";
import { maskAndCapSlots, scrubLogUrl, type Slot } from "./Observation.ts";

/** Characters of text one inspect reply may carry after masking (the host trims to the cell's budget). */
const MAX_INSPECT_CHARS = 400_000;
const PROBE_TIMEOUT_MS = 3_000;

/** In an isolated world (a page cannot patch what it reads): timing, counts and storage KEY names, never values or
 *  resource-timing URLs. */
export const SITE_PROBE = String.raw`(() => {
  const nav = performance.getEntriesByType("navigation")[0];
  const ms = (v) => (typeof v === "number" && v >= 0 ? Math.round(v) : null);
  const timing = nav ? { ttfbMs: ms(nav.responseStart - nav.requestStart), domContentLoadedMs: ms(nav.domContentLoadedEventEnd - nav.startTime), loadMs: ms(nav.loadEventEnd - nav.startTime), transferBytes: ms(nav.transferSize) } : null;
  const keys = (area) => { try { const store = window[area]; const out = []; for (let i = 0; i < Math.min(store.length, 64); i++) { const key = store.key(i); if (typeof key === "string") out.push(key.slice(0, 128)); } return { keys: out, total: store.length }; } catch { return null; } };
  return { title: String(document.title || "").slice(0, 256), timing, dom: { elements: document.getElementsByTagName("*").length, frames: window.frames.length, scripts: document.scripts.length, images: document.images.length, forms: document.forms.length, links: document.links.length }, storage: { local: keys("localStorage"), session: keys("sessionStorage") } };
})()`;

export interface SiteProbe {
  readonly title?: string;
  readonly timing?: unknown;
  readonly dom?: unknown;
  readonly storage?: unknown;
}

export interface SiteSnapshot {
  readonly page: { readonly url: string; readonly origin: string | null; readonly title: string };
  readonly probe: SiteProbe | null;
  readonly probeSkipped?: "dialog_open" | "unavailable";
  readonly http: ReadonlyArray<HttpEntry>;
  readonly httpDropped: number;
  readonly ws: ReadonlyArray<WsEntry>;
  readonly consoleErrors: number;
  readonly emulation: TabEmulationState | null;
}

/** The browser test methods of AutomationPort (tab.emulate / network / wsFrames / analyze); all optional for older builds. */
export interface AutomationInspectPort extends AutomationLeapfrogPort {
  clearStorage?(requestId: string, ref: AgentTabRef, kinds: readonly StorageKind[], options?: { readonly deadlineAt?: number }): Promise<{ readonly receipt: AutomationReceipt; readonly origin?: string }>;
  /** Applies (or with reset clears) viewport, media and network emulation; cell-scoped (ScreenTabEmulate.ts). */
  emulateTab?(requestId: string, ref: AgentTabRef, request: TabEmulationRequest, options?: { readonly deadlineAt?: number }): Promise<{ readonly receipt: AutomationReceipt; readonly emulation?: TabEmulationState | null; readonly clearPending?: true }>;
  /** The tab's recorded HTTP requests, redacted and masked (AutomationNetworkRecorder.ts). */
  networkLog?(ref: AgentTabRef, query: NetworkQuery): Promise<{ readonly value: { readonly entries: ReadonlyArray<HttpEntry>; readonly matched: number; readonly dropped: number } } | AutomationRefusal>;
  /** Whether the page's network is idle now; content-free, so a page a secret was filled into answers too. */
  networkIdleState?(ref: AgentTabRef): Promise<{ readonly state: "quiet" | "busy" | "incomplete" } | AutomationRefusal>;
  /** The tab's recorded WebSocket frames, redacted and masked. */
  wsFrames?(ref: AgentTabRef, query: WsQuery): Promise<{ readonly value: { readonly entries: ReadonlyArray<WsEntry>; readonly matched: number; readonly dropped: number } } | AutomationRefusal>;
  /** Page, isolated-world probe, recorded traffic and emulation in one masked snapshot. */
  siteSnapshot?(ref: AgentTabRef): Promise<{ readonly value: SiteSnapshot } | AutomationRefusal>;
}

export interface InspectTabRecord {
  readonly webContentsId: number | null;
  url: string | null;
  emulation?: TabEmulationState | null;
  emulationMustClear?: boolean;
  emulationClearing?: Promise<boolean> | undefined;
  emulationApplying?: Promise<unknown> | undefined;
  network?: NetworkRecorder | undefined;
  networkIdle?: NetworkIdleTracker | undefined;
}

export interface InspectContext extends Pick<ActionContext, "threadKey" | "tabs" | "sessions" | "fence" | "effect"> {
  readonly now: () => number;
  readonly live: (ref: AgentTabRef) => { readonly tab: InspectTabRecord; readonly state: DesktopPreviewTabState } | AutomationRefusal;
  /** Starts (or finds) the tab's collector, which owns its recorder. */
  readonly startRecording: (runtimeTabId: string) => Promise<true | "devtools_open" | "unavailable">;
  /** Console errors and exceptions of the page so far; turns console events on for the tab when nothing has yet. */
  readonly consoleErrorsOf: (runtimeTabId: string) => Promise<number>;
  /** Marks the tab's emulation for clearing and tries now; false while it is still pending (retried until it lands). */
  readonly requestEmulationClear: (runtimeTabId: string) => Promise<boolean>;
}

/** Masks every string with the thread's masking session and admits it for delivery; bounded inputs only. */
export function maskInspectReply<T>(sessions: ActionContext["sessions"], threadKey: string, value: T): { readonly value: T } | AutomationRefusal {
  const masking = sessions.masking(threadKey);
  if ("kind" in masking) return masking;
  const copy = structuredClone(value) as unknown;
  const slots: Slot[] = [];
  // Entries are masked across their own fields (a value split over two fields is still caught) but not into the next
  // entry, and the url goes last: a scrubbed "?session=" must not read as "session=<next field>".
  const separator: Slot = { get: () => "\n", set: () => undefined, max: 1 };
  const walk = (node: unknown): void => {
    if (Array.isArray(node)) {
      node.forEach((item, index) => {
        if (typeof item === "string") slots.push({ get: () => node[index] as string, set: (next) => { node[index] = next; }, max: 4096 });
        else walk(item);
        slots.push(separator);
      });
    } else if (node !== null && typeof node === "object") {
      const record = node as Record<string, unknown>;
      const keys = Object.keys(record);
      for (const key of [...keys.filter((k) => k !== "url"), ...keys.filter((k) => k === "url")]) {
        if (typeof record[key] === "string") slots.push({ get: () => record[key] as string, set: (next) => { record[key] = next; }, max: 4096 });
        else walk(record[key]);
      }
    }
  };
  walk(copy);
  if (slots.length > 0) {
    maskAndCapSlots(slots, masking, MAX_INSPECT_CHARS);
    const admitted = sessions.admit(threadKey, slots);
    if ("kind" in admitted) return admitted;
  }
  return { value: copy as T };
}

const dialogProbe = (ctx: InspectContext, runtimeTabId: string) => () => ctx.tabs.hasOpenDialog?.(runtimeTabId) === true;

/** Clears the emulation. False when it is still pending: it is retried until it lands. */
async function clearedInTime(ctx: InspectContext, runtimeTabId: string): Promise<boolean> {
  const clearing = ctx.requestEmulationClear(runtimeTabId);
  // A dialog holds the renderer: the clear waits for it, and the host waits only briefly.
  if (dialogProbe(ctx, runtimeTabId)()) return false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  return Promise.race([
    clearing,
    new Promise<boolean>((resolve) => { timer = setTimeout(() => resolve(false), 2 * EMULATION_STEP_TIMEOUT_MS); }),
  ]).finally(() => clearTimeout(timer));
}

async function sessionOf(ctx: InspectContext, runtimeTabId: string): Promise<AutomationCdpSession | AutomationRefusal> {
  const session = await ctx.tabs.cdp(runtimeTabId);
  if (session === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
  if (session === null || session === "unavailable") return refusal("unavailable", "The tab's debugger is not available; try again.");
  return session;
}

function withTimeout<T>(promise: Promise<T>, ms: number): Promise<T | null> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  return Promise.race([promise.catch(() => null), new Promise<null>((resolve) => { timer = setTimeout(() => resolve(null), ms); })]).finally(() => clearTimeout(timer));
}

async function runSiteProbe(session: AutomationCdpSession): Promise<SiteProbe | null> {
  const tree = (await withTimeout(session.send("Page.getFrameTree", {}), PROBE_TIMEOUT_MS)) as { frameTree?: { frame?: { id?: unknown } } } | null;
  const frameId = tree?.frameTree?.frame?.id;
  if (typeof frameId !== "string") return null;
  const world = (await withTimeout(session.send("Page.createIsolatedWorld", { frameId, worldName: "goat-analyze", grantUniveralAccess: false }), PROBE_TIMEOUT_MS)) as { executionContextId?: unknown } | null;
  if (typeof world?.executionContextId !== "number") return null;
  const evaluated = (await withTimeout(
    session.send("Runtime.evaluate", { expression: SITE_PROBE, contextId: world.executionContextId, returnByValue: true, timeout: PROBE_TIMEOUT_MS }),
    PROBE_TIMEOUT_MS + 500,
  )) as { result?: { value?: unknown }; exceptionDetails?: unknown } | null;
  const value = evaluated?.exceptionDetails === undefined ? evaluated?.result?.value : undefined;
  return value !== null && typeof value === "object" ? (value as SiteProbe) : null;
}

export function createInspectActions(ctx: InspectContext) {
  const readDoc = createDocIdentityReader(ctx.tabs);
  const historyWired = typeof ctx.tabs.mainFrameHistoryEntryId === "function";
  /** The live tab when its page is not fenced by a secret fill, with its recorder running. */
  const readable = async (ref: AgentTabRef): Promise<{ readonly tab: InspectTabRecord; readonly state: DesktopPreviewTabState } | AutomationRefusal> => {
    const checked = ctx.live(ref);
    if ("kind" in checked) return checked;
    if (await ctx.fence.isFenced(ref.tabId, ctx.threadKey, liveOriginOf(checked.state, checked.tab.url), readDoc, historyWired)) {
      return refusal("redaction_refused", "Network and site reads are unavailable after a secret fill until the page navigates to a new document or closes.");
    }
    if (checked.tab.network === undefined) {
      const started = await ctx.startRecording(ref.tabId);
      if (started === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
      if (started !== true) return refusal("unavailable", "The tab's network record could not be started; try again.");
    }
    return ctx.live(ref);
  };

  return {
    clearStorage: createClearStorageAction(ctx),
    async emulateTab(
      requestId: string,
      ref: AgentTabRef,
      request: TabEmulationRequest,
      options?: { readonly deadlineAt?: number },
    ): Promise<{ readonly receipt: AutomationReceipt; readonly emulation?: TabEmulationState | null; readonly clearPending?: true }> {
      const checked = ctx.live(ref);
      if ("kind" in checked) return { receipt: checked };
      if ("reset" in request) {
        // Never refused for a dialog: the clear waits for it to close and is retried until it lands.
        let cleared = false;
        const receipt = await ctx.effect(
          requestId,
          "emulate|" + ref.tabId + "|reset",
          ref,
          async () => { cleared = await clearedInTime(ctx, ref.tabId); },
          options?.deadlineAt,
          true,
        );
        return receipt.kind === "dispatched" ? { receipt, emulation: null, ...(cleared ? {} : { clearPending: true as const }) } : { receipt };
      }
      const session = await sessionOf(ctx, ref.tabId);
      if ("kind" in session) return { receipt: session };
      const dialogOpen = dialogProbe(ctx, ref.tabId);
      if (dialogOpen()) return { receipt: refusal("unavailable", "A JavaScript dialog is open; answer it with tab.dialog first.") };
      const clearing = () => checked.tab.emulationMustClear === true || checked.tab.emulationClearing !== undefined;
      const stillClearing = refusal("unavailable", "The tab's last emulation is still being cleared; try again.");
      if (clearing() && !(await clearedInTime(ctx, ref.tabId))) return { receipt: stillClearing };
      // The session took a moment: the tab may have gone back to the person, and nothing would clear a plan sent now.
      const held = ctx.live(ref);
      if ("kind" in held) return { receipt: held };
      const { tab, state } = held;
      // What a repeated request is answered with; the plan is made once nothing else is under way.
      let next = mergeEmulation(tab.emulation ?? null, request);
      const receipt = await ctx.effect(
        requestId,
        "emulate|" + ref.tabId + "|" + JSON.stringify(request),
        ref,
        async () => {
          while (tab.emulationApplying) await tab.emulationApplying;
          if (clearing()) throw new EffectRefusedError(stillClearing);
          const now = ctx.live(ref);
          if ("kind" in now) throw new EffectRefusedError(now);
          const previous = tab.emulation ?? null, merged = mergeEmulation(previous, request);
          next = merged;
          const steps = emulationPlan(previous, merged, state.colorScheme as PreviewColorScheme);
          // Recorded before sending, so a later reset clears whatever part of the plan landed.
          // Until re-enable is acknowledged the reset must still restore scripts.
          const pending = previous?.javaScriptEnabled === false && merged?.javaScriptEnabled === true
            ? { ...merged, javaScriptEnabled: false } : merged;
          tab.emulation = pending;
          tab.emulationMustClear = false;
          setAgentMedia(state.webContentsId, merged);
          const zoom = ctx.tabs.zoomControl?.(ref.tabId) ?? undefined;
          const applying = runEmulationPlan(session, steps, dialogOpen, undefined, zoom, (restoreZoom) => { Object.assign(tab, { restoreZoom }); }).then((answer) => {
            // Settled here, before anything that waits for the plan goes on.
            if (tab.emulationApplying === applying) tab.emulationApplying = undefined;
            if (tab.emulation === pending) { if (answer === "ok") tab.emulation = merged; else tab.emulationMustClear = true; }
            return answer;
          });
          tab.emulationApplying = applying;
          const ran = await applying;
          if (ran !== "ok") {
            // Part of the plan may have landed, and the page zoom was changed for it.
            await clearedInTime(ctx, ref.tabId);
            throw new Error("emulation " + ran);
          }
        },
        options?.deadlineAt,
        true,
      );
      return receipt.kind === "dispatched" ? { receipt, emulation: next } : { receipt };
    },

    async networkIdleState(ref: AgentTabRef) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      if (checked.tab.networkIdle === undefined) {
        const started = await ctx.startRecording(ref.tabId);
        if (started === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
        if (started !== true) return refusal("unavailable", "The tab's network record could not be started; try again.");
      }
      const recheck = ctx.live(ref);
      if ("kind" in recheck) return recheck;
      const idle = recheck.tab.networkIdle;
      return idle === undefined ? refusal("unavailable", "The tab's network record is not available; try again.") : { state: idle.state(ctx.now()) };
    },

    async networkLog(ref: AgentTabRef, query: NetworkQuery) {
      const checked = await readable(ref);
      if ("kind" in checked) return checked;
      const recorder = checked.tab.network;
      if (recorder === undefined) return refusal("unavailable", "The tab's network record is not available; try again.");
      const read = recorder.http(query);
      return maskInspectReply(ctx.sessions, ctx.threadKey, { entries: read.entries, matched: read.matched, dropped: read.dropped });
    },

    async wsFrames(ref: AgentTabRef, query: WsQuery) {
      const checked = await readable(ref);
      if ("kind" in checked) return checked;
      const recorder = checked.tab.network;
      if (recorder === undefined) return refusal("unavailable", "The tab's network record is not available; try again.");
      const read = recorder.ws(query);
      return maskInspectReply(ctx.sessions, ctx.threadKey, { entries: read.entries, matched: read.matched, dropped: read.dropped });
    },

    async siteSnapshot(ref: AgentTabRef): Promise<{ readonly value: SiteSnapshot } | AutomationRefusal> {
      const checked = await readable(ref);
      if ("kind" in checked) return checked;
      const { tab, state } = checked;
      const rawUrl = state.navStatus.kind === "Idle" ? tab.url ?? "" : state.navStatus.url;
      const url = scrubLogUrl(rawUrl);
      let origin: string | null = null;
      try { origin = url === "" ? null : new URL(url).origin; } catch { origin = null; }
      let probe: SiteProbe | null = null;
      let probeSkipped: SiteSnapshot["probeSkipped"];
      if (dialogProbe(ctx, ref.tabId)()) probeSkipped = "dialog_open";
      else {
        const session = await sessionOf(ctx, ref.tabId);
        probe = "kind" in session ? null : await runSiteProbe(session);
        if (probe === null) probeSkipped = "unavailable";
      }
      const consoleErrors = await ctx.consoleErrorsOf(ref.tabId);
      const http = tab.network?.http({ limit: 200 });
      const ws = tab.network?.ws({ limit: 200 });
      const snapshot: SiteSnapshot = {
        page: { url, origin, title: typeof probe?.title === "string" ? probe.title : state.navStatus.kind === "Idle" ? "" : state.navStatus.title.slice(0, 256) },
        probe,
        ...(probeSkipped !== undefined ? { probeSkipped } : {}),
        http: http?.entries ?? [],
        httpDropped: http?.dropped ?? 0,
        ws: ws?.entries ?? [],
        consoleErrors,
        emulation: tab.emulation ?? null,
      };
      return maskInspectReply(ctx.sessions, ctx.threadKey, snapshot);
    },
  };
}
