// GOAT 2 (new): capture-time redaction of a browser tab's screenshot (lane P3-B plan 2a, Revision A1 and A2 steps
// 1-7; PART3.md P3-B quality gates: "capture-time DOM redaction consuming P3-V's single secret-classification ruleset,
// no duplicate ruleset"). Secrets are decided ONLY by @goat2/secret-redaction (isSensitiveField, redactText); this
// file and captureRedactionPage.ts only find fields and text, mask them, check the masks hold and undo everything.
//
// Everything runs over the tab's CDP control session (ControlSession.ts); without one the capture is refused.
// 1. An auto-attach lease (AutoAttachCoordinator.ts) so cross-process frames get sessions; Page.getFrameTree per session;
//    Page.createIsolatedWorld per frame (as v1 confirmPreviewPaint.ts).
// 2. In each frame's isolated world install the default-mask stylesheet (document + every shadow root found with
//    DOM.getDocument({depth: -1, pierce: true}), closed roots included via DOM.resolveNode + Runtime.callFunctionOn).
// 3. Collect fields (attributes + live value) and text, at most 256 KiB of text per capture; past it, every
//    text-bearing element is masked.
// 4. Decide here: a field is shown iff !isSensitiveField(attrs) && redactText(value) === value; a text node whose
//    redactText differs masks its parent. A frame-hosting element (DOM.getFrameOwner) is shown only after its frame
//    was masked and verified; late or unmatched frames stay hidden (fail closed).
// 5. Verify computed styles; a mask that does not hold gets an inline !important mask; still failing -> refuse.
// 6. Until cleanup, a MutationObserver and input listener per frame mask what changes.
// 7. The caller confirms paint, calls verify() again right before capturePage and once more after it (a frame
//    that navigated in between has lost its masks: the pixels are discarded), and always calls cleanup().
// Every CDP command here has a deadline (CAPTURE_REDACTION_COMMAND_TIMEOUT_MS): a cross-process frame that drops a
// command mid-redirect must not hold the tab's capture lock. A child session that misses one deadline is not asked
// again in this capture, so its frames stay masked; a miss while masking or verifying the top frame refuses the
// capture. A deadline does not cancel the command, so a frame owner whose unmask (showOwner) timed out counts as
// shown: that frame must keep verifying, and its navigation or a failed check refuses the capture.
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
import { captureRedactionGenerated } from "./captureRedactionGenerated.ts";
import type { DomNode, FrameRecord, FrameTreeNode } from "./captureRedactionFrame.ts";
import { PreviewCaptureRedactionError, type CaptureRefusalDiagnostic, type PreviewCaptureRedactionSubreason } from "./ManagerErrors.ts";
import { showFrame, textsOf, type CaptureExemption } from "./captureRedactionPolicy.ts";
import { redactPngBuffer, type RedactCssRect } from "./pngRedaction.ts";
import { mergeDriftedGeometry } from "./redactionDrift.ts";
import { isSensitiveOriginHost } from "./sensitiveOriginHosts.ts";

export { decideFrame, matchesFilledSecret };

const SENSITIVE_SUBFRAME_SUBDOMAIN_RE = /^(?:auth|login|signin|sso|oauth|accounts?|id|checkout|pay|billing|vault)\./i;

export const isSensitiveSubframeUrl = (rawUrl: string | undefined): boolean => {
  if (!rawUrl) return false;
  try {
    const parsed = new URL(rawUrl);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return false;
    const host = parsed.hostname.toLowerCase();
    if (SENSITIVE_SUBFRAME_SUBDOMAIN_RE.test(host)) return true;
    return isSensitiveOriginHost(host);
  } catch {
    return false;
  }
};

/** Text read from the page per capture, in UTF-8 bytes (plan A2 step 3). */
export const CAPTURE_TEXT_BUDGET_BYTES = 256 * 1024;
/** Deadline of one CDP command of a capture (auto-attach, frame trees, worlds, masks, verify, cleanup). */
export const CAPTURE_REDACTION_COMMAND_TIMEOUT_MS = 2_000;
/** Deadline of the reads whose cost grows with the page (the full DOM.getDocument, the helper's text collect). */
export const CAPTURE_REDACTION_DOCUMENT_TIMEOUT_MS = 8_000;
const WORLD_NAME = "goat2-capture-redaction";
const OBJECT_GROUP = "goat2-capture-redaction";

