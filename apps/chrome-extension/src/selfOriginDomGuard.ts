// Layer 2 isolated-world DOM marker verification and capture generation guards.
// Protects signed-in GOAT control UIs even under custom domains or reverse proxies.

import { ISOLATED_WORLD_NAME, OWN_BAR } from "./controlBar.ts";
import type { CommandExecContext } from "./debuggerCommandExec.ts";
import { mapCdpCommandError, type AttachedTabRuntime } from "./debuggerPolicy.ts";
import { executeCaptureScreenshotHelper } from "./debuggerSessions.ts";
import { BridgeOperationError, isRecord, toErrorMessage, type CommandEffect } from "./protocol.ts";

export const GOAT_CONTROL_UI_DOM_MARKERS: readonly string[] = [
  'meta[name="goat-control-ui"]',
  "[data-goat-control-ui]",
  "[data-goat2-control-ui]",
  '[data-boot-shell="html"]',
  '[data-boot-shell="react"]',
  ".goat-boot[data-boot-shell]",
  '[data-boot-stalled="html"]',
  'script[src="/theme-boot.js"]',
  'script[src$="/theme-boot.js"]',
  "[data-host-shell] [data-host-app]",
  "[data-browser-host-root]",
  "[data-app-pages-root]",
  "[data-goat2-composer]",
  "[data-goat2-timeline-root]",
  "[data-goat2-thread-list]",
  "[data-goat2-inbox]",
  "[data-goat2-dock]",
  "[data-goat-brand]",
  "[data-goat2-browser-host]",
  "[data-goat2-remote-browser-tab]",
  "[data-goat2-host-browser-tab]",
];

export interface SelfOriginDomProbeResult {
  readonly isGoatControlUi: boolean;
  readonly marker: string | null;
  readonly matchedInEmbeddedFrame: boolean;
  readonly frameUrls: readonly string[];
  readonly locationHref: string | null;
  readonly incomplete: boolean;
  readonly crossOriginFrames: number;
}

const MAX_PROBE_ATTEMPTS = 2;
const SELF_ORIGIN_PROBE_TIMEOUT_MS = 5_000;

function toCanonicalHttpOrigin(raw: string | null | undefined): string | null {
  if (typeof raw !== "string" || raw.trim().length === 0) return null;
  try {
    const parsed = new URL(raw.trim());
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return null;
    return parsed.origin === "null" ? null : parsed.origin;
  } catch {
    return null;
  }
}

export function buildSelfOriginDomProbeExpression(): string {
  return `(() => {
    // __goat2SelfOriginDomProbe: Layer 2 self-origin DOM marker verification (read-only).
    const markers = ${JSON.stringify(GOAT_CONTROL_UI_DOM_MARKERS)};
    const ownBar = ${OWN_BAR};
    const frameUrls = [];
    const seenDocs = new Set();
    let frameCount = 0;
    let shadowCount = 0;
    let crossOriginFrames = 0;
    let matchedInEmbeddedFrame = false;
    let incomplete = false;

    const findMarkerInRoot = (root) => {
      for (let i = 0; i < markers.length; i += 1) {
        const sel = markers[i];
        try {
          const hit = root.querySelector(sel);
          if (hit && hit !== ownBar) return sel;
        } catch {}
      }
      return null;
    };

    const inspectRoot = (root, depth, inChildFrame) => {
      if (!root) return null;
      if (depth > 8) { incomplete = true; return null; }
      const direct = findMarkerInRoot(root);
      if (direct !== null) {
        if (inChildFrame) matchedInEmbeddedFrame = true;
        return direct;
      }
      if (typeof root.querySelectorAll === "function") {
        const frames = root.querySelectorAll("iframe, frame");
        for (let i = 0; i < frames.length; i += 1) {
          const frame = frames[i];
          if (!frame || frame === ownBar) continue;
          const rawSrc = (typeof frame.getAttribute === "function" ? frame.getAttribute("src") : "") || frame.src || "";
          if (rawSrc && frameUrls.length < 128) frameUrls.push(String(rawSrc));
          if (frameCount >= 64) { incomplete = true; break; }
          frameCount += 1;
          let innerDoc = null;
          try { innerDoc = frame.contentDocument || null; } catch { innerDoc = null; }
          if (innerDoc && !seenDocs.has(innerDoc)) {
            seenDocs.add(innerDoc);
            const nested = inspectRoot(innerDoc, depth + 1, true);
            if (nested !== null) return nested;
          } else if (!innerDoc && !inChildFrame) {
            crossOriginFrames += 1;
          }
        }
        const candidates = root.querySelectorAll("[data-host-shell], #root, body > *");
        for (let i = 0; i < candidates.length; i += 1) {
          const el = candidates[i];
          if (!el || el === ownBar || !el.shadowRoot) continue;
          if (shadowCount >= 64) { incomplete = true; break; }
          shadowCount += 1;
          const shadowHit = inspectRoot(el.shadowRoot, depth + 1, inChildFrame);
          if (shadowHit !== null) return shadowHit;
        }
      }
      return null;
    };

    seenDocs.add(document);
    const marker = inspectRoot(document, 0, false);
    let locationHref = null;
    try { locationHref = typeof document.location?.href === "string" ? document.location.href : null; } catch {}
    return { isGoatControlUi: marker !== null, marker, matchedInEmbeddedFrame, frameUrls, locationHref, incomplete, crossOriginFrames };
  })()`;
}

