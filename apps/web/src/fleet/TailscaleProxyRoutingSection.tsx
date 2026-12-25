// Unified Network & Tailscale Proxy Routing + Runtime Tiers (OpenCodex 1st-class / CLI Proxy 2nd-class optional).
// Shared single source of truth mounted in both Fleet -> Routing and Settings -> Machines -> Relay (#260, #264).
import { useState, type CSSProperties, type FormEvent, type ReactNode } from "react";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { StatusPill } from "../settings/projects/styles.tsx";
import { ChevronDownIcon, RefreshCwIcon, ShieldCheckIcon } from "../solarEntry.ts";
import {
  refreshFleetRuntimeStatus,
  updateFleetRoutingSettings,
  useFleetRuntimeStatus,
  validateCliProxyEndpoint,
  type CliProxyEndpointValidationError,
  type FleetRuntimeStoreSnapshot,
  type TailscaleStatusReason,
} from "./fleetRuntimeClient.ts";
import { RoutingMachineScope } from "./RoutingMachineScope.tsx";
import { formatFleetErrorMessage } from "./fleetErrorFormat.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { CARD_SURFACE } from "../cardSurface.ts";

export interface TailscaleProxyRoutingSectionProps {
  /** Optional snapshot override for isolated tests. */
  readonly runtimeOverride?: FleetRuntimeStoreSnapshot;
  /** Optional callback to open OpenCodex / Fleet updates or sync action. */
  readonly onSyncOpenCodex?: () => void;
  /** True when opened from a remote browser session: locks local-only Remote MCP mutations (§6.9). */
  readonly isRemoteSession?: boolean;
}

const FONT = '"SF Pro", system-ui, sans-serif';
const MONO = 'ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace';
const INK = "var(--goat2-ink, #0D0D0D)";
const PRIMARY_INK = "var(--goat2-primary-ink, #FFFFFF)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const BORDER = "var(--goat2-border, #ECECEC)";
const SURFACE = "var(--goat2-surface, #FFFFFF)";
const SURFACE_SUBTLE = "var(--goat2-surface-subtle, #FAFAFA)";
const DANGER = "var(--goat2-danger, #D83A3A)";
const DANGER_BORDER = "var(--goat2-danger-border, #F2C9C9)";
const READY_COLOR = "var(--goat2-status-ready, #1F9D55)";
const WARN_COLOR = "var(--goat2-status-warn, #C27A0E)";

const BAND_STYLE: CSSProperties = {
  ...CARD_SURFACE,
  padding: 18,
  display: "flex",
  flexDirection: "column",
  gap: 14,
  boxSizing: "border-box",
  width: "100%",
};

const CALLOUT_FLAT: CSSProperties = {
  backgroundColor: "var(--surface-code-well)",
  borderRadius: "calc(var(--radius-control) - 2px)",
  padding: "10px 12px",
  display: "flex",
  alignItems: "center",
  gap: 8,
  fontFamily: FONT,
  fontSize: 12,
  lineHeight: "17px",
  color: MUTED,
};

const ALERT_FLAT: CSSProperties = {
  backgroundColor: SURFACE_SUBTLE,
  border: `1px solid ${DANGER_BORDER}`,
  borderRadius: "calc(var(--radius-control) - 2px)",
  padding: "8px 12px",
  fontFamily: FONT,
  fontSize: 12,
  lineHeight: "17px",
  color: DANGER,
};

const ROW_BETWEEN: CSSProperties = {
  display: "flex",
  alignItems: "center",
  justifyContent: "space-between",
  gap: 12,
  flexWrap: "wrap",
};

const TELEMETRY_GRID: CSSProperties = {
  display: "grid",
  gridTemplateColumns: "repeat(auto-fit, minmax(140px, 1fr))",
  gap: 10,
  paddingTop: 10,
  borderTop: `1px solid ${BORDER}`,
};

const SECONDARY_BTN: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  gap: 6,
  minHeight: 32,
  padding: "5px 12px",
  borderRadius: "calc(var(--radius-control) - 2px)",
  border: `1px solid var(--goat2-input-border, #DFDFDF)`,
  backgroundColor: SURFACE,
  color: INK,
  fontFamily: FONT,
  fontSize: 12,
  fontWeight: 500,
  cursor: "pointer",
};

