import { useEffect, useRef, type RefObject } from "react";
import { matchesDictationShortcut } from "../voice/dictationShortcut.ts";
import { useVoicePreferences } from "../voice/voicePreferences.ts";

/** The shortcut listens only to key presses inside the composer that holds the voice control. */
const COMPOSER_SCOPE = "[data-chat-composer-form]";
const MODIFIERS = ["altKey", "ctrlKey", "metaKey", "shiftKey"] as const;

/** The one voice control that is recording, however it was started. */
let recording: { readonly rootRef: RefObject<HTMLElement | null>; readonly stop: () => void } | null = null;

interface DictationShortcutTarget {
  readonly rootRef: RefObject<HTMLElement | null>;
  readonly disabled: boolean;
  readonly phase: string;
  readonly start: () => void;
  /** Ends a recording, or drops one whose microphone is still opening. */
  readonly stop: () => void;
}

/** Whether a key press is for this voice control when several composers hold a recording or a transcript. */
export function ownsDictationKey(rootRef: RefObject<HTMLElement | null>, target: EventTarget | null): boolean {
  if (recording !== null) return recording.rootRef === rootRef;
  const composer = target instanceof Element ? target.closest(COMPOSER_SCOPE) : null;
  return composer === null || composer.contains(rootRef.current);
}

/** Focuses the editor a transcript went into, unless the person has moved to another composer by then. */
export function focusAfterDictation(view: { readonly dom: HTMLElement; focus(): void }): void {
  const composer = document.activeElement?.closest(COMPOSER_SCOPE);
  if (!composer || composer.contains(view.dom)) view.focus();
}

/** Hold mode records while the shortcut is down. Toggle mode records from one press to the next. */
export function useDictationShortcut({ rootRef, disabled, phase, start, stop }: DictationShortcutTarget): void {
  const { pushToTalkEnabled, shortcut, shortcutMode } = useVoicePreferences();
  const held = useRef<KeyboardEvent | null>(null);
  // ratchet-allow react-effect-hooks -- Subscribe to the dictation shortcut while Settings › Voice turns it on.
  useEffect(() => {
    if (phase === "starting" || phase === "listening") {
      // Only another control can still own it here: this one's cleanup has run.
      recording?.stop();
      recording = { rootRef, stop };
    }
    // A held shortcut is always released by its key-up or by leaving the window, even when the shortcut was turned
    // off (in another window) or the composer was disabled while it was held.
    const release = () => {
      if (held.current === null) return;
      held.current = null;
      stop();
    };
    const handleUp = (event: KeyboardEvent) => {
      const down = held.current;
      if (down === null) return;
      if (event.code === down.code || MODIFIERS.some((name) => down[name] && !event[name])) release();
    };
    document.addEventListener("keyup", handleUp, true);
    window.addEventListener("blur", release);
    const stopRelease = () => {
      if (recording?.rootRef === rootRef) recording = null;
      document.removeEventListener("keyup", handleUp, true);
      window.removeEventListener("blur", release);
    };
    if (!pushToTalkEnabled || disabled) return stopRelease;
    // The microphone button knows whether the host can transcribe; the shortcut starts only what a click could.
    const microphoneReady = () =>
      rootRef.current?.querySelector("[data-composer-voice-button]")?.getAttribute("data-voice-state") === "ready";
    const handleDown = (event: KeyboardEvent) => {
      const { target } = event;
      if (!(target instanceof HTMLElement) || !matchesDictationShortcut(event, shortcut, navigator.platform)) return;
      // With no key held, the next press ends the recording from anywhere in the window.
      const stops = recording?.rootRef === rootRef && held.current === null;
      if (!stops && rootRef.current?.closest(COMPOSER_SCOPE)?.contains(target) !== true) return;
      // The shortcut belongs to dictation here, so it never types into the prompt.
      event.preventDefault();
      if (event.repeat) return;
      if (stops) {
        // The composer that has the focus must not take the same press as its start.
        event.stopImmediatePropagation();
        stop();
        return;
      }
      if (recording !== null || phase !== "idle" || !microphoneReady()) return;
      if (event.isComposing) {
        // Leaving the field commits the text being composed, so the transcript cannot land inside it.
        target.blur();
        target.focus();
      }
      if (shortcutMode === "hold") held.current = event;
      start();
    };
    document.addEventListener("keydown", handleDown, true);
    return () => {
      document.removeEventListener("keydown", handleDown, true);
      stopRelease();
    };
  }, [pushToTalkEnabled, shortcut, shortcutMode, disabled, phase]);
}
