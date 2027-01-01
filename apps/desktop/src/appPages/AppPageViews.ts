// The pages of apps, each in a web contents of its own above GOAT's window. An agent's click there leaves the keyboard of
// the person where it is, which neither an iframe nor a <webview> does. Such a view covers what the window draws, so it
// shows only while the window keeps saying that its rectangle is free.
import { randomBytes } from "node:crypto";
import type { BrowserWindow, IpcMain, IpcMainEvent, Session, WebContents, WebContentsView, WebContentsViewConstructorOptions } from "electron";
import { APP_PAGE_CLOSE, APP_PAGE_EDGE, APP_PAGE_EVENT, APP_PAGE_FINISH, APP_PAGE_HELLO, APP_PAGE_OPEN, APP_PAGE_PLACE, APP_PAGE_PORT, APP_PAGE_TAB_IN, APP_PAGE_TAB_ON } from "./channels.ts";
import { isInputOverCdp, PERSON_ACTS } from "../preview/cdpInput.ts";
import { isImeComposingInput } from "../preview/Input.ts";
import type { PreviewManager } from "../preview/Manager.ts";
import { runtimeTabIdFor } from "../preview/automation/AutomationPortsContract.ts";
import { addressMask, appAddress } from "./appPageAddress.ts";
import { appPageContents } from "./appPageContents.ts";
import { APP_TAB_PREFIX } from "./appPageRelay.ts";
import { guardContents, guardSession, isAppPageUrl } from "./appPageRules.ts";
import type { AppPageEvent, AppPagePlace, AppPageRequest } from "./appPagesPreload.ts";

/** Memory only, and shared with no browser tab and not with GOAT's window. */
export const APP_PAGES_PARTITION = "goat2-app-pages";
/** How long a view stays without the window saying again that the rectangle is free. */
export const FREE_FOR_MS = 1_000;
/** The size of a page that was never on screen. */
const UNSEEN = { width: 1280, height: 800 };

interface Page {
  /** Its place among the pages, and the id of its contents. A window that is gone names neither. */
  readonly key: string;
  readonly contentsId: number;
  readonly request: AppPageRequest;
  readonly owner: WebContents;
  readonly view: WebContentsView;
  /** What the code for agents gets to see of its contents. */
  readonly guest: WebContents;
  readonly shell: string;
  /** The id an agent of its thread reaches it by. */
  readonly tabId: string | null;
  shown: boolean;
  loaded: boolean;
  /** GOAT's window ends it. Another page of the thread, in another window, is the one for agents then. */
  finishing: boolean;
  /** An agent acted there, and the person has not since. */
  isAgents: boolean;
  /** When the person last pressed Tab in the page. */
  tabbedAt: number;
  lease: ReturnType<typeof setTimeout> | undefined;
}

export interface AppPageViewsDeps {
  readonly session: Session;
  /** The address of GOAT's window. The host lets only its origin embed an app, and the app sends its port there. */
  readonly applicationUrl: string;
  readonly ipcMain: IpcMain;
  readonly preload: string;
  readonly makeView: (options: WebContentsViewConstructorOptions) => WebContentsView;
  readonly windowOf: (contents: WebContents) => BrowserWindow | null;
  readonly trustedInvoke: (event: { readonly sender: WebContents; readonly senderFrame: Electron.WebFrameMain | null }) => boolean;
  /** Makes what lets an agent work in the pages. */
  readonly manage: (guestOf: (webContentsId: number) => WebContents | undefined) => Pick<PreviewManager, "setMainWindow" | "createTab" | "registerWebview" | "closeTab" | "setZoomFactor" | "passShortcut">;
  readonly log: (line: string) => void;
}

