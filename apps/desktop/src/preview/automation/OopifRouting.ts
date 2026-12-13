// BD-201: Per-child-frame AX collection, safe OOPIF observation stitching (collectSafeOopifObservations),
// and frameId -> flattened CDP sessionId routing with viewport coordinate translation.
import { redactAxTreePasswords } from "@goat2/browser-core";
import { isSensitiveField } from "@goat2/secret-redaction";
import {
  collectSafeOopifObservations,
  isSensitiveOopifOrigin,
  OOPIF_MAX_DEPTH,
  OOPIF_MAX_IFRAMES,
  OOPIF_MIN_EDGE,
  type ObservationDraft,
  type OopifTargetDescriptor,
  type Rect,
} from "./Observation.ts";
import {
  buildObservationDraft,
  SNAPSHOT_STYLES,
  type AxNode,
  type DomSnapshot,
  type FrameTreeNode,
} from "./ObservationDraftBuilder.ts";
import type { Cookie } from "./pageSecrets.ts";

const MAX_INPROC_CHILD_AX_FRAMES = 32;
/** Every Accessibility.* answer routed here leaves with password glyph runs collapsed to the fixed mask (Part 4-2 2.7). */
const redactAx = (method: string, res: unknown): unknown => (method.startsWith("Accessibility.") ? redactAxTreePasswords(res) : res);

export interface FlattenedDebugger {
  sendCommand(method: string, params?: Record<string, unknown>, sessionId?: string): Promise<unknown>;
  on(event: "message", listener: (event: unknown, method: string, params: unknown, sessionId?: string) => void): unknown;
  off(event: "message", listener: (event: unknown, method: string, params: unknown, sessionId?: string) => void): unknown;
}

export interface OopifFrameRoute {
  readonly frameId: string;
  readonly targetId: string;
  readonly parentFrameId: string | null;
  readonly parentSessionId?: string;
  readonly isInProcessAlias?: boolean;
  readonly origin: string;
  readonly ownerBackendNodeId?: number;
  readonly depth?: number;
  readonly offsetX: number;
  readonly offsetY: number;
}

function originOfUrl(url: string): string | null {
  try {
    const parsed = new URL(url);
    return parsed.origin === "null" ? null : parsed.origin;
  } catch {
    return null;
  }
}

function isBlankOrSrcdoc(url: string): boolean {
  const t = url.trim().toLowerCase();
  return t === "" || t === "about:blank" || t.startsWith("about:blank?") || t.startsWith("about:blank#") || t === "about:srcdoc" || t.startsWith("about:srcdoc?") || t.startsWith("about:srcdoc#");
}

function rectFromQuad(quad: unknown): Rect | undefined {
  if (!Array.isArray(quad) || quad.length < 8) return undefined;
  const xs = [quad[0], quad[2], quad[4], quad[6]];
  const ys = [quad[1], quad[3], quad[5], quad[7]];
  if (!xs.every((n): n is number => typeof n === "number" && Number.isFinite(n))) return undefined;
  if (!ys.every((n): n is number => typeof n === "number" && Number.isFinite(n))) return undefined;
  const minX = Math.min(...xs);
  const maxX = Math.max(...xs);
  const minY = Math.min(...ys);
  const maxY = Math.max(...ys);
  return { x: minX, y: minY, width: Math.max(0, maxX - minX), height: Math.max(0, maxY - minY) };
}

function getAttr(attributes: ReadonlyArray<string> | undefined, name: string): string | undefined {
  if (!attributes) return undefined;
  const target = name.toLowerCase();
  for (let i = 0; i + 1 < attributes.length; i += 2) {
    if (attributes[i]?.toLowerCase() === target) return attributes[i + 1] || undefined;
  }
  return undefined;
}

function translateQuad(quad: unknown, dx: number, dy: number): unknown {
  if (!Array.isArray(quad) || (dx === 0 && dy === 0)) return quad;
  return quad.map((val, idx) => (typeof val === "number" && Number.isFinite(val) ? val + (idx % 2 === 0 ? dx : dy) : val));
}

function translateBoxModelResult(raw: unknown, dx: number, dy: number): unknown {
  if (!raw || typeof raw !== "object" || (dx === 0 && dy === 0)) return raw;
  const obj = raw as { model?: Record<string, unknown> };
  if (!obj.model || typeof obj.model !== "object") return raw;
  const model = { ...obj.model };
  for (const key of ["content", "padding", "border", "margin"] as const) {
    if (Array.isArray(model[key])) model[key] = translateQuad(model[key], dx, dy);
  }
  return { ...obj, model };
}

function translateContentQuadsResult(raw: unknown, dx: number, dy: number): unknown {
  if (!raw || typeof raw !== "object" || (dx === 0 && dy === 0)) return raw;
  const obj = raw as { quads?: unknown[] };
  if (!Array.isArray(obj.quads)) return raw;
  return { ...obj, quads: obj.quads.map((q) => translateQuad(q, dx, dy)) };
}

interface FlatTreeInfo {
  readonly frameId: string;
  readonly parentFrameId: string | null;
  readonly url: string;
  readonly depth: number;
}

function flattenFrameTree(root: FrameTreeNode | undefined): Map<string, FlatTreeInfo> {
  const out = new Map<string, FlatTreeInfo>();
  if (!root?.frame?.id) return out;
  const visit = (node: FrameTreeNode, parentId: string | null, depth: number) => {
    if (!node?.frame?.id) return;
    out.set(node.frame.id, {
      frameId: node.frame.id,
      parentFrameId: parentId,
      url: typeof node.frame.url === "string" ? node.frame.url : "",
      depth,
    });
    for (const child of node.childFrames ?? []) visit(child, node.frame.id, depth + 1);
  };
  visit(root, null, 0);
  return out;
}

