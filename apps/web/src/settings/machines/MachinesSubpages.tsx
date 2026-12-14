// Summary rows and breadcrumb detail subpages (Machines › Home and Machines › Relay).
// Strictly driven by host-reported metadata via fleetControlMeta.ts (never fabricates numbers).
import { useState } from "react";
import type { FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";
import { canStepDownWebHub, evaluateWebHubCandidate, summarizeFleetHub } from "@goat2/client";
import type { FleetHubMutationOptions } from "../../fleet/fleetControlClient.ts";
import {
  formatRelayBytes,
  readHostControlPlaneMetadata,
  readHostHomeMetadata,
  readHostRelayMetadata,
  shouldShowRelayCap,
  shouldShowDeviceRelayWarning,
  type HostHomeMetadata,
  type HostRelayMetadata,
} from "../../fleet/fleetControlMeta.ts";
import { TailscaleProxyRoutingSection } from "../../fleet/TailscaleProxyRoutingSection.tsx";
import { fleetMachineState } from "../../fleet/machineState.ts";
import { localizeHostError } from "../../i18n/hostErrors";
import { useWebT, type WebTranslationKey, type WebTranslationVars } from "../../i18n/index.ts";
import {
  HubBadge,
  HubConfirmPanel,
  HubRecoveryBanner,
  hubDisabledReasonText,
  type SetHomeHandler,
  type StepDownHandler,
} from "./HubRoleControls.tsx";
import { ChevronRight, FAINT, INK, Laptop, MUTED, NEEDS_YOU, mText } from "./MachineControls.tsx";

type WebTranslate = (key: WebTranslationKey, vars?: WebTranslationVars) => string;

export type MachinesSubpage = "home" | "relay" | null;

export function parseMachinesSubpage(
  subpage?: string | null,
  hash?: string | null,
): MachinesSubpage {
  if (subpage === "home" || subpage === "relay") return subpage;
  const normalizedHash = (hash ?? "").replace(/^#/, "").trim().toLowerCase();
  if (normalizedHash === "home" || normalizedHash === "machines-home") return "home";
  if (normalizedHash === "relay" || normalizedHash === "machines-relay") return "relay";
  return null;
}

function homeHealthState(
  home: HostHomeMetadata,
  live: boolean,
): "healthy" | "attention" | "reconnecting" | "unknown" {
  if (!live) return "reconnecting";
  if (home.healthy === null) return "unknown";
  return home.healthy ? "healthy" : "attention";
}

function healthLabel(
  health: "healthy" | "attention" | "reconnecting" | "unknown",
  webT: WebTranslate,
): string | null {
  if (health === "unknown") return null;
  if (health === "attention") return webT("settings.machines.home.healthAttention");
  if (health === "reconnecting") return webT("settings.machines.home.healthReconnecting");
  return webT("settings.machines.home.healthHealthy");
}

/** Outside the Fleet panel: blue-only for attention, grey when away/unreported, none when healthy. */
function healthDotColor(health: "healthy" | "attention" | "reconnecting" | "unknown"): string | null {
  if (health === "attention") return NEEDS_YOU;
  if (health === "reconnecting" || health === "unknown") return "var(--goat2-disabled-icon, #BDBDBD)";
  return null;
}

/** Solo machine with control plane disabled: never synthesize FleetHome or quorum health, just name this machine honestly. */
function soloLocalMachine(snapshot: FleetSnapshot | null): FleetMachine | null {
  if (snapshot === null || snapshot.machines.length !== 1) return null;
  if (readHostHomeMetadata(snapshot) !== null || readHostControlPlaneMetadata(snapshot) !== null) return null;
  return snapshot.machines[0] ?? null;
}

export function formatHomeSummaryLine(
  home: HostHomeMetadata | null,
  live: boolean,
  webT: WebTranslate,
  soloMachine: FleetMachine | null = null,
): string {
  if (home === null) {
    if (soloMachine !== null) {
      const name = soloMachine.status.machine.name.trim() || webT("settings.machines.thisMac");
      return `${webT("settings.machines.home.label")} · ${name}`;
    }
    return webT("settings.machines.home.notReportedSummary");
  }
  const healthText = healthLabel(homeHealthState(home, live), webT);
  if (healthText === null) {
    const voters =
      home.voterCount === 1
        ? webT("settings.machines.home.summaryOne", { name: home.name, health: "" })
        : webT("settings.machines.home.summary", { name: home.name, count: home.voterCount, health: "" });
    return voters.replace(/\s*·\s*$/, "");
  }
  if (home.voterCount === 1) {
    return webT("settings.machines.home.summaryOne", {
      name: home.name,
      health: healthText,
    });
  }
  return webT("settings.machines.home.summary", {
    name: home.name,
    count: home.voterCount,
    health: healthText,
  });
}

export function formatRelaySummaryLine(
  relay: HostRelayMetadata | null,
  webT: WebTranslate,
): string {
  if (relay === null) return webT("settings.machines.relay.notReportedSummary");
  const used = formatRelayBytes(relay.bytesToday);
  if (shouldShowRelayCap(relay) && relay.capBytes !== null) {
    return `${webT("relay.summary", { used })} · ${webT("relay.scope")} · ${webT("relay.fleetWarning", { threshold: formatRelayBytes(relay.capBytes) })}`;
  }
  return `${webT("relay.summary", { used })} · ${webT("relay.scope")}`;
}

export function FleetTopologySummaryCard({
  snapshot,
  live,
  onOpenSubpage,
}: {
  readonly snapshot: FleetSnapshot | null;
  readonly live: boolean;
  readonly onOpenSubpage: (subpage: Exclude<MachinesSubpage, null>) => void;
}) {
  const webT = useWebT();
  const home = readHostHomeMetadata(snapshot);
  const soloMachine = soloLocalMachine(snapshot);
  const relay = readHostRelayMetadata(snapshot);
  const homeDot =
    home === null
      ? soloMachine !== null
        ? null
        : healthDotColor("unknown")
      : healthDotColor(homeHealthState(home, live));
  const relayCapWarn = shouldShowRelayCap(relay);
  const relayDot = relayCapWarn
    ? NEEDS_YOU
    : relay === null
      ? "var(--goat2-disabled-icon, #BDBDBD)"
      : null;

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
        {homeDot === null ? null : (
          <span
            aria-hidden="true"
            style={{
              backgroundColor: homeDot,
              borderRadius: 999,
              flexShrink: 0,
              height: 7,
              width: 7,
            }}
          />
        )}
        <span
          style={{
            ...mText(13, 18, home === null && soloMachine === null ? MUTED : INK, 500),
            flex: "1 1 0%",
            fontVariantNumeric: "tabular-nums",
          }}
        >
          {formatHomeSummaryLine(home, live, webT, soloMachine)}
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
        {relayDot === null ? null : (
          <span
            aria-hidden="true"
            style={{
              backgroundColor: relayDot,
              borderRadius: 999,
              flexShrink: 0,
              height: 7,
              width: 7,
            }}
          />
        )}
        <span
          style={{
            ...mText(13, 18, relay === null ? MUTED : INK, 500),
            flex: "1 1 0%",
            fontVariantNumeric: "tabular-nums",
          }}
        >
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
    <nav aria-label={webT("settings.machines.breadcrumbAria")} style={{ alignItems: "center", display: "flex", gap: 6 }}>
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
      <ChevronRight color={FAINT} />
      <span style={mText(13, 18, INK, 600)}>{sectionLabel}</span>
    </nav>
  );
}

export function MachinesHomeSubpage({
  snapshot,
  live,
  onBack,
  onSetHome,
  onStepDown,
}: {
  readonly snapshot: FleetSnapshot | null;
  readonly live: boolean;
  readonly onBack: () => void;
  readonly onSetHome?: SetHomeHandler | undefined;
  readonly onStepDown?: StepDownHandler | undefined;
}) {
  const webT = useWebT();
  const [pendingNodeId, setPendingNodeId] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [actionNotice, setActionNotice] = useState<string | null>(null);

  const machines = snapshot?.machines ?? [];
  const home = readHostHomeMetadata(snapshot);
  const controlPlane = readHostControlPlaneMetadata(snapshot);
  const overview = summarizeFleetHub(snapshot, live);
  const soloMachine = soloLocalMachine(snapshot);
  const activeVoters = overview.voterNodeIds;
  const showVoters = (home !== null || controlPlane !== null) && machines.length >= 2 && activeVoters.length > 0;
  const voterCount = home?.voterCount ?? activeVoters.length;

  const voterRows: ReadonlyArray<{
    readonly nodeId: string;
    readonly name: string;
    readonly isHome: boolean;
    readonly machine: FleetMachine | null;
  }> = (() => {
    if (!showVoters) return [];
    const byId = new Map(machines.map((m) => [m.status.machine.nodeId, m]));
    return activeVoters.map((nodeId) => {
      const matched = byId.get(nodeId) ?? null;
      return {
        nodeId,
        name: matched?.status.machine.name ?? (home && nodeId === home.nodeId ? home.name : nodeId),
        isHome: nodeId === overview.hubNodeId,
        machine: matched,
      };
    });
  })();

  const health = home === null ? null : homeHealthState(home, live);

  const handleConfirmSetHome = async (machine: FleetMachine, mode: "initial" | "switch" | "takeover") => {
    if (onSetHome === undefined || busy) return;
    setBusy(true);
    setActionError(null);
    setActionNotice(null);
    try {
      const options: FleetHubMutationOptions =
        mode === "takeover"
          ? { confirmTakeover: true }
          : mode === "switch"
            ? { confirmSwitch: true }
            : {};
      const res = await onSetHome(machine, options);
      setPendingNodeId(null);
      if (!overview.coordinated) {
        setActionNotice(
          res && res.handoverPending
            ? webT("settings.machines.hub.resultHandoverPending", { name: machine.status.machine.name })
            : webT("settings.machines.hub.resultSuccess", { name: machine.status.machine.name }),
        );
      }
      setBusy(false);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : String(err));
      setBusy(false);
    }
  };

  const handleStepDown = async () => {
    if (onStepDown === undefined || busy) return;
    setBusy(true);
    setActionError(null);
    setActionNotice(null);
    try {
      const res = await onStepDown();
      const nextName =
        res && res.homeNodeId
          ? (machines.find((m) => m.status.machine.nodeId === res.homeNodeId)?.status.machine.name ?? res.homeNodeId)
          : webT("settings.machines.hub.anotherMachine");
      setActionNotice(
        res && res.handoverPending
          ? webT("settings.machines.hub.resultHandoverPending", { name: nextName })
          : webT("settings.machines.hub.resultSuccess", { name: nextName }),
      );
      setBusy(false);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : String(err));
      setBusy(false);
    }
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
          {health !== null && healthLabel(health, webT) !== null ? (() => {
            const badgeDot = healthDotColor(health);
            return (
              <span
                style={{
                  alignItems: "center",
                  backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
                  borderRadius: 999,
                  display: "inline-flex",
                  gap: 6,
                  paddingBlock: 2,
                  paddingInline: 9,
                  ...mText(12, 16, INK, 500),
                }}
              >
                {badgeDot === null ? null : (
                  <span
                    aria-hidden="true"
                    style={{
                      backgroundColor: badgeDot,
                      borderRadius: 999,
                      height: 6,
                      width: 6,
                    }}
                  />
                )}
                {healthLabel(health, webT)}
              </span>
            );
          })() : null}
        </div>
        <p style={{ margin: 0, ...mText(13, 18, MUTED) }}>{webT("settings.machines.home.subtitle")}</p>
      </header>

      <HubRecoveryBanner snapshot={snapshot} live={live} onSetHome={onSetHome} />

      {home === null && soloMachine !== null ? (
        <section
          data-home-single-device=""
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
          <div style={mText(12, 16, FAINT, 500)}>{webT("settings.machines.home.label")}</div>
          <div style={{ alignItems: "center", display: "flex", gap: 10 }}>
            <Laptop size={18} />
            <div style={mText(14, 20, INK, 600)}>
              {soloMachine.status.machine.name.trim() || webT("settings.machines.thisMac")}
            </div>
          </div>
          <p data-home-single-device-note="" style={{ margin: "4px 0 0", ...mText(12, 17, MUTED) }}>
            {webT("settings.machines.home.singleDeviceNote")}
          </p>
        </section>
      ) : home === null && controlPlane === null ? (
        <section
          data-home-not-reported=""
          style={{
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            borderRadius: 12,
            boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
            display: "flex",
            flexDirection: "column",
            gap: 4,
            padding: 16,
          }}
        >
          <div style={mText(13, 18, INK, 500)}>{webT("settings.machines.home.notReportedSummary")}</div>
          <p style={{ margin: 0, ...mText(12, 17, MUTED) }}>{webT("settings.machines.home.notReportedDetail")}</p>
        </section>
      ) : (
        <>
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
            {overview.hubNodeId !== null ? (
              <div style={{ alignItems: "center", display: "flex", gap: 10 }}>
                <Laptop size={18} />
                <div style={mText(14, 20, INK, 600)}>{home?.name ?? overview.hubName}</div>
                {machines.length >= 2 ? <HubBadge compact /> : null}
              </div>
            ) : (
              <p data-home-unassigned-note="" style={{ margin: 0, ...mText(13, 18, MUTED) }}>
                {webT("settings.machines.hub.unassignedPrompt")}
              </p>
            )}
            {machines.length === 1 ? (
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
                <div style={{ ...mText(12, 16, MUTED), fontVariantNumeric: "tabular-nums" }}>
                  {voterCount === 1
                    ? webT("settings.machines.home.votersSubtitleOne")
                    : webT("settings.machines.home.votersSubtitle", { count: voterCount })}
                </div>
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
                {voterRows.map((entry, index) => {
                  const isOnline = entry.machine?.status.state === "online";
                  const switchedOff = entry.machine != null && fleetMachineState(entry.machine.status) === "switched_off";
                  const evaluation =
                    entry.machine !== null
                      ? evaluateWebHubCandidate({
                          machine: entry.machine,
                          snapshot,
                          live,
                          hostControlsAvailable: onSetHome !== undefined,
                        })
                      : null;
                  const canSetHome = !entry.isHome && evaluation !== null && evaluation.canSetAsHub && !busy;
                  const canStepDown =
                    entry.isHome &&
                    !busy &&
                    canStepDownWebHub({
                      machine: entry.machine,
                      snapshot,
                      live,
                      stepDownAvailable: onStepDown !== undefined,
                    });
                  const disabledNote =
                    !entry.isHome && evaluation !== null && !evaluation.canSetAsHub && evaluation.disabledReason !== "host_controls_unavailable"
                      ? hubDisabledReasonText(evaluation.disabledReason, webT)
                      : null;

                  return (
                    <div
                      key={entry.nodeId}
                      data-home-voter-row={entry.nodeId}
                      style={{
                        borderBottom:
                          index === voterRows.length - 1 ? undefined : "1px solid var(--goat2-line, #F0F0F0)",
                        display: "flex",
                        flexDirection: "column",
                        gap: 10,
                        paddingBlock: 12,
                        paddingInline: 14,
                      }}
                    >
                      <div style={{ alignItems: "center", display: "flex", gap: 12 }}>
                        <Laptop size={16} />
                        <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2, minWidth: 0 }}>
                          <div style={{ alignItems: "center", display: "flex", gap: 8 }}>
                            <span style={mText(13, 18, INK, 500)}>{entry.name}</span>
                            {entry.isHome ? (
                              <HubBadge compact />
                            ) : (
                              <span
                                style={{
                                  backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
                                  borderRadius: 6,
                                  paddingBlock: 1,
                                  paddingInline: 7,
                                  ...mText(12, 16, MUTED, 500),
                                }}
                              >
                                {webT("settings.machines.home.voterBadge")}
                              </span>
                            )}
                          </div>
                          <div style={mText(12, 16, MUTED)}>
                            {entry.machine === null
                              ? entry.nodeId
                              : switchedOff || entry.machine.status.state === "goat_off"
                                ? webT("settings.machines.status.switchedOff")
                                : isOnline
                                  ? webT("settings.machines.status.online")
                                  : webT("settings.machines.status.offline")}
                            {disabledNote !== null ? ` · ${disabledNote}` : ""}
                          </div>
                        </div>
                        {entry.isHome && !overview.coordinated ? (
                          <button
                            type="button"
                            disabled={!canStepDown}
                            onClick={() => void handleStepDown()}
                            style={{
                              all: "unset",
                              borderRadius: 8,
                              boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                              cursor: canStepDown ? "pointer" : "default",
                              height: 28,
                              opacity: canStepDown ? 1 : 0.45,
                              paddingInline: 10,
                              ...mText(12, 16, MUTED, 500),
                            }}
                          >
                            {webT("settings.machines.home.stepDown")}
                          </button>
                        ) : null}
                        {!entry.isHome ? (
                          <button
                            type="button"
                            disabled={!canSetHome}
                            onClick={() => {
                              if (evaluation?.oneClickSwitch && entry.machine !== null) {
                                setPendingNodeId(null);
                                void handleConfirmSetHome(entry.machine, evaluation.mode);
                                return;
                              }
                              setActionError(null);
                              setActionNotice(null);
                              setPendingNodeId(entry.nodeId);
                            }}
                            style={{
                              all: "unset",
                              borderRadius: 8,
                              boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                              cursor: canSetHome ? "pointer" : "default",
                              height: 28,
                              opacity: canSetHome ? 1 : 0.45,
                              paddingInline: 10,
                              ...mText(12, 16, INK, 500),
                            }}
                          >
                            {webT("settings.machines.home.setAsHome")}
                          </button>
                        ) : null}
                      </div>

                      {pendingNodeId === entry.nodeId && entry.machine !== null && evaluation?.canSetAsHub && !evaluation.oneClickSwitch ? (() => {
                        const targetMachine = entry.machine;
                        return (
                          <HubConfirmPanel
                            machine={targetMachine}
                            evaluation={evaluation}
                            busy={busy}
                            error={actionError}
                            onConfirm={() => void handleConfirmSetHome(targetMachine, evaluation.mode)}
                            onCancel={() => {
                              setPendingNodeId(null);
                              setActionError(null);
                            }}
                          />
                        );
                      })() : null}
                    </div>
                  );
                })}
              </div>

              {actionError !== null && pendingNodeId === null ? (
                <div role="alert" style={mText(12, 16, MUTED)}>
                  {localizeHostError(actionError)}
                </div>
              ) : null}
              {actionNotice !== null ? (
                <div role="status" data-home-action-notice="" style={mText(12, 16, MUTED)}>
                  {actionNotice}
                </div>
              ) : null}
            </section>
          ) : null}
        </>
      )}
    </div>
  );
}

