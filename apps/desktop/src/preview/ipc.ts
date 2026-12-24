// ipcMain handlers of the desktop browser (window.goat2Desktop.preview): GOAT v1
// apps/desktop/src/ipc/methods/preview.ts:51-301,354-370 @ 916b5ccc1b2 (the slice-1 subset, same channels and
// payloads), :475-505 (slice 2a: captureScreenshot answers the artifact or v1's encoded PreviewCaptureFailure,
// revealArtifact, copyArtifactToClipboard), :266-291 and :507-515 (slice 2b: startRecording answers undefined or the
// encoded failure, stopRecording, saveRecording; v1 contracts ipc.ts:1078-1082 payload rules), :50-64 (event
// forwarding incl. recording inputs; GOAT 2 adds the recording private flag) and the sender rule of v1
// apps/desktop/src/ipc/DesktopIpc.ts:98-126 (only the main window's top frame
// is answered; a refused sender rejects). Adapted to plain TypeScript: v1's Effect Schema payload decoding is
// written out (v1 contracts ipc.ts:1013-1063, desktopBrowser.ts:6-18, keybindings.ts:179-198); main.ts passes
// GOAT 2's trust rule (app origin, top frame: main.ts trustedInvoke) and this file adds "is the manager's window".
// Guest messages never come here: they use the guest's own webContents.ipc (v1 Manager.ts:1420-1422).
import { annotationHandlers, installAnnotationEventForwarding } from "./annotationIpc.ts";
import { resolvePartitionScope } from "./BrowserSession.ts";
import * as Channels from "./channels.ts";
import { normalizeCaptureFailure } from "./captureErrors.ts";
import type { PreviewManager } from "./Manager.ts";
import {
  MAX_KEYBINDING_VALUE_LENGTH,
  MAX_KEYBINDINGS_COUNT,
  type DesktopPreviewClearDataInput,
  type DesktopPreviewColorScheme,
  type DesktopPreviewDownloadRecord,
  type DesktopPreviewFindInput,
  type DesktopPreviewPromptRequest,
  type DesktopPreviewPromptResponse,
  type DesktopPreviewTabDefaults,
  type DesktopPreviewWebviewConfig,
  type PreviewForwardedShortcut,
} from "./previewContracts.ts";
import { PREVIEW_WEBVIEW_PREFERENCES } from "./WebviewPreferences.ts";
import { validateSetCookiesPayload, type GuestCookieDetailInput } from "./guestCookiePolicy.ts";

export interface PreviewSessionsIpcPort {
  getSession(input: {
    readonly environmentId: string;
    readonly profileId?: string | undefined;
    readonly incognito?: boolean | undefined;
    readonly tabNonce?: string | undefined;
  }): Promise<unknown>;
  clearCookies(partitions?: ReadonlyArray<string>): Promise<void>;
  setCookies?(partition: string, cookies: ReadonlyArray<GuestCookieDetailInput>): Promise<void>;
  isPartition?(partition: string): boolean;
  getSessionByPartition?(partition: string): unknown;
  clearCache(partitions?: ReadonlyArray<string>): Promise<void>;
  listCertificateApprovals?(): Promise<
    ReadonlyArray<{ readonly partition: string; readonly origin: string; readonly fingerprint: string; readonly error: string }>
  >;
  revokeCertificateApproval?(input: {
    readonly partition: string;
    readonly origin: string;
    readonly fingerprint: string;
  }): Promise<boolean>;
  revokeAllCertificateApprovals?(): Promise<void>;
}

export interface PreviewDownloadsIpcPort {
  listDownloads(): ReadonlyArray<DesktopPreviewDownloadRecord>;
  cancelDownload(id: string): boolean;
  onUpdate(listener: (record: DesktopPreviewDownloadRecord) => void): () => void;
}

export interface PreviewPromptsIpcPort {
  respond(requestId: string, response: DesktopPreviewPromptResponse): boolean;
  listPending(): ReadonlyArray<DesktopPreviewPromptRequest>;
}

export interface PreviewIpcEvent {
  readonly sender: Electron.WebContents;
  readonly senderFrame: Electron.WebFrameMain | null;
}

export interface PreviewIpcMain {
  handle(channel: string, listener: (event: PreviewIpcEvent, payload: unknown) => unknown): void;
  removeHandler(channel: string): void;
}