const PRIMARY_BTN: CSSProperties = {
  ...SECONDARY_BTN,
  border: `1px solid ${INK}`,
  backgroundColor: INK,
  color: PRIMARY_INK,
  fontWeight: 600,
};

const INPUT_STYLE: CSSProperties = {
  flex: "1 1 220px",
  minWidth: 180,
  minHeight: 34,
  padding: "6px 10px",
  borderRadius: "calc(var(--radius-control) - 2px)",
  border: `1px solid var(--goat2-input-border, #DFDFDF)`,
  backgroundColor: SURFACE,
  color: INK,
  fontFamily: MONO,
  fontSize: 12,
  fontVariantNumeric: "tabular-nums",
  boxSizing: "border-box",
};

function tailscaleReasonKey(reason: TailscaleStatusReason): WebTranslationKey {
  switch (reason) {
    case "running":
      return "fleet.routing.tsReasonRunning";
    case "not_installed":
      return "fleet.routing.tsReasonNotInstalled";
    case "not_running":
      return "fleet.routing.tsReasonNotRunning";
    case "not_logged_in":
      return "fleet.routing.tsReasonNotLoggedIn";
    case "permission_denied":
      return "fleet.routing.tsReasonPermissionDenied";
    case "timeout":
      return "fleet.routing.tsReasonTimeout";
  }
}

function endpointErrorKey(reason: CliProxyEndpointValidationError): WebTranslationKey {
  switch (reason) {
    case "invalid_url":
      return "fleet.runtime.cliProxyErrInvalidUrl";
    case "unsupported_scheme":
      return "fleet.runtime.cliProxyErrScheme";
    case "userinfo_or_query_disallowed":
      return "fleet.runtime.cliProxyErrUserinfo";
    case "too_long":
      return "fleet.runtime.cliProxyErrTooLong";
    case "tailscale_required":
      return "fleet.runtime.cliProxyErrTailscaleRequired";
    case "host_not_allowed":
      return "fleet.runtime.cliProxyErrHostNotAllowed";
  }
}

function ToggleSwitch({
  id,
  checked,
  disabled,
  label,
  dataAttr,
  onToggle,
}: {
  readonly id: string;
  readonly checked: boolean;
  readonly disabled: boolean;
  readonly label: string;
  readonly dataAttr: string;
  readonly onToggle: () => void;
}) {
  return (
    <button
      id={id}
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      aria-disabled={disabled || undefined}
      disabled={disabled}
      onClick={onToggle}
      {...{ [dataAttr]: "" }}
      style={{
        display: "inline-flex",
        alignItems: "center",
        width: 40,
        height: 24,
        minWidth: 40,
        minHeight: 24,
        padding: 2,
        borderRadius: 999,
        border: `1px solid ${checked ? INK : "var(--goat2-input-border, #DFDFDF)"}`,
        backgroundColor: checked ? INK : SURFACE_SUBTLE,
        cursor: disabled ? "not-allowed" : "pointer",
        opacity: disabled ? 0.5 : 1,
        justifyContent: checked ? "flex-end" : "flex-start",
        boxSizing: "border-box",
      }}
    >
      <span
        aria-hidden="true"
        style={{
          width: 18,
          height: 18,
          borderRadius: 999,
          backgroundColor: checked ? PRIMARY_INK : MUTED,
        }}
      />
    </button>
  );
}

