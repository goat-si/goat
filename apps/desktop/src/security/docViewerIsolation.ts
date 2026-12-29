// Desktop hard isolation for the Files panel document viewer (zero exfiltration, second sandbox). The renderer's
// DocumentViewerFrame hands main a prepared viewer document (@goat2/client buildDocViewerDocument); main keeps it in
// memory and serves it on goat2-doc-viewer://doc/<id> from the memory-only "goat2-doc-viewer-isolated" session, which
// is shared with nothing: not the app's session and not any screen.tab() browser partition. On that session every
// permission is refused, downloads and device pickers are cancelled, and every request but the registered document
// itself is cancelled. The guest's preferences are locked, its WebRTC is limited to proxied UDP, it cannot open
// windows or navigate away, and each blocked URL counts toward that document's doc_viewer_blocked_egress_count, which
// main sends to the owning window together with the bootstrap's own count of loads its CSP blocked.
import { randomBytes } from "node:crypto";
import {
  DOC_VIEWER_BLOCKED_TYPE,
  DOC_VIEWER_HEADER_CSP,
  DOC_VIEWER_OPEN_LINK_TYPE,
  DOC_VIEWER_PERMISSIONS_POLICY,
  readDocViewerConsoleReport,
} from "@goat2/client/doc-viewer-sandbox";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import { DOC_VIEWER_PARTITION, DOC_VIEWER_SCHEME, DOC_VIEWER_URL_PATTERN } from "./docViewerScheme.ts";

/** One registered document may be this large (a 25 MiB page grows when its "<" are escaped into the JSON payload). */
export const DOC_VIEWER_MAX_REGISTERED_BYTES = 64 * 1024 * 1024;
/** All documents one window holds at once; the oldest go first. */
export const DOC_VIEWER_MAX_WINDOW_BYTES = 128 * 1024 * 1024;
/** A registered document no guest has loaded by then is released (its view went away before the <webview> attached). */
export const DOC_VIEWER_UNCLAIMED_TTL_MS = 60_000;
/** Cap distinct blocked URLs remembered per document so a looping script cannot grow main-process heap. */
export const DOC_VIEWER_MAX_REFUSED_URLS = 512;

/** The guest's preferences, whatever the <webview> element asked for. */
export const DOC_VIEWER_WEB_PREFERENCES = Object.freeze({
  backgroundThrottling: true,
  contextIsolation: true,
  nodeIntegration: false,
  nodeIntegrationInSubFrames: false,
  nodeIntegrationInWorker: false,
  sandbox: true,
  webSecurity: true,
  allowRunningInsecureContent: false,
  javascript: true,
  plugins: false,
  experimentalFeatures: false,
  webviewTag: false,
  spellcheck: false,
  navigateOnDragDrop: false,
  disableHtmlFullscreenWindowResize: true,
  safeDialogs: true,
} satisfies Electron.WebPreferences);

/** WebPreferences keys a <webview> could use to bring code or features in; deleted before the locked set applies. */
const UNSAFE_PREFERENCE_KEYS = ["preload", "preloadURL", "enableBlinkFeatures", "additionalArguments", "devTools"] as const;

export type DocViewerRequestVerdict = "allow" | "cancel";

/**
 * The isolated session's request filter: the registered document itself as the guest's main frame, and inline data
 * only where the viewer policy allows it (images, media, fonts). Everything else is cancelled.
 */
export function classifyDocViewerRequest(
  url: string,
  resourceType: string,
  documentUrl: string | undefined,
): DocViewerRequestVerdict {
  if (documentUrl !== undefined && resourceType === "mainFrame" && url === documentUrl) return "allow";
  if (/^(data|blob):/iu.test(url) && (resourceType === "image" || resourceType === "media" || resourceType === "font")) {
    return "allow";
  }
  return "cancel";
}