/** v1 DesktopIpcSenderRefusedError. */
export class DesktopIpcSenderRefusedError extends Error {
  readonly _tag = "DesktopIpcSenderRefusedError";
  readonly channel: string;
  readonly reason: string;
  constructor(input: { readonly channel: string; readonly reason: string }) {
    super(`Desktop IPC refused ${input.channel} from an untrusted sender (${input.reason}).`);
    this.name = this._tag;
    this.channel = input.channel;
    this.reason = input.reason;
  }
}

/** A payload v1's Schema decode would have rejected. */
export class PreviewIpcPayloadError extends Error {
  readonly _tag = "PreviewIpcPayloadError";
  constructor(channel: string, problem: string) {
    super(`Invalid ${channel} payload: ${problem}`);
    this.name = this._tag;
  }
}

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const record = (channel: string, payload: unknown): Record<string, unknown> => {
  if (!isRecord(payload)) throw new PreviewIpcPayloadError(channel, "expected an object");
  return payload;
};

// v1 DesktopPreviewTabIdSchema: a trimmed, non-empty string.
const tabIdOf = (channel: string, payload: Record<string, unknown>): string => {
  const tabId = payload["tabId"];
  if (typeof tabId !== "string" || tabId.length === 0 || tabId.trim() !== tabId)
    throw new PreviewIpcPayloadError(channel, "tabId must be a trimmed, non-empty string");
  return tabId;
};

const positiveNumber = (channel: string, name: string, value: unknown): number => {
  if (typeof value !== "number" || !(value > 0)) throw new PreviewIpcPayloadError(channel, `${name} must be > 0`);
  return value;
};

const booleanOf = (channel: string, name: string, value: unknown): boolean => {
  if (typeof value !== "boolean") throw new PreviewIpcPayloadError(channel, `${name} must be a boolean`);
  return value;
};

const COLOR_SCHEMES: ReadonlySet<string> = new Set(["system", "light", "dark"]);

// v1 DesktopPreviewArtifactInputSchema: { path } trimmed and non-empty.
const artifactPathOf = (channel: string, payload: unknown): string => {
  const artifactPath = record(channel, payload)["path"];
  if (typeof artifactPath !== "string" || artifactPath.length === 0 || artifactPath.trim() !== artifactPath)
    throw new PreviewIpcPayloadError(channel, "path must be a trimmed, non-empty string");
  return artifactPath;
};

const decodeCreateTab = (payload: unknown) => {
  const channel = Channels.PREVIEW_CREATE_TAB_CHANNEL;
  const input = record(channel, payload);
  const tabId = tabIdOf(channel, input);
  const defaults: { zoomFactor?: number; colorScheme?: DesktopPreviewColorScheme } = {};
  if (input["zoomFactor"] !== undefined) defaults.zoomFactor = positiveNumber(channel, "zoomFactor", input["zoomFactor"]);
  if (input["colorScheme"] !== undefined) {
    const colorScheme = input["colorScheme"];
    if (typeof colorScheme !== "string" || !COLOR_SCHEMES.has(colorScheme))
      throw new PreviewIpcPayloadError(channel, "colorScheme must be system, light or dark");
    defaults.colorScheme = colorScheme as DesktopPreviewColorScheme;
  }
  return { tabId, defaults: defaults as DesktopPreviewTabDefaults };
};

const decodeShortcuts = (payload: unknown): ReadonlyArray<PreviewForwardedShortcut> => {
  const channel = Channels.PREVIEW_SET_FORWARDED_SHORTCUTS_CHANNEL;
  if (!Array.isArray(payload) || payload.length > MAX_KEYBINDINGS_COUNT)
    throw new PreviewIpcPayloadError(channel, `expected at most ${MAX_KEYBINDINGS_COUNT} shortcuts`);
  return payload.map((entry): PreviewForwardedShortcut => {
    const shortcut = isRecord(entry) ? entry["shortcut"] : undefined;
    const command = isRecord(entry) ? entry["command"] : undefined;
    if (
      typeof command !== "string" ||
      command.length === 0 ||
      command.length > MAX_KEYBINDING_VALUE_LENGTH ||
      !isRecord(shortcut) ||
      typeof shortcut["key"] !== "string" ||
      shortcut["key"].length === 0 ||
      shortcut["key"].length > MAX_KEYBINDING_VALUE_LENGTH
    )
      throw new PreviewIpcPayloadError(channel, "each entry needs a command and a shortcut key");
    const flag = (name: string) => booleanOf(channel, name, shortcut[name]);
    return {
      command,
      shortcut: {
        key: shortcut["key"],
        metaKey: flag("metaKey"),
        ctrlKey: flag("ctrlKey"),
        shiftKey: flag("shiftKey"),
        altKey: flag("altKey"),
        modKey: flag("modKey"),
      },
    };
  });
};

