// The page of an app in the desktop app, which main draws in a view above this window. Here it is an empty slot with the
// place of the page. The slot says when nothing of GOAT lies over it, and shows a still picture while something does.

import { observeResize } from "../lib/observeResize.ts";
import { visibleInterval } from "../lib/visibleInterval.ts";

export type AppPageViews = NonNullable<NonNullable<Window["goat2Desktop"]>["appPages"]>;

/** Main takes the page away when it has not heard for a second that its place is free. */
const SAY_AGAIN_MS = 300;
/** How long a command that the person gave from inside the page can take until it moves the focus in GOAT, and how long after
    that the browser can tell that something lies over the page. */
const OPENS_MS = 1_000;
const PORT = "goat2:app-page-port";

interface Request {
  readonly page: string;
  readonly app: string;
  readonly name: string;
  readonly thread: string | null;
  readonly url: string;
  readonly allowForms: boolean;
}

/** What the bridge of an iframe needs of it (attachArtifactBridge), for a page that is no part of this document. */
function frameOf(slot: HTMLElement) {
  const source = new MessageChannel().port1;
  const frame = Object.defineProperties(new EventTarget(), { contentWindow: { value: source }, isConnected: { get: () => slot.isConnected } });
  return { frame: frame as unknown as HTMLIFrameElement, source };
}

export function attachAppPageView(views: AppPageViews, slot: HTMLElement, request: Request, attachFrame: (frame: HTMLIFrameElement) => (() => void) | undefined, failed: () => void = () => {}): () => void {
  const { page } = request;
  const { frame, source } = frameOf(slot);
  const detach = attachFrame(frame);
  let free = false;
  let ended = false;
  // The window has no focus while the person types in the page, so no event tells that something of GOAT waits for the keyboard.
  // It does when something else became active a moment ago. GOAT also moves its own focus when nobody is there, for example to
  // the message when a terminal ends, and that is no reason to take the person out of the app later.
  let active = document.activeElement, movedAt = -Infinity;
  const noteFocus = () => {
    if (active === document.activeElement) return;
    active = document.activeElement;
    movedAt = performance.now();
  };
  const forgetMoves = () => {
    noteFocus();
    movedAt = -Infinity;
  };
  const wantsKeyboard = (since: number) => {
    noteFocus();
    return slot.closest("[inert]") !== null || (movedAt >= since && active !== document.body && active !== slot);
  };
  const isOpening = () => wantsKeyboard(performance.now() - OPENS_MS);
  /** Asked once, until the page is free again. */
  let asked = false;
  /** Something of GOAT gave the focus back to the slot, so the person goes on in the page once it is free. */
  let goesBack = false;
  const place = (keyboard = !free && isOpening()) => {
    const { x, y, width, height } = slot.getBoundingClientRect();
    asked = keyboard;
    const back = goesBack && free && document.activeElement === slot;
    if (free) goesBack = false;
    views.place({ page, rect: { x, y, width, height }, free, keyboard, back });
  };
  // A command of GOAT leaves the page for the window, and what is typed next belongs to what it opened. Waiting until the page
  // counts as covered would give the first letters to the app.
  let looking = 0;
  const onCommand = () => {
    // Something of GOAT can have acted on the command already, which shows here as moved now.
    const from = performance.now();
    const look = () => {
      // No frame is drawn while the window is minimized, and the next one can come much later.
      if (performance.now() - from > OPENS_MS) return;
      if (wantsKeyboard(from)) place(true);
      else looking = requestAnimationFrame(look);
    };
    cancelAnimationFrame(looking);
    look();
  };
  const stopCommands = window.goat2Desktop?.onMenuAction?.(onCommand);
  const onPort = (event: MessageEvent) => {
    const data = event.data as { readonly type?: unknown; readonly page?: unknown; readonly bridges?: unknown } | null;
    if (event.source !== window || data?.type !== PORT || data.page !== page) return;
    // Main hears nothing when the process of the app dies. Its bridge closes with it.
    event.ports[0]?.addEventListener("close", () => { if (!ended) failed(); });
    window.dispatchEvent(new MessageEvent("message", { source, origin: "null", data: { type: "goat.bridge.hello", bridges: data.bridges }, ports: [...event.ports] }));
  };
  // Tab goes through the slot into the page, to its edge. After any other way to the slot, such as a dialog that gives the
  // focus back, the person goes on where they were in the page.
  let isOwnMove = false;
  const focusSlot = () => {
    isOwnMove = true;
    slot.focus({ preventScroll: true });
    isOwnMove = false;
  };
  let tab: { readonly backward: boolean } | null = null;
  const onKey = (event: KeyboardEvent) => {
    if (event.key !== "Tab") return;
    tab = { backward: event.shiftKey };
    setTimeout(() => { tab = null; }, 0);
  };
  const onFocus = () => {
    if (isOwnMove) return;
    if (!tab) goesBack = true;
    else if (free) views.tabIn(page, tab.backward);
    if (goesBack && free) place();
  };
  const stopEvents = views.onEvent((event) => {
    if (event.page !== page) return;
    if (event.type === "gone") failed();
    // Main alone knows that the person went into the page. An iframe would have the focus of this document now.
    if (event.type === "focus") {
      focusSlot();
      goesBack = false;
      forgetMoves();
    }
    if (event.type === "load") frame.dispatchEvent(new Event("load"));
    if (event.type === "tabOut") {
      focusSlot();
      views.tabOn(page, event.backward);
    }
    if (event.type === "picture" && !free) slot.style.backgroundImage = event.picture ? "url(" + event.picture + ")" : "";
  });
  // Chromium says "visible" only when it can guarantee that nothing lies over the slot, whatever drew it. Anything it
  // does not know counts as covered, and so does no answer.
  const seen = new IntersectionObserver((entries) => {
    const last = entries.at(-1) as (IntersectionObserverEntry & { readonly isVisible?: boolean }) | undefined;
    free = last?.isVisible === true && last.intersectionRatio === 1;
    slot.dataset.free = String(free);
    place();
    if (free) setTimeout(() => { if (free) slot.style.backgroundImage = ""; }, 250);
  }, { threshold: [0, 1], trackVisibility: true, delay: 100 } as IntersectionObserverInit);
  const stopMoves = observeResize(slot, () => { if (free) place(); });
  // GOAT lays the page over its panel by this style, so it can move without a new size.
  const moved = new MutationObserver(() => { if (free) place(); });
  const body = slot.closest(".goat-app-page");
  if (body) moved.observe(body, { attributeFilter: ["style"] });
  const stopSaying = visibleInterval(() => {
    noteFocus();
    if (free || (!asked && isOpening())) place();
  }, SAY_AGAIN_MS, { onShow: () => {
    // Nobody knows when it moved while the window was hidden.
    forgetMoves();
    if (free) place();
  } });
  window.addEventListener("message", onPort);
  window.addEventListener("keydown", onKey, true);
  slot.addEventListener("focus", onFocus);
  void views.open(request).catch(() => false).then((isOpen) => {
    if (ended) return;
    if (isOpen) seen.observe(slot);
    else failed();
  });
  return () => {
    ended = true;
    cancelAnimationFrame(looking);
    stopCommands?.();
    stopSaying();
    seen.disconnect();
    stopMoves();
    moved.disconnect();
    stopEvents();
    window.removeEventListener("message", onPort);
    window.removeEventListener("keydown", onKey, true);
    slot.removeEventListener("focus", onFocus);
    views.close(page);
    detach?.();
  };
}
