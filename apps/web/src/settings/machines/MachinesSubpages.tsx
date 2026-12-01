// Summary rows and breadcrumb detail subpages (Machines › Home and Machines › Relay).
import { useState, useSyncExternalStore } from "react";
import type { FleetAlert, FleetMachine } from "@goat2/contracts-rs";
import { useClient } from "../../host/HostProvider.tsx";
import { useWebT, type WebTranslationKey, type WebTranslationVars } from "../../i18n/index.ts";
import { ChevronRight, FAINT, INK, Laptop, MUTED, mText } from "./MachineControls.tsx";
import {
  deriveHomeHealth,
  deriveRelaySummary,
  machinesPrefs,
  resolveHomeMachine,
  type HomeHealth,
  type MachinesSubpage,
  type RelaySummaryView,
  type RelayUsageOverride,
} from "./machinePrefs.ts";

type WebTranslate = (key: WebTranslationKey, vars?: WebTranslationVars) => string;

function healthLabel(health: HomeHealth, webT: WebTranslate): string {
  if (health === "attention") return webT("settings.machines.home.healthAttention");
  if (health === "reconnecting") return webT("settings.machines.home.healthReconnecting");
  return webT("settings.machines.home.healthHealthy");
}

function healthDotColor(health: HomeHealth): string {
  if (health === "attention") return "var(--goat2-status-warn, #C27A0E)";
  if (health === "reconnecting") return "var(--goat2-disabled-icon, #BDBDBD)";
  return "var(--goat2-status-ready, #1F9D55)";
}

export function formatHomeSummaryLine(
  homeName: string,
  voterCount: number,
  health: HomeHealth,
  webT: WebTranslate,
): string {
  const healthText = healthLabel(health, webT);
  if (voterCount <= 1) {
    return webT("settings.machines.home.summaryOne", {
      name: homeName,
      health: healthText,
    });
  }
  return webT("settings.machines.home.summary", {
    name: homeName,
    count: voterCount,
    health: healthText,
  });
}

export function formatRelaySummaryLine(relay: RelaySummaryView, webT: WebTranslate): string {
  if (relay.showCap) {
    return webT("settings.machines.relay.summaryAtCap", {
      usedMb: relay.usedMb,
      capGb: relay.capGb,
    });
  }
  return webT("settings.machines.relay.summaryUnderCap", {
    usedMb: relay.usedMb,
  });
}

export function FleetTopologySummaryCard({
  machines,
  alerts,
  live,
  relayUsage,
  onOpenSubpage,
}: {
  readonly machines: readonly FleetMachine[];
  readonly alerts: readonly FleetAlert[];
  readonly live: boolean;
  readonly relayUsage?: RelayUsageOverride;
  readonly onOpenSubpage: (subpage: Exclude<MachinesSubpage, null>) => void;
}) {
  const webT = useWebT();
  const prefs = useSyncExternalStore(machinesPrefs.subscribe, machinesPrefs.get, machinesPrefs.get);
  const home = resolveHomeMachine(machines, prefs.designatedHomeNodeId);
  const health = deriveHomeHealth(machines, alerts, live);
  const voterCount = Math.max(1, machines.length);
  const homeName = home?.status.machine.name ?? webT("settings.machines.thisMac");
  const relay = deriveRelaySummary(machines, relayUsage);

  return (
    <section
      aria-label={webT("settings.machines.fleetSummaryAria")}
      data-machines-topology-summary=""
      style={{
        borderRadius: 12,
        boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
        display: "flex",
        flexDirection: "column",
        overflow: "clip",
      }}
    >
      <button
        id="machines-home"
        type="button"
        data-machines-summary-row="home"
        onClick={() => onOpenSubpage("home")}
        style={{
          all: "unset",
          alignItems: "center",
          borderBottom: "1px solid var(--goat2-line, #F0F0F0)",
          boxSizing: "border-box",
          cursor: "pointer",
          display: "flex",
          gap: 12,
          paddingBlock: 12,
          paddingInline: 14,
          width: "100%",
        }}
      >
        <span
          aria-hidden="true"
          style={{
            backgroundColor: healthDotColor(health),
            borderRadius: 999,
            flexShrink: 0,
            height: 7,
            width: 7,
          }}
        />
        <span style={{ ...mText(13, 18, INK, 500), flex: "1 1 0%", fontVariantNumeric: "tabular-nums" }}>
          {formatHomeSummaryLine(homeName, voterCount, health, webT)}
        </span>
        <ChevronRight />
      </button>

      <button
        id="machines-relay"
        type="button"
        data-machines-summary-row="relay"
        onClick={() => onOpenSubpage("relay")}
        style={{
          all: "unset",
          alignItems: "center",
          boxSizing: "border-box",
          cursor: "pointer",
          display: "flex",
          gap: 12,
          paddingBlock: 12,
          paddingInline: 14,
          width: "100%",
        }}
      >
        <span
          aria-hidden="true"
          style={{
            backgroundColor: relay.showCap
              ? "var(--goat2-status-warn, #C27A0E)"
              : "var(--goat2-border-strong, #CCCCCC)",
            borderRadius: 999,
            flexShrink: 0,
            height: 7,
            width: 7,
          }}
        />
        <span style={{ ...mText(13, 18, INK, 500), flex: "1 1 0%", fontVariantNumeric: "tabular-nums" }}>
          {formatRelaySummaryLine(relay, webT)}
        </span>
        <ChevronRight />
      </button>
    </section>
  );
}

