// Use physical KeyR for non-Latin input such as Korean ㄱ. On Dvorak that key types p and must not reload.
export const isPreviewHardReloadShortcut = (
  input: Pick<Electron.Input, "type" | "key" | "code" | "meta" | "control" | "shift" | "alt">,
  platform: NodeJS.Platform,
): boolean => {
  if (input.type !== "keyDown" || !input.shift || input.alt) return false;
  if (platform === "darwin" ? !input.meta || input.control : !input.control || input.meta) return false;
  const letter = input.key.toLowerCase();
  return /^[a-z]$/u.test(letter) ? letter === "r" : input.code === "KeyR";
};