export function parseSelfOriginDomProbe(raw: unknown): SelfOriginDomProbeResult | null {
  if (!isRecord(raw) || !isRecord(raw["result"])) return null;
  const value = raw["result"]["value"];
  if (!isRecord(value) || typeof value["isGoatControlUi"] !== "boolean") return null;
  const rawCrossOrigin = value["crossOriginFrames"];
  return {
    isGoatControlUi: value["isGoatControlUi"],
    marker: typeof value["marker"] === "string" ? value["marker"] : null,
    matchedInEmbeddedFrame: value["matchedInEmbeddedFrame"] === true,
    frameUrls: Array.isArray(value["frameUrls"])
      ? value["frameUrls"].filter((entry): entry is string => typeof entry === "string")
      : [],
    locationHref: typeof value["locationHref"] === "string" ? value["locationHref"] : null,
    incomplete: value["incomplete"] === true,
    crossOriginFrames: typeof rawCrossOrigin === "number" && Number.isFinite(rawCrossOrigin) && rawCrossOrigin > 0 ? Math.floor(rawCrossOrigin) : 0,
  };
}

interface CommittedFrameEntry {
  readonly id: string;
  readonly isChild: boolean;
  readonly directCrossOriginChildIds: readonly string[];
}

function collectCommittedFrames(node: unknown, outUrls: string[], outFrames: CommittedFrameEntry[], depth: number): boolean {
  if (!isRecord(node)) return false;
  if (depth > 16 || outUrls.length >= 256 || outFrames.length >= 64) return true;
  const frame = isRecord(node["frame"]) ? node["frame"] : undefined;
  const children = Array.isArray(node["childFrames"]) ? node["childFrames"] : [];
  if (frame) {
    const secOrigin = typeof frame["securityOrigin"] === "string" && frame["securityOrigin"].length > 0 ? frame["securityOrigin"] : null;
    const directCrossOriginChildIds: string[] = [];
    for (const child of children) {
      const cf = isRecord(child) && isRecord(child["frame"]) ? child["frame"] : undefined;
      if (!cf || typeof cf["id"] !== "string" || cf["id"].length === 0) continue;
      const childOrigin = typeof cf["securityOrigin"] === "string" && cf["securityOrigin"].length > 0 ? cf["securityOrigin"] : null;
      if (secOrigin === null || childOrigin === null || childOrigin === "null" || childOrigin !== secOrigin) {
        directCrossOriginChildIds.push(cf["id"]);
      }
    }
    if (typeof frame["id"] === "string" && frame["id"].length > 0) {
      outFrames.push({ id: frame["id"], isChild: depth > 0, directCrossOriginChildIds });
    }
    if (typeof frame["url"] === "string" && frame["url"].length > 0) outUrls.push(frame["url"]);
    if (secOrigin !== null) outUrls.push(secOrigin);
  }
  for (const child of children) {
    if (collectCommittedFrames(child, outUrls, outFrames, depth + 1)) return true;
  }
  return false;
}

interface EvaluatedFrameProbe {
  readonly frameId: string | undefined;
  readonly isChildFrame: boolean;
  readonly directCrossOriginChildIds: readonly string[];
  readonly raw: Record<string, unknown> | undefined;
}