/** A CDP command of a capture missed its deadline, or went to a child session that already missed one. */
export class CaptureRedactionCommandTimeoutError extends Error {
  readonly method: string;
  readonly timeoutMs: number;
  /** False when the command was never sent (its session had missed an earlier deadline): it had no effect. */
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

/** The part of Electron.Debugger this module uses (flattened CDP sessions through sessionId). */
export interface RedactionDebuggee {
  sendCommand(method: string, params?: object, sessionId?: string): Promise<unknown>;
  on(event: "message", listener: RedactionMessageListener): unknown;
  off(event: "message", listener: RedactionMessageListener): unknown;
}
type RedactionMessageListener = (event: unknown, method: string, params: unknown, sessionId?: string) => void;

export interface CaptureRedaction {
  /** Step 5 again (also adopts shadow roots made since): throws PreviewCaptureRedactionError on a mismatch. */
  readonly verify: () => Promise<void>;
  /** True when at least one verified frame has sensitive CSS rectangles to paint onto the captured PNG. */
  readonly deviceScaleFactor: () => number | undefined;
  readonly hasRects: () => boolean;
  /** Paints opaque #808080 boxes over every verified sensitive rect on the captured PNG buffer (fail closed). */
  readonly redactPng: (
    png: Uint8Array,
    options?: { readonly cropRect?: RedactCssRect; readonly cssWidth?: number; readonly cssHeight?: number },
  ) => Uint8Array;
  /** Step 7: removes listeners and detaches the sessions it attached. Never throws. */
  readonly cleanup: () => Promise<void>;
  /**
   * True when the shared ruleset hid anything on the page (a sensitive or secret-bearing field, secret text, text past
   * the budget), a frame is a sign-in/payment host, or any frame could not be checked and shown (fail closed). A
   * hibernation poster is skipped for such a page rather than kept with masks on it.
   */
  readonly sensitive: () => boolean;
}

const randomToken = (): string => {
  const bytes = new Uint8Array(12);
  globalThis.crypto.getRandomValues(bytes);
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
};

/**
 * Debuggers a recording holds (lane P3-B plan 2b, RecordingRedaction.ts): a screenshot taken meanwhile leaves the
 * recording's DOM domain on. The returned function releases the hold.
 */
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

/** A capture of a tab nothing is hidden in: only that this still holds is checked around the pixels. */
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
  };
};