/** Only whole pixels inside both rectangles, so that no edge of a page reaches beside its panel. */
export function clipToWindow(rect: AppPagePlace["rect"], zoom: number, size: { readonly width: number; readonly height: number }) {
  const left = Math.max(0, Math.ceil(rect.x * zoom)), top = Math.max(0, Math.ceil(rect.y * zoom));
  const right = Math.min(size.width, Math.floor((rect.x + rect.width) * zoom)), bottom = Math.min(size.height, Math.floor((rect.y + rect.height) * zoom));
  return right > left && bottom > top ? { x: left, y: top, width: right - left, height: bottom - top } : null;
}

/** The longest that a page counts as busy with one step of an agent. */
const STEP_MS = 16_000;
/** How long after the person's Tab the page can say that it has left the app. */
const TAB_TAKES_MS = 1_000;

/** Whether the person types in the page now. On macOS, moving the focus in a window behind another program would raise it. */
function hasKeyboard(deps: AppPageViewsDeps, { view, owner }: Page) {
  return !owner.isDestroyed() && view.webContents.isFocused() && deps.windowOf(owner)?.isFocused() === true;
}

const isInFront = ({ shown, view }: Page) => shown && view.webContents.isFocused();

/** After a dialog, for example. Never out of another program or another page. */
function goBackInto({ owner, view }: Page, win: BrowserWindow) {
  if (owner.isFocused() && win.isFocused()) view.webContents.focus();
}

/** What the person does in a page counts at once, whatever an agent is doing there. Agents send all of theirs over CDP. */
function watchPerson(page: Page, overtakes: () => void) {
  const contents = page.view.webContents;
  const acts = (kind: "pointer" | "key") => {
    if (page.isAgents) overtakes();
    page.isAgents = false;
    contents.emit(PERSON_ACTS, { kind });
  };
  contents.on("before-input-event", (_event, input) => {
    if (input.type !== "keyDown" || isInputOverCdp(contents)) return;
    if (input.key === "Tab") page.tabbedAt = Date.now();
    // Whoever types there has the focus there, as after a press.
    acts("pointer");
    acts("key");
  });
  contents.on("before-mouse-event", (_event, mouse) => {
    if (mouse.type === "mouseDown" && !isInputOverCdp(contents)) acts("pointer");
  });
}

/** GOAT's shortcuts work in every page, also where no agent can be, such as the full tab. */
function passShortcuts({ guest, view: { webContents } }: Page, agents: Pick<PreviewManager, "passShortcut">) {
  webContents.on("before-input-event", (event, input) => {
    const isText = !input.meta && !input.control && isImeComposingInput(input);
    if (!isText && !isInputOverCdp(webContents)) agents.passShortcut(event, input, guest);
  });
}

/** A page has the zoom of GOAT's window. The code for agents has to know it of a page that they can reach. */
function zoomAs({ tabId, view: { webContents } }: Page, zoom: number, forAgents: (tabId: string, zoom: number) => Promise<void>) {
  if (Math.abs(webContents.getZoomFactor() - zoom) <= 0.001) return;
  if (tabId === null) webContents.setZoomFactor(zoom);
  else void forAgents(tabId, zoom);
}

/** From where the focus is to the next place of that document, as the person's own Tab goes. */
function pressTab(contents: WebContents, backward: boolean) {
  for (const type of ["keyDown", "keyUp"] as const) contents.sendInputEvent({ type, keyCode: "Tab", modifiers: backward ? ["shift"] : [] });
}

interface Pages {
  readonly open: (owner: WebContents, request: AppPageRequest) => Promise<boolean>;
  readonly end: (page: Page) => void;
  readonly place: (owner: WebContents, to: AppPagePlace) => void;
  readonly finish: (page: Page, finishing: boolean) => void;
  readonly tell: (page: Page, event: AppPageEvent) => void;
  readonly pageOf: (owner: WebContents, id: string) => Page | undefined;
  /** By the contents that the page itself runs in. */
  readonly pageAround: (contents: WebContents) => Page | undefined;
}

