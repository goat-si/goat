// What the host may ask of an attached tab, and which of the tab's events it gets back.
// The broker checks the same list of names (crates/goat2-host-screen/src/chrome_bridge/broker_allowlist.rs).

import attachedCdpMethods from "@goat2/browser-core/shared/attachedCdpMethods.json" with { type: "json" };
import type { CommandExecContext } from "./debuggerCommandExec.ts";
import type { AttachedTabRuntime, TabDebuggerState } from "./debuggerPolicy.ts";
import { BridgeOperationError, isRecord, type CommandEffect } from "./protocol.ts";
import { assertSensitiveSurfaceAllowed, classifySensitivePageUrl, isSensitiveSurfaceMutation, sensitiveSurfaceRefusal } from "./sensitiveSurface.ts";

const ALLOWED_METHODS: ReadonlySet<string> = new Set(attachedCdpMethods);

/** A drag carrying files or a URI list drops local files or links on the page (the desktop's lease schema refuses both). */
function dragCarriesFilesOrLinks(params?: Record<string, unknown>): boolean {
  const data = params?.["data"];
  if (!data || typeof data !== "object") return false;
  const record = data as { readonly files?: unknown; readonly items?: unknown };
  if (record.files !== undefined) return true;
  return (
    Array.isArray(record.items) &&
    record.items.some((item: unknown) => {
      const mime = item && typeof item === "object" ? (item as { readonly mimeType?: unknown }).mimeType : undefined;
      return typeof mime === "string" && mime.toLowerCase() === "text/uri-list";
    })
  );
}

const CLIPBOARD_KEYS: ReadonlyMap<number, string> = new Map([[67, "c"], [86, "v"], [88, "x"], [45, "insert"], [46, "delete"]]);

/**
 * Whether an input copies, cuts or pastes. A middle click pastes on Linux and opens links in new tabs elsewhere. Chrome
 * edits by the key code, which follows the layout. The physical key counts only where nothing else names the key.
 */
export function touchesClipboard(method: string, params: Record<string, unknown> = {}): boolean {
  const type = params["type"];
  if (method === "Input.dispatchMouseEvent") {
    if (params["button"] === "middle") return type === "mousePressed" || type === "mouseReleased";
    return type === "mousePressed" && (Number(params["buttons"]) & 4) !== 0;
  }
  if (method !== "Input.dispatchKeyEvent" || (type !== "keyDown" && type !== "rawKeyDown")) return false;
  const commands = Array.isArray(params["commands"]) ? params["commands"] : [];
  if (commands.some((command) => /^(?:copy|cut|paste)/iu.test(String(command)))) return true;
  const modifiers = Number(params["modifiers"]) || 0;
  // Control with Alt is AltGr, which types a character.
  const [isAlt, isControl, isShift] = [(modifiers & 1) !== 0, (modifiers & 3) === 2, (modifiers & 8) !== 0];
  const isCommand = isControl || (modifiers & 4) !== 0;
  const [key, keyCode] = [String(params["key"] ?? ""), Number(params["windowsVirtualKeyCode"]) || 0];
  const isNamed = keyCode !== 0 || (key !== "Unidentified" && /^[!-~]+$/u.test(key));
  const names = [key, CLIPBOARD_KEYS.get(keyCode), isNamed ? "" : String(params["code"] ?? "").replace(/^Key/u, "")];
  return names.some((name) => {
    const pressed = name?.toLowerCase();
    if (pressed === "insert") return !isAlt && (isShift || isControl);
    return pressed === "delete" ? isShift && !isAlt : isCommand && (pressed === "c" || pressed === "v" || pressed === "x");
  });
}

/** Input that starts something on the page. What ends it (a release, a cancelled drag) belongs to any page. */
function startsInput(method: string, params: Record<string, unknown> = {}): boolean {
  if (method === "Input.insertText" || method === "DOM.setFileInputFiles") return true;
  const type = params["type"];
  return method.startsWith("Input.dispatch") && type !== "mouseReleased" && type !== "keyUp" && type !== "dragCancel";
}

/** A command on its way to a page. */
interface PageCall {
  readonly method: string;
  readonly params: Record<string, unknown> | undefined;
  readonly effect: CommandEffect;
  /** The document the host meant, if it knew one. */
  readonly loaderId: string | undefined;
}

/** How often one command looks at a page whose frames keep moving on. */
const MAX_PAGE_LOOKS = 3;

/**
 * Returns a look for secret fields that refuses a command once the page is not the one it was meant for, or not the one
 * looked at before. The host's document counts only when both sides know one.
 */
