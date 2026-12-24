// Compact full-width hairline Control Band beneath <h1>Fleet</h1> (#260 Section 2).
// Flat hairline strip (zero floating stat cards, zero nested cards): Account & Tier + Tailscale Proxy + Runtime Tiers.
import type { CSSProperties } from "react";
import { useWebT } from "../i18n/index.ts";
import { useCloudAccountStore, type CloudAccountStoreSnapshot } from "../auth/cloudAccountClient.ts";
import { useFleetRuntimeStatus, type FleetRuntimeStoreSnapshot } from "./fleetRuntimeClient.ts";
import { STRIP_SURFACE } from "../cardSurface.ts";

export interface FleetControlBandProps {
  readonly onOpenAccount: () => void;
  readonly onOpenRouting: () => void;
  readonly accountOverride?: CloudAccountStoreSnapshot;
  readonly runtimeOverride?: FleetRuntimeStoreSnapshot;
}

const FONT = '"SF Pro", system-ui, sans-serif';
const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const READY_DOT = "var(--goat2-status-ready, #1F9D55)";
const WARN_DOT = "var(--goat2-status-warn, #C27A0E)";

const STRIP_STYLE: CSSProperties = {
  display: "flex",
  alignItems: "center",
  justifyContent: "space-between",
  flexWrap: "wrap",
  gap: 12,
  padding: "10px 14px",
  ...STRIP_SURFACE,
  boxSizing: "border-box",
  width: "100%",
};

const GROUP_STYLE: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  gap: 8,
  flexWrap: "wrap",
  minWidth: 0,
};

const LINK_BTN: CSSProperties = {
  background: "none",
  border: "none",
  padding: "4px 6px",
  minHeight: 28,
  fontFamily: FONT,
  fontSize: 12,
  fontWeight: 500,
  color: MUTED,
  textDecoration: "underline",
  cursor: "pointer",
};

/** A state of the strip, as quiet text with a dot when there is one to show. */
function StateText({ label, dot }: { readonly label: string; readonly dot: string | null }) {
  return (
    <span style={{ alignItems: "center", color: MUTED, display: "inline-flex", fontFamily: FONT, fontSize: 12, fontVariantNumeric: "tabular-nums", gap: 6, lineHeight: "16px", whiteSpace: "nowrap" }}>
      {dot !== null ? (
        <span aria-hidden="true" style={{ backgroundColor: dot, borderRadius: 999, flexShrink: 0, height: 6, width: 6 }} />
      ) : null}
      {label}
    </span>
  );
}

export function FleetControlBand({
  onOpenAccount,
  onOpenRouting,
  accountOverride,
  runtimeOverride,
}: FleetControlBandProps) {
  const tr = useWebT();
  const liveAccountData = useCloudAccountStore((snapshot) => snapshot.data);
  const liveRuntime = useFleetRuntimeStatus();
  const runtime = runtimeOverride ?? liveRuntime;

  const accountData = accountOverride ? accountOverride.data : liveAccountData;
  const tier = accountData?.earlyAccess?.tier ?? null;
  const isSignedIn = accountData?.authenticated === true && accountData.account !== null;
  const tierLabel =
    !isSignedIn
      ? tr("fleet.controlBand.signedOut")
      : tier === "ultra"
        ? tr("settings.account.earlyAccessTierUltra")
        : tier === "pro"
          ? tr("settings.account.earlyAccessTierPro")
          : tier === "free"
            ? tr("settings.account.earlyAccessTierFree")
            : tr("settings.account.earlyAccessWaitlistBadge");
  const tierDot = !isSignedIn ? null : tier === "waitlist" ? WARN_DOT : READY_DOT;

  const ts = runtime.data?.tailscale;
  const tsText =
    ts && ts.state === "running"
      ? ts.proxyRoutingEnabled
        ? tr("fleet.controlBand.tailscaleOn", { ip: ts.tailnetIpv4 ?? "tailnet" })
        : tr("fleet.controlBand.tailscaleOff")
      : tr("fleet.controlBand.tailscaleUnavailable");
  const tsDot = !ts?.proxyRoutingEnabled ? null : ts.state === "running" ? READY_DOT : WARN_DOT;

  const ocHealthy = runtime.data?.openCodex.healthy !== false;
  const cliEnabled = runtime.data?.cliProxy.enabled === true;

  return (
    <div data-fleet-control-band="" style={STRIP_STYLE}>
      {/* Group 1: Account & Tier */}
      <div data-control-band-account="" style={GROUP_STYLE}>
        <span style={{ fontFamily: FONT, fontSize: 12, fontWeight: 500, color: INK, overflowWrap: "anywhere" }}>
          {isSignedIn && accountData.account ? accountData.account.email : tr("fleet.controlBand.localAccount")}
        </span>
        <StateText label={tierLabel} dot={tierDot} />
        <button type="button" data-control-band-account-btn="" onClick={onOpenAccount} style={LINK_BTN}>
          {!isSignedIn
            ? tr("fleet.controlBand.signInAction")
            : tier !== "ultra"
              ? tr("fleet.controlBand.redeemInviteAction")
              : tr("fleet.controlBand.accountAction")}
        </button>
      </div>

      {/* Group 2: Tailscale Proxy */}
      <div data-control-band-tailscale="" style={GROUP_STYLE}>
        <StateText label={tsText} dot={tsDot} />
        <button type="button" data-control-band-routing-btn="" onClick={onOpenRouting} style={LINK_BTN}>
          {tr("fleet.tabs.routing")}
        </button>
      </div>

      {/* Group 3: Runtime Tiers */}
      <div data-control-band-runtimes="" style={GROUP_STYLE}>
        <span
          style={{
            display: "inline-flex",
            alignItems: "center",
            gap: 6,
            fontFamily: FONT,
            fontSize: 12,
            fontWeight: 500,
            color: INK,
          }}
        >
          <span
            aria-hidden="true"
            style={{ width: 6, height: 6, borderRadius: 999, backgroundColor: ocHealthy ? READY_DOT : WARN_DOT }}
          />
          <span>{tr("fleet.runtime.openCodexBadge")}</span>
        </span>
        <StateText
          label={cliEnabled ? tr("fleet.runtime.cliProxyActiveBadge") : tr("fleet.runtime.cliProxyBadge")}
          dot={cliEnabled ? READY_DOT : null}
        />
      </div>
    </div>
  );
}
