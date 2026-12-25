// The desktop window after its host restarted, until the host says whose account it is: nothing can be typed under an
// owner nobody confirmed, and nothing of the last owner shows. It asks again by itself and tries again in place, since a
// reload would lose the messages that wait in this window (ownerHandover.ts).
import { useEffect, type ReactNode } from "react";
import { refreshCloudAccountStatus } from "../auth/cloudAccountClient.ts";
import { useWebT } from "../i18n/index.ts";
import { BootScreen } from "../shell/BootScreen.tsx";
import { desktopHostEndpoint } from "./desktopHostEndpoint.ts";
import { useClient, useHostSelector } from "./HostProvider.tsx";

/** The account store stops asking after about 28 seconds; Pen can take longer to start. */
const ASK_AGAIN_MS = 5_000;

export function OwnerPending({ offline }: { readonly offline: ReactNode }) {
  const t = useWebT();
  const client = useClient();
  const closed = useHostSelector((s) => s.connection === "closed", Object.is);
  // oxlint-disable-next-line goat/react-effect-budget -- keeps asking for the account while the window waits for it
  useEffect(() => {
    const timer = setInterval(() => { void refreshCloudAccountStatus({ silent: true }); }, ASK_AGAIN_MS);
    return () => clearInterval(timer);
  }, []);
  // A host that is down for good has its own diagnostic.
  if (closed && offline && desktopHostEndpoint()?.status === "down") return offline;
  const retry = () => {
    client.reconnectNow();
    void refreshCloudAccountStatus();
  };
  return <BootScreen phase="starting" retry={retry}><p className="goat-boot-text">{t("app.boot.checkingAccount")}</p></BootScreen>;
}
