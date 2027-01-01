// Fail-closed CDP capture-time redaction; secret classification lives solely in @goat2/secret-redaction.
// Stalled child sessions stay masked; top-frame or shown-owner failures refuse the capture.
import { changesAreHarmless, decideFrame, matchesFilledSecret } from "./captureRedactionDecide.ts";
import { autoAttachCoordinatorFor, type AttachedFrameTarget, type AutoAttachLease } from "./AutoAttachCoordinator.ts";
import { isWorkletTargetType } from "./cdpAutoAttach.ts";
import {
  captureRedactionPage,
  type CollectedFrame,
  type FrameDecision,
  type FrameVerification,
  type RedactionRect,
} from "./captureRedactionPage.ts";
import { captureRedactionChanges } from "./captureRedactionChanges.ts";
import { capturePrePaintBlank } from "./capturePrePaintBlank.ts";
import { captureRedactionGenerated } from "./captureRedactionGenerated.ts";
import type { DomNode, FrameRecord, FrameTreeNode } from "./captureRedactionFrame.ts";
import { shownArea, topViewportRects } from "./captureRedactionRects.ts";
import { PreviewCaptureRedactionError, type CaptureRefusalDiagnostic, type PreviewCaptureRedactionSubreason } from "./ManagerErrors.ts";
import { mayHideFilled, showFrame, textsOf, type CaptureExemption } from "./captureRedactionPolicy.ts";
import { redactPngBuffer, type RedactCssRect } from "./pngRedaction.ts";
import { mergeDriftedGeometry } from "./redactionDrift.ts";
import { isSensitiveSubframeUrl } from "./sensitiveOriginHosts.ts";

export { decideFrame, isSensitiveSubframeUrl, matchesFilledSecret };

export const CAPTURE_TEXT_BUDGET_BYTES = 256 * 1024;
export const CAPTURE_REDACTION_COMMAND_TIMEOUT_MS = 2_000;
export const CAPTURE_REDACTION_DOCUMENT_TIMEOUT_MS = 8_000;
export const PREPAINT_BLANK_LEASE_MS = 10_000;
export const PREPAINT_PAINT_SETTLE_TIMEOUT_MS = 1_000;
const WORLD_NAME = "goat2-capture-redaction";
const OBJECT_GROUP = "goat2-capture-redaction";

/** Admission filter for compositor screencast frames: drops any frame whose metadata.timestamp (Unix seconds) precedes blankSince. */
export const shouldAdmitScreencastFrame = (
  metadataTimestampSecs: number | undefined,
  blankSinceSecs: number | undefined,
): boolean => {
  if (blankSinceSecs === undefined || !Number.isFinite(blankSinceSecs) || blankSinceSecs <= 0) return true;
  if (metadataTimestampSecs === undefined || !Number.isFinite(metadataTimestampSecs) || metadataTimestampSecs <= 0) return false;
  return metadataTimestampSecs >= blankSinceSecs;
};

export class CaptureRedactionCommandTimeoutError extends Error {
  readonly method: string;
  readonly timeoutMs: number;
  /** False when skipped because the session missed an earlier deadline (never sent). */
  readonly sent: boolean;
  constructor(method: string, timeoutMs: number, stalledEarlier: boolean) {
    super(
      stalledEarlier
        ? `${method} not sent: the session missed an earlier deadline`
        : `${method} timed out after ${timeoutMs}ms`,
    );
    this.name = "CaptureRedactionCommandTimeoutError";
    this.method = method;
    this.timeoutMs = timeoutMs;
    this.sent = !stalledEarlier;
  }
}

export interface RedactionDebuggee {
  sendCommand(method: string, params?: object, sessionId?: string): Promise<unknown>;
  on(event: "message", listener: RedactionMessageListener): unknown;
  off(event: "message", listener: RedactionMessageListener): unknown;
}
type RedactionMessageListener = (event: unknown, method: string, params: unknown, sessionId?: string) => void;

export interface CaptureRedaction {
  readonly verify: () => Promise<void>;
  readonly deviceScaleFactor: () => number | undefined;
  readonly hasRects: () => boolean;
  readonly redactPng: (
    png: Uint8Array,
    options?: { readonly cropRect?: RedactCssRect; readonly cssWidth?: number; readonly cssHeight?: number },
  ) => Uint8Array;
  readonly cleanup: () => Promise<void>;
  /** True when anything was hidden, a frame is sensitive, or any frame could not be verified (fail closed). */
  readonly sensitive: () => boolean;
  /** True when auto-attach and frame-tree enumeration completed across every frame session. */
  readonly framesKnown: () => boolean;
  /** Unix epoch seconds (`max(paintedTimestamp) / 1000`) once pre-paint blanking has settled. */
  readonly blankSince: () => number | undefined;
}

const randomToken = (): string => {
  const bytes = new Uint8Array(12);
  globalThis.crypto.getRandomValues(bytes);
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
};

// Reference-counted hold so a screenshot during an active recording leaves the recording's DOM domain enabled.
const debuggeeHolds = new WeakMap<object, number>();
export const holdDebuggee = (debuggee: object): (() => void) => {
  debuggeeHolds.set(debuggee, (debuggeeHolds.get(debuggee) ?? 0) + 1);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    const left = (debuggeeHolds.get(debuggee) ?? 1) - 1;
    if (left > 0) debuggeeHolds.set(debuggee, left);
    else debuggeeHolds.delete(debuggee);
  };
};

