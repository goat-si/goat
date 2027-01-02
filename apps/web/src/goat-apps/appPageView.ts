// The page of an app in the desktop app, which main draws in a view above this window. Here it is an empty slot with the
// place of the page. The slot says when nothing of GOAT lies over it, and shows a still picture while something does.

import { AGENT_STEP, PAGE_FINISHES, type AgentStep } from "./appBridge.ts";
import { getRenderedAppearance, subscribeRenderedAppearance } from "../hooks/useTheme.ts";
import { observeResize } from "../lib/observeResize.ts";
import { visibleInterval } from "../lib/visibleInterval.ts";

export type AppPageViews = NonNullable<NonNullable<Window["goat2Desktop"]>["appPages"]>;

/** Main takes the page away when it has not heard for a second that its place is free. */
const SAY_AGAIN_MS = 300;
/** How long a command that the person gave from inside the page can take until it moves the focus in GOAT, and how long after
    that the browser can tell that something lies over the page. */
const OPENS_MS = 1_000;
/** Behind the last element of GOAT, Tab leaves the document and comes back at the first one a few milliseconds later. */
const TAB_TAKES_MS = 100;
const PORT = "goat2:app-page-port";
const STEPS: ReadonlySet<string> = new Set<AgentStep>(["stepStarts", "stepEnds", "personActs"]);

interface Request {
  readonly page: string;
  readonly app: string;
  readonly name: string;
  readonly thread: string | null;
  readonly url: string;
  readonly allowForms: boolean;
}

/** What the page needs of the window around it. */
interface Goat {
  readonly attachFrame: (frame: HTMLIFrameElement) => (() => void) | undefined;
  /** The page did not open, or its process is gone. */
  readonly failed: () => void;
  /** The page went away while the person was in it, and nothing in GOAT has the focus. */
  readonly leftNowhere: () => void;
}

/** What the bridge of an iframe needs of it (attachArtifactBridge), for a page that is no part of this document. */
function frameOf(slot: HTMLElement) {
  const source = new MessageChannel().port1;
  const frame = Object.defineProperties(new EventTarget(), { contentWindow: { value: source }, isConnected: { get: () => slot.isConnected } });
  return { frame: frame as unknown as HTMLIFrameElement, source };
}

/** Passes on that the page finishes. `again` is for the moment main knows the page: one that finishes already says so while it is attached. */
function passFinish(views: AppPageViews, page: string, frame: EventTarget) {
  let finishing = false;
  frame.addEventListener(PAGE_FINISHES, (event) => {
    finishing = (event as CustomEvent<boolean>).detail;
    views.finish(page, finishing);
  });
  return { again: () => { if (finishing) views.finish(page, true); } };
}

/** Hands the port of the app, which main sends to this window, to the bridge as an iframe would. */
function takePort(page: string, source: MessagePort, closed: () => void) {
  const onPort = (event: MessageEvent) => {
    const data = event.data as { readonly type?: unknown; readonly page?: unknown; readonly bridges?: unknown } | null;
    if (event.source !== window || data?.type !== PORT || data.page !== page) return;
    event.ports[0]?.addEventListener("close", closed);
    window.dispatchEvent(new MessageEvent("message", { source, origin: "null", data: { type: "goat.bridge.hello", bridges: data.bridges }, ports: [...event.ports] }));
  };
  window.addEventListener("message", onPort);
  return () => window.removeEventListener("message", onPort);
}

/** What opens over GOAT for a moment and gives the focus back when it closes. */
const POPUP = '[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"], [data-slot$="-popup"]';
/** With the layer that they share, which also has what dims GOAT behind them. */
const OPENED = POPUP + ", [data-v1-portal]";

/**
 * How the focus of GOAT's document comes to the slot. Tab goes through it into the page, to its edge. When something that was open
 * gives the focus back, or after a press, the person goes on where they were in the page.
 */