function snapshotFrameUrlMap(snapshot: DomSnapshot | undefined): Map<string, string> {
  const urls = new Map<string, string>();
  if (!snapshot || !Array.isArray(snapshot.documents) || !Array.isArray(snapshot.strings)) return urls;
  for (const doc of snapshot.documents) {
    const id = snapshot.strings[doc.frameId];
    const url = snapshot.strings[doc.documentURL];
    if (typeof id === "string" && id.length > 0) {
      urls.set(id, typeof url === "string" ? url : "");
    }
  }
  return urls;
}

function resolveSafeTreeFrameOrigin(
  frameId: string,
  rootId: string | undefined,
  topOrigin: string | null,
  treeMap: ReadonlyMap<string, FlatTreeInfo>,
  snapUrls: ReadonlyMap<string, string>,
  cache: Map<string, string | null>,
  visiting: Set<string>,
): string | null {
  if (cache.has(frameId)) return cache.get(frameId) ?? null;
  if (!rootId || topOrigin === null) {
    cache.set(frameId, null);
    return null;
  }
  if (frameId === rootId) {
    cache.set(frameId, topOrigin);
    return topOrigin;
  }
  const info = treeMap.get(frameId);
  if (!info || info.parentFrameId === null || visiting.has(frameId)) {
    cache.set(frameId, null);
    return null;
  }
  visiting.add(frameId);
  const parentOrigin = resolveSafeTreeFrameOrigin(info.parentFrameId, rootId, topOrigin, treeMap, snapUrls, cache, visiting);
  visiting.delete(frameId);
  if (parentOrigin === null) {
    cache.set(frameId, null);
    return null;
  }
  const snapUrl = snapUrls.get(frameId);
  const treeUrl = info.url;
  const snapBlank = snapUrl === undefined || isBlankOrSrcdoc(snapUrl);
  const treeBlank = isBlankOrSrcdoc(treeUrl);
  const primaryUrl = !snapBlank ? snapUrl : !treeBlank ? treeUrl : (snapUrl ?? treeUrl);
  const inherited = isBlankOrSrcdoc(primaryUrl);
  const effectiveOrigin = inherited ? parentOrigin : originOfUrl(primaryUrl);
  if (effectiveOrigin === null) {
    cache.set(frameId, null);
    return null;
  }
  const secondaryBlocked =
    (!snapBlank && (originOfUrl(snapUrl) === null || (originOfUrl(snapUrl) !== topOrigin && isSensitiveOopifOrigin(snapUrl)))) ||
    (!treeBlank && (originOfUrl(treeUrl) === null || (originOfUrl(treeUrl) !== topOrigin && isSensitiveOopifOrigin(treeUrl))));
  if (
    secondaryBlocked ||
    (effectiveOrigin !== topOrigin &&
      (isSensitiveOopifOrigin(effectiveOrigin) || (!inherited && isSensitiveOopifOrigin(primaryUrl))))
  ) {
    cache.set(frameId, null);
    return null;
  }
  cache.set(frameId, effectiveOrigin);
  return effectiveOrigin;
}

/**
 * Collects the set of safe in-process frameIds (main frame + non-sensitive, non-opaque in-process children
 * whose entire ancestor chain is safe) so OopifRouting can fail closed on unknown/detached/sensitive frameIds.
 */
export function collectSafeInProcessFrameIds(
  snapshot: DomSnapshot | undefined,
  frameTree: FrameTreeNode | undefined,
): ReadonlySet<string> {
  const safe = new Set<string>();
  const treeMap = flattenFrameTree(frameTree);
  const snapUrls = snapshotFrameUrlMap(snapshot);
  const rootId = frameTree?.frame?.id ?? snapshot?.strings?.[snapshot?.documents?.[0]?.frameId ?? -1];
  if (typeof rootId === "string" && rootId.length > 0) safe.add(rootId);
  const rootUrl = frameTree?.frame?.url || (typeof rootId === "string" ? (snapUrls.get(rootId) ?? "") : "");
  const topOrigin = originOfUrl(rootUrl);
  const cache = new Map<string, string | null>();
  for (const frameId of snapUrls.keys()) {
    if (frameId === rootId) continue;
    if (resolveSafeTreeFrameOrigin(frameId, rootId, topOrigin, treeMap, snapUrls, cache, new Set()) !== null) {
      safe.add(frameId);
    }
  }
  return safe;
}

/**
 * Collects concrete http(s) URLs of all safe non-sensitive in-process frames (top + safe child frames)
 * so observeSources can include cross-origin in-process frame cookies in dynamic masking (BD-201).
 */