const MAX_FIND_TEXT_LENGTH = 200;

const decodeFindInPage = (payload: unknown): DesktopPreviewFindInput => {
  const channel = Channels.PREVIEW_FIND_IN_PAGE_CHANNEL;
  const input = record(channel, payload);
  const tabId = tabIdOf(channel, input);
  const text = input["text"];
  if (typeof text !== "string" || text.length === 0 || text.length > MAX_FIND_TEXT_LENGTH)
    throw new PreviewIpcPayloadError(channel, `text must be a non-empty string up to ${MAX_FIND_TEXT_LENGTH} characters`);
  return {
    tabId,
    text,
    forward: booleanOf(channel, "forward", input["forward"]),
    newSession: booleanOf(channel, "newSession", input["newSession"]),
  };
};

const decodeClearData = (channel: string, payload: unknown): DesktopPreviewClearDataInput => {
  if (payload === undefined || payload === null) return {};
  const input = record(channel, payload);
  const environmentId = input["environmentId"];
  if (environmentId !== undefined && (typeof environmentId !== "string" || environmentId.trim().length === 0)) {
    throw new PreviewIpcPayloadError(channel, "environmentId must be a non-empty string");
  }
  const profileId = input["profileId"];
  if (profileId !== undefined && typeof profileId !== "string") {
    throw new PreviewIpcPayloadError(channel, "profileId must be a string");
  }
  const incognito = input["incognito"];
  if (incognito !== undefined && typeof incognito !== "boolean") {
    throw new PreviewIpcPayloadError(channel, "incognito must be a boolean");
  }
  if ((profileId !== undefined || incognito === true) && environmentId === undefined) {
    throw new PreviewIpcPayloadError(channel, "environmentId is required when profileId or incognito is specified");
  }
  const tabNonce = decodeTabNonce(channel, input["tabNonce"]);
  return { environmentId, profileId, incognito, ...(tabNonce !== undefined ? { tabNonce } : {}) };
};

/** An incognito tab's own id (1..256 characters): it selects that tab's in-memory partition. */
const decodeTabNonce = (channel: string, raw: unknown): string | undefined => {
  if (raw === undefined) return undefined;
  if (typeof raw !== "string" || raw.length === 0 || raw.length > 256) {
    throw new PreviewIpcPayloadError(channel, "tabNonce must be a string of 1 to 256 characters");
  }
  return raw;
};

const resolveClearPartitions = async (
  channel: string,
  sessions: PreviewSessionsIpcPort,
  input: DesktopPreviewClearDataInput,
): Promise<ReadonlyArray<string> | undefined> => {
  if (input.profileId === undefined && input.incognito !== true) return undefined;
  const environmentId = input.environmentId;
  if (environmentId === undefined) {
    throw new PreviewIpcPayloadError(
      channel,
      "environmentId is required when profileId or incognito is specified",
    );
  }
  // Register the session first so unopened profiles on disk still get cleared.
  await sessions.getSession({
    environmentId,
    profileId: input.profileId,
    incognito: input.incognito,
    tabNonce: input.tabNonce,
  });
  const scope = resolvePartitionScope(environmentId, input.profileId, input.incognito, input.tabNonce);
  return [scope.partition];
};

const decodeDownloadId = (channel: string, payload: unknown): string => {
  const input = record(channel, payload);
  const downloadId = input["downloadId"];
  if (typeof downloadId !== "string" || downloadId.length === 0 || downloadId.trim() !== downloadId) {
    throw new PreviewIpcPayloadError(channel, "downloadId must be a trimmed, non-empty string");
  }
  return downloadId;
};

