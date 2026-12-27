// GOAT 2 (new, lane P3-B plan 2b, Revision A1 and A2): the capture-time mask of slice 2a held live for the whole of a
// recording. Secrets are decided ONLY by @goat2/secret-redaction (isSensitiveField, redactText, through decideFrame and
// decideLive); this file keeps the mask on every frame the recording can show, re-checks it and reports when it cannot.
//
// Start (Recording.ts, fail closed from the first frame): prepareRecordingRedaction installs and verifies, the caller
// confirms paint, calls verify() again and only then arms the display-media handler; any failure before arming
// refuses the recording. While recording (startHold):
// (a) every frame's isolated-world helper runs a requestAnimationFrame loop that puts the mask sheet back on every
//     known root before each paint (captureRedactionPage live mode);
// (b) a MAIN-world hook (recordingMainWorld.ts) runs in every existing frame before the first verify (DOM.resolveNode
//     of the frame's document + Runtime.callFunctionOn) and in every later document (Page.addScriptToEvaluateOnNewDocument
//     without a world name): script-made shadow roots get the sheets at creation and are reported through a Runtime
//     binding, and the adoptedStyleSheets setters keep our sheets on any list the page assigns;
// (c) DOM.shadowRootPushed or a binding report makes main scan for new roots; a root found without our sheets makes
//     the frame unverified;
// (d) every 250 ms each frame's masks are verified (computed styles, inline fallback);
// (e) new documents get the isolated helper before they run (Page.addScriptToEvaluateOnNewDocument with the world
//     name), new cross-process frames attach paused (AutoAttachCoordinator.ts, waitForDebuggerOnStart) and get the scripts
//     first; Runtime.runIfWaitingForDebugger runs on every path (success, failure, 2 s timeout); a frame that could
//     not be set up keeps its owner element hidden;
// every 500 ms a clear-only decision loop asks each frame for masked fields and texts that changed and takes masks off
// only where the ruleset finds nothing; page events can only add masks. Any unverified state (a navigated top frame,
// a navigated frame whose element is shown, a failed verification, a bare shadow root, a lost control session) sets
// the tab private (onPrivate(true)) until it is verified again. cleanup() runs after stopScreencast and undoes all.
import { isSensitiveField, redactText } from "@goat2/secret-redaction";
import { AsyncLock } from "./asyncLock.ts";
import { autoAttachCoordinatorFor, type AutoAttachLease } from "./AutoAttachCoordinator.ts";
import {
  CAPTURE_REDACTION_COMMAND_TIMEOUT_MS,
  CAPTURE_REDACTION_DOCUMENT_TIMEOUT_MS,
  CAPTURE_TEXT_BUDGET_BYTES,
  decideFrame,
  holdDebuggee,
  matchesFilledSecret,
  type RedactionDebuggee,
} from "./CaptureRedaction.ts";
import { captureRedactionGenerated } from "./captureRedactionGenerated.ts";
import { mayHideFilled, showFrame, showLive, textsOf, type CaptureExemption } from "./captureRedactionPolicy.ts";
import { markSplitSecretNodes } from "./captureRedactionDecide.ts";
import type { CollectedText } from "./captureRedactionTypes.ts";
import {
  captureRedactionPage,
  type AdoptResult,
  type CollectedFrame,
  type FrameVerification,
  type LiveCandidates,
  type LiveDecision,
} from "./captureRedactionPage.ts";
import { PreviewCaptureRedactionError } from "./ManagerErrors.ts";
import type { PreviewPort } from "./previewPort.ts";
import { recordingMainWorldHook } from "./recordingMainWorld.ts";

export const RECORDING_VERIFY_INTERVAL_MS = 250;
/** The clear-only decision loop runs every second verify tick. */
export const RECORDING_DECISION_INTERVAL_MS = 500;
export const RECORDING_FRAME_SETUP_TIMEOUT_MS = 2_000;
/** Text and values offered to main per frame per decision round, in UTF-8 bytes. */
export const RECORDING_CANDIDATE_BUDGET_BYTES = 64 * 1024;
/** Full shadow-root scans run every 4th tick (1 s) besides the event-driven ones. */
const SCAN_EVERY_TICKS = 4;
/** A child frame that failed admission this often stays hidden until it navigates again. */
const MAX_FRAME_FAILURES = 3;
const WORLD_NAME = "goat2-recording-redaction";
const OBJECT_GROUP = "goat2-recording-redaction";

/** Main's clear-only decision for the live candidates of one frame, from the shared ruleset plus any filled secrets. */
export const decideLive = (
  candidates: LiveCandidates,
  options?: { readonly filledSecrets?: ReadonlyArray<string> },
): LiveDecision => ({
  show: candidates.fields
    .filter(
      (field) =>
        (field.hiddenEmpty === true && field.value === "") ||
        (field.maskedByCss !== true &&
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
          !matchesFilledSecret(field.value, options?.filledSecrets)),
    )
    .map((field) => field.index),
  unmask: candidates.texts
    .filter((text) => {
      if (text.maskedByCss === true) return false;
      if (!text.texts.every((value) => redactText(value) === value && !matchesFilledSecret(value, options?.filledSecrets))) {
        return false;
      }
      if (text.texts.length >= 2) {
        const joined = text.texts.join("");
        if (redactText(joined) !== joined || matchesFilledSecret(joined, options?.filledSecrets)) return false;
      }
      if (text.groupTexts && text.groupTexts.length >= 2) {
        const run: CollectedText[] = text.groupTexts.map((seg, idx) => ({
          index: idx,
          text: seg.text,
          ...(seg.leadingSep ? { leadingSep: seg.leadingSep } : {}),
        }));
        const masked = new Set<number>();
        markSplitSecretNodes(run, options?.filledSecrets, masked);
        for (let idx = 0; idx < text.groupTexts.length; idx += 1) {
          if (text.groupTexts[idx]?.own && masked.has(idx)) return false;
        }
      }
      return true;
    })
    .map((text) => text.index),
});