function watchFocus(slot: HTMLElement, { onTab, onReturn, onLeave }: {
  readonly onTab: (backward: boolean) => void;
  readonly onReturn: (isDismissed: boolean) => void;
  /** Something else of GOAT got the focus. */
  readonly onLeave: () => void;
}) {
  let tab: { readonly backward: boolean } | null = null, isOwnMove = false, isComingBack = false, isPress = false, isDismissed = false;
  let tabEnds: ReturnType<typeof setTimeout> | undefined;
  const controller = new AbortController(), early = { capture: true, signal: controller.signal };
  window.addEventListener("pointerdown", ({ target }) => { isDismissed = !(target instanceof Element && target.closest(POPUP)); }, early);
  window.addEventListener("keydown", (event) => {
    isDismissed = event.key === "Escape";
    tab = event.key === "Tab" ? { backward: event.shiftKey } : null;
    clearTimeout(tabEnds);
    tabEnds = setTimeout(() => { tab = null; }, TAB_TAKES_MS);
  }, early);
  slot.addEventListener("pointerdown", () => {
    // The slot can have the focus already, as when a notice lies over the page, and hears of no other one.
    if (document.activeElement === slot) return onReturn(true);
    isPress = true;
    setTimeout(() => { isPress = false; }, 0);
  }, early);
  window.addEventListener("focus", ({ target, relatedTarget: from }) => {
    // When the person presses into GOAT after the page, its window comes back first. Right after that the slot hears that it has
    // the focus, which it had all the time, and only then does the press move it.
    if (!(target instanceof Node)) {
      isComingBack = document.activeElement === slot;
      return;
    }
    const isNews = !isComingBack && !isOwnMove;
    isComingBack = false;
    if (target !== slot) return onLeave();
    if (!isNews) return;
    if (tab) return onTab(tab.backward);
    // A command of the palette moved the focus, and the palette gives it back here only after that. What the person types next
    // is meant for what the command opened, and would go into the app.
    if (!isPress && from instanceof HTMLElement && !from.closest(OPENED)) return from.focus({ preventScroll: true });
    onReturn(isDismissed);
  }, early);
  return {
    move: () => {
      isOwnMove = true;
      slot.focus({ preventScroll: true });
      isOwnMove = false;
    },
    stop: () => controller.abort(),
  };
}

/**
 * The window has no focus while the person types in the page, so no event tells that something of GOAT waits for the keyboard. It
 * does when something else became active a moment ago. GOAT also moves its own focus when nobody is there, for example to the
 * message when a terminal ends, and that is no reason to take the person out of the app later.
 */
function focusMoves(slot: HTMLElement) {
  let active = document.activeElement, movedAt = -Infinity;
  const note = () => {
    if (active === document.activeElement) return;
    active = document.activeElement;
    movedAt = performance.now();
  };
  return {
    note,
    forget: () => {
      note();
      movedAt = -Infinity;
    },
    /** Whether something took the focus since then, or the page is no longer on screen. */
    wantKeyboard: (since: number) => {
      note();
      return slot.closest("[inert]") !== null || (movedAt >= since && active !== document.body && active !== slot);
    },
  };
}

/** The page is laid over its panel by a style, so it can move without a new size. An update holds it, or all of GOAT. */
function watchChanges(slot: HTMLElement, changed: () => void) {
  const changes = new MutationObserver(changed);
  const page = slot.closest(".goat-app-page");
  if (page) changes.observe(page, { attributeFilter: ["style"] });
  for (const held of [document.documentElement, slot.parentElement]) if (held) changes.observe(held, { attributeFilter: ["inert"] });
  return () => changes.disconnect();
}

/** An update holds the page before anything covers it. One that is only out of sight needs no picture. */
function needsPicture(slot: HTMLElement, free: boolean) {
  const held = slot.closest("[inert]");
  return !free || (held !== null && !held.matches(".goat-app-page"));
}
const show = (slot: HTMLElement, picture: string | null) => { slot.style.backgroundImage = picture ? "url(" + picture + ")" : ""; };

