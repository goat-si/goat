// Interactive controls, diagnostics disclosure, and Add-a-machine panel for Settings › Machines.
import { useEffect, useState, useSyncExternalStore, type CSSProperties, type ReactNode } from "react";
import type { FleetMachine } from "@goat2/contracts-rs";
import { useClient } from "../../host/HostProvider.tsx";
import type { HostSettings } from "../../host/wire.ts";
import { hostHttpBase } from "../../host/hostHttpBase.ts";
import { notificationPrefs } from "../../notifications/prefs.ts";
import { SECURITY_RED } from "../../fleet/machineActions.tsx";
import { useWebT } from "../../i18n/index.ts";
import { machinesPrefs } from "./machinePrefs.ts";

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

export function Row({
  title,
  line,
  control,
  extra,
  last,
}: {
  readonly title: string;
  readonly line: string;
  readonly control: ReactNode;
  readonly extra?: ReactNode;
  readonly last?: boolean;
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
          <div style={mText(13, 18, INK, 500)}>{title}</div>
          <div style={mText(12, 16, MUTED)}>{line}</div>
        </div>
        {extra}
      </div>
      {control}
    </div>
  );
}

export function Chip({ children, active = true }: { readonly children: string; readonly active?: boolean }) {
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
        ...mText(12, 16, active ? INK : FAINT, active ? 500 : undefined),
        whiteSpace: "pre",
      }}
    >
      {children}
    </div>
  );
}

export function OnThisMachineSection({ machine }: { readonly machine: FleetMachine }) {
  const webT = useWebT();
  const client = useClient();
  const nodeId = machine.status.machine.nodeId;
  const prefsState = useSyncExternalStore(machinesPrefs.subscribe, machinesPrefs.get, machinesPrefs.get);
  const localPrefs = prefsState.byNodeId[nodeId] ?? { runAgents: true, allowConnections: true };

  const notifSnapshot = useSyncExternalStore(notificationPrefs.subscribe, notificationPrefs.get, notificationPrefs.get);
  const [hostSettings, setHostSettings] = useState<HostSettings | null>(null);
  const [notifSaving, setNotifSaving] = useState(false);
  const [notifError, setNotifError] = useState<string | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- subscribe to live HostSettings feed for phone notification alerts toggle
  useEffect(() => client.watchSettings(setHostSettings), [client]);

  const effectiveAlerts = hostSettings?.goatBotAlerts ?? notifSnapshot.botAlerts;
  const phoneAlertsOn = effectiveAlerts !== "off";

  const handleTogglePhoneNotifications = (next: boolean) => {
    if (notifSaving) return;
    const nextValue = next ? "needs_you" : "off";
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
          control={
            <MachineSwitch
              testId="run-agents"
              label={webT("settings.machines.runAgentsTitle")}
              on={localPrefs.runAgents}
              onChange={(next) => machinesPrefs.setRunAgents(nodeId, next)}
            />
          }
        />
        <Row
          title={webT("settings.machines.letConnectTitle")}
          line={webT("settings.machines.letConnectLine")}
          control={
            <MachineSwitch
              testId="allow-connections"
              label={webT("settings.machines.letConnectTitle")}
              on={localPrefs.allowConnections}
              onChange={(next) => machinesPrefs.setAllowConnections(nodeId, next)}
            />
          }
          extra={
            <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 6 }}>
              <div style={mText(12, 16, FAINT)}>{webT("settings.machines.reachableFrom")}</div>
              <Chip active={localPrefs.allowConnections}>{webT("settings.machines.sameNetwork")}</Chip>
              <Chip active={localPrefs.allowConnections}>{webT("settings.machines.yourTailnet")}</Chip>
              <Chip active={localPrefs.allowConnections}>{webT("settings.machines.directRoute")}</Chip>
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

  const nodeId = machine.status.machine.nodeId;
  const endpoint = hostHttpBase() || (typeof window !== "undefined" ? window.location.origin : "http://127.0.0.1:8787");
  const mcpUrl = `${endpoint.replace(/\/$/, "")}/mcp`;
  const routeLabel = current
    ? webT("settings.machines.detailsRouteLocal")
    : machine.status.path === "relay"
      ? webT("settings.machines.detailsRouteRelay")
      : webT("settings.machines.detailsRouteDirect", {
          route: machine.status.directRoute ?? "lan",
        });

  const handleCopy = (field: string, value: string) => {
    copyText(value, () => {
      setCopiedField(field);
      window.setTimeout(() => setCopiedField((prev) => (prev === field ? null : prev)), 1800);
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
        <span style={{ ...mText(12, 16, FAINT), flex: "1 1 0%", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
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
                paddingBlock: 3,
                paddingInline: 8,
                flexShrink: 0,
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

          <span style={mText(12, 18, FAINT)}>{webT("settings.machines.detailsEndpoint")}</span>
          <code style={{ ...mText(12, 18, MUTED), fontFamily: MONO, overflowWrap: "anywhere" }}>{endpoint}</code>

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
                paddingBlock: 3,
                paddingInline: 8,
                flexShrink: 0,
                ...mText(11, 15, INK, 500),
              }}
            >
              {copiedField === "mcpUrl" ? webT("settings.machines.detailsCopied") : webT("settings.machines.detailsCopy")}
            </button>
          </div>
        </div>
      ) : null}
    </section>
  );
}