interface TargetProbeOutcome {
  readonly rootFrameId: string | undefined;
  readonly committedUrls: readonly string[];
  readonly treeIncomplete: boolean;
  readonly frameProbes: readonly EvaluatedFrameProbe[];
  readonly unverifiedChildFrameIds: readonly string[];
}

async function probeSingleFrame(ctx: CommandExecContext, target: ChromeDebuggee, frameId: string | undefined): Promise<Record<string, unknown> | undefined> {
  const world = await ctx.api.sendCommand(target, "Page.createIsolatedWorld", {
    frameId,
    worldName: ISOLATED_WORLD_NAME,
    grantUniveralAccess: false,
  });
  const contextId = world?.["executionContextId"];
  if (typeof contextId !== "number") throw new Error("No isolated world for self-origin verification.");
  return ctx.api.sendCommand(target, "Runtime.evaluate", {
    contextId,
    expression: buildSelfOriginDomProbeExpression(),
    returnByValue: true,
  });
}

async function evaluateSelfOriginProbe(ctx: CommandExecContext, target: ChromeDebuggee): Promise<TargetProbeOutcome> {
  const tree = (await ctx.api.sendCommand(target, "Page.getFrameTree", {}))?.["frameTree"];
  const committedUrls: string[] = [];
  const frames: CommittedFrameEntry[] = [];
  const treeIncomplete = collectCommittedFrames(tree, committedUrls, frames, 0);
  const rootFrame = frames[0];
  const frameProbes: EvaluatedFrameProbe[] = [];
  const unverifiedChildFrameIds: string[] = [];

  frameProbes.push({
    frameId: rootFrame?.id,
    isChildFrame: false,
    directCrossOriginChildIds: rootFrame?.directCrossOriginChildIds ?? [],
    raw: await probeSingleFrame(ctx, target, rootFrame?.id),
  });
  for (let i = 1; i < frames.length; i += 1) {
    const child = frames[i];
    if (!child) continue;
    try {
      frameProbes.push({
        frameId: child.id,
        isChildFrame: true,
        directCrossOriginChildIds: child.directCrossOriginChildIds,
        raw: await probeSingleFrame(ctx, target, child.id),
      });
    } catch {
      unverifiedChildFrameIds.push(child.id);
    }
  }
  return { rootFrameId: rootFrame?.id, committedUrls, treeIncomplete, frameProbes, unverifiedChildFrameIds };
}

function withProbeDeadline<T>(ctx: CommandExecContext, work: Promise<T>): Promise<T> {
  return Promise.race([
    work,
    ctx.sessionContext().sleepMs(SELF_ORIGIN_PROBE_TIMEOUT_MS).then<T>(() => {
      throw new Error("Self-origin DOM verification timed out.");
    }),
  ]);
}

async function detachAndRefuseSelfOrigin(
  ctx: CommandExecContext,
  tabId: number,
  message: string,
  poisonUrls: readonly (string | null | undefined)[],
): Promise<never> {
  for (const url of poisonUrls) {
    if (typeof url === "string" && url.trim().length > 0) ctx.urlGuard.addSelfOrigin(url);
  }
  await ctx.humanYield.removeOverlay(tabId).catch(() => {});
  ctx.purgePerTabMaps(tabId);
  if (ctx.getTabState(tabId) === "attached") ctx.setTabState(tabId, "detached_idle");
  await ctx.api.detach({ tabId }).catch(() => {});
  ctx.notifyAttachedChanged();
  throw new BridgeOperationError({ code: "blocked_host", message, nothingSent: true });
}

function assertNotTakenOver(
  ctx: CommandExecContext,
  tabId: number,
  method?: string,
  params?: Record<string, unknown>,
  effect: CommandEffect = "act",
): void {
  if (ctx.userCanceledTabs.has(tabId) || ctx.humanYield.isPaused(tabId)) {
    throw new BridgeOperationError({ code: "user_in_control", message: `Tab ${tabId} is controlled by the user.`, nothingSent: true });
  }
  if (method !== undefined) ctx.humanYield.assertCommandAllowed(tabId, method, params, effect);
}

interface FrameEdgeCheck {
  readonly directCrossOriginChildIds: readonly string[];
  readonly domCrossOriginFrames: number;
}

interface VerifiedTargetStats {
  readonly verifiedFrameIds: readonly string[];
  readonly unverifiedChildFrameIds: readonly string[];
  readonly frameEdgeChecks: readonly FrameEdgeCheck[];
}

