// The isolated local file preview scheme (LocalPreviewProtocol.ts). main.ts registers its privileges before Electron's
// ready event, so it stays in the boot chunk while the protocol handler loads with the browser subsystem.

export const LOCAL_PREVIEW_SCHEME = "goat2-local-preview";
export const LOCAL_PREVIEW_TOKEN_PATTERN = /^[0-9a-f]{48}$/u;

export const LOCAL_PREVIEW_CUSTOM_SCHEME: Electron.CustomScheme = {
  scheme: LOCAL_PREVIEW_SCHEME,
  privileges: {
    standard: true,
    secure: true,
    supportFetchAPI: true,
    corsEnabled: true,
    stream: true,
    allowServiceWorkers: false,
    bypassCSP: false,
  },
};
