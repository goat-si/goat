// The shell's side of a sandboxed GOAT App frame (M0 Contracts 2 and 2.3): storage calls with their conflicts, the
// storage events long-poll that marks a Level 1 frame as open on the host, and the relay of its tool calls.
import type { ArtifactRender } from "@goat2/contracts-rs";
import { attachArtifactBridge, forwardStorageCall, type ArtifactBridgeOptions } from "../artifacts/ArtifactFrame.tsx";
import { submitAppToolResult, type AppsHttpTransport } from "./appsApi.ts";
import { attachAppComposerChip } from "./composerAppChips.ts";
import {
  readHostAppToolCall,
  sharedGoatAppToolRelay,
  type GoatAppToolRelay,
  type ToolResultSubmitter,
} from "./toolRelay.ts";
import type { AppToolCallEvent, ComposerAppChip, KvChangedEvent } from "./types.ts";

function readKvChangedEvent(raw: unknown): KvChangedEvent | null {
  if (!raw || typeof raw !== "object") return null;
  const ev = raw as Record<string, unknown>;
  if (ev.type !== "kv_changed" && ev.event !== "kv_changed") return null;
  if (typeof ev.key !== "string" || typeof ev.rev !== "number") return null;
  const op = ev.op === "delete" ? "delete" : "set";
  const source = typeof ev.source === "string" ? ev.source : "host";
  return { key: ev.key, rev: ev.rev, op, source };
}

/** The host ends a session when it starts again, after an hour, and when the app changes. Only the last one ends the page. */
const isSessionLost = (code: unknown) => code === "forbidden" || code === "stale_frame";

/** What lets this window speak to the host for one page. */
export interface FrameSession {
  readonly bridgeHandle: string;
  readonly frameGeneration: number;
}

export interface StorageEventsLoopOptions extends FrameSession {
  readonly base: string;
  /** Asks for a new session after the host refused this one. Null: the page has ended. It fails while nobody can tell. */
  readonly renew?: ((unknown: FrameSession) => Promise<FrameSession | null>) | undefined;
  readonly fetcher?: typeof fetch | undefined;
  /** The host ended the page, and nothing more is heard. */
  readonly onEnd?: (() => void) | undefined;
  readonly onKvChanged: (ev: KvChangedEvent) => void;
  readonly onAppToolCall: (call: AppToolCallEvent) => void;
  readonly retryDelayMs?: number | undefined;
}

/**
 * Starts the abortable live events long-poll loop required by Track A-Core:
 * `POST /api/artifacts/storage/events` with `{ frameGeneration, since }` (Bearer bridgeHandle).
 * Keeps the Level 1 frame registered as "open" on the host, forwarding `kv_changed` and `app_tool_call`.
 */
export function startAppStorageEventsLoop(options: StorageEventsLoopOptions): () => void {
  const fetcher = options.fetcher ?? fetch.bind(globalThis);
  const controller = new AbortController();
  let stopped = false;
  let since = 0;
  let session: FrameSession = options;
  const retryDelayMs = options.retryDelayMs ?? 750;

  const wait = (ms: number): Promise<void> =>
    new Promise((resolve) => {
      if (stopped || controller.signal.aborted) {
        resolve();
        return;
      }
      const timer = setTimeout(resolve, ms);
      controller.signal.addEventListener(
        "abort",
        () => {
          clearTimeout(timer);
          resolve();
        },
        { once: true },
      );
    });

  const run = async () => {
    while (!stopped && !controller.signal.aborted) {
      try {
        const response = await fetcher(`${options.base}/api/artifacts/storage/events`, {
          method: "POST",
          headers: {
            "content-type": "application/json",
            authorization: `Bearer ${session.bridgeHandle}`,
          },
          body: JSON.stringify({ frameGeneration: session.frameGeneration, since }),
          credentials: "omit",
          cache: "no-store",
          signal: controller.signal,
        });
        if (stopped || controller.signal.aborted) return;
        if (response.status === 401 || response.status === 403 || response.status === 404) {
          const refusal = (await response.json().catch(() => null)) as { readonly code?: unknown } | null;
          const next = isSessionLost(refusal?.code) ? await options.renew?.(session) : null;
          if (!next) return options.onEnd?.();
          session = next;
          since = 0;
          continue;
        }
        if (!response.ok) {
          await wait(retryDelayMs);
          continue;
        }
        const json = (await response.json().catch(() => null)) as Record<string, unknown> | null;
        const payload =
          json?.value && typeof json.value === "object"
            ? (json.value as Record<string, unknown>)
            : json;
        if (payload) {
          if (typeof payload.seq === "number" && Number.isFinite(payload.seq)) {
            since = payload.seq;
          }
          const events = Array.isArray(payload.events) ? payload.events : [];
          for (const rawEv of events) {
            if (stopped || controller.signal.aborted) return;
            const kv = readKvChangedEvent(rawEv);
            if (kv) {
              options.onKvChanged(kv);
              continue;
            }
            const toolCall = readHostAppToolCall(rawEv);
            if (toolCall) {
              options.onAppToolCall(toolCall);
            }
          }
        }
      } catch {
        if (stopped || controller.signal.aborted) return;
        await wait(retryDelayMs);
      }
    }
  };

  void run();
  return () => {
    stopped = true;
    controller.abort();
  };
}

