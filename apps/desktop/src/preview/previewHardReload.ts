// GOAT 2: the browser's hard reload chord for a focused Browser tab page, beside v1's refresh chord
// (previewRefresh.ts). GOAT 1 offered Hard reload only in the More menu (apps/web/src/components/preview/
// PreviewMoreMenu.tsx:94 @ 916b5ccc1b2), so Cmd/Ctrl+Shift+R in a page did nothing there either.
// Cmd+Shift+R on macOS, Ctrl+Shift+R on Windows and Linux. The R key is matched as the keybinding matcher does
// (keybindings.ts shortcutKeyFromEvent): by its letter on a Latin layout, by the physical KeyR key when the layout types
// a non-Latin letter there (the Korean 2-set types ㄱ), so a Dvorak "p" on that key never reloads.
export const isPreviewHardReloadShortcut = (
  input: Pick<Electron.Input, "type" | "key" | "code" | "meta" | "control" | "shift" | "alt">,
  platform: NodeJS.Platform,
): boolean => {
  if (input.type !== "keyDown" || !input.shift || input.alt) return false;
  if (platform === "darwin" ? !input.meta || input.control : !input.control || input.meta) return false;
  const letter = input.key.toLowerCase();
  return /^[a-z]$/u.test(letter) ? letter === "r" : input.code === "KeyR";
};
