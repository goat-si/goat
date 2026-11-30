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
import { isSensitiveField, redactText } from "@goat2/secret-redaction";
import {
  captureRedactionPage,
  type CollectedFrame,
  type FrameDecision,
  type FrameVerification,
} from "./captureRedactionPage.ts";
import { PreviewCaptureRedactionError } from "./ManagerErrors.ts";

/** Text read from the page per capture, in UTF-8 bytes (plan A2 step 3). */
export const CAPTURE_TEXT_BUDGET_BYTES = 256 * 1024;
const WORLD_NAME = "goat2-capture-redaction";
const OBJECT_GROUP = "goat2-capture-redaction";

/** The part of Electron.Debugger this module uses (flattened CDP sessions through sessionId). */
export interface RedactionDebuggee {
  sendCommand(method: string, params?: object, sessionId?: string): Promise<unknown>;
  on(event: "message", listener: RedactionMessageListener): unknown;
  off(event: "message", listener: RedactionMessageListener): unknown;
}
type RedactionMessageListener = (event: unknown, method: string, params: unknown, sessionId?: string) => void;

export interface CaptureRedaction {
  /** What was masked so far (fields, texts, whole frames, hidden frames). */
  readonly coverage: () => CaptureCoverage;
  /** Step 5 again (also adopts shadow roots made since): throws PreviewCaptureRedactionError on a mismatch. */
  readonly verify: () => Promise<void>;
  /** Step 7: removes sheets, attributes, inline masks and listeners, detaches the sessions it attached. Never throws. */
  readonly cleanup: () => Promise<void>;
}

/** Main's decision for one frame (step 4), from the shared ruleset only. */
export const decideFrame = (collected: CollectedFrame, maskText?: (text: string) => boolean): FrameDecision => ({
  show: collected.fields
    .filter(
      (field) =>
        !isSensitiveField({ type: field.type, autocomplete: field.autocomplete, name: field.name, id: field.id }) &&
        redactText(field.value) === field.value &&
        !(maskText?.(field.value) ?? false),
    )
    .map((field) => field.index),
  mask: collected.texts.filter((text) => redactText(text.text) !== text.text || (maskText?.(text.text) ?? false)).map((text) => text.index),
  maskAllText: collected.overflow,
});

/** What a capture masked (agent capture reports it with the artifact). */
export interface CaptureCoverage {
  readonly fieldsMasked: number;
  readonly textsMasked: number;
  /** Frames whose text was masked whole (text budget spent). */
  readonly framesMaskedWhole: number;
  /** Frames left hidden (no mask could be installed or verified there). */
  readonly framesHidden: number;
}

interface FrameTreeNode {
  readonly frame: { readonly id: string; readonly parentId?: string };
  readonly childFrames?: ReadonlyArray<FrameTreeNode>;
}

interface DomNode {
  readonly backendNodeId: number;
  readonly frameId?: string;
  readonly children?: ReadonlyArray<DomNode>;
  readonly shadowRoots?: ReadonlyArray<DomNode>;
  readonly contentDocument?: DomNode;
}

