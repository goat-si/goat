// Machine setting controls and live diagnostics disclosure for Settings › Machines.
import { useEffect, useRef, useState, useSyncExternalStore, type CSSProperties, type ReactNode } from "react";
import type { FleetMachine, GoatBotAlertsKnown } from "@goat2/contracts-rs";
import { useClient } from "../../host/HostProvider.tsx";
import type { HostSettings } from "../../host/wire.ts";
import { hostHttpBase } from "../../host/hostHttpBase.ts";
import { notificationPrefs } from "../../notifications/prefs.ts";
import { SECURITY_RED } from "../../fleet/machineActions.tsx";
import { Planned, plannedProps } from "../../planned/Planned.tsx";
import type { PlannedId } from "../../planned/registry.ts";
import { useWebT } from "../../i18n/index.ts";

export const FONT = '"SF Pro", system-ui, sans-serif';
export const INK = "var(--goat2-ink, #0D0D0D)";
export const MUTED = "var(--goat2-muted, #5D5D5D)";
export const FAINT = "var(--goat2-faint, #8F8F8F)";
export const NEEDS_YOU = "var(--goat2-accent-blue, #0169CC)";
export const MONO = "var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace)";

export const mText = (size: number, line: number, color: string, weight?: number): CSSProperties => ({
  boxSizing: "border-box",
  color,
  fontFamily: FONT,
  fontSize: size,
  lineHeight: `${line}px`,
  ...(weight === undefined ? {} : { fontWeight: weight, fontVariationSettings: `"wght" ${weight}` }),
});

