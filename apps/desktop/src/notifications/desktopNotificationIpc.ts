// N-2: IPC between the renderer's notification coordinator and the main-process notification service. Clicks reach a
// renderer only after it said it listens (NOTIFICATION_CLICK_READY), so a click during a reload waits for the new page
// (the DEEP_LINK_READY pattern); a click whose renderer is gone goes to another live app window.
import { IPC_CHANNELS } from "../ipcChannels.ts";
import {
  createDesktopNotificationService,
  electronNotificationOptions,
  type DesktopNotificationLike,
  type DesktopNotificationRequest,
} from "./desktopNotificationService.ts";

export { electronNotificationOptions };
import {
  launchDetached,
  openDesktopNotificationSettings,
  probeDesktopNotificationStatus,
  runProbe,
  type Launch,
  type ProbeRun,
} from "./desktopNotificationStatus.ts";
import { createMacNotificationReader, type ReadMacNotifications } from "./macNotificationSettings.ts";

export interface NotificationContents {
  readonly id: number;
  isDestroyed(): boolean;
  getURL(): string;
  send(channel: string, payload: unknown): void;
  on(event: "did-navigate" | "render-process-gone", listener: () => void): unknown;
  on(event: "did-start-navigation", listener: (details?: { readonly isMainFrame?: boolean; readonly isSameDocument?: boolean }) => void): unknown;
  once(event: "destroyed", listener: () => void): unknown;
}
export interface NotificationWindow {
  readonly webContents: NotificationContents;
  isDestroyed(): boolean;
}
interface IpcEvent {
  readonly sender: NotificationContents;
}
export interface NotificationIpcMain {
  handle(channel: string, listener: (event: never, payload: unknown) => unknown): void;
  on(channel: string, listener: (event: never) => void): void;
}
export interface NotificationIpcDeps<W extends NotificationWindow> {
  readonly platform: NodeJS.Platform;
  readonly trusted: (event: never) => boolean;
  readonly create: (request: DesktopNotificationRequest) => DesktopNotificationLike;
  readonly liveAppWindows: () => readonly W[];
  readonly isAppUrl: (url: string) => boolean;
  readonly reveal: (win: W) => void;
  /**
   * P15: brings forward the thread popout showing this thread (the click's cards key) and says whether one did. The
   * main window then stays where it is and its page is not sent to the thread.
   */
  readonly focusThreadWindow?: (threadId: string) => boolean;
  readonly log: (line: string) => void;
  /** N-3: Electron's Notification.isSupported(), the Windows AppUserModelID and the OS URL opener. */
  readonly supported: () => boolean;
  readonly appUserModelId: string;
  readonly openExternal: (url: string) => Promise<void>;
  /** macOS: where the packaged add-on lives; without it the status stays unknown. */
  readonly macAddon?: { readonly isPackaged: boolean; readonly resourcesPath: string };
  /** Test seams; production runs the real programs. */
  readonly run?: ProbeRun;
  readonly launch?: Launch;
  readonly readMac?: ReadMacNotifications;
  readonly currentDesktop?: string;
}
export interface NotificationClick {
  readonly id: string;
  readonly threadId: string;
}

const MAX_QUEUED_CLICKS = 32;
const ID = /^[A-Za-z0-9._:-]{1,128}$/u;

const text = (value: unknown, max: number): string | undefined =>
  typeof value === "string" && value.length <= max ? value : undefined;

/** The renderer's show payload, or null when any field is off. */
export function parseNotificationRequest(raw: unknown): DesktopNotificationRequest | null {
  if (typeof raw !== "object" || raw === null) return null;
  const r = raw as Record<string, unknown>;
  const id = text(r.id, 128);
  const threadId = text(r.threadId, 256);
  const title = text(r.title, 512);
  const body = r.body === undefined ? undefined : text(r.body, 2048);
  const flag = (v: unknown) => v === undefined || typeof v === "boolean";
  if (!id || !ID.test(id) || !threadId || title === undefined || (r.body !== undefined && body === undefined)) return null;
  if (!flag(r.silent) || !flag(r.requireInteraction) || !flag(r.ask)) return null;
  return {
    id,
    threadId,
    title,
    ...(body === undefined ? {} : { body }),
    ...(r.silent === undefined ? {} : { silent: r.silent as boolean }),
    ...(r.requireInteraction === undefined ? {} : { requireInteraction: r.requireInteraction as boolean }),
    ...(r.ask === undefined ? {} : { ask: r.ask as boolean }),
  };
}

