const isEditingShortcut = (
  input: Electron.Input,
  platform: NodeJS.Platform,
): boolean => {
  const isMac = platform === "darwin";
  if (isMac ? !input.meta || input.control : !input.control || input.meta) return false;

  const key = input.key.toLowerCase();
  // Option changes the DOM key for macOS Paste and Match Style (for example, to ◊).
  if (isMac && input.alt && input.shift && input.code === "KeyV") return true;
  if (key === "v" && input.shift) return input.alt === isMac;
  if (input.alt) return false;
  if (key === "z") return !input.shift || platform !== "win32";
  if (input.shift) return false;
  return (
    key === "a" ||
    key === "c" ||
    key === "v" ||
    key === "x" ||
    (key === "y" && platform === "win32")
  );
};

/** Quit, Hide, Hide Others and Minimize of macOS: they belong to the whole app. */
const isAppShortcut = (input: Electron.Input, platform: NodeJS.Platform): boolean => {
  if (platform !== "darwin" || !input.meta || input.control || input.shift) return false;
  return input.alt ? input.code === "KeyH" : ["q", "h", "m"].includes(input.key.toLowerCase());
};

/** The keys that go on from a website to the menu of the app. */
export const isPreviewMenuShortcut = (input: Electron.Input, platform: NodeJS.Platform): boolean =>
  isEditingShortcut(input, platform) || isAppShortcut(input, platform);
