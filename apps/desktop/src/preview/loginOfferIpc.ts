// Connects the login offers to the app: guests as they register, agent activity, and the main window that shows the bar.
import { BrowserLoginOfferBroker, type VaultLoginWriter } from "./BrowserLoginOfferBroker.ts";
import type { PreviewManager } from "./Manager.ts";
import type { DesktopPreviewLoginOfferResponse } from "./previewContracts.ts";

/** Kept out of IPC_CHANNELS, which loads at startup. */
export const LOGIN_OFFER_CHANNELS = Object.freeze({
  LOGIN_OFFER_EVENT: "goat2:login-offer-event",
  LOGIN_OFFER_LIST: "goat2:login-offer-list",
  LOGIN_OFFER_RESPOND: "goat2:login-offer-respond",
  LOGIN_OFFER_UNLOCK: "goat2:login-offer-unlock",
});

const MAX_USERNAME_CHARS = 1_024;
const MAX_REASON_CHARS = 200;

const parseResponse = (payload: unknown): { readonly offerId: string; readonly response: DesktopPreviewLoginOfferResponse } | null => {
  const { offerId, response } = (payload ?? {}) as { readonly offerId?: unknown; readonly response?: unknown };
  if (typeof offerId !== "string" || typeof response !== "object" || response === null) return null;
  const { action, username, updateShownFor } = response as Record<string, unknown>;
  if (action === "dismiss") return { offerId, response: { action } };
  if (action !== "save" || (updateShownFor !== null && typeof updateShownFor !== "string")) return null;
  return typeof username === "string" && username.length <= MAX_USERNAME_CHARS ? { offerId, response: { action, username, updateShownFor } } : null;
};

export function installBrowserLoginOffers(input: {
  readonly ipcMain: Pick<Electron.IpcMain, "handle">;
  readonly app: { once(event: "will-quit", listener: () => void): unknown };
  readonly platform: string;
  readonly touchId: Pick<Electron.SystemPreferences, "canPromptTouchID" | "promptTouchID">;
  readonly manager: Pick<PreviewManager, "mainWindowContents" | "subscribeStateChanges" | "isAgentControlledWebContents">;
  readonly trustedInvoke: (event: Electron.IpcMainInvokeEvent) => boolean;
  readonly isAppUrl: (url: string) => boolean;
  readonly contentsOf: (webContentsId: number) => Electron.WebContents | undefined;
  readonly writer: VaultLoginWriter | null;
  readonly log: (line: string) => void;
}): { readonly attachGuest: (webContentsId: number) => void } {
  const { ipcMain, manager } = input;
  const agentGuests = new Map<string, number>();
  const broker = new BrowserLoginOfferBroker({
    writer: input.writer,
    isAgentControlled: manager.isAgentControlledWebContents,
    isAgentActive: (webContentsId) => [...agentGuests.values()].includes(webContentsId),
    emit: (event) => {
      const contents = manager.mainWindowContents();
      if (contents && !contents.isDestroyed() && input.isAppUrl(contents.getURL())) contents.send(LOGIN_OFFER_CHANNELS.LOGIN_OFFER_EVENT, event);
    },
    log: input.log,
    setTimeout: (callback, delayMs) => setTimeout(callback, delayMs).unref(),
    clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout> | undefined),
  });
  /** Touch ID where the Mac has it. Without it the Vault's own prompt is the only gate. */
  const confirmPerson = async (reason: string): Promise<boolean> => {
    if (input.platform !== "darwin" || !input.touchId.canPromptTouchID()) return true;
    return input.touchId.promptTouchID(reason).then(() => true, () => false);
  };
  manager.subscribeStateChanges((tabId, { webContentsId, controller, agentActive }) => {
    if (webContentsId === null || (controller !== "agent" && agentActive !== true)) return void agentGuests.delete(tabId);
    agentGuests.set(tabId, webContentsId);
    broker.noteAgent(webContentsId);
  });
  // Thread windows are trusted app windows too, but only the main window shows the browser and its offers.
  const fromMainWindow = (event: Electron.IpcMainInvokeEvent): boolean =>
    input.trustedInvoke(event) && event.sender === manager.mainWindowContents();
  ipcMain.handle(LOGIN_OFFER_CHANNELS.LOGIN_OFFER_LIST, (event) => (fromMainWindow(event) ? broker.list() : []));
  ipcMain.handle(LOGIN_OFFER_CHANNELS.LOGIN_OFFER_RESPOND, (event, payload: unknown) => {
    const request = fromMainWindow(event) ? parseResponse(payload) : null;
    if (request === null) throw new Error("Login offer request refused.");
    return broker.respond(request.offerId, request.response);
  });
  ipcMain.handle(LOGIN_OFFER_CHANNELS.LOGIN_OFFER_UNLOCK, (event, reason: unknown) => {
    if (!fromMainWindow(event) || typeof reason !== "string" || reason.trim() === "") throw new Error("Vault unlock refused.");
    return broker.unlock(() => confirmPerson(reason.slice(0, MAX_REASON_CHARS)));
  });
  input.app.once("will-quit", () => broker.dispose());
  return {
    attachGuest: (webContentsId) => {
      const contents = input.contentsOf(webContentsId);
      if (contents) broker.attachGuest(contents);
    },
  };
}
