// Keeps the keyboard where the person has it. Chromium lets a page focus itself by script for five seconds after the person
// pressed it, also when it is hidden or inert by then, and the next keys of the person would go into the app. The script of
// the page (bootstrap.rs) and appPages.ts prevent that. What still gets through loses it here.
const MAY_FOCUS_MS = 5_500;
/** A page says within this time that it got the keyboard, and before that, that it was pressed. */
const TOLD_MS = 100;
const TOLD = "goat-app-page-focus";

/** What the script that GOAT puts into a page says of it. "unknown": the page is from an older host and never says anything. */
export function tellPageFocus(page: HTMLIFrameElement, what: "pressed" | "focused" | "unknown"): void {
  page.dispatchEvent(new CustomEvent(TOLD, { bubbles: true, detail: what }));
}

/** `root` holds the pages of all apps. */
export function keepTypingFocus(root: HTMLElement): () => void {
  const controller = new AbortController();
  const listening = { capture: true, signal: controller.signal };
  const pressedAt = new WeakMap<EventTarget, number>();
  let last: HTMLElement | null = null;
  let typedAt = -Infinity;
  /** The page that says it has the keyboard. */
  let arrived: EventTarget | null = null;
  let waiting: ReturnType<typeof setTimeout> | undefined;
  const check = (waited: boolean) => {
    clearTimeout(waiting);
    const page = document.activeElement;
    if (!(page instanceof HTMLIFrameElement) || !root.contains(page)) return;
    // Nobody can give the focus to a page that is not on screen. One beside the person gets it by a press, and by Tab or from
    // a screen reader while they do not type elsewhere. The window itself does not see a press into a page that runs in a
    // process of its own, and can hear of the focus first.
    if (!page.closest("[inert]")) {
      if (performance.now() - typedAt > MAY_FOCUS_MS || (pressedAt.get(page) ?? -Infinity) > typedAt) return;
      if (!waited && arrived !== page) {
        waiting = setTimeout(check, TOLD_MS, true);
        return;
      }
    }
    arrived = null;
    page.blur();
    if (last?.isConnected) last.focus({ preventScroll: true });
  };
  // Chromium tells of the change first and then names the page as the one with the focus.
  const soon = () => { setTimeout(check, 0, false); };
  root.addEventListener(TOLD, (event) => {
    const page = event.target, what = (event as CustomEvent<string>).detail;
    if (!page) return;
    if (what === "focused") {
      arrived = page;
      check(false);
    } else pressedAt.set(page, what === "pressed" ? performance.now() : Infinity);
  }, listening);
  document.addEventListener("focusin", ({ target }) => {
    if (!(target instanceof HTMLElement) || root.contains(target)) return soon();
    last = target;
    arrived = null;
  }, listening);
  document.addEventListener("focusout", soon, listening);
  // The time of the event itself: a busy window hears of a key after the press that followed it.
  document.addEventListener("keydown", ({ key, ctrlKey, metaKey, altKey, timeStamp }) => {
    if (key === "Tab") typedAt = -Infinity;
    // Commands, also those of a screen reader, are no words.
    else if (!ctrlKey && !metaKey && !altKey && !["Control", "Meta", "Alt", "Shift"].includes(key)) typedAt = timeStamp;
  }, listening);
  // Dictation writes without keys. A press that ends a syllable of an input method writes too, and is no typing.
  document.addEventListener("beforeinput", ({ isComposing, inputType, timeStamp }) => {
    if (!isComposing && !inputType.includes("Composition")) typedAt = timeStamp;
  }, listening);
  // Who presses a field is about to type in it.
  document.addEventListener("pointerdown", ({ target, timeStamp }) => {
    if (target instanceof Element && target.closest("input, textarea, [contenteditable]")) typedAt = timeStamp;
  }, listening);
  window.addEventListener("blur", soon, { signal: controller.signal });
  return () => controller.abort();
}