async function inspectTargetOnce(
  ctx: CommandExecContext,
  runtime: AttachedTabRuntime,
  tabId: number,
  tabUrl: string | undefined,
  scopeKey: string,
  method?: string,
  params?: Record<string, unknown>,
  effect: CommandEffect = "act",
): Promise<VerifiedTargetStats> {
  const target: ChromeDebuggee = scopeKey.length > 0 ? { tabId, sessionId: scopeKey } : { tabId };
  const isChildSession = scopeKey.length > 0;
  assertNotTakenOver(ctx, tabId, method, params, effect);

  let outcome: TargetProbeOutcome;
  try {
    outcome = await withProbeDeadline(ctx, evaluateSelfOriginProbe(ctx, target));
  } catch (err) {
    assertNotTakenOver(ctx, tabId, method, params, effect);
    if (!isChildSession && /debugger is not attached/iu.test(toErrorMessage(err))) {
      if (ctx.attachedTabs.get(tabId) === runtime) {
        ctx.purgePerTabMaps(tabId);
        if (ctx.getTabState(tabId) === "attached") ctx.setTabState(tabId, "detached_idle");
        ctx.notifyAttachedChanged();
      }
      throw mapCdpCommandError(method ?? "Runtime.evaluate", err);
    }
    return await detachAndRefuseSelfOrigin(ctx, tabId, "Self-origin DOM verification failed; refusing command fail-closed.", []);
  }

  assertNotTakenOver(ctx, tabId, method, params, effect);
  if (outcome.treeIncomplete) {
    return await detachAndRefuseSelfOrigin(ctx, tabId, "Self-origin frame tree exceeded verification depth; refusing command fail-closed.", []);
  }
  if (outcome.committedUrls.some((url) => ctx.urlGuard.isSelfOriginUrl(url))) {
    return await detachAndRefuseSelfOrigin(ctx, tabId, "Self-origin protection blocked access: committed frame URL matches a GOAT control UI origin.", []);
  }

  const verifiedFrameIds: string[] = [];
  const frameEdgeChecks: FrameEdgeCheck[] = [];
  for (const entry of outcome.frameProbes) {
    const probe = parseSelfOriginDomProbe(entry.raw);
    if (probe === null || probe.incomplete) {
      return await detachAndRefuseSelfOrigin(ctx, tabId, "Self-origin DOM verification was incomplete or invalid; refusing command fail-closed.", []);
    }
    const distinctChildProbe = isChildSession || entry.isChildFrame;
    const embedded = distinctChildProbe || probe.matchedInEmbeddedFrame;
    const canonicalProbeOrigin = toCanonicalHttpOrigin(probe.locationHref);
    if (probe.isGoatControlUi) {
      const originTag = distinctChildProbe && canonicalProbeOrigin !== null ? ` <origin=${canonicalProbeOrigin}>` : "";
      const msg = embedded
        ? `Self-origin protection blocked access: GOAT control UI detected in embedded frame via DOM marker (${probe.marker ?? "unknown"})${originTag}.`
        : `Self-origin protection blocked access: GOAT control UI detected via DOM marker (${probe.marker ?? "unknown"}).`;
      const poison = distinctChildProbe
        ? [canonicalProbeOrigin]
        : probe.matchedInEmbeddedFrame
          ? []
          : [toCanonicalHttpOrigin(tabUrl), canonicalProbeOrigin];
      return await detachAndRefuseSelfOrigin(ctx, tabId, msg, poison);
    }
    if (probe.locationHref !== null && ctx.urlGuard.isSelfOriginUrl(probe.locationHref)) {
      return await detachAndRefuseSelfOrigin(
        ctx,
        tabId,
        "Self-origin protection blocked access: document location matches a GOAT control UI origin.",
        distinctChildProbe ? [canonicalProbeOrigin] : [toCanonicalHttpOrigin(tabUrl), canonicalProbeOrigin],
      );
    }
    if (probe.frameUrls.some((url) => ctx.urlGuard.isSelfOriginUrl(url))) {
      return await detachAndRefuseSelfOrigin(ctx, tabId, "Self-origin protection blocked access: page embeds a GOAT control UI iframe.", []);
    }
    if (entry.frameId !== undefined) verifiedFrameIds.push(entry.frameId);
    frameEdgeChecks.push({
      directCrossOriginChildIds: entry.directCrossOriginChildIds,
      domCrossOriginFrames: probe.crossOriginFrames,
    });
  }

  return {
    verifiedFrameIds,
    unverifiedChildFrameIds: outcome.unverifiedChildFrameIds,
    frameEdgeChecks,
  };
}

