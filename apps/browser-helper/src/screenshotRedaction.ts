// Capture-time DOM screenshot redaction for @goat2/browser-helper.
// Adapted from apps/desktop/src/preview/CaptureRedaction.ts (lane P3-B) and consumes the shared
// @goat2/secret-redaction ruleset plus observation.ts field hints so every password, OTP, payment,
// credential, CSS-masked field, and secret text token is masked before pixels leave Chromium.
import * as NodeCrypto from "node:crypto";
import {
  isSensitiveField as isSharedSensitiveField,
  redactText as redactSharedText,
} from "@goat2/secret-redaction";
import type { BrowserContext, CDPSession, Page } from "playwright-core";
import {
  containsLuhnCardNumber,
  isSensitiveField as isObservationSensitiveField,
  redactText as redactObservedText,
} from "./observation.ts";
import {
  SCREENSHOT_REDACTION_PAGE_SCRIPT,
  type CollectedFrame,
  type FrameDecision,
  type FrameVerification,
  type RedactionRect,
} from "./screenshotRedactionPage.ts";
import { redactPngBuffer, type RedactCssRect } from "./pngRedaction.ts";

export const CAPTURE_TEXT_BUDGET_BYTES = 256 * 1024;
/** Bounded settle wait before one automatic retry when a third-party subframe navigates mid-capture (BR-N1). */
export const SUBFRAME_SETTLE_RETRY_DELAY_MS = 250;
const WORLD_NAME = "goat2-capture-redaction";
const OBJECT_GROUP = "goat2-capture-redaction";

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

export function isSensitiveSubframeUrl(rawUrl: string | undefined): boolean {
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
}

export type ScreenshotRedactionSubreason =
  | "subframe-navigated"
  | "top-frame-navigated"
  | "mask-broken";

export class ScreenshotRedactionError extends Error {
  readonly reason: "mask-failed" | "verification-mismatch";
  readonly subreason: ScreenshotRedactionSubreason | undefined;
  readonly navigatedFrameIds: ReadonlyArray<string> | undefined;

  constructor(
    reason: "mask-failed" | "verification-mismatch",
    message: string,
    options?: {
      readonly cause?: unknown;
      readonly subreason?: ScreenshotRedactionSubreason;
      readonly navigatedFrameIds?: ReadonlyArray<string>;
    },
  ) {
    super(message, options?.cause === undefined ? undefined : { cause: options.cause });
    this.name = "ScreenshotRedactionError";
    this.reason = reason;
    this.subreason = options?.subreason;
    this.navigatedFrameIds = options?.navigatedFrameIds;
  }
}

export function isTransientNavigationRedactionError(err: unknown): boolean {
  return (
    err instanceof ScreenshotRedactionError &&
    (err.subreason === "top-frame-navigated" || err.subreason === "subframe-navigated")
  );
}

/** Sleeps up to `ms` milliseconds, returning `false` immediately if `signal` aborts. */
export function sleepWithAbort(ms: number, signal?: AbortSignal): Promise<boolean> {
  if (signal?.aborted) return Promise.resolve(false);
  const delay = Math.max(0, ms);
  return new Promise<boolean>((resolve) => {
    let settled = false;
    const onAbort = (): void => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve(false);
    };
    const timer = setTimeout(() => {
      if (settled) return;
      settled = true;
      signal?.removeEventListener("abort", onAbort);
      resolve(true);
    }, delay);
    signal?.addEventListener("abort", onAbort, { once: true });
  });
}

export async function runWithSubframeSettleRetry<T>(
  attempt: (keepHiddenFrameIds?: ReadonlyArray<string>) => Promise<T>,
  options?: {
    readonly timeoutMs?: number;
    readonly settleDelayMs?: number;
    readonly allowRetry?: boolean;
    readonly signal?: AbortSignal;
  },
): Promise<T> {
  if (options?.signal?.aborted) {
    throw new Error("screenshot_aborted");
  }
  try {
    return await attempt();
  } catch (err) {
    if (options?.signal?.aborted) {
      throw new Error("screenshot_aborted");
    }
    const delayMs = options?.settleDelayMs ?? SUBFRAME_SETTLE_RETRY_DELAY_MS;
    if (
      options?.allowRetry === false ||
      !(err instanceof ScreenshotRedactionError) ||
      err.subreason !== "subframe-navigated" ||
      (options?.timeoutMs !== undefined && options.timeoutMs <= delayMs + 50)
    ) {
      throw err;
    }
    const completed = await sleepWithAbort(delayMs, options?.signal);
    if (!completed) {
      throw new Error("screenshot_aborted");
    }
    return await attempt(err.navigatedFrameIds);
  }
}

