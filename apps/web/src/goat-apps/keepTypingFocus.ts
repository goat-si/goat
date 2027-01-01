// Keeps the keyboard where the person has it. Chromium lets a page focus itself by script for five seconds after the person
// pressed it, also when it is hidden or inert by then, and the next keys of the person would go into the app. The script of
// the page (bootstrap.rs) and appPages.ts prevent that. What still gets through, and an older host's page, loses it here.
const MAY_FOCUS_MS = 5_500;
/** From the keys to the pointer, which rests on the page that is about to be pressed, takes a person longer than this. */
const TYPING_MS = 500;

/** `root` holds the pages of all apps. */
export function keepTypingFocus(root: HTMLElement): () => void {
  const controller = new AbortController();
  const listening = { capture: true, signal: controller.signal };
  let last: HTMLElement | null = null;
  let typedAt = -Infinity;
  const check = () => {
    const page = document.activeElement;
    if (!(page instanceof HTMLIFrameElement) || !root.contains(page)) return;
    // Nobody can give the focus to a page that is not on screen. One beside the person can have it, by a press, by Tab or
    // from a screen reader, but not while they type elsewhere. A tap does not tell the window where it was.
    const mayBePressed = page.matches(":hover") || navigator.maxTouchPoints > 0;
    if (!page.closest("[inert]") && performance.now() - typedAt > (mayBePressed ? TYPING_MS : MAY_FOCUS_MS)) return;
    page.blur();
    if (last?.isConnected) last.focus({ preventScroll: true });
  };
  // Chromium tells of the change first and then names the page as the one with the focus.
  const soon = () => { setTimeout(check); };
  document.addEventListener("focusin", ({ target }) => {
    if (target instanceof HTMLElement && !root.contains(target)) last = target;
    else soon();
  }, listening);
  document.addEventListener("focusout", soon, listening);
  document.addEventListener("keydown", ({ key, ctrlKey, metaKey, altKey }) => {
    if (key === "Tab") typedAt = -Infinity;
    // Commands, also those of a screen reader, are no words.
    else if (!ctrlKey && !metaKey && !altKey && !["Control", "Meta", "Alt", "Shift"].includes(key)) typedAt = performance.now();
  }, listening);
  // Dictation writes without keys. A press that ends a syllable of an input method writes too, and is no typing.
  document.addEventListener("beforeinput", ({ isComposing, inputType }) => {
    if (!isComposing && !inputType.includes("Composition")) typedAt = performance.now();
  }, listening);
  // The pointer comes from elsewhere onto a page, so the person is on the way to it.
  document.addEventListener("pointerover", ({ target }) => { if (target instanceof HTMLIFrameElement && root.contains(target)) typedAt = -Infinity; }, listening);
  window.addEventListener("blur", soon, { signal: controller.signal });
  return () => controller.abort();
}
