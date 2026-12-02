// Surgical IPC handlers and event forwarders for browser element picker & page annotation (S2-15).
import * as Channels from "./channels.ts";
import type { PreviewManager } from "./Manager.ts";
import type {
  DesktopPreviewAnnotationStartOptions,
  DesktopPreviewAnnotationThemeMode,
} from "./previewContracts.ts";

export type PreviewAnnotationPayloadErrorFactory = (channel: string, problem: string) => Error;

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const recordOf = (
  channel: string,
  payload: unknown,
  payloadError: PreviewAnnotationPayloadErrorFactory,
): Record<string, unknown> => {
  if (!isRecord(payload)) throw payloadError(channel, "expected an object");
  return payload;
};

const tabIdOf = (
  channel: string,
  payload: Record<string, unknown>,
  payloadError: PreviewAnnotationPayloadErrorFactory,
): string => {
  const tabId = payload["tabId"];
  if (typeof tabId !== "string" || tabId.length === 0 || tabId.trim() !== tabId) {
    throw payloadError(channel, "tabId must be a trimmed, non-empty string");
  }
  return tabId;
};

const themeOf = (
  channel: string,
  value: unknown,
  payloadError: PreviewAnnotationPayloadErrorFactory,
): DesktopPreviewAnnotationThemeMode => {
  if (value !== "light" && value !== "dark") {
    throw payloadError(channel, "theme must be light or dark");
  }
  return value;
};

const booleanOf = (
  channel: string,
  name: string,
  value: unknown,
  payloadError: PreviewAnnotationPayloadErrorFactory,
): boolean => {
  if (typeof value !== "boolean") {
    throw payloadError(channel, `${name} must be a boolean`);
  }
  return value;
};

export const decodeStartPickPayload = (
  payload: unknown,
  payloadError: PreviewAnnotationPayloadErrorFactory,
): { readonly tabId: string; readonly options: DesktopPreviewAnnotationStartOptions } => {
  const channel = Channels.PREVIEW_START_PICK_CHANNEL;
  const input = recordOf(channel, payload, payloadError);
  const tabId = tabIdOf(channel, input, payloadError);
  const options: {
    theme?: DesktopPreviewAnnotationThemeMode;
    sendEnabled?: boolean;
  } = {};
  if (input["theme"] !== undefined) {
    options.theme = themeOf(channel, input["theme"], payloadError);
  }
  if (input["sendEnabled"] !== undefined) {
    options.sendEnabled = booleanOf(channel, "sendEnabled", input["sendEnabled"], payloadError);
  }
  return { tabId, options };
};

export const annotationHandlers = (
  manager: Pick<
    PreviewManager,
    "startPick" | "cancelPick" | "setAnnotationTheme" | "setAnnotationSendEnabled"
  >,
  payloadError: PreviewAnnotationPayloadErrorFactory,
): ReadonlyArray<readonly [channel: string, handle: (payload: unknown) => unknown]> => [
  [
    Channels.PREVIEW_START_PICK_CHANNEL,
    (payload) => {
      const { tabId, options } = decodeStartPickPayload(payload, payloadError);
      return manager.startPick(tabId, options);
    },
  ],
  [
    Channels.PREVIEW_CANCEL_PICK_CHANNEL,
    (payload) => {
      const channel = Channels.PREVIEW_CANCEL_PICK_CHANNEL;
      const tabId = tabIdOf(channel, recordOf(channel, payload, payloadError), payloadError);
      return manager.cancelPick(tabId);
    },
  ],
  [
    Channels.PREVIEW_SET_ANNOTATION_THEME_CHANNEL,
    (payload) => {
      const channel = Channels.PREVIEW_SET_ANNOTATION_THEME_CHANNEL;
      const input = recordOf(channel, payload, payloadError);
      const tabId = tabIdOf(channel, input, payloadError);
      const theme = themeOf(channel, input["theme"], payloadError);
      return manager.setAnnotationTheme(tabId, theme);
    },
  ],
  [
    Channels.PREVIEW_SET_ANNOTATION_SEND_ENABLED_CHANNEL,
    (payload) => {
      const channel = Channels.PREVIEW_SET_ANNOTATION_SEND_ENABLED_CHANNEL;
      const input = recordOf(channel, payload, payloadError);
      const tabId = tabIdOf(channel, input, payloadError);
      const enabled = booleanOf(channel, "enabled", input["enabled"], payloadError);
      return manager.setAnnotationSendEnabled(tabId, enabled);
    },
  ],
];

export const installAnnotationEventForwarding = (
  manager: Pick<PreviewManager, "subscribeAnnotationCaptured" | "subscribePickState">,
  send: (channel: string, ...args: ReadonlyArray<unknown>) => void,
): (() => void) => {
  const offCaptured = manager.subscribeAnnotationCaptured((event) =>
    send(Channels.PREVIEW_ANNOTATION_CAPTURED_CHANNEL, event),
  );
  const offPickState = manager.subscribePickState((event) =>
    send(Channels.PREVIEW_PICK_STATE_CHANNEL, event),
  );
  return () => {
    offCaptured();
    offPickState();
  };
};
