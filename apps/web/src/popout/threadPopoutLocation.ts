// P15: the thread a desktop popout window shows, from its address (/popout/thread/<encoded thread id>?machine=<node
// id>, apps/desktop/src/window/threadPopoutWindow.ts threadPopoutUrl). Kept apart from the page so main.tsx stays small.
import type { DesktopThreadPopoutRef } from "../env.d.ts";

export const THREAD_POPOUT_PATH_PREFIX = "/popout/thread/";
const BAD_ID = /[\s\u0000-\u001f\u007f/\\?#]/u;

/** The popped-out thread, or null when the address is not a popout's or names no usable thread. */
export function parseThreadPopoutLocation(pathname: string | undefined, search: string | undefined): DesktopThreadPopoutRef | null {
  if (typeof pathname !== "string" || !pathname.startsWith(THREAD_POPOUT_PATH_PREFIX)) return null;
  const encoded = pathname.slice(THREAD_POPOUT_PATH_PREFIX.length);
  if (encoded.length === 0 || encoded.includes("/")) return null;
  let threadId: string;
  try {
    threadId = decodeURIComponent(encoded);
  } catch {
    return null;
  }
  if (threadId === "" || threadId === "." || threadId === ".." || BAD_ID.test(threadId) || threadId.length > 256) return null;
  const machine = new URLSearchParams(search ?? "").get("machine");
  return { threadId, machineId: machine !== null && machine !== "" && !BAD_ID.test(machine) ? machine : null };
}
