// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/shortcuts/dispatcher.ts @916b5cc. GOAT 2 has no v1 shortcut registry; an observer (the timeline's PageUp/PageDown/Home/End keys) is called for every keydown on the window, which is what v1's dispatcher does for observers.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { isImeComposingEvent } from "../../../ui-state/ime.ts";

export interface CommandScopeOptions {
  /** v1 passes whether a command already handled the key; nothing does in GOAT 2. */
  readonly observe?: (event: KeyboardEvent, consumed: boolean) => void;
}

export function registerCommands(_commands: object, options: CommandScopeOptions = {}): () => void {
  const observe = options.observe;
  if (!observe) return () => {};
  const listener = (event: KeyboardEvent) => {
    if (isImeComposingEvent(event)) return;
    observe(event, false);
  };
  window.addEventListener("keydown", listener);
  return () => window.removeEventListener("keydown", listener);
}
