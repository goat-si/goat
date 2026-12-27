// Port methods for Browser 4.1 (2026-12-09): waitForFunction, waitForDownload, printPdf, exportHar, routeTab and
// unrouteTab, plus the profile checks openAgentTab runs for screen.openTab({ profileId | incognito }).
//
// Every debugger call goes through the tab's own session (never the agent lease). The reads follow evaluate's fence:
// refused redaction_refused on a page fenced by a secret fill, the masking memory refreshed from the page first, the
// page tainted for later fills like evaluate taints it, and every string passed through the thread's masking session.
import { checkBlockedEvaluateExpression } from "@goat2/secret-redaction";
import { isBrowserPartition, resolvePartitionScope } from "../BrowserSession.ts";
import { GOAT2_BROWSER_PARTITION, type DesktopPreviewTabState } from "../previewContracts.ts";
import { maskAndAdmitJsonValue } from "./AutomationEvaluateResult.ts";
import { buildHar, type HarLog } from "./AutomationHar.ts";
import { maskInspectReply, type InspectContext, type InspectTabRecord } from "./AutomationInspectActions.ts";
import { DispatchExpiredError, failedOpenReason, refusal, type AgentTabRef, type AutomationReceipt, type AutomationRefusal } from "./AutomationPort.ts";
import { parseThreadKey, type AutomationCdpSession, type AutomationTabSource } from "./AutomationPortsContract.ts";
import { EffectRefusedError, ROUTE_MAX_PER_TAB, type AgentRouteKeeper, type RouteSpec } from "./AutomationRoutes.ts";
import { captureExemption } from "../captureRedactionPolicy.ts";
import { createDocIdentityReader, liveOriginOf } from "./AutomationSecretFence.ts";
import { createSecretRefresher } from "./AutomationSecretRefresh.ts";
import { scrubLogUrl } from "./Observation.ts";
import { scanPdfText } from "../../screen/PdfText.ts";

export const MAX_WAIT_FUNCTION_CHARS = 16_384;
export const PDF_MAX_BYTES = 4 * 1024 * 1024;
const PDF_TIMEOUT_MS = 20_000;
const TEXT_PROBE_TIMEOUT_MS = 5_000;
const MAX_PRINT_CHECK_CHARS = 8_000_000;
const MAX_PATH_CHARS = 4_096;
const DOWNLOAD_POLL_MS = 100;
const DOWNLOAD_START_GRACE_MS = 0;
const PAPER: Readonly<Record<string, readonly [number, number]>> = {
  letter: [8.5, 11], legal: [8.5, 14], a4: [8.27, 11.69], a3: [11.69, 16.54], tabloid: [11, 17],
};

export interface AgentTabProfile { readonly profileId?: string; readonly incognito?: boolean }
export interface PdfOptions { readonly landscape?: boolean; readonly printBackground?: boolean; readonly scale?: number; readonly paper?: string; readonly pageRanges?: string }
export interface DownloadQuery { readonly filename?: string; readonly urlIncludes?: string; readonly timeoutMs: number }
export interface DownloadInfo { readonly filename: string; readonly path: string; readonly bytes: number; readonly mimeType: string; readonly state: string; readonly url: string; /** Why the browser refused it before it started. */ readonly reason?: string }
export interface WaitResult { readonly status: "met" | "timeout"; readonly met: boolean }

/** The Browser 4.1 methods of AutomationPort; all optional so an older build answers unsupported_op. */
export interface AutomationLeapfrogPort {
  waitForFunction?(ref: AgentTabRef, expression: string, options: { readonly timeoutMs: number; readonly pollingMs: number; readonly deadlineAt?: number }): Promise<{ readonly value: WaitResult & { readonly value?: unknown; readonly polls: number } } | AutomationRefusal>;
  waitForDownload?(ref: AgentTabRef, query: DownloadQuery, options?: { readonly deadlineAt?: number }): Promise<{ readonly value: WaitResult & { readonly download?: DownloadInfo } } | AutomationRefusal>;
  printPdf?(ref: AgentTabRef, options: PdfOptions, deadline?: { readonly deadlineAt?: number }): Promise<{ readonly value: { readonly base64: string; readonly pages: number; readonly bytes: number } } | AutomationRefusal>;
  exportHar?(ref: AgentTabRef, query: { readonly url?: string; readonly limit?: number }): Promise<{ readonly value: { readonly har: HarLog; readonly matched: number; readonly dropped: number } } | AutomationRefusal>;
  routeTab?(requestId: string, ref: AgentTabRef, spec: RouteSpec, options?: { readonly deadlineAt?: number }): Promise<{ readonly receipt: AutomationReceipt; readonly routes?: number }>;
  unrouteTab?(requestId: string, ref: AgentTabRef, pattern: string | undefined, options?: { readonly deadlineAt?: number }): Promise<{ readonly receipt: AutomationReceipt; readonly routes?: number; readonly clearPending?: true }>;
}

