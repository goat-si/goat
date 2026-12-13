// The Files panel's zero-exfiltration document viewer (second sandbox) for HTML files from disk or an attachment. A
// document is shown, never run: it is fetched as text and handed to a viewer that allows only GOAT's own bootstrap
// (@goat2/client docViewerSandbox.ts), which strips the document's scripts, frames and fetch hints, freezes the network
// APIs and counts every blocked load. On the desktop app the viewer is a <webview> on the memory-only
// "goat2-doc-viewer-isolated" session, where main cancels every request (apps/desktop/src/security/docViewerIsolation.ts);
// elsewhere (browsers, thread popouts without <webview>) it is /doc-viewer-shell.html in an iframe sandboxed to
// allow-scripts, bound to this mount by a nonce. html.render pages stay on HtmlRenderDocument: they need their script.
import type { ScopedThreadRef } from "@goat2/contracts";
import { DOC_VIEWER_IFRAME_ALLOW, DOC_VIEWER_IFRAME_SANDBOX } from "@goat2/client";
import { Suspense, use, useState, useSyncExternalStore } from "react";

import { openLinkFor } from "~/browser/useOpenLink";
import { ShieldIcon } from "~/components/solar";
import { FileSurfaceFailure, FileSurfaceLoading } from "~/components/files/fileSurfaceChrome";
import { readGoat2DesktopBridge } from "~/desktop/useDesktopBridges";
import { useWebT } from "~/timeline/webI18n";

import { createDocViewerSession, type DocViewerSession } from "./docViewerSession";
import { loadDocumentText, type DocumentText } from "./docViewerText";

/** The isolated desktop session (main refuses a document viewer <webview> on any other partition). */
const DOC_VIEWER_PARTITION = "goat2-doc-viewer-isolated";

/** Keeps the first URL while mounted (a re-signed URL must not reload the page); retry asks for a fresh one. */
export function DocumentViewerFrame(props: {
  readonly src: string;
  readonly title: string;
  readonly threadRef?: ScopedThreadRef | undefined;
  readonly onRetry?: (() => Promise<string | null>) | undefined;
}) {
  const [load, setLoad] = useState(() => ({ attempt: 0, url: props.src, text: loadDocumentText(props.src) }));
  const retry = () => {
    const renewed = props.onRetry ? props.onRetry().catch(() => null) : Promise.resolve(null);
    const attempt = load.attempt + 1;
    setLoad({ attempt, url: load.url, text: renewed.then((url) => loadDocumentText(url ?? load.url)) });
    // A renewed (re-signed) URL becomes the one a later retry starts from.
    void renewed.then((url) => {
      if (url !== null) setLoad((current) => (current.attempt === attempt ? { ...current, url } : current));
    });
  };
  return (
    <Suspense key={load.attempt} fallback={<FileSurfaceLoading />}>
      <DocumentLoad text={load.text} title={props.title} threadRef={props.threadRef} retry={retry} />
    </Suspense>
  );
}

function DocumentLoad(props: {
  readonly text: Promise<DocumentText>;
  readonly title: string;
  readonly threadRef: ScopedThreadRef | undefined;
  readonly retry: () => void;
}) {
  const t = useWebT();
  const text = use(props.text);
  if (text.status === "failed") {
    return text.reason === "too-large" ? (
      <FileSurfaceFailure message={t("files.preview.docViewerTooLarge")} />
    ) : (
      <FileSurfaceFailure message={t("files.preview.fileLoadFailed")} onRetry={props.retry} />
    );
  }
  return <DocumentView html={text.html} title={props.title} threadRef={props.threadRef} retry={props.retry} />;
}