/** GOAT's window speaks for its own pages only, and the document around an app for that app only. */
function listen({ ipcMain, trustedInvoke }: AppPageViewsDeps, pages: Pages) {
  ipcMain.handle(APP_PAGE_OPEN, (event, request: AppPageRequest) => (trustedInvoke(event) ? pages.open(event.sender, request) : false));
  ipcMain.on(APP_PAGE_CLOSE, (event: IpcMainEvent, id: string) => {
    const page = trustedInvoke(event) ? pages.pageOf(event.sender, id) : undefined;
    if (page) pages.end(page);
  });
  ipcMain.on(APP_PAGE_PLACE, (event: IpcMainEvent, to: AppPagePlace) => {
    if (trustedInvoke(event)) pages.place(event.sender, to);
  });
  ipcMain.on(APP_PAGE_FINISH, (event: IpcMainEvent, id: string, finishing: boolean) => {
    const page = trustedInvoke(event) ? pages.pageOf(event.sender, id) : undefined;
    if (page) pages.finish(page, finishing === true);
  });
  /** The page that a message came from, if GOAT's own document around the app sent it. */
  const shellOf = (event: IpcMainEvent): Page | undefined => {
    const page = pages.pageAround(event.sender);
    const isShell = page !== undefined && event.senderFrame === event.sender.mainFrame && event.senderFrame?.url === page.shell;
    return isShell && !page.owner.isDestroyed() ? page : undefined;
  };
  ipcMain.on(APP_PAGE_TAB_IN, (event: IpcMainEvent, id: string, backward: boolean) => {
    const page = trustedInvoke(event) ? pages.pageOf(event.sender, id) : undefined;
    if (!page?.shown || !page.owner.isFocused()) return;
    page.view.webContents.focus();
    page.view.webContents.send(APP_PAGE_TAB_IN, backward === true);
  });
  ipcMain.on(APP_PAGE_TAB_ON, (event: IpcMainEvent, id: string, backward: boolean) => {
    if (trustedInvoke(event) && pages.pageOf(event.sender, id) && event.sender.isFocused()) pressTab(event.sender, backward === true);
  });
  ipcMain.on(APP_PAGE_EDGE, (event: IpcMainEvent, at: { readonly way: "in" | "out"; readonly backward: boolean }) => {
    const page = shellOf(event);
    if (!page || !event.sender.isFocused()) return;
    if (at.way === "in") return pressTab(event.sender, at.backward);
    // An agent's Tab gets here too, and must not move the person.
    if (Date.now() - page.tabbedAt > TAB_TAKES_MS) return;
    page.tabbedAt = 0;
    page.owner.focus();
    pages.tell(page, { page: page.request.page, type: "tabOut", backward: at.backward });
  });
  ipcMain.on(APP_PAGE_HELLO, (event: IpcMainEvent, hello: { readonly bridges: readonly string[] }) => {
    const page = shellOf(event);
    if (!page) return event.ports.forEach((port) => port.close());
    page.owner.postMessage(APP_PAGE_PORT, { page: page.request.page, bridges: hello.bridges }, event.ports);
  });
}