export function Laptop({ size, color = INK }: { readonly size: number; readonly color?: string }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path
        d="M4 6.5A1.5 1.5 0 0 1 5.5 5h13A1.5 1.5 0 0 1 20 6.5V16H4z"
        fill="none"
        stroke={color}
        strokeWidth="1.5"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      <path d="M2 18.5h20" fill="none" stroke={color} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

export function Plus({ color = INK }: { readonly color?: string }) {
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path d="M12 5v14M5 12h14" fill="none" stroke={color} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

export function ChevronRight({ rotated = false, color = MUTED }: { readonly rotated?: boolean; readonly color?: string }) {
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      aria-hidden="true"
      style={{ flexShrink: 0, transform: rotated ? "rotate(90deg)" : undefined }}
    >
      <path d="m9 6 6 6-6 6" fill="none" stroke={color} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

export function MetricCard({
  label,
  value,
  unit,
}: {
  readonly label: string;
  readonly value: string;
  readonly unit?: string | undefined;
}) {
  return (
    <div
      style={{
        backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
        borderRadius: 12,
        boxShadow: "var(--goat2-border, #EFEFEF) 0px 0px 0px 1px inset",
        boxSizing: "border-box",
        display: "flex",
        flex: "1 1 0%",
        flexDirection: "column",
        gap: 4,
        minWidth: 130,
        paddingBlock: 12,
        paddingInline: 14,
      }}
    >
      <div style={mText(12, 16, MUTED)}>{label}</div>
      <div style={{ alignItems: "baseline", display: "flex", gap: 6 }}>
        <div style={{ ...mText(20, 24, INK, 600), fontVariantNumeric: "tabular-nums" }}>{value}</div>
        {unit === undefined ? null : <div style={mText(12, 16, FAINT)}>{unit}</div>}
      </div>
    </div>
  );
}

export function MachineSwitch({
  on,
  label,
  disabled = false,
  testId,
  onChange,
}: {
  readonly on: boolean;
  readonly label: string;
  readonly disabled?: boolean;
  readonly testId?: string;
  readonly onChange: (next: boolean) => void;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={on}
      aria-label={label}
      data-machine-control={testId}
      disabled={disabled}
      onClick={() => onChange(!on)}
      style={{
        all: "unset",
        backgroundColor: on ? INK : "var(--goat2-toggle-off, #D9D9D9)",
        borderRadius: 999,
        boxSizing: "border-box",
        cursor: disabled ? "default" : "pointer",
        display: "flex",
        flexShrink: 0,
        height: 20,
        justifyContent: on ? "end" : "start",
        opacity: disabled ? 0.6 : 1,
        padding: 2,
        width: 32,
      }}
    >
      <span
        style={{
          backgroundColor: "var(--goat2-primary-ink, #FFFFFF)",
          borderRadius: 999,
          flexShrink: 0,
          height: 16,
          width: 16,
        }}
      />
    </button>
  );
}

export function PlannedToggle({ id, on }: { readonly id: PlannedId; readonly on: boolean }) {
  return (
    <div
      role="switch"
      aria-checked={on}
      {...plannedProps(id)}
      style={{
        backgroundColor: on ? INK : "var(--goat2-toggle-off, #D9D9D9)",
        borderRadius: 999,
        boxSizing: "border-box",
        cursor: "default",
        display: "flex",
        flexShrink: 0,
        height: 20,
        justifyContent: on ? "end" : "start",
        opacity: 0.5,
        padding: 2,
        width: 32,
      }}
    >
      <div
        style={{
          backgroundColor: "var(--goat2-primary-ink, #FFFFFF)",
          borderRadius: 999,
          flexShrink: 0,
          height: 16,
          width: 16,
        }}
      />
    </div>
  );
}

export function PlannedButton({
  id,
  children,
  framed = true,
}: {
  readonly id: PlannedId;
  readonly children: ReactNode;
  readonly framed?: boolean;
}) {
  return (
    <button
      type="button"
      disabled
      {...plannedProps(id)}
      style={{
        all: "unset",
        alignItems: "center",
        borderRadius: 8,
        boxShadow: framed ? "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset" : undefined,
        boxSizing: "border-box",
        cursor: "default",
        display: "flex",
        flexShrink: 0,
        gap: 6,
        height: framed ? 30 : 28,
        opacity: 0.5,
        paddingInline: framed ? 12 : 8,
      }}
    >
      {children}
    </button>
  );
}

export function Row({
  title,
  line,
  control,
  extra,
  last,
  planned,
}: {
  readonly title: string;
  readonly line: string;
  readonly control: ReactNode;
  readonly extra?: ReactNode;
  readonly last?: boolean;
  readonly planned?: PlannedId;
}) {
  return (
    <div
      style={{
        alignItems: extra ? "start" : "center",
        borderBottom: last ? undefined : "1px solid var(--goat2-line, #F0F0F0)",
        boxSizing: "border-box",
        display: "flex",
        gap: 12,
        paddingBlock: 12,
        paddingInline: 14,
      }}
    >
      <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 8, minWidth: 0 }}>
        <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
          <div style={{ alignItems: "center", display: "flex", gap: 8 }}>
            <div style={mText(13, 18, INK, 500)}>{title}</div>
            {planned === undefined ? null : <Planned id={planned} />}
          </div>
          <div style={mText(12, 16, MUTED)}>{line}</div>
        </div>
        {extra}
      </div>
      {control}
    </div>
  );
}

export function Chip({ children, faint = false }: { readonly children: string; readonly faint?: boolean }) {
  return (
    <div
      style={{
        alignItems: "center",
        backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
        borderRadius: 6,
        display: "flex",
        flexShrink: 0,
        height: 22,
        paddingInline: 8,
        ...mText(12, 16, faint ? FAINT : MUTED),
        whiteSpace: "pre",
      }}
    >
      {children}
    </div>
  );
}

type EnabledBotAlerts = Exclude<GoatBotAlertsKnown, "off">;

function asEnabledBotAlerts(value: string | undefined): EnabledBotAlerts | null {
  if (value === "needs_you" || value === "needs_you_and_results") return value;
  return null;
}

export function OnThisMachineSection() {
  const webT = useWebT();
  const client = useClient();

  const notifSnapshot = useSyncExternalStore(notificationPrefs.subscribe, notificationPrefs.get, notificationPrefs.get);
  const [hostSettings, setHostSettings] = useState<HostSettings | null>(null);
  const [notifSaving, setNotifSaving] = useState(false);
  const [notifError, setNotifError] = useState<string | null>(null);

  const lastEnabledAlertRef = useRef<EnabledBotAlerts>(
    asEnabledBotAlerts(notifSnapshot.botAlerts) ?? "needs_you",
  );

  // oxlint-disable-next-line goat/react-effect-budget -- subscribe to live HostSettings feed for phone notification alerts toggle
  useEffect(() => client.watchSettings(setHostSettings), [client]);

  const effectiveAlerts = hostSettings?.goatBotAlerts ?? notifSnapshot.botAlerts;
  const enabledCandidate = asEnabledBotAlerts(effectiveAlerts);
  if (enabledCandidate !== null) {
    lastEnabledAlertRef.current = enabledCandidate;
  }
  const phoneAlertsOn = effectiveAlerts !== "off";

  const handleTogglePhoneNotifications = (next: boolean) => {
    if (notifSaving) return;
    const nextValue: GoatBotAlertsKnown = next ? lastEnabledAlertRef.current : "off";
    setNotifSaving(true);
    setNotifError(null);
    void client
      .updateSettings({ goatBotAlerts: nextValue })
      .then((result) => {
        setNotifSaving(false);
        if (result.ok) {
          setHostSettings((prev) => (prev ? { ...prev, goatBotAlerts: nextValue } : prev));
          if (!notifSnapshot.botAlertsOnHost) {
            void notificationPrefs.setBotAlerts(client, nextValue);
          }
          return;
        }
        setNotifError(result.error?.message ?? webT("settings.machines.phoneNotificationsError"));
      })
      .catch(() => {
        setNotifSaving(false);
        setNotifError(webT("settings.machines.phoneNotificationsError"));
      });
  };

  return (
    <section aria-label={webT("settings.machines.onThisMac")} style={{ display: "flex", flexDirection: "column", gap: 8 }}>
      <div style={{ alignItems: "center", display: "flex", height: 24 }}>
        <div style={mText(13, 18, INK, 600)}>{webT("settings.machines.onThisMac")}</div>
      </div>
      <div
        style={{
          borderRadius: 12,
          boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
          display: "flex",
          flexDirection: "column",
          overflow: "clip",
        }}
      >
        <Row
          title={webT("settings.machines.runAgentsTitle")}
          line={webT("settings.machines.runAgentsLine")}
          planned="machines-run-agents"
          control={<PlannedToggle id="machines-run-agents" on />}
        />
        <Row
          title={webT("settings.machines.letConnectTitle")}
          line={webT("settings.machines.letConnectLine")}
          planned="machines-connect"
          control={<PlannedToggle id="machines-connect" on={false} />}
          extra={
            <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 6, opacity: 0.6 }}>
              <div style={mText(12, 16, FAINT)}>{webT("settings.machines.reachableFrom")}</div>
              <Chip>{webT("settings.machines.sameNetwork")}</Chip>
              <Chip>{webT("settings.machines.yourTailnet")}</Chip>
              <Chip faint>{webT("settings.machines.directRoute")}</Chip>
            </div>
          }
        />
        <Row
          title={webT("settings.machines.phoneNotificationsTitle")}
          line={notifError ?? webT("settings.machines.phoneNotificationsLine")}
          last
          control={
            <MachineSwitch
              testId="phone-notifications"
              label={webT("settings.machines.phoneNotificationsTitle")}
              on={phoneAlertsOn}
              disabled={notifSaving}
              onChange={handleTogglePhoneNotifications}
            />
          }
        />
      </div>
      {notifError ? (
        <div role="alert" style={mText(12, 16, SECURITY_RED)}>
          {notifError}
        </div>
      ) : null}
    </section>
  );
}