/** Resolves the webview partition and preferences for default, named, or incognito browser profiles. */
export const previewWebviewConfig = (input?: {
  readonly environmentId?: string | undefined;
  readonly profileId?: string | undefined;
  readonly incognito?: boolean | undefined;
  readonly tabNonce?: string | undefined;
}): DesktopPreviewWebviewConfig => {
  const scope = resolvePartitionScope(input?.environmentId ?? "default", input?.profileId, input?.incognito, input?.tabNonce);
  return {
    partition: scope.partition,
    webPreferences: PREVIEW_WEBVIEW_PREFERENCES,
    ...(scope.incognito ? { incognito: true } : {}),
  };
};

interface PreviewIpcPorts {
  readonly sessions?: PreviewSessionsIpcPort | undefined;
  readonly downloads?: PreviewDownloadsIpcPort | undefined;
  readonly prompts?: PreviewPromptsIpcPort | undefined;
  /** The person used GOAT's browser controls to open an address (agents navigate through the automation port). */
  readonly onPersonNavigate?: (() => void) | undefined;
}

const handlers = (
  manager: PreviewManager,
  ports: PreviewIpcPorts,
): ReadonlyArray<readonly [channel: string, handle: (payload: unknown) => unknown]> => {
  const tabMethod = (channel: string, invoke: (tabId: string) => Promise<void>) =>
    [channel, (payload: unknown) => invoke(tabIdOf(channel, record(channel, payload)))] as const;
  return [
    [
      Channels.PREVIEW_SET_FORWARDED_SHORTCUTS_CHANNEL,
      (payload) => manager.setForwardedShortcuts(decodeShortcuts(payload)),
    ],
    [
      Channels.PREVIEW_CREATE_TAB_CHANNEL,
      async (payload) => {
        const { tabId, defaults } = decodeCreateTab(payload);
        await manager.createTab(tabId, defaults);
      },
    ],
    tabMethod(Channels.PREVIEW_CLOSE_TAB_CHANNEL, manager.closeTab),
    ...([
      [Channels.PREVIEW_RESERVE_IDLE_CHANNEL, "reserve"],
      [Channels.PREVIEW_BEGIN_IDLE_CHANNEL, "begin"],
      [Channels.PREVIEW_REQUEST_CANCEL_IDLE_CHANNEL, "requestCancel"],
      [Channels.PREVIEW_FINISH_IDLE_CHANNEL, "finish"],
      [Channels.PREVIEW_CANCEL_IDLE_CHANNEL, "cancel"],
      [Channels.PREVIEW_CAPTURE_IDLE_POSTER_CHANNEL, "poster"],
    ] as const).map(([channel, action]) => [channel, (payload: unknown) => {
      const input = record(channel, payload);
      const tabId = tabIdOf(channel, input);
      const version = input["version"];
      if (typeof version !== "number" || !Number.isSafeInteger(version) || version < 1) throw new PreviewIpcPayloadError(channel, "version must be a positive integer");
      if (action === "reserve") {
        const guest = input["guest"];
        if (typeof guest !== "number" || !Number.isSafeInteger(guest) || guest < 1) throw new PreviewIpcPayloadError(channel, "guest must be a positive integer");
        return manager.reserveIdleTabClose(tabId, guest, version);
      }
      const id = input["id"];
      if (typeof id !== "string" || id.length === 0) throw new PreviewIpcPayloadError(channel, "id must be non-empty");
      if (action === "begin") return manager.beginIdleTabCleanup(tabId, id, version);
      if (action === "requestCancel") return manager.requestIdleTabCloseCancel(tabId, id, version);
      if (action === "finish") return manager.finishIdleTabClose(tabId, id, version);
      if (action === "poster") return manager.captureIdleTabPoster(tabId, id, version);
      return manager.cancelIdleTabClose(tabId, id, version);
    }] as const),
    [
      Channels.PREVIEW_REGISTER_WEBVIEW_CHANNEL,
      (payload) => {
        const channel = Channels.PREVIEW_REGISTER_WEBVIEW_CHANNEL;
        const input = record(channel, payload);
        const webContentsId = input["webContentsId"];
        if (typeof webContentsId !== "number" || !Number.isInteger(webContentsId) || webContentsId <= 0)
          throw new PreviewIpcPayloadError(channel, "webContentsId must be a positive integer");
        // reportCaptureDraw only matters for server-driven tabs (v1 DesktopBrowserHost), absent in GOAT 2.
        if (input["reportCaptureDraw"] !== undefined) booleanOf(channel, "reportCaptureDraw", input["reportCaptureDraw"]);
        return manager.registerWebview(tabIdOf(channel, input), webContentsId);
      },
    ],
    [
      Channels.PREVIEW_NAVIGATE_CHANNEL,
      (payload) => {
        const channel = Channels.PREVIEW_NAVIGATE_CHANNEL;
        const input = record(channel, payload);
        if (typeof input["url"] !== "string") throw new PreviewIpcPayloadError(channel, "url must be a string");
        const tabId = tabIdOf(channel, input);
        ports.onPersonNavigate?.();
        return manager.navigate(tabId, input["url"]);
      },
    ],
    tabMethod(Channels.PREVIEW_GO_BACK_CHANNEL, manager.goBack),
    tabMethod(Channels.PREVIEW_GO_FORWARD_CHANNEL, manager.goForward),
    tabMethod(Channels.PREVIEW_REFRESH_CHANNEL, manager.refresh),
    tabMethod(Channels.PREVIEW_STOP_LOADING_CHANNEL, manager.stopLoading),
    tabMethod(Channels.PREVIEW_ZOOM_IN_CHANNEL, manager.zoomIn),
    tabMethod(Channels.PREVIEW_ZOOM_OUT_CHANNEL, manager.zoomOut),
    tabMethod(Channels.PREVIEW_RESET_ZOOM_CHANNEL, manager.resetZoom),
    [
      Channels.PREVIEW_SET_ZOOM_FACTOR_CHANNEL,
      (payload) => {
        const channel = Channels.PREVIEW_SET_ZOOM_FACTOR_CHANNEL;
        const input = record(channel, payload);
        return manager.setZoomFactor(tabIdOf(channel, input), positiveNumber(channel, "zoomFactor", input["zoomFactor"]));
      },
    ],
    tabMethod(Channels.PREVIEW_HARD_RELOAD_CHANNEL, manager.hardReload),
    [
      Channels.PREVIEW_SET_AUDIO_MUTED_CHANNEL,
      (payload) => {
        const channel = Channels.PREVIEW_SET_AUDIO_MUTED_CHANNEL;
        const input = record(channel, payload);
        return manager.setAudioMuted(tabIdOf(channel, input), booleanOf(channel, "audioMuted", input["audioMuted"]));
      },
    ],
    [
      Channels.PREVIEW_SET_COLOR_SCHEME_CHANNEL,
      (payload) => {
        const channel = Channels.PREVIEW_SET_COLOR_SCHEME_CHANNEL;
        const input = record(channel, payload);
        const colorScheme = input["colorScheme"];
        if (typeof colorScheme !== "string" || !COLOR_SCHEMES.has(colorScheme))
          throw new PreviewIpcPayloadError(channel, "colorScheme must be system, light or dark");
        return manager.setColorScheme(tabIdOf(channel, input), colorScheme as DesktopPreviewColorScheme);
      },
    ],
    [
      Channels.PREVIEW_SET_EXPLICIT_HUMAN_TAKEOVER_CHANNEL,
      (payload) => {
        const channel = Channels.PREVIEW_SET_EXPLICIT_HUMAN_TAKEOVER_CHANNEL;
        const input = record(channel, payload);
        return manager.setExplicitHumanTakeover?.(tabIdOf(channel, input), booleanOf(channel, "active", input["active"]));
      },
    ],
    tabMethod(Channels.PREVIEW_OPEN_DEVTOOLS_CHANNEL, manager.openDevTools),
    [
      Channels.PREVIEW_FIND_IN_PAGE_CHANNEL,
      (payload) => manager.findInPage(decodeFindInPage(payload)),
    ],
    tabMethod(Channels.PREVIEW_STOP_FIND_IN_PAGE_CHANNEL, manager.stopFindInPage),
    [
      Channels.PREVIEW_CAPTURE_SCREENSHOT_CHANNEL,
      async (payload) => {
        const channel = Channels.PREVIEW_CAPTURE_SCREENSHOT_CHANNEL;
        const tabId = tabIdOf(channel, record(channel, payload));
        try {
          return await manager.captureScreenshot(tabId);
        } catch (error) {
          return normalizeCaptureFailure(error as Error, "screenshot");
        }
      },
    ],
    [
      Channels.PREVIEW_REVEAL_ARTIFACT_CHANNEL,
      (payload) => manager.revealArtifact(artifactPathOf(Channels.PREVIEW_REVEAL_ARTIFACT_CHANNEL, payload)),
    ],
    [
      Channels.PREVIEW_COPY_ARTIFACT_CHANNEL,
      (payload) => manager.copyArtifactToClipboard(artifactPathOf(Channels.PREVIEW_COPY_ARTIFACT_CHANNEL, payload)),
    ],
    [
      Channels.PREVIEW_RECORDING_START_CHANNEL,
      async (payload) => {
        const channel = Channels.PREVIEW_RECORDING_START_CHANNEL;
        const tabId = tabIdOf(channel, record(channel, payload));
        try {
          await manager.startRecording(tabId);
          return undefined;
        } catch (error) {
          return normalizeCaptureFailure(error as Error, "recording-start");
        }
      },
    ],
    tabMethod(Channels.PREVIEW_RECORDING_STOP_CHANNEL, manager.stopRecording),
    [
      Channels.PREVIEW_RECORDING_SAVE_CHANNEL,
      (payload) => {
        const channel = Channels.PREVIEW_RECORDING_SAVE_CHANNEL;
        const input = record(channel, payload);
        const mimeType = input["mimeType"];
        if (typeof mimeType !== "string" || mimeType.length === 0 || mimeType.trim() !== mimeType)
          throw new PreviewIpcPayloadError(channel, "mimeType must be a trimmed, non-empty string");
        const data = input["data"];
        if (!(data instanceof Uint8Array)) throw new PreviewIpcPayloadError(channel, "data must be a Uint8Array");
        return manager.saveRecording(tabIdOf(channel, input), mimeType, data);
      },
    ],
    [
      Channels.PREVIEW_GET_CONFIG_CHANNEL,
      async (payload) => {
        const channel = Channels.PREVIEW_GET_CONFIG_CHANNEL;
        const input = record(channel, payload);
        const environmentId = input["environmentId"];
        if (typeof environmentId !== "string" || environmentId.trim().length === 0)
          throw new PreviewIpcPayloadError(channel, "environmentId must be a non-empty string");
        const profileId = input["profileId"];
        if (profileId !== undefined && typeof profileId !== "string")
          throw new PreviewIpcPayloadError(channel, "profileId must be a string");
        const incognito = input["incognito"];
        if (incognito !== undefined && typeof incognito !== "boolean")
          throw new PreviewIpcPayloadError(channel, "incognito must be a boolean");
        const tabNonce = decodeTabNonce(channel, input["tabNonce"]);
        // Ensure the partition session and its permission/download/UA handlers exist before `<webview>` attaches.
        await ports.sessions?.getSession({ environmentId, profileId, incognito, tabNonce });
        return previewWebviewConfig({ environmentId, profileId, incognito, tabNonce });
      },
    ],
    [
      Channels.PREVIEW_CLEAR_COOKIES_CHANNEL,
      async (payload) => {
        const channel = Channels.PREVIEW_CLEAR_COOKIES_CHANNEL;
        const input = decodeClearData(channel, payload);
        if (ports.sessions === undefined) return;
        const partitions = await resolveClearPartitions(channel, ports.sessions, input);
        await ports.sessions.clearCookies(partitions);
      },
    ],
    [
      Channels.PREVIEW_SET_COOKIES_CHANNEL,
      async (payload) => {
        const channel = Channels.PREVIEW_SET_COOKIES_CHANNEL;
        if (ports.sessions?.setCookies === undefined) {
          throw new PreviewIpcPayloadError(channel, "cookie session port unavailable");
        }
        const isRegistered = (partition: string): boolean => {
          const okName = ports.sessions?.isPartition ? ports.sessions.isPartition(partition) : true;
          const hasLive = ports.sessions?.getSessionByPartition
            ? ports.sessions.getSessionByPartition(partition) !== undefined
            : true;
          return okName && hasLive;
        };
        let validated;
        try {
          validated = validateSetCookiesPayload(payload, isRegistered);
        } catch (error) {
          throw new PreviewIpcPayloadError(channel, error instanceof Error ? error.message : String(error));
        }
        await ports.sessions.setCookies(validated.partition, validated.cookies);
      },
    ],
    [
      Channels.PREVIEW_CLEAR_CACHE_CHANNEL,
      async (payload) => {
        const channel = Channels.PREVIEW_CLEAR_CACHE_CHANNEL;
        const input = decodeClearData(channel, payload);
        if (ports.sessions === undefined) return;
        const partitions = await resolveClearPartitions(channel, ports.sessions, input);
        await ports.sessions.clearCache(partitions);
      },
    ],
    [
      Channels.PREVIEW_CERT_TRUST_LIST_CHANNEL,
      async (payload) => {
        if (payload !== undefined) {
          throw new PreviewIpcPayloadError(Channels.PREVIEW_CERT_TRUST_LIST_CHANNEL, "expected no payload");
        }
        if (!ports.sessions?.listCertificateApprovals) return [];
        return [...(await ports.sessions.listCertificateApprovals())];
      },
    ],
    [
      Channels.PREVIEW_CERT_TRUST_REVOKE_CHANNEL,
      async (payload) => {
        const channel = Channels.PREVIEW_CERT_TRUST_REVOKE_CHANNEL;
        const input = record(channel, payload);
        const partition = input["partition"];
        const origin = input["origin"];
        const fingerprint = input["fingerprint"];
        if (
          typeof partition !== "string" ||
          partition.trim().length === 0 ||
          typeof origin !== "string" ||
          origin.trim().length === 0 ||
          typeof fingerprint !== "string" ||
          fingerprint.trim().length === 0
        ) {
          throw new PreviewIpcPayloadError(channel, "partition, origin, and fingerprint must be non-empty strings");
        }
        if (!ports.sessions?.revokeCertificateApproval) return false;
        return await ports.sessions.revokeCertificateApproval({ partition, origin, fingerprint });
      },
    ],
    [
      Channels.PREVIEW_CERT_TRUST_REVOKE_ALL_CHANNEL,
      async (payload) => {
        if (payload !== undefined) {
          throw new PreviewIpcPayloadError(Channels.PREVIEW_CERT_TRUST_REVOKE_ALL_CHANNEL, "expected no payload");
        }
        await ports.sessions?.revokeAllCertificateApprovals?.();
      },
    ],
    [
      Channels.PREVIEW_DOWNLOADS_LIST_CHANNEL,
      (payload) => {
        if (payload !== undefined) {
          throw new PreviewIpcPayloadError(Channels.PREVIEW_DOWNLOADS_LIST_CHANNEL, "expected no payload");
        }
        return ports.downloads ? [...ports.downloads.listDownloads()] : [];
      },
    ],
    [
      Channels.PREVIEW_DOWNLOAD_CANCEL_CHANNEL,
      (payload) => {
        const downloadId = decodeDownloadId(Channels.PREVIEW_DOWNLOAD_CANCEL_CHANNEL, payload);
        return ports.downloads ? ports.downloads.cancelDownload(downloadId) : false;
      },
    ],
    [
      Channels.PREVIEW_PROMPT_LIST_CHANNEL,
      (payload) => {
        if (payload !== undefined) {
          throw new PreviewIpcPayloadError(Channels.PREVIEW_PROMPT_LIST_CHANNEL, "expected no payload");
        }
        return ports.prompts ? [...ports.prompts.listPending()] : [];
      },
    ],
    [
      Channels.PREVIEW_PROMPT_RESPOND_CHANNEL,
      (payload) => {
        const channel = Channels.PREVIEW_PROMPT_RESPOND_CHANNEL;
        const input = record(channel, payload);
        const requestId = input["requestId"];
        if (typeof requestId !== "string" || requestId.trim().length === 0) {
          throw new PreviewIpcPayloadError(channel, "requestId must be a non-empty string");
        }
        const accepted = input["accepted"];
        if (typeof accepted !== "boolean") {
          throw new PreviewIpcPayloadError(channel, "accepted must be a boolean");
        }
        const value = input["value"];
        if (value !== undefined && typeof value !== "string") {
          throw new PreviewIpcPayloadError(channel, "value must be a string");
        }
        return ports.prompts
          ? ports.prompts.respond(
              requestId,
              accepted ? { accepted: true, ...(value !== undefined ? { value } : {}) } : { accepted: false },
            )
          : false;
      },
    ],
    ...annotationHandlers(manager, (channel, problem) => new PreviewIpcPayloadError(channel, problem)),
  ];
};