export function MachinesRelaySubpage({
  snapshot,
  onBack,
}: {
  readonly snapshot: FleetSnapshot | null;
  readonly onBack: () => void;
}) {
  const webT = useWebT();
  const machines = snapshot?.machines ?? [];
  const relay = readHostRelayMetadata(snapshot);
  const showCap = shouldShowRelayCap(relay) && relay !== null && relay.capBytes !== null;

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
        <p style={{ margin: 0, ...mText(13, 18, MUTED) }}>{webT("relay.scope")}</p>
      </header>

      {relay === null ? (
        <section
          data-relay-not-reported=""
          style={{
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            borderRadius: 12,
            boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
            display: "flex",
            flexDirection: "column",
            gap: 4,
            padding: 16,
          }}
        >
          <div style={mText(13, 18, INK, 500)}>{webT("settings.machines.relay.notReportedSummary")}</div>
          <p style={{ margin: 0, ...mText(12, 17, MUTED) }}>{webT("settings.machines.relay.notReportedDetail")}</p>
        </section>
      ) : (
        <>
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
              <div style={mText(12, 16, MUTED)}>{webT("relay.scope")}</div>
              <div style={{ ...mText(20, 24, INK, 600), fontVariantNumeric: "tabular-nums" }}>
                {formatRelayBytes(relay.bytesToday)}
              </div>
            </div>

            {showCap ? (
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
                  <span style={mText(12, 16, MUTED)}>{webT("relay.warningLabel")}</span>
                </div>
                <div style={mText(12, 16, MUTED)}>
                  {webT("relay.fleetWarning", { threshold: formatRelayBytes(relay.capBytes) })}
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
              {machines.length === 0 ? (
                <div style={{ padding: 14, ...mText(12, 16, FAINT) }}>{webT("settings.machines.relay.perMachineEmpty")}</div>
              ) : (
                machines.map((machine, index) => {
                  const id = machine.status.machine.nodeId;
                  const bytes = relay.perMachineBytes.get(id);
                  const pathLabel =
                    index === 0
                      ? webT("settings.machines.detailsRouteLocal")
                      : machine.status.path === "relay"
                        ? webT("settings.machines.detailsRouteRelay")
                        : machine.status.directRoute === "lan"
                          ? webT("settings.machines.detailsRouteLan")
                          : machine.status.directRoute === "tailscale"
                            ? webT("settings.machines.detailsRouteDirectMesh")
                            : machine.status.path != null
                              ? webT("settings.machines.detailsRouteConnected")
                              : "—";
                  return (
                    <div
                      key={id}
                      data-relay-machine-row={id}
                      style={{
                        alignItems: "center",
                        borderBottom:
                          index === machines.length - 1 ? undefined : "1px solid var(--goat2-line, #F0F0F0)",
                        display: "flex",
                        gap: 12,
                        paddingBlock: 12,
                        paddingInline: 14,
                      }}
                    >
                      <Laptop size={16} />
                      <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 2, minWidth: 0 }}>
                        <span style={mText(13, 18, INK, 500)}>{machine.status.machine.name}</span>
                        <span style={mText(12, 16, MUTED)}>{pathLabel}</span>
                      </div>
                      <span style={{ ...mText(12, 16, bytes === undefined ? FAINT : INK, 500), fontVariantNumeric: "tabular-nums" }}>
                        {bytes === undefined
                          ? "—"
                          : webT("settings.machines.relay.machineTransfer", { used: formatRelayBytes(bytes) })}
                        {shouldShowDeviceRelayWarning(relay, id) && relay.deviceWarningBytes !== null ? ` · ${webT("relay.deviceWarning", { threshold: formatRelayBytes(relay.deviceWarningBytes) })}` : ""}
                      </span>
                    </div>
                  );
                })
              )}
            </div>
          </section>
        </>
      )}

      <TailscaleProxyRoutingSection />
    </div>
  );
}
