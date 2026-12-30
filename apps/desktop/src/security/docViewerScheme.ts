// Electron requires scheme registration before ready, so this stays in the boot chunk.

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
