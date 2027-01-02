// Asks about popups of websites with unsaved input before GOAT goes. When it closes them the host has stopped and the
// windows are away, so Cancel would come too late.
import type { WebContents } from "electron";
import { atMost } from "../finishWindows.ts";

/** A page that takes longer is asked about when it is closed. */
const ANSWER_MS = 1_000;

/** What the browser does before it closes a page: only one that somebody used can hold them back. */
const HOLDS_BACK = `(() => {
  if (!navigator.userActivation?.hasBeenActive) return false;
  const event = document.createEvent("BeforeUnloadEvent");
  event.initEvent("beforeunload", false, true);
  window.dispatchEvent(event);
  return event.defaultPrevented || Boolean(event.returnValue);
})()`;

type PopupContents = Pick<WebContents, "id" | "isDestroyed" | "mainFrame">;

async function holdsBack({ mainFrame }: PopupContents): Promise<boolean> {
  let holds = false;
  await atMost(ANSWER_MS, Promise.all(mainFrame.framesInSubtree.map(async (frame) => {
    if (await frame.executeJavaScript(HOLDS_BACK).catch(() => false) === true) holds = true;
  })));
  return holds;
}

export function createPopupLeave(deps: {
  readonly popups: () => readonly PopupContents[];
  /** Not for one that an agent drives. */
  readonly asksPerson: (webContentsId: number) => boolean;
  readonly ask: (webContentsId: number) => Promise<boolean>;
}) {
  const left = new Set<number>();
  return {
    /** False: GOAT stays, and every popup is as it was. Without asking, one with unsaved input is enough for that. */
    async leave(mayAsk: boolean): Promise<boolean> {
      const open = deps.popups().filter((popup) => !popup.isDestroyed() && !left.has(popup.id) && deps.asksPerson(popup.id));
      const held = await Promise.all(open.map(holdsBack));
      for (const popup of open.filter((_, n) => held[n])) {
        if (popup.isDestroyed()) continue;
        if (!mayAsk || !await deps.ask(popup.id)) {
          left.clear();
          return false;
        }
        left.add(popup.id);
      }
      return true;
    },
    /** GOAT stays after all. The next time somebody is asked again. */
    stay: () => left.clear(),
    hasLeft: (webContentsId: number): boolean => left.has(webContentsId),
  };
}