export function TailscaleProxyRoutingSection(props: TailscaleProxyRoutingSectionProps) {
  // Fleet > Routing for this machine or another one of the fleet (the choice sits above the bands).
  return (
    <RoutingMachineScope
      {...(props.isRemoteSession !== undefined ? { isRemoteSession: props.isRemoteSession } : {})}
      render={(remoteMcpBand) => <TailscaleProxyRoutingBody {...props} remoteMcpBand={remoteMcpBand} />}
    />
  );
}

function TailscaleProxyRoutingBody({
  runtimeOverride,
  onSyncOpenCodex,
  remoteMcpBand,
}: TailscaleProxyRoutingSectionProps & { readonly remoteMcpBand: ReactNode }) {
  const imeForm = useImeSafeFormProps();
  const tr = useWebT();
  const liveRuntime = useFleetRuntimeStatus();
  const runtime = runtimeOverride ?? liveRuntime;
  const data = runtime.data;

  const [cliDisclosureOpen, setCliDisclosureOpen] = useState<boolean | null>(null);
  const [endpointDraft, setEndpointDraft] = useState<string | null>(null);
  const [endpointError, setEndpointError] = useState<string | null>(null);
  const [mutationError, setMutationError] = useState<string | null>(null);

  const ts = data?.tailscale ?? {
    state: "missing" as const,
    statusReason: "not_installed" as const,
    tailnetIpv4: null,
    magicDnsName: null,
    httpsServeEnabled: false,
    proxyRoutingEnabled: false,
  };
  const oc = data?.openCodex ?? {
    tier: "primary" as const,
    role: "standalone" as const,
    healthy: true,
    envIsolated: true as const,
  };
  const cp = data?.cliProxy ?? {
    tier: "secondary" as const,
    enabled: false,
    configured: false,
    endpoint: null,
    routeClass: "none" as const,
    healthy: null,
  };

  const tsRunning = ts.state === "running";
  const tsFailClosed = ts.proxyRoutingEnabled && !tsRunning;
  const effectiveEndpoint = endpointDraft !== null ? endpointDraft : (cp.endpoint ?? "");
  const isCliExpanded = cliDisclosureOpen ?? (cp.enabled || cp.configured);

  const handleToggleTailscaleProxy = async () => {
    if (!tsRunning && !ts.proxyRoutingEnabled) return;
    setMutationError(null);
    try {
      await updateFleetRoutingSettings({ tailscaleProxyRouting: !ts.proxyRoutingEnabled });
    } catch (err) {
      setMutationError(err instanceof Error ? err.message : tr("fleet.routing.saveError"));
    }
  };

  const handleToggleCliProxy = async () => {
    setMutationError(null);
    setEndpointError(null);
    const nextEnabled = !cp.enabled;
    if (nextEnabled && effectiveEndpoint.trim().length > 0) {
      const check = validateCliProxyEndpoint(effectiveEndpoint, {
        tailscaleProxyRouting: ts.proxyRoutingEnabled,
        tailscaleRunning: tsRunning,
      });
      if (!check.ok) {
        setEndpointError(tr(endpointErrorKey(check.reason)));
        return;
      }
      try {
        await updateFleetRoutingSettings({ cliProxyEnabled: true, cliProxyEndpoint: check.normalized });
        setEndpointDraft(null);
      } catch (err) {
        setMutationError(err instanceof Error ? err.message : tr("fleet.routing.saveError"));
      }
      return;
    }
    try {
      await updateFleetRoutingSettings({ cliProxyEnabled: nextEnabled });
    } catch (err) {
      setMutationError(err instanceof Error ? err.message : tr("fleet.routing.saveError"));
    }
  };

  const handleSaveCliEndpoint = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    setMutationError(null);
    const trimmed = effectiveEndpoint.trim();
    if (trimmed.length === 0) {
      setEndpointError(null);
      try {
        await updateFleetRoutingSettings({ cliProxyEnabled: false, cliProxyEndpoint: null });
        setEndpointDraft(null);
      } catch (err) {
        setMutationError(err instanceof Error ? err.message : tr("fleet.routing.saveError"));
      }
      return;
    }
    const check = validateCliProxyEndpoint(trimmed, {
      tailscaleProxyRouting: ts.proxyRoutingEnabled,
      tailscaleRunning: tsRunning,
    });
    if (!check.ok) {
      setEndpointError(tr(endpointErrorKey(check.reason)));
      return;
    }
    setEndpointError(null);
    try {
      await updateFleetRoutingSettings({ cliProxyEnabled: true, cliProxyEndpoint: check.normalized });
      setEndpointDraft(null);
    } catch (err) {
      setMutationError(err instanceof Error ? err.message : tr("fleet.routing.saveError"));
    }
  };

  return (
    <div data-tailscale-proxy-routing-section="" style={{ display: "flex", flexDirection: "column", gap: 16, width: "100%" }}>
      {/* Band 1: Network & Tailscale Proxy Routing */}
      <section aria-label={tr("fleet.routing.bandNetworkTitle")} data-routing-network-band="" style={BAND_STYLE}>
        <div style={ROW_BETWEEN}>
          <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
            <h2 style={{ margin: 0, fontFamily: FONT, fontSize: 15, fontWeight: 600, color: INK }}>
              {tr("fleet.routing.bandNetworkTitle")}
            </h2>
            <p style={{ margin: 0, fontFamily: FONT, fontSize: 12, color: MUTED }}>
              {tr("fleet.routing.routePriority")}
            </p>
          </div>
          <button
            type="button"
            data-routing-refresh-probe=""
            disabled={runtime.phase === "loading"}
            onClick={() => void refreshFleetRuntimeStatus()}
            style={SECONDARY_BTN}
          >
            <RefreshCwIcon size={13} />
            <span>{tr("fleet.routing.retryProbe")}</span>
          </button>
        </div>

        {/* Managed relay allow_proxy=false invariant */}
        <div data-managed-relay-invariant="" style={CALLOUT_FLAT}>
          <ShieldCheckIcon size={15} style={{ color: MUTED, flexShrink: 0 }} />
          <span>{tr("fleet.routing.managedRelayNote")}</span>
        </div>

        {runtime.phase === "error" && runtime.error ? (
          <div role="alert" data-routing-probe-error="" style={ALERT_FLAT}>
            {formatFleetErrorMessage(runtime.error)}
          </div>
        ) : null}

        {mutationError ? (
          <div role="alert" data-routing-mutation-error="" style={ALERT_FLAT}>
            {formatFleetErrorMessage(mutationError)}
          </div>
        ) : null}

        {/* Tailscale Proxy Routing opt-in switch */}
        <div style={{ ...ROW_BETWEEN, paddingTop: 10, borderTop: `1px solid ${BORDER}` }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 3, flex: "1 1 240px" }}>
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <label htmlFor="tailscale-proxy-switch" style={{ fontFamily: FONT, fontSize: 13, fontWeight: 600, color: INK }}>
                {tr("fleet.routing.tailscaleToggleTitle")}
              </label>
              <StatusPill
                label={
                  tsFailClosed
                    ? tr("fleet.routing.tsFailClosedBadge")
                    : tsRunning
                      ? tr("fleet.routing.tsStatusRunning")
                      : tr("fleet.routing.tsStatusUnavailable")
                }
                tone={tsFailClosed ? "warn" : tsRunning ? "ready" : "muted"}
                dot
              />
            </div>
            <div style={{ fontFamily: FONT, fontSize: 12, color: MUTED }}>
              {tsRunning ? tr("fleet.routing.tailscaleToggleDesc") : tr(tailscaleReasonKey(ts.statusReason))}
            </div>
          </div>
          <ToggleSwitch
            id="tailscale-proxy-switch"
            dataAttr="data-tailscale-proxy-switch"
            checked={ts.proxyRoutingEnabled}
            disabled={(!tsRunning && !ts.proxyRoutingEnabled) || runtime.saving}
            label={tr("fleet.routing.tailscaleToggleTitle")}
            onToggle={() => void handleToggleTailscaleProxy()}
          />
        </div>

        {tsFailClosed ? (
          <div role="alert" data-tailscale-fail-closed="" style={ALERT_FLAT}>
            {tr("fleet.routing.tsFailClosedDetail")}
          </div>
        ) : null}

        {/* Telemetry grid (mono tabular-nums) */}
        <dl style={{ ...TELEMETRY_GRID, margin: 0 }}>
          <div>
            <dt style={{ fontFamily: FONT, fontSize: 12, color: MUTED }}>{tr("fleet.routing.fieldStatus")}</dt>
            <dd style={{ margin: "2px 0 0", fontFamily: MONO, fontSize: 12, fontVariantNumeric: "tabular-nums", color: INK }}>
              {tr(tailscaleReasonKey(ts.statusReason))}
            </dd>
          </div>
          <div>
            <dt style={{ fontFamily: FONT, fontSize: 12, color: MUTED }}>{tr("fleet.routing.fieldTailnetIp")}</dt>
            <dd
              data-tailscale-ip=""
              style={{ margin: "2px 0 0", fontFamily: MONO, fontSize: 12, fontVariantNumeric: "tabular-nums", color: INK }}
            >
              {ts.tailnetIpv4 ?? tr("fleet.routing.noneValue")}
            </dd>
          </div>
          <div>
            <dt style={{ fontFamily: FONT, fontSize: 12, color: MUTED }}>{tr("fleet.routing.fieldMagicDns")}</dt>
            <dd
              data-tailscale-dns=""
              style={{ margin: "2px 0 0", fontFamily: MONO, fontSize: 12, overflowWrap: "anywhere", color: INK }}
            >
              {ts.magicDnsName ?? tr("fleet.routing.noneValue")}
            </dd>
          </div>
          <div>
            <dt style={{ fontFamily: FONT, fontSize: 12, color: MUTED }}>{tr("fleet.routing.fieldHttpsServe")}</dt>
            <dd style={{ margin: "2px 0 0", fontFamily: MONO, fontSize: 12, fontVariantNumeric: "tabular-nums", color: INK }}>
              {ts.httpsServeEnabled ? tr("fleet.routing.enabledValue") : tr("fleet.routing.disabledValue")}
            </dd>
          </div>
        </dl>
      </section>

      {/* Band 2: Runtime Tiers (OpenCodex 1st-class / CLI Proxy 2nd-class Optional) */}
      <section aria-label={tr("fleet.runtime.bandTitle")} data-routing-runtime-band="" style={BAND_STYLE}>
        <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
          <h2 style={{ margin: 0, fontFamily: FONT, fontSize: 15, fontWeight: 600, color: INK }}>
            {tr("fleet.runtime.bandTitle")}
          </h2>
          <p style={{ margin: 0, fontFamily: FONT, fontSize: 12, color: MUTED }}>
            {tr("fleet.runtime.bandSubtitle")}
          </p>
        </div>

        {/* Tier 1: OpenCodex Primary */}
        <div data-runtime-opencodex="" style={{ ...ROW_BETWEEN, paddingTop: 10, borderTop: `1px solid ${BORDER}` }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 4, flex: "1 1 260px" }}>
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <span
                aria-hidden="true"
                style={{
                  width: 7,
                  height: 7,
                  borderRadius: 999,
                  backgroundColor: oc.healthy ? READY_COLOR : WARN_COLOR,
                }}
              />
              <span style={{ fontFamily: FONT, fontSize: 13, fontWeight: 600, color: INK }}>
                {tr("fleet.runtime.openCodexBadge")}
              </span>
              <StatusPill label={oc.role.toUpperCase()} tone="muted" dot={false} />
            </div>
            <div style={{ fontFamily: FONT, fontSize: 12, color: MUTED }}>
              {tr("fleet.runtime.openCodexIsolation")}
            </div>
          </div>
          {onSyncOpenCodex ? (
            <button type="button" onClick={onSyncOpenCodex} style={SECONDARY_BTN}>
              {tr("fleet.runtime.syncFleet")}
            </button>
          ) : null}
        </div>

        {/* Tier 2: CLI Proxy Optional Disclosure */}
        <div data-runtime-cliproxy="" style={{ display: "flex", flexDirection: "column", gap: 12, paddingTop: 12, borderTop: `1px solid ${BORDER}` }}>
          <div style={ROW_BETWEEN}>
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              <span style={{ fontFamily: FONT, fontSize: 13, fontWeight: 600, color: INK }}>
                {tr("fleet.runtime.cliProxyBadge")}
              </span>
              <StatusPill
                label={
                  cp.routeClass === "blocked_tailnet_down"
                    ? tr("fleet.runtime.cliProxyBlocked")
                    : cp.enabled
                      ? tr("fleet.runtime.cliProxyActive")
                      : tr("fleet.runtime.cliProxyUnconfigured")
                }
                tone={cp.routeClass === "blocked_tailnet_down" ? "warn" : cp.enabled ? "ready" : "muted"}
                dot={cp.enabled || cp.routeClass === "blocked_tailnet_down"}
              />
            </div>
            <button
              type="button"
              data-cliproxy-disclosure=""
              aria-expanded={isCliExpanded}
              onClick={() => setCliDisclosureOpen(!isCliExpanded)}
              style={SECONDARY_BTN}
            >
              <span>{isCliExpanded ? tr("fleet.runtime.hideOptions") : tr("fleet.runtime.configureOptional")}</span>
              <ChevronDownIcon size={13} />
            </button>
          </div>

          {isCliExpanded ? (
            <div data-cliproxy-panel="" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              <div style={ROW_BETWEEN}>
                <label htmlFor="cli-proxy-switch" style={{ fontFamily: FONT, fontSize: 12, color: MUTED }}>
                  {tr("fleet.runtime.cliProxyEnableLabel")}
                </label>
                <ToggleSwitch
                  id="cli-proxy-switch"
                  dataAttr="data-cliproxy-switch"
                  checked={cp.enabled}
                  disabled={runtime.saving}
                  label={tr("fleet.runtime.cliProxyEnableLabel")}
                  onToggle={() => void handleToggleCliProxy()}
                />
              </div>

              <form {...imeForm} onSubmit={(e) => void handleSaveCliEndpoint(e)} style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                <label htmlFor="cli-proxy-endpoint-input" style={{ fontFamily: FONT, fontSize: 12, fontWeight: 500, color: INK }}>
                  {tr("fleet.runtime.cliProxyEndpointLabel")}
                </label>
                <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                  <input
                    id="cli-proxy-endpoint-input"
                    data-cliproxy-endpoint-input=""
                    type="text"
                    autoComplete="off"
                    spellCheck={false}
                    placeholder={tr("fleet.runtime.cliProxyEndpointPlaceholder")}
                    value={effectiveEndpoint}
                    onChange={(e) => {
                      setEndpointDraft(e.target.value);
                      if (endpointError) setEndpointError(null);
                    }}
                    style={INPUT_STYLE}
                  />
                  <button type="submit" data-cliproxy-save="" disabled={runtime.saving} style={PRIMARY_BTN}>
                    {tr("fleet.runtime.saveEndpoint")}
                  </button>
                </div>
                <div style={{ fontFamily: FONT, fontSize: 12, color: MUTED }}>
                  {tr("fleet.runtime.cliProxyEndpointHint")}
                </div>
                {endpointError ? (
                  <div role="alert" data-cliproxy-endpoint-error="" style={ALERT_FLAT}>
                    {endpointError}
                  </div>
                ) : null}
              </form>
            </div>
          ) : null}
        </div>
      </section>

      {/* Band 3: Remote MCP Connect (M5, #363 / #364) */}
      {remoteMcpBand}
    </div>
  );
}