export function collectSafeInProcessFrameUrls(
  snapshot: DomSnapshot | undefined,
  frameTree: FrameTreeNode | undefined,
): string[] {
  const urls = new Set<string>();
  const treeMap = flattenFrameTree(frameTree);
  const snapUrls = snapshotFrameUrlMap(snapshot);
  const rootId = frameTree?.frame?.id ?? snapshot?.strings?.[snapshot?.documents?.[0]?.frameId ?? -1];
  const rootUrl = frameTree?.frame?.url || (typeof rootId === "string" ? (snapUrls.get(rootId) ?? "") : "");
  const topOrigin = originOfUrl(rootUrl);
  if (/^https?:\/\//i.test(rootUrl)) urls.add(rootUrl);
  const cache = new Map<string, string | null>();
  for (const [frameId, snapUrl] of snapUrls.entries()) {
    if (frameId === rootId) continue;
    if (resolveSafeTreeFrameOrigin(frameId, rootId, topOrigin, treeMap, snapUrls, cache, new Set()) === null) {
      continue;
    }
    const candidate = /^https?:\/\//i.test(snapUrl) ? snapUrl : (treeMap.get(frameId)?.url ?? "");
    if (/^https?:\/\//i.test(candidate)) urls.add(candidate);
  }
  return [...urls];
}

/**
 * Fetches Accessibility.getFullAXTree({ frameId }) for every in-process non-sensitive child frame
 * (walking full ancestor chains so about:blank/srcdoc children of sensitive/opaque parents are skipped)
 * so child-frame elements receive real ARIA roles & names instead of falling back to "generic".
 */
export async function collectChildFrameAxNodes(
  send: (method: string, params?: Record<string, unknown>) => Promise<unknown>,
  snapshot: DomSnapshot,
  frameTree: FrameTreeNode | undefined,
): Promise<AxNode[]> {
  const treeMap = flattenFrameTree(frameTree);
  const snapUrls = snapshotFrameUrlMap(snapshot);
  const rootId = frameTree?.frame?.id;
  const topOrigin = frameTree?.frame?.url ? originOfUrl(frameTree.frame.url) : null;
  const cache = new Map<string, string | null>();
  const targetFrameIds: string[] = [];
  for (const frameId of treeMap.keys()) {
    if (frameId === rootId || !snapUrls.has(frameId)) continue;
    if (resolveSafeTreeFrameOrigin(frameId, rootId, topOrigin, treeMap, snapUrls, cache, new Set()) === null) {
      continue;
    }
    targetFrameIds.push(frameId);
    if (targetFrameIds.length >= MAX_INPROC_CHILD_AX_FRAMES) break;
  }
  if (targetFrameIds.length === 0) return [];
  const results = await Promise.all(
    targetFrameIds.map(async (frameId) => {
      const res = redactAxTreePasswords(await send("Accessibility.getFullAXTree", { frameId }).catch(() => null)) as {
        nodes?: ReadonlyArray<AxNode>;
      } | null;
      const nodes = Array.isArray(res?.nodes) ? res.nodes : [];
      return nodes.map((node) => ({ ...node, frameId }));
    }),
  );
  return results.flat();
}

export function hasOutOfProcessFrames(snapshot: DomSnapshot | undefined, frameTree: FrameTreeNode | undefined): boolean {
  const treeMap = flattenFrameTree(frameTree);
  const inProcess = snapshotFrameUrlMap(snapshot);
  for (const frameId of treeMap.keys()) {
    if (!inProcess.has(frameId)) return true;
  }
  return false;
}

function isSessionDetachedError(err: unknown): boolean {
  const msg = err instanceof Error ? err.message : typeof err === "string" ? err : "";
  return /session.*not found|session with given id|target closed|detached|no target with given id|session closed/i.test(msg);
}

/** Per-tab registry of safe in-process frames + OOPIF routes + cached flattened CDP sessionIds. */
export function createOopifRouter() {
  interface LiveAttachedTarget {
    readonly sessionId: string;
    readonly targetId: string;
    readonly type: string;
    readonly url: string;
    readonly parentFrameId: string | null;
    readonly parentSessionId: string | undefined;
  }
  const inProcessFramesByTab = new Map<string, Set<string>>();
  const routesByTab = new Map<string, Map<string, OopifFrameRoute>>();
  const sessionsByTab = new Map<string, Map<string, string>>();
  const liveAttachedByTab = new Map<string, Map<string, LiveAttachedTarget>>();
  const autoAttachedSessionsByTab = new Map<string, Set<string>>();
  const debuggerByTab = new Map<string, FlattenedDebugger>();
  const attachedListeners = new WeakMap<object, Set<string>>();

  const detachSession = (tabId: string, sessionId: string, debuggerOf?: FlattenedDebugger) => {
    const dbg = debuggerOf ?? debuggerByTab.get(tabId);
    if (!dbg) return;
    autoAttachedSessionsByTab.get(tabId)?.delete(sessionId);
    void dbg.sendCommand("Target.detachFromTarget", { sessionId }).catch(() => undefined);
  };

  const dropSession = (tabId: string, frameId: string, debuggerOf?: FlattenedDebugger) => {
    const perTab = sessionsByTab.get(tabId);
    const sid = perTab?.get(frameId);
    perTab?.delete(frameId);
    if (sid) detachSession(tabId, sid, debuggerOf);
  };

  const detachAllTabSessions = (tabId: string, debuggerOf?: FlattenedDebugger) => {
    const perTab = sessionsByTab.get(tabId);
    if (!perTab) return;
    const sids = new Set<string>(perTab.values());
    perTab.clear();
    sessionsByTab.delete(tabId);
    for (const sid of sids) detachSession(tabId, sid, debuggerOf);
  };

  const clearTab = (tabId: string) => {
    const dbg = debuggerByTab.get(tabId);
    detachAllTabSessions(tabId, dbg);
    const live = liveAttachedByTab.get(tabId);
    if (live) {
      for (const entry of live.values()) detachSession(tabId, entry.sessionId, dbg);
      live.clear();
      liveAttachedByTab.delete(tabId);
    }
    if (dbg && autoAttachedSessionsByTab.get(tabId)?.has("")) {
      void dbg
        .sendCommand("Target.setAutoAttach", { autoAttach: false, waitForDebuggerOnStart: false, flatten: true })
        .catch(() => undefined);
    }
    autoAttachedSessionsByTab.delete(tabId);
    routesByTab.delete(tabId);
    inProcessFramesByTab.delete(tabId);
    debuggerByTab.delete(tabId);
  };

  const clearAll = () => {
    const tabIds = new Set<string>([
      ...routesByTab.keys(),
      ...sessionsByTab.keys(),
      ...inProcessFramesByTab.keys(),
      ...debuggerByTab.keys(),
    ]);
    for (const tabId of tabIds) clearTab(tabId);
  };

  const setInProcessFrames = (tabId: string, frameIds: Iterable<string>) => {
    inProcessFramesByTab.set(tabId, new Set(frameIds));
  };

  const setTabRoutes = (tabId: string, routes: ReadonlyArray<OopifFrameRoute>) => {
    if (routes.length === 0) {
      detachAllTabSessions(tabId);
      routesByTab.delete(tabId);
      return;
    }
    const prevRoutes = routesByTab.get(tabId);
    const next = new Map<string, OopifFrameRoute>();
    for (const route of routes) next.set(route.frameId, route);
    routesByTab.set(tabId, next);
    const cached = sessionsByTab.get(tabId);
    if (cached) {
      for (const [frameId, sid] of [...cached.entries()]) {
        const nextRoute = next.get(frameId);
        const prevRoute = prevRoutes?.get(frameId);
        if (!nextRoute || (prevRoute && prevRoute.targetId !== nextRoute.targetId)) {
          cached.delete(frameId);
          detachSession(tabId, sid);
        }
      }
      if (cached.size === 0) sessionsByTab.delete(tabId);
    }
  };

  const ensureDetachTracking = (tabId: string, debuggerOf: FlattenedDebugger) => {
    debuggerByTab.set(tabId, debuggerOf);
    let tracked = attachedListeners.get(debuggerOf);
    if (!tracked) {
      tracked = new Set<string>();
      attachedListeners.set(debuggerOf, tracked);
      debuggerOf.on("message", (_event, method, params, msgSessionId) => {
        if (method === "Target.attachedToTarget") {
          const p = (params ?? {}) as {
            sessionId?: unknown;
            targetInfo?: { targetId?: unknown; type?: unknown; url?: unknown; parentFrameId?: unknown };
          };
          if (typeof p.sessionId !== "string" || typeof p.targetInfo?.targetId !== "string") return;
          const entry: LiveAttachedTarget = {
            sessionId: p.sessionId,
            targetId: p.targetInfo.targetId,
            type: typeof p.targetInfo.type === "string" ? p.targetInfo.type : "",
            url: typeof p.targetInfo.url === "string" ? p.targetInfo.url : "",
            parentFrameId: typeof p.targetInfo.parentFrameId === "string" ? p.targetInfo.parentFrameId : null,
            parentSessionId: typeof msgSessionId === "string" && msgSessionId.length > 0 ? msgSessionId : undefined,
          };
          for (const trackedTabId of tracked ?? []) {
            let map = liveAttachedByTab.get(trackedTabId);
            if (!map) liveAttachedByTab.set(trackedTabId, (map = new Map()));
            map.set(entry.targetId, entry);
          }
          return;
        }
        if (method === "Target.targetInfoChanged") {
          const ti = (params as { targetInfo?: { targetId?: unknown; url?: unknown; parentFrameId?: unknown } })?.targetInfo;
          if (typeof ti?.targetId !== "string") return;
          for (const live of liveAttachedByTab.values()) {
            const existing = live.get(ti.targetId);
            if (!existing) continue;
            live.set(ti.targetId, {
              ...existing,
              ...(typeof ti.url === "string" ? { url: ti.url } : {}),
              ...(typeof ti.parentFrameId === "string" ? { parentFrameId: ti.parentFrameId } : {}),
            });
          }
          return;
        }
        if (method !== "Target.detachedFromTarget") return;
        const detachedId = (params as { sessionId?: unknown })?.sessionId;
        if (typeof detachedId !== "string") return;
        for (const map of sessionsByTab.values()) {
          for (const [fid, sid] of map) {
            if (sid === detachedId) map.delete(fid);
          }
        }
        for (const [trackedTabId, live] of liveAttachedByTab) {
          for (const [tid, entry] of live) {
            if (entry.sessionId === detachedId) live.delete(tid);
          }
          autoAttachedSessionsByTab.get(trackedTabId)?.delete(detachedId);
        }
      });
    }
    tracked.add(tabId);
  };

  const ensureSessionId = async (
    tabId: string,
    debuggerOf: FlattenedDebugger,
    route: OopifFrameRoute,
  ): Promise<string> => {
    ensureDetachTracking(tabId, debuggerOf);
    if (route.isInProcessAlias && route.parentFrameId) {
      const hostRoute = routesByTab.get(tabId)?.get(route.parentFrameId);
      if (hostRoute && !hostRoute.isInProcessAlias) {
        return ensureSessionId(tabId, debuggerOf, hostRoute);
      }
    }
    let perTab = sessionsByTab.get(tabId);
    if (!perTab) {
      perTab = new Map();
      sessionsByTab.set(tabId, perTab);
    }
    const existing = perTab.get(route.frameId);
    if (existing) return existing;
    const parentRoute = route.parentFrameId ? routesByTab.get(tabId)?.get(route.parentFrameId) : undefined;
    const parentSession =
      parentRoute !== undefined && parentRoute.targetId !== route.targetId
        ? await ensureSessionId(tabId, debuggerOf, parentRoute).catch(() => route.parentSessionId)
        : route.parentSessionId;
    const attach = async (viaSession: string | undefined) =>
      (await debuggerOf.sendCommand(
        "Target.attachToTarget",
        { targetId: route.targetId, flatten: true },
        viaSession,
      )) as { sessionId?: unknown };
    let attached: { sessionId?: unknown };
    try {
      attached = await attach(parentSession);
    } catch (err) {
      if (parentSession === undefined) throw err;
      attached = await attach(undefined);
    }
    if (typeof attached?.sessionId !== "string" || attached.sessionId.length === 0) {
      throw new Error(`Target.attachToTarget did not return sessionId for frame ${route.frameId}`);
    }
    perTab.set(route.frameId, attached.sessionId);
    return attached.sessionId;
  };

  /** Walks the OOPIF ancestor chain from root-child down to `route` (skipping in-process aliases, cycle-guarded). */
  const routeChain = (tabId: string, route: OopifFrameRoute): OopifFrameRoute[] => {
    const routes = routesByTab.get(tabId);
    const chain: OopifFrameRoute[] = [];
    const visited = new Set<string>();
    let cur: OopifFrameRoute | undefined = route;
    while (cur && !visited.has(cur.frameId) && chain.length <= OOPIF_MAX_DEPTH + 1) {
      visited.add(cur.frameId);
      if (!cur.isInProcessAlias) chain.push(cur);
      const nextParent: OopifFrameRoute | undefined = cur.parentFrameId ? routes?.get(cur.parentFrameId) : undefined;
      if (!nextParent) break;
      if (!cur.isInProcessAlias && nextParent.targetId === cur.targetId) break;
      cur = nextParent;
    }
    chain.reverse();
    return chain;
  };

  const readHopBoxOffset = async (
    tabId: string,
    debuggerOf: FlattenedDebugger,
    hop: OopifFrameRoute,
    parentRoute: OopifFrameRoute | undefined,
  ): Promise<{ readonly x: number; readonly y: number } | null> => {
    const parentSession =
      parentRoute !== undefined
        ? await ensureSessionId(tabId, debuggerOf, parentRoute).catch(() => hop.parentSessionId)
        : hop.parentSessionId;
    let ownerBackendNodeId = hop.ownerBackendNodeId;
    if (ownerBackendNodeId === undefined) {
      const owner = (await debuggerOf.sendCommand(
        "DOM.getFrameOwner",
        { frameId: hop.frameId },
        parentSession,
      )) as { backendNodeId?: unknown };
      if (typeof owner?.backendNodeId === "number" && owner.backendNodeId > 0) {
        ownerBackendNodeId = owner.backendNodeId;
      }
    }
    if (ownerBackendNodeId === undefined) return null;
    const box = (await debuggerOf.sendCommand(
      "DOM.getBoxModel",
      { backendNodeId: ownerBackendNodeId },
      parentSession,
    )) as { model?: { content?: unknown } };
    const rect = rectFromQuad(box?.model?.content);
    return rect ? { x: rect.x, y: rect.y } : null;
  };

  const readLiveOffset = async (
    tabId: string,
    debuggerOf: FlattenedDebugger,
    route: OopifFrameRoute,
  ): Promise<{ readonly x: number; readonly y: number }> => {
    try {
      const chain = routeChain(tabId, route);
      let totalX = 0;
      let totalY = 0;
      for (let i = 0; i < chain.length; i++) {
        const hop = chain[i];
        if (!hop) continue;
        const parentRoute = i > 0 ? chain[i - 1] : undefined;
        const hopOffset = await readHopBoxOffset(tabId, debuggerOf, hop, parentRoute);
        if (!hopOffset) return { x: route.offsetX, y: route.offsetY };
        totalX += hopOffset.x;
        totalY += hopOffset.y;
      }
      if (chain.length > 0) return { x: totalX, y: totalY };
    } catch {
      // Fall back to cumulative offset recorded at observe() time.
    }
    return { x: route.offsetX, y: route.offsetY };
  };

  const sendForFrame = async (
    tabId: string,
    debuggerOf: FlattenedDebugger,
    method: string,
    params: Record<string, unknown> | undefined,
    frameId: string | undefined,
  ): Promise<unknown> => {
    if (frameId === undefined) return redactAx(method, await debuggerOf.sendCommand(method, params));
    const route = routesByTab.get(tabId)?.get(frameId);
    if (!route) {
      if (inProcessFramesByTab.get(tabId)?.has(frameId)) {
        return redactAx(method, await debuggerOf.sendCommand(method, params));
      }
      throw new Error(`Stale or disallowed frameId ${frameId} for tab ${tabId}`);
    }
    // Defense in depth: never route commands to a sensitive origin even if cached.
    if (isSensitiveOopifOrigin(route.origin)) {
      throw new Error(`Refusing CDP routing to sensitive OOPIF origin for frame ${frameId}`);
    }
    if (method === "DOM.scrollIntoViewIfNeeded") {
      const chain = routeChain(tabId, route);
      for (let i = 0; i < chain.length; i++) {
        const hop = chain[i];
        if (!hop || hop.ownerBackendNodeId === undefined) continue;
        const parentRoute = i > 0 ? chain[i - 1] : undefined;
        const parentSession =
          parentRoute !== undefined
            ? await ensureSessionId(tabId, debuggerOf, parentRoute).catch(() => hop.parentSessionId)
            : hop.parentSessionId;
        await debuggerOf
          .sendCommand("DOM.scrollIntoViewIfNeeded", { backendNodeId: hop.ownerBackendNodeId }, parentSession)
          .catch(() => undefined);
      }
    }
    const runOnSession = async (sessionId: string): Promise<unknown> => {
      const raw = await debuggerOf.sendCommand(method, params, sessionId);
      if (method === "DOM.getContentQuads") {
        const offset = await readLiveOffset(tabId, debuggerOf, route);
        return translateContentQuadsResult(raw, offset.x, offset.y);
      }
      if (method === "DOM.getBoxModel") {
        const offset = await readLiveOffset(tabId, debuggerOf, route);
        return translateBoxModelResult(raw, offset.x, offset.y);
      }
      return redactAx(method, raw);
    };
    const firstSessionId = await ensureSessionId(tabId, debuggerOf, route);
    try {
      return await runOnSession(firstSessionId);
    } catch (err) {
      if (!isSessionDetachedError(err)) throw err;
      dropSession(tabId, frameId, debuggerOf);
      const retrySessionId = await ensureSessionId(tabId, debuggerOf, route);
      return runOnSession(retrySessionId);
    }
  };

  /**
   * Builds a stitch callback wired to collectSafeOopifObservations for a tab's observe() pass.
   * Safe OOPIFs are recorded in this router for subsequent frameId -> sessionId node actions.
   */
  const createOopifStitcher = (
    tabId: string,
    debuggerOf: FlattenedDebugger,
    frameTree: FrameTreeNode,
  ): ((baseDraft: ObservationDraft) => Promise<{
    readonly draft: ObservationDraft;
    readonly sensitiveValues: ReadonlyArray<string>;
    readonly cookies: ReadonlyArray<Cookie>;
  }>) => {
    const treeMap = flattenFrameTree(frameTree);
    const rootId = frameTree?.frame?.id;
    const topOrigin = frameTree?.frame?.url ? originOfUrl(frameTree.frame.url) : null;
    const emptySnapUrls = new Map<string, string>();
    const ancestorCache = new Map<string, string | null>();
    return async (baseDraft) => {
      debuggerByTab.set(tabId, debuggerOf);
      ensureDetachTracking(tabId, debuggerOf);
      let autoSet = autoAttachedSessionsByTab.get(tabId);
      if (!autoSet) autoAttachedSessionsByTab.set(tabId, (autoSet = new Set()));
      const captured: LiveAttachedTarget[] = [];
      const existingLive = liveAttachedByTab.get(tabId);
      if (existingLive) {
        for (const item of existingLive.values()) captured.push(item);
      }
      const onMessage = (_event: unknown, method: string, params: unknown, msgSessionId?: string) => {
        if (method !== "Target.attachedToTarget") return;
        const p = (params ?? {}) as {
          sessionId?: unknown;
          targetInfo?: { targetId?: unknown; type?: unknown; url?: unknown; parentFrameId?: unknown };
        };
        if (typeof p.sessionId !== "string" || typeof p.targetInfo?.targetId !== "string") return;
        captured.push({
          sessionId: p.sessionId,
          targetId: p.targetInfo.targetId,
          type: typeof p.targetInfo.type === "string" ? p.targetInfo.type : "",
          url: typeof p.targetInfo.url === "string" ? p.targetInfo.url : "",
          parentFrameId: typeof p.targetInfo.parentFrameId === "string" ? p.targetInfo.parentFrameId : null,
          parentSessionId: typeof msgSessionId === "string" && msgSessionId.length > 0 ? msgSessionId : undefined,
        });
      };

      const attachedTargets: OopifTargetDescriptor[] = [];
      const ownerNodeByFrame = new Map<string, number>();
      const sessionByFrame = new Map<string, string>();
      const collectedRoutes: OopifFrameRoute[] = [];
      const collectedSensitiveValues: string[] = [];
      const collectedCookies: Cookie[] = [];
      const seenCookieKeys = new Set<string>();
      const pushCookies = (raw: unknown): void => {
        const list = (raw as { cookies?: Array<{ name?: unknown; value?: unknown; httpOnly?: unknown }> } | null)?.cookies;
        if (!Array.isArray(list)) return;
        for (const c of list) {
          if (typeof c?.name !== "string" || typeof c?.value !== "string") continue;
          const key = `${c.name}\u0000${c.value}\u0000${c.httpOnly === true ? "1" : c.httpOnly === false ? "0" : ""}`;
          if (seenCookieKeys.has(key)) continue;
          seenCookieKeys.add(key);
          collectedCookies.push({
            name: c.name,
            value: c.value,
            ...(typeof c.httpOnly === "boolean" ? { httpOnly: c.httpOnly } : {}),
          });
        }
      };

      debuggerOf.on("message", onMessage);
      try {
        const autoAttachParams = {
          autoAttach: true,
          waitForDebuggerOnStart: false,
          flatten: true,
          filter: [{ type: "iframe", exclude: false }, { exclude: true }],
        };
        const detachExcluded = (entry: LiveAttachedTarget) => {
          liveAttachedByTab.get(tabId)?.delete(entry.targetId);
          detachSession(tabId, entry.sessionId, debuggerOf);
        };
        const send = async (method: string, params?: Record<string, unknown>): Promise<unknown> => {
          if (method === "Target.setAutoAttach" && params?.["autoAttach"] === true) {
            const res = !autoSet.has("")
              ? await debuggerOf.sendCommand("Target.setAutoAttach", autoAttachParams).then((r) => {
                  autoSet.add("");
                  return r;
                })
              : {};
            const seenTargets = new Set<string>();
            const parentMetaBySession = new Map<
              string,
              { readonly frameId: string; readonly depth: number; readonly origin: string; readonly offsetX: number; readonly offsetY: number }
            >();
            const parentMetaByFrame = new Map<
              string,
              { readonly sessionId: string; readonly depth: number; readonly origin: string; readonly offsetX: number; readonly offsetY: number }
            >();
            let cursor = 0;
            while (cursor < captured.length) {
              const entry = captured[cursor++];
              if (!entry || entry.type !== "iframe") continue;
              const frameId = entry.targetId;
              if (seenTargets.has(frameId)) continue;
              seenTargets.add(frameId);

              const treeInfo = treeMap.get(frameId);
              const parentFromSession = entry.parentSessionId ? parentMetaBySession.get(entry.parentSessionId) : undefined;
              // Never allow parentFromSession to overwrite a more specific intermediate frameId from frameTree/targetInfo.
              const parentFrameId = treeInfo?.parentFrameId ?? entry.parentFrameId ?? parentFromSession?.frameId ?? null;
              const parentFromFrame = parentFrameId !== null ? parentMetaByFrame.get(parentFrameId) : undefined;
              const resolvedParentSessionId = parentFromFrame?.sessionId ?? entry.parentSessionId;
              let parentOrigin: string | null;
              if (parentFromFrame) {
                parentOrigin = parentFromFrame.origin;
              } else if (parentFromSession && parentFrameId === parentFromSession.frameId) {
                parentOrigin = parentFromSession.origin;
              } else if (parentFrameId !== null) {
                parentOrigin = resolveSafeTreeFrameOrigin(parentFrameId, rootId, topOrigin, treeMap, emptySnapUrls, ancestorCache, new Set());
              } else {
                parentOrigin = topOrigin;
              }
              if (parentFrameId !== null && parentOrigin === null) {
                detachExcluded(entry);
                continue;
              }

              const depth =
                parentFromFrame !== undefined
                  ? parentFromFrame.depth + 1
                  : parentFromSession !== undefined
                    ? parentFromSession.depth + 1
                    : (treeInfo?.depth ?? 1);
              const parentOffsetX = parentFromFrame?.offsetX ?? parentFromSession?.offsetX ?? 0;
              const parentOffsetY = parentFromFrame?.offsetY ?? parentFromSession?.offsetY ?? 0;

              let localBounds: Rect | undefined;
              let name: string | undefined;
              let id: string | undefined;
              try {
                const owner = (await debuggerOf.sendCommand("DOM.getFrameOwner", { frameId }, resolvedParentSessionId)) as {
                  backendNodeId?: unknown;
                };
                if (typeof owner?.backendNodeId === "number" && owner.backendNodeId > 0) {
                  ownerNodeByFrame.set(frameId, owner.backendNodeId);
                  const [desc, box] = await Promise.all([
                    debuggerOf.sendCommand("DOM.describeNode", { backendNodeId: owner.backendNodeId }, resolvedParentSessionId).catch(() => null),
                    debuggerOf.sendCommand("DOM.getBoxModel", { backendNodeId: owner.backendNodeId }, resolvedParentSessionId).catch(() => null),
                  ]);
                  const attrs = (desc as { node?: { attributes?: ReadonlyArray<string> } } | null)?.node?.attributes;
                  name = getAttr(attrs, "name");
                  id = getAttr(attrs, "id");
                  localBounds = rectFromQuad((box as { model?: { content?: unknown } } | null)?.model?.content);
                }
              } catch {
                // Owner metadata unavailable; proceed without bounds/name/id.
              }
              const bounds: Rect | undefined = localBounds
                ? {
                    x: parentOffsetX + localBounds.x,
                    y: parentOffsetY + localBounds.y,
                    width: localBounds.width,
                    height: localBounds.height,
                  }
                : undefined;

              // Prefer fresh frameTree URL over cached attach-time URL; fail closed if either non-blank URL is sensitive.
              const treeUrl = treeInfo?.url ?? "";
              const rawUrl = (treeUrl && !isBlankOrSrcdoc(treeUrl) ? treeUrl : undefined) ?? entry.url ?? treeUrl;
              const effectiveUrl = isBlankOrSrcdoc(rawUrl) && parentOrigin ? parentOrigin : rawUrl;
              const effectiveOrigin = originOfUrl(effectiveUrl);
              const cachedSensitive = Boolean(entry.url) && !isBlankOrSrcdoc(entry.url) && isSensitiveOopifOrigin(entry.url);
              const treeSensitive = Boolean(treeUrl) && !isBlankOrSrcdoc(treeUrl) && isSensitiveOopifOrigin(treeUrl);
              const tooSmall = bounds !== undefined && (bounds.width < OOPIF_MIN_EDGE || bounds.height < OOPIF_MIN_EDGE);
              const overCap = depth > OOPIF_MAX_DEPTH || attachedTargets.length >= OOPIF_MAX_IFRAMES;
              const excluded = overCap || tooSmall || effectiveOrigin === null || cachedSensitive || treeSensitive || isSensitiveOopifOrigin(effectiveUrl);

              if (attachedTargets.length < OOPIF_MAX_IFRAMES) {
                attachedTargets.push({
                  sessionId: entry.sessionId,
                  targetId: entry.targetId,
                  frameId,
                  parentFrameId,
                  ...(resolvedParentSessionId !== undefined ? { parentSessionId: resolvedParentSessionId } : {}),
                  type: entry.type,
                  url: effectiveUrl,
                  depth,
                  ...(name !== undefined ? { name } : {}),
                  ...(id !== undefined ? { id } : {}),
                  ...(bounds !== undefined ? { bounds } : {}),
                });
              }

              if (excluded) {
                // Never leave a live debugger session attached to a sensitive, opaque, or excluded OOPIF.
                detachExcluded(entry);
                continue;
              }

              if (depth < OOPIF_MAX_DEPTH) {
                const childOffsetX = bounds?.x ?? parentOffsetX;
                const childOffsetY = bounds?.y ?? parentOffsetY;
                parentMetaBySession.set(entry.sessionId, {
                  frameId,
                  depth,
                  origin: effectiveOrigin,
                  offsetX: childOffsetX,
                  offsetY: childOffsetY,
                });
                parentMetaByFrame.set(frameId, {
                  sessionId: entry.sessionId,
                  depth,
                  origin: effectiveOrigin,
                  offsetX: childOffsetX,
                  offsetY: childOffsetY,
                });
                if (!autoSet.has(entry.sessionId)) {
                  await debuggerOf
                    .sendCommand("Target.setAutoAttach", autoAttachParams, entry.sessionId)
                    .then(() => autoSet.add(entry.sessionId))
                    .catch(() => undefined);
                }
              }
            }
            return res;
          }
          return redactAx(method, await debuggerOf.sendCommand(method, params));
        };

        const stitched = await collectSafeOopifObservations({
          baseDraft,
          send,
          attachedTargets,
          keepAutoAttach: true,
          readFrame: async (target) => {
            const childSend = (method: string, params: Record<string, unknown> = {}) =>
              debuggerOf.sendCommand(method, params, target.sessionId);
            const cookieUrls = /^https?:\/\//i.test(target.url) ? [target.url] : [];
            const [childSnap, childAx, childFrames, childCookieRes] = await Promise.all([
              childSend("DOMSnapshot.captureSnapshot", {
                computedStyles: [...SNAPSHOT_STYLES],
                includePaintOrder: true,
                includeDOMRects: true,
              }),
              childSend("Accessibility.getFullAXTree").then(redactAxTreePasswords),
              childSend("Page.getFrameTree").catch(() => ({
                frameTree: { frame: { id: target.frameId, parentId: target.parentFrameId ?? undefined, url: target.url } },
              })),
              cookieUrls.length > 0
                ? childSend("Network.getCookies", { urls: cookieUrls }).catch(() => null)
                : Promise.resolve(null),
            ]);
            if (cookieUrls.length > 0) {
              const childHasCookies = Array.isArray((childCookieRes as { cookies?: unknown } | null)?.cookies);
              if (childHasCookies) {
                pushCookies(childCookieRes);
              } else {
                const fallbackRes = await debuggerOf
                  .sendCommand("Network.getCookies", { urls: cookieUrls })
                  .catch(() => null);
                pushCookies(fallbackRes);
              }
            }
            const childFrameTree = (childFrames as { frameTree?: FrameTreeNode })?.frameTree ?? {
              frame: { id: target.frameId, ...(target.parentFrameId ? { parentId: target.parentFrameId } : {}), url: target.url },
            };
            // Re-verify live documentURL and frameTree URL after snapshot capture in case the OOPIF navigated same-site to a sensitive subdomain.
            const typedSnap = childSnap as DomSnapshot;
            const liveDocUrl = typedSnap.documents[0] ? (typedSnap.strings[typedSnap.documents[0].documentURL] ?? "") : "";
            const liveTreeUrl = childFrameTree.frame?.url ?? "";
            const liveUrls = [liveDocUrl, liveTreeUrl].filter((u) => u.length > 0 && !isBlankOrSrcdoc(u));
            if (liveUrls.some((u) => originOfUrl(u) === null || isSensitiveOopifOrigin(u))) {
              detachSession(tabId, target.sessionId);
              liveAttachedByTab.get(tabId)?.delete(target.targetId);
              throw new Error("oopif_sensitive_navigation");
            }
            const baseAxNodes = (((childAx as { nodes?: ReadonlyArray<AxNode> } | null)?.nodes) ?? []).map((n) => ({
              ...n,
              frameId: target.frameId,
            }));
            const nestedAxNodes = await collectChildFrameAxNodes(childSend, typedSnap, childFrameTree);
            const { draft: childDraft, sensitiveValues } = buildObservationDraft({
              ref: baseDraft.ref,
              surfaceGeneration: baseDraft.surfaceGeneration,
              title: "",
              snapshot: typedSnap,
              ax: [...baseAxNodes, ...nestedAxNodes],
              frameTree: childFrameTree,
              isSensitiveField,
            });
            for (const val of sensitiveValues) collectedSensitiveValues.push(val);
            const ownerBackendNodeId = ownerNodeByFrame.get(target.frameId);
            const offsetX = target.bounds?.x ?? 0;
            const offsetY = target.bounds?.y ?? 0;
            collectedRoutes.push({
              frameId: target.frameId,
              targetId: target.targetId,
              parentFrameId: target.parentFrameId,
              ...(target.parentSessionId !== undefined ? { parentSessionId: target.parentSessionId } : {}),
              origin: target.origin,
              ...(ownerBackendNodeId !== undefined ? { ownerBackendNodeId } : {}),
              depth: target.depth,
              offsetX,
              offsetY,
            });
            sessionByFrame.set(target.frameId, target.sessionId);
            // Safe in-process subframes hosted inside this OOPIF share its flattened session and offset.
            for (const subFrame of childDraft.frames) {
              if (subFrame.frameId === target.frameId || subFrame.omitted !== undefined) continue;
              collectedRoutes.push({
                frameId: subFrame.frameId,
                targetId: target.targetId,
                parentFrameId: target.frameId,
                ...(target.parentSessionId !== undefined ? { parentSessionId: target.parentSessionId } : {}),
                isInProcessAlias: true,
                origin: subFrame.origin ?? target.origin,
                ...(ownerBackendNodeId !== undefined ? { ownerBackendNodeId } : {}),
                depth: target.depth,
                offsetX,
                offsetY,
              });
              sessionByFrame.set(subFrame.frameId, target.sessionId);
            }
            return { elements: childDraft.elements, frames: childDraft.frames };
          },
        });
        setTabRoutes(tabId, collectedRoutes);
        if (sessionByFrame.size > 0) {
          ensureDetachTracking(tabId, debuggerOf);
          let perTab = sessionsByTab.get(tabId);
          if (!perTab) {
            perTab = new Map();
            sessionsByTab.set(tabId, perTab);
          }
          for (const [fid, sid] of sessionByFrame) perTab.set(fid, sid);
        }
        return { draft: stitched, sensitiveValues: collectedSensitiveValues, cookies: collectedCookies };
      } finally {
        debuggerOf.off("message", onMessage);
      }
    };
  };

  const frameOffset = async (
    tabId: string,
    debuggerOf: FlattenedDebugger,
    frameId: string | undefined,
  ): Promise<{ readonly x: number; readonly y: number }> => {
    if (frameId === undefined) return { x: 0, y: 0 };
    const route = routesByTab.get(tabId)?.get(frameId);
    if (!route) return { x: 0, y: 0 };
    return readLiveOffset(tabId, debuggerOf, route);
  };

  return {
    clearTab,
    clearAll,
    setInProcessFrames,
    setTabRoutes,
    frameOffset,
    sendForFrame,
    createOopifStitcher,
  };
}
