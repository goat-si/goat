// Lifted from GOAT v1 apps/desktop/src/preview/previewRefresh.ts:1-9 @ 916b5ccc1b2 (verbatim).
export const isPreviewRefreshShortcut = (
  input: Electron.Input,
  platform: NodeJS.Platform,
): boolean =>
  input.type === "keyDown" &&
  input.key.toLowerCase() === "r" &&
  (platform === "darwin" ? input.meta && !input.control : input.control && !input.meta) &&
  !input.shift &&
  !input.alt;