/**
 * v1 DesktopIpc sender rule: the manager's window, in its top frame, plus GOAT 2's own trust check (the
 * app's origin). Returns the reason a sender is refused, or undefined.
 */
export const previewSenderRefusal = (
  event: PreviewIpcEvent,
  manager: Pick<PreviewManager, "mainWindowContents">,
  isTrustedAppFrame: (event: PreviewIpcEvent) => boolean,
): string | undefined => {
  const trusted = manager.mainWindowContents();
  if (trusted === undefined) return "no-main-window";
  try {
    const sender = event.sender;
    if (sender.isDestroyed()) return "sender-destroyed";
    if (sender !== trusted) return "untrusted-window";
    // Electron reports null once the sending frame is gone; a frame still
    // unloading stays non-null but is no longer the current main frame.
    const frame = event.senderFrame;
    if (frame === null || frame === undefined) return "frame-detached";
    if (frame !== sender.mainFrame) return "not-top-frame";
    if (!isTrustedAppFrame(event)) return "not-app-origin";
    return undefined;
  } catch {
    // Electron throws when a sender or window is torn down while being inspected.
    return "sender-destroyed";
  }
};

/** Registers every preview handler; the returned function removes them. */
export const installPreviewIpc = (input: {
  readonly ipcMain: PreviewIpcMain;
  readonly manager: PreviewManager;
  readonly isTrustedAppFrame: (event: PreviewIpcEvent) => boolean;
  readonly sessions?: PreviewSessionsIpcPort | undefined;
  readonly downloads?: PreviewDownloadsIpcPort | undefined;
  readonly prompts?: PreviewPromptsIpcPort | undefined;
  readonly onPersonNavigate?: (() => void) | undefined;
  readonly log?: (line: string) => void;
}): (() => void) => {
  const registered = handlers(input.manager, {
    sessions: input.sessions,
    downloads: input.downloads,
    prompts: input.prompts,
    onPersonNavigate: input.onPersonNavigate,
  });
  for (const [channel, handle] of registered) {
    input.ipcMain.removeHandler(channel);
    input.ipcMain.handle(channel, async (event, payload) => {
      const reason = previewSenderRefusal(event, input.manager, input.isTrustedAppFrame);
      if (reason !== undefined) {
        input.log?.(`preview ipc refused ${channel}: ${reason}`);
        throw new DesktopIpcSenderRefusedError({ channel, reason });
      }
      // getPreviewConfig, captureScreenshot, startRecording (a failure), saveRecording and downloads
      // answer with a value; every other method resolves to undefined (v1 Schema.Void).
      return await handle(payload);
    });
  }
  return () => {
    for (const [channel] of registered) input.ipcMain.removeHandler(channel);
  };
};

