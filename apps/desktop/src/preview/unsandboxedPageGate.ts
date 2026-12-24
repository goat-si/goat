// One question before the built-in browser opens external pages while the app runs without Chromium's sandbox
// (docs/design/devlog/2026-12-24-linux-desktop-sandbox.md). Installed only in such a run. It holds document requests in the
// partition's request listener, so it covers every way a page loads: the first <webview src>, links, redirects, popups,
// history, iframes and agent tabs. Pages on this computer (loopback addresses) never ask.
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
  /** Each guest's newest page request, so a refusal never marks a page the guest has already left. */
  const newest = new Map<number, number>();
  const waiting = new Set<number>();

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

  const refuse = (webContentsId: number, requestId: number, url: string): void => {
    if (newest.get(webContentsId) !== requestId) return;
    deps.notice(webContentsId, "refused");
    const guest = deps.guest(webContentsId);
    if (!guest || guest.isDestroyed()) return;
    // Chromium ends a cancelled request with did-stop-loading alone, which would leave the tab blank without a reason.
    guest.once("did-stop-loading", () => {
      if (newest.get(webContentsId) !== requestId || guest.isDestroyed()) return;
      guest.emit("did-fail-load", {}, BLOCKED_BY_CLIENT, SANDBOX_OFF_ERROR, url, true);
    });
  };

  const admit: SessionPageGate = ({ id, url, mainFrame, webContentsId }) => {
    if (webContentsId !== undefined && mainFrame) {
      newest.set(webContentsId, id);
      waiting.delete(webContentsId);
    }
    if (allowed || !isExternalPage(url)) return true;
    if (webContentsId !== undefined && !declined) {
      if (mainFrame) waiting.add(webContentsId);
      deps.notice(webContentsId, "waiting");
    }
    return (declined ? Promise.resolve(false) : ask()).then((ok) => {
      // A refused iframe stays blank in a page that did load.
      if (webContentsId === undefined || !mainFrame) return ok;
      if (newest.get(webContentsId) === id) waiting.delete(webContentsId);
      if (!ok) refuse(webContentsId, id, url);
      return ok;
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
      if (waiting.has(webContentsId)) deps.notice(webContentsId, "waiting");
    },
    personNavigated() {
      declined = false;
    },
  };
}
