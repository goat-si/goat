// The shell's side of a sandboxed GOAT App frame (M0 Contracts 2 and 2.3): storage calls with their conflicts, the wait for
// events (appEvents.ts) and the relay of its tool calls.
import type { ArtifactRender } from "@goat2/contracts-rs";
import { attachArtifactBridge, forwardStorageCall, type ArtifactBridgeOptions, type BridgeMessage, type StorageReply } from "../artifacts/ArtifactFrame.tsx";
import { isSessionLost, listenForAppEvents, type FrameSession } from "./appEvents.ts";
import { submitAppToolResult, type AppsHttpTransport } from "./appsApi.ts";
import { attachAppComposerChip } from "./composerAppChips.ts";
import {
  sharedGoatAppToolRelay,
  type GoatAppToolRelay,
  type ToolResultSubmitter,
} from "./toolRelay.ts";
import { tellKeyboard } from "./keepTypingFocus.ts";
import type { ComposerAppChip, KvChangedEvent } from "./types.ts";
import { type LastChange, UnsavedInput, type Unsaved } from "./unsavedInput.ts";

/** Main tells this of a page in a view: an agent uses its mouse and keyboard, or the person came in between (appPageView.ts). */
export const AGENT_STEP = "goat:agent-step";
export type AgentStep = "stepStarts" | "stepEnds" | "personActs";
/** The window tells the view whether its page only finishes. */
export const PAGE_FINISHES = "goat:page-finishes";

/** The host waits 15 seconds for an answer (FRAME_PATIENCE in tools.rs). */
const CALL_MS = 16_000;

export interface AttachGoatAppBridgeOptions {
  readonly appId: string;
  /** Tells the pages of one app apart. */
  readonly pageId: string;
  readonly storageAllowed: boolean;
  readonly composerChipAllowed: boolean;
  readonly toolsAllowed?: boolean | undefined;
  /** The host holds one request for all pages of a window. */
  readonly waitsTogether?: boolean | undefined;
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
  /** Told at every input of the person, and when it is stored. */
  readonly onUnsavedInput?: ((unsaved: Unsaved) => void) | undefined;
  /** Until when the page may still have to store what was done in it, and what became of the last change. */
  readonly onSettles?: ((at: number, last: LastChange) => void) | undefined;
  /** The host ended the page, and no session replaces the old one. */
  readonly onEnd?: (() => void) | undefined;
  readonly onVisibility?: ArtifactBridgeOptions["onVisibility"];
  readonly onVisibilityHeard?: ArtifactBridgeOptions["onVisibilityHeard"];
  /** An agent's call reached the page. The answer is called when the page is done with it. */
  readonly onCall?: (() => () => void) | undefined;
  readonly subscribeKvChanged?: ((listener: (ev: KvChangedEvent) => void) => () => void) | undefined;
  /** Enables the abortable `/api/artifacts/storage/events` long-poll while mounted (default: true when base & handle set). */
  readonly enableEventsLongPoll?: boolean | undefined;
  readonly pollRetryDelayMs?: number | undefined;
}

/**
 * Attaches the full GOAT Apps v2 bridge (storage v2, HTTP 409 conflicts, composer.attachChip, tools relay)
 * and waits for the events of the page while the frame is mounted.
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

  const calls = new Map<string, ReturnType<typeof setTimeout>>();
  const clearCall = (id: string) => { clearTimeout(calls.get(id)); return calls.delete(id); };
  const unsaved = new UnsavedInput((is) => options.onUnsavedInput?.(is), (at, last) => options.onSettles?.(at, last));
  let stopEventsPoll: (() => void) | null = null;
  const shouldPoll =
    options.enableEventsLongPoll !== false &&
    Boolean(options.base) &&
    Boolean(options.bridgeHandle) &&
    (options.storageAllowed || options.toolsAllowed !== false || options.waitsTogether === true);

  const startPollIfNeeded = ({ bridgeHandle, frameGeneration }: FrameSession = options) => {
    if (!shouldPoll || stopEventsPoll !== null || !options.base) return;
    const host = { base: options.base, token: options.rpcTransport?.token ?? null, fetcher, retryDelayMs: options.pollRetryDelayMs };
    stopEventsPoll = listenForAppEvents(host, options.waitsTogether === true, {
      bridgeHandle,
      frameGeneration,
      renew,
      onEnd: () => {
        stopEventsPoll = null;
        options.onEnd?.();
      },
      onKvChanged: dispatchKv,
      onAppToolCall: (call) => {
        const done = options.onCall?.();
        unsaved.callStarts();
        // Runs once: with the answer, or when the host has stopped waiting for it. An app that never answers would
        // otherwise be busy for good, and no limit could end its page.
        const over = () => {
          if (!clearCall(call.callId)) return;
          done?.();
          unsaved.callEnds();
        };
        calls.set(call.callId, setTimeout(() => { relay.forgetCall(options.pageId, call.callId); over(); }, CALL_MS));
        void relay.dispatchToolCall(options.pageId, call, async (result) => {
          over();
          await submitToolResult(result);
        });
      },
    });
  };

  const steps: (() => void)[] = [];
  const onStep = (event: Event) => {
    const step = (event as CustomEvent<AgentStep>).detail;
    if (step === "stepStarts") steps.push(options.onCall?.() ?? (() => undefined));
    if (step === "stepEnds") steps.pop()?.();
    unsaved[step]();
  };
  iframe.addEventListener(AGENT_STEP, onStep);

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

  const forwardStorage = async (message: BridgeMessage): Promise<StorageReply> => {
    const send = ({ bridgeHandle, frameGeneration }: FrameSession) => forwardStorageCall(fetcher, options.base, bridgeHandle, frameGeneration, message);
    const now = await session;
    const answer = await send(now);
    // The host refuses a lost session before it reads or writes anything, so the same call can come again.
    if (answer.ok || !isSessionLost(answer.code)) return answer;
    const next = await renew(now).catch(() => null);
    if (!next) return answer;
    startPollIfNeeded(next);
    return send(next);
  };

  const bridgeOptions: ArtifactBridgeOptions = {
    appId: options.appId,
    composerChipAllowed: options.composerChipAllowed,
    onKeyboard: (said) => {
      tellKeyboard(iframe, said);
      // The app can keep back what its page says on the other port, and a page that was pressed is hidden when the person goes.
      if (typeof said === "number") unsaved.input(false);
    },
    onInput: (changed) => unsaved.input(changed),
    // An older host does not say what the person does, so anything may have happened.
    onInputUnknown: () => unsaved.input(true),
    forwardStorage: (message) => {
      const answer = forwardStorage(message);
      if (message.op === "set" || message.op === "delete") unsaved.write(String(message.args.key), answer);
      return answer;
    },
    subscribeKvChanged: (listener) => {
      kvListeners.add(listener);
      return () => {
        kvListeners.delete(listener);
      };
    },
    onVisibility: options.onVisibility,
    onVisibilityHeard: options.onVisibilityHeard,
    onLeft: () => options.onEnd?.(),
    onComposerChip: (chip) => {
      if (options.onComposerChip) return options.onComposerChip(chip);
      attachAppComposerChip(chip);
    },
    registerToolPort:
      options.toolsAllowed === false
        ? undefined
        : (port) => {
            const unregister = relay.registerFrame(options.pageId, port);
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
            relay.handleToolResult(options.pageId, result, submitToolResult);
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
    iframe.removeEventListener(AGENT_STEP, onStep);
    for (const over of steps.splice(0)) over();
    detachBridge();
  };
}