/** v1 installPreviewEventForwarding (state changes, open-link requests, recording inputs; GOAT 2 recording private & downloads). */
export const installPreviewEventForwarding = (
  manager: PreviewManager,
  send: (channel: string, ...args: ReadonlyArray<unknown>) => void,
  options?: {
    readonly downloads?: Pick<PreviewDownloadsIpcPort, "onUpdate"> | undefined;
  },
): (() => void) => {
  const offState = manager.subscribeStateChanges((tabId, state) =>
    send(Channels.PREVIEW_STATE_CHANGE_CHANNEL, tabId, state),
  );
  const offOpenLink = manager.subscribeOpenLinks((event) => send(Channels.PREVIEW_OPEN_LINK_CHANNEL, event));
  const offAgentTab = manager.subscribeAgentTabRequests((request) => send(Channels.PREVIEW_AGENT_TAB_CHANNEL, request));
  const offRecordingInput = manager.subscribeRecordingInputs((event) => send(Channels.PREVIEW_RECORDING_INPUT_CHANNEL, event));
  const offRecordingPrivate = manager.subscribeRecordingPrivate((event) =>
    send(Channels.PREVIEW_RECORDING_PRIVATE_CHANNEL, event),
  );
  const offFindResult = manager.subscribeFindResults((event) =>
    send(Channels.PREVIEW_FIND_RESULT_CHANNEL, event),
  );
  const offAnnotation = installAnnotationEventForwarding(manager, send);
  const offDownloadUpdate = options?.downloads?.onUpdate((record) =>
    send(Channels.PREVIEW_DOWNLOAD_UPDATE_CHANNEL, record),
  );
  return () => {
    offState();
    offOpenLink();
    offAgentTab();
    offRecordingInput();
    offRecordingPrivate();
    offFindResult();
    offAnnotation();
    offDownloadUpdate?.();
  };
};
