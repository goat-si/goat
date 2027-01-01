import { useState } from "react";
import { useWebT } from "../i18n/index.ts";
import { goatAppsStore } from "./GoatAppsStore.ts";
import { needsUnsupported, type BridgeChange, type InstalledGoatApp } from "./types.ts";
import "./bridgeSettings.css";

type Settings = { app: InstalledGoatApp; submit: (change: BridgeChange) => Promise<void> };

function httpsOrigin(value: string, withPath = false): string | null {
  // Check the raw authority and path before URL normalizes empty userinfo, dot segments and backslashes.
  if (typeof value !== "string" || /[\\*?#\s]/.test(value)) return null;
  const parts = /^https:\/\/([^/@%,]+)(\/.*)?$/i.exec(value);
  if (!parts || parts[1]?.endsWith(":") || (!withPath && parts[2] && parts[2] !== "/")) return null;
  try {
    const url = new URL(value);
    if (url.username || url.password || url.hostname.includes("*")) return null;
    return url.origin;
  } catch {
    return null;
  }
}

function NetworkSettings({ app, submit }: Settings) {
  const t = useWebT();
  const remote = app.manifest.runtime.remoteMcp;
  const stored = app.manifest.network?.allowlist ?? [];
  const valid = stored.map((origin) => httpsOrigin(origin));
  const count = app.permissions.network && !valid.includes(null) ? new Set(valid).size : 0;
  const [origins, setOrigins] = useState<string | null>(valid.includes(null) ? null : valid.join("\n"));
  const allowlist = origins?.split("\n").map((s) => s.trim()).filter(Boolean).map((s) => httpsOrigin(s));
  // The host takes the address of an app's own server only with its origin on the list.
  const invalid = !allowlist || allowlist.includes(null) || (remote && !allowlist.includes(httpsOrigin(remote.url, true)));
  const save = () => {
    if (invalid || !allowlist) return;
    void submit({
      method: "set_bridge",
      ...(remote ? { remoteMcp: remote } : {}),
      network: { allowlist: [...new Set(allowlist.filter((s) => s !== null))] },
    });
  };
  return <>
    <div className="goat-app-label-row">
      <span data-bridge-network={count ? "allowlist" : "blocked"} className="goat-app-signal-tag">
        {!count ? t("goatApps.bridge.blocked") : count === 1 ? t("goatApps.bridge.allowedOne") : t("goatApps.bridge.allowed", { count })}
      </span>
    </div>
    <label className="goat-app-field goat-app-label">
      {t("goatApps.bridge.origins")}
      <textarea className="goat-app-input" data-bridge-origins="" rows={2} spellCheck={false}
        value={origins ?? ""} onChange={(e) => setOrigins(e.currentTarget.value)} />
    </label>
    {invalid ? <span role="alert" className="goat-app-inline-error">{t("goatApps.bridge.invalid")}</span> : null}
    <button type="button" className="goat-app-btn-primary" data-bridge-save="" disabled={Boolean(invalid)} onClick={save}>
      {t("goatApps.bridge.save")}
    </button>
  </>;
}

export function BridgeSettings({ app, busy, save }: {
  app: InstalledGoatApp; busy: boolean; save: (request: (agreed: boolean) => Promise<{ ok: boolean }>, reloads: boolean) => Promise<void>;
}) {
  const t = useWebT();
  const submit = (change: BridgeChange) => save((agreed) => goatAppsStore.configure(app.manifest.id, change, agreed), true);
  const { runtime, network } = app.manifest;
  const partsMissing = needsUnsupported(app.manifest);
  if (!runtime.remoteMcp && !network && !partsMissing) return null;
  return <fieldset disabled={busy} className="goat-app-bridge goat-app-panel goat-app-perm-desc" data-bridge-settings="">
    <NetworkSettings key={JSON.stringify([runtime.remoteMcp, network])} app={app} submit={submit} />
    {partsMissing ? <p role="note" data-app-unsupported="">{t("goatApps.bridge.unsupported")}</p> : null}
  </fieldset>;
}