function SubpageBreadcrumb({
  sectionLabel,
  onBack,
}: {
  readonly sectionLabel: string;
  readonly onBack: () => void;
}) {
  const webT = useWebT();
  return (
    <nav aria-label="Breadcrumb" style={{ alignItems: "center", display: "flex", gap: 6 }}>
      <button
        type="button"
        data-machines-breadcrumb-back=""
        onClick={onBack}
        style={{
          all: "unset",
          cursor: "pointer",
          ...mText(13, 18, MUTED, 500),
        }}
      >
        {webT("settings.machines.home.breadcrumbBack")}
      </button>
      <span aria-hidden="true" style={mText(13, 18, FAINT)}>
        ›
      </span>
      <span style={mText(13, 18, INK, 600)}>{sectionLabel}</span>
    </nav>
  );
}

export function MachinesHomeSubpage({
  machines,
  alerts,
  live,
  onBack,
}: {
  readonly machines: readonly FleetMachine[];
  readonly alerts: readonly FleetAlert[];
  readonly live: boolean;
  readonly onBack: () => void;
}) {
  const webT = useWebT();
  const client = useClient();
  const prefs = useSyncExternalStore(machinesPrefs.subscribe, machinesPrefs.get, machinesPrefs.get);
  const [notice, setNotice] = useState<string | null>(null);

  const home = resolveHomeMachine(machines, prefs.designatedHomeNodeId);
  const homeNodeId = home?.status.machine.nodeId ?? null;
  const health = deriveHomeHealth(machines, alerts, live);
  const showVoters = machines.length >= 2;

  const handleSetHome = (target: FleetMachine) => {
    machinesPrefs.setDesignatedHome(target.status.machine.nodeId);
    setNotice(webT("settings.machines.home.steppedDownStatus", { name: target.status.machine.name }));
    if (machines[0]?.status.machine.nodeId !== target.status.machine.nodeId) {
      void client.openMachine(target.status.machine);
    }
  };

  const handleStepDown = () => {
    const fallback =
      machines.find(
        (m) => m.status.machine.nodeId !== homeNodeId && m.status.state === "online",
      ) ?? machines.find((m) => m.status.machine.nodeId !== homeNodeId);
    if (!fallback) return;
    handleSetHome(fallback);
  };

  return (
    <div
      id="machines-home"
      data-machines-subpage="home"
      style={{ display: "flex", flexDirection: "column", gap: 20, marginInline: "auto", maxWidth: 1180, width: "100%" }}
    >
      <SubpageBreadcrumb sectionLabel={webT("settings.machines.home.label")} onBack={onBack} />

      <header style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        <div style={{ alignItems: "center", display: "flex", gap: 10 }}>
          <h1 style={{ margin: 0, ...mText(20, 26, INK, 600) }}>{webT("settings.machines.home.title")}</h1>
          <span
            style={{
              alignItems: "center",
              backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
              borderRadius: 999,
              display: "inline-flex",
              gap: 6,
              paddingBlock: 2,
              paddingInline: 9,
              ...mText(11, 16, INK, 500),
            }}
          >
            <span
              aria-hidden="true"
              style={{
                backgroundColor: healthDotColor(health),
                borderRadius: 999,
                height: 6,
                width: 6,
              }}
            />
            {healthLabel(health, webT)}
          </span>
        </div>
        <p style={{ margin: 0, ...mText(13, 18, MUTED) }}>{webT("settings.machines.home.subtitle")}</p>
      </header>

      <section
        style={{
          backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
          borderRadius: 12,
          boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
          display: "flex",
          flexDirection: "column",
          gap: 6,
          padding: 16,
        }}
      >
        <div style={mText(12, 16, FAINT, 500)}>{webT("settings.machines.home.currentLabel")}</div>
        <div style={{ alignItems: "center", display: "flex", gap: 10 }}>
          <Laptop size={18} />
          <div style={mText(14, 20, INK, 600)}>{home?.status.machine.name ?? webT("settings.machines.thisMac")}</div>
        </div>
        {!showVoters ? (
          <p data-home-single-device-note="" style={{ margin: "4px 0 0", ...mText(12, 17, MUTED) }}>
            {webT("settings.machines.home.singleDeviceNote")}
          </p>
        ) : null}
      </section>

      {showVoters ? (
        <section
          aria-label={webT("settings.machines.home.votersTitle")}
          data-home-voter-controls=""
          style={{ display: "flex", flexDirection: "column", gap: 8 }}
        >
          <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
            <div style={mText(13, 18, INK, 600)}>{webT("settings.machines.home.votersTitle")}</div>
            <div style={mText(12, 16, MUTED)}>{webT("settings.machines.home.votersSubtitle")}</div>
          </div>

          {notice ? (
            <div role="status" style={mText(12, 16, "var(--goat2-status-ready, #1F9D55)")}>
              {notice}
            </div>
          ) : null}

          <div
            style={{
              borderRadius: 12,
              boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
              display: "flex",
              flexDirection: "column",
              overflow: "clip",
            }}
          >
            {machines.map((machine, index) => {
              const id = machine.status.machine.nodeId;
              const isHome = id === homeNodeId;
              const isOnline = machine.status.state === "online";
              return (
                <div
                  key={id}
                  data-home-voter-row={id}
                  style={{
                    alignItems: "center",
                    borderBottom: index === machines.length - 1 ? undefined : "1px solid var(--goat2-line, #F0F0F0)",
                    display: "flex",
                    gap: 12,
                    paddingBlock: 12,
                    paddingInline: 14,
                  }}
                >
                  <Laptop size={16} />
                  <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2, minWidth: 0 }}>
                    <div style={{ alignItems: "center", display: "flex", gap: 8 }}>
                      <span style={mText(13, 18, INK, 500)}>{machine.status.machine.name}</span>
                      <span
                        style={{
                          backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
                          borderRadius: 6,
                          paddingBlock: 1,
                          paddingInline: 7,
                          ...mText(11, 16, isHome ? INK : MUTED, isHome ? 600 : 500),
                        }}
                      >
                        {isHome
                          ? webT("settings.machines.home.homeBadge")
                          : webT("settings.machines.home.voterBadge")}
                      </span>
                    </div>
                    <div style={mText(12, 16, MUTED)}>
                      {isOnline
                        ? webT("settings.machines.status.online")
                        : webT("settings.machines.status.switchedOff")}
                    </div>
                  </div>
                  {isHome ? (
                    <button
                      type="button"
                      onClick={handleStepDown}
                      style={{
                        all: "unset",
                        borderRadius: 8,
                        boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                        cursor: "pointer",
                        height: 28,
                        paddingInline: 10,
                        ...mText(12, 16, MUTED, 500),
                      }}
                    >
                      {webT("settings.machines.home.stepDown")}
                    </button>
                  ) : (
                    <button
                      type="button"
                      disabled={!isOnline}
                      onClick={() => handleSetHome(machine)}
                      style={{
                        all: "unset",
                        borderRadius: 8,
                        boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                        cursor: isOnline ? "pointer" : "default",
                        height: 28,
                        opacity: isOnline ? 1 : 0.5,
                        paddingInline: 10,
                        ...mText(12, 16, INK, 500),
                      }}
                    >
                      {webT("settings.machines.home.setAsHome")}
                    </button>
                  )}
                </div>
              );
            })}
          </div>
        </section>
      ) : null}
    </div>
  );
}

