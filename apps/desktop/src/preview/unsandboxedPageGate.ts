// One question before the built-in browser opens external pages while the app runs without Chromium's sandbox
// (docs/design/devlog/2026-12-24-linux-desktop-sandbox.md). Installed only in such a run. It holds document requests in the
// partition's request listener, so it covers every way a page loads: the first <webview src>, links, redirects, popups,
// history, frames (iframe, object, embed) and agent tabs. Pages on this computer (loopback addresses) never ask.
import type { ChromiumSandboxMonitor } from "../app/chromiumSandbox.ts";
import { canonicalLoopbackOrigin, setSessionPageGate, type GuardableSession, type SessionPageGate } from "./automation/egressGuard.ts";

/** The load-failure text of a refused page; apps/web/src/browser/PreviewUnreachable.tsx shows its own message for it. */
export const SANDBOX_OFF_ERROR = "ERR_GOAT_SANDBOX_OFF";
/** net::ERR_BLOCKED_BY_CLIENT, what Chromium calls a request its embedder cancelled. */
const BLOCKED_BY_CLIENT = -20;

interface GateGuest {
  isDestroyed(): boolean;
  once(event: "did-stop-loading", listener: () => void): unknown;
  emit(event: "did-fail-load", ...args: readonly unknown[]): unknown;
}

export interface UnsandboxedPageGateDeps {
  readonly monitor: Pick<ChromiumSandboxMonitor, "externalPagesAllowed" | "allowExternalPages">;
  /** Asks the person; true opens external pages from now on. */
  readonly confirm: () => Promise<boolean>;
  readonly guest: (webContentsId: number) => GateGuest | undefined;
  /** Tells an agent that drives this guest what happened to its page. */
  readonly notice: (webContentsId: number, state: "waiting" | "refused") => void;
  readonly log: (line: string) => void;
}

type GatedSession = GuardableSession & {
  clearStorageData(options: { storages: ["serviceworkers"] }): Promise<void>;
};

export interface UnsandboxedPageGate {
  /** Resolves once the partition is safe to hand to a guest. */
  guardSession(session: GatedSession): Promise<void>;
  /** A guest's notices exist only after it registers, which can be after its first page began to wait. */
  guestRegistered(webContentsId: number): void;
  /** The person sent a tab somewhere from GOAT's own browser controls: a question they cancelled may be asked again. */
  personNavigated(): void;
}

function isExternalPage(url: string): boolean {
  return /^https?:/iu.test(url) && canonicalLoopbackOrigin(url) === null;
}

export function createUnsandboxedPageGate(deps: UnsandboxedPageGateDeps): UnsandboxedPageGate {
  let allowed = false;
  /** Cancel holds until personNavigated(), so a page or an agent that tries again cannot raise the dialog in a loop. */
  let declined = false;
  let question: Promise<boolean> | undefined;
  /** The page request each guest is held on, until its load ends or a newer page replaces it. */
  const held = new Map<number, number>();

  const ask = (): Promise<boolean> =>
    (question ??= (async () => {
      try {
        if (await deps.monitor.externalPagesAllowed()) return (allowed = true);
        declined = !(await deps.confirm());
        if (declined) return false;
        allowed = true;
        await deps.monitor.allowExternalPages();
        return true;
      } catch (error) {
        deps.log(`linux sandbox: could not ask about external pages: ${String(error)}`);
        return allowed;
      } finally {
        question = undefined;
      }
    })());

  /**
   * Follows a held page to the end of its load, which is all Chromium reports for a cancelled request: without a reason the
   * tab would only be blank. A load that ends before the answer (stopped, or past an agent's deadline) is not marked, nor is
   * one the guest already left.
   */
  const hold = (webContentsId: number, requestId: number, url: string): { refuse(): void } => {
    let refused = false;
    const guest = deps.guest(webContentsId);
    held.set(webContentsId, requestId);
    guest?.once("did-stop-loading", () => {
      if (held.get(webContentsId) !== requestId) return;
      held.delete(webContentsId);
      if (!refused) return;
      // After the tab's own listeners for the same event, which would otherwise show the page before this one.
      queueMicrotask(() => {
        if (!guest.isDestroyed()) guest.emit("did-fail-load", {}, BLOCKED_BY_CLIENT, SANDBOX_OFF_ERROR, url, true);
      });
    });
    return {
      refuse: () => {
        if (held.get(webContentsId) !== requestId) return;
        refused = true;
        deps.notice(webContentsId, "refused");
        if (!guest || guest.isDestroyed()) held.delete(webContentsId);
      },
    };
  };

  const admit: SessionPageGate = ({ id, url, mainFrame, webContentsId }) => {
    // Any newer page takes the place of one that was held.
    if (webContentsId !== undefined && mainFrame) held.delete(webContentsId);
    if (allowed || !isExternalPage(url)) return true;
    const page = webContentsId !== undefined && mainFrame ? hold(webContentsId, id, url) : undefined;
    if (webContentsId !== undefined && !declined) deps.notice(webContentsId, "waiting");
    return (declined ? Promise.resolve(false) : ask()).then((ok) => {
      if (ok) return true;
      if (page) page.refuse();
      // A refused frame stays blank in a page that did load.
      else if (webContentsId !== undefined) deps.notice(webContentsId, "refused");
      return false;
    });
  };

  return {
    async guardSession(session) {
      setSessionPageGate(session, admit);
      if (await deps.monitor.externalPagesAllowed()) {
        allowed = true;
        return;
      }
      // A service worker from an earlier run answers its site's pages without a request. Sites register theirs again.
      await session.clearStorageData({ storages: ["serviceworkers"] });
    },
    guestRegistered(webContentsId) {
      if (question && held.has(webContentsId)) deps.notice(webContentsId, "waiting");
    },
    personNavigated() {
      declined = false;
    },
  };
}
