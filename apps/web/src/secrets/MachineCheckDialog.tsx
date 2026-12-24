// The six digits of a machine check, on the computer that is checked. The person compares them with the phone and answers
// there, so nothing here says yes. It does not take the focus, because it can appear while somebody types.
import { useSyncExternalStore } from "react";
import type { PhoneMachineCheck } from "@goat2/client";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import {
  dockCardStyle,
  dockHeadingStyle,
  formatSasCode,
  headerStackStyle,
  sasCodeTextStyle,
  sasPlateStyle,
  secondaryButtonStyle,
  subtitleStyle,
} from "../onboarding/onboardingStyles.ts";

interface CheckStore {
  readonly subscribe: (onChange: () => void) => () => void;
  readonly get: () => PhoneMachineCheck | null;
  readonly hide: () => void;
}

const NONE: CheckStore = { subscribe: () => () => {}, get: () => null, hide: () => {} };
const stores = new WeakMap<HostClient, CheckStore>();

function checkStore(client: HostClient): CheckStore {
  const known = stores.get(client);
  if (known) return known;
  let shown: PhoneMachineCheck | null = null;
  let hidden: string | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let changed = () => {};
  const show = (check: PhoneMachineCheck | null) => {
    clearTimeout(timer);
    const left = check ? check.expiresAt - Date.now() : 0;
    shown = check && left > 0 && check.runId !== hidden ? check : null;
    // The host says nothing when a check runs out.
    if (shown) timer = setTimeout(() => show(null), left);
    changed();
  };
  const store: CheckStore = {
    subscribe: (onChange) => {
      changed = onChange;
      const stop = client.watchPhones((feed) => {
        if (feed.machineCheck?.runId !== shown?.runId) show(feed.machineCheck);
      });
      return () => {
        changed = () => {};
        clearTimeout(timer);
        stop();
      };
    },
    get: () => shown,
    hide: () => {
      hidden = shown?.runId ?? null;
      show(null);
    },
  };
  stores.set(client, store);
  return store;
}

export function MachineCheckDialog() {
  const t = useWebT();
  const client = useOptionalHostClient();
  const store = client && typeof client.watchPhones === "function" ? checkStore(client) : NONE;
  const check = useSyncExternalStore(store.subscribe, store.get, store.get);
  if (!client || !check) return null;
  const close = () => {
    store.hide();
    void client.command({ type: "machine_check", request: { op: "end", runId: check.runId } });
  };
  return (
    <div
      data-machine-check=""
      style={{ position: "fixed", insetInline: 0, top: 72, zIndex: 906, display: "flex", justifyContent: "center", pointerEvents: "none" }}
    >
      <section role="status" aria-label={t("secret.machineCheck.title")} style={{ ...dockCardStyle, maxWidth: 380, pointerEvents: "auto" }}>
        <div style={headerStackStyle}>
          <h2 style={dockHeadingStyle}>{t("secret.machineCheck.title")}</h2>
          <p style={subtitleStyle}>{t("secret.machineCheck.body", { phone: check.phoneName })}</p>
        </div>
        <div style={sasPlateStyle}>
          <span data-machine-check-code="" style={sasCodeTextStyle}>
            {formatSasCode(check.code)}
          </span>
        </div>
        <button type="button" onClick={close} style={secondaryButtonStyle}>
          {t("secret.machineCheck.close")}
        </button>
      </section>
    </div>
  );
}