export const prepareCaptureRedaction = async (input: {
  readonly debuggee: RedactionDebuggee;
  readonly tabId: string;
  readonly webContentsId: number;
  readonly log: (line: string) => void;
  /** Test seam: the per-capture random token. */
  readonly token?: string;
  /** Secrets previously filled on this thread; fields/text echoing them stay masked. */
  readonly filledSecrets?: ReadonlyArray<string>;
  /** The person's setting and every value GOAT filled. It leaves no frame unscreened while filledSecrets holds one. */
  readonly exemption?: CaptureExemption | undefined;
  /** Non-sensitive subframes that navigated during an earlier capture attempt and must stay opaquely masked. */
  readonly documentSize?: { width: number; height: number; startsBeforeOrigin?: boolean };
  readonly keepHiddenFrameIds?: ReadonlyArray<string>;
  /** Test seam: command deadlines (defaults CAPTURE_REDACTION_COMMAND_TIMEOUT_MS / _DOCUMENT_TIMEOUT_MS). */
  readonly timeouts?: { readonly commandMs?: number; readonly documentMs?: number };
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
  /** From fixed words only: what is known about a frame, never what the page says. */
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
  /** Child sessions that missed a deadline: not asked again, their frames stay masked. */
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

  /** Held until cleanup: the cross-process iframes stay attached whatever observation or a recording does meanwhile. */
  let lease: AutoAttachLease | undefined;
  const children = (): ReadonlyArray<AttachedFrameTarget> => lease?.targets() ?? [];
  const frames = new Map<string, FrameRecord>();
  let topFrameId: string | undefined;
  /** The ruleset hid a field or text in some frame (sensitive()). */
  let hidSomething = false;
  /** Non-top frames genuinely removed from the DOM (Page.frameDetached with reason === "remove"). */
  const detachedFrames = new Set<string>();
  /** Frames that navigated during capture (never excused even if subsequently detached). */
  const navigatedFrames = new Set<string>();
  const touchedSessions = new Set<string | undefined>([undefined]);
  let cleaned = false;
  const snapshots = new Map<string | undefined, DomNode>();
  /** Shadow roots the page helper reads, as session:backendNodeId. */
  const adoptedRoots = new Set<string>();
  /** Changed texts this capture found harmless. */
  const cleared = new Set<string>();
  let domGeneration = 0;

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

  // Step 2: every shadow root of every installed frame adopts the mask (closed roots too).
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

  /** The most elements taken out of a page during one check that are looked into. */
  const MAX_TAKEN_OUT = 2_048;
  /**
   * Refuses when an element the page took out has a shadow root this capture never read. The page cannot see a closed
   * one, and the document no longer has it, but it stays with its element.
   */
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

  /** Masks what a frame changed before the decision, as if none of it could be judged. */
  const maskEarly = async (frame: FrameRecord): Promise<void> => {
    frame.early = false;
    try {
      await callHelper(frame, "maskEarly");
    } catch (cause) {
      return failFrame(frame, "mask", cause);
    }
    frame.hides = true;
    // The new masks are compared from the next check on.
    frame.hasRectGeometry = false;
  };

  /** A frame shown as it is may show anything but a value GOAT filled. */
  const changedHarmlessly = (frame: FrameRecord, result: FrameVerification | undefined): boolean =>
    !result?.changed || (frame.exemptOrigin !== undefined ? exemption?.holdsFilled(textsOf(result.changed)) === false : changesAreHarmless(result.changed, filledSecrets(), cleared));

  /** Checks a frame once more after masking its early changes, unless they are harmless. Only before the pixels are taken. */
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
    /** Frames that moved further than their masks can follow. */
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
      if (exempt && !exemption?.frame(frame.exemptOrigin))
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

  /**
   * A frame could show what another one hides, and no rule finds a password or a short code. So once text changed, every
   * frame must have been read, shown and still, and hide nothing. Checked when the iframes that can be shown are.
   */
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
        // ControlSession never enables the DOM domain (slice 1); DOM.getDocument did, in every session it ran in, and
        // the sessions may outlive this capture. A recording keeps its own on.
        if (!debuggeeHolds.has(debuggee)) await send("DOM.disable", {}, sessionId).catch(() => undefined);
      }
    } finally {
      // Whatever happened above, the lease ends here: the next capture on this tab takes its own.
      debuggee.off("message", onMessage);
      await lease?.release().catch((cause: unknown) => log(`capture redaction: auto-attach not restored: ${String(cause)}`));
    }
  };

  try {
    // Step 1: sessions for cross-process frames, then every frame of every session.
    debuggee.on("message", onMessage);
    lease = autoAttachCoordinatorFor(debuggee).acquire({ send });
    if (!lease.isEnabled()) await lease.enable();
    // Chromium reports attached targets before it answers; nested cross-process frames need their own call. All
    // sessions found so far are asked at once, so silent frames cost one deadline per nesting level, not per frame.
    const asked = new Set<string>();
    const unasked = () => children().map((child) => child.sessionId).filter((id) => !asked.has(id));
    for (let wave = unasked(); wave.length > 0; wave = unasked()) {
      for (const sessionId of wave) asked.add(sessionId);
      await Promise.all(
        wave.map((sessionId) =>
          lease?.isEnabled(sessionId)
            ? undefined
            : lease?.enable(sessionId).catch((cause: unknown) => log(`capture redaction: nested auto-attach failed: ${String(cause)}`)),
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
        });
        for (const child of node.childFrames ?? []) walk(child, node.frame.id, false);
      };
      if (!tree?.frameTree) {
        if (sessionId === undefined) throw refuse("mask-failed", new Error("no frame tree"));
        continue;
      }
      walk(tree.frameTree, undefined, true);
    }

    // Step 2: the mask in every frame's isolated world.
    const install = (frame: FrameRecord) => `(${captureRedactionPage.toString()})(${JSON.stringify(showAttribute)}, ${JSON.stringify(maskAttribute)}, ${JSON.stringify(key)}, false, ${captureRedactionChanges.toString()}, ${JSON.stringify(frame.isTop ? input.documentSize : undefined)}, ${captureRedactionGenerated.toString()})`;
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

    // Steps 3 and 4: collect, decide with the shared ruleset, apply.
    let budget = CAPTURE_TEXT_BUDGET_BYTES;
    for (const frame of frames.values()) {
      if (frame.state !== "installed") continue;
      try {
        const collected = await callHelper<CollectedFrame>(frame, "collect", budget);
        budget = Math.max(0, budget - collected.used);
        if (exemption?.frame(collected.origin) && !exemption.holdsFilled(textsOf(collected))) frame.exemptOrigin = collected.origin;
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

    // Step 5, then frame-hosting elements of verified frames are shown.
    await verifyFrames(true);
    const shouldKeepHidden = (frame: FrameRecord): boolean => {
      if (hasFilledSecrets || keepHiddenFrames.size === 0) return false;
      if (topFrameId !== undefined && navigatedFrames.has(topFrameId)) return false;
      if (isSensitiveSubframeUrl(frame.url)) return false;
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
      if (shouldKeepHidden(frame)) {
        log(`capture redaction: frame ${frame.frameId} kept opaquely masked on settle retry`);
        continue;
      }
      try {
        const owner = await send<{ backendNodeId?: unknown }>("DOM.getFrameOwner", { frameId: frame.frameId }, parent.sessionId);
        if (typeof owner?.backendNodeId !== "number" || !(await callOnNode(parent, owner.backendNodeId, "showOwner", frame.frameId)))
          throw new Error("frame owner not found");
        frame.ownerShown = true;
        // The box over the iframe is gone and its content box is tracked instead: the caller's verify() before the
        // pixels are taken starts the comparison anew.
        parent.hasRectGeometry = false;
      } catch (cause) {
        if (cause instanceof CaptureRedactionCommandTimeoutError && cause.sent && cause.method === "Runtime.callFunctionOn") {
          // The page may still run the unmask: hold this frame to the rules of a shown one.
          frame.ownerShown = true;
          parent.hasRectGeometry = false;
          log(`capture redaction: frame ${frame.frameId} may be shown (owner: ${String(cause)})`);
        } else {
          log(`capture redaction: frame ${frame.frameId} stays hidden (owner: ${String(cause)})`);
        }
      }
    }
    // The iframes that can be shown are: a frame that hides something may have it in what another one changed early.
    const shownIn = (parent: FrameRecord): number => [...frames.values()].filter((frame) => frame.parentId === parent.frameId && frame.ownerShown).length;
    if (navigatedFrames.size > 0 || hidingFrame((frame) => frame.hiddenOwners - shownIn(frame)) || [...frames.values()].some((frame) => frame.couldTakeSecret))
      for (const frame of frames.values()) if (frame.early && frame.state === "verified") await maskEarly(frame);
  } catch (error) {
    await cleanup();
    throw error instanceof PreviewCaptureRedactionError ? error : refuse("mask-failed", error);
  }

  const collectTopViewportRects = (): {
    readonly rects: RedactCssRect[];
    readonly dpr: number | undefined;
    readonly cssWidth: number | undefined;
    readonly cssHeight: number | undefined;
  } => {
    const top = topFrameId !== undefined ? frames.get(topFrameId) : undefined;
    const translated: RedactCssRect[] = [];
    for (const frame of frames.values()) {
      if (frame.state !== "verified" || frame.paintRects.length === 0) continue;
      if (frame.isTop) {
        for (const r of frame.paintRects) translated.push(r);
        continue;
      }
      if (!frame.ownerShown) continue;
      // Walk up the parent chain to translate child-frame CSS coords into top-frame viewport coords
      // and clip to each enclosing iframe content box; fail closed if any ancestor offset is missing.
      let offsetX = 0;
      let offsetY = 0;
      let scaleX = 1;
      let scaleY = 1;
      // How far the enclosing iframes moved together: every box inside grows by it on each side.
      let pad = 0;
      let clipX0 = -Infinity;
      let clipY0 = -Infinity;
      let clipX1 = Infinity;
      let clipY1 = Infinity;
      let cur: FrameRecord | undefined = frame;
      const seen = new Set<string>();
      while (cur && !cur.isTop) {
        if (seen.has(cur.frameId) || cur.parentId === undefined) {
          throw refuse("mask-failed", new Error(`cannot resolve iframe offset chain for ${frame.frameId}`), { rule: "image_masking", frame });
        }
        seen.add(cur.frameId);
        const parent = frames.get(cur.parentId);
        const ownerBox = parent?.childFrameRects[cur.frameId];
        if (!parent || !ownerBox) {
          throw refuse("mask-failed", new Error(`missing iframe offset for frame ${cur.frameId}`), { rule: "image_masking", frame });
        }
        const scale = cur.frameId in parent.childFrameScale ? parent.childFrameScale[cur.frameId] : { x: 1, y: 1 };
        // A turned, skewed or 3D iframe: where its boxes are drawn is not known.
        if (!scale) throw refuse("mask-failed", new Error(`no plain scale for frame ${cur.frameId}`), { rule: "frame_transform", frame });
        offsetX = ownerBox.x + offsetX * scale.x;
        offsetY = ownerBox.y + offsetY * scale.y;
        scaleX *= scale.x;
        scaleY *= scale.y;
        pad = pad * Math.max(scale.x, scale.y) + (parent.childFramePad[cur.frameId] ?? 0);
        clipX0 = Math.max(ownerBox.x + clipX0 * scale.x, ownerBox.x);
        clipY0 = Math.max(ownerBox.y + clipY0 * scale.y, ownerBox.y);
        clipX1 = Math.min(ownerBox.x + clipX1 * scale.x, ownerBox.x + ownerBox.width);
        clipY1 = Math.min(ownerBox.y + clipY1 * scale.y, ownerBox.y + ownerBox.height);
        cur = parent;
      }
      for (const r of frame.paintRects) {
        const x0 = Math.max(r.x * scaleX + offsetX, clipX0) - pad;
        const y0 = Math.max(r.y * scaleY + offsetY, clipY0) - pad;
        const x1 = Math.min((r.x + r.width) * scaleX + offsetX, clipX1) + pad;
        const y1 = Math.min((r.y + r.height) * scaleY + offsetY, clipY1) + pad;
        if (x1 > x0 && y1 > y0) {
          translated.push({ x: x0, y: y0, width: x1 - x0, height: y1 - y0 });
        }
      }
    }
    return {
      rects: translated,
      dpr: top?.dpr,
      cssWidth: top?.viewportWidth,
      cssHeight: top?.viewportHeight,
    };
  };

  let framesPainted = false;
  /** Waits until every frame has painted since the first check froze its page: pixels from before would not match it. */
  const waitForPaint = async (): Promise<void> => {
    if (framesPainted) return;
    await Promise.all([...frames.values()].filter((frame) => frame.state === "verified").map((frame) =>
      // An iframe that is scrolled out of sight paints nothing: it does not hold up the page for as long.
      callHelper(frame, "painted", frame.isTop ? 500 : 250).catch((cause: unknown) => {
        // The top page may still be a frame away from its paused place. A session of a cross-process frame that missed a
        // deadline is not asked again, so the check after the capture refuses that one.
        if (frame.isTop) throw cause;
        log(`capture redaction: no paint seen in frame ${frame.frameId}: ${String(cause)}`);
      })));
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
        const { rects, dpr, cssWidth, cssHeight } = collectTopViewportRects();
        if (rects.length === 0) return png;
        return redactPngBuffer(png, rects, {
          ...(options?.cropRect ? { cropRect: options.cropRect } : {}),
          ...(options?.cssWidth !== undefined ? { cssWidth: options.cssWidth } : cssWidth !== undefined ? { cssWidth } : {}),
          ...(options?.cssHeight !== undefined ? { cssHeight: options.cssHeight } : cssHeight !== undefined ? { cssHeight } : {}),
          ...(dpr !== undefined ? { dpr } : {}),
        });
      } catch (error) {
        throw error instanceof PreviewCaptureRedactionError ? error : refuse("mask-failed", error, { rule: "image_masking" });
      }
    },
    cleanup,
    sensitive: () =>
      hidSomething ||
      navigatedFrames.size > 0 ||
      [...frames.values()].some(
        // An iframe that stays masked may have no record here: observation detached its session (a payment frame).
        (frame) => frame.state !== "verified" || frame.hiddenOwners > 0 || (!frame.isTop && !frame.ownerShown) || isSensitiveSubframeUrl(frame.url),
      ),
  };
};
