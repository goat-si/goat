// Fail-closed desktop tab recording: masks & verifies via RecordingRedaction before arming display media,
// and keeps masks active until stopScreencast completes.
import * as path from "node:path";
import { confirmPreviewPaint } from "./confirmPreviewPaint.ts";
import type { ControlSessions } from "./ControlSession.ts";
import type { RedactionDebuggee } from "./CaptureRedaction.ts";
import {
  attempt,
  attemptPromise,
  PreviewCaptureRedactionError,
  PreviewMainWindowClosedError,
  PreviewOperationError,
  PreviewRecordingArmConflictError,
  PreviewRecordingCaptureUnavailableError,
  PreviewTabNotFoundError,
  PreviewWebContentsNotFoundError,
} from "./ManagerErrors.ts";
import type {
  DesktopPreviewRecordingArtifact,
  DesktopPreviewRecordingInput,
  DesktopPreviewRecordingInputEvent,
  DesktopPreviewRecordingPrivateEvent,
} from "./previewContracts.ts";
import type { PreviewArtifactPort, PreviewPort } from "./previewPort.ts";
import { recordingFileExtension, requestRecordingCaptureExpression } from "./recordingCaptureDetails.ts";
import type { CaptureExemption } from "./captureRedactionPolicy.ts";
import { prepareRecordingRedaction, type RecordingRedaction } from "./RecordingRedaction.ts";
import type { Screencast } from "./Screencast.ts";
import { RECORDING_CURSOR_CHANNEL } from "./GuestProtocol.ts";
import type { TabStore } from "./TabLife.ts";

export interface RecordingInputOptions {
  readonly showKeyPresses: boolean;
  readonly showMousePresses: boolean;
}

export const DEFAULT_RECORDING_INPUT_OPTIONS: RecordingInputOptions = {
  showKeyPresses: false,
  showMousePresses: true,
};

export const RECORDING_ARM_GRACE_MS = 10_000;
const CAPTURE_PAGE_ATTEMPT_TIMEOUT_MS = 1_000;

interface PendingRecording {
  readonly tabId: string;
  readonly webContents: Electron.WebContents;
  readonly requestingFrameTreeNodeId: number;
  readonly armedAtMillis: number;
}

type DisplayMediaSession = Pick<Electron.Session, "setDisplayMediaRequestHandler">;
type InputListener = (event: DesktopPreviewRecordingInputEvent) => void;
type PrivateListener = (event: DesktopPreviewRecordingPrivateEvent) => void;

const finite = (value: unknown): value is number => typeof value === "number" && Number.isFinite(value);
const positive = (value: unknown): value is number => finite(value) && value > 0;
const POINTER_PHASES: ReadonlySet<unknown> = new Set(["move", "down", "up", "click"]);

export const decodeRecordingInput = (input: unknown): DesktopPreviewRecordingInput | undefined => {
  if (typeof input !== "object" || input === null) return undefined;
  const value = input as Record<string, unknown>;
  switch (value["type"]) {
    case "pointer": {
      const { phase, x, y, width, height } = value;
      if (!POINTER_PHASES.has(phase) || !finite(x) || !finite(y) || !positive(width) || !positive(height)) return undefined;
      return { type: "pointer", phase: phase as "move" | "down" | "up" | "click", x, y, width, height };
    }
    case "key": {
      const { label, held, width } = value;
      if (!(label === null || (typeof label === "string" && label.length <= 100)) || typeof held !== "boolean" || !positive(width))
        return undefined;
      return { type: "key", label, held, width };
    }
    case "clear":
      return { type: "clear" };
    case "pointer-move": {
      const { x, y } = value;
      if (!finite(x) || !finite(y)) return undefined;
      return { type: "pointer-move", x, y };
    }
    default:
      return undefined;
  }
};

export type Recording = ReturnType<typeof createRecording>;