function DocumentView(props: {
  readonly html: string;
  readonly title: string;
  readonly threadRef: ScopedThreadRef | undefined;
  readonly retry: () => void;
}) {
  const [session] = useState(() =>
    createDocViewerSession({
      html: props.html,
      bridge: readGoat2DesktopBridge()?.docViewer,
      randomBytes: () => crypto.getRandomValues(new Uint8Array(16)),
      activeElement: () => document.activeElement,
      openLink: (href, modifiers) => {
        void openLinkFor(props.threadRef, href, { event: modifiers }).catch((cause: unknown) => console.error(cause));
      },
    }),
  );
  const snapshot = useSyncExternalStore(session.subscribe, session.snapshot);
  const desktop = readGoat2DesktopBridge()?.docViewer !== undefined;
  return (
    <div className="flex min-h-0 flex-1 flex-col" data-doc-viewer-blocked-count={snapshot.count}>
      <DocViewerStatus count={snapshot.count} scripts={snapshot.scripts} />
      {desktop ? (
        <Suspense fallback={<FileSurfaceLoading />}>
          <DesktopDocumentSurface
            session={session}
            navigatedAway={snapshot.navigatedAway}
            title={props.title}
            retry={props.retry}
          />
        </Suspense>
      ) : (
        <WebDocumentSurface
          shellUrl={session.shellUrl}
          attachFrame={session.attachFrame}
          frameLoaded={session.frameLoaded}
          navigatedAway={snapshot.navigatedAway}
          title={props.title}
          retry={props.retry}
        />
      )}
    </div>
  );
}

function DocViewerStatus(props: { readonly count: number; readonly scripts: number }) {
  const t = useWebT();
  if (props.count === 0 && props.scripts === 0) return null;
  return (
    <div
      role="status"
      className="flex shrink-0 items-center gap-1.5 border-b border-border/60 bg-background px-3 py-1.5 text-2xs text-muted-foreground"
    >
      <ShieldIcon className="size-3.5 shrink-0" aria-hidden />
      {props.count > 0 ? (
        <span data-doc-viewer-blocked-badge>
          {t(props.count === 1 ? "files.preview.docViewerBlockedOne" : "files.preview.docViewerBlockedOther", {
            count: props.count,
          })}
        </span>
      ) : null}
      {props.count > 0 && props.scripts > 0 ? <span aria-hidden>·</span> : null}
      {props.scripts > 0 ? <span data-doc-viewer-scripts-off>{t("files.preview.docViewerScriptsOff")}</span> : null}
    </div>
  );
}

/** Browsers and windows without <webview>: the served shell, bound to this mount by the nonce in its URL fragment. */
function WebDocumentSurface(props: {
  readonly shellUrl: string;
  readonly attachFrame: DocViewerSession["attachFrame"];
  readonly frameLoaded: () => void;
  readonly navigatedAway: boolean;
  readonly title: string;
  readonly retry: () => void;
}) {
  const { shellUrl, attachFrame, frameLoaded, navigatedAway, title, retry } = props;
  const t = useWebT();
  if (navigatedAway) return <FileSurfaceFailure message={t("files.preview.loadFailed")} onRetry={retry} />;
  return (
    <iframe
      ref={attachFrame}
      src={shellUrl}
      title={title}
      sandbox={DOC_VIEWER_IFRAME_SANDBOX}
      allow={DOC_VIEWER_IFRAME_ALLOW}
      referrerPolicy="no-referrer"
      className="min-h-0 flex-1 border-0 bg-white"
      onLoad={frameLoaded}
    />
  );
}

/** The desktop app: the document is served from main's memory into a <webview> on the isolated session. */
function DesktopDocumentSurface(props: {
  readonly session: DocViewerSession;
  readonly navigatedAway: boolean;
  readonly title: string;
  readonly retry: () => void;
}) {
  const { session } = props;
  const url = use(session.desktopUrl());
  // A window that cannot host the isolated <webview> (thread popouts) answers null: the Web shell stands in.
  if (url === null) {
    return (
      <WebDocumentSurface
        shellUrl={session.shellUrl}
        attachFrame={session.attachFrame}
        frameLoaded={session.frameLoaded}
        navigatedAway={props.navigatedAway}
        title={props.title}
        retry={props.retry}
      />
    );
  }
  const attachWebview = session.attachWebview(url);
  return (
    <webview
      ref={attachWebview}
      partition={DOC_VIEWER_PARTITION}
      src={url}
      aria-label={props.title}
      className="flex min-h-0 flex-1 bg-white"
    />
  );
}