export function MachinesRelaySubpage({
  machines,
  relayUsage,
  onBack,
}: {
  readonly machines: readonly FleetMachine[];
  readonly relayUsage?: RelayUsageOverride;
  readonly onBack: () => void;
}) {
  const webT = useWebT();
  const relay = deriveRelaySummary(machines, relayUsage);

  return (
    <div
      id="machines-relay"
      data-machines-subpage="relay"
      style={{ display: "flex", flexDirection: "column", gap: 20, marginInline: "auto", maxWidth: 1180, width: "100%" }}
    >
      <SubpageBreadcrumb sectionLabel={webT("settings.machines.relay.label")} onBack={onBack} />

      <header style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        <h1 style={{ margin: 0, ...mText(20, 26, INK, 600) }}>{webT("settings.machines.relay.title")}</h1>
        <p style={{ margin: 0, ...mText(13, 18, MUTED) }}>{webT("settings.machines.relay.subtitle")}</p>
      </header>

      <div style={{ display: "grid", gap: 12, gridTemplateColumns: "repeat(auto-fit, minmax(220px, 1fr))" }}>
        <div
          style={{
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            borderRadius: 12,
            boxShadow: "var(--goat2-border, #EFEFEF) 0px 0px 0px 1px inset",
            display: "flex",
            flexDirection: "column",
            gap: 4,
            padding: 14,
          }}
        >
          <div style={mText(12, 16, MUTED)}>{webT("settings.machines.relay.todayCardLabel")}</div>
          <div style={{ ...mText(20, 24, INK, 600), fontVariantNumeric: "tabular-nums" }}>
            {formatRelaySummaryLine(relay, webT)}
          </div>
        </div>

        {relay.showCap ? (
          <div
            data-relay-cap-detail=""
            style={{
              backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
              borderRadius: 12,
              boxShadow: "var(--goat2-border, #EFEFEF) 0px 0px 0px 1px inset",
              display: "flex",
              flexDirection: "column",
              gap: 8,
              padding: 14,
            }}
          >
            <div style={{ alignItems: "center", display: "flex", justifyContent: "space-between", gap: 8 }}>
              <span style={mText(12, 16, MUTED)}>{webT("settings.machines.relay.quotaCardLabel")}</span>
              <span style={{ ...mText(12, 16, INK, 600), fontVariantNumeric: "tabular-nums" }}>
                {webT("settings.machines.relay.quotaUsed", { percent: relay.percent })}
              </span>
            </div>
            <div
              style={{
                backgroundColor: "var(--goat2-surface-muted, #E5E5E5)",
                borderRadius: 999,
                height: 6,
                overflow: "hidden",
                width: "100%",
              }}
            >
              <div
                style={{
                  backgroundColor: "var(--goat2-status-warn, #C27A0E)",
                  borderRadius: 999,
                  height: "100%",
                  width: `${relay.percent}%`,
                }}
              />
            </div>
            <div style={mText(12, 16, MUTED)}>
              {webT("settings.machines.relay.quotaNotice", {
                percent: relay.percent,
                capGb: relay.capGb,
              })}
            </div>
          </div>
        ) : null}
      </div>

      <section aria-label={webT("settings.machines.relay.perMachineTitle")} style={{ display: "flex", flexDirection: "column", gap: 8 }}>
        <div style={mText(13, 18, INK, 600)}>{webT("settings.machines.relay.perMachineTitle")}</div>
        <div
          style={{
            borderRadius: 12,
            boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
            display: "flex",
            flexDirection: "column",
            overflow: "clip",
          }}
        >
          {relay.perMachine.length === 0 ? (
            <div style={{ padding: 14, ...mText(12, 16, FAINT) }}>{webT("settings.machines.relay.perMachineEmpty")}</div>
          ) : (
            relay.perMachine.map((entry, index) => {
              const mb = Math.round(entry.usedBytes / (1024 * 1024));
              const pathLabel =
                entry.path === "local"
                  ? webT("settings.machines.detailsRouteLocal")
                  : entry.path === "relay"
                    ? webT("settings.machines.detailsRouteRelay")
                    : webT("settings.machines.directRoute");
              return (
                <div
                  key={entry.nodeId}
                  data-relay-machine-row={entry.nodeId}
                  style={{
                    alignItems: "center",
                    borderBottom:
                      index === relay.perMachine.length - 1 ? undefined : "1px solid var(--goat2-line, #F0F0F0)",
                    display: "flex",
                    gap: 12,
                    paddingBlock: 12,
                    paddingInline: 14,
                  }}
                >
                  <Laptop size={16} />
                  <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2, minWidth: 0 }}>
                    <span style={mText(13, 18, INK, 500)}>{entry.name}</span>
                    <span style={mText(12, 16, MUTED)}>{pathLabel}</span>
                  </div>
                  <span style={{ ...mText(12, 16, INK, 500), fontVariantNumeric: "tabular-nums" }}>
                    {webT("settings.machines.relay.machineTransfer", { usedMb: mb })}
                  </span>
                </div>
              );
            })
          )}
        </div>
      </section>
    </div>
  );
}
