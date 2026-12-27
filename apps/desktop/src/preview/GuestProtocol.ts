// Lifted from GOAT v1 apps/desktop/src/preview/GuestProtocol.ts:1-23 @ 916b5ccc1b2, without the voice-annotation,
// recording pointer/key/controller and passkey channels and guest arguments GOAT 2 never sends.
export const START_PICK_CHANNEL = "preview:start-pick";
export const CANCEL_PICK_CHANNEL = "preview:cancel-pick";
export const ELEMENT_PICKED_CHANNEL = "preview:element-picked";
export const ANNOTATION_CAPTURED_CHANNEL = "preview:annotation-captured";
export const ANNOTATION_THEME_CHANNEL = "preview:annotation-theme";
export const ANNOTATION_SEND_ENABLED_CHANNEL = "preview:annotation-send-enabled";
export const PAGE_UNHANDLED_SHORTCUT_CHANNEL = "preview:page-unhandled-shortcut";
export const HUMAN_INPUT_CHANNEL = "preview:human-input";
// Sent to the hosting <webview> element (ipc-message). The web app mirrors this
// literal in HostedBrowserWebview because it cannot import from the desktop app.
export const POINTER_DOWN_HOST_CHANNEL = "preview:pointer-down";
export const FIRST_PAINT_CHANNEL = "preview:first-paint";
export const REQUEST_PAINT_CHANNEL = "preview:request-paint";
export const RECORDING_CURSOR_CHANNEL = "preview:recording-cursor";
export const RECORDING_INPUT_CHANNEL = "preview:recording-input";
export const THUMB_PRESS_CHANNEL = "preview:thumb-press";
export const PREVIEW_SYNC_PROMPT_CHANNEL = "preview:sync-prompt";
