// Connects the login offers to the app: guests as they register, agent activity, and the main window that shows the bar.
import { BrowserLoginOfferBroker, type VaultLoginWriter } from "./BrowserLoginOfferBroker.ts";
import type { PreviewManager } from "./Manager.ts";
import type { DesktopPreviewLoginOffer, DesktopPreviewLoginOfferResponse, DesktopPreviewTabLoginOffer } from "./previewContracts.ts";
import { createSensitiveClipboard, type SensitiveClipboardPorts } from "./sensitiveClipboard.ts";

/** Kept out of IPC_CHANNELS, which loads at startup. */
export const LOGIN_OFFER_CHANNELS = Object.freeze({
  LOGIN_OFFER_COPY_PASSWORD: "goat2:login-offer-copy-password",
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
  readonly app: { on(event: "before-quit" | "will-quit", listener: () => void): unknown };
  readonly platform: string;
  readonly clipboard: SensitiveClipboardPorts["clipboard"];
  readonly createClipboardItem: SensitiveClipboardPorts["createItem"];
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
  const tabs = new Map<string, number>();
  const withTab = (offer: DesktopPreviewLoginOffer): DesktopPreviewTabLoginOffer =>
    ({ ...offer, tabId: [...tabs].find(([, webContentsId]) => webContentsId === offer.webContentsId)?.[0] ?? null });
  const timers = {
    setTimeout: (callback: () => void, delayMs: number): unknown => setTimeout(callback, delayMs).unref(),
    clearTimeout: (handle: unknown): void => clearTimeout(handle as ReturnType<typeof setTimeout> | undefined),
  };
  const broker = new BrowserLoginOfferBroker({
    writer: input.writer,
    isAgentControlled: manager.isAgentControlledWebContents,
    isAgentActive: (webContentsId) => [...agentGuests.values()].includes(webContentsId),
    emit: (event) => {
      const contents = manager.mainWindowContents();
      if (contents && !contents.isDestroyed() && input.isAppUrl(contents.getURL())) contents.send(LOGIN_OFFER_CHANNELS.LOGIN_OFFER_EVENT, event.type === "offer" ? { ...event, offer: withTab(event.offer) } : event);
    },
    log: input.log,
    ...timers,
  });
  const clipboard = createSensitiveClipboard({ platform: input.platform, clipboard: input.clipboard, createItem: input.createClipboardItem, ...timers });
  /** Touch ID where the Mac has it. Without it the Vault's own prompt is the only gate. */
  const confirmPerson = async (reason: string): Promise<boolean> => {
    if (input.platform !== "darwin" || !input.touchId.canPromptTouchID()) return true;
    return input.touchId.promptTouchID(reason).then(() => true, () => false);
  };
  manager.subscribeStateChanges((tabId, { webContentsId, controller, agentActive }) => {
    if (webContentsId === null) tabs.delete(tabId);
    else tabs.set(tabId, webContentsId);
    if (webContentsId === null || (controller !== "agent" && agentActive !== true)) return void agentGuests.delete(tabId);
    agentGuests.set(tabId, webContentsId);
    broker.noteAgent(webContentsId);
  });
  // Thread windows are trusted app windows too, but only the main window shows the browser and its offers.
  const fromMainWindow = (event: Electron.IpcMainInvokeEvent): boolean =>
    input.trustedInvoke(event) && event.sender === manager.mainWindowContents();
  ipcMain.handle(LOGIN_OFFER_CHANNELS.LOGIN_OFFER_LIST, (event) => (fromMainWindow(event) ? broker.list().map(withTab) : []));
  ipcMain.handle(LOGIN_OFFER_CHANNELS.LOGIN_OFFER_RESPOND, (event, payload: unknown) => {
    const request = fromMainWindow(event) ? parseResponse(payload) : null;
    if (request === null) throw new Error("Login offer request refused.");
    return broker.respond(request.offerId, request.response);
  });
  ipcMain.handle(LOGIN_OFFER_CHANNELS.LOGIN_OFFER_UNLOCK, (event, reason: unknown) => {
    if (!fromMainWindow(event) || typeof reason !== "string" || reason.trim() === "") throw new Error("Vault unlock refused.");
    return broker.unlock(() => confirmPerson(reason.slice(0, MAX_REASON_CHARS)));
  });
  ipcMain.handle(LOGIN_OFFER_CHANNELS.LOGIN_OFFER_COPY_PASSWORD, (event, offerId: unknown) =>
    fromMainWindow(event) && typeof offerId === "string" ? broker.lendPassword(offerId, clipboard.copy) : false);
  // The quit waits for the host to stop, which leaves the compare time to finish. A quit can be cancelled, so only will-quit ends the offers.
  input.app.on("before-quit", () => void clipboard.clear());
  input.app.on("will-quit", () => broker.dispose());
  return {
    attachGuest: (webContentsId) => {
      const contents = input.contentsOf(webContentsId);
      if (contents) broker.attachGuest(contents);
    },
  };
}
