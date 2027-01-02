/** What these keys do in the menu of the app on macOS, by the names that the system has for it. */
const ACTIONS: Readonly<Record<string, string>> = { q: "terminate:", h: "hide:", m: "performMiniaturize:" };

export function appActionOf(input: Electron.Input): string | undefined {
  if (input.type !== "keyDown" || !input.meta || input.control || input.shift) return undefined;
  // Option changes the letter (Option-H is ˙).
  if (input.alt) return input.code === "KeyH" ? "hideOtherApplications:" : undefined;
  return ACTIONS[input.key.toLowerCase()];
}

export interface AppShortcutDeps {
  readonly platform: NodeJS.Platform;
  readonly sendAppAction?: (action: string) => void;
}

type KeyListener = (event: Electron.Event, input: Electron.Input) => void;

/**
 * Quit, Hide, Hide Others and Minimize belong to the whole app, so they are taken before a website gets the key. The menu of the app gets
 * a key only after the website, which can keep it for itself. `isForApp` has to say no while an agent sends input to the page, because
 * in a popup its keys come here, too. A press of the person in that moment goes where it did without this.
 */
export const withAppShortcuts = (d: AppShortcutDeps, isForApp: (input: Electron.Input) => boolean, next: KeyListener): KeyListener =>
  (event, input) => {
    const action = d.platform === "darwin" ? appActionOf(input) : undefined;
    if (!action || !d.sendAppAction || !isForApp(input)) return next(event, input);
    event.preventDefault();
    if (!input.isAutoRepeat) d.sendAppAction(action);
  };