export function attachAppPageView(views: AppPageViews, slot: HTMLElement, request: Request, { attachFrame, failed, leftNowhere }: Goat): () => void {
  const { page } = request;
  const { frame, source } = frameOf(slot);
  const finishes = passFinish(views, page, frame);
  const detach = attachFrame(frame);
  let free = false;
  /** An update of GOAT or of the app makes the page inert, and what is typed after that is lost. No view hears of it by itself. */
  const isFree = () => free && slot.closest("[inert]") === null;
  let ended = false;
  let scheme = getRenderedAppearance();
  const moves = focusMoves(slot);
  const isOpening = () => moves.wantKeyboard(performance.now() - OPENS_MS);
  /** Asked once, until the page is free again. */
  let asked = false;
  /** Something of GOAT gave the focus back to the slot, so the person goes on in the page once it is free. */
  let goesBack = false;
  /** The person went into the page, and nothing else of GOAT had the focus since then. */
  let isInside = false;
  const askForPlaceToType = () => {
    if (isInside && [document.body, slot].includes(document.activeElement as HTMLElement)) leftNowhere();
    isInside = false;
  };
  const place = (keyboard = !isFree() && isOpening()) => {
    const { x, y, width, height } = slot.getBoundingClientRect();
    asked = keyboard;
    const isOpen = isFree(), back = goesBack && isOpen && document.activeElement === slot;
    if (isOpen) goesBack = false;
    views.place({ page, rect: { x, y, width, height }, free: isOpen, keyboard, back, scheme });
    // The page that went away under the person leaves them nowhere. An iframe would lose the focus, which GOAT notices by itself.
    if (keyboard && slot.closest("[inert]")) askForPlaceToType();
    if (back) watchMoves();
  };
  // A command of GOAT leaves the page for the window, and what is typed next belongs to what it opened. Waiting until the page
  // counts as covered would give the first letters to the app.
  let looking = 0;
  const watchMoves = () => {
    // Something of GOAT can have acted on the command already, which shows here as moved now.
    const from = performance.now();
    const look = () => {
      // No frame is drawn while the window is minimized, and the next one can come much later.
      if (performance.now() - from > OPENS_MS) return;
      if (moves.wantKeyboard(from)) place(true);
      else looking = requestAnimationFrame(look);
    };
    cancelAnimationFrame(looking);
    look();
  };
  const stopCommands = window.goat2Desktop?.onMenuAction?.(watchMoves);
  /** Main alone knows that the person went into the page. An iframe would have the focus of this document now. */
  let entering: ReturnType<typeof setTimeout> | undefined;
  const enter = (tries: number, active = document.activeElement) => {
    clearTimeout(entering);
    if (document.activeElement !== active) return;
    // Either the document has not heard yet that it lost the focus, or the person is back in GOAT already.
    if (document.hasFocus()) {
      if (tries > 0) entering = setTimeout(enter, 50, tries - 1, active);
      return;
    }
    focus.move();
    goesBack = false;
    isInside = true;
    moves.forget();
  };
  let returning: ReturnType<typeof setTimeout> | undefined;
  const stayOut = () => {
    clearTimeout(returning);
    goesBack = false;
  };
  const focus = watchFocus(slot, {
    onTab: (backward) => { if (free) views.tabIn(page, backward); },
    onReturn: (isDismissed) => {
      const goBack = () => {
        goesBack = true;
        if (free) place();
      };
      stayOut();
      // A command that the person chose can still open something, and what they type until then is not for the app.
      if (isDismissed) goBack();
      else returning = setTimeout(goBack, OPENS_MS);
    },
    onLeave: () => {
      stayOut();
      isInside = false;
    },
  });
  const stopEvents = views.onEvent((event) => {
    if (event.page !== page) return;
    if (event.type === "gone") failed();
    if (event.type === "focus") enter(3);
    if (event.type === "load") frame.dispatchEvent(new Event("load"));
    if (STEPS.has(event.type)) frame.dispatchEvent(new CustomEvent(AGENT_STEP, { detail: event.type }));
    if (event.type === "tabOut") {
      focus.move();
      views.tabOn(page, event.backward);
    }
    if (event.type === "picture" && needsPicture(slot, free)) show(slot, event.picture);
  });
  /** Once the page itself had time to appear over it. */
  const dropPicture = () => setTimeout(() => { if (isFree()) slot.style.backgroundImage = ""; }, 250);
  // Chromium says "visible" only when it can guarantee that nothing lies over the slot, whatever drew it. Anything it
  // does not know counts as covered, and so does no answer.
  const seen = new IntersectionObserver((entries) => {
    const last = entries.at(-1) as (IntersectionObserverEntry & { readonly isVisible?: boolean }) | undefined;
    free = last?.isVisible === true && last.intersectionRatio === 1;
    slot.dataset.free = String(free);
    place();
    if (free) dropPicture();
  }, { threshold: [0, 1], trackVisibility: true, delay: 100 } as IntersectionObserverInit);
  // With a zoom the edges of the slot lie between two pixels. Chromium then sees it end outside the window, or a neighbour over it.
  const inside = document.createElement("div");
  inside.className = "goat-app-view-inside";
  slot.append(inside);
  const stopMoves = observeResize(slot, () => { if (free) place(); });
  const stopChanges = watchChanges(slot, () => {
    if (!free) return;
    place();
    dropPicture();
  });
  const stopSaying = visibleInterval(() => {
    moves.note();
    if (free || (!asked && isOpening())) place();
  }, SAY_AGAIN_MS, { onShow: () => {
    // Nobody knows when it moved while the window was hidden. What opened meanwhile has it now, and wants the keyboard.
    moves.forget();
    if (document.activeElement?.closest(POPUP)) place(true);
    else if (free) place();
  } });
  const stopScheme = subscribeRenderedAppearance(() => {
    scheme = getRenderedAppearance();
    place();
  });
  // Main hears nothing when the process of the app dies. Its bridge closes with it.
  const stopPort = takePort(page, source, () => { if (!ended) failed(); });
  const opened = views.open({ ...request, scheme });
  finishes.again();
  void opened.catch(() => false).then((isOpen) => {
    if (ended) return;
    if (isOpen) seen.observe(inside);
    else failed();
  });
  return () => {
    ended = true;
    cancelAnimationFrame(looking);
    clearTimeout(entering);
    clearTimeout(returning);
    askForPlaceToType();
    stopCommands?.();
    stopSaying();
    seen.disconnect();
    inside.remove();
    stopMoves();
    stopChanges();
    stopEvents();
    stopPort();
    stopScheme();
    focus.stop();
    views.close(page);
    detach?.();
  };
}