interface LeapfrogTabRecord extends InspectTabRecord { readonly surfaceGeneration: number; readonly threadKey: string; readonly closed: boolean; lastEffectAt?: number; lastEffectStartedAt?: number; readonly claim?: { readonly privateContents: ReadonlySet<number> } }

export interface LeapfrogContext extends Omit<InspectContext, "live" | "requestEmulationClear" | "consoleErrorsOf"> {
  readonly live: (ref: AgentTabRef) => { readonly tab: LeapfrogTabRecord; readonly state: DesktopPreviewTabState } | AutomationRefusal;
  readonly agentTabs: ReadonlyMap<string, LeapfrogTabRecord>;
  readonly routes: AgentRouteKeeper;
  readonly now: () => number;
}

// --- Profiles (screen.openTab({ url, profileId | incognito })) ---

/** The renderer's profile id: "incognito" is the in-memory profile. */
export const rendererProfileId = (profile: AgentTabProfile): string => (profile.incognito === true ? "incognito" : profile.profileId ?? "");

/** Refusal before anything opens: unwired desktop, a malformed id, or a named profile the person has not set up. */
export function agentProfileRefusal(tabs: Pick<AutomationTabSource, "guestPartition" | "hasPartition">, threadKey: string, profile: AgentTabProfile): AutomationRefusal | null {
  if (typeof tabs.guestPartition !== "function" || typeof tabs.hasPartition !== "function") {
    return refusal("method_not_allowed", "Browser profiles for agent tabs are not wired on this desktop build; nothing was opened.");
  }
  if (profile.incognito === true) return profile.profileId === undefined ? null : refusal("params_not_allowed", "Pass profileId or incognito, not both.");
  const id = profile.profileId ?? "";
  if (!/^[A-Za-z0-9_-]{1,64}$/.test(id)) return refusal("params_not_allowed", "profileId is 1 to 64 letters, digits, _ or -.");
  if (id === "default") return null;
  const environmentId = parseThreadKey(threadKey)?.environmentId;
  if (environmentId === undefined) return refusal("not_owner", "The thread key is not a scoped thread key.");
  // Only a profile the person already uses in this app: an agent never creates a new persistent profile.
  return tabs.hasPartition(resolvePartitionScope(environmentId, id).partition) ? null : refusal("params_not_allowed", "No browser profile with that id is set up on this desktop; nothing was opened.");
}

/** Whether a guest's actual partition is the one the profile asked for (never the default for another profile). */
export function partitionMatchesProfile(partition: string, threadKey: string, profile: AgentTabProfile, tabNonce?: string): boolean {
  if (!isBrowserPartition(partition)) return false;
  if (profile.profileId === "default" && profile.incognito !== true) return partition === GOAT2_BROWSER_PARTITION;
  const environmentId = parseThreadKey(threadKey)?.environmentId;
  if (environmentId === undefined) return false;
  // Exactly the partition the renderer resolves for this profile ("incognito": the tab's own hashed in-memory partition).
  return partition === resolvePartitionScope(environmentId, rendererProfileId(profile), profile.incognito === true, profile.incognito === true ? tabNonce : undefined).partition;
}

/**
 * After the guest attached (on about:blank): read its partition back and load the page only when it is the requested
 * profile. Anything else closes the tab before the page loads (an older renderer would have used the default profile).
 */
