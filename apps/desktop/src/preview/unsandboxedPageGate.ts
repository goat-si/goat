// Gate external documents per partition so consent covers initial loads, redirects, frames and popups.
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
  readonly confirm: () => Promise<boolean>;
  readonly guest: (webContentsId: number) => GateGuest | undefined;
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

  // Chromium only signals a load stop on cancellation. Report refusal if the same request is still current.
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