export function guardPage(
  { api, attachedTabs, humanYield }: Pick<CommandExecContext, "api" | "attachedTabs" | "humanYield">,
  runtime: AttachedTabRuntime,
  url: string | undefined,
  target: ChromeDebuggee,
  { method, params, effect, loaderId }: PageCall,
): () => Promise<void> {
  const documentId = runtime.mainLoaderId;
  const starts = startsInput(method, params);
  const isJudged = starts || (!method.startsWith("Input.") && isSensitiveSurfaceMutation(method, params, effect));
  let lookedAt = -1;
  let looks = 0;
  const assertSame = (): void => {
    const isNamed = starts && loaderId !== undefined && runtime.mainLoaderId !== null;
    const isReplaced = (isNamed && loaderId !== runtime.mainLoaderId) || (isJudged && runtime.navigations !== lookedAt);
    if (attachedTabs.get(runtime.tabId) === runtime && !isReplaced) return;
    const message = "The page changed before the command could be sent. Observe it again.";
    throw new BridgeOperationError({ code: "stale_generation", message, nothingSent: true });
  };
  return async () => {
    // A frame that moves on meanwhile, such as an ad, only needs another look. What ends an input gets just the first.
    while (looks < (isJudged ? MAX_PAGE_LOOKS : 1) && runtime.navigations !== lookedAt && runtime.mainLoaderId === documentId) {
      looks += 1;
      lookedAt = runtime.navigations;
      // The page may have changed its address since the command began, and a frame's session does not show that.
      if (isJudged && runtime.sensitivePage !== null) throw sensitiveSurfaceRefusal(runtime.sensitivePage);
      // An iframe target's id is the id of the frame it holds.
      const frameId = target.sessionId === undefined ? runtime.mainFrameId : (runtime.childSessions.get(target.sessionId)?.targetId ?? null);
      await assertSensitiveSurfaceAllowed((probe, probeParams) => api.sendCommand(target, probe, probeParams), url, method, params, frameId, effect).catch((err: unknown) => {
        // A look fails when a person takes the tab during it, and then that is the reason.
        humanYield.assertCommandAllowed(runtime.tabId, method, params, effect);
        throw err;
      });
    }
    assertSame();
  };
}

/** Whether the host may send this command. Anything not on the list is refused, also methods Chrome adds later. */
export function isAllowedCdpMethod(method: string, params?: Record<string, unknown>): boolean {
  if (!ALLOWED_METHODS.has(method)) return false;
  switch (method) {
    case "Page.createIsolatedWorld":
      // Chrome reads the misspelled name, and later versions may read the other.
      return params?.["grantUniveralAccess"] !== true && params?.["grantUniversalAccess"] !== true;
    case "Input.dispatchDragEvent":
      return !dragCarriesFilesOrLinks(params);
    case "Network.enable":
      return params?.["enableDurableMessages"] !== true;
    default:
      return true;
  }
}

/** Follows the main frame: its document, and whether live frames of it are held back. */
export function trackMainFrame(runtime: AttachedTabRuntime, sessionId: string | undefined, method: string, params: Record<string, unknown>, isBlocked: boolean): void {
  // A page can show another view without loading. A frame that moves to another process sends the last two, and its own
  // navigation may come before anyone listens.
  const isMove = method === "Page.frameNavigated" || method === "Page.navigatedWithinDocument" || method === "Target.attachedToTarget" || (method === "Page.frameDetached" && params["reason"] === "swap");
  if (isMove) runtime.navigations += 1;
  // A picture shows every frame, so a blocked one inside the page counts until the page itself is replaced.
  if (isBlocked && method === "Page.frameNavigated") runtime.isPageBlocked = true;
  if (sessionId !== undefined) return;
  const frame = method === "Page.frameNavigated" && isRecord(params["frame"]) && params["frame"]["parentId"] === undefined ? params["frame"] : null;
  if (frame) {
    runtime.mainLoaderId = typeof frame["loaderId"] === "string" ? frame["loaderId"] : null;
    runtime.isPageBlocked = isBlocked;
  }
  const isSamePage = method === "Page.navigatedWithinDocument" && params["frameId"] === runtime.mainFrameId;
  const url = frame ? frame["url"] : isSamePage ? params["url"] : undefined;
  if (typeof url === "string") runtime.sensitivePage = classifySensitivePageUrl(url);
}

/** A live frame shows whatever the person does, so none leaves once they have the tab. Log entries hold unmasked text. */
export function mayForwardEvent(method: string, runtime: AttachedTabRuntime | undefined, state: TabDebuggerState): boolean {
  if (method === "Log.entryAdded") return false;
  return method !== "Page.screencastFrame" || (runtime !== undefined && state === "attached" && runtime.sensitivePage === null && !runtime.isPageBlocked);
}