export async function landAgentTabInProfile(input: {
  readonly tabs: Pick<AutomationTabSource, "guestPartition" | "navigate" | "state">;
  readonly requestId: string;
  readonly runtimeTabId: string;
  readonly threadKey: string;
  readonly profile: AgentTabProfile;
  readonly url: string;
  readonly deadlineAt?: number | undefined;
  readonly close: () => void;
}): Promise<AutomationRefusal | Extract<AutomationReceipt, { kind: "unknown" }> | null> {
  const actual = input.tabs.guestPartition?.(input.runtimeTabId) ?? null;
  if (actual === null || !partitionMatchesProfile(actual, input.threadKey, input.profile, input.runtimeTabId)) {
    input.close();
    return refusal("method_not_allowed", "The tab did not open in the requested browser profile, so it was closed before the page loaded.");
  }
  try {
    await input.tabs.navigate(input.runtimeTabId, input.url, input.deadlineAt);
    return null;
  } catch (error) {
    // Read before the tab closes, which drops its state.
    const status = input.tabs.state(input.runtimeTabId)?.navStatus;
    if (status?.kind === "LoadFailed" && status.committed === true) return null;
    const failed = failedOpenReason(status);
    input.close();
    if (error instanceof DispatchExpiredError) {
      return refusal("expired", "The page could not be loaded in the profile tab before the deadline; the tab was closed.");
    }
    // The load went out: stopped at the deadline or answered with a download, it may have had an effect.
    return { kind: "unknown", requestId: input.requestId, reason: failed ?? "lost_channel" };
  }
}

// --- Reads ---

/** A download's URL as an agent may see it. blob: and data: records hold only their scheme (sanitizeDownloadUrl). */
const agentDownloadUrl = (url: string): string => (url === "blob:" || url === "data:" ? url : scrubLogUrl(url));

function withTimeout<T>(promise: Promise<T>, ms: number): Promise<T | null> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  return Promise.race([promise.catch(() => null), new Promise<null>((resolve) => { timer = setTimeout(() => resolve(null), ms); })]).finally(() => clearTimeout(timer));
}