const INSTALL_COMMAND = "curl -fsSL https://get.goat.dev/install.sh | sh";

export function AddMachineDrawer({ onClose }: { readonly onClose: () => void }) {
  const webT = useWebT();
  const client = useClient();
  const [nodeId, setNodeId] = useState("");
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [copiedCmd, setCopiedCmd] = useState(false);

  const handleSubmit = () => {
    const trimmedId = nodeId.trim();
    if (!trimmedId) {
      setErrorMessage(webT("settings.machines.addNodeIdRequired"));
      return;
    }
    const displayName = name.trim() || trimmedId;
    setBusy(true);
    setErrorMessage(null);
    setStatusMessage(null);
    void client
      .openMachine({ nodeId: trimmedId, name: displayName })
      .then((result) => {
        setBusy(false);
        if (result.ok) {
          setStatusMessage(webT("settings.machines.addConnected", { name: displayName }));
          setNodeId("");
          setName("");
          return;
        }
        setErrorMessage(result.error?.message ?? webT("app.hostRefused"));
      })
      .catch(() => {
        setBusy(false);
        setErrorMessage(webT("app.hostRefused"));
      });
  };

  return (
    <section
      aria-label={webT("settings.machines.addDrawerTitle")}
      data-add-machine-drawer=""
      style={{
        backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
        borderRadius: 12,
        boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
        display: "flex",
        flexDirection: "column",
        gap: 12,
        padding: 16,
      }}
    >
      <div style={{ alignItems: "flex-start", display: "flex", gap: 12, justifyContent: "space-between" }}>
        <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
          <div style={mText(14, 20, INK, 600)}>{webT("settings.machines.addDrawerTitle")}</div>
          <div style={mText(12, 16, MUTED)}>{webT("settings.machines.addDrawerSubtitle")}</div>
        </div>
        <button
          type="button"
          onClick={onClose}
          style={{
            all: "unset",
            borderRadius: 6,
            boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
            cursor: "pointer",
            paddingBlock: 4,
            paddingInline: 10,
            ...mText(12, 16, MUTED, 500),
          }}
        >
          {webT("settings.machines.addClose")}
        </button>
      </div>

      <div style={{ display: "grid", gap: 10, gridTemplateColumns: "repeat(auto-fit, minmax(220px, 1fr))" }}>
        <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <span style={mText(12, 16, INK, 500)}>{webT("settings.machines.addNodeIdLabel")}</span>
          <input
            aria-label={webT("settings.machines.addNodeIdLabel")}
            value={nodeId}
            disabled={busy}
            onChange={(e) => {
              setNodeId(e.target.value);
              setErrorMessage(null);
            }}
            placeholder={webT("settings.machines.addNodeIdPlaceholder")}
            style={{
              backgroundColor: "var(--goat2-surface, #FFFFFF)",
              border: "1px solid var(--goat2-input-border, #DADADA)",
              borderRadius: 8,
              boxSizing: "border-box",
              padding: "7px 10px",
              ...mText(13, 18, INK),
              fontFamily: MONO,
            }}
          />
        </label>
        <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <span style={mText(12, 16, INK, 500)}>{webT("settings.machines.addNameLabel")}</span>
          <input
            aria-label={webT("settings.machines.addNameLabel")}
            value={name}
            disabled={busy}
            onChange={(e) => setName(e.target.value)}
            placeholder={webT("settings.machines.addNamePlaceholder")}
            style={{
              backgroundColor: "var(--goat2-surface, #FFFFFF)",
              border: "1px solid var(--goat2-input-border, #DADADA)",
              borderRadius: 8,
              boxSizing: "border-box",
              padding: "7px 10px",
              ...mText(13, 18, INK),
            }}
          />
        </label>
      </div>

      <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 10 }}>
        <button
          type="button"
          disabled={busy}
          onClick={handleSubmit}
          style={{
            all: "unset",
            backgroundColor: INK,
            borderRadius: 8,
            cursor: busy ? "default" : "pointer",
            opacity: busy ? 0.6 : 1,
            paddingBlock: 6,
            paddingInline: 14,
            ...mText(12, 16, "var(--goat2-primary-ink, #FFFFFF)", 500),
          }}
        >
          {busy ? webT("settings.machines.addConnecting") : webT("settings.machines.addConnectAction")}
        </button>
        {statusMessage ? (
          <span role="status" style={mText(12, 16, "var(--goat2-status-ready, #1F9D55)")}>
            {statusMessage}
          </span>
        ) : null}
        {errorMessage ? (
          <span role="alert" style={mText(12, 16, SECURITY_RED)}>
            {errorMessage}
          </span>
        ) : null}
      </div>

      <div
        style={{
          borderTop: "1px solid var(--goat2-line, #EAEAEA)",
          display: "flex",
          flexDirection: "column",
          gap: 6,
          paddingTop: 10,
        }}
      >
        <div style={mText(12, 16, FAINT, 500)}>{webT("settings.machines.addInstallLabel")}</div>
        <div style={{ alignItems: "center", display: "flex", gap: 8, justifyContent: "space-between", flexWrap: "wrap" }}>
          <code
            style={{
              backgroundColor: "var(--goat2-surface, #FFFFFF)",
              border: "1px solid var(--goat2-border, #ECECEC)",
              borderRadius: 6,
              flex: "1 1 240px",
              fontFamily: MONO,
              fontSize: 12,
              lineHeight: "18px",
              color: INK,
              padding: "5px 9px",
              overflowWrap: "anywhere",
            }}
          >
            {INSTALL_COMMAND}
          </code>
          <button
            type="button"
            onClick={() =>
              copyText(INSTALL_COMMAND, () => {
                setCopiedCmd(true);
                window.setTimeout(() => setCopiedCmd(false), 1800);
              })
            }
            style={{
              all: "unset",
              backgroundColor: "var(--goat2-surface, #FFFFFF)",
              borderRadius: 6,
              boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
              cursor: "pointer",
              paddingBlock: 5,
              paddingInline: 10,
              ...mText(12, 16, INK, 500),
            }}
          >
            {copiedCmd ? webT("settings.machines.addCopied") : webT("settings.machines.addCopyCommand")}
          </button>
        </div>
      </div>
    </section>
  );
}
