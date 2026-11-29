// Lifted from GOAT v1 apps/desktop/src/preview/WebviewPreferences.ts:1-3 @ 916b5ccc1b2 (verbatim).
/** The picker preload runs in its own JavaScript world; PageWorld.ts holds what must run in the page's. */
export const PREVIEW_WEBVIEW_PREFERENCES =
  "contextIsolation=true,sandbox=true,nodeIntegration=false";
