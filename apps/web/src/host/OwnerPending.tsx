// A desktop window whose host restarted, until the host says whose account it is. First the boot screen, for as long as
// a window waits for its first account answer anyway. Then the app opens under a client nobody is confirmed for, as it
// does when an account cannot be read: the person can work, a quiet line says so, and nothing of the last owner shows.
import { useEffect, type CSSProperties, type ReactNode } from "react";
import { refreshCloudAccountStatus, useCloudAccountStore, useInitialAccountPending } from "../auth/cloudAccountClient.ts";
import { useWebT } from "../i18n/index.ts";
import { isMacDesktop, resolveMacTitlebarControlsLeft, useMacWindowChromeState } from "../lib/windowControlsOverlay.ts";
import { visibleInterval } from "../lib/visibleInterval.ts";
import { BootScreen } from "../shell/BootScreen.tsx";
import { desktopHostEndpoint } from "./desktopHostEndpoint.ts";
import { hostAccountAnswered } from "./hostIdentity.ts";
import { bootRetry, useClient, useHostContext, useHostSelector } from "./HostProvider.tsx";

/** The account store stops asking after about 28 seconds. Pen can take longer, or come back much later. */
const ASK_AGAIN_MS = 10_000;

export function OwnerPending({ children, offline }: { readonly children: ReactNode; readonly offline: ReactNode }) {
  const t = useWebT();
  const client = useClient();
  const pending = useInitialAccountPending();
  const closed = useHostSelector((s) => s.connection === "closed", Object.is);
  if (!pending) return children;
  // A host that is down for good has its own diagnostic.
  if (closed && offline && desktopHostEndpoint()?.status === "down") return offline;
  // Tries again in place: a reload would lose the messages that wait in this window (ownerHandover.ts).
  return <BootScreen phase="starting" retry={bootRetry(client)}><p className="goat-boot-text">{t("app.boot.checkingAccount")}</p></BootScreen>;
}

/** Keeps asking whose account it is while a desktop window has no answer, so what waits for one does not wait forever. */
export function AskForAccount({ ownerPending }: { readonly ownerPending: boolean }) {
  // The store's own first tries come first: they set how long the boot screen stays.
  const pending = useInitialAccountPending();
  // oxlint-disable-next-line goat/react-effect-budget -- a timer that asks the host for the account until it answers
  useEffect(() => {
    if (pending || window.goat2Host === undefined) return;
    // A hidden window asks when it shows again.
    return visibleInterval(() => {
      if (ownerPending || !hostAccountAnswered()) void refreshCloudAccountStatus({ silent: true });
    }, ASK_AGAIN_MS);
  }, [ownerPending, pending]);
  return null;
}

/** Beside the app's other banners: the account, or that nobody is signed in, is not confirmed yet after a host restart. */
export function OwnerPendingNotice() {
  const t = useWebT();
  const localUse = useCloudAccountStore((account) => account.skippedLocal === true);
  const mac = useMacWindowChromeState();
  if (!useHostContext().ownerPending) return null;
  const lights = isMacDesktop() && !mac.fullscreen ? resolveMacTitlebarControlsLeft({ metrics: mac, zoomFactor: mac.zoomFactor }) : 0;
  return <p role="status" data-owner-pending="" style={{ "--owner-pending-left": lights + "px" } as CSSProperties}>{t(localUse ? "app.localUsePending" : "app.accountPending")}</p>;
}