export function installDesktopNotificationIpc<W extends NotificationWindow>(ipc: NotificationIpcMain, d: NotificationIpcDeps<W>) {
  const ready = new WeakSet<NotificationContents>();
  const tracked = new WeakSet<NotificationContents>();
  const pending: NotificationClick[] = [];
  const track = (contents: NotificationContents) => {
    if (tracked.has(contents)) return;
    tracked.add(contents);
    const reset = () => ready.delete(contents);
    // A reload stops listening when it starts, not when it commits: clicks in between wait for the new page.
    contents.on("did-start-navigation", (details) => {
      if (details?.isMainFrame !== false && details?.isSameDocument !== true) reset();
    });
    contents.on("did-navigate", reset);
    contents.on("render-process-gone", reset);
    contents.once("destroyed", reset);
  };
  const usable = (c: NotificationContents | undefined): c is NotificationContents =>
    c !== undefined && !c.isDestroyed() && d.isAppUrl(c.getURL()) && ready.has(c);
  const deliver = (click: NotificationClick, ownerId: number) => {
    if (d.focusThreadWindow?.(click.threadId) === true) return;
    const windows = d.liveAppWindows().filter((w) => !w.isDestroyed());
    const owner = windows.find((w) => w.webContents.id === ownerId);
    const target = (owner && usable(owner.webContents) ? owner : undefined) ?? windows.find((w) => usable(w.webContents));
    const shown = target ?? owner ?? windows[0];
    if (shown) d.reveal(shown);
    if (target) {
      target.webContents.send(IPC_CHANNELS.NOTIFICATION_CLICK, click);
      return;
    }
    if (pending.length >= MAX_QUEUED_CLICKS) pending.shift();
    pending.push(click);
  };
  const service = createDesktopNotificationService({
    platform: d.platform,
    create: d.create,
    onClick: (request, ownerId) => deliver({ id: request.id, threadId: request.threadId }, ownerId),
    log: d.log,
  });
  ipc.handle(IPC_CHANNELS.NOTIFICATION_SHOW, (event: IpcEvent, raw) => {
    if (!d.trusted(event as never)) return false;
    const request = parseNotificationRequest(raw);
    if (!request) return false;
    track(event.sender);
    return service.show(request, event.sender.id);
  });
  ipc.handle(IPC_CHANNELS.NOTIFICATION_CLOSE, (event: IpcEvent, id) => {
    if (d.trusted(event as never) && typeof id === "string" && ID.test(id)) service.close(id);
  });
  ipc.handle(IPC_CHANNELS.NOTIFICATION_DISMISS, (event: IpcEvent, raw) => {
    if (!d.trusted(event as never) || typeof raw !== "object" || raw === null) return 0;
    const { threadId, kind } = raw as Record<string, unknown>;
    if (!text(threadId, 256) || (kind !== "ask" && kind !== "other")) return 0;
    return service.dismiss(threadId as string, kind);
  });
  ipc.on(IPC_CHANNELS.NOTIFICATION_CLICK_READY, (event: IpcEvent) => {
    if (!d.trusted(event as never)) return;
    track(event.sender);
    ready.add(event.sender);
    if (!usable(event.sender)) return;
    for (const click of pending.splice(0)) event.sender.send(IPC_CHANNELS.NOTIFICATION_CLICK, click);
  });
  // N-3: Settings › Notifications reads what the OS allows and opens the OS notification settings.
  const currentDesktop = () => d.currentDesktop ?? process.env.XDG_CURRENT_DESKTOP;
  const readMac = d.readMac ?? (d.macAddon ? createMacNotificationReader(d.macAddon) : undefined);
  ipc.handle(IPC_CHANNELS.NOTIFICATION_STATUS, (event: IpcEvent) =>
    d.trusted(event as never)
      ? probeDesktopNotificationStatus({
          platform: d.platform,
          supported: d.supported(),
          appUserModelId: d.appUserModelId,
          currentDesktop: currentDesktop(),
          run: d.run ?? runProbe,
          ...(readMac ? { readMac } : {}),
        })
      : null,
  );
  ipc.handle(IPC_CHANNELS.OPEN_NOTIFICATION_SETTINGS, (event: IpcEvent) =>
    d.trusted(event as never)
      ? openDesktopNotificationSettings({
          platform: d.platform,
          currentDesktop: currentDesktop(),
          openExternal: d.openExternal,
          launch: d.launch ?? launchDetached,
        })
      : false,
  );
  return service;
}
