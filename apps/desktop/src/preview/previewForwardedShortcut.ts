// Which shortcut of GOAT a key pressed in a page is, if it is one.
import { matchesKeybindingShortcut } from "@goat2/client/keybinding-shortcut";
import type { PreviewForwardedShortcut } from "./previewContracts.ts";

type Keys = Parameters<typeof matchesKeybindingShortcut>[0];

export const keysOf = (input: Electron.Input): Keys =>
  ({ key: input.key, code: input.code, metaKey: input.meta, ctrlKey: input.control, shiftKey: input.shift, altKey: input.alt });

/** Ctrl with Alt writes signs on many keyboards outside macOS, and those are text. */
const writesSign = (keys: Keys, platform: NodeJS.Platform): boolean =>
  platform !== "darwin" && keys.ctrlKey && keys.altKey && /^(?:[^a-zA-Z0-9]|Dead)$/u.test(keys.key);

export const findForwardedShortcut = (keys: Keys, among: ReadonlyArray<PreviewForwardedShortcut>, platform: NodeJS.Platform): PreviewForwardedShortcut | undefined =>
  writesSign(keys, platform) ? undefined : among.find(({ shortcut }) => matchesKeybindingShortcut(keys, shortcut, platform === "darwin" ? "MacIntel" : platform));
