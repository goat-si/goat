// Each trusted app renderer checks its drafts and freezes input in the same JS task. A separate
// check then freeze would drop a keystroke typed while the other windows were answering.
import type { WebContents } from "electron";
import { finishWindows, goesOn } from "../finishWindows.ts";
import { staysInPopups } from "../preview/leavePopups.ts";

type DraftWindow = Pick<WebContents, "isDestroyed" | "executeJavaScript">;
let nextTicket = 0;
const held = new Map<DraftWindow, number>();

async function run(contents: DraftWindow, script: string): Promise<boolean> {
  if (contents.isDestroyed()) return false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      contents.executeJavaScript(script).then((value: unknown) => value === true),
      new Promise<boolean>((resolve) => { timer = setTimeout(() => resolve(false), 2000); }),
    ]);
  } catch { return false; }
  finally { clearTimeout(timer); }
}

export async function cancelRendererRestart(contents: readonly DraftWindow[]): Promise<void> {
  staysInPopups("update");
  await Promise.all([...new Set([...held.keys(), ...contents])].map(async (target) => {
    const ticket = held.get(target);
    if (ticket === undefined) return;
    goesOn(target);
    held.delete(target);
    await run(target, `(() => {
      const lock = window[Symbol.for("goat2:update-input-lock")];
      if (lock?.ticket === ${ticket}) {
        document.documentElement.inert = lock.inert;
        delete window[Symbol.for("goat2:update-input-lock")];
      }
      return true;
    })()`);
  }));
}

/** `leavesPopups` asks about what somebody typed in the popups of websites, once no draft can stop the update. */
export async function prepareRendererRestart(contents: readonly DraftWindow[], leavesPopups: () => Promise<boolean> = async () => true): Promise<boolean> {
  const deadline = Date.now() + 2000;
  const allowed = await Promise.all(contents.map(async (target) => {
    const ticket = held.get(target) ?? ++nextTicket;
    held.set(target, ticket);
    const accepted = await run(target, `(() => {
      if (Date.now() > ${deadline}) return false;
      const detail = { ready: false };
      const event = new CustomEvent("goat2:before-update-restart", { detail, cancelable: true });
      if (!window.dispatchEvent(event) || !detail.ready) return false;
      const key = Symbol.for("goat2:update-input-lock");
      window[key] = { ticket: ${ticket}, inert: window[key]?.inert ?? document.documentElement.inert };
      document.documentElement.inert = true;
      return true;
    })()`);
    return accepted && held.get(target) === ticket;
  }));
  // It can be cancelled during each wait, and then the windows go on.
  const tickets = contents.map((target) => held.get(target));
  const isHeld = () => contents.every((target, n) => tickets[n] !== undefined && held.get(target) === tickets[n]);
  if (allowed.every(Boolean) && await leavesPopups()) {
    if (!isHeld()) return false;
    // While the host still runs, and once no draft can stop the update any more.
    await finishWindows(contents);
    return isHeld();
  }
  await cancelRendererRestart(contents);
  return false;
}