interface FrameRecord {
  readonly frameId: string;
  readonly parentId: string | undefined;
  readonly sessionId: string | undefined;
  /** The top frame of the tab: a failure here refuses the capture. */
  readonly isTop: boolean;
  contextId: number | undefined;
  state: "pending" | "installed" | "verified" | "failed";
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
  /**
   * Agent capture (automation port): called once every frame is collected and before anything is decided, with the
   * values of the page's sensitive fields; the caller teaches them to the thread's masking memory and returns the
   * extra text mask (the thread's known secrets), or null when the memory could not learn them (the capture is
   * refused). Undefined for the person's own captures.
   */
  readonly prepareMask?: (sensitiveValues: ReadonlyArray<string>) => ((text: string) => boolean) | null;
}): Promise<CaptureRedaction> => {
  const coverage = { fieldsMasked: 0, textsMasked: 0, framesMaskedWhole: 0, framesHidden: 0 };
  let ownersHidden = 0;
  const { debuggee, tabId, webContentsId, log } = input;
  const token = input.token ?? randomToken();
  const showAttribute = `data-goat2-show-${token}`;
  const maskAttribute = `data-goat2-mask-${token}`;
  const key = `goat2CaptureRedaction${token}`;
  const refuse = (reason: PreviewCaptureRedactionError["reason"], cause?: unknown) =>
    new PreviewCaptureRedactionError({ tabId, webContentsId, reason }, { cause });
  const send = <A>(method: string, params: object, sessionId: string | undefined): Promise<A> =>
    (sessionId === undefined ? debuggee.sendCommand(method, params) : debuggee.sendCommand(method, params, sessionId)) as Promise<A>;

  const children = new Map<string, ChildSession>();
  const frames = new Map<string, FrameRecord>();
  const touchedSessions = new Set<string | undefined>([undefined]);
  const priorAutoAttach = (autoAttachHeld.get(debuggee) ?? false) || debuggeeHolds.has(debuggee);
  let autoAttachChanged = false;
  let cleaned = false;

  const onMessage: RedactionMessageListener = (_event, method, params, sessionId) => {
    const value = params as {
      sessionId?: string;
      targetInfo?: { type?: string; targetId?: string; parentFrameId?: string };
    };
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
    );
    if (response?.exceptionDetails) throw new Error(`${method} threw in frame ${frame.frameId}`);
    return response?.result?.value as A;
  };

  const callOnNode = async (
    frame: FrameRecord,
    backendNodeId: number,
    method: "addRoot" | "showOwner",
  ): Promise<boolean> => {
    const resolved = await send<{ object?: { objectId?: string } }>(
      "DOM.resolveNode",
      { backendNodeId, executionContextId: frame.contextId, objectGroup: OBJECT_GROUP },
      frame.sessionId,
    );
    const objectId = resolved?.object?.objectId;
    if (typeof objectId !== "string") return false;
    const response = await send<{ result?: { value?: unknown }; exceptionDetails?: unknown }>(
      "Runtime.callFunctionOn",
      {
        objectId,
        functionDeclaration: `function (key) { return globalThis[key].${method}(this); }`,
        arguments: [{ value: key }],
        returnByValue: true,
      },
      frame.sessionId,
    );
    return !response?.exceptionDetails && response?.result?.value === true;
  };

  const failFrame = (frame: FrameRecord, step: string, cause: unknown) => {
    frame.state = "failed";
    if (frame.isTop) throw refuse("mask-failed", cause);
    log(`capture redaction: frame ${frame.frameId} stays hidden (${step}: ${String(cause)})`);
  };

  // Step 2: every shadow root of every installed frame adopts the mask (closed roots too).
  const adoptShadowRoots = async (): Promise<void> => {
    for (const sessionId of touchedSessions) {
      const sessionFrames = [...frames.values()].filter((frame) => frame.sessionId === sessionId);
      const top = sessionFrames.find((frame) => frame.parentId === undefined || !frames.has(frame.parentId) || frames.get(frame.parentId)?.sessionId !== sessionId);
      if (!top) continue;
      const roots: Array<{ readonly frameId: string; readonly backendNodeId: number }> = [];
      try {
        const document = await send<{ root?: DomNode }>("DOM.getDocument", { depth: -1, pierce: true }, sessionId);
        const walk = (node: DomNode, frameId: string) => {
          for (const root of node.shadowRoots ?? []) {
            roots.push({ frameId, backendNodeId: root.backendNodeId });
            walk(root, frameId);
          }
          for (const child of node.children ?? []) walk(child, frameId);
          if (node.contentDocument) walk(node.contentDocument, node.frameId ?? frameId);
        };
        if (document?.root) walk(document.root, top.frameId);
      } catch (cause) {
        for (const frame of sessionFrames) if (frame.state !== "failed") failFrame(frame, "DOM.getDocument", cause);
        continue;
      }
      for (const root of roots) {
        const frame = frames.get(root.frameId);
        if (!frame || frame.state === "failed" || frame.state === "pending") continue;
        try {
          if (!(await callOnNode(frame, root.backendNodeId, "addRoot"))) throw new Error("shadow root not adopted");
        } catch (cause) {
          failFrame(frame, "shadow root", cause);
        }
      }
    }
  };

  const verifyFrames = async (): Promise<void> => {
    await adoptShadowRoots();
    for (const frame of frames.values()) {
      if (frame.state !== "installed" && frame.state !== "verified") continue;
      let result: FrameVerification;
      try {
        result = await callHelper<FrameVerification>(frame, "verify");
      } catch (cause) {
        // The top frame, or a frame whose element is already shown, lost its world: it navigated, so its new
        // document carries no masks.
        if (frame.isTop || frame.state === "verified") throw refuse("verification-mismatch", cause);
        failFrame(frame, "verify", cause);
        continue;
      }
      if (!result?.ok) throw refuse("verification-mismatch", new Error(`${result?.failures ?? "?"} mask(s) did not hold in frame ${frame.frameId}`));
      if (result.forced > 0) log(`capture redaction: ${result.forced} inline mask(s) in frame ${frame.frameId}`);
      frame.state = "verified";
    }
  };

  const cleanup = async (): Promise<void> => {
    if (cleaned) return;
    cleaned = true;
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
      autoAttachHeld.delete(debuggee);
    }
    // ControlSession never enables the DOM domain (slice 1); DOM.getDocument did, so turn it off again (unless a
    // recording holds it).
    if (!debuggeeHolds.has(debuggee)) await send("DOM.disable", {}, undefined).catch(() => undefined);
  };

  try {
    // Step 1: sessions for cross-process frames, then every frame of every session.
    debuggee.on("message", onMessage);
    if (!priorAutoAttach) {
      autoAttachChanged = true;
      autoAttachHeld.set(debuggee, true);
      await send("Target.setAutoAttach", AUTO_ATTACH, undefined);
      // Chromium reports attached targets before it answers; nested cross-process frames need their own call.
      const asked = new Set<string>();
      for (let next = [...children.keys()].find((id) => !asked.has(id)); next !== undefined; next = [...children.keys()].find((id) => !asked.has(id))) {
        asked.add(next);
        await send("Target.setAutoAttach", AUTO_ATTACH, next).catch((cause: unknown) =>
          log(`capture redaction: nested auto-attach failed: ${String(cause)}`),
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
        frames.set(node.frame.id, {
          frameId: node.frame.id,
          parentId: node.frame.parentId ?? parentId ?? (isSessionRoot ? sessionRoot?.parentFrameId : undefined),
          sessionId,
          isTop: sessionId === undefined && isSessionRoot,
          contextId: undefined,
          state: "pending",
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
    // Every frame is collected first, so an agent capture can learn the page's current secrets before any decision
    // (review P1 on 09accf0); new content stays masked meanwhile (default mask).
    let budget = CAPTURE_TEXT_BUDGET_BYTES;
    const collectedFrames: Array<{ frame: FrameRecord; collected: CollectedFrame }> = [];
    for (const frame of frames.values()) {
      if (frame.state !== "installed") continue;
      try {
        const collected = await callHelper<CollectedFrame>(frame, "collect", budget);
        budget = Math.max(0, budget - collected.used);
        collectedFrames.push({ frame, collected });
      } catch (cause) {
        failFrame(frame, "collect", cause);
      }
    }
    let maskText: ((text: string) => boolean) | undefined;
    if (input.prepareMask) {
      const sensitiveValues = collectedFrames.flatMap(({ collected }) =>
        collected.fields
          .filter((field) => field.value !== "" && isSensitiveField({ type: field.type, autocomplete: field.autocomplete, name: field.name, id: field.id }))
          .map((field) => field.value),
      );
      const prepared = input.prepareMask(sensitiveValues);
      if (prepared === null) throw refuse("mask-failed", new Error("the thread's masking memory could not learn the page's secrets"));
      maskText = prepared;
    }
    for (const { frame, collected } of collectedFrames) {
      try {
        const decision = decideFrame(collected, maskText);
        coverage.fieldsMasked += collected.fields.length - decision.show.length;
        coverage.textsMasked += decision.mask.length;
        if (decision.maskAllText) coverage.framesMaskedWhole += 1;
        await callHelper(frame, "apply", decision);
      } catch (cause) {
        failFrame(frame, "collect", cause);
      }
    }

    // Step 5, then frame-hosting elements of verified frames are shown.
    await verifyFrames();
    for (const frame of frames.values()) {
      if (frame.isTop || frame.state !== "verified" || frame.parentId === undefined) continue;
      const parent = frames.get(frame.parentId);
      if (!parent || parent.state !== "verified") continue;
      try {
        const owner = await send<{ backendNodeId?: unknown }>("DOM.getFrameOwner", { frameId: frame.frameId }, parent.sessionId);
        if (typeof owner?.backendNodeId !== "number" || !(await callOnNode(parent, owner.backendNodeId, "showOwner")))
          throw new Error("frame owner not found");
      } catch (cause) {
        ownersHidden += 1;
        log(`capture redaction: frame ${frame.frameId} stays hidden (owner: ${String(cause)})`);
      }
    }
  } catch (error) {
    await cleanup();
    throw error instanceof PreviewCaptureRedactionError ? error : refuse("mask-failed", error);
  }

  return {
    // Lower bounds: masks the page added during the capture (its MutationObserver) are not counted.
    coverage: () => ({ ...coverage, framesHidden: [...frames.values()].filter((frame) => frame.state !== "verified").length + ownersHidden }),
    verify: async () => {
      try {
        await verifyFrames();
      } catch (error) {
        throw error instanceof PreviewCaptureRedactionError ? error : refuse("verification-mismatch", error);
      }
    },
    cleanup,
  };
};