/** Applies DOC_VIEWER_WEB_PREFERENCES in place; false when the element asked for something the viewer never allows. */
export function lockDocViewerWebPreferences(
  webPreferences: Record<string, unknown>,
  params: Record<string, unknown>,
): boolean {
  for (const key of UNSAFE_PREFERENCE_KEYS) delete webPreferences[key];
  Object.assign(webPreferences, DOC_VIEWER_WEB_PREFERENCES);
  const popups = params["allowpopups"];
  const preload = params["preload"];
  return !(popups !== undefined && popups !== false && popups !== "false") && (preload === undefined || preload === "");
}

interface RegisteredDocument {
  readonly url: string;
  readonly ownerId: number;
  readonly body: string;
  readonly bytes: number;
  guestId: number | null;
  /** URLs the session or the guest guards refused (network cancels, navigations, window opens). */
  readonly refused: Set<string>;
  /** Cancels the unclaimed-document expiry timer once claimed or released so the body is not pinned for 60s. */
  cancelExpiry?: (() => void) | undefined;
  /** The bootstrap's own running counts (loads its CSP blocked; scripts it removed). */
  reported: number;
  scripts: number;
}

/** The parts of Electron.Session the isolation uses (fakes in tests). */
export interface DocViewerSessionLike {
  readonly webRequest: {
    onBeforeRequest(
      listener: (
        details: { readonly url: string; readonly resourceType: string; readonly webContentsId?: number },
        callback: (response: { cancel?: boolean }) => void,
      ) => void,
    ): void;
  };
  readonly protocol: { handle(scheme: string, handler: (request: Request) => Response | Promise<Response>): void };
  setPermissionRequestHandler(
    handler: (webContents: unknown, permission: string, callback: (granted: boolean) => void) => void,
  ): void;
  setPermissionCheckHandler(handler: (...args: unknown[]) => boolean): void;
  setDevicePermissionHandler(handler: (...args: unknown[]) => boolean): void;
  setSpellCheckerEnabled(enabled: boolean): void;
  on(event: string, listener: (...args: never[]) => void): unknown;
}

/** The parts of Electron.WebContents the isolation uses on owners and guests. */
export interface DocViewerContentsLike {
  readonly id: number;
  readonly session?: unknown;
  readonly mainFrame?: unknown;
  readonly hostWebContents?: DocViewerContentsLike | null;
  isDestroyed(): boolean;
  getURL?(): string;
  send(channel: string, payload: unknown): void;
  once(event: "destroyed", listener: () => void): unknown;
  on(event: string, listener: (...args: never[]) => void): unknown;
  setWindowOpenHandler(handler: (details: { readonly url: string }) => { action: "deny" }): void;
  setWebRTCIPHandlingPolicy(policy: "disable_non_proxied_udp"): void;
}

export interface DocViewerIsolationDeps {
  readonly fromPartition: (partition: string) => DocViewerSessionLike;
  readonly fromId: (id: number) => DocViewerContentsLike | undefined;
  /** Runs once for each viewer guest, before its page gets input. */
  readonly onGuest?: (guest: DocViewerContentsLike) => void;
  readonly log: (line: string) => void;
  readonly newId?: () => string;
  /** Schedules the unclaimed-document release (tests run it by hand); optional cancel releases the timer early. */
  readonly schedule?: (run: () => void, ms: number) => void | (() => void);
}

export interface DocViewerIsolation {
  readonly session: DocViewerSessionLike;
  /** Registers a prepared viewer document for this window; its URL, or null when it is refused. */
  open(owner: DocViewerContentsLike, document: unknown): string | null;
  close(ownerId: number, url: unknown): void;
  /** will-attach-webview for the viewer partition: true when the element may attach (preferences now locked). */
  admit(ownerId: number, webPreferences: Record<string, unknown>, params: Record<string, unknown>): boolean;
  /** did-attach-webview: true when the guest is a document viewer (its guards are now installed). */
  claim(ownerId: number, guest: DocViewerContentsLike): boolean;
  /** The guest's document's blocked count (doc_viewer_blocked_egress_count), for tests and logs. */
  blockedCount(url: string): number | undefined;
}