async function sessionOf(tabs: Pick<AutomationTabSource, "cdp">, runtimeTabId: string): Promise<AutomationCdpSession | AutomationRefusal> {
  const session = await tabs.cdp(runtimeTabId);
  if (session === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
  if (session === null || session === "unavailable") return refusal("unavailable", "The tab's debugger is not available; try again.");
  if (session.devtoolsOpen()) return refusal("devtools_open", "DevTools holds this tab's debugger.");
  return session;
}

interface PrintFrame { readonly frame?: { readonly securityOrigin?: unknown }; readonly childFrames?: ReadonlyArray<PrintFrame> }

const frameOrigin = (tree: PrintFrame | undefined): string | null => {
  const origin = tree?.frame?.securityOrigin;
  return typeof origin === "string" ? origin : null;
};

/** Whether any frame below the main frame is from another origin (or opaque): its content prints but cannot be checked. */
export function hasForeignFrame(tree: PrintFrame | undefined): boolean {
  const top = tree?.frame?.securityOrigin;
  if (typeof top !== "string") return true;
  const walk = (node: PrintFrame): boolean =>
    (node.childFrames ?? []).some((child) => child.frame?.securityOrigin !== top || walk(child));
  return walk(tree ?? {});
}

/** Every string of the page's DOM snapshot (text, attribute and field values, closed shadow roots and same-process
 *  frames included), image data urls left out; null when the page is too large to check. */
export function printCheckText(strings: ReadonlyArray<string>): string | null {
  let total = 0;
  const kept: string[] = [];
  for (const value of strings) {
    if (value.startsWith("data:image/")) continue;
    total += value.length + 1;
    if (total > MAX_PRINT_CHECK_CHARS) return null;
    kept.push(value);
  }
  return kept.join("\n");
}

/** CDP Runtime.evaluate's by-value result read as JavaScript truthiness. */
export function cdpTruthy(result: { readonly type?: unknown; readonly value?: unknown; readonly unserializableValue?: unknown } | undefined): boolean {
  if (!result || result.type === "undefined") return false;
  if (typeof result.unserializableValue === "string") return !["NaN", "-0", "0n"].includes(result.unserializableValue);
  if (result.type === "object") return result.value !== null;
  return Boolean(result.value);
}

const isSideEffectError = (details: unknown): boolean =>
  /side-effect/i.test(JSON.stringify((details as { exception?: { description?: unknown } } | null)?.exception?.description ?? ""));

export function createLeapfrogActions(ctx: LeapfrogContext) {
  const readDoc = createDocIdentityReader(ctx.tabs);
  const historyWired = typeof ctx.tabs.mainFrameHistoryEntryId === "function";
  const refreshSecrets = createSecretRefresher(ctx);
  const consumedDownloads = new Map<string, Set<string>>();

  const exemptionOf = (ref: AgentTabRef) => captureExemption(() => ctx.fence.captureTaint(ref.tabId, ctx.threadKey));
  /** What a print is checked for: everything, only frames of other sites (a local page), or nothing. A value GOAT filled is
   * looked for in every case (printChecker). */
  const printScreening = (ref: AgentTabRef, origin: string | null): "full" | "frames" | "off" => {
    const exemption = exemptionOf(ref);
    if (exemption.everything()) return "off";
    return exemption.frame(origin ?? undefined) ? "frames" : "full";
  };
  /** Refuses a page that holds a secret, else answers the check for the printed text. */
  const printChecker = async (ref: AgentTabRef, full: boolean): Promise<AutomationRefusal | ((text: string) => boolean)> => {
    const sources = await ctx.tabs.observeSources(ref.tabId);
    if (sources === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
    if (sources === null || sources === "unavailable") return refusal("unavailable", "The page could not be read to check it for secrets; try again.");
    const shown = printCheckText(sources.snapshot.strings);
    if (shown === null) return refusal("redaction_refused", "The page is too large to check for secrets before printing.");
    const masking = ctx.sessions.masking(ctx.threadKey);
    if ("kind" in masking) return masking;
    const exemption = exemptionOf(ref);
    const holdsSecret = (text: string) => exemption.holdsFilled([text, text.replace(/\n/gu, "")]) || (full && masking.redactText(masking.maskDynamic(text)) !== text);
    if (holdsSecret(shown)) return refusal("redaction_refused", "The page shows a secret; it is not printed.");
    return holdsSecret;
  };
  const fenced = (ref: AgentTabRef, origin: string | null) => ctx.fence.isFenced(ref.tabId, ctx.threadKey, origin, readDoc, historyWired);

  /** evaluate's taint: this document and every live same-origin tab of the thread, before page JS runs. */
  const taint = async (ref: AgentTabRef, origin: string | null) => {
    const ids = new Set<string>([ref.tabId]);
    if (origin !== null) {
      for (const [runtimeTabId, tab] of ctx.agentTabs) {
        if (tab.threadKey !== ctx.threadKey || tab.closed) continue;
        const st = ctx.tabs.state(runtimeTabId);
        if (st && liveOriginOf(st, tab.url) === origin) ids.add(runtimeTabId);
      }
    }
    const docs = await Promise.all([...ids].map(async (runtimeTabId) => ({ runtimeTabId, ...(await readDoc(runtimeTabId)) })));
    ctx.fence.recordEvaluate({ threadKey: ctx.threadKey, origin, runtimeTabId: ref.tabId, historyWired, docs });
  };

  return {
    async waitForFunction(ref: AgentTabRef, expression: string, options: { readonly timeoutMs: number; readonly pollingMs: number; readonly deadlineAt?: number }) {
      const first = ctx.live(ref);
      if ("kind" in first) return first;
      if (typeof expression !== "string" || expression.trim().length === 0 || expression.length > MAX_WAIT_FUNCTION_CHARS) {
        return refusal("params_not_allowed", "waitForFunction takes an expression of 1 to 16384 characters.");
      }
      const verdict = checkBlockedEvaluateExpression(expression);
      if (verdict.blocked) return refusal("redaction_refused", verdict.reason.replace(/^evaluate/, "waitForFunction"));
      const session = await sessionOf(ctx.tabs, ref.tabId);
      if ("kind" in session) return session;
      const deadline = Math.min(performance.now() + options.timeoutMs, options.deadlineAt ?? Number.POSITIVE_INFINITY);
      let preparedOrigin: string | null | undefined;
      let polls = 0;
      while (true) {
        const checked = ctx.live(ref);
        if ("kind" in checked) return checked;
        const origin = liveOriginOf(checked.state, checked.tab.url);
        const step = await ctx.fence.withOriginGate(ctx.threadKey, origin, async (): Promise<AutomationRefusal | { readonly met: true; readonly value: unknown } | null> => {
          if (await fenced(ref, origin)) return refusal("redaction_refused", "waitForFunction is unavailable after filling a secret until the filled page navigates to a new document or closes.");
          if (preparedOrigin !== origin) {
            const pre = await refreshSecrets(ref);
            if (pre) return pre;
            await taint(ref, origin);
            preparedOrigin = origin;
          }
          const left = Math.max(50, Math.floor(deadline - performance.now()));
          const evaluated = (await withTimeout(
            session.send("Runtime.evaluate", { expression, throwOnSideEffect: true, returnByValue: true, silent: true, userGesture: false, awaitPromise: false, timeout: Math.min(1_000, left) }),
            Math.min(1_000, left) + 500,
          )) as { result?: { type?: unknown; value?: unknown; unserializableValue?: unknown }; exceptionDetails?: unknown } | null;
          if (evaluated === null) return refusal("unavailable", "The page did not answer the expression; try again.");
          if (evaluated.exceptionDetails !== undefined) {
            return refusal("evaluation_failed", isSideEffectError(evaluated.exceptionDetails)
              ? "waitForFunction expressions must be read-only; the browser refused a side effect and nothing changed."
              : "The expression threw; nothing changed (fix it or catch inside it).");
          }
          if (!cdpTruthy(evaluated.result)) return null;
          // Met: the same post-checks as evaluate before any value leaves the desktop.
          const after = ctx.live(ref);
          if ("kind" in after) return after;
          const afterOrigin = liveOriginOf(after.state, after.tab.url);
          if (afterOrigin !== origin || (await fenced(ref, afterOrigin))) return refusal("redaction_refused", "The page changed while the value was read; the value is withheld.");
          const post = await refreshSecrets(ref);
          if (post) return post;
          const masked = maskAndAdmitJsonValue(ctx.sessions, ctx.threadKey, evaluated.result?.value ?? null);
          return "kind" in masked ? masked : { met: true, value: masked.value };
        });
        polls += 1;
        if (step !== null) {
          if ("kind" in step) return step;
          return { value: { status: "met" as const, met: true, value: step.value, polls } };
        }
        const left = deadline - performance.now();
        if (left <= 0) return { value: { status: "timeout" as const, met: false, polls } };
        await new Promise((resolve) => setTimeout(resolve, Math.min(options.pollingMs, left)));
      }
    },

    async waitForDownload(ref: AgentTabRef, query: DownloadQuery, options?: { readonly deadlineAt?: number }) {
      const first = ctx.live(ref);
      if ("kind" in first) return first;
      if (await fenced(ref, liveOriginOf(first.state, first.tab.url))) return refusal("redaction_refused", "Download waits are unavailable after a secret fill until the page navigates to a new document or closes.");
      const downloadsFor = ctx.tabs.downloadsFor;
      if (typeof downloadsFor !== "function") return refusal("method_not_allowed", "Download waits are not wired on this desktop build.");
      const consumed = consumedDownloads.get(ref.tabId) ?? new Set<string>();
      consumedDownloads.set(ref.tabId, consumed);
      const deadline = Math.min(performance.now() + query.timeoutMs, options?.deadlineAt ?? Number.POSITIVE_INFINITY);
      while (true) {
        const checked = ctx.live(ref);
        if ("kind" in checked) return checked;
        // Only a download this tab started after the agent's latest page action began, each answering one wait.
        const since = (checked.tab.lastEffectStartedAt ?? checked.tab.lastEffectAt ?? 0) - DOWNLOAD_START_GRACE_MS;
        const candidates = downloadsFor(ref.tabId)
          .filter((d) => d.startedAt >= since && !consumed.has(d.id) && !(d.webContentsId !== null && checked.tab.claim?.privateContents.has(d.webContentsId)))
          .filter((d) => query.filename === undefined || d.filename.toLowerCase().includes(query.filename.toLowerCase()))
          .filter((d) => query.urlIncludes === undefined || agentDownloadUrl(d.url).includes(query.urlIncludes))
          .sort((a, b) => a.startedAt - b.startedAt);
        // A refused download answers only when no other one is still on its way.
        const running = candidates.some((d) => d.state === "progressing");
        const done = candidates.find((d) => d.state !== "progressing" && !(running && d.refusedReason !== undefined));
        if (done) {
          consumed.add(done.id);
          const bytes = done.receivedBytes > 0 ? done.receivedBytes : done.state === "completed" && done.totalBytes > 0 ? done.totalBytes : 0;
          const download: DownloadInfo = {
            filename: done.filename,
            path: done.savePath.length <= MAX_PATH_CHARS ? done.savePath : "",
            bytes,
            mimeType: done.mimeType.slice(0, 128),
            state: done.state,
            url: agentDownloadUrl(done.url),
            ...(done.refusedReason !== undefined ? { reason: done.refusedReason } : {}),
          };
          return maskInspectReply(ctx.sessions, ctx.threadKey, { status: "met" as const, met: true, download });
        }
        if (performance.now() >= deadline) return { value: { status: "timeout" as const, met: false } };
        await new Promise((resolve) => setTimeout(resolve, Math.min(DOWNLOAD_POLL_MS, Math.max(0, deadline - performance.now()))));
      }
    },

    async printPdf(ref: AgentTabRef, options: PdfOptions, deadline?: { readonly deadlineAt?: number }) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      const origin = liveOriginOf(checked.state, checked.tab.url);
      if (await fenced(ref, origin)) return refusal("redaction_refused", "Printing is unavailable after a secret fill until the page navigates to a new document or closes.");
      if (ctx.tabs.hasOpenDialog?.(ref.tabId) === true) return refusal("unavailable", "A JavaScript dialog is open; answer it with tab.dialog first.");
      const session = await sessionOf(ctx.tabs, ref.tabId);
      if ("kind" in session) return session;
      const pre = await refreshSecrets(ref);
      if (pre) return pre;
      // Checked before printing, on everything the print can paint: a frame from another origin cannot be checked, and
      // every DOM string (closed shadow roots and print-only content included) must hold no page secret or token.
      const tree = (await withTimeout(session.send("Page.getFrameTree", {}), TEXT_PROBE_TIMEOUT_MS)) as { frameTree?: PrintFrame } | null;
      if (tree === null) return refusal("unavailable", "The page's frames could not be read to check it before printing; try again.");
      // The document's own origin, never the address: a sandboxed local page has none and is checked in full.
      const documentOrigin = frameOrigin(tree.frameTree);
      const mode = printScreening(ref, documentOrigin);
      if (mode !== "off" && hasForeignFrame(tree.frameTree)) return refusal("redaction_refused", "The page embeds a frame from another site, which cannot be checked for secrets; it is not printed.");
      if (exemptionOf(ref).forgot()) return refusal("redaction_refused", "GOAT filled more secrets than it can look for; restart GOAT to print again.");
      const unchecked = mode !== "full" && exemptionOf(ref).filled().length === 0;
      const holdsSecret = unchecked ? () => false : await printChecker(ref, mode === "full");
      if (typeof holdsSecret !== "function") return holdsSecret;
      const [width, height] = PAPER[options.paper ?? "letter"] ?? PAPER["letter"] ?? [8.5, 11];
      if (deadline?.deadlineAt !== undefined && performance.now() >= deadline.deadlineAt) return refusal("expired", "The deadline passed before the browser acted.");
      const printed = (await withTimeout(session.send("Page.printToPDF", {
        landscape: options.landscape === true,
        printBackground: options.printBackground === true,
        scale: options.scale ?? 1,
        paperWidth: width,
        paperHeight: height,
        ...(options.pageRanges !== undefined ? { pageRanges: options.pageRanges } : {}),
        displayHeaderFooter: false,
        generateTaggedPDF: false,
        generateDocumentOutline: false,
        preferCSSPageSize: false,
        transferMode: "ReturnAsBase64",
      }), PDF_TIMEOUT_MS)) as { data?: unknown } | null;
      if (typeof printed?.data !== "string") return refusal("unavailable", "The page could not be printed; check pageRanges and try again.");
      const bytes = Buffer.from(printed.data, "base64");
      if (bytes.length > PDF_MAX_BYTES) return refusal("image_too_large", "The PDF is larger than 4 MiB; print fewer pages.");
      const after = ctx.live(ref);
      if ("kind" in after) return after;
      const afterOrigin = liveOriginOf(after.state, after.tab.url);
      if (afterOrigin !== origin || (await fenced(ref, afterOrigin))) return refusal("redaction_refused", "The page changed while it was printed; the PDF is withheld.");
      const treeAfter = (await withTimeout(session.send("Page.getFrameTree", {}), TEXT_PROBE_TIMEOUT_MS)) as { frameTree?: PrintFrame } | null;
      const originAfter = frameOrigin(treeAfter?.frameTree);
      const filledMeanwhile = (unchecked && exemptionOf(ref).filled().length > 0) || exemptionOf(ref).forgot();
      if (originAfter !== documentOrigin || printScreening(ref, originAfter) !== mode || filledMeanwhile) {
        return refusal("redaction_refused", "The page changed while it was printed; the PDF is withheld.");
      }
      // The printed text, where it can be read, is checked again before the bytes leave the desktop.
      const scanned = unchecked ? { complete: true, text: "" } : scanPdfText(bytes);
      if (!scanned.complete) return refusal("redaction_refused", "The printed PDF could not be checked in full; it is withheld.");
      if (holdsSecret(scanned.text)) return refusal("redaction_refused", "The printed page holds a secret; the PDF is withheld.");
      const pages = (bytes.toString("latin1").match(/\/Type\s*\/Page(?![A-Za-z])/g) ?? []).length;
      return { value: { base64: printed.data, pages, bytes: bytes.length } };
    },

    async exportHar(ref: AgentTabRef, query: { readonly url?: string; readonly limit?: number }) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      if (await fenced(ref, liveOriginOf(checked.state, checked.tab.url))) {
        return refusal("redaction_refused", "Network reads are unavailable after a secret fill until the page navigates to a new document or closes.");
      }
      if (checked.tab.network === undefined) {
        const started = await ctx.startRecording(ref.tabId);
        if (started === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
        if (started !== true) return refusal("unavailable", "The tab's network record could not be started; try again.");
      }
      const recorder = ctx.agentTabs.get(ref.tabId)?.network;
      if (recorder === undefined) return refusal("unavailable", "The tab's network record is not available; try again.");
      const read = recorder.http({ ...(query.url !== undefined ? { url: query.url } : {}), limit: query.limit ?? 200 });
      return maskInspectReply(ctx.sessions, ctx.threadKey, { har: buildHar(read.entries, 0), matched: read.matched, dropped: read.dropped });
    },

    async routeTab(requestId: string, ref: AgentTabRef, spec: RouteSpec, options?: { readonly deadlineAt?: number }): Promise<{ readonly receipt: AutomationReceipt; readonly routes?: number }> {
      const checked = ctx.live(ref);
      if ("kind" in checked) return { receipt: checked };
      const origin = liveOriginOf(checked.state, checked.tab.url);
      // Under the origin's gate: no fill starts between this check and the route (fenceWithRoutes is the other half).
      return ctx.fence.withOriginGate(ctx.threadKey, origin, async () => {
        const gated = ctx.live(ref);
        if ("kind" in gated) return { receipt: gated };
        if (liveOriginOf(gated.state, gated.tab.url) !== origin) return { receipt: refusal("unavailable", "The tab navigated to a different origin before the route was added; retry the call.") };
        if (await fenced(ref, origin)) return { receipt: refusal("redaction_refused", "Routes are unavailable after filling a secret until the filled page navigates to a new document or closes.") };
        const session = await sessionOf(ctx.tabs, ref.tabId);
        if ("kind" in session) return { receipt: session };
        const receipt = await ctx.effect(
          requestId,
          "route|" + ref.tabId + "|" + JSON.stringify(spec),
          ref,
          async () => {
            const added = await ctx.routes.add(ref.tabId, spec, options?.deadlineAt);
            if (added === "too_many") throw new EffectRefusedError(refusal("params_not_allowed", "This tab already has " + ROUTE_MAX_PER_TAB + " routes; remove one with unroute first."));
            if (added === "devtools_open") throw new EffectRefusedError(refusal("devtools_open", "DevTools holds this tab's debugger."));
            if (added !== "ok") throw new Error("route " + added);
          },
          options?.deadlineAt,
          true,
        );
        return receipt.kind === "dispatched" ? { receipt, routes: ctx.routes.count(ref.tabId) } : { receipt };
      });
    },

    async unrouteTab(requestId: string, ref: AgentTabRef, pattern: string | undefined, options?: { readonly deadlineAt?: number }): Promise<{ readonly receipt: AutomationReceipt; readonly routes?: number; readonly clearPending?: true }> {
      const checked = ctx.live(ref);
      if ("kind" in checked) return { receipt: checked };
      let cleared = true;
      const receipt = await ctx.effect(
        requestId,
        "unroute|" + ref.tabId + "|" + (pattern ?? "*all*"),
        ref,
        async () => { cleared = await ctx.routes.remove(ref.tabId, pattern); },
        options?.deadlineAt,
        true,
      );
      return receipt.kind === "dispatched" ? { receipt, routes: ctx.routes.count(ref.tabId), ...(cleared ? {} : { clearPending: true as const }) } : { receipt };
    },
  };
}
