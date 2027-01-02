// Layer 1 custom self-origin registry and Layer 2 isolated-world DOM marker verification.
// Protects signed-in GOAT control UIs even under custom domains or reverse proxies.

import { ISOLATED_WORLD_NAME, OWN_BAR } from "./controlBar.ts";
import type { CommandExecContext } from "./debuggerCommandExec.ts";
import { mapCdpCommandError, type AttachedTabRuntime } from "./debuggerPolicy.ts";
import {
  GOAT_CONTROL_SCHEMES,
  canonicalizeIpLiteral,
  isBuiltInGoatControlHostPort,
  normalizeHostToken,
} from "./ipHostPolicy.ts";
import { BridgeOperationError, isRecord, toErrorMessage, type CommandEffect } from "./protocol.ts";

interface SelfOriginRule {
  readonly raw: string;
  readonly host: string;
  readonly port: string | null;
  readonly isIpLiteral: boolean;
  readonly wildcard: boolean;
}

function defaultPort(scheme: string): string {
  if (scheme === "http:" || scheme === "ws:") return "80";
  if (scheme === "https:" || scheme === "wss:") return "443";
  return "";
}

function parseSelfOriginEntry(rawInput: string): SelfOriginRule | null {
  const trimmed = rawInput.trim().toLowerCase();
  if (trimmed.length === 0 || trimmed === "*" || trimmed === "*.") return null;
  if (/^https?:\/\//u.test(trimmed)) {
    try {
      const parsed = new URL(trimmed);
      const scheme = parsed.protocol.toLowerCase();
      if (scheme !== "http:" && scheme !== "https:") return null;
      const host = normalizeHostToken(parsed.hostname);
      if (host.length === 0) return null;
      const port = parsed.port !== "" ? parsed.port : defaultPort(scheme);
      const ip = canonicalizeIpLiteral(host);
      return { raw: parsed.origin.toLowerCase(), host: ip ?? host, port: port || null, isIpLiteral: ip !== null, wildcard: false };
    } catch {
      return null;
    }
  }
  if (/[\s/?#\\@]/u.test(trimmed)) return null;
  const portOnly = /^:([1-9]\d{0,4})$/u.exec(trimmed)?.[1];
  if (portOnly !== undefined && Number(portOnly) <= 65535) {
    return { raw: trimmed, host: "", port: portOnly, isIpLiteral: false, wildcard: false };
  }
  const wildcard = trimmed.startsWith("*.") || trimmed.startsWith(".");
  const candidate = trimmed.startsWith("*.") ? trimmed.slice(2) : trimmed.startsWith(".") ? trimmed.slice(1) : trimmed;
  let hostPart = candidate;
  let portPart: string | null = null;
  if (candidate.startsWith("[")) {
    const closeIdx = candidate.indexOf("]");
    if (closeIdx === -1) return null;
    hostPart = candidate.slice(1, closeIdx);
    const rest = candidate.slice(closeIdx + 1);
    if (rest.length > 0) {
      if (!/^:\d{1,5}$/u.test(rest) || Number(rest.slice(1)) > 65535) return null;
      portPart = String(Number(rest.slice(1)));
    }
  } else if (candidate.includes(":") && candidate.indexOf(":") === candidate.lastIndexOf(":")) {
    const idx = candidate.indexOf(":");
    hostPart = candidate.slice(0, idx);
    const pRaw = candidate.slice(idx + 1);
    if (!/^\d{1,5}$/u.test(pRaw) || Number(pRaw) > 65535) return null;
    portPart = String(Number(pRaw));
  }
  const cleaned = hostPart.replace(/\.+$/u, "");
  if (cleaned.length === 0) return null;
  const ip = canonicalizeIpLiteral(cleaned);
  if (ip !== null) return { raw: trimmed, host: ip, port: portPart, isIpLiteral: true, wildcard: false };
  try {
    const host = normalizeHostToken(new URL(`http://${cleaned}/`).hostname);
    if (host.length === 0) return null;
    const postIp = canonicalizeIpLiteral(host);
    return { raw: trimmed, host: postIp ?? host, port: portPart, isIpLiteral: postIp !== null, wildcard };
  } catch {
    return null;
  }
}

function matchesRule(host: string, isIp: boolean, port: string, rule: SelfOriginRule): boolean {
  if (rule.port !== null && port !== rule.port) return false;
  if (rule.host === "") return true;
  if (rule.isIpLiteral || isIp) return rule.isIpLiteral && isIp && host === rule.host;
  return host === rule.host || (rule.wildcard && host.endsWith(`.${rule.host}`));
}

export class SelfOriginRegistry {
  private entries: string[] = [];
  private rules: SelfOriginRule[] = [];

  setOrigins(origins: readonly string[]): void {
    const seen = new Set<string>();
    const next: SelfOriginRule[] = [];
    for (const item of origins) {
      const rule = parseSelfOriginEntry(item);
      if (!rule || seen.has(rule.raw)) continue;
      seen.add(rule.raw);
      next.push(rule);
    }
    this.entries = [...seen];
    this.rules = next;
  }

  addOrigin(origin: string): boolean {
    const rule = parseSelfOriginEntry(origin);
    if (!rule || this.entries.includes(rule.raw)) return false;
    this.entries.push(rule.raw);
    this.rules.push(rule);
    return true;
  }

  getOrigins(): readonly string[] {
    return this.entries;
  }

  isSelfOriginHost(hostname: string, effectivePort: string = ""): boolean {
    const normalized = normalizeHostToken(hostname);
    if (normalized.length === 0) return false;
    const ip = canonicalizeIpLiteral(normalized);
    const target = ip ?? normalized;
    if (isBuiltInGoatControlHostPort(target, effectivePort)) return true;
    return this.rules.some((rule) => matchesRule(target, ip !== null, effectivePort, rule));
  }

  isSelfOriginUrl(rawUrl: string | undefined): boolean {
    if (!rawUrl || rawUrl.trim().length === 0) return false;
    let current = rawUrl.trim();
    for (let depth = 0; depth < 3; depth += 1) {
      let parsed: URL;
      try {
        parsed = new URL(current);
      } catch {
        return false;
      }
      const scheme = parsed.protocol.toLowerCase();
      if (GOAT_CONTROL_SCHEMES.has(scheme)) return true;
      if (scheme === "blob:") {
        current = parsed.pathname;
        continue;
      }
      if (scheme !== "http:" && scheme !== "https:" && scheme !== "ws:" && scheme !== "wss:") return false;
      const port = parsed.port !== "" ? parsed.port : defaultPort(scheme);
      return this.isSelfOriginHost(parsed.hostname, port);
    }
    return false;
  }
}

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
  readonly frameUrls: readonly string[];
  readonly locationHref: string | null;
  readonly incomplete: boolean;
}

const MAX_PROBE_ATTEMPTS = 2;

export function buildSelfOriginDomProbeExpression(): string {
  return `(() => {
    // __goat2SelfOriginDomProbe: Layer 2 self-origin DOM marker verification (read-only).
    const markers = ${JSON.stringify(GOAT_CONTROL_UI_DOM_MARKERS)};
    const ownBar = ${OWN_BAR};
    const frameUrls = [];
    const seenDocs = new Set();
    let frameCount = 0;
    let shadowCount = 0;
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

    const inspectRoot = (root, depth) => {
      if (!root) return null;
      if (depth > 8) { incomplete = true; return null; }
      const direct = findMarkerInRoot(root);
      if (direct !== null) return direct;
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
            const nested = inspectRoot(innerDoc, depth + 1);
            if (nested !== null) return nested;
          }
        }
        const candidates = root.querySelectorAll("[data-host-shell], #root, body > *");
        for (let i = 0; i < candidates.length; i += 1) {
          const el = candidates[i];
          if (!el || el === ownBar || !el.shadowRoot) continue;
          if (shadowCount >= 64) { incomplete = true; break; }
          shadowCount += 1;
          const shadowHit = inspectRoot(el.shadowRoot, depth + 1);
          if (shadowHit !== null) return shadowHit;
        }
      }
      return null;
    };

    seenDocs.add(document);
    const marker = inspectRoot(document, 0);
    let locationHref = null;
    try { locationHref = typeof document.location?.href === "string" ? document.location.href : null; } catch {}
    return { isGoatControlUi: marker !== null, marker, frameUrls, locationHref, incomplete };
  })()`;
}

export function parseSelfOriginDomProbe(raw: unknown): SelfOriginDomProbeResult | null {
  if (!isRecord(raw) || !isRecord(raw["result"])) return null;
  const value = raw["result"]["value"];
  if (!isRecord(value) || typeof value["isGoatControlUi"] !== "boolean") return null;
  return {
    isGoatControlUi: value["isGoatControlUi"],
    marker: typeof value["marker"] === "string" ? value["marker"] : null,
    frameUrls: Array.isArray(value["frameUrls"])
      ? value["frameUrls"].filter((entry): entry is string => typeof entry === "string")
      : [],
    locationHref: typeof value["locationHref"] === "string" ? value["locationHref"] : null,
    incomplete: value["incomplete"] === true,
  };
}

function collectCommittedFrameUrls(node: unknown, out: string[], depth: number): boolean {
  if (!isRecord(node)) return false;
  if (depth > 16 || out.length >= 256) return true;
  const frame = isRecord(node["frame"]) ? node["frame"] : undefined;
  if (frame) {
    if (typeof frame["url"] === "string" && frame["url"].length > 0) out.push(frame["url"]);
    if (typeof frame["securityOrigin"] === "string" && frame["securityOrigin"].length > 0) {
      out.push(frame["securityOrigin"]);
    }
  }
  const children = Array.isArray(node["childFrames"]) ? node["childFrames"] : [];
  for (const child of children) {
    if (collectCommittedFrameUrls(child, out, depth + 1)) return true;
  }
  return false;
}

async function evaluateSelfOriginProbe(
  ctx: CommandExecContext,
  target: ChromeDebuggee,
): Promise<{
  readonly raw: Record<string, unknown> | undefined;
  readonly committedUrls: readonly string[];
  readonly treeIncomplete: boolean;
}> {
  const tree = (await ctx.api.sendCommand(target, "Page.getFrameTree", {}))?.["frameTree"];
  const committedUrls: string[] = [];
  const treeIncomplete = collectCommittedFrameUrls(tree, committedUrls, 0);
  const frame = isRecord(tree) && isRecord(tree["frame"]) ? tree["frame"] : undefined;
  const frameId = frame?.["id"];
  const world = await ctx.api.sendCommand(target, "Page.createIsolatedWorld", {
    frameId,
    worldName: ISOLATED_WORLD_NAME,
    grantUniveralAccess: false,
  });
  const contextId = world?.["executionContextId"];
  if (typeof contextId !== "number") throw new Error("No isolated world for self-origin verification.");
  const raw = await ctx.api.sendCommand(target, "Runtime.evaluate", {
    contextId,
    expression: buildSelfOriginDomProbeExpression(),
    returnByValue: true,
  });
  return { raw, committedUrls, treeIncomplete };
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

async function verifyTargetDomFresh(
  ctx: CommandExecContext,
  runtime: AttachedTabRuntime,
  tabId: number,
  tabUrl: string | undefined,
  scopeKey: string,
  method?: string,
  params?: Record<string, unknown>,
  effect: CommandEffect = "act",
): Promise<void> {
  const target: ChromeDebuggee = scopeKey.length > 0 ? { tabId, sessionId: scopeKey } : { tabId };
  for (let attempt = 0; attempt < MAX_PROBE_ATTEMPTS; attempt += 1) {
    assertNotTakenOver(ctx, tabId, method, params, effect);
    const beforeLoader = runtime.mainLoaderId;
    const beforeNavs = runtime.navigations;

    let outcome: Awaited<ReturnType<typeof evaluateSelfOriginProbe>>;
    try {
      outcome = await evaluateSelfOriginProbe(ctx, target);
    } catch (err) {
      assertNotTakenOver(ctx, tabId, method, params, effect);
      if (scopeKey.length === 0 && /debugger is not attached/iu.test(toErrorMessage(err))) {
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
      return await detachAndRefuseSelfOrigin(
        ctx,
        tabId,
        "Self-origin protection blocked access: committed frame URL matches a GOAT control UI origin.",
        [],
      );
    }

    const probe = parseSelfOriginDomProbe(outcome.raw);
    if (probe === null || probe.incomplete) {
      return await detachAndRefuseSelfOrigin(ctx, tabId, "Self-origin DOM verification was incomplete or invalid; refusing command fail-closed.", []);
    }
    if (probe.isGoatControlUi) {
      return await detachAndRefuseSelfOrigin(
        ctx,
        tabId,
        `Self-origin protection blocked access: GOAT control UI detected via DOM marker (${probe.marker ?? "unknown"}).`,
        scopeKey.length === 0 ? [tabUrl, probe.locationHref] : [probe.locationHref],
      );
    }
    if (probe.locationHref !== null && ctx.urlGuard.isSelfOriginUrl(probe.locationHref)) {
      return await detachAndRefuseSelfOrigin(
        ctx,
        tabId,
        "Self-origin protection blocked access: document location matches a GOAT control UI origin.",
        scopeKey.length === 0 ? [tabUrl, probe.locationHref] : [probe.locationHref],
      );
    }
    if (probe.frameUrls.some((url) => ctx.urlGuard.isSelfOriginUrl(url))) {
      return await detachAndRefuseSelfOrigin(ctx, tabId, "Self-origin protection blocked access: page embeds a GOAT control UI iframe.", []);
    }

    // Never accept a pre-navigation clean probe if the tab navigated while the probe was in flight.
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
  await verifyTargetDomFresh(ctx, runtime, tabId, tabUrl, "", method, params, effect);
  if (sessionId !== undefined && sessionId.length > 0) {
    await verifyTargetDomFresh(ctx, runtime, tabId, tabUrl, sessionId, method, params, effect);
  } else if (method === "Page.captureScreenshot" || method === "Page.printToPDF") {
    // Full-tab visual captures include cross-origin OOPIF iframes; verify every admitted child session.
    for (const childSessionId of runtime.childSessions.keys()) {
      await verifyTargetDomFresh(ctx, runtime, tabId, tabUrl, childSessionId, method, params, effect);
    }
  }
}
