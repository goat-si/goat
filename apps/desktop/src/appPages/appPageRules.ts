// What the page of an app may load and do: its own document, and nothing else.
import type { Session, WebContents } from "electron";
import type { AppPageRequest } from "./appPagesPreload.ts";

/** A page that main shows: GOAT's own document, and in it the frame of the app. */
export interface GuardedPage {
  readonly request: AppPageRequest;
  readonly shell: string;
}

/** A page of an app on this computer's host, and nothing else. */
export function isAppPageUrl(value: string): boolean {
  try {
    const url = new URL(value);
    return url.protocol === "http:" && url.hostname === "127.0.0.1" && url.pathname.startsWith("/api/artifacts/render/") && url.username === "" && url.password === "";
  } catch {
    return false;
  }
}

/** An app asks for light or dark and gets that of the document around it, as in an iframe of GOAT. */
const shellPage = ({ url, allowForms, dark }: AppPageRequest) =>
  '<!doctype html><html style="color-scheme:' + (dark ? "dark" : "light") + '"><meta charset="utf-8"><style>html,body,iframe{margin:0;border:0;width:100%;height:100%;display:block}body{overflow:hidden}i{position:fixed;outline:0}</style><i id="start" tabindex="0"></i><iframe sandbox="allow-scripts' + (allowForms ? " allow-forms" : "") + '" referrerpolicy="no-referrer" src="' + url.replaceAll("&", "&amp;").replaceAll('"', "&quot;") + '"></iframe><i id="end" tabindex="0"></i>';

export function guardSession(session: Session, scheme: string, pageOf: (webContentsId: number) => GuardedPage | undefined, pages: () => Iterable<GuardedPage>): void {
  session.setPermissionRequestHandler((_contents, _permission, callback) => callback(false));
  session.setPermissionCheckHandler(() => false);
  session.setDevicePermissionHandler(() => false);
  session.on("will-download", (event) => event.preventDefault());
  session.webRequest.onBeforeRequest((details, callback) => {
    const page = details.webContentsId === undefined ? undefined : pageOf(details.webContentsId);
    const isOwn = (details.resourceType === "mainFrame" && details.url === page?.shell) || (details.resourceType === "subFrame" && details.url === page?.request.url);
    callback({ cancel: !isOwn });
  });
  session.protocol.handle(scheme, (request) => {
    const page = [...pages()].find((each) => each.shell === request.url);
    if (!page) return new Response(null, { status: 404 });
    return new Response(shellPage(page.request), {
      headers: {
        "content-type": "text/html; charset=utf-8", "cache-control": "no-store", "x-content-type-options": "nosniff",
        "content-security-policy": "default-src 'none'; base-uri 'none'; form-action 'none'; style-src 'unsafe-inline'; frame-src " + new URL(page.request.url).origin,
      },
    });
  });
}

/** One document for the whole life of the page, and no window beside it. */
export function guardContents(contents: WebContents, url: string): void {
  contents.setWebRTCIPHandlingPolicy("disable_non_proxied_udp");
  contents.setWindowOpenHandler(() => ({ action: "deny" }));
  let hasApp = false;
  contents.on("will-frame-navigate", (event) => {
    if (!hasApp && !event.isMainFrame && event.url === url) hasApp = true;
    else event.preventDefault();
  });
  contents.on("will-redirect", (event) => event.preventDefault());
}