function blockedTotal(entry: RegisteredDocument): number {
  return entry.refused.size + entry.reported;
}

export function createDocViewerIsolation(deps: DocViewerIsolationDeps): DocViewerIsolation {
  const session = deps.fromPartition(DOC_VIEWER_PARTITION);
  const documents = new Map<string, RegisteredDocument>();
  const byGuest = new Map<number, RegisteredDocument>();
  /** Documents a window's <webview> was admitted for and no guest has loaded yet. */
  const admitted = new Map<number, Set<string>>();
  const watchedOwners = new Set<number>();
  const newId = deps.newId ?? (() => randomBytes(16).toString("hex"));
  const schedule =
    deps.schedule ??
    ((run: () => void, ms: number) => {
      const timer = setTimeout(run, ms);
      timer.unref?.();
      return () => clearTimeout(timer);
    });

  const emit = (entry: RegisteredDocument, message: unknown) => {
    const owner = deps.fromId(entry.ownerId);
    if (owner === undefined || owner.isDestroyed()) return;
    owner.send(IPC_CHANNELS.DOC_VIEWER_EVENT, { url: entry.url, message });
  };
  const emitCount = (entry: RegisteredDocument) =>
    emit(entry, { type: DOC_VIEWER_BLOCKED_TYPE, count: blockedTotal(entry), scripts: entry.scripts });
  const dropAdmitted = (ownerId: number, url: string) => {
    const urls = admitted.get(ownerId);
    if (urls === undefined) return;
    urls.delete(url);
    if (urls.size === 0) admitted.delete(ownerId);
  };
  const cancelExpiry = (entry: RegisteredDocument) => {
    const cancel = entry.cancelExpiry;
    entry.cancelExpiry = undefined;
    cancel?.();
  };
  const release = (entry: RegisteredDocument) => {
    cancelExpiry(entry);
    documents.delete(entry.url);
    dropAdmitted(entry.ownerId, entry.url);
    if (entry.guestId !== null) byGuest.delete(entry.guestId);
  };
  /** Binds a guest to the document its main frame loads, when its own window registered and admitted it. */
  const bind = (guest: DocViewerContentsLike, url: string): RegisteredDocument | undefined => {
    const bound = byGuest.get(guest.id);
    if (bound !== undefined) return bound;
    const entry = documents.get(url);
    const ownerId = guest.hostWebContents?.id;
    if (entry === undefined || entry.guestId !== null || ownerId !== entry.ownerId || admitted.get(ownerId)?.has(url) !== true) {
      return undefined;
    }
    dropAdmitted(ownerId, url);
    cancelExpiry(entry);
    entry.guestId = guest.id;
    byGuest.set(guest.id, entry);
    return entry;
  };
  // A guest's first main-frame request can come before did-attach-webview runs: it binds the same way.
  const documentOfGuest = (guestId: number | undefined, url?: string): RegisteredDocument | undefined => {
    if (guestId === undefined) return undefined;
    const bound = byGuest.get(guestId);
    if (bound !== undefined || url === undefined) return bound;
    const guest = deps.fromId(guestId);
    return guest === undefined ? undefined : bind(guest, url);
  };
  const refuse = (guestId: number | undefined, url: string) => {
    const entry = guestId === undefined ? undefined : byGuest.get(guestId);
    if (entry === undefined) return;
    if (entry.refused.has(url) || entry.refused.size >= DOC_VIEWER_MAX_REFUSED_URLS) return;
    entry.refused.add(url);
    emitCount(entry);
  };

  session.setPermissionRequestHandler((_contents, _permission, callback) => callback(false));
  session.setPermissionCheckHandler(() => false);
  session.setDevicePermissionHandler(() => false);
  session.setSpellCheckerEnabled(false);
  session.on("will-download", (event: { preventDefault(): void }) => event.preventDefault());
  session.on("select-hid-device", (event: { preventDefault(): void }, _details: unknown, callback: () => void) => {
    event.preventDefault();
    callback();
  });
  session.on("select-serial-port", (event: { preventDefault(): void }, _ports: unknown, _contents: unknown, callback: (id: string) => void) => {
    event.preventDefault();
    callback("");
  });
  session.on("select-usb-device", (event: { preventDefault(): void }, _details: unknown, callback: () => void) => {
    event.preventDefault();
    callback();
  });
  session.webRequest.onBeforeRequest((details, callback) => {
    const entry = documentOfGuest(details.webContentsId, details.resourceType === "mainFrame" ? details.url : undefined);
    if (classifyDocViewerRequest(details.url, details.resourceType, entry?.url) === "allow") {
      callback({});
      return;
    }
    refuse(details.webContentsId, details.url);
    callback({ cancel: true });
  });
  session.protocol.handle(DOC_VIEWER_SCHEME, (request) => {
    const entry = request.method === "GET" ? documents.get(request.url) : undefined;
    if (entry === undefined) return new Response(null, { status: 404, headers: { "cache-control": "no-store" } });
    return new Response(entry.body, {
      status: 200,
      headers: {
        "content-type": "text/html; charset=utf-8",
        "content-security-policy": DOC_VIEWER_HEADER_CSP,
        "permissions-policy": DOC_VIEWER_PERMISSIONS_POLICY,
        "referrer-policy": "no-referrer",
        "x-content-type-options": "nosniff",
        "cross-origin-resource-policy": "same-origin",
        "cache-control": "no-store",
      },
    });
  });

  const guard = (guest: DocViewerContentsLike) => {
    guest.setWebRTCIPHandlingPolicy("disable_non_proxied_udp");
    deps.onGuest?.(guest);
    // The guest binds to its document by the URL its main frame starts loading (or already shows).
    guest.on("did-start-navigation", ((details: { readonly url: string; readonly isMainFrame?: boolean }) => {
      if (details.isMainFrame !== false) bind(guest, details.url);
    }) as (...args: never[]) => void);
    const current = guest.getURL?.() ?? "";
    if (current !== "") bind(guest, current);
    guest.setWindowOpenHandler(({ url }) => {
      refuse(guest.id, url);
      return { action: "deny" };
    });
    // will-frame-navigate covers the main frame and subframes (will-navigate would see the main frame twice).
    for (const event of ["will-frame-navigate", "will-redirect"] as const) {
      guest.on(event, ((details: { readonly url: string; preventDefault(): void }) => {
        const entry = byGuest.get(guest.id);
        if (entry !== undefined && details.url === entry.url) return;
        details.preventDefault();
        refuse(guest.id, details.url);
      }) as (...args: never[]) => void);
    }
    // The bootstrap reports through its console; only the guest's main frame, prefix at offset 0 (event-object form).
    guest.on("console-message", ((details: { readonly message?: unknown; readonly frame?: unknown }) => {
      if (guest.mainFrame !== undefined && details.frame !== guest.mainFrame) return;
      const entry = byGuest.get(guest.id);
      const report = readDocViewerConsoleReport(details.message);
      if (entry === undefined || report === undefined) return;
      if (report.kind === "blocked") {
        if (report.count <= entry.reported && report.scripts <= entry.scripts) return;
        entry.reported = Math.max(entry.reported, report.count);
        entry.scripts = Math.max(entry.scripts, report.scripts);
        emitCount(entry);
      } else if (report.kind === "open-link") {
        emit(entry, {
          type: DOC_VIEWER_OPEN_LINK_TYPE,
          href: report.href,
          metaKey: report.metaKey,
          ctrlKey: report.ctrlKey,
        });
      }
    }) as (...args: never[]) => void);
    guest.once("destroyed", () => {
      const entry = byGuest.get(guest.id);
      if (entry !== undefined) release(entry);
    });
  };

  return {
    session,
    open(owner, document) {
      if (typeof document !== "string" || owner.isDestroyed()) return null;
      const bytes = Buffer.byteLength(document, "utf8");
      if (bytes > DOC_VIEWER_MAX_REGISTERED_BYTES) {
        deps.log(`doc viewer: refused a ${bytes}-byte document`);
        return null;
      }
      const owned = [...documents.values()].filter((entry) => entry.ownerId === owner.id);
      let held = owned.reduce((sum, entry) => sum + entry.bytes, 0);
      for (const oldest of owned) {
        if (held + bytes <= DOC_VIEWER_MAX_WINDOW_BYTES) break;
        held -= oldest.bytes;
        release(oldest);
      }
      const url = `${DOC_VIEWER_SCHEME}://doc/${newId()}`;
      if (!DOC_VIEWER_URL_PATTERN.test(url)) return null;
      const entry: RegisteredDocument = { url, ownerId: owner.id, body: document, bytes, guestId: null, refused: new Set(), reported: 0, scripts: 0 };
      documents.set(url, entry);
      const cancel = schedule(() => {
        entry.cancelExpiry = undefined;
        if (entry.guestId === null && documents.get(url) === entry) release(entry);
      }, DOC_VIEWER_UNCLAIMED_TTL_MS);
      if (typeof cancel === "function") entry.cancelExpiry = cancel;
      if (!watchedOwners.has(owner.id)) {
        watchedOwners.add(owner.id);
        owner.once("destroyed", () => {
          watchedOwners.delete(owner.id);
          admitted.delete(owner.id);
          for (const entry of [...documents.values()]) if (entry.ownerId === owner.id) release(entry);
        });
      }
      return url;
    },
    close(ownerId, url) {
      if (typeof url !== "string") return;
      const entry = documents.get(url);
      if (entry !== undefined && entry.ownerId === ownerId) release(entry);
    },
    admit(ownerId, webPreferences, params) {
      const src = params["src"];
      const entry = typeof src === "string" ? documents.get(src) : undefined;
      if (params["partition"] !== DOC_VIEWER_PARTITION || entry === undefined || entry.ownerId !== ownerId || entry.guestId !== null) {
        deps.log("doc viewer: refused a <webview> for a document this window did not register");
        return false;
      }
      if (!lockDocViewerWebPreferences(webPreferences, params)) {
        deps.log("doc viewer: refused a <webview> that asked for popups or a preload");
        return false;
      }
      let urls = admitted.get(ownerId);
      if (urls === undefined) admitted.set(ownerId, (urls = new Set()));
      urls.add(entry.url);
      return true;
    },
    claim(_ownerId, guest) {
      // Never a browser tab: a guest on this session is guarded even before it binds, and an unbound one keeps every
      // request cancelled.
      if (guest.session !== session) return false;
      guard(guest);
      return true;
    },
    blockedCount(url) {
      const entry = documents.get(url);
      return entry === undefined ? undefined : blockedTotal(entry);
    },
  };
}

/** Wires the renderer bridge (preload docViewer) to the isolation; trusted app windows only. */
export function installDocViewerIpc(input: {
  readonly ipcMain: Pick<Electron.IpcMain, "handle">;
  readonly isolation: DocViewerIsolation;
  readonly trustedInvoke: (event: { readonly sender: Electron.WebContents; readonly senderFrame: Electron.WebFrameMain | null }) => boolean;
  /** Whether the sender's window can host <webview> (main windows can; thread popouts are built without it). */
  readonly canHostWebview: (sender: Electron.WebContents) => boolean;
}): void {
  const { ipcMain, isolation, trustedInvoke, canHostWebview } = input;
  ipcMain.handle(IPC_CHANNELS.DOC_VIEWER_OPEN, (event, document: unknown) => {
    if (!trustedInvoke(event)) return null;
    // A window without <webview> (thread popouts) answers null; its renderer uses the Web shell instead.
    if (!canHostWebview(event.sender)) return null;
    return isolation.open(event.sender, document);
  });
  ipcMain.handle(IPC_CHANNELS.DOC_VIEWER_CLOSE, (event, url: unknown) => {
    if (!trustedInvoke(event)) return;
    isolation.close(event.sender.id, url);
  });
}
