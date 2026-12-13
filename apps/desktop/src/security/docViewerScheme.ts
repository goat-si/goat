// The Files panel document viewer's isolated session and in-memory scheme (security/docViewerIsolation.ts). main.ts
// registers the scheme's privileges before Electron's ready event, so this file stays in the boot chunk while the
// isolation itself loads with the other subsystems.

/** Memory-only (no "persist:" prefix): nothing a viewed document does outlives the app run. */
export const DOC_VIEWER_PARTITION = "goat2-doc-viewer-isolated";
export const DOC_VIEWER_SCHEME = "goat2-doc-viewer";
/** goat2-doc-viewer://doc/<128-bit hex id>; the id is the capability, minted per registered document. */
export const DOC_VIEWER_URL_PATTERN = /^goat2-doc-viewer:\/\/doc\/[0-9a-f]{32}$/u;

export const DOC_VIEWER_CUSTOM_SCHEME: Electron.CustomScheme = {
  scheme: DOC_VIEWER_SCHEME,
  privileges: {
    standard: true,
    secure: true,
    supportFetchAPI: false,
    corsEnabled: false,
    stream: false,
    allowServiceWorkers: false,
    bypassCSP: false,
  },
};