export function createAppPageViews(deps: AppPageViewsDeps) {
  const { session } = deps;
  // Not URL.origin, which Node gives as "null" for a scheme of our own. This session serves nothing else there.
  const { protocol, host } = new URL(deps.applicationUrl);
  const shellOrigin = protocol + "//" + host;
  const pages = new Map<string, Page>();
  const byContents = new Map<number, Page>();
  const byTab = new Map<string, Page>();
  let agentWindow: BrowserWindow | undefined;
  const agents = deps.manage((id) => byContents.get(id)?.guest);
  const failed = (what: string) => (error: unknown) => deps.log("app page: " + what + " failed: " + String(error));
  const keyOf = (owner: WebContents, page: string) => owner.id + ":" + page;
  const tell = (page: Page, event: AppPageEvent) => {
    if (!page.owner.isDestroyed()) page.owner.send(APP_PAGE_EVENT, event);
  };

  guardSession(session, protocol.slice(0, -1), (id) => byContents.get(id), () => byContents.values());

  const hide = (page: Page) => {
    clearTimeout(page.lease);
    page.lease = undefined;
    if (!page.shown) return;
    page.shown = false;
    const { webContents: contents } = page.view;
    const typesHere = hasKeyboard(deps, page);
    page.view.setVisible(false);
    // Nobody has the keyboard after that. Who types in the app goes on through a notice that covers it for a moment.
    if (typesHere) contents.focus();
  };
  /** What the page looked like, for the window to show in its place. It never touches the disk. */
  const sendPicture = async (page: Page) => {
    const taken = await page.view.webContents.capturePage(undefined, { stayHidden: true }).catch(() => null);
    if (!page.shown) tell(page, { page: page.request.page, type: "picture", picture: taken && !taken.isEmpty() ? taken.toDataURL() : null });
  };
  /** Two windows can show one thread. Its agent works in the page that opened last and goes on. */
  const bindLatest = async (tabId: string): Promise<void> => {
    const ofTab = [...pages.values()].filter((each) => each.tabId === tabId && each.loaded);
    const page = ofTab.findLast(({ finishing }) => !finishing) ?? ofTab.at(-1);
    const bound = byTab.get(tabId);
    if (bound === page) return;
    if (bound) {
      byTab.delete(tabId);
      await agents.closeTab(tabId).catch(failed("letting go of a page"));
      return bindLatest(tabId);
    }
    const win = !page || page.owner.isDestroyed() ? null : deps.windowOf(page.owner);
    if (!page || !win) return;
    byTab.set(tabId, page);
    if (win !== agentWindow) agents.setMainWindow(win);
    agentWindow = win;
    await agents.createTab(tabId, { zoomFactor: page.owner.getZoomFactor() }).then(() => agents.registerWebview(tabId, page.guest.id)).catch(failed("opening a page for agents"));
  };
  /** One after the other, or the tab of one page could close that of the next. */
  let binding = Promise.resolve();
  const bind = ({ tabId }: Page) => {
    if (tabId !== null) binding = binding.then(() => bindLatest(tabId)).catch(failed("finding the page for agents"));
  };
  const finish = (page: Page, finishing: boolean) => {
    page.finishing = finishing;
    bind(page);
  };
  const end = (page: Page) => {
    hide(page);
    if (hasKeyboard(deps, page)) page.owner.focus();
    pages.delete(page.key);
    bind(page);
    byContents.delete(page.contentsId);
    const win = page.owner.isDestroyed() ? null : deps.windowOf(page.owner);
    win?.contentView.removeChildView(page.view);
    page.view.webContents.close();
  };

  /** An iframe ends with the document around it. So do these, when GOAT's window loads again, crashes or closes. */
  const watched = new WeakSet<WebContents>();
  const endWithWindow = (owner: WebContents) => {
    if (watched.has(owner)) return;
    watched.add(owner);
    const endAll = () => [...pages.values()].filter((page) => page.owner === owner).forEach(end);
    owner.on("destroyed", endAll);
    owner.on("render-process-gone", endAll);
    owner.on("did-navigate", endAll);
  };

  const open = async (owner: WebContents, request: AppPageRequest): Promise<boolean> => {
    const win = deps.windowOf(owner);
    if (!win || !isAppPageUrl(request.url)) return false;
    const key = keyOf(owner, request.page);
    const old = pages.get(key);
    if (old) end(old);
    const view = deps.makeView({ webPreferences: { session, preload: deps.preload, sandbox: true, contextIsolation: true, nodeIntegration: false, nodeIntegrationInSubFrames: false, webSecurity: true, webviewTag: false, navigateOnDragDrop: false, focusOnNavigation: false, backgroundThrottling: false, spellcheck: false } });
    const contents = view.webContents;
    const url = appAddress(request.app);
    const mask = addressMask([shellOrigin + "/app-page", new URL(request.url).origin + "/"], url);
    const guest = appPageContents(contents, { owner, url, title: request.name, mask });
    const page: Page = { key, contentsId: contents.id, request, owner, view, guest, shell: shellOrigin + "/app-page?" + randomBytes(16).toString("hex"), tabId: request.thread === null ? null : runtimeTabIdFor(request.thread, APP_TAB_PREFIX + request.app), shown: false, loaded: false, finishing: false, isAgents: false, tabbedAt: 0, lease: undefined };
    pages.set(key, page);
    byContents.set(contents.id, page);
    guardContents(contents, request.url);
    watchPerson(page, () => tell(page, { page: request.page, type: "personActs" }));
    passShortcuts(page, agents);
    endWithWindow(owner);
    contents.on("did-frame-finish-load", (_event, _isMainFrame, process, routing) => {
      // The app's own document, and none of the frames that the app makes for itself.
      const isApp = contents.mainFrame.frames.some((frame) => frame.processId === process && frame.routingId === routing);
      if (isApp) tell(page, { page: request.page, type: "load" });
    });
    // The one that a page gets back while it is hidden is not news.
    contents.on("focus", () => { if (isInFront(page)) tell(page, { page: request.page, type: "focus" }); });
    contents.on("render-process-gone", () => tell(page, { page: request.page, type: "gone" }));
    view.setVisible(false);
    view.setBounds({ x: 0, y: 0, ...UNSEEN });
    win.contentView.addChildView(view);
    await contents.loadURL(page.shell).catch((error: unknown) => deps.log("app page did not load: " + String(error)));
    const isOpen = () => pages.get(key) === page;
    page.loaded = true;
    if (isOpen()) bind(page);
    return isOpen();
  };

  const place = (owner: WebContents, { page: id, rect, free, keyboard, back }: AppPagePlace) => {
    const page = pages.get(keyOf(owner, id));
    const win = deps.windowOf(owner);
    if (!page || !win) return;
    const bounds = clipToWindow(rect, owner.getZoomFactor(), win.contentView.getBounds());
    if (!free || !bounds) {
      const was = page.shown;
      hide(page);
      if ((keyboard || !bounds) && hasKeyboard(deps, page)) page.owner.focus();
      if (was) void sendPicture(page);
      return;
    }
    // A command of GOAT that the person gave here opened something that waits for what they type.
    if (keyboard && hasKeyboard(deps, page)) page.owner.focus();
    page.view.setBounds(bounds);
    zoomAs(page, owner.getZoomFactor(), (tabId, zoom) => agents.setZoomFactor(tabId, zoom).catch(failed("zooming")));
    clearTimeout(page.lease);
    page.lease = setTimeout(() => hide(page), FREE_FOR_MS);
    if (!page.shown) page.view.setVisible(true);
    page.shown = true;
    if (back) goBackInto(page, win);
  };

  listen(deps, {
    open,
    end,
    place,
    finish,
    tell,
    pageOf: (owner, id) => pages.get(keyOf(owner, id)),
    pageAround: (contents) => byContents.get(contents.id),
  });

  /** An agent is about to change something in its page. The page itself cannot tell that from the person, and sees nothing of
      what a script sets. */
  const stepStarts = (thread: string, id: string): (() => void) | undefined => {
    const page = byTab.get(runtimeTabIdFor(thread, id) ?? "");
    if (!page) return undefined;
    page.isAgents = true;
    tell(page, { page: page.request.page, type: "stepStarts" });
    const ends = () => {
      clearTimeout(late);
      if (!isOver) tell(page, { page: page.request.page, type: "stepEnds" });
      isOver = true;
    };
    let isOver = false;
    // A page that hangs may never answer, and no limit could end it while an agent is at work there.
    const late = setTimeout(ends, STEP_MS);
    return ends;
  };
  return { stepStarts };
}