export interface RecordingRedaction {
  /** Scans for new shadow roots and verifies every frame; throws PreviewCaptureRedactionError if anything is unverified. */
  readonly verify: () => Promise<void>;
  /** Starts the 250 ms verification and 500 ms decision loops (after the stream is armed). */
  readonly startHold: () => void;
  readonly isPrivate: () => boolean;
  /** Stops the loops and undoes everything (sheets, attributes, hooks, scripts, bindings, sessions). Never throws. */
  readonly cleanup: () => Promise<void>;
}

interface FrameTreeNode {
  readonly frame: { readonly id: string; readonly parentId?: string };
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

interface SessionRecord {
  readonly sessionId: string | undefined;
  readonly parentSessionId: string | undefined;
  /** A cross-process frame's target id, which is also its frame id. */
  readonly targetId: string | undefined;
  readonly parentFrameId: string | undefined;
  readonly scripts: string[];
  state: "setting-up" | "ready" | "failed";
}

interface FrameRecord {
  readonly frameId: string;
  readonly parentId: string | undefined;
  readonly sessionId: string | undefined;
  readonly isTop: boolean;
  contextId: number | undefined;
  state: "pending" | "verified" | "failed";
  /** The element hosting this frame in its parent shows it (it carries the show attribute). */
  ownerShown: boolean;
  failures: number;
  /** window.origin of its document as last read, and whether it is shown as it is (exemption). */
  origin?: string | undefined;
  exempt?: boolean;
}

const randomToken = (): string => {
  const bytes = new Uint8Array(12);
  globalThis.crypto.getRandomValues(bytes);
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
};

export const prepareRecordingRedaction = async (input: {
  readonly debuggee: RedactionDebuggee;
  readonly tabId: string;
  readonly webContentsId: number;
  readonly log: (line: string) => void;
  readonly timers: Pick<PreviewPort, "setTimeout" | "clearTimeout">;
  /** The tab's private flag changed (onPrivate). */
  readonly onPrivate: (isPrivate: boolean) => void;
  /** False once the control session this redaction runs on is gone (DevTools, a replaced guest). */
  readonly isCurrent?: () => boolean;
  /** Secrets previously filled on this thread; fields/text echoing them stay masked in live recordings. */
  readonly filledSecrets?: ReadonlyArray<string>;
  /** Frames the person's setting leaves unscreened, asked again on every tick. */
  readonly exemption?: CaptureExemption | undefined;
  /** Live provider for filled secrets so secrets filled mid-recording are also masked immediately. */
  readonly getFilledSecrets?: () => ReadonlyArray<string>;
  /** Synchronous change notifier fired when a new filled secret is registered; holds private until re-masked. */
  readonly subscribeFilledSecrets?: (listener: () => void) => () => void;
  /** Test seam: command deadlines (defaults CAPTURE_REDACTION_COMMAND_TIMEOUT_MS / _DOCUMENT_TIMEOUT_MS). */
  readonly timeouts?: { readonly commandMs?: number; readonly documentMs?: number };
  /** Test seam: the per-recording random token. */
  readonly token?: string;
}): Promise<RecordingRedaction> => {
  const { debuggee, tabId, webContentsId, log, timers } = input;
  const token = input.token ?? randomToken();
  const showAttribute = `data-goat2-show-${token}`;
  const maskAttribute = `data-goat2-mask-${token}`;
  const key = `goat2CaptureRedaction${token}`;
  const bindingName = `goat2RecordingShadow${token}`;
  const json = JSON.stringify;
  const isolatedSource = `(${captureRedactionPage.toString()})(${json(showAttribute)}, ${json(maskAttribute)}, ${json(key)}, true, undefined, undefined, ${captureRedactionGenerated.toString()})`;
  const refuse = (reason: PreviewCaptureRedactionError["reason"], cause?: unknown) =>
    new PreviewCaptureRedactionError({ tabId, webContentsId, reason }, { cause });
  const commandTimeoutMs = input.timeouts?.commandMs ?? CAPTURE_REDACTION_COMMAND_TIMEOUT_MS;
  const documentTimeoutMs = input.timeouts?.documentMs ?? CAPTURE_REDACTION_DOCUMENT_TIMEOUT_MS;
  const currentFilledSecretsOption = (): { readonly filledSecrets: ReadonlyArray<string> } | undefined => {
    const dynamicSecrets = input.getFilledSecrets?.();
    const staticSecrets = input.filledSecrets;
    if (dynamicSecrets && dynamicSecrets.length > 0 && staticSecrets && staticSecrets.length > 0) {
      return { filledSecrets: [...staticSecrets, ...dynamicSecrets] };
    }
    if (dynamicSecrets && dynamicSecrets.length > 0) return { filledSecrets: dynamicSecrets };
    if (staticSecrets && staticSecrets.length > 0) return { filledSecrets: staticSecrets };
    return undefined;
  };
  const filledSecretsSignature = (secrets: ReadonlyArray<string> | undefined): string =>
    secrets && secrets.length > 0 ? [...new Set(secrets)].sort().join("\u0000") : "";
  let lastFilledSecretsSig = "";
  const withTimeout = <A>(work: Promise<A>, ms: number, what: string): Promise<A> => {
    let timer: unknown;
    return Promise.race([
      work,
      new Promise<never>((_resolve, reject) => {
        timer = timers.setTimeout(() => reject(new Error(`${what} timed out after ${ms} ms`)), ms);
      }),
    ]).finally(() => timers.clearTimeout(timer));
  };
  const send = <A>(
    method: string,
    params: object,
    sessionId: string | undefined,
    timeoutMs = commandTimeoutMs,
  ): Promise<A> => {
    let reply: Promise<A>;
    try {
      reply = Promise.resolve(
        sessionId === undefined ? debuggee.sendCommand(method, params) : debuggee.sendCommand(method, params, sessionId),
      ) as Promise<A>;
    } catch (cause) {
      return Promise.reject(cause);
    }
    return withTimeout(reply, timeoutMs, method);
  };

  const sessions = new Map<string | undefined, SessionRecord>();
  const frames = new Map<string, FrameRecord>();
  const reasons = new Set<string>();
  const attaching = new Set<Promise<void>>();
  const scanRequested = new Set<string | undefined>();
  const domEventsAvailable = new Set<string | undefined>();
  const setupSnapshots = new Map<string | undefined, DomNode>();
  let domGeneration = 0;
  let collectingSetupSnapshots = true;
  const work = new AsyncLock();
  let reportedPrivate = false;
  let stopped = false;
  let holding = false;
  let tickTimer: unknown;
  let tickCount = 0;
  let scanInterval = SCAN_EVERY_TICKS;
  let ticksSinceScan = 0;
  const resetScanCadence = () => { scanInterval = SCAN_EVERY_TICKS; ticksSinceScan = 0; };
  let mainSource: string | undefined;
  let resolveSources!: () => void;
  let rejectSources!: (cause: unknown) => void;
  const sourcesReady = new Promise<void>((resolve, reject) => {
    resolveSources = resolve;
    rejectSources = reject;
  });
  sourcesReady.catch(() => undefined);
  const releaseHold = holdDebuggee(debuggee);
  let lease: AutoAttachLease | undefined;

  const report = () => {
    const next = reasons.size > 0;
    if (next === reportedPrivate || stopped) return;
    reportedPrivate = next;
    try {
      input.onPrivate(next);
    } catch (cause) {
      log(`recording redaction: private listener failed: ${String(cause)}`);
    }
  };
  const mark = (reason: string) => {
    resetScanCadence();
    reasons.add(reason);
    report();
  };
  const unmark = (...names: ReadonlyArray<string>) => {
    for (const name of names) reasons.delete(name);
    report();
  };
  const unmarkFrame = (frameId: string) => unmark(`frame:${frameId}`, `verify:${frameId}`, `root:${frameId}`);
  const visible = (frame: FrameRecord) => frame.isTop || frame.ownerShown;
  const queue = (task: () => Promise<void>) => {
    if (stopped) return;
    void work
      .run(async () => {
        if (!stopped) await task();
      })
      .catch((cause: unknown) => log(`recording redaction: ${String(cause)}`));
  };

  const callHelper = async <A>(frame: FrameRecord, method: string, ...args: ReadonlyArray<unknown>): Promise<A> => {
    if (frame.contextId === undefined) throw new Error(`frame ${frame.frameId} has no isolated world`);
    const response = await send<{ result?: { value?: unknown }; exceptionDetails?: unknown }>(
      "Runtime.evaluate",
      { expression: `globalThis[${json(key)}].${method}(...${json(args)})`, contextId: frame.contextId, returnByValue: true },
      frame.sessionId,
      method === "collect" ? documentTimeoutMs : commandTimeoutMs,
    );
    if (response?.exceptionDetails) throw new Error(`${method} threw in frame ${frame.frameId}`);
    return response?.result?.value as A;
  };
  const resolveObject = async (sessionId: string | undefined, backendNodeId: number, contextId?: number) => {
    const resolved = await send<{ object?: { objectId?: string } }>(
      "DOM.resolveNode",
      contextId === undefined
        ? { backendNodeId, objectGroup: OBJECT_GROUP }
        : { backendNodeId, executionContextId: contextId, objectGroup: OBJECT_GROUP },
      sessionId,
    );
    const objectId = resolved?.object?.objectId;
    if (typeof objectId !== "string") throw new Error(`node ${backendNodeId} not resolved`);
    return objectId;
  };
  /** Calls a helper method with a node of the frame (in the frame's isolated world). */
  const callOnNode = async <A>(frame: FrameRecord, backendNodeId: number, method: string): Promise<A | undefined> => {
    const objectId = await resolveObject(frame.sessionId, backendNodeId, frame.contextId);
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
    return response?.exceptionDetails ? undefined : (response?.result?.value as A);
  };
  /** Runs a function in the MAIN world of the document node's frame (DOM.resolveNode without a context). */
  const callInMainWorld = async (sessionId: string | undefined, documentNodeId: number, body: string): Promise<boolean> => {
    const objectId = await resolveObject(sessionId, documentNodeId);
    const response = await send<{ result?: { value?: unknown }; exceptionDetails?: unknown }>(
      "Runtime.callFunctionOn",
      { objectId, functionDeclaration: `function () { return ${body}; }`, returnByValue: true },
      sessionId,
    );
    return !response?.exceptionDetails && response?.result?.value === true;
  };
  const sessionRootFrameId = (sessionId: string | undefined): string | undefined =>
    sessionId === undefined
      ? [...frames.values()].find((frame) => frame.isTop)?.frameId
      : sessions.get(sessionId)?.targetId;
  /** Every document of a session (its root frame and same-process child frames) with its frame id. */
  const sessionDocuments = async (sessionId: string | undefined, reuse = false) => {
    let root = reuse ? setupSnapshots.get(sessionId) : undefined;
    if (!root) {
      const generation = domGeneration;
      const document = await send<{ root?: DomNode }>("DOM.getDocument", { depth: -1, pierce: true }, sessionId, documentTimeoutMs);
      root = document?.root;
      if (root && collectingSetupSnapshots && generation === domGeneration && domEventsAvailable.has(sessionId)) setupSnapshots.set(sessionId, root);
    }
    const documents: Array<{ readonly frameId: string; readonly backendNodeId: number }> = [];
    const roots: Array<{ readonly frameId: string; readonly backendNodeId: number }> = [];
    const walk = (node: DomNode, frameId: string) => {
      for (const root of node.shadowRoots ?? []) {
        if (root.shadowRootType === "user-agent") continue;
        roots.push({ frameId, backendNodeId: root.backendNodeId });
        walk(root, frameId);
      }
      for (const child of node.children ?? []) walk(child, frameId);
      if (node.contentDocument) {
        const childFrameId = node.frameId ?? frameId;
        documents.push({ frameId: childFrameId, backendNodeId: node.contentDocument.backendNodeId });
        walk(node.contentDocument, childFrameId);
      }
    };
    const rootFrameId = sessionRootFrameId(sessionId);
    if (root && rootFrameId !== undefined) {
      documents.push({ frameId: rootFrameId, backendNodeId: root.backendNodeId });
      walk(root, rootFrameId);
    }
    return { documents, roots };
  };

  const failFrame = (frame: FrameRecord, step: string, cause: unknown) => {
    frame.state = "failed";
    frame.failures += 1;
    log(`recording redaction: frame ${frame.frameId} ${visible(frame) ? "unverified" : "stays hidden"} (${step}: ${String(cause)})`);
    if (visible(frame)) mark(`frame:${frame.frameId}`);
  };

  const installIsolated = async (frame: FrameRecord): Promise<void> => {
    const world = await send<{ executionContextId?: unknown }>(
      "Page.createIsolatedWorld",
      { frameId: frame.frameId, worldName: WORLD_NAME, grantUniveralAccess: false },
      frame.sessionId,
    );
    if (typeof world?.executionContextId !== "number") throw new Error("no isolated world");
    frame.contextId = world.executionContextId;
    const installed = await send<{ result?: { value?: unknown }; exceptionDetails?: unknown }>(
      "Runtime.evaluate",
      { expression: isolatedSource, contextId: frame.contextId, returnByValue: true },
      frame.sessionId,
    );
    if (installed?.exceptionDetails || installed?.result?.value !== true) throw new Error("mask not installed");
  };

  /** Adopts every shadow root of a session; "adopt" mode reports roots found without our sheets (bare). */
  const scanSession = async (sessionId: string | undefined, mode: "addRoot" | "adopt", reuse = false): Promise<void> => {
    let roots: ReadonlyArray<{ readonly frameId: string; readonly backendNodeId: number }>;
    try {
      ({ roots } = await sessionDocuments(sessionId, reuse));
    } catch (cause) {
      for (const frame of frames.values())
        if (frame.sessionId === sessionId && frame.state !== "failed") {
          if (frame.isTop && mode === "addRoot") throw refuse("mask-failed", cause);
          failFrame(frame, "DOM.getDocument", cause);
        }
      return;
    }
    for (const root of roots) {
      const frame = frames.get(root.frameId);
      if (!frame || frame.contextId === undefined || frame.state === "failed") continue;
      try {
        const result = await callOnNode<AdoptResult | boolean>(frame, root.backendNodeId, mode);
        if (result === "bare") {
          log(`recording redaction: a shadow root in frame ${frame.frameId} had no mask until now`);
          mark(`root:${frame.frameId}`);
        } else if (result !== true && result !== "kept" && result !== "added") throw new Error("shadow root not adopted");
      } catch (cause) {
        if (frame.isTop && mode === "addRoot") throw refuse("mask-failed", cause);
        failFrame(frame, "shadow root", cause);
      }
    }
  };

  const isExempt = (frame: FrameRecord): boolean => input.exemption?.frame(frame.origin) === true;
  const decide = (frame: FrameRecord, collected: CollectedFrame) => {
    frame.origin = collected.origin;
    frame.exempt = isExempt(frame);
    return frame.exempt && !input.exemption?.holdsFilled(textsOf(collected)) && !mayHideFilled(input.exemption, collected.overflow) ? showFrame(collected) : decideFrame(collected, currentFilledSecretsOption());
  };

  const reapplyFilledSecretsIfChanged = async (): Promise<void> => {
    // Never taken back: a filled value may show that nothing here knows any more.
    if (input.exemption?.forgot()) mark("filled-secrets-forgotten");
    const sig = filledSecretsSignature(currentFilledSecretsOption()?.filledSecrets);
    const secretsChanged = sig !== lastFilledSecretsSig;
    lastFilledSecretsSig = sig;
    for (const frame of [...frames.values()]) {
      if (frames.get(frame.frameId) !== frame || frame.state !== "verified") continue;
      if (!secretsChanged && frame.exempt === isExempt(frame)) continue;
      try {
        const collected = await callHelper<CollectedFrame>(frame, "collect", CAPTURE_TEXT_BUDGET_BYTES);
        await callHelper(frame, "apply", decide(frame, collected), true);
        if (!(await verifyFrame(frame))) {
          if (visible(frame)) mark(`verify:${frame.frameId}`);
        }
      } catch (cause) {
        if (frames.get(frame.frameId) === frame) failFrame(frame, "rescan", cause);
      }
    }
  };

  let filledSecretPendingSeq = 0;
  const onFilledSecretAdded = () => {
    if (stopped) return;
    const seq = (filledSecretPendingSeq += 1);
    // Synchronously mark private so no unmasked frame leaks before CDP remask completes.
    mark("filled-secret");
    queue(async () => {
      await reapplyFilledSecretsIfChanged();
      if (seq === filledSecretPendingSeq) unmark("filled-secret");
    });
  };
  let unsubscribeFilledSecrets: (() => void) | undefined;

  const clearRound = async (frame: FrameRecord): Promise<void> => {
    await reapplyFilledSecretsIfChanged();
    const candidates = await callHelper<LiveCandidates>(frame, "liveCandidates", RECORDING_CANDIDATE_BUDGET_BYTES);
    if (!candidates || (candidates.fields.length === 0 && candidates.texts.length === 0)) return;
    const shown = [...candidates.fields.map((field) => field.value), ...candidates.texts.flatMap((text) => [...text.texts, ...(text.groupTexts ?? []).map((part) => part.text)])];
    const showAll = isExempt(frame) && !input.exemption?.holdsFilled(shown);
    await callHelper(frame, "clear", showAll ? showLive(candidates) : decideLive(candidates, currentFilledSecretsOption()));
  };

  const verifyFrame = async (frame: FrameRecord): Promise<boolean> => {
    const result = await callHelper<FrameVerification>(frame, "verify");
    if (result?.forced) log(`recording redaction: ${result.forced} inline mask(s) in frame ${frame.frameId}`);
    return result?.ok === true;
  };

  const showOwner = async (frame: FrameRecord): Promise<void> => {
    if (frame.isTop || frame.ownerShown || frame.state !== "verified" || frame.parentId === undefined) return;
    const parent = frames.get(frame.parentId);
    if (!parent || parent.state !== "verified") return;
    try {
      const owner = await send<{ backendNodeId?: unknown }>("DOM.getFrameOwner", { frameId: frame.frameId }, parent.sessionId);
      if (typeof owner?.backendNodeId !== "number" || (await callOnNode(parent, owner.backendNodeId, "showOwner")) !== true)
        throw new Error("frame owner not found");
      frame.ownerShown = true;
    } catch (cause) {
      log(`recording redaction: frame ${frame.frameId} stays hidden (owner: ${String(cause)})`);
    }
  };
  const showChildOwners = async (parentId: string) => {
    for (const child of [...frames.values()]) if (child.parentId === parentId) await showOwner(child);
  };

  /** A document of a frame that came or changed during the recording: install, decide, verify, show its element. */
  const admit = async (frameId: string): Promise<void> => {
    const frame = frames.get(frameId);
    if (!frame || frame.state === "verified") return;
    // A frame whose session could not be set up (no new-document masks) keeps its element hidden.
    if (sessions.get(frame.sessionId)?.state !== "ready") return;
    try {
      await installIsolated(frame);
      await scanSession(frame.sessionId, "adopt");
      const collected = await callHelper<CollectedFrame>(frame, "collect", CAPTURE_TEXT_BUDGET_BYTES);
      await callHelper(frame, "apply", decide(frame, collected));
      await clearRound(frame);
      if (!(await verifyFrame(frame))) throw new Error("a mask did not hold");
      if (frames.get(frameId) !== frame) return;
      frame.state = "verified";
      unmarkFrame(frameId);
      await showOwner(frame);
      await showChildOwners(frameId);
    } catch (cause) {
      if (frames.get(frameId) === frame) failFrame(frame, "admit", cause);
    }
  };

  const forgetFrame = (frameId: string) => {
    for (const frame of [...frames.values()]) if (frame.parentId === frameId) forgetFrame(frame.frameId);
    frames.delete(frameId);
    unmarkFrame(frameId);
  };

  const upsertFrame = (sessionId: string | undefined, frameId: string, parentId: string | undefined) => {
    const previous = frames.get(frameId);
    const isTop = sessionId === undefined && parentId === undefined;
    const frame: FrameRecord = {
      frameId,
      parentId: parentId ?? (isTop ? undefined : sessions.get(sessionId)?.parentFrameId),
      sessionId,
      isTop,
      contextId: undefined,
      state: "pending",
      ownerShown: previous?.ownerShown ?? false,
      failures: 0,
    };
    frames.set(frameId, frame);
    return frame;
  };

  const setupSession = async (session: SessionRecord): Promise<void> => {
    await sourcesReady;
    const sessionId = session.sessionId;
    if (sessionId !== undefined) await send("Page.enable", {}, sessionId);
    await send("Runtime.addBinding", { name: bindingName }, sessionId);
    for (const [source, worldName] of [
      [isolatedSource, WORLD_NAME],
      [mainSource, undefined],
    ] as const) {
      const added = await send<{ identifier?: unknown }>(
        "Page.addScriptToEvaluateOnNewDocument",
        worldName === undefined ? { source } : { source, worldName },
        sessionId,
      );
      if (typeof added?.identifier !== "string") throw new Error("new-document script not added");
      session.scripts.push(added.identifier);
    }
    await send("DOM.enable", {}, sessionId).then(() => domEventsAvailable.add(sessionId)).catch((cause: unknown) =>
      log(`recording redaction: DOM events unavailable: ${String(cause)}`),
    );
    await lease?.enable(sessionId);
  };

  /** A cross-process frame's session: scripts first, then it may run (on every path). */
  const attachSession = (session: SessionRecord): Promise<void> => {
    const attached = (async () => {
      try {
        await withTimeout(setupSession(session), RECORDING_FRAME_SETUP_TIMEOUT_MS, "frame setup");
        if (session.state === "setting-up") session.state = "ready";
      } catch (cause) {
        session.state = "failed";
        log(`recording redaction: a cross-process frame stays hidden (setup: ${String(cause)})`);
      } finally {
        await send("Runtime.runIfWaitingForDebugger", {}, session.sessionId).catch(() => undefined);
      }
    })();
    attaching.add(attached);
    void attached.finally(() => attaching.delete(attached));
    return attached;
  };

  const onMessage = (_event: unknown, method: string, params: unknown, rawSessionId?: string) => {
    if (stopped) return;
    // Electron reports the tab's own session as "" (flattened child sessions by their id).
    const sessionId = rawSessionId === "" ? undefined : rawSessionId;
    if (method.startsWith("Page.frame") || method.startsWith("Target.") || method.startsWith("DOM.")) {
      resetScanCadence();
      domGeneration += 1;
      setupSnapshots.clear();
    }
    const value = (params ?? {}) as {
      sessionId?: string;
      targetInfo?: { type?: string; targetId?: string; parentFrameId?: string };
      waitingForDebugger?: boolean;
      frame?: { id?: string; parentId?: string };
      frameId?: string;
      reason?: string;
      name?: string;
    };
    switch (method) {
      case "Target.attachedToTarget": {
        if (typeof value.sessionId !== "string") return;
        const childSessionId = value.sessionId;
        if (value.targetInfo?.type !== "iframe" || typeof value.targetInfo.targetId !== "string") {
          void send("Runtime.runIfWaitingForDebugger", {}, childSessionId)
            .catch(() => undefined)
            .then(() => send("Target.detachFromTarget", { sessionId: childSessionId }, sessionId))
            .catch(() => undefined);
          return;
        }
        const session: SessionRecord = {
          sessionId: childSessionId,
          parentSessionId: sessionId,
          targetId: value.targetInfo.targetId,
          parentFrameId: value.targetInfo.parentFrameId,
          scripts: [],
          state: "setting-up",
        };
        sessions.set(childSessionId, session);
        void attachSession(session);
        return;
      }
      case "Target.detachedFromTarget": {
        if (typeof value.sessionId !== "string") return;
        sessions.delete(value.sessionId);
        domEventsAvailable.delete(value.sessionId);
        for (const frame of [...frames.values()]) if (frame.sessionId === value.sessionId) forgetFrame(frame.frameId);
        return;
      }
      case "Page.frameNavigated": {
        const frameId = value.frame?.id;
        if (typeof frameId !== "string") return;
        // The new document carries the new-document masks but is not verified yet.
        const frame = upsertFrame(sessionId, frameId, value.frame?.parentId);
        if (visible(frame)) mark(`frame:${frameId}`);
        queue(() => admit(frameId));
        return;
      }
      case "Page.frameDetached": {
        if (typeof value.frameId !== "string") return;
        const frame = frames.get(value.frameId);
        if (!frame) return;
        if (value.reason === "swap") {
          // The frame moves to another process: its new session reports the new document.
          frame.state = "pending";
          frame.contextId = undefined;
          if (visible(frame)) mark(`frame:${frame.frameId}`);
        } else forgetFrame(value.frameId);
        return;
      }
      case "DOM.shadowRootPushed":
      case "DOM.childNodeInserted":
      case "DOM.documentUpdated":
        scanRequested.add(sessionId);
        queue(() => scanRequestedSessions());
        return;
      case "Runtime.bindingCalled":
        if (value.name !== bindingName) return;
        scanRequested.add(sessionId);
        queue(() => scanRequestedSessions());
        return;
    }
  };

  const scanRequestedSessions = async (): Promise<void> => {
    const requested = [...scanRequested];
    scanRequested.clear();
    for (const sessionId of requested) if (sessions.get(sessionId)?.state === "ready") await scanSession(sessionId, "adopt");
    // A bare root makes its frame unverified until the next verification passes.
    for (const frame of frames.values())
      if (frame.state === "verified" && reasons.has(`root:${frame.frameId}`) && (await verifyFrame(frame)))
        unmark(`root:${frame.frameId}`);
  };

  const tick = async (): Promise<void> => {
    tickCount += 1;
    if (input.isCurrent && !input.isCurrent()) {
      // The debugger this redaction runs on is gone: nothing can be checked any more.
      mark("control");
      return;
    }
    ticksSinceScan += 1;
    if (ticksSinceScan >= scanInterval) {
      for (const sessionId of sessions.keys()) scanRequested.add(sessionId);
      ticksSinceScan = 0;
      if (reasons.size === 0 && [...sessions.keys()].every((sessionId) => domEventsAvailable.has(sessionId)))
        scanInterval = Math.min(scanInterval * 2, SCAN_EVERY_TICKS * 8);
    }
    if (scanRequested.size > 0) {
      const requested = [...scanRequested];
      scanRequested.clear();
      for (const sessionId of requested) if (sessions.get(sessionId)?.state === "ready") await scanSession(sessionId, "adopt");
    }
    await reapplyFilledSecretsIfChanged();
    const decide = tickCount % (RECORDING_DECISION_INTERVAL_MS / RECORDING_VERIFY_INTERVAL_MS) === 0;
    for (const frame of [...frames.values()]) {
      if (frames.get(frame.frameId) !== frame) continue;
      if (frame.state === "verified") {
        let ok: boolean;
        try {
          ok = await verifyFrame(frame);
        } catch (cause) {
          // Its isolated world is gone (a new document): admit the new one.
          frame.state = "pending";
          frame.contextId = undefined;
          log(`recording redaction: frame ${frame.frameId} lost its world (${String(cause)})`);
          if (visible(frame)) mark(`frame:${frame.frameId}`);
          await admit(frame.frameId);
          continue;
        }
        if (ok) unmark(`verify:${frame.frameId}`, `root:${frame.frameId}`);
        else mark(`verify:${frame.frameId}`);
        if (ok && decide) await clearRound(frame).catch((cause: unknown) => log(`recording redaction: decision round failed: ${String(cause)}`));
      } else if (frame.state === "pending" || frame.isTop || frame.failures < MAX_FRAME_FAILURES) {
        if (sessions.get(frame.sessionId)?.state === "ready") await admit(frame.frameId);
      }
    }
  };
  const scheduleTick = () => {
    if (stopped) return;
    tickTimer = timers.setTimeout(() => {
      tickTimer = undefined;
      void work
        .run(async () => {
          if (!stopped) await tick();
        })
        .catch((cause: unknown) => log(`recording redaction: tick failed: ${String(cause)}`))
        .finally(scheduleTick);
    }, RECORDING_VERIFY_INTERVAL_MS);
  };

  const verifyAll = async (): Promise<void> => {
    for (const sessionId of sessions.keys()) if (sessions.get(sessionId)?.state === "ready") await scanSession(sessionId, "adopt");
    for (const frame of frames.values()) {
      if (frame.state !== "verified") continue;
      let ok: boolean;
      try {
        ok = await verifyFrame(frame);
      } catch (cause) {
        throw refuse("verification-mismatch", cause);
      }
      if (!ok) throw refuse("verification-mismatch", new Error(`a mask did not hold in frame ${frame.frameId}`));
      unmark(`verify:${frame.frameId}`, `root:${frame.frameId}`);
    }
    if (reasons.size > 0) throw refuse("verification-mismatch", new Error(`unverified: ${[...reasons].join(", ")}`));
  };

  let cleaned: Promise<void> | undefined;
  const cleanup = (): Promise<void> => {
    cleaned ??= (async () => {
      const wasPrivate = reportedPrivate;
      stopped = true;
      if (tickTimer !== undefined) timers.clearTimeout(tickTimer);
      tickTimer = undefined;
      await Promise.allSettled([...attaching]);
      unsubscribeFilledSecrets?.();
      unsubscribeFilledSecrets = undefined;
      await work.run(async () => {
        for (const frame of frames.values()) {
          try {
            if (frame.contextId === undefined) await installIsolated(frame).catch(() => undefined);
            // A stale world (a document we did not see arrive) is looked up again by name.
            if (frame.contextId !== undefined)
              await callHelper(frame, "cleanup").catch(async () => {
                await installIsolated(frame);
                await callHelper(frame, "cleanup");
              });
          } catch (cause) {
            log(`recording redaction: cleanup failed in frame ${frame.frameId}: ${String(cause)}`);
          }
        }
        const undo = `(function () { const undo = globalThis[${json(`${key}Main`)}]; return typeof undo === "function" ? undo() : true; })()`;
        for (const [sessionId, session] of sessions) {
          if (session.state === "failed") continue;
          try {
            const { documents } = await sessionDocuments(sessionId);
            for (const document of documents)
              await callInMainWorld(sessionId, document.backendNodeId, undo).catch((cause: unknown) =>
                log(`recording redaction: main-world hook not removed in frame ${document.frameId}: ${String(cause)}`),
              );
          } catch (cause) {
            log(`recording redaction: main-world cleanup failed: ${String(cause)}`);
          }
        }
        for (const [sessionId, session] of sessions) {
          for (const identifier of session.scripts)
            await send("Page.removeScriptToEvaluateOnNewDocument", { identifier }, sessionId).catch(() => undefined);
          await send("Runtime.removeBinding", { name: bindingName }, sessionId).catch(() => undefined);
          await send("Runtime.releaseObjectGroup", { objectGroup: OBJECT_GROUP }, sessionId).catch(() => undefined);
        }
        debuggee.off("message", onMessage as never);
        // Observation may keep the frames' sessions: they stop reporting DOM events like the tab's own.
        for (const sessionId of sessions.keys())
          if (sessionId !== undefined) await send("DOM.disable", {}, sessionId).catch(() => undefined);
        await lease?.release().catch((cause: unknown) => log(`recording redaction: auto-attach not restored: ${String(cause)}`));
        releaseHold();
        await send("DOM.disable", {}, undefined).catch(() => undefined);
      });
      if (wasPrivate) {
        try {
          input.onPrivate(false);
        } catch {
          // Listener errors were logged when the flag went up.
        }
      }
    })();
    return cleaned;
  };

  if (input.exemption?.forgot()) throw refuse("mask-failed", new Error("GOAT filled more values than it can look for"));
  debuggee.on("message", onMessage as never);
  unsubscribeFilledSecrets = input.subscribeFilledSecrets?.(onFilledSecretAdded);
  const top: SessionRecord = {
    sessionId: undefined,
    parentSessionId: undefined,
    targetId: undefined,
    parentFrameId: undefined,
    scripts: [],
    state: "setting-up",
  };
  sessions.set(undefined, top);
  try {
    await work.run(async () => {
      // The top document and its same-process frames.
      const tree = await send<{ frameTree?: FrameTreeNode }>("Page.getFrameTree", {}, undefined).catch((cause: unknown) => {
        throw refuse("mask-failed", cause);
      });
      if (!tree?.frameTree) throw refuse("mask-failed", new Error("no frame tree"));
      const addTree = (sessionId: string | undefined, node: FrameTreeNode, parentId: string | undefined): FrameRecord => {
        const frame = upsertFrame(sessionId, node.frame.id, node.frame.parentId ?? parentId);
        for (const child of node.childFrames ?? []) addTree(sessionId, child, node.frame.id);
        return frame;
      };
      const topFrame = addTree(undefined, tree.frameTree, undefined);
      // The sheets' text comes from the helper itself, so the main-world hook builds the very same rules.
      try {
        await installIsolated(topFrame);
        const sheets = await callHelper<{ mask?: unknown; pending?: unknown }>(topFrame, "sheets");
        if (typeof sheets?.mask !== "string" || typeof sheets.pending !== "string") throw new Error("no sheets");
        mainSource = `(${recordingMainWorldHook.toString()})(${json(key)}, ${json(sheets.mask)}, ${json(sheets.pending)}, ${json(bindingName)})`;
        resolveSources();
      } catch (cause) {
        rejectSources(cause);
        throw refuse("mask-failed", cause);
      }
      // Scripts for later documents, then cross-process frames (existing ones attach now, not paused).
      try {
        lease = autoAttachCoordinatorFor(debuggee).acquire({ paused: true, send });
        await setupSession(top);
        top.state = "ready";
      } catch (cause) {
        throw refuse("mask-failed", cause);
      }
      // Frames observation or a screenshot attached before this recording: Chromium does not report them again.
      for (const target of lease?.targets() ?? []) {
        if (sessions.has(target.sessionId)) continue;
        const targetInfo = { type: "iframe", targetId: target.targetId, parentFrameId: target.parentFrameId };
        onMessage(undefined, "Target.attachedToTarget", { sessionId: target.sessionId, targetInfo }, target.parentSessionId);
      }
      while (attaching.size > 0) await Promise.allSettled([...attaching]);
      for (const session of sessions.values()) {
        if (session.sessionId === undefined || session.state !== "ready") continue;
        try {
          const childTree = await send<{ frameTree?: FrameTreeNode }>("Page.getFrameTree", {}, session.sessionId);
          if (childTree?.frameTree) addTree(session.sessionId, childTree.frameTree, undefined);
        } catch (cause) {
          log(`recording redaction: a cross-process frame stays hidden (Page.getFrameTree: ${String(cause)})`);
        }
      }
      // Revision A2: the main-world hook in every existing frame before the first verification.
      const hook = `(${mainSource})`;
      for (const [sessionId, session] of sessions) {
        if (session.state !== "ready") continue;
        let documents: ReadonlyArray<{ readonly frameId: string; readonly backendNodeId: number }> = [];
        try {
          ({ documents } = await sessionDocuments(sessionId));
        } catch (cause) {
          if (sessionId === undefined) throw refuse("mask-failed", cause);
        }
        for (const document of documents) {
          const frame = frames.get(document.frameId);
          if (!frame) continue;
          let hooked = false;
          try {
            hooked = await callInMainWorld(sessionId, document.backendNodeId, hook);
          } catch (cause) {
            log(`recording redaction: main-world hook failed in frame ${frame.frameId}: ${String(cause)}`);
          }
          if (!hooked) {
            if (frame.isTop) throw refuse("mask-failed", new Error("main-world hook not installed"));
            failFrame(frame, "main-world hook", new Error("not installed"));
          }
        }
      }
      for (const frame of frames.values()) {
        if (frame.state === "failed" || frame.contextId !== undefined) continue;
        try {
          await installIsolated(frame);
        } catch (cause) {
          failFrame(frame, "install", cause);
        }
      }
      for (const [sessionId, session] of sessions) if (session.state === "ready") await scanSession(sessionId, "addRoot", true);
      collectingSetupSnapshots = false;
      setupSnapshots.clear();
      lastFilledSecretsSig = filledSecretsSignature(currentFilledSecretsOption()?.filledSecrets);
      for (const frame of frames.values()) {
        if (frame.state === "failed") continue;
        try {
          const collected = await callHelper<CollectedFrame>(frame, "collect", CAPTURE_TEXT_BUDGET_BYTES);
          await callHelper(frame, "apply", decide(frame, collected));
          if (!(await verifyFrame(frame))) throw new Error("a mask did not hold");
          frame.state = "verified";
        } catch (cause) {
          if (frame.isTop) throw refuse(frame.contextId === undefined ? "mask-failed" : "verification-mismatch", cause);
          failFrame(frame, "collect", cause);
        }
      }
      for (const frame of frames.values()) await showOwner(frame);
    });
    await verifyAll();
  } catch (error) {
    await cleanup();
    throw error instanceof PreviewCaptureRedactionError ? error : refuse("mask-failed", error);
  }

  return {
    verify: () =>
      work.run(async () => {
        try {
          await verifyAll();
        } catch (error) {
          throw error instanceof PreviewCaptureRedactionError ? error : refuse("verification-mismatch", error);
        }
      }),
    startHold: () => {
      if (holding || stopped) return;
      holding = true;
      scheduleTick();
    },
    isPrivate: () => reportedPrivate,
    cleanup,
  };
};