export const createRecording = (deps: {
  readonly port: PreviewPort;
  readonly store: TabStore;
  readonly control: Pick<ControlSessions, "get">;
  readonly screencast: Screencast;
  readonly artifacts: PreviewArtifactPort | undefined;
  readonly requireWebContents: (tabId: string) => Electron.WebContents;
  readonly isClosing: (tabId: string) => boolean;
  readonly withTabLifecycleLock: <A>(tabId: string, work: () => Promise<A>) => Promise<A>;
  readonly getFilledSecrets?: (tabId: string) => ReadonlyArray<string>;
  readonly captureExemption?: (tabId: string) => CaptureExemption;
  readonly subscribeFilledSecrets?: (listener: () => void) => () => void;
}) => {
  const { port, store, screencast } = deps;
  let pendingRecording: PendingRecording | null = null;
  let pendingTimer: unknown;
  const displayMediaHandlerSessions = new WeakSet<object>();
  const redactions = new Map<string, RecordingRedaction>();
  const inputListeners = new Set<InputListener>();
  const privateListeners = new Set<PrivateListener>();

  const emitPrivate = (tabId: string, isPrivate: boolean) => {
    const event = { tabId, private: isPrivate };
    for (const listener of [...privateListeners]) store.deliverEvent("recording-private", tabId, () => listener(event));
  };

  const clearPendingRecording = (tabId: string) => {
    if (pendingRecording?.tabId === tabId) {
      pendingRecording = null;
      if (pendingTimer !== undefined) port.clearTimeout(pendingTimer);
      pendingTimer = undefined;
    }
  };

  /** Display-media requests lack tab identity; only one tab may arm a recording to prevent stream redirection. */
  const armPendingRecording = (tabId: string, wc: Electron.WebContents, requestingFrameTreeNodeId: number): void => {
    const now = port.now();
    const previous = pendingRecording;
    if (
      previous !== null &&
      previous.tabId !== tabId &&
      !previous.webContents.isDestroyed() &&
      now - previous.armedAtMillis < RECORDING_ARM_GRACE_MS
    ) {
      throw new PreviewRecordingArmConflictError({ tabId, webContentsId: wc.id, armedTabId: previous.tabId });
    }
    if (previous) clearPendingRecording(previous.tabId);
    const armed: PendingRecording = { tabId, webContents: wc, requestingFrameTreeNodeId, armedAtMillis: now };
    pendingRecording = armed;
    // The synchronous callback cannot read a clock. Compare identity so expiry cannot clobber a re-arm.
    pendingTimer = port.setTimeout(() => {
      if (pendingRecording === armed) {
        pendingRecording = null;
        pendingTimer = undefined;
      }
    }, RECORDING_ARM_GRACE_MS);
  };

  // Only serve the tab armed by startRecording; pages must not capture independently.
  const installDisplayMediaRequestHandler = (session: DisplayMediaSession): void => {
    if (displayMediaHandlerSessions.has(session)) return;
    displayMediaHandlerSessions.add(session);
    session.setDisplayMediaRequestHandler((request, callback) => {
      const armed = pendingRecording;
      if (!armed) {
        callback({});
        return;
      }
      if (armed.webContents.isDestroyed()) {
        clearPendingRecording(armed.tabId);
        callback({});
        return;
      }
      if (request.frame?.frameTreeNodeId !== armed.requestingFrameTreeNodeId) {
        callback({});
        return;
      }
      clearPendingRecording(armed.tabId);
      callback({ video: armed.webContents.mainFrame });
    });
  };

  const releaseRedaction = async (tabId: string): Promise<void> => {
    const redaction = redactions.get(tabId);
    if (!redaction) return;
    redactions.delete(tabId);
    await screencast.withCaptureLock(tabId, () => redaction.cleanup());
  };

  const startRecording = async (tabId: string, options: RecordingInputOptions = DEFAULT_RECORDING_INPUT_OPTIONS): Promise<void> => {
    if (deps.isClosing(tabId)) throw new PreviewTabNotFoundError({ tabId });
    await deps.withTabLifecycleLock(tabId, async () => {
      let redaction: RecordingRedaction | undefined;
      try {
        await screencast.startFrameCapture(tabId, "recording");
        await screencast.setRecordingInputOptions(tabId, options);
        const wc = deps.requireWebContents(tabId);
        const requestWebContents = wc.hostWebContents;
        if (requestWebContents === null || requestWebContents === undefined) throw new PreviewMainWindowClosedError({ tabId });
        const tab = store.get().get(tabId);
        attempt({ operation: "recording.cursor", tabId, webContentsId: wc.id }, () =>
          wc.send(RECORDING_CURSOR_CHANNEL, true, options, tab?.controller),
        );
        // GOAT 2: the page is masked and verified before any pixel can reach a stream.
        const control = deps.control.get(wc.id);
        if (!control) throw new PreviewCaptureRedactionError({ tabId, webContentsId: wc.id, reason: "no-control-session" });
        const getFilledSecrets = deps.getFilledSecrets;
        const subscribeFilledSecrets = deps.subscribeFilledSecrets;
        redaction = await screencast.withCaptureLock(tabId, () =>
          prepareRecordingRedaction({
            debuggee: control.debugger as unknown as RedactionDebuggee,
            tabId,
            webContentsId: wc.id,
            log: port.log,
            timers: port,
            onPrivate: (isPrivate) => emitPrivate(tabId, isPrivate),
            isCurrent: () => !wc.isDestroyed() && deps.control.get(wc.id) === control,
            exemption: deps.captureExemption?.(tabId),
            ...(getFilledSecrets ? { getFilledSecrets: () => getFilledSecrets(tabId) } : {}),
            ...(subscribeFilledSecrets ? { subscribeFilledSecrets } : {}),
          }),
        );
        const warmupContext = { operation: "recording.warmSource", tabId, webContentsId: wc.id };
        const warmupOnce = async (): Promise<void> => {
          let timer: unknown;
          try {
            await new Promise<void>((resolve, reject) => {
              timer = port.setTimeout(
                () => reject(new PreviewOperationError({ ...warmupContext, cause: new Error("capturePage timed out") })),
                CAPTURE_PAGE_ATTEMPT_TIMEOUT_MS,
              );
              // Electron cannot cancel capturePage, but a stalled warmup must release the tab lock.
              Promise.resolve()
                .then(() => wc.capturePage())
                .then(
                  () => resolve(),
                  (cause: unknown) => reject(new PreviewOperationError({ ...warmupContext, cause })),
                );
            });
          } finally {
            port.clearTimeout(timer);
          }
        };
        const warmup = warmupOnce()
          .catch(() => warmupOnce())
          .catch(() => undefined);
        const [confirmed] = await Promise.all([confirmPreviewPaint(control.debugger, port), warmup]);
        if (!confirmed) port.log(`Recording starts on available preview pixels: fresh paint could not be confirmed. tabId=${tabId}`);
        // Checked again on the painted page, right before the stream can be granted.
        await redaction.verify();
        const currentWebContents = deps.requireWebContents(tabId);
        if (currentWebContents !== wc || wc.isDestroyed()) throw new PreviewWebContentsNotFoundError({ tabId, webContentsId: wc.id });
        if (!screencast.isWindowOpen() || requestWebContents.isDestroyed()) throw new PreviewMainWindowClosedError({ tabId });
        installDisplayMediaRequestHandler(requestWebContents.session);
        armPendingRecording(tabId, wc, requestWebContents.mainFrame.frameTreeNodeId);
        redactions.set(tabId, redaction);
        redaction.startHold();
        const captureRequested = await attemptPromise(
          { operation: "recording.requestCapture", tabId, webContentsId: requestWebContents.id },
          () => requestWebContents.executeJavaScript(requestRecordingCaptureExpression(tabId), true),
        );
        if (captureRequested !== true)
          throw new PreviewRecordingCaptureUnavailableError({ tabId, webContentsId: requestWebContents.id });
      } catch (error) {
        clearPendingRecording(tabId);
        await screencast.stopFrameCapture(tabId, "recording").catch(() => undefined);
        if (redactions.get(tabId) === redaction) redactions.delete(tabId);
        const failedRedaction = redaction;
        if (failedRedaction) await screencast.withCaptureLock(tabId, () => failedRedaction.cleanup());
        throw error;
      }
    });
  };

  const stopRecording = (tabId: string): Promise<void> =>
    // Clearing runs under the tab lock so it cannot land before an in-flight start arms.
    deps.withTabLifecycleLock(tabId, async () => {
      clearPendingRecording(tabId);
      await screencast.stopFrameCapture(tabId, "recording");
      // The masks come off only after the stream's frame capture stopped.
      await releaseRedaction(tabId);
    });

  const stopAllRecordings = async (): Promise<void> => {
    if (pendingRecording) clearPendingRecording(pendingRecording.tabId);
    await screencast.stopAllRecordings();
    await Promise.all([...redactions.keys()].map((tabId) => releaseRedaction(tabId).catch(() => undefined)));
  };

  const tabClosed = async (tabId: string): Promise<void> => {
    clearPendingRecording(tabId);
    await screencast.stopFrameCapture(tabId, "recording").catch(() => undefined);
    await releaseRedaction(tabId).catch(() => undefined);
  };

  const saveRecording = async (tabId: string, mimeType: string, data: Uint8Array): Promise<DesktopPreviewRecordingArtifact> => {
    if (deps.artifacts === undefined)
      throw new PreviewOperationError({ operation: "saveRecording", tabId, cause: new Error("No browser artifact directory configured") });
    const artifacts = deps.artifacts;
    const createdAt = store.nowIso();
    const millis = port.now();
    const uuid = artifacts.randomUUID();
    const id = `browser-recording-${millis.toString(36)}-${uuid.slice(0, 8)}`;
    const extension = recordingFileExtension(mimeType);
    const resolvedArtifactDirectory = path.resolve(artifacts.directory);
    const artifactPath = path.join(resolvedArtifactDirectory, `${id}.${extension}`);
    await attemptPromise({ operation: "saveRecording.makeDirectory", tabId, artifactPath }, () =>
      artifacts.makeDirectory(resolvedArtifactDirectory),
    );
    await attemptPromise({ operation: "saveRecording.writeFile", tabId, artifactPath }, () =>
      artifacts.writeFile(artifactPath, data, { flag: "wx" }),
    );
    return { id, tabId, path: artifactPath, mimeType, sizeBytes: data.byteLength, createdAt };
  };

  const handleGuestInput = (tabId: string, wc: Electron.WebContents, raw: unknown): void => {
    const input = decodeRecordingInput(raw);
    if (input === undefined) return;
    const tab = store.get().get(tabId);
    if (tab?.webContentsId !== wc.id || !screencast.isRecording(tabId)) return;
    const options = screencast.recordingInputOptions(tabId);
    if (input.type === "key" && !options?.showKeyPresses) return;
    if (input.type === "pointer" && !options?.showMousePresses) return;
    const event = { tabId, input };
    for (const listener of [...inputListeners]) store.deliverEvent("recording-input", tabId, () => listener(event));
  };

  return {
    startRecording,
    stopRecording,
    stopAllRecordings,
    saveRecording,
    tabClosed,
    handleGuestInput,
    subscribeRecordingInputs: (listener: InputListener): (() => void) => {
      inputListeners.add(listener);
      return () => {
        inputListeners.delete(listener);
      };
    },
    subscribeRecordingPrivate: (listener: PrivateListener): (() => void) => {
      privateListeners.add(listener);
      return () => {
        privateListeners.delete(listener);
      };
    },
    clearListeners: () => {
      inputListeners.clear();
      privateListeners.clear();
    },
    pendingTabId: (): string | null => pendingRecording?.tabId ?? null,
    maskedTabs: (): ReadonlyArray<string> => [...redactions.keys()],
  };
};