function copyText(value: string, onDone: () => void): void {
  if (typeof navigator === "undefined" || !navigator.clipboard?.writeText) return;
  void navigator.clipboard.writeText(value).then(onDone).catch(() => {});
}

export function MachineDetailsDisclosure({
  machine,
  current,
}: {
  readonly machine: FleetMachine;
  readonly current: boolean;
}) {
  const webT = useWebT();
  const [open, setOpen] = useState(false);
  const [copiedField, setCopiedField] = useState<string | null>(null);
  const copiedTimerRef = useRef<number | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- clear copy feedback timer on unmount
  useEffect(() => {
    return () => {
      if (copiedTimerRef.current !== null) {
        window.clearTimeout(copiedTimerRef.current);
        copiedTimerRef.current = null;
      }
    };
  }, []);

  const nodeId = machine.status.machine.nodeId;
  const endpoint = current
    ? hostHttpBase() || (typeof window !== "undefined" ? window.location.origin : "http://127.0.0.1:8787")
    : null;
  const mcpUrl = endpoint !== null ? `${endpoint.replace(/\/$/, "")}/mcp` : null;

  const routeLabel = current
    ? webT("settings.machines.detailsRouteLocal")
    : machine.status.path === "relay"
      ? webT("settings.machines.detailsRouteRelay")
      : machine.status.directRoute === "lan"
        ? webT("settings.machines.detailsRouteLan")
        : machine.status.directRoute === "tailscale"
          ? webT("settings.machines.detailsRouteDirectMesh")
          : webT("settings.machines.directRoute");

  const handleCopy = (field: string, value: string) => {
    copyText(value, () => {
      setCopiedField(field);
      if (copiedTimerRef.current !== null) {
        window.clearTimeout(copiedTimerRef.current);
      }
      copiedTimerRef.current = window.setTimeout(() => {
        setCopiedField((prev) => (prev === field ? null : prev));
        copiedTimerRef.current = null;
      }, 1800);
    });
  };

  return (
    <section
      aria-label={webT("settings.machines.details")}
      data-machine-details=""
      style={{
        borderRadius: 12,
        boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
        display: "flex",
        flexDirection: "column",
        overflow: "clip",
      }}
    >
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpen((prev) => !prev)}
        style={{
          all: "unset",
          alignItems: "center",
          boxSizing: "border-box",
          cursor: "pointer",
          display: "flex",
          gap: 10,
          paddingBlock: 12,
          paddingInline: 14,
          width: "100%",
        }}
      >
        <ChevronRight rotated={open} />
        <span style={mText(13, 18, INK, 600)}>{webT("settings.machines.details")}</span>
        <span
          style={{
            ...mText(12, 16, FAINT),
            flex: "1 1 0%",
            overflow: "hidden",
            textOverflow: "ellipsis",
            whiteSpace: "nowrap",
          }}
        >
          {webT("settings.machines.detailsSummary")}
        </span>
      </button>

      {open ? (
        <div
          data-machine-details-panel=""
          style={{
            borderTop: "1px solid var(--goat2-line, #F0F0F0)",
            display: "grid",
            gridTemplateColumns: "minmax(120px, 160px) minmax(0, 1fr)",
            rowGap: 10,
            columnGap: 14,
            paddingBlock: 12,
            paddingInline: 14,
          }}
        >
          <span style={mText(12, 18, FAINT)}>{webT("settings.machines.detailsNodeId")}</span>
          <div style={{ alignItems: "center", display: "flex", gap: 8, justifyContent: "space-between", minWidth: 0 }}>
            <code style={{ ...mText(12, 18, INK), fontFamily: MONO, overflowWrap: "anywhere" }}>{nodeId}</code>
            <button
              type="button"
              onClick={() => handleCopy("nodeId", nodeId)}
              style={{
                all: "unset",
                borderRadius: 6,
                boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                cursor: "pointer",
                flexShrink: 0,
                paddingBlock: 3,
                paddingInline: 8,
                ...mText(11, 15, INK, 500),
              }}
            >
              {copiedField === "nodeId" ? webT("settings.machines.detailsCopied") : webT("settings.machines.detailsCopy")}
            </button>
          </div>

          <span style={mText(12, 18, FAINT)}>{webT("settings.machines.detailsVersion")}</span>
          <span style={{ ...mText(12, 18, INK), fontVariantNumeric: "tabular-nums" }}>
            {machine.status.version ? `GOAT ${machine.status.version}` : "—"}
          </span>

          <span style={mText(12, 18, FAINT)}>{webT("settings.machines.detailsRoute")}</span>
          <span style={mText(12, 18, INK)}>{routeLabel}</span>

          <span style={mText(12, 18, FAINT)}>{webT("settings.machines.detailsLastSeen")}</span>
          <span style={{ ...mText(12, 18, INK), fontVariantNumeric: "tabular-nums" }}>
            {machine.status.lastSeenAt ?? webT("settings.machines.detailsNow")}
          </span>

          {endpoint !== null ? (
            <>
              <span style={mText(12, 18, FAINT)}>{webT("settings.machines.detailsEndpoint")}</span>
              <code style={{ ...mText(12, 18, MUTED), fontFamily: MONO, overflowWrap: "anywhere" }}>{endpoint}</code>
            </>
          ) : null}

          {mcpUrl !== null ? (
            <>
              <span style={mText(12, 18, FAINT)}>{webT("settings.machines.detailsMcpUrl")}</span>
              <div style={{ alignItems: "center", display: "flex", gap: 8, justifyContent: "space-between", minWidth: 0 }}>
                <code style={{ ...mText(12, 18, INK), fontFamily: MONO, overflowWrap: "anywhere" }}>{mcpUrl}</code>
                <button
                  type="button"
                  onClick={() => handleCopy("mcpUrl", mcpUrl)}
                  style={{
                    all: "unset",
                    borderRadius: 6,
                    boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                    cursor: "pointer",
                    flexShrink: 0,
                    paddingBlock: 3,
                    paddingInline: 8,
                    ...mText(11, 15, INK, 500),
                  }}
                >
                  {copiedField === "mcpUrl" ? webT("settings.machines.detailsCopied") : webT("settings.machines.detailsCopy")}
                </button>
              </div>
            </>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