const unscreened = async (
  exemption: CaptureExemption,
  send: <A>(method: string, params: object, sessionId: string | undefined) => Promise<A>,
  refuse: (reason: PreviewCaptureRedactionError["reason"], cause?: unknown) => PreviewCaptureRedactionError,
): Promise<CaptureRedaction> => {
  const read = await send<{ result?: { value?: unknown } }>(
    "Runtime.evaluate",
    { expression: "devicePixelRatio", returnByValue: true },
    undefined,
  ).catch(() => undefined);
  const dpr = read?.result?.value;
  return {
    verify: async () => {
      if (!exemption.everything()) throw refuse("verification-mismatch", new Error("the page must be screened now"));
    },
    deviceScaleFactor: () => (typeof dpr === "number" && Number.isFinite(dpr) && dpr > 0 ? dpr : undefined),
    hasRects: () => false,
    redactPng: (png) => png,
    cleanup: async () => undefined,
    sensitive: () => false,
    framesKnown: () => true,
    blankSince: () => undefined,
  };
};

export const prepareCaptureRedaction = async (input: {
  readonly debuggee: RedactionDebuggee;
  readonly tabId: string;
  readonly webContentsId: number;
  readonly log: (line: string) => void;
  readonly token?: string;
  readonly filledSecrets?: ReadonlyArray<string>;
  readonly exemption?: CaptureExemption | undefined;
  readonly documentSize?: { width: number; height: number; startsBeforeOrigin?: boolean };
  readonly keepHiddenFrameIds?: ReadonlyArray<string>;
  readonly timeouts?: { readonly commandMs?: number; readonly documentMs?: number };
  readonly prePaintLeaseMs?: number;
}): Promise<CaptureRedaction> => {
  const { debuggee, tabId, webContentsId, log } = input;
  const token = input.token ?? randomToken();
  const showAttribute = `data-goat2-show-${token}`;
  const maskAttribute = `data-goat2-mask-${token}`;
  const key = `goat2CaptureRedaction${token}`;
  const hasFilledSecrets = Boolean(input.filledSecrets && input.filledSecrets.length > 0);
  const exemption = hasFilledSecrets ? undefined : input.exemption;
  const filledSecrets = (): ReadonlyArray<string> => [...new Set([...(input.filledSecrets ?? []), ...(input.exemption?.filled() ?? [])])];
  const keepHiddenFrames = new Set(hasFilledSecrets ? [] : (input.keepHiddenFrameIds ?? []));
  let phase: CaptureRefusalDiagnostic["phase"] = "prepare";
  const diagnose = (rule: CaptureRefusalDiagnostic["rule"], frame: FrameRecord | undefined): CaptureRefusalDiagnostic => {
    const [category, elementRole] = (frame?.hid ?? ["none", "none"]) as readonly [CaptureRefusalDiagnostic["category"], CaptureRefusalDiagnostic["elementRole"]];
    return { rule, category, phase, elementRole, frameKind: !frame ? "none" : frame.isTop ? "top" : frame.sessionId === undefined ? "same_process" : "cross_process" };
  };
  const refuse = (
    reason: PreviewCaptureRedactionError["reason"],
    cause?: unknown,
    meta?: { readonly subreason?: PreviewCaptureRedactionSubreason; readonly navigatedFrameIds?: ReadonlyArray<string>; readonly rule?: CaptureRefusalDiagnostic["rule"]; readonly frame?: FrameRecord | undefined },
  ) =>
    new PreviewCaptureRedactionError(
      {
        tabId,
        webContentsId,
        reason,
        diagnostic: diagnose(meta?.rule ?? (meta?.navigatedFrameIds ? "frame_navigated" : "page_unreadable"), meta?.frame),
        ...(meta?.subreason ? { subreason: meta.subreason } : {}),
        ...(meta?.navigatedFrameIds && meta.navigatedFrameIds.length > 0
          ? { navigatedFrameIds: meta.navigatedFrameIds }
          : {}),
      },
      { cause },
    );
  const commandTimeoutMs = input.timeouts?.commandMs ?? CAPTURE_REDACTION_COMMAND_TIMEOUT_MS;
  const documentTimeoutMs = input.timeouts?.documentMs ?? CAPTURE_REDACTION_DOCUMENT_TIMEOUT_MS;
  const stalledSessions = new Set<string>();
  const send = <A>(method: string, params: object, sessionId: string | undefined, timeoutMs = commandTimeoutMs): Promise<A> => {
    if (sessionId !== undefined && stalledSessions.has(sessionId))
      return Promise.reject(new CaptureRedactionCommandTimeoutError(method, timeoutMs, true));
    let reply: Promise<unknown>;
    try {
      reply = Promise.resolve(
        sessionId === undefined ? debuggee.sendCommand(method, params) : debuggee.sendCommand(method, params, sessionId),
      );
    } catch (cause) {
      return Promise.reject(cause);
    }
    // One promise around the reply (no race/finally chain), so a capture takes as few turns as before.
    return new Promise<A>((resolve, reject) => {
      const timer = setTimeout(() => {
        if (sessionId !== undefined) stalledSessions.add(sessionId);
        log(
          `capture redaction: ${method} timed out after ${timeoutMs}ms (${sessionId === undefined ? "tab session" : "cross-process frame session, its frames stay hidden"})`,
        );
        reject(new CaptureRedactionCommandTimeoutError(method, timeoutMs, false));
      }, timeoutMs);
      reply.then(
        (value) => {
          clearTimeout(timer);
          resolve(value as A);
        },
        (cause: unknown) => {
          clearTimeout(timer);
          reject(cause);
        },
      );
    });
  };

  const refuseForgotten = (): void => {
    if (input.exemption?.forgot()) throw refuse("mask-failed", new Error("GOAT filled more values than it can look for"));
  };
  refuseForgotten();
  if (exemption?.everything()) return unscreened(exemption, send, refuse);

  let lease: AutoAttachLease | undefined;
  const children = (): ReadonlyArray<AttachedFrameTarget> => lease?.targets() ?? [];
  const frames = new Map<string, FrameRecord>();
  let topFrameId: string | undefined;
  let hidSomething = false;
  const detachedFrames = new Set<string>();
  const navigatedFrames = new Set<string>();
  const touchedSessions = new Set<string | undefined>([undefined]);
  let cleaned = false;
  const snapshots = new Map<string | undefined, DomNode>();
  const adoptedRoots = new Set<string>();
  const cleared = new Set<string>();
  let domGeneration = 0;
  let allFramesKnown = true;
  let blankSinceSecs: number | undefined;

  const isFrameNavigated = (frame: FrameRecord): boolean => {
    let cur: FrameRecord | undefined = frame;
    const visited = new Set<string>();
    while (cur && !cur.isTop && !visited.has(cur.frameId)) {
      if (navigatedFrames.has(cur.frameId)) return true;
      visited.add(cur.frameId);
      cur = cur.parentId !== undefined ? frames.get(cur.parentId) : undefined;
    }
    return false;
  };

  const isFrameDetached = (frame: FrameRecord): boolean => {
    let cur: FrameRecord | undefined = frame;
    const visited = new Set<string>();
    while (cur && !cur.isTop && !visited.has(cur.frameId)) {
      if (detachedFrames.has(cur.frameId)) return true;
      visited.add(cur.frameId);
      cur = cur.parentId !== undefined ? frames.get(cur.parentId) : undefined;
    }
    return false;
  };

  const onMessage: RedactionMessageListener = (_event, method, params, sessionId) => {
    if (method.startsWith("DOM.") || method.startsWith("Page.frame") || method.startsWith("Target.")) {
      domGeneration += 1;
      snapshots.clear();
    }
    const value = params as {
      sessionId?: string;
      frameId?: string;
      reason?: string;
      frame?: { id?: string };
      targetInfo?: { type?: string; targetId?: string; parentFrameId?: string };
    };
    if (method === "Page.frameDetached" && typeof value?.frameId === "string" && value.reason === "remove") {
      detachedFrames.add(value.frameId);
    } else if (method === "Page.frameAttached" && typeof value?.frameId === "string") {
      detachedFrames.delete(value.frameId);
    } else if (method === "Page.frameNavigated" && typeof value?.frame?.id === "string") {
      navigatedFrames.add(value.frame.id);
    }
    if (method === "Target.attachedToTarget" && typeof value.sessionId === "string") {
      if (value.targetInfo?.type !== "iframe" || typeof value.targetInfo.targetId !== "string") {
        if (isWorkletTargetType(value.targetInfo?.type)) {
          void send("Runtime.runIfWaitingForDebugger", {}, value.sessionId).catch(() => undefined);
        }
        void send("Target.detachFromTarget", { sessionId: value.sessionId }, sessionId).catch(() => undefined);
      }
    }
  };

  const callHelper = async <A>(frame: FrameRecord, method: string, ...args: ReadonlyArray<unknown>): Promise<A> => {
    if (frame.contextId === undefined) throw new Error(`frame ${frame.frameId} has no isolated world`);
    const response = await send<{ result?: { value?: unknown }; exceptionDetails?: unknown }>(
      "Runtime.evaluate",
      {
        expression: `globalThis[${JSON.stringify(key)}].${method}(...${JSON.stringify(args)})`,
        contextId: frame.contextId,
        returnByValue: true,
        awaitPromise: method === "painted",
      },
      frame.sessionId,
      method === "collect" ? documentTimeoutMs : commandTimeoutMs,
    );
    if (response?.exceptionDetails) throw new Error(`${method} threw in frame ${frame.frameId}`);
    return response?.result?.value as A;
  };

  const callOnNode = async (
    frame: FrameRecord,
    backendNodeId: number,
    method: "addRoot" | "showOwner",
    trackFrameId?: string,
  ): Promise<boolean> => {
    const resolved = await send<{ object?: { objectId?: string } }>(
      "DOM.resolveNode",
      { backendNodeId, executionContextId: frame.contextId, objectGroup: OBJECT_GROUP },
      frame.sessionId,
    );
    const objectId = resolved?.object?.objectId;
    if (typeof objectId !== "string") return false;
    const functionDeclaration =
      method === "showOwner" && trackFrameId !== undefined
        ? `function (key, frameId) { if (frameId && globalThis[key].trackOwner) globalThis[key].trackOwner(this, frameId); return globalThis[key].showOwner(this); }`
        : `function (key) { return globalThis[key].${method}(this); }`;
    const callArgs =
      method === "showOwner" && trackFrameId !== undefined
        ? [{ value: key }, { value: trackFrameId }]
        : [{ value: key }];
    const response = await send<{ result?: { value?: unknown }; exceptionDetails?: unknown }>(
      "Runtime.callFunctionOn",
      {
        objectId,
        functionDeclaration,
        arguments: callArgs,
        returnByValue: true,
      },
      frame.sessionId,
    );
    return !response?.exceptionDetails && response?.result?.value === true;
  };

  const failFrame = (frame: FrameRecord, step: string, cause: unknown) => {
    frame.state = "failed";
    if (frame.isTop) throw refuse("mask-failed", cause, { frame });
    // A frame whose element is (or may be) shown can no longer be checked: its pixels would show unverified.
    if (frame.ownerShown)
      throw refuse("verification-mismatch", cause, { subreason: "subframe-navigated", navigatedFrameIds: [frame.frameId], frame });
    log(`capture redaction: frame ${frame.frameId} stays hidden (${step}: ${String(cause)})`);
  };

  const collectShadowRoots = (
    rootNode: DomNode,
    topFrameId: string,
  ): Array<{ readonly frameId: string; readonly backendNodeId: number }> => {
    const found: Array<{ readonly frameId: string; readonly backendNodeId: number }> = [];
    const walk = (node: DomNode, frameId: string) => {
      for (const sr of node.shadowRoots ?? []) {
        if (sr.shadowRootType === "user-agent") continue;
        found.push({ frameId, backendNodeId: sr.backendNodeId });
        walk(sr, frameId);
      }
      for (const child of node.children ?? []) walk(child, frameId);
      // Only descend into a contentDocument whose frameId is tracked; unknown contentDocuments stay hidden behind OWNERS.
      if (node.contentDocument && typeof node.frameId === "string" && frames.has(node.frameId)) {
        walk(node.contentDocument, node.frameId);
      }
    };
    walk(rootNode, topFrameId);
    return found;
  };

  const adoptShadowRoots = async (reuseSnapshot = false): Promise<void> => {
    for (const sessionId of touchedSessions) {
      const sessionFrames = [...frames.values()].filter((frame) => frame.sessionId === sessionId);
      const top = sessionFrames.find((frame) => frame.parentId === undefined || !frames.has(frame.parentId) || frames.get(frame.parentId)?.sessionId !== sessionId);
      if (!top) continue;
      let roots: Array<{ readonly frameId: string; readonly backendNodeId: number }> = [];
      try {
        let root = reuseSnapshot ? snapshots.get(sessionId) : undefined;
        if (!root) {
          const generation = domGeneration;
          const document = await send<{ root?: DomNode }>("DOM.getDocument", { depth: -1, pierce: true }, sessionId, documentTimeoutMs);
          root = document?.root;
          if (root && generation === domGeneration) snapshots.set(sessionId, root);
        }
        if (root) roots = collectShadowRoots(root, top.frameId);
      } catch (cause) {
        for (const frame of sessionFrames) if (frame.state !== "failed") failFrame(frame, "DOM.getDocument", cause);
        continue;
      }
      const seenKeys = new Set(roots.map((r) => `${r.frameId}:${r.backendNodeId}`));
      let refreshedRootIds: Set<number> | undefined;
      const isRootStillPresent = async (backendNodeId: number): Promise<boolean> => {
        if (refreshedRootIds === undefined) {
          const generation = domGeneration;
          const document = await send<{ root?: DomNode }>("DOM.getDocument", { depth: -1, pierce: true }, sessionId, documentTimeoutMs);
          if (document?.root && generation === domGeneration) snapshots.set(sessionId, document.root);
          const refreshed = document?.root ? collectShadowRoots(document.root, top.frameId) : [];
          refreshedRootIds = new Set(refreshed.map((r) => r.backendNodeId));
          for (const candidate of refreshed) {
            const candidateKey = `${candidate.frameId}:${candidate.backendNodeId}`;
            if (!seenKeys.has(candidateKey)) {
              seenKeys.add(candidateKey);
              roots.push(candidate);
            }
          }
        }
        return refreshedRootIds.has(backendNodeId);
      };
      for (const root of roots) {
        const frame = frames.get(root.frameId);
        if (!frame || frame.state === "failed" || frame.state === "pending") continue;
        try {
          if (!(await callOnNode(frame, root.backendNodeId, "addRoot"))) throw new Error("shadow root not adopted");
          adoptedRoots.add(`${frame.sessionId ?? ""}:${root.backendNodeId}`);
        } catch (cause) {
          try {
            if (!(await isRootStillPresent(root.backendNodeId))) {
              log(`capture redaction: shadow root ${root.backendNodeId} in frame ${frame.frameId} disappeared before adoption`);
              continue;
            }
          } catch {
            // Re-check failed: fall through and fail closed.
          }
          failFrame(frame, "shadow root", cause);
        }
      }
    }
  };

  const MAX_TAKEN_OUT = 2_048;
  // Detached elements retain closed shadow roots invisible to page JS; refuse if any went unread.
  const checkTakenOut = async (frame: FrameRecord, count: number, early = false): Promise<void> => {
    if (count > MAX_TAKEN_OUT) throw new Error(`${count} elements taken out`);
    const list = await send<{ result?: { objectId?: string } }>(
      "Runtime.evaluate",
      { expression: `globalThis[${JSON.stringify(key)}].takeOut(${early})`, contextId: frame.contextId, objectGroup: OBJECT_GROUP },
      frame.sessionId,
    );
    const own = await send<{ result?: ReadonlyArray<{ name: string; value?: { objectId?: string } }> }>(
      "Runtime.getProperties",
      { objectId: list?.result?.objectId, ownProperties: true },
      frame.sessionId,
    );
    const elements = (own?.result ?? []).filter((property) => /^\d+$/.test(property.name));
    if (elements.length < count) throw new Error("elements taken out could not be listed");
    await Promise.all(elements.map(async ({ value }) => {
      const described = await send<{ node?: DomNode }>("DOM.describeNode", { objectId: value?.objectId, depth: 1 }, frame.sessionId);
      if (!described?.node) throw new Error("an element taken out could not be read");
      for (const root of described.node.shadowRoots ?? [])
        if (root.shadowRootType !== "user-agent" && !adoptedRoots.has(`${frame.sessionId ?? ""}:${root.backendNodeId}`))
          throw new Error("an element taken out had an unread shadow root");
    }));
  };

  const maskEarly = async (frame: FrameRecord): Promise<void> => {
    frame.early = false;
    try {
      await callHelper(frame, "maskEarly");
    } catch (cause) {
      return failFrame(frame, "mask", cause);
    }
    frame.hides = true;
    frame.hasRectGeometry = false;
  };

  const changedHarmlessly = (frame: FrameRecord, result: FrameVerification | undefined): boolean =>
    !result?.changed || (frame.exemptOrigin !== undefined ? exemption?.holdsFilled(textsOf(result.changed)) === false : changesAreHarmless(result.changed, filledSecrets(), cleared));

  const settleEarly = async (frame: FrameRecord, result: FrameVerification): Promise<FrameVerification> => {
    if (!result?.ok || result.early === undefined) return result;
    let harmless = changedHarmlessly(frame, result);
    if (harmless && result.early > 0 && frame.exemptOrigin === undefined) harmless = await checkTakenOut(frame, result.early, true).then(() => true, () => false);
    if (harmless) {
      frame.early = true;
      return result;
    }
    await callHelper(frame, "maskEarly");
    return callHelper<FrameVerification>(frame, "verify");
  };

  const verifyFrames = async (preparing = false): Promise<void> => {
    await adoptShadowRoots(preparing);
    if (topFrameId !== undefined && navigatedFrames.has(topFrameId)) {
      throw refuse("verification-mismatch", new Error(`top frame ${topFrameId} navigated during capture`), {
        subreason: "top-frame-navigated",
        navigatedFrameIds: [topFrameId],
      });
    }
    const navigatedShownIds = [...frames.values()]
      .filter((frame) => !frame.isTop && frame.ownerShown && isFrameNavigated(frame))
      .map((frame) => frame.frameId);
    if (navigatedShownIds.length > 0) {
      throw refuse(
        "verification-mismatch",
        new Error(`shown frame ${navigatedShownIds[0]} navigated during capture`),
        { subreason: "subframe-navigated", navigatedFrameIds: navigatedShownIds },
      );
    }
    const drifted: FrameRecord[] = [];
    for (const frame of frames.values()) {
      if (frame.state !== "installed" && frame.state !== "verified") continue;
      if (!frame.isTop && !frame.ownerShown && isFrameNavigated(frame)) {
        frame.state = "failed";
        log(`capture redaction: hidden frame ${frame.frameId} navigated during capture (stays masked)`);
        continue;
      }
      if (!frame.isTop && isFrameDetached(frame)) {
        frame.state = "failed";
        log(`capture redaction: frame ${frame.frameId} detached during capture`);
        continue;
      }
      let result: FrameVerification;
      try {
        result = await callHelper<FrameVerification>(frame, "verify");
        if (preparing) result = await settleEarly(frame, result);
      } catch (cause) {
        if (frame.isTop && navigatedFrames.has(frame.frameId)) {
          throw refuse("verification-mismatch", cause, {
            subreason: "top-frame-navigated",
            navigatedFrameIds: [frame.frameId],
          });
        }
        if (!frame.isTop && frame.ownerShown && isFrameNavigated(frame)) {
          throw refuse("verification-mismatch", cause, {
            subreason: "subframe-navigated",
            navigatedFrameIds: [frame.frameId],
          });
        }
        if (!frame.isTop && isFrameDetached(frame)) {
          frame.state = "failed";
          log(`capture redaction: frame ${frame.frameId} detached during capture`);
          continue;
        }
        // The top frame, or a frame whose element is already shown and still attached (e.g. navigated or swapped),
        // lost its world: its new document carries no masks.
        if (frame.isTop || frame.ownerShown) {
          throw refuse("verification-mismatch", cause, {
            subreason: frame.isTop ? "mask-broken" : "subframe-navigated",
            ...(frame.isTop ? {} : { navigatedFrameIds: [frame.frameId] }),
            frame,
          });
        }
        failFrame(frame, "verify", cause);
        continue;
      }
      const exempt = frame.exemptOrigin !== undefined;
      if (typeof result?.timeOrigin === "number" && Number.isFinite(result.timeOrigin)) {
        if (frame.timeOrigin === undefined) {
          frame.timeOrigin = result.timeOrigin;
        } else if (result.timeOrigin !== frame.timeOrigin) {
          const navError = new Error(`frame ${frame.frameId} performance.timeOrigin changed during capture`);
          if (!frame.isTop && !frame.ownerShown) {
            failFrame(frame, "verify", navError);
            continue;
          }
          throw refuse("verification-mismatch", navError, {
            subreason: frame.isTop ? "top-frame-navigated" : "subframe-navigated",
            navigatedFrameIds: [frame.frameId],
            frame,
          });
        }
      }
      if (exempt && (!exemption?.frame(frame.exemptOrigin) || mayHideFilled(exemption, frame.unread)))
        throw refuse("verification-mismatch", new Error("a frame shown as it is must be screened now"), { subreason: "mask-broken", rule: "page_changed", frame });
      if (result?.ok && result.takenOut && !exempt) {
        try {
          await checkTakenOut(frame, result.takenOut);
        } catch (cause) {
          if (frame.isTop || frame.ownerShown) throw refuse("verification-mismatch", cause, { subreason: "mask-broken", rule: "page_changed", frame });
          failFrame(frame, "verify", cause);
          continue;
        }
      }
      const harmless = changedHarmlessly(frame, result);
      if (!result?.ok || !harmless) {
        const error = new Error(
          harmless
            ? `${result?.failures ?? "?"} mask(s) did not hold in frame ${frame.frameId}`
            : `frame ${frame.frameId} showed something to mask during capture`,
        );
        if (!frame.isTop && !frame.ownerShown) {
          failFrame(frame, "verify", error);
          continue;
        }
        throw refuse("verification-mismatch", error, { subreason: "mask-broken", rule: harmless && frame.masked ? "mask_moved" : "page_changed", frame });
      }
      if (result.forced > 0) log(`capture redaction: ${result.forced} inline mask(s) in frame ${frame.frameId}`);
      frame.masked = result.masked !== false;
      frame.hides = result.hides !== false;
      frame.couldTakeSecret = result.couldTakeSecret !== false;
      frame.changed = result.changed !== undefined;
      if (result.drifted === true) drifted.push(frame);
      if (Array.isArray(result.rects)) {
        const merged = frame.hasRectGeometry ? mergeDriftedGeometry(frame, result) : undefined;
        if (merged) {
          frame.paintRects = merged.paintRects;
          frame.childFramePad = merged.childFramePad;
        } else {
          if (merged === null) drifted.push(frame);
          frame.paintRects = result.rects;
          frame.childFramePad = {};
        }
        frame.rects = result.rects;
        frame.hasRectGeometry = true;
      }
      if (result.childFrameRects && typeof result.childFrameRects === "object") {
        frame.childFrameRects = result.childFrameRects;
        frame.childFrameScale = result.childFrameScale ?? {};
      }
      if (typeof result.dpr === "number" && Number.isFinite(result.dpr) && result.dpr > 0) {
        frame.dpr = result.dpr;
      }
      if (typeof result.viewportWidth === "number" && Number.isFinite(result.viewportWidth) && result.viewportWidth > 0) {
        frame.viewportWidth = result.viewportWidth;
      }
      if (typeof result.viewportHeight === "number" && Number.isFinite(result.viewportHeight) && result.viewportHeight > 0) {
        frame.viewportHeight = result.viewportHeight;
      }
      frame.pinch = result.pinch;
      frame.hiddenOwners = result.hiddenOwners ?? 0;
      if (frame.hiddenOwners > 0) frame.hid ??= ["hidden_frame", "iframe"];
      frame.state = "verified";
    }
    // A page that moved shows no secret as long as nothing is masked in it, nor in any frame it carries along.
    const masksInside = (frame: FrameRecord): boolean =>
      frame.masked || [...frames.values()].some((child) => child.parentId === frame.frameId && child.ownerShown && masksInside(child));
    const unsafe = drifted.find(masksInside);
    if (unsafe) {
      throw refuse(
        "verification-mismatch",
        new Error(`capture redaction geometry drifted during capture in frame ${unsafe.frameId}`),
        { subreason: "mask-broken", rule: "mask_moved", frame: unsafe },
      );
    }
  };

  const hidingFrame = (hiddenOwners: (frame: FrameRecord) => number): FrameRecord | undefined =>
    [...frames.values()].find((frame) => frame.hides || hiddenOwners(frame) > 0 || frame.state !== "verified" || (!frame.isTop && !frame.ownerShown));

  // Fail closed if text mutated while any frame hides content (copied passwords/codes evade text rules).
  const refuseChangesWhileHiding = (): void => {
    if (![...frames.values()].some((frame) => frame.changed)) return;
    const hiding = hidingFrame((frame) => frame.hiddenOwners);
    if (hiding || navigatedFrames.size > 0)
      throw refuse("verification-mismatch", new Error(`the page changed while frame ${hiding?.frameId ?? "?"} hides something`), { subreason: "mask-broken", rule: "change_beside_hidden", frame: hiding });
  };

  const cleanup = async (): Promise<void> => {
    if (cleaned) return;
    cleaned = true;
    try {
      for (const frame of frames.values()) {
        if (frame.contextId === undefined) continue;
        try {
          await callHelper(frame, "cleanup");
        } catch (cause) {
          log(`capture redaction: cleanup failed in frame ${frame.frameId}: ${String(cause)}`);
        }
      }
      for (const sessionId of touchedSessions) {
        await send("Runtime.releaseObjectGroup", { objectGroup: OBJECT_GROUP }, sessionId).catch(() => undefined);
        // DOM.getDocument enables DOM per session; disable it unless a live recording holds the debuggee.
        if (!debuggeeHolds.has(debuggee)) await send("DOM.disable", {}, sessionId).catch(() => undefined);
      }
    } finally {
      debuggee.off("message", onMessage);
      await lease?.release().catch((cause: unknown) => log(`capture redaction: auto-attach not restored: ${String(cause)}`));
    }
  };

  try {
    debuggee.on("message", onMessage);
    lease = autoAttachCoordinatorFor(debuggee).acquire({ send });
    if (!lease.isEnabled()) await lease.enable();
    // Ask each nesting wave in parallel so silent cross-process frames cost one deadline per level, not per frame.
    const asked = new Set<string>();
    const unasked = () => children().map((child) => child.sessionId).filter((id) => !asked.has(id));
    for (let wave = unasked(); wave.length > 0; wave = unasked()) {
      for (const sessionId of wave) asked.add(sessionId);
      await Promise.all(
        wave.map((sessionId) =>
          lease?.isEnabled(sessionId)
            ? undefined
            : lease?.enable(sessionId).catch((cause: unknown) => {
                allFramesKnown = false;
                log(`capture redaction: nested auto-attach failed: ${String(cause)}`);
              }),
        ),
      );
    }
    const childSessions = new Map(children().map((child) => [child.sessionId, child] as const));
    const childRoots = new Map([...childSessions.values()].map((child) => [child.targetId, child] as const));
    const sessions: Array<string | undefined> = [undefined, ...childSessions.keys()];
    for (const sessionId of sessions) {
      let tree: { frameTree?: FrameTreeNode } | undefined;
      try {
        tree = await send<{ frameTree?: FrameTreeNode }>("Page.getFrameTree", {}, sessionId);
      } catch (cause) {
        if (sessionId === undefined) throw refuse("mask-failed", cause);
        allFramesKnown = false;
        log(`capture redaction: a cross-process frame stays hidden (Page.getFrameTree: ${String(cause)})`);
        continue;
      }
      touchedSessions.add(sessionId);
      const sessionRoot = sessionId === undefined ? undefined : childSessions.get(sessionId);
      const walk = (node: FrameTreeNode, parentId: string | undefined, isSessionRoot: boolean) => {
        const owner = childRoots.get(node.frame.id);
        // A cross-process frame belongs to its own session, not to the session that also lists it.
        if (owner && owner.sessionId !== sessionId) return;
        const isTop = sessionId === undefined && isSessionRoot;
        if (isTop) topFrameId = node.frame.id;
        frames.set(node.frame.id, {
          frameId: node.frame.id,
          parentId: node.frame.parentId ?? parentId ?? (isSessionRoot ? sessionRoot?.parentFrameId : undefined),
          sessionId,
          url: node.frame.url,
          isTop,
          ownerShown: false,
          contextId: undefined,
          state: "pending",
          rects: [],
          paintRects: [],
          childFrameRects: {},
          childFrameScale: {},
          childFramePad: {},
          dpr: undefined,
          viewportWidth: undefined,
          viewportHeight: undefined,
          hasRectGeometry: false,
          hiddenOwners: 0,
          masked: true, hides: true, couldTakeSecret: true,
          hid: undefined,
          changed: false,
          early: false,
          unread: false,
          pinch: undefined,
        });
        for (const child of node.childFrames ?? []) walk(child, node.frame.id, false);
      };
      if (!tree?.frameTree) {
        if (sessionId === undefined) throw refuse("mask-failed", new Error("no frame tree"));
        continue;
      }
      walk(tree.frameTree, undefined, true);
    }

    const leaseMs = input.prePaintLeaseMs ?? PREPAINT_BLANK_LEASE_MS;
    const install = (frame: FrameRecord) => `(${captureRedactionPage.toString()})(${JSON.stringify(showAttribute)}, ${JSON.stringify(maskAttribute)}, ${JSON.stringify(key)}, false, ${captureRedactionChanges.toString()}, ${JSON.stringify(frame.isTop ? input.documentSize : undefined)}, ${captureRedactionGenerated.toString()}, ${capturePrePaintBlank.toString()}, ${JSON.stringify(leaseMs)})`;
    for (const frame of frames.values()) {
      try {
        const world = await send<{ executionContextId?: unknown }>(
          "Page.createIsolatedWorld",
          { frameId: frame.frameId, worldName: WORLD_NAME, grantUniveralAccess: false },
          frame.sessionId,
        );
        if (typeof world?.executionContextId !== "number") throw new Error("no isolated world");
        frame.contextId = world.executionContextId;
        const installed = await send<{ result?: { value?: unknown }; exceptionDetails?: unknown }>(
          "Runtime.evaluate",
          { expression: install(frame), contextId: frame.contextId, returnByValue: true },
          frame.sessionId,
        );
        if (installed?.exceptionDetails || installed?.result?.value !== true) throw new Error("mask not installed");
        frame.state = "installed";
      } catch (cause) {
        failFrame(frame, "install", cause);
      }
    }
    await adoptShadowRoots();

    const origins = new Map<string, string>();
    let budget = CAPTURE_TEXT_BUDGET_BYTES;
    for (const frame of frames.values()) {
      if (frame.state !== "installed") continue;
      try {
        const collected = await callHelper<CollectedFrame>(frame, "collect", budget);
        budget = Math.max(0, budget - collected.used);
        frame.unread = collected.overflow;
        if (typeof collected.timeOrigin === "number" && Number.isFinite(collected.timeOrigin)) {
          frame.timeOrigin = collected.timeOrigin;
        }
        if (collected.origin && (collected.origin !== "null" || collected.sharesOpaqueOrigin)) origins.set(frame.frameId, collected.origin);
        if (exemption?.frame(collected.origin) && !exemption.holdsFilled(textsOf(collected)) && !mayHideFilled(exemption, collected.overflow)) frame.exemptOrigin = collected.origin;
        const decision = frame.exemptOrigin !== undefined
          ? showFrame(collected)
          : decideFrame(collected, { filledSecrets: filledSecrets() });
        if (decision.show.length < collected.fields.length || decision.mask.length > 0 || decision.maskAllText) hidSomething = true;
        if (decision.show.length < collected.fields.length) frame.hid = ["sensitive_field", "field"];
        else if (decision.mask.length > 0 || decision.maskAllText) frame.hid = ["secret_text", "text"];
        await callHelper(frame, "apply", decision);
      } catch (cause) {
        failFrame(frame, "collect", cause);
      }
    }

    await verifyFrames(true);
    const shouldKeepHidden = (frame: FrameRecord): boolean => {
      if (hasFilledSecrets || keepHiddenFrames.size === 0) return false;
      if (topFrameId !== undefined && navigatedFrames.has(topFrameId)) return false;
      let cur: FrameRecord | undefined = frame;
      const visited = new Set<string>();
      while (cur && !cur.isTop && !visited.has(cur.frameId)) {
        if (keepHiddenFrames.has(cur.frameId)) return true;
        visited.add(cur.frameId);
        cur = cur.parentId !== undefined ? frames.get(cur.parentId) : undefined;
      }
      return false;
    };
    for (const frame of frames.values()) {
      if (frame.isTop || frame.state !== "verified" || frame.parentId === undefined) continue;
      const parent = frames.get(frame.parentId);
      if (!parent || parent.state !== "verified") continue;
      // A sensitive foreign document can paint outside the field boxes we
      // measured. Keep its whole owner masked, including through nested frames.
      const origin = origins.get(frame.frameId);
      if ((frame.hid?.[0] === "sensitive_field" || frame.hid?.[0] === "secret_text") &&
          (!origin || !topFrameId || origin !== origins.get(topFrameId) || origin !== origins.get(parent.frameId))) continue;
      if (shouldKeepHidden(frame)) {
        log(`capture redaction: frame ${frame.frameId} kept opaquely masked on settle retry`);
        continue;
      }
      try {
        const owner = await send<{ backendNodeId?: unknown }>("DOM.getFrameOwner", { frameId: frame.frameId }, parent.sessionId);
        if (typeof owner?.backendNodeId !== "number" || !(await callOnNode(parent, owner.backendNodeId, "showOwner", frame.frameId)))
          throw new Error("frame owner not found");
        frame.ownerShown = true;
        parent.hasRectGeometry = false;
      } catch (cause) {
        if (cause instanceof CaptureRedactionCommandTimeoutError && cause.sent && cause.method === "Runtime.callFunctionOn") {
          // A timed-out unmask may still execute in the page, so treat the frame as shown.
          frame.ownerShown = true;
          parent.hasRectGeometry = false;
          log(`capture redaction: frame ${frame.frameId} may be shown (owner: ${String(cause)})`);
        } else {
          log(`capture redaction: frame ${frame.frameId} stays hidden (owner: ${String(cause)})`);
        }
      }
    }
    const shownIn = (parent: FrameRecord): number => [...frames.values()].filter((frame) => frame.parentId === parent.frameId && frame.ownerShown).length;
    if (navigatedFrames.size > 0 || hidingFrame((frame) => frame.hiddenOwners - shownIn(frame)) || [...frames.values()].some((frame) => frame.couldTakeSecret))
      for (const frame of frames.values()) if (frame.early && frame.state === "verified") await maskEarly(frame);
  } catch (error) {
    await cleanup();
    throw error instanceof PreviewCaptureRedactionError ? error : refuse("mask-failed", error);
  }

  let framesPainted = false;
  const waitForPaint = async (): Promise<void> => {
    if (framesPainted) return;
    let maxPaintedMs = 0;
    await Promise.all([...frames.values()].filter((frame) => frame.state === "verified").map(async (frame) => {
      try {
        // Shorter timeout for subframes since off-screen iframes do not paint.
        const painted = await callHelper<boolean | { readonly ok?: boolean; readonly paintedTimestamp?: number }>(
          frame,
          "painted",
          frame.isTop ? PREPAINT_PAINT_SETTLE_TIMEOUT_MS : 250,
        );
        if (painted === false || (typeof painted === "object" && painted !== null && painted.ok === false)) {
          throw new Error(`paint settle timed out in frame ${frame.frameId}`);
        }
        const ts = typeof painted === "object" && painted !== null && typeof painted.paintedTimestamp === "number" && Number.isFinite(painted.paintedTimestamp)
          ? painted.paintedTimestamp
          : Date.now();
        frame.paintedTimestamp = ts;
        if (ts > maxPaintedMs) maxPaintedMs = ts;
      } catch (cause: unknown) {
        if (frame.isTop) throw cause;
        log(`capture redaction: no paint seen in frame ${frame.frameId}: ${String(cause)}`);
      }
    }));
    if (maxPaintedMs > 0) blankSinceSecs = maxPaintedMs / 1_000;
    framesPainted = true;
  };

  return {
    verify: async () => {
      phase = "verify";
      try {
        refuseForgotten();
        await verifyFrames();
        refuseChangesWhileHiding();
        await waitForPaint();
      } catch (error) {
        throw error instanceof PreviewCaptureRedactionError ? error : refuse("verification-mismatch", error);
      }
    },
    deviceScaleFactor: () => topFrameId === undefined ? undefined : frames.get(topFrameId)?.dpr,
    hasRects: () => [...frames.values()].some((frame) => frame.state === "verified" && frame.rects.length > 0),
    redactPng: (png, options) => {
      phase = "mask";
      try {
        const top = topFrameId !== undefined ? frames.get(topFrameId) : undefined;
        const rects = topViewportRects(frames, (rule, message, frame) => refuse("mask-failed", new Error(message), { rule, frame }));
        if (rects.length === 0) return png;
        const { dpr, viewportWidth: cssWidth, viewportHeight: cssHeight } = top ?? {};
        const cropRect = shownArea(top, options?.cropRect) ?? options?.cropRect;
        return redactPngBuffer(png, rects, {
          ...(cropRect ? { cropRect } : {}),
          ...(options?.cssWidth !== undefined ? { cssWidth: options.cssWidth } : cssWidth !== undefined ? { cssWidth } : {}),
          ...(options?.cssHeight !== undefined ? { cssHeight: options.cssHeight } : cssHeight !== undefined ? { cssHeight } : {}),
          ...(dpr !== undefined ? { dpr } : {}),
        });
      } catch (error) {
        throw error instanceof PreviewCaptureRedactionError ? error : refuse("mask-failed", error, { rule: "image_masking" });
      }
    },
    cleanup,
    framesKnown: () => allFramesKnown,
    blankSince: () => blankSinceSecs,
    sensitive: () =>
      hidSomething ||
      navigatedFrames.size > 0 ||
      [...frames.values()].some(
        // An iframe that stays masked may have no record here: observation detached its session (a payment frame).
        (frame) => frame.state !== "verified" || frame.hiddenOwners > 0 || (!frame.isTop && !frame.ownerShown) || isSensitiveSubframeUrl(frame.url),
      ),
  };
};
