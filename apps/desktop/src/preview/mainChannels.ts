// Subset of preview IPC channels used in the desktop boot chunk (main.ts / mainReady.ts) so the
// remaining 60+ preview channels stay out of the boot chunk (re-exported by ./channels.ts).
export const MENU_ACTION_CHANNEL = "desktop:menu-action";
export const PREVIEW_CREATE_LOCAL_FILE_URL_CHANNEL = "desktop:preview-create-local-file-url";
export const PREVIEW_PERMISSION_RESPOND_CHANNEL = "desktop:preview-permission-respond";
export const PREVIEW_PERMISSION_LIST_CHANNEL = "desktop:preview-permission-list";
export const PREVIEW_PERMISSION_DOCK_READY_CHANNEL = "desktop:preview-permission-dock-ready";
export const PREVIEW_PROMPT_READY_CHANNEL = "desktop:preview-prompt-ready";
