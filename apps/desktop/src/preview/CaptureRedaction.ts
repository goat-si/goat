// GOAT 2 (new): capture-time redaction of a browser tab's screenshot (lane P3-B plan 2a, Revision A1 and A2 steps
// 1-7; PART3.md P3-B quality gates: "capture-time DOM redaction consuming P3-V's single secret-classification ruleset,
// no duplicate ruleset"). Secrets are decided ONLY by @goat2/secret-redaction (isSensitiveField, redactText); this
// file and captureRedactionPage.ts only find fields and text, mask them, check the masks hold and undo everything.
//
// Everything runs over the tab's CDP control session (ControlSession.ts); without one the capture is refused.
// 1. Target.setAutoAttach (flatten) so cross-process frames get sessions; Page.getFrameTree per session;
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
import { isSensitiveField, redactText } from "@goat2/secret-redaction";
import {
  captureRedactionPage,
  type CollectedFrame,
  type FrameDecision,
  type FrameVerification,
  type RedactionRect,
} from "./captureRedactionPage.ts";
import { PreviewCaptureRedactionError, type PreviewCaptureRedactionSubreason } from "./ManagerErrors.ts";
import { redactPngBuffer, type RedactCssRect } from "./pngRedaction.ts";

const SENSITIVE_SUBFRAME_HOSTS = [
  "stripe.com",
  "stripe.network",
  "paypal.com",
  "braintreegateway.com",
  "adyen.com",
  "checkout.com",
  "squareup.com",
  "cardinalcommerce.com",
  "pay.google.com",
  "appleid.apple.com",
  "pay.naver.com",
  "nid.naver.com",
  "pay.kakao.com",
  "accounts.kakao.com",
  "tosspayments.com",
  "inicis.com",
  "kcp.co.kr",
  "accounts.google.com",
  "login.microsoftonline.com",
  "login.live.com",
  "auth0.com",
  "okta.com",
  "oktapreview.com",
  "1password.com",
  "bitwarden.com",
  "lastpass.com",
  "dashlane.com",
  "keepersecurity.com",
] as const;

const SENSITIVE_SUBFRAME_SUBDOMAIN_RE = /^(?:auth|login|signin|sso|oauth|accounts?|id|checkout|pay|billing|vault)\./i;

