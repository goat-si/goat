// GOAT v1 apps/desktop/src/ipc/channels.ts:14,102-123,134-136,140-142,144,150,165 @ 916b5ccc1b2: the channel values
// the slice-1, 2a and 2b browser uses, unchanged; PREVIEW_RECORDING_PRIVATE_CHANNEL is GOAT 2 (recording.onPrivate).
// preload.cts inlines the same literals (a sandboxed preload can require only electron);
// preview/preloadChannels.test.ts keeps the two equal.
export { MENU_ACTION_CHANNEL } from "./mainChannels.ts";
export const PREVIEW_SET_FORWARDED_SHORTCUTS_CHANNEL = "desktop:preview-set-forwarded-shortcuts";
export const PREVIEW_CREATE_TAB_CHANNEL = "desktop:preview-create-tab";
export const PREVIEW_CLOSE_TAB_CHANNEL = "desktop:preview-close-tab";
export const PREVIEW_RESERVE_IDLE_CHANNEL = "desktop:preview-reserve-idle";
export const PREVIEW_BEGIN_IDLE_CHANNEL = "desktop:preview-begin-idle";
export const PREVIEW_REQUEST_CANCEL_IDLE_CHANNEL = "desktop:preview-request-cancel-idle";
export const PREVIEW_FINISH_IDLE_CHANNEL = "desktop:preview-finish-idle";
export const PREVIEW_CANCEL_IDLE_CHANNEL = "desktop:preview-cancel-idle";
export const PREVIEW_CAPTURE_IDLE_POSTER_CHANNEL = "desktop:preview-capture-idle-poster";
export const PREVIEW_REGISTER_WEBVIEW_CHANNEL = "desktop:preview-register-webview";
export const PREVIEW_NAVIGATE_CHANNEL = "desktop:preview-navigate";
export const PREVIEW_GO_BACK_CHANNEL = "desktop:preview-go-back";
export const PREVIEW_GO_FORWARD_CHANNEL = "desktop:preview-go-forward";
export const PREVIEW_REFRESH_CHANNEL = "desktop:preview-refresh";
export const PREVIEW_STOP_LOADING_CHANNEL = "desktop:preview-stop-loading";
export const PREVIEW_ZOOM_IN_CHANNEL = "desktop:preview-zoom-in";
export const PREVIEW_ZOOM_OUT_CHANNEL = "desktop:preview-zoom-out";
export const PREVIEW_RESET_ZOOM_CHANNEL = "desktop:preview-reset-zoom";
export const PREVIEW_SET_ZOOM_FACTOR_CHANNEL = "desktop:preview-set-zoom-factor";
export const PREVIEW_HARD_RELOAD_CHANNEL = "desktop:preview-hard-reload";
export const PREVIEW_SET_AUDIO_MUTED_CHANNEL = "desktop:preview-set-audio-muted";
export const PREVIEW_SET_COLOR_SCHEME_CHANNEL = "desktop:preview-set-color-scheme";
export const PREVIEW_SET_EXPLICIT_HUMAN_TAKEOVER_CHANNEL = "desktop:preview-set-explicit-human-takeover";
export const PREVIEW_OPEN_DEVTOOLS_CHANNEL = "desktop:preview-open-devtools";
export const PREVIEW_GET_CONFIG_CHANNEL = "desktop:preview-get-config";
export const PREVIEW_STATE_CHANGE_CHANNEL = "desktop:preview-state-change";
export const PREVIEW_OPEN_LINK_CHANNEL = "desktop:preview-open-link";
/** GOAT 2 (automation port, P3-B): main asks the renderer to open or close a thread's agent Browser tab. */
export const PREVIEW_AGENT_TAB_CHANNEL = "desktop:preview-agent-tab";
/** Renderer -> main: whether Goat2BrowserHost has an active onAgentTab listener (#7090). */
export const PREVIEW_AGENT_TAB_READY_CHANNEL = "desktop:preview-agent-tab-ready";
export const PREVIEW_CAPTURE_SCREENSHOT_CHANNEL = "desktop:preview-capture-screenshot";
export const PREVIEW_REVEAL_ARTIFACT_CHANNEL = "desktop:preview-reveal-artifact";
export const PREVIEW_COPY_ARTIFACT_CHANNEL = "desktop:preview-copy-artifact";
export const PREVIEW_RECORDING_START_CHANNEL = "desktop:preview-recording-start";
export const PREVIEW_RECORDING_STOP_CHANNEL = "desktop:preview-recording-stop";
export const PREVIEW_RECORDING_SAVE_CHANNEL = "desktop:preview-recording-save";
export const PREVIEW_RECORDING_INPUT_CHANNEL = "desktop:preview-recording-input";
export const PREVIEW_RECORDING_PRIVATE_CHANNEL = "desktop:preview-recording-private";
export {
  PREVIEW_CREATE_LOCAL_FILE_URL_CHANNEL,
  PREVIEW_PERMISSION_DOCK_READY_CHANNEL,
  PREVIEW_PERMISSION_LIST_CHANNEL,
  PREVIEW_PERMISSION_RESPOND_CHANNEL,
  PREVIEW_PROMPT_READY_CHANNEL,
} from "./mainChannels.ts";
export const PREVIEW_PERMISSION_REQUEST_CHANNEL = "desktop:preview-permission-request";
export const PREVIEW_PERMISSION_SETTLED_CHANNEL = "desktop:preview-permission-settled";
export const PREVIEW_FIND_IN_PAGE_CHANNEL = "desktop:preview-find-in-page";
export const PREVIEW_STOP_FIND_IN_PAGE_CHANNEL = "desktop:preview-stop-find-in-page";
export const PREVIEW_FIND_RESULT_CHANNEL = "desktop:preview-find-result";
export const PREVIEW_START_PICK_CHANNEL = "desktop:preview-start-pick";
export const PREVIEW_CANCEL_PICK_CHANNEL = "desktop:preview-cancel-pick";
export const PREVIEW_SET_ANNOTATION_THEME_CHANNEL = "desktop:preview-set-annotation-theme";
export const PREVIEW_SET_ANNOTATION_SEND_ENABLED_CHANNEL = "desktop:preview-set-annotation-send-enabled";
export const PREVIEW_ANNOTATION_CAPTURED_CHANNEL = "desktop:preview-annotation-captured";
export const PREVIEW_PICK_STATE_CHANNEL = "desktop:preview-pick-state";
export const PREVIEW_CLEAR_COOKIES_CHANNEL = "desktop:preview-clear-cookies";
export const PREVIEW_SET_COOKIES_CHANNEL = "desktop:preview-set-cookies";
export const PREVIEW_CLEAR_CACHE_CHANNEL = "desktop:preview-clear-cache";
export const PREVIEW_CERT_TRUST_LIST_CHANNEL = "desktop:preview-cert-trust-list";
export const PREVIEW_CERT_TRUST_REVOKE_CHANNEL = "desktop:preview-cert-trust-revoke";
export const PREVIEW_CERT_TRUST_REVOKE_ALL_CHANNEL = "desktop:preview-cert-trust-revoke-all";
export const PREVIEW_DOWNLOADS_LIST_CHANNEL = "desktop:preview-downloads-list";
export const PREVIEW_DOWNLOAD_CANCEL_CHANNEL = "desktop:preview-download-cancel";
export const PREVIEW_DOWNLOAD_UPDATE_CHANNEL = "desktop:preview-download-update";
export const PREVIEW_PROMPT_REQUEST_CHANNEL = "desktop:preview-prompt-request";
export const PREVIEW_PROMPT_SETTLED_CHANNEL = "desktop:preview-prompt-settled";
export const PREVIEW_PROMPT_RESPOND_CHANNEL = "desktop:preview-prompt-respond";
export const PREVIEW_PROMPT_LIST_CHANNEL = "desktop:preview-prompt-list";