export interface ScreenshotRedactionHandle {
  verify(options?: { readonly postCapture?: boolean }): Promise<void>;
  redactPng(
    png: Uint8Array,
    options?: { readonly cropRect?: RedactCssRect; readonly cssWidth?: number; readonly cssHeight?: number },
  ): Uint8Array;
  cleanup(): Promise<void>;
}

function matchesFilledSecret(text: string, filledSecrets: ReadonlyArray<string> | undefined): boolean {
  if (!filledSecrets || filledSecrets.length === 0 || text.length === 0) return false;
  for (const secret of filledSecrets) {
    if (secret.length === 0) continue;
    if (text === secret || (secret.length >= 4 && text.includes(secret))) return true;
  }
  return false;
}

/** Pure decision function combining @goat2/secret-redaction and observation.ts field classification. */
export function decideScreenshotFrame(
  collected: CollectedFrame,
  options?: { readonly filledSecrets?: ReadonlyArray<string> },
): FrameDecision {
  const show: number[] = [];
  for (const field of collected.fields) {
    const sharedSensitive = isSharedSensitiveField({
      type: field.type,
      autocomplete: field.autocomplete,
      name: field.name,
      id: field.id,
    });
    const observedSensitive = isObservationSensitiveField({
      ...(field.type !== null ? { type: field.type } : {}),
      ...(field.autocomplete !== null ? { autocomplete: field.autocomplete } : {}),
      ...(field.name !== null ? { name: field.name } : {}),
      ...(field.id !== null ? { id: field.id } : {}),
      ...(field.ariaLabel !== null ? { ariaLabel: field.ariaLabel } : {}),
      ...(field.placeholder !== null ? { placeholder: field.placeholder } : {}),
      ...(field.title !== undefined && field.title !== null ? { title: field.title } : {}),
      ...(field.labelTexts && field.labelTexts.length > 0 ? { labelTexts: field.labelTexts } : {}),
      value: field.value,
      maskedByCss: field.maskedByCss,
    });
    const valueContainsSecret =
      redactSharedText(field.value) !== field.value ||
      redactObservedText(field.value) !== field.value ||
      containsLuhnCardNumber(field.value) ||
      matchesFilledSecret(field.value, options?.filledSecrets);
    if (!sharedSensitive && !observedSensitive && !valueContainsSecret) {
      show.push(field.index);
    }
  }
  const mask: number[] = [];
  for (const text of collected.texts) {
    if (
      redactSharedText(text.text) !== text.text ||
      redactObservedText(text.text) !== text.text ||
      containsLuhnCardNumber(text.text) ||
      matchesFilledSecret(text.text, options?.filledSecrets)
    ) {
      mask.push(text.index);
    }
  }
  return {
    show,
    mask,
    maskAllText: collected.overflow,
  };
}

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

interface SessionSlot {
  readonly id: string;
  readonly session: CDPSession;
  readonly owned: boolean;
  scriptFrozen: boolean;
}

interface FrameRecord {
  readonly frameId: string;
  readonly parentId: string | undefined;
  readonly sessionSlot: SessionSlot;
  readonly url: string | undefined;
  readonly isTop: boolean;
  revealed: boolean;
  contextId: number | undefined;
  state: "pending" | "installed" | "verified" | "failed";
  rects: ReadonlyArray<RedactionRect>;
  childFrameRects: Readonly<Record<string, RedactionRect>>;
  dpr: number | undefined;
  viewportWidth: number | undefined;
  viewportHeight: number | undefined;
}

function randomToken(): string {
  return NodeCrypto.randomBytes(12).toString("hex");
}

function sendCdp<A>(session: CDPSession, method: string, params?: Record<string, unknown>): Promise<A> {
  // Playwright's typed CDPSession.send accepts string method names at runtime.
  const send = session.send.bind(session) as (m: string, p?: Record<string, unknown>) => Promise<unknown>;
  return send(method, params) as Promise<A>;
}

