// The person in the page of an app: what counts as theirs there, and that they find it again when they come back to GOAT.
import type { BrowserWindow, WebContents, WebContentsView } from "electron";
import { appActionOf } from "../preview/appShortcuts.ts";
import { isModifierOnlyKey } from "../preview/automation/AutomationHandBack.ts";
import { isInputOverCdp, PERSON_ACTS } from "../preview/cdpInput.ts";
import type { AgentPage } from "./pagesForAgents.ts";

export interface PersonPage extends AgentPage {
  readonly view: WebContentsView;
  shown: boolean;
  /** When the person last did something in the page, or came back to it. */
  actedAt: number;
  /** When the person last pressed Tab in the page. */
  tabbedAt: number;
}

/** Shorter than the pause after which an agent may go on (HUMAN_INPUT_IDLE_MS). */
export const STILL_THERE_MS = 300;
/** A page that has not answered by then is asked again. The frame that was asked can be gone. */
const ANSWERS_MS = 2_000;
/** A cursor that somebody left in a text and forgot keeps agents out no longer than this. */
export const FORGOTTEN_MS = 5 * 60_000;
/** Alone it is no act in the page. Command-Tab and the other keys of the system begin with one, and the page gets only that. A key
    without a name can be any, so it counts. */
const isModifier = (key: string) => key !== "" && isModifierOnlyKey(key);
/** Whether the cursor stands in a text of the document that has the focus. */
const IS_IN_TEXT = `(() => {
  let at = document.activeElement;
  while (at && at.shadowRoot && at.shadowRoot.activeElement) at = at.shadowRoot.activeElement;
  if (!at) return false;
  if (at.isContentEditable || at.editContext) return true;
  const textless = ["button", "checkbox", "color", "file", "hidden", "image", "radio", "range", "reset", "submit"];
  const isField = at.tagName === "TEXTAREA" || (at.tagName === "INPUT" && !textless.includes(at.type));
  return isField && !at.disabled && !at.readOnly;
})()`;

/**
 * What the person does in a page counts at once, whatever an agent is doing there. Agents send all of theirs over CDP. A page has
 * one cursor. While that of the person stands in a text, what they type next belongs there, however long they think and also
 * after a look at another program. So they count as acting until they leave the text, or did nothing there for a long time.
 */
export function watchPerson(page: PersonPage, { hasLeft, isKept, overtakes }: {
  readonly hasLeft: () => boolean;
  /** Whether agents are kept out of the page now. */
  readonly isKept: () => boolean;
  /** The person came in between an agent's steps. */
  readonly overtakes: () => void;
}) {
  const contents = page.view.webContents;
  let looking: ReturnType<typeof setInterval> | undefined, askedAt = -Infinity;
  /** What the page said since the person last acted there. */
  let isInText: boolean | undefined;
  const isHere = (kind: "pointer" | "key") => {
    if (page.isAgents) overtakes();
    page.isAgents = false;
    contents.emit(PERSON_ACTS, { kind });
    looking ??= setInterval(look, STILL_THERE_MS);
  };
  const acts = (kind: "pointer" | "key") => {
    page.actedAt = Date.now();
    // An answer from before says nothing about now.
    askedAt = -Infinity;
    isInText = undefined;
    isHere(kind);
  };
  const stop = () => {
    clearInterval(looking);
    looking = undefined;
  };
  // An agent that was let in since has moved the cursor.
  const isOver = () => contents.isDestroyed() || hasLeft() || page.isAgents || Date.now() - page.actedAt > FORGOTTEN_MS;
  const look = () => {
    if (isOver()) return stop();
    const now = Date.now();
    // A busy page answers late. Until then nothing has changed.
    if (now - askedAt < ANSWERS_MS) return isInText !== false && isHere("pointer");
    askedAt = now;
    void Promise.resolve(contents.focusedFrame?.executeJavaScript(IS_IN_TEXT)).catch(() => false).then((answer: unknown) => {
      if (askedAt !== now) return;
      askedAt = -Infinity;
      if (isOver()) return stop();
      isInText = answer === true;
      if (isInText) return looking && isHere("pointer");
      // An app can open a text a moment after the press. Whatever it does while agents are kept out anyway is seen here.
      if (!isKept()) stop();
    });
  };
  // Back from a dialog of GOAT, for example. An agent that was there since has moved the cursor.
  contents.on("focus", () => {
    if (page.isAgents) return;
    // A page that is covered by a notice gets the focus back by itself.
    if (page.shown) page.actedAt = Date.now();
    looking ??= setInterval(look, STILL_THERE_MS);
  });
  /** The key that hid or minimized GOAT, until it goes up. Command can be up before it. */
  let ofProgram: string | undefined;
  contents.on("blur", () => { ofProgram = undefined; });
  contents.on("before-input-event", (_event, input) => {
    if (isInputOverCdp(contents)) return;
    if (input.type === "keyUp" && ofProgram !== undefined && input.code === ofProgram) {
      ofProgram = undefined;
      return;
    }
    // Who hides or minimizes GOAT does nothing in the page. An agent goes on there.
    const isOfProgram = appActionOf(input) !== undefined;
    if (input.type === "keyDown") ofProgram = isOfProgram ? input.code : undefined;
    // macOS shows a key that its input method takes, as every key of a Korean text, only when it goes up.
    const isKey = input.type === "keyDown" ? !isModifier(input.key) : input.type === "keyUp" && input.key.length === 1 && !input.meta;
    if (!isKey || isOfProgram) return;
    if (input.type === "keyDown" && input.key === "Tab") page.tabbedAt = Date.now();
    // Whoever types there has the focus there, as after a press.
    acts("pointer");
    acts("key");
  });
  contents.on("before-mouse-event", (_event, mouse) => {
    if (mouse.type === "mouseDown" && !isInputOverCdp(contents)) acts("pointer");
  });
}

/**
 * Electron gives the focus of a window that comes back to GOAT's own document, also when the person was in a page before. They
 * go on in the page then, unless something of GOAT had the focus or wanted the keyboard since.
 */
export function watchReturns<Page extends PersonPage>(isOpen: (page: Page) => boolean) {
  const last = new WeakMap<WebContents, Page>(), before = new WeakMap<WebContents, Page>();
  const windows = new WeakSet<BrowserWindow>();
  /** Without a page, whichever it is. */
  const forget = (owner: WebContents, page?: Page): void => {
    for (const held of [last, before]) if (!page || held.get(owner) === page) held.delete(owner);
  };
  return {
    watch: (owner: WebContents, win: BrowserWindow): void => {
      if (windows.has(win)) return;
      windows.add(win);
      owner.on("focus", () => last.delete(owner));
      // Whoever comes back with a press into GOAT wants to be there. The press can arrive before the window has the focus.
      owner.on("before-mouse-event", (_event, mouse) => { if (mouse.type === "mouseDown") forget(owner); });
      win.on("blur", () => {
        const page = last.get(owner);
        if (page) before.set(owner, page);
        else before.delete(owner);
      });
      win.on("focus", () => {
        const page = before.get(owner);
        before.delete(owner);
        if (!page || !isOpen(page)) return;
        page.actedAt = Date.now();
        page.view.webContents.focus();
      });
    },
    entered: (page: Page): void => void last.set(page.owner, page),
    forget,
  };
}