export async function assertNotGoatControlUiDom(
  ctx: CommandExecContext,
  runtime: AttachedTabRuntime,
  tabId: number,
  tabUrl: string | undefined,
  sessionId?: string,
  method?: string,
  params?: Record<string, unknown>,
  effect: CommandEffect = "act",
): Promise<void> {
  // Target.getTargetInfo is a browser-process metadata probe and must stay non-blocking on hung renderers.
  if (method === "Target.getTargetInfo") return;

  for (let attempt = 0; attempt < MAX_PROBE_ATTEMPTS; attempt += 1) {
    const beforeLoader = runtime.mainLoaderId;
    const beforeNavs = runtime.navigations;
    const allStats: VerifiedTargetStats[] = [
      await inspectTargetOnce(ctx, runtime, tabId, tabUrl, "", method, params, effect),
    ];

    const childSessionIds = new Set<string>(runtime.childSessions.keys());
    if (sessionId !== undefined && sessionId.length > 0) childSessionIds.add(sessionId);
    const allVerifiedFrameIds = new Set<string>(allStats[0]?.verifiedFrameIds ?? []);
    for (const childId of childSessionIds) {
      const childStats = await inspectTargetOnce(ctx, runtime, tabId, tabUrl, childId, method, params, effect);
      allStats.push(childStats);
      for (const id of childStats.verifiedFrameIds) allVerifiedFrameIds.add(id);
    }

    const uncoveredFrames = allStats.flatMap((s) => s.unverifiedChildFrameIds).filter((id) => !allVerifiedFrameIds.has(id));
    const hasUncoveredEdge = allStats.some((s) =>
      s.frameEdgeChecks.some((edge) => {
        const verifiedDirect = edge.directCrossOriginChildIds.filter((id) => allVerifiedFrameIds.has(id)).length;
        return edge.domCrossOriginFrames > verifiedDirect;
      }),
    );
    if (uncoveredFrames.length > 0 || hasUncoveredEdge) {
      return await detachAndRefuseSelfOrigin(
        ctx,
        tabId,
        "Self-origin DOM verification could not verify all cross-origin child frames; refusing fail-closed.",
        [],
      );
    }

    if (ctx.attachedTabs.get(tabId) === runtime && runtime.mainLoaderId === beforeLoader && runtime.navigations === beforeNavs) {
      return;
    }
  }
  throw new BridgeOperationError({
    code: "stale_generation",
    message: "The page navigated during self-origin verification. Observe it again.",
    nothingSent: true,
  });
}

export async function assertCaptureGenerationFresh(
  ctx: CommandExecContext,
  runtime: AttachedTabRuntime,
  tabId: number,
  tabUrl: string | undefined,
  sessionId: string | undefined,
  method: string,
  params: Record<string, unknown> | undefined,
  effect: CommandEffect,
  beforeNavs: number,
  beforeLoader: string | null,
): Promise<void> {
  if (ctx.attachedTabs.get(tabId) === runtime && runtime.navigations === beforeNavs && runtime.mainLoaderId === beforeLoader) {
    return;
  }
  if (ctx.attachedTabs.get(tabId) === runtime) {
    await assertNotGoatControlUiDom(ctx, runtime, tabId, tabUrl, sessionId, method, params, effect);
  }
  throw new BridgeOperationError({
    code: "stale_generation",
    message: "The page navigated during capture; capture discarded. Observe it again.",
    nothingSent: false,
  });
}

export async function dispatchGuardedScreenshot(
  ctx: CommandExecContext,
  runtime: AttachedTabRuntime,
  tab: chrome.tabs.Tab,
  tabId: number,
  params: Record<string, unknown> | undefined,
  sessionId: string | undefined,
  effectiveBudgetMs: number | undefined,
  effect: CommandEffect,
): Promise<Record<string, unknown>> {
  const shotNavs = runtime.navigations;
  const shotLoader = runtime.mainLoaderId;
  const shot = await executeCaptureScreenshotHelper(ctx.sessionContext(), tab, params, sessionId, effectiveBudgetMs, effect);
  await assertCaptureGenerationFresh(ctx, runtime, tabId, tab.url, sessionId, "Page.captureScreenshot", params, effect, shotNavs, shotLoader);
  return shot;
}
