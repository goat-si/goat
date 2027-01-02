// Popups of websites with unsaved input are asked about before GOAT goes. When it closes them the host has stopped and
// the windows are away, so Cancel would come too late.
import type { ManagedPopupTabRecord } from "./PopupLifecycle.ts";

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

export type Popup = Pick<ManagedPopupTabRecord, "webContents" | "asksPerson" | "reveal">;
/** Why GOAT goes. What somebody agreed to for a quit that they did not finish is no answer to an update. */
type Going = "quit" | "update";
/** Somebody agreed to leave these, and is not asked again when they close. */
const left = { quit: new Set<number>(), update: new Set<number>() };
export const hasLeft = (webContentsId: number): boolean => left.quit.has(webContentsId) || left.update.has(webContentsId);
/** GOAT stays after all. */
export const staysInPopups = (going: Going): void => left[going].clear();

async function holdsBack({ webContents }: Popup): Promise<boolean> {
  let holds = false, timer: ReturnType<typeof setTimeout> | undefined;
  // A page that crashed has no frames any more, and nothing to save.
  const answers = async () => Promise.all(webContents.mainFrame.framesInSubtree.map(async (frame) => {
    if (await frame.executeJavaScript(HOLDS_BACK).catch(() => false) === true) holds = true;
  }));
  await Promise.race([answers().catch(() => undefined), new Promise((late) => { timer = setTimeout(late, ANSWER_MS); })]);
  clearTimeout(timer);
  return holds;
}

type Ask = (popup: Popup) => Promise<boolean>;
let isAsking = false;
async function leave(going: Going, popups: readonly Popup[], ask?: Ask): Promise<boolean> {
  const open = popups.filter(({ webContents, asksPerson }) => !webContents.isDestroyed() && !left[going].has(webContents.id) && asksPerson?.() !== false);
  const held = await Promise.all(open.map(holdsBack));
  for (const popup of open.filter((_, n) => held[n])) {
    const { webContents } = popup;
    if (webContents.isDestroyed()) continue;
    const { id } = webContents;
    isAsking = ask !== undefined;
    const leaves = await ask?.(popup).finally(() => { isAsking = false; });
    // It can close while its question is open.
    if (!leaves && !webContents.isDestroyed()) {
      staysInPopups(going);
      return false;
    }
    left[going].add(id);
  }
  return true;
}

let before: Promise<unknown> = Promise.resolve();
/**
 * False: GOAT stays, and every popup is as it was. Without `ask`, one with unsaved input is enough for that. A quit and an
 * update ask one after the other, and an automatic update does not wait for an answer.
 */
export function leavePopups(going: Going, popups: () => readonly Popup[], ask?: Ask): Promise<boolean> {
  if (!ask && isAsking) return Promise.resolve(false);
  const answer = before.then(() => leave(going, popups(), ask));
  before = answer.catch(() => undefined);
  return answer;
}