/**
 * Prepares capture-time redaction across the page's main frame, same-process child frames,
 * out-of-process iframes (each via its own CDP session), and open/closed shadow roots.
 * Fails closed: any top-frame failure or verification mismatch throws ScreenshotRedactionError.
 */
export async function prepareScreenshotRedaction(input: {
  readonly page: Page;
  readonly context: BrowserContext;
  readonly mainSession: CDPSession;
  readonly token?: string;
  readonly filledSecrets?: ReadonlyArray<string>;
  readonly keepHiddenFrameIds?: ReadonlyArray<string>;
  /** When true (JPEG live frames), uses a closed-ShadowRoot overlay on document.documentElement. */
  readonly liveOverlay?: boolean;
}): Promise<ScreenshotRedactionHandle> {
  const { page, context, mainSession } = input;
  const token = input.token ?? randomToken();
  const showAttribute = `data-goat2-show-${token}`;
  const maskAttribute = `data-goat2-mask-${token}`;
  const key = `goat2CaptureRedaction${token}`;
  const hasFilledSecrets = Boolean(input.filledSecrets && input.filledSecrets.length > 0);
  const keepHiddenFrames = new Set(hasFilledSecrets ? [] : (input.keepHiddenFrameIds ?? []));

  const mainSlot: SessionSlot = { id: "main", session: mainSession, owned: false, scriptFrozen: false };
  const sessions: SessionSlot[] = [mainSlot];
  const frames = new Map<string, FrameRecord>();
  let topFrameId: string | undefined;
  const detachedFrames = new Set<string>();
  const navigatedFrames = new Set<string>();
  const frameListeners: Array<{
    readonly session: CDPSession;
    readonly event: string;
    readonly listener: (params: unknown) => void;
  }> = [];
  let cleaned = false;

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

  const trackFrameLifecycle = async (session: CDPSession): Promise<void> => {
    const emitter = session as unknown as {
      on?: (event: string, listener: (params: unknown) => void) => void;
    };
    if (typeof emitter.on !== "function") return;
    const onDetached = (raw: unknown): void => {
      const value = raw as { frameId?: string; reason?: string } | undefined;
      if (typeof value?.frameId === "string" && value.reason === "remove") {
        detachedFrames.add(value.frameId);
      }
    };
    const onAttached = (raw: unknown): void => {
      const value = raw as { frameId?: string } | undefined;
      if (typeof value?.frameId === "string") {
        detachedFrames.delete(value.frameId);
      }
    };
    const onNavigated = (raw: unknown): void => {
      const value = raw as { frame?: { id?: string } } | undefined;
      if (typeof value?.frame?.id === "string") {
        navigatedFrames.add(value.frame.id);
      }
    };
    emitter.on("Page.frameDetached", onDetached);
    emitter.on("Page.frameAttached", onAttached);
    emitter.on("Page.frameNavigated", onNavigated);
    frameListeners.push(
      { session, event: "Page.frameDetached", listener: onDetached },
      { session, event: "Page.frameAttached", listener: onAttached },
      { session, event: "Page.frameNavigated", listener: onNavigated },
    );
    await sendCdp(session, "Page.enable", {}).catch(() => undefined);
  };

  const callHelper = async <A>(frame: FrameRecord, method: string, ...args: ReadonlyArray<unknown>): Promise<A> => {
    if (frame.contextId === undefined) {
      throw new Error(`frame ${frame.frameId} has no isolated world`);
    }
    const response = await sendCdp<{ result?: { value?: unknown }; exceptionDetails?: unknown }>(
      frame.sessionSlot.session,
      "Runtime.evaluate",
      {
        expression: `globalThis[${JSON.stringify(key)}].${method}(...${JSON.stringify(args)})`,
        contextId: frame.contextId,
        returnByValue: true,
      },
    );
    if (response?.exceptionDetails) {
      throw new Error(`${method} threw in frame ${frame.frameId}`);
    }
    return response?.result?.value as A;
  };

  const callOnNode = async (
    frame: FrameRecord,
    backendNodeId: number,
    method: "addRoot" | "showOwner",
    trackFrameId?: string,
  ): Promise<unknown> => {
    const resolved = await sendCdp<{ object?: { objectId?: string } }>(
      frame.sessionSlot.session,
      "DOM.resolveNode",
      {
        backendNodeId,
        executionContextId: frame.contextId,
        objectGroup: OBJECT_GROUP,
      },
    );
    const objectId = resolved?.object?.objectId;
    if (typeof objectId !== "string") return false;
    const functionDeclaration =
      method === "showOwner" && trackFrameId !== undefined
        ? `function (k, fid) { if (fid && globalThis[k].trackOwner) globalThis[k].trackOwner(this, fid); return globalThis[k].showOwner(this); }`
        : `function (k) { return globalThis[k].${method}(this); }`;
    const callArgs =
      method === "showOwner" && trackFrameId !== undefined
        ? [{ value: key }, { value: trackFrameId }]
        : [{ value: key }];
    const response = await sendCdp<{ result?: { value?: unknown }; exceptionDetails?: unknown }>(
      frame.sessionSlot.session,
      "Runtime.callFunctionOn",
      {
        objectId,
        functionDeclaration,
        arguments: callArgs,
        returnByValue: true,
      },
    );
    if (response?.exceptionDetails) return false;
    return response?.result?.value;
  };

  const failFrame = (frame: FrameRecord, step: string, cause: unknown): void => {
    frame.state = "failed";
    if (!frame.isTop && isFrameDetached(frame) && !(frame.revealed && isFrameNavigated(frame))) {
      return;
    }
    if (frame.isTop || frame.revealed) {
      throw new ScreenshotRedactionError(
        frame.revealed && !frame.isTop ? "verification-mismatch" : "mask-failed",
        `${frame.isTop ? "top-frame" : `revealed frame ${frame.frameId}`} redaction failed during ${step}`,
        { cause },
      );
    }
  };

  const collectShadowRoots = (
    rootNode: DomNode,
    topFrameId: string,
  ): Array<{ readonly frameId: string; readonly backendNodeId: number }> => {
    const found: Array<{ readonly frameId: string; readonly backendNodeId: number }> = [];
    const walk = (node: DomNode, frameId: string): void => {
      for (const sr of node.shadowRoots ?? []) {
        if (sr.shadowRootType === "user-agent") continue;
        found.push({ frameId, backendNodeId: sr.backendNodeId });
        walk(sr, frameId);
      }
      for (const child of node.children ?? []) {
        walk(child, frameId);
      }
      if (node.contentDocument && typeof node.frameId === "string" && frames.has(node.frameId)) {
        walk(node.contentDocument, node.frameId);
      }
    };
    walk(rootNode, topFrameId);
    return found;
  };

  const adoptShadowRoots = async (): Promise<number> => {
    let newRoots = 0;
    for (const slot of sessions) {
      const sessionFrames = [...frames.values()].filter((f) => f.sessionSlot.id === slot.id);
      const top = sessionFrames.find(
        (f) => f.parentId === undefined || !frames.has(f.parentId) || frames.get(f.parentId)?.sessionSlot.id !== slot.id,
      );
      if (!top) continue;
      let roots: Array<{ readonly frameId: string; readonly backendNodeId: number }> = [];
      try {
        const doc = await sendCdp<{ root?: DomNode }>(slot.session, "DOM.getDocument", { depth: -1, pierce: true });
        if (doc?.root) roots = collectShadowRoots(doc.root, top.frameId);
      } catch (cause) {
        for (const frame of sessionFrames) {
          if (frame.state !== "failed") failFrame(frame, "DOM.getDocument", cause);
        }
        continue;
      }
      const seenKeys = new Set(roots.map((r) => `${r.frameId}:${r.backendNodeId}`));
      let refreshedRootIds: Set<number> | undefined;
      const isRootStillPresent = async (backendNodeId: number): Promise<boolean> => {
        if (refreshedRootIds === undefined) {
          const doc = await sendCdp<{ root?: DomNode }>(slot.session, "DOM.getDocument", { depth: -1, pierce: true });
          const refreshed = doc?.root ? collectShadowRoots(doc.root, top.frameId) : [];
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
          const adopted = await callOnNode(frame, root.backendNodeId, "addRoot");
          if (adopted === "added") {
            newRoots += 1;
          } else if (adopted !== "kept") {
            throw new Error("shadow root not adopted");
          }
        } catch (cause) {
          try {
            if (!(await isRootStillPresent(root.backendNodeId))) {
              continue;
            }
          } catch {
            // Re-check failed: fall through and fail closed.
          }
          failFrame(frame, "shadow-root", cause);
        }
      }
    }
    return newRoots;
  };

  const verifyFrames = async (postCapture: boolean): Promise<void> => {
    const newRoots = await adoptShadowRoots();
    if (postCapture && newRoots > 0) {
      throw new ScreenshotRedactionError(
        "verification-mismatch",
        `${newRoots} new shadow root(s) appeared during screenshot capture`,
        { subreason: "mask-broken" },
      );
    }
    if (topFrameId !== undefined && navigatedFrames.has(topFrameId)) {
      throw new ScreenshotRedactionError(
        "verification-mismatch",
        `top frame ${topFrameId} navigated during screenshot capture`,
        { subreason: "top-frame-navigated", navigatedFrameIds: [topFrameId] },
      );
    }
    const navigatedRevealedIds = [...frames.values()]
      .filter((frame) => !frame.isTop && frame.revealed && isFrameNavigated(frame))
      .map((frame) => frame.frameId);
    if (navigatedRevealedIds.length > 0) {
      throw new ScreenshotRedactionError(
        "verification-mismatch",
        `revealed frame ${navigatedRevealedIds[0]} navigated during screenshot capture`,
        { subreason: "subframe-navigated", navigatedFrameIds: navigatedRevealedIds },
      );
    }
    for (const frame of frames.values()) {
      if (!frame.isTop && !frame.revealed && isFrameNavigated(frame)) {
        frame.state = "failed";
        continue;
      }
      if (!frame.isTop && isFrameDetached(frame)) {
        frame.state = "failed";
        continue;
      }
      if (frame.state !== "installed" && frame.state !== "verified") {
        if (frame.isTop || frame.revealed) {
          throw new ScreenshotRedactionError(
            "verification-mismatch",
            `revealed frame ${frame.frameId} was not verified (state=${frame.state})`,
            { subreason: "mask-broken" },
          );
        }
        continue;
      }
      let result: FrameVerification;
      try {
        result = await callHelper<FrameVerification>(frame, "verify");
      } catch (cause) {
        if (frame.isTop && navigatedFrames.has(frame.frameId)) {
          throw new ScreenshotRedactionError(
            "verification-mismatch",
            `top frame ${frame.frameId} navigated during screenshot capture`,
            { cause, subreason: "top-frame-navigated", navigatedFrameIds: [frame.frameId] },
          );
        }
        if (!frame.isTop && frame.revealed && isFrameNavigated(frame)) {
          throw new ScreenshotRedactionError(
            "verification-mismatch",
            `revealed frame ${frame.frameId} navigated during screenshot capture`,
            { cause, subreason: "subframe-navigated", navigatedFrameIds: [frame.frameId] },
          );
        }
        if (!frame.isTop && isFrameDetached(frame)) {
          frame.state = "failed";
          continue;
        }
        if (frame.isTop || frame.revealed) {
          throw new ScreenshotRedactionError("verification-mismatch", `frame ${frame.frameId} lost redaction world`, {
            cause,
            subreason: frame.isTop ? "mask-broken" : "subframe-navigated",
            ...(frame.isTop ? {} : { navigatedFrameIds: [frame.frameId] }),
          });
        }
        failFrame(frame, "verify", cause);
        continue;
      }
      if (!result?.ok) {
        const err = new ScreenshotRedactionError(
          "verification-mismatch",
          `${result?.failures ?? "?"} mask(s) did not hold in frame ${frame.frameId}`,
          { subreason: "mask-broken" },
        );
        if (!frame.isTop && !frame.revealed) {
          failFrame(frame, "verify", err);
          continue;
        }
        throw err;
      }
      if (postCapture && (result.forced > 0 || result.unshown > 0 || result.mutations > 0)) {
        const err = new ScreenshotRedactionError(
          "verification-mismatch",
          `DOM mutated during screenshot capture in frame ${frame.frameId} (forced=${result.forced}, unshown=${result.unshown}, mutations=${result.mutations})`,
          { subreason: "mask-broken" },
        );
        if (!frame.isTop && !frame.revealed) {
          failFrame(frame, "verify", err);
          continue;
        }
        throw err;
      }
      if (Array.isArray(result.rects)) {
        frame.rects = result.rects;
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
    for (const entry of frameListeners) {
      const emitter = entry.session as unknown as {
        off?: (event: string, listener: (params: unknown) => void) => void;
        removeListener?: (event: string, listener: (params: unknown) => void) => void;
      };
      if (typeof emitter.off === "function") {
        emitter.off(entry.event, entry.listener);
      } else if (typeof emitter.removeListener === "function") {
        emitter.removeListener(entry.event, entry.listener);
      }
    }
    frameListeners.length = 0;
    for (const frame of frames.values()) {
      if (frame.contextId === undefined) continue;
      await callHelper(frame, "cleanup").catch(() => undefined);
    }
    for (const slot of sessions) {
      if (slot.scriptFrozen) {
        await sendCdp(slot.session, "Emulation.setScriptExecutionDisabled", { value: false }).catch(() => undefined);
        slot.scriptFrozen = false;
      }
      await sendCdp(slot.session, "Runtime.releaseObjectGroup", { objectGroup: OBJECT_GROUP }).catch(() => undefined);
      await sendCdp(slot.session, "DOM.disable", {}).catch(() => undefined);
      if (slot.owned) {
        await slot.session.detach().catch(() => undefined);
      }
    }
  };

  try {
    // Step 1: Collect main frame tree and attach sessions for any out-of-process iframes.
    await trackFrameLifecycle(mainSession);
    const mainTree = await sendCdp<{ frameTree?: FrameTreeNode }>(mainSession, "Page.getFrameTree", {});
    if (!mainTree?.frameTree) {
      throw new ScreenshotRedactionError("mask-failed", "no frame tree returned for main page");
    }

    const walkTree = (node: FrameTreeNode, parentId: string | undefined, slot: SessionSlot, isTop: boolean): void => {
      if (isTop) topFrameId = node.frame.id;
      frames.set(node.frame.id, {
        frameId: node.frame.id,
        parentId: node.frame.parentId ?? parentId,
        sessionSlot: slot,
        url: node.frame.url,
        isTop,
        revealed: isTop,
        contextId: undefined,
        state: "pending",
        rects: [],
        childFrameRects: {},
        dpr: undefined,
        viewportWidth: undefined,
        viewportHeight: undefined,
      });
      for (const child of node.childFrames ?? []) {
        walkTree(child, node.frame.id, slot, false);
      }
    };
    walkTree(mainTree.frameTree, undefined, mainSlot, true);

    // Attach to any out-of-process frames discovered by Playwright. Track session root frameIds so
    // an OOPIF (which also appears in mainTree.frameTree) gets reassigned to its own CDP session,
    // while same-process frames sharing an already-attached session root are skipped.
    const sessionRootIds = new Set<string>([mainTree.frameTree.frame.id]);
    const allPlaywrightFrames = page.frames();
    for (let i = 0; i < allPlaywrightFrames.length; i += 1) {
      const pwFrame = allPlaywrightFrames[i];
      if (!pwFrame || pwFrame === page.mainFrame()) continue;
      const childSession = await context.newCDPSession(pwFrame).catch(() => null);
      if (!childSession) continue;
      const slot: SessionSlot = { id: `oop-${i}`, session: childSession, owned: true, scriptFrozen: false };
      const tree = await sendCdp<{ frameTree?: FrameTreeNode }>(childSession, "Page.getFrameTree", {}).catch(() => null);
      if (!tree?.frameTree) {
        await childSession.detach().catch(() => undefined);
        continue;
      }
      const rootId = tree.frameTree.frame.id;
      if (sessionRootIds.has(rootId)) {
        await childSession.detach().catch(() => undefined);
        continue;
      }
      const existing = frames.get(rootId);
      sessionRootIds.add(rootId);
      sessions.push(slot);
      await trackFrameLifecycle(childSession);
      walkTree(tree.frameTree, existing?.parentId, slot, false);
    }

    // Step 1b: Freeze main-world script execution across every session (main + OOPIFs) so no page
    // JS, timer, rAF, or CSSOM mutation can tamper with masking stylesheets or DOM attributes
    // during the capture window. Restored unconditionally in cleanup().
    for (const slot of sessions) {
      try {
        await sendCdp(slot.session, "Emulation.setScriptExecutionDisabled", { value: true });
        slot.scriptFrozen = true;
      } catch (cause) {
        for (const frame of frames.values()) {
          if (frame.sessionSlot.id === slot.id && frame.state !== "failed") {
            failFrame(frame, "freeze-script", cause);
          }
        }
      }
    }

    // Step 2: Install isolated-world redaction helper in every frame whose script freeze succeeded.
    const installExpr = `${SCREENSHOT_REDACTION_PAGE_SCRIPT}(${JSON.stringify(showAttribute)}, ${JSON.stringify(maskAttribute)}, ${JSON.stringify(key)}, ${input.liveOverlay === true ? "true" : "false"})`;
    for (const frame of frames.values()) {
      if (frame.state === "failed") continue;
      try {
        const world = await sendCdp<{ executionContextId?: unknown }>(
          frame.sessionSlot.session,
          "Page.createIsolatedWorld",
          {
            frameId: frame.frameId,
            worldName: WORLD_NAME,
            grantUniveralAccess: false,
          },
        );
        if (typeof world?.executionContextId !== "number") {
          throw new Error("no isolated world created");
        }
        frame.contextId = world.executionContextId;
        const installed = await sendCdp<{ result?: { value?: unknown }; exceptionDetails?: unknown }>(
          frame.sessionSlot.session,
          "Runtime.evaluate",
          {
            expression: installExpr,
            contextId: frame.contextId,
            returnByValue: true,
          },
        );
        if (installed?.exceptionDetails || installed?.result?.value !== true) {
          throw new Error("redaction helper failed to install");
        }
        frame.state = "installed";
      } catch (cause) {
        failFrame(frame, "install", cause);
      }
    }
    await adoptShadowRoots();

    // Steps 3 & 4: Collect fields and text, classify with shared ruleset, apply show/mask attributes.
    let budget = CAPTURE_TEXT_BUDGET_BYTES;
    for (const frame of frames.values()) {
      if (frame.state !== "installed") continue;
      try {
        const collected = await callHelper<CollectedFrame>(frame, "collect", budget);
        budget = Math.max(0, budget - collected.used);
        const decision = decideScreenshotFrame(
          collected,
          input.filledSecrets ? { filledSecrets: input.filledSecrets } : undefined,
        );
        await callHelper(frame, "apply", decision);
      } catch (cause) {
        failFrame(frame, "collect", cause);
      }
    }

    // Step 5: Verify masks hold, then reveal owners of verified child frames (unverified stay hidden).
    await verifyFrames(false);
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
      if (shouldKeepHidden(frame)) continue;
      try {
        const owner = await sendCdp<{ backendNodeId?: unknown }>(
          parent.sessionSlot.session,
          "DOM.getFrameOwner",
          { frameId: frame.frameId },
        );
        if (typeof owner?.backendNodeId === "number") {
          const shown = await callOnNode(parent, owner.backendNodeId, "showOwner", frame.frameId);
          if (shown === true) {
            frame.revealed = true;
          }
        }
      } catch {
        // Leave frame owner hidden on error (fail closed).
      }
    }
  } catch (error) {
    await cleanup();
    throw error instanceof ScreenshotRedactionError
      ? error
      : new ScreenshotRedactionError("mask-failed", "capture redaction failed", { cause: error });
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
      if (!frame.revealed) continue;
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
          throw new ScreenshotRedactionError("mask-failed", `cannot resolve iframe offset chain for ${frame.frameId}`);
        }
        seen.add(cur.frameId);
        const parent = frames.get(cur.parentId);
        const ownerBox = parent?.childFrameRects[cur.frameId];
        if (!parent || !ownerBox) {
          throw new ScreenshotRedactionError("mask-failed", `missing iframe offset for frame ${cur.frameId}`);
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
    return { rects: translated, dpr: top?.dpr, cssWidth: top?.viewportWidth, cssHeight: top?.viewportHeight };
  };

  return {
    async verify(options): Promise<void> {
      try {
        await verifyFrames(options?.postCapture === true);
      } catch (error) {
        throw error instanceof ScreenshotRedactionError
          ? error
          : new ScreenshotRedactionError("verification-mismatch", "capture redaction verification failed", {
              cause: error,
            });
      }
    },
    redactPng(png, options): Uint8Array {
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
        throw error instanceof ScreenshotRedactionError
          ? error
          : new ScreenshotRedactionError("mask-failed", "PNG pixel redaction failed", { cause: error });
      }
    },
    cleanup,
  };
}