export const isSensitiveSubframeUrl = (rawUrl: string | undefined): boolean => {
  if (!rawUrl) return false;
  try {
    const parsed = new URL(rawUrl);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return false;
    const host = parsed.hostname.toLowerCase();
    if (SENSITIVE_SUBFRAME_SUBDOMAIN_RE.test(host)) return true;
    return SENSITIVE_SUBFRAME_HOSTS.some((suffix) => host === suffix || host.endsWith(`.${suffix}`));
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

const matchesFilledSecret = (text: string, filledSecrets: ReadonlyArray<string> | undefined): boolean => {
  if (!filledSecrets || filledSecrets.length === 0 || text.length === 0) return false;
  for (const secret of filledSecrets) {
    if (secret.length === 0) continue;
    if (text === secret || (secret.length >= 4 && text.includes(secret))) return true;
  }
  return false;
};

/** Main's decision for one frame (step 4), from the shared ruleset plus any thread-filled secrets. */
export const decideFrame = (
  collected: CollectedFrame,
  options?: { readonly filledSecrets?: ReadonlyArray<string> },
): FrameDecision => ({
  show: collected.fields
    .filter(
      (field) =>
        !isSensitiveField({
          type: field.type,
          autocomplete: field.autocomplete,
          name: field.name,
          id: field.id,
          ariaLabel: field.ariaLabel ?? null,
          placeholder: field.placeholder ?? null,
          title: field.title ?? null,
          label: field.label ?? null,
        }) &&
        redactText(field.value) === field.value &&
        !matchesFilledSecret(field.value, options?.filledSecrets),
    )
    .map((field) => field.index),
  mask: collected.texts
    .filter((text) => redactText(text.text) !== text.text || matchesFilledSecret(text.text, options?.filledSecrets))
    .map((text) => text.index),
  maskAllText: collected.overflow,
});

interface FrameTreeNode {
  readonly frame: { readonly id: string; readonly parentId?: string; readonly url?: string };
  readonly childFrames?: ReadonlyArray<FrameTreeNode>;
}

interface DomNode {
  readonly backendNodeId: number;
  readonly frameId?: string;
  readonly shadowRootType?: string;
  readonly children?: ReadonlyArray<DomNode>;
  readonly shadowRoots?: ReadonlyArray<DomNode>;
  readonly contentDocument?: DomNode;
}

interface FrameRecord {
  readonly frameId: string;
  readonly parentId: string | undefined;
  readonly sessionId: string | undefined;
  readonly url: string | undefined;
  /** The top frame of the tab: a failure here refuses the capture. */
  readonly isTop: boolean;
  /** True only after showOwner succeeded for this frame's element in its parent. */
  ownerShown: boolean;
  contextId: number | undefined;
  state: "pending" | "installed" | "verified" | "failed";
  rects: ReadonlyArray<RedactionRect>;
  childFrameRects: Readonly<Record<string, RedactionRect>>;
  dpr: number | undefined;
  viewportWidth: number | undefined;
  viewportHeight: number | undefined;
  hasRectGeometry: boolean;
}

interface ChildSession {
  readonly sessionId: string;
  readonly parentSessionId: string | undefined;
  readonly targetId: string;
  readonly parentFrameId: string | undefined;
}

const randomToken = (): string => {
  const bytes = new Uint8Array(12);
  globalThis.crypto.getRandomValues(bytes);
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
};

/** Auto-attach state per debugger, so cleanup restores what the capture found (Revision A2 build P2). */
const autoAttachHeld = new WeakMap<object, boolean>();

/**
 * Debuggers a recording holds (lane P3-B plan 2b, RecordingRedaction.ts): a screenshot taken meanwhile leaves the
 * recording's auto-attach (waitForDebuggerOnStart) and its DOM domain alone. The returned function releases the hold.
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

const AUTO_ATTACH = {
  autoAttach: true,
  waitForDebuggerOnStart: false,
  flatten: true,
  filter: [{ type: "iframe", exclude: false }, { exclude: true }],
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
  /** Non-sensitive subframes that navigated during an earlier capture attempt and must stay opaquely masked. */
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
  const keepHiddenFrames = new Set(hasFilledSecrets ? [] : (input.keepHiddenFrameIds ?? []));
  const refuse = (
    reason: PreviewCaptureRedactionError["reason"],
    cause?: unknown,
    meta?: { readonly subreason?: PreviewCaptureRedactionSubreason; readonly navigatedFrameIds?: ReadonlyArray<string> },
  ) =>
    new PreviewCaptureRedactionError(
      {
        tabId,
        webContentsId,
        reason,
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

  const children = new Map<string, ChildSession>();
  const frames = new Map<string, FrameRecord>();
  let topFrameId: string | undefined;
  /** The ruleset hid a field or text in some frame (sensitive()). */
  let hidSomething = false;
  /** Non-top frames genuinely removed from the DOM (Page.frameDetached with reason === "remove"). */
  const detachedFrames = new Set<string>();
  /** Frames that navigated during capture (never excused even if subsequently detached). */
  const navigatedFrames = new Set<string>();
  const touchedSessions = new Set<string | undefined>([undefined]);
  const priorAutoAttach = (autoAttachHeld.get(debuggee) ?? false) || debuggeeHolds.has(debuggee);
  let autoAttachChanged = false;
  let cleaned = false;
  const snapshots = new Map<string | undefined, DomNode>();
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
        void send("Target.detachFromTarget", { sessionId: value.sessionId }, sessionId).catch(() => undefined);
        return;
      }
      children.set(value.sessionId, {
        sessionId: value.sessionId,
        parentSessionId: sessionId,
        targetId: value.targetInfo.targetId,
        parentFrameId: value.targetInfo.parentFrameId,
      });
    } else if (method === "Target.detachedFromTarget" && typeof value.sessionId === "string") {
      children.delete(value.sessionId);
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
    if (frame.isTop) throw refuse("mask-failed", cause);
    // A frame whose element is (or may be) shown can no longer be checked: its pixels would show unverified.
    if (frame.ownerShown)
      throw refuse("verification-mismatch", cause, { subreason: "subframe-navigated", navigatedFrameIds: [frame.frameId] });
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

  const verifyFrames = async (reuseSnapshot = false): Promise<void> => {
    await adoptShadowRoots(reuseSnapshot);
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
          });
        }
        failFrame(frame, "verify", cause);
        continue;
      }
      if (!result?.ok) {
        const error = new Error(`${result?.failures ?? "?"} mask(s) did not hold in frame ${frame.frameId}`);
        if (!frame.isTop && !frame.ownerShown) {
          failFrame(frame, "verify", error);
          continue;
        }
        throw refuse("verification-mismatch", error, { subreason: "mask-broken" });
      }
      if (result.forced > 0) log(`capture redaction: ${result.forced} inline mask(s) in frame ${frame.frameId}`);
      if (frame.hasRectGeometry && Array.isArray(result.rects)) {
        const rectEq = (a: RedactionRect, b: RedactionRect): boolean =>
          Math.abs(a.x - b.x) <= 0.5 &&
          Math.abs(a.y - b.y) <= 0.5 &&
          Math.abs(a.width - b.width) <= 0.5 &&
          Math.abs(a.height - b.height) <= 0.5;
        const nextChildRects =
          result.childFrameRects && typeof result.childFrameRects === "object"
            ? result.childFrameRects
            : frame.childFrameRects;
        const geomUnchanged =
          frame.rects.length === result.rects.length &&
          frame.rects.every((r, idx) => {
            const cur = result.rects?.[idx];
            return cur !== undefined && rectEq(r, cur);
          }) &&
          Object.keys(frame.childFrameRects).length === Object.keys(nextChildRects).length &&
          Object.entries(frame.childFrameRects).every(([k, r]) => {
            const cur = nextChildRects[k];
            return cur !== undefined && rectEq(r, cur);
          }) &&
          (typeof result.dpr !== "number" ||
            frame.dpr === undefined ||
            Math.abs(frame.dpr - result.dpr) <= 0.01) &&
          (typeof result.viewportWidth !== "number" ||
            frame.viewportWidth === undefined ||
            Math.abs(frame.viewportWidth - result.viewportWidth) <= 0.5) &&
          (typeof result.viewportHeight !== "number" ||
            frame.viewportHeight === undefined ||
            Math.abs(frame.viewportHeight - result.viewportHeight) <= 0.5);
        if (!geomUnchanged) {
          throw refuse(
            "verification-mismatch",
            new Error(`capture redaction geometry drifted during capture in frame ${frame.frameId}`),
            { subreason: "mask-broken" },
          );
        }
      }
      if (Array.isArray(result.rects)) {
        frame.rects = result.rects;
        frame.hasRectGeometry = true;
      }
      if (result.childFrameRects && typeof result.childFrameRects === "object") {
        frame.childFrameRects = result.childFrameRects;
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
      frame.state = "verified";
    }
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
      for (const sessionId of touchedSessions)
        await send("Runtime.releaseObjectGroup", { objectGroup: OBJECT_GROUP }, sessionId).catch(() => undefined);
      debuggee.off("message", onMessage);
      if (autoAttachChanged && !priorAutoAttach) {
        for (const child of [...children.values()].reverse())
          await send("Target.detachFromTarget", { sessionId: child.sessionId }, child.parentSessionId).catch(() => undefined);
        await send("Target.setAutoAttach", { autoAttach: false, waitForDebuggerOnStart: false, flatten: true }, undefined).catch(
          (cause: unknown) => log(`capture redaction: auto-attach not restored: ${String(cause)}`),
        );
      }
      // ControlSession never enables the DOM domain (slice 1); DOM.getDocument did, so turn it off again (unless a
      // recording holds it).
      if (!debuggeeHolds.has(debuggee)) await send("DOM.disable", {}, undefined).catch(() => undefined);
    } finally {
      // The next capture on this tab must own auto-attach again, whatever happened above.
      debuggee.off("message", onMessage);
      if (autoAttachChanged && !priorAutoAttach) autoAttachHeld.delete(debuggee);
    }
  };

  try {
    // Step 1: sessions for cross-process frames, then every frame of every session.
    debuggee.on("message", onMessage);
    if (!priorAutoAttach) {
      autoAttachChanged = true;
      autoAttachHeld.set(debuggee, true);
      await send("Target.setAutoAttach", AUTO_ATTACH, undefined);
      // Chromium reports attached targets before it answers; nested cross-process frames need their own call. All
      // sessions found so far are asked at once, so silent frames cost one deadline per nesting level, not per frame.
      const asked = new Set<string>();
      for (let wave = [...children.keys()]; wave.length > 0; wave = [...children.keys()].filter((id) => !asked.has(id))) {
        for (const sessionId of wave) asked.add(sessionId);
        await Promise.all(
          wave.map((sessionId) =>
            send("Target.setAutoAttach", AUTO_ATTACH, sessionId).catch((cause: unknown) =>
              log(`capture redaction: nested auto-attach failed: ${String(cause)}`),
            ),
          ),
        );
      }
    }
    const childRoots = new Map([...children.values()].map((child) => [child.targetId, child] as const));
    const sessions: Array<string | undefined> = [undefined, ...children.keys()];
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
      const sessionRoot = sessionId === undefined ? undefined : children.get(sessionId);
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
          childFrameRects: {},
          dpr: undefined,
          viewportWidth: undefined,
          viewportHeight: undefined,
          hasRectGeometry: false,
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
    const install = `(${captureRedactionPage.toString()})(${JSON.stringify(showAttribute)}, ${JSON.stringify(maskAttribute)}, ${JSON.stringify(key)})`;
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
          { expression: install, contextId: frame.contextId, returnByValue: true },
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
        const decision = decideFrame(collected, input.filledSecrets ? { filledSecrets: input.filledSecrets } : undefined);
        if (decision.show.length < collected.fields.length || decision.mask.length > 0 || decision.maskAllText) hidSomething = true;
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
      } catch (cause) {
        if (cause instanceof CaptureRedactionCommandTimeoutError && cause.sent && cause.method === "Runtime.callFunctionOn") {
          // The page may still run the unmask: hold this frame to the rules of a shown one.
          frame.ownerShown = true;
          log(`capture redaction: frame ${frame.frameId} may be shown (owner: ${String(cause)})`);
        } else {
          log(`capture redaction: frame ${frame.frameId} stays hidden (owner: ${String(cause)})`);
        }
      }
    }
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
      if (frame.state !== "verified" || frame.rects.length === 0) continue;
      if (frame.isTop) {
        for (const r of frame.rects) translated.push(r);
        continue;
      }
      if (!frame.ownerShown) continue;
      // Walk up the parent chain to translate child-frame CSS coords into top-frame viewport coords
      // and clip to each enclosing iframe content box; fail closed if any ancestor offset is missing.
      let offsetX = 0;
      let offsetY = 0;
      let clipX0 = -Infinity;
      let clipY0 = -Infinity;
      let clipX1 = Infinity;
      let clipY1 = Infinity;
      let cur: FrameRecord | undefined = frame;
      const seen = new Set<string>();
      while (cur && !cur.isTop) {
        if (seen.has(cur.frameId) || cur.parentId === undefined) {
          throw refuse("mask-failed", new Error(`cannot resolve iframe offset chain for ${frame.frameId}`));
        }
        seen.add(cur.frameId);
        const parent = frames.get(cur.parentId);
        const ownerBox = parent?.childFrameRects[cur.frameId];
        if (!parent || !ownerBox) {
          throw refuse("mask-failed", new Error(`missing iframe offset for frame ${cur.frameId}`));
        }
        offsetX += ownerBox.x;
        offsetY += ownerBox.y;
        clipX0 = Math.max(clipX0 + ownerBox.x, ownerBox.x);
        clipY0 = Math.max(clipY0 + ownerBox.y, ownerBox.y);
        clipX1 = Math.min(clipX1 + ownerBox.x, ownerBox.x + ownerBox.width);
        clipY1 = Math.min(clipY1 + ownerBox.y, ownerBox.y + ownerBox.height);
        cur = parent;
      }
      for (const r of frame.rects) {
        const x0 = Math.max(r.x + offsetX, clipX0);
        const y0 = Math.max(r.y + offsetY, clipY0);
        const x1 = Math.min(r.x + r.width + offsetX, clipX1);
        const y1 = Math.min(r.y + r.height + offsetY, clipY1);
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

  return {
    verify: async () => {
      try {
        await verifyFrames();
      } catch (error) {
        throw error instanceof PreviewCaptureRedactionError ? error : refuse("verification-mismatch", error);
      }
    },
    hasRects: () => [...frames.values()].some((frame) => frame.state === "verified" && frame.rects.length > 0),
    redactPng: (png, options) => {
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
        throw error instanceof PreviewCaptureRedactionError ? error : refuse("mask-failed", error);
      }
    },
    cleanup,
    sensitive: () =>
      hidSomething ||
      navigatedFrames.size > 0 ||
      [...frames.values()].some(
        (frame) => frame.state !== "verified" || (!frame.isTop && !frame.ownerShown) || isSensitiveSubframeUrl(frame.url),
      ),
  };
};
