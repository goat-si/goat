// Keeps the keyboard where the person has it. Chromium lets a page focus itself by script for five seconds after the person
// pressed it, also when it is hidden or inert by then, and the next keys of the person would go into the app. The script of
// the page (bootstrap.rs) and appPages.ts prevent that. What still gets through loses it here.
import type { KeyboardReport } from "../artifacts/ArtifactFrame.tsx";

const MAY_FOCUS_MS = 5_500;
/** A page says within this time that it got the keyboard, and before that, that it was pressed. */
const TOLD_MS = 100;
const TOLD = "goat-app-page-keyboard";

export function tellKeyboard(page: HTMLIFrameElement, said: KeyboardReport): void {
  page.dispatchEvent(new CustomEvent(TOLD, { bubbles: true, detail: said }));
}

/** `root` holds the pages of all apps. */
export function keepTypingFocus(root: HTMLElement): () => void {
  const controller = new AbortController();
  const listening = { capture: true, signal: controller.signal };
  const pressedAt = new WeakMap<EventTarget, number>(), focusedAt = new WeakMap<EventTarget, number>();
  /** Pages that took the keyboard without a word. They are not waited for again. */
  const silent = new WeakSet<EventTarget>();
  let last: HTMLElement | null = null;
  /** The last key or press of the person in GOAT itself. */
  let usedAt = -Infinity;
  let waiting: ReturnType<typeof setTimeout> | undefined;
  const check = (waited: boolean) => {
    clearTimeout(waiting);
    const page = document.activeElement;
    if (!(page instanceof HTMLIFrameElement) || !root.contains(page)) return;
    // Nobody can give the focus to a page that is not on screen. One beside the person gets it by a press, and by Tab or from
    // a screen reader while they do nothing elsewhere. The window does not see a press into a page that runs in a process of
    // its own, and can hear of the focus first.
    if (!page.closest("[inert]")) {
      const now = performance.now();
      if (now - usedAt > MAY_FOCUS_MS || (pressedAt.get(page) ?? -Infinity) > usedAt) return;
      if (now - (focusedAt.get(page) ?? -Infinity) > TOLD_MS && !silent.has(page)) {
        if (!waited) {
          waiting = setTimeout(check, TOLD_MS, true);
          return;
        }
        silent.add(page);
      }
    }
    focusedAt.delete(page);
    page.blur();
    if (last?.isConnected) last.focus({ preventScroll: true });
  };
  // Chromium tells of the change first and then names the page as the one with the focus.
  const soon = () => { setTimeout(check, 0, false); };
  root.addEventListener(TOLD, (event) => {
    const page = event.target, said = (event as CustomEvent<KeyboardReport>).detail, now = performance.now();
    if (!page) return;
    silent.delete(page);
    if (said === "focus") {
      focusedAt.set(page, now);
      check(false);
    } else pressedAt.set(page, said === null ? Infinity : now - said);
  }, listening);
  document.addEventListener("focusin", ({ target }) => {
    if (!(target instanceof HTMLElement) || root.contains(target)) return soon();
    last = target;
  }, listening);
  document.addEventListener("focusout", soon, listening);
  // The time of the event itself: a busy window hears of a key after the press that followed it.
  document.addEventListener("keydown", ({ key, ctrlKey, metaKey, altKey, timeStamp }) => {
    if (key === "Tab") usedAt = -Infinity;
    // Commands, also those of a screen reader, are no words.
    else if (!ctrlKey && !metaKey && !altKey && !["Control", "Meta", "Alt", "Shift"].includes(key)) usedAt = timeStamp;
  }, listening);
  // Dictation writes without keys. A press that ends a syllable of an input method writes too, and is no typing.
  document.addEventListener("beforeinput", ({ isComposing, inputType, timeStamp }) => {
    if (!isComposing && !inputType.includes("Composition")) usedAt = timeStamp;
  }, listening);
  // Who presses the message is about to type in it. No press into a page comes here.
  document.addEventListener("pointerdown", ({ target, timeStamp }) => { if (!(target instanceof Node && root.contains(target))) usedAt = timeStamp; }, listening);
  window.addEventListener("blur", soon, { signal: controller.signal });
  return () => controller.abort();
}