export interface AttachGoatAppBridgeOptions {
  readonly appId: string;
  readonly storageAllowed: boolean;
  readonly composerChipAllowed: boolean;
  readonly toolsAllowed?: boolean | undefined;
  readonly base: string | null;
  readonly bridgeHandle: string;
  readonly frameGeneration: number;
  /** A new session for the same page. Null: the app is another one now. It fails while the host does not answer. */
  readonly renewSession?: (() => Promise<FrameSession | null>) | undefined;
  readonly fetcher?: typeof fetch | undefined;
  readonly rpcTransport?: AppsHttpTransport | null | undefined;
  readonly documentLoads?: number | undefined;
  readonly toolRelay?: GoatAppToolRelay | undefined;
  readonly onToolResultSubmit?: ToolResultSubmitter | undefined;
  readonly onComposerChip?: ((chip: ComposerAppChip) => void | Promise<void>) | undefined;
  readonly subscribeKvChanged?: ((listener: (ev: KvChangedEvent) => void) => () => void) | undefined;
  /** Enables the abortable `/api/artifacts/storage/events` long-poll while mounted (default: true when base & handle set). */
  readonly enableEventsLongPoll?: boolean | undefined;
  readonly pollRetryDelayMs?: number | undefined;
}

/**
 * Attaches the full GOAT Apps v2 bridge (storage v2, HTTP 409 conflicts, composer.attachChip, tools relay)
 * AND runs the abortable `/api/artifacts/storage/events` long-poll loop while the frame is mounted.
 */
export function attachGoatAppBridge(
  iframe: HTMLIFrameElement,
  options: AttachGoatAppBridgeOptions,
): () => void {
  const relay = options.toolRelay ?? sharedGoatAppToolRelay;
  const fetcher = options.fetcher ?? fetch.bind(globalThis);
  const submitToolResult: ToolResultSubmitter =
    options.onToolResultSubmit ??
    ((payload) => submitAppToolResult(payload, options.rpcTransport));

  const kvListeners = new Set<(ev: KvChangedEvent) => void>();
  const dispatchKv = (ev: KvChangedEvent) => {
    for (const listener of kvListeners) listener(ev);
  };
  const detachExternalKv = options.subscribeKvChanged ? options.subscribeKvChanged(dispatchKv) : null;

  let session: Promise<FrameSession> = Promise.resolve(options);
  /** One renewal for all calls that the host refused with the same session. */
  const renew = async (unknown: FrameSession) => {
    const now = await session;
    if (now.bridgeHandle !== unknown.bridgeHandle) return now;
    const asked = options.renewSession?.() ?? Promise.resolve(null);
    session = asked.then((next) => next ?? now, () => now);
    return asked;
  };

  let stopEventsPoll: (() => void) | null = null;
  const shouldPoll =
    options.enableEventsLongPoll !== false &&
    Boolean(options.base) &&
    Boolean(options.bridgeHandle) &&
    (options.storageAllowed || options.toolsAllowed !== false);

  const startPollIfNeeded = ({ bridgeHandle, frameGeneration }: FrameSession = options) => {
    if (!shouldPoll || stopEventsPoll !== null || !options.base) return;
    stopEventsPoll = startAppStorageEventsLoop({
      base: options.base,
      bridgeHandle,
      frameGeneration,
      renew,
      onEnd: () => { stopEventsPoll = null; },
      fetcher,
      retryDelayMs: options.pollRetryDelayMs,
      onKvChanged: dispatchKv,
      onAppToolCall: (call) => {
        void relay.dispatchToolCall(call, submitToolResult);
      },
    });
  };

  const render: ArtifactRender = {
    renderUrl: `/api/artifacts/render/${encodeURIComponent(options.appId)}/index.html`,
    expiresAt: 0,
    artifactId: options.appId,
    version: 1,
    versionId: "live",
    contentSha256: "",
    frameGeneration: options.frameGeneration,
    capabilities: { storage: options.storageAllowed },
    bridgeHandle: options.bridgeHandle,
  };

  const bridgeOptions: ArtifactBridgeOptions = {
    appId: options.appId,
    composerChipAllowed: options.composerChipAllowed,
    forwardStorage: async (message) => {
      const send = ({ bridgeHandle, frameGeneration }: FrameSession) => forwardStorageCall(fetcher, options.base, bridgeHandle, frameGeneration, message);
      const now = await session;
      const answer = await send(now);
      // The host refuses a lost session before it reads or writes anything, so the same call can come again.
      if (answer.ok || !isSessionLost(answer.code)) return answer;
      const next = await renew(now).catch(() => null);
      if (!next) return answer;
      startPollIfNeeded(next);
      return send(next);
    },
    subscribeKvChanged: (listener) => {
      kvListeners.add(listener);
      return () => {
        kvListeners.delete(listener);
      };
    },
    onComposerChip: (chip) => {
      if (options.onComposerChip) return options.onComposerChip(chip);
      attachAppComposerChip(chip);
    },
    registerToolPort:
      options.toolsAllowed === false
        ? undefined
        : (port) => {
            const unregister = relay.registerFrame(options.appId, port);
            startPollIfNeeded();
            return () => {
              stopEventsPoll?.();
              stopEventsPoll = null;
              unregister();
            };
          },
    onToolResult:
      options.toolsAllowed === false
        ? undefined
        : (result) => {
            relay.handleToolResult(options.appId, result, submitToolResult);
          },
  };

  const detachBridge = attachArtifactBridge(
    iframe,
    render,
    options.base,
    fetcher,
    options.documentLoads ?? 1,
    null,
    bridgeOptions,
  );

  // If tools are disabled but storage long-poll is enabled, start polling right away.
  if (options.toolsAllowed === false) {
    startPollIfNeeded();
  }

  return () => {
    stopEventsPoll?.();
    stopEventsPoll = null;
    detachExternalKv?.();
    kvListeners.clear();
    detachBridge();
  };
}
