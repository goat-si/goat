// Settings › Machines › Home: standby backup of the bots (owner 2026-12-22, off by default). The Home machine holds the
// setting and makes the copies, so this section reads and changes that machine's settings, wherever it is.
import { useEffect, useId, useState } from "react";
import type { FleetSnapshot, HostSettings } from "@goat2/contracts-rs";
import { summarizeFleetHub } from "@goat2/client";
import { machineOnline } from "../../fleet/machineState.ts";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import { localizeHostError } from "../../i18n/hostErrors";
import { useWebT } from "../../i18n/index.ts";
import { FAINT, INK, MUTED, MachineSwitch, Row, mText } from "./MachineControls.tsx";

type StandbySettings = Pick<HostSettings, "hubStandbyReplication" | "hubStandbyMachines">;
type Feed = { readonly status: "loading" | "live" | "unavailable"; readonly settings: HostSettings | null };

const LOADING: Feed = { status: "loading", settings: null };

export type StandbyStatus =
  | { readonly kind: "reconnecting" | "no_machine" | "chosen_offline" | "copying" }
  | { readonly kind: "ready"; readonly nodeIds: ReadonlyArray<string> };

/** What the copies are doing now, from the fleet the host reports. Never claims a copy the host did not confirm. */
export function standbyStatus(input: {
  readonly live: boolean;
  readonly chosen: ReadonlyArray<string>;
  readonly online: ReadonlyArray<string>;
  readonly copies: ReadonlyArray<string>;
}): StandbyStatus {
  if (!input.live) return { kind: "reconnecting" };
  if (input.copies.length > 0) return { kind: "ready", nodeIds: input.copies };
  if (input.online.length === 0) return { kind: "no_machine" };
  if (input.chosen.length > 0 && !input.chosen.some((id) => input.online.includes(id))) return { kind: "chosen_offline" };
  return { kind: "copying" };
}

export function HubStandbySection({ snapshot, live }: { readonly snapshot: FleetSnapshot | null; readonly live: boolean }) {
  const webT = useWebT();
  const client = useOptionalHostClient();
  const titleId = useId();
  const selectId = useId();
  const [feed, setFeed] = useState<Feed>(LOADING);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [choosing, setChoosing] = useState(false);
  // Turned on and saved, but not reported back yet.
  const [asked, setAsked] = useState(false);
  // It stayed off: the GOAT on the Home machine does not know the setting.
  const [ignored, setIgnored] = useState(false);
  const on = feed.settings?.hubStandbyReplication === true;

  const overview = summarizeFleetHub(snapshot, live);
  const machines = snapshot?.machines ?? [];
  const home = machines.find((m) => m.status.machine.nodeId === overview.hubNodeId) ?? null;
  const homeRef = home?.status.machine ?? null;
  const homeId = homeRef?.nodeId ?? null;
  const homeName = homeRef?.name ?? "";
  // The host lists its own machine first.
  const local = homeId !== null && machines[0]?.status.machine.nodeId === homeId;

  // oxlint-disable-next-line goat/react-effect-budget -- subscribes to the Home machine's own settings feed
  useEffect(() => {
    setFeed(LOADING);
    setError(null);
    setChoosing(false);
    setAsked(false);
    setIgnored(false);
    if (client === null || homeId === null) return;
    if (local) {
      return client.watchSettings((settings) => setFeed(settings === null ? LOADING : { status: "live", settings }));
    }
    return client.watchMachineSettings({ nodeId: homeId, name: homeName }, (state) => {
      if (state.status === "live" && state.settings !== null) setFeed({ status: "live", settings: state.settings });
      else setFeed({ status: state.status === "refused" || state.status === "disconnected" ? "unavailable" : "loading", settings: null });
    });
  }, [client, homeId, homeName, local]);

  // oxlint-disable-next-line goat/react-effect-budget -- one timer for a saved switch the Home machine never reports
  useEffect(() => {
    if (!asked || on) return;
    const timer = setTimeout(() => setIgnored(true), 5_000);
    return () => clearTimeout(timer);
  }, [asked, on]);

  if (homeRef === null || !overview.coordinated || machines.length < 2) return null;

  const copies = snapshot?.controlPlane?.standbyCopyNodeIds;
  const homeOnline = local || (home !== null && machineOnline(home.status));
  const blocked =
    !live || (!homeOnline && !local)
      ? webT("settings.machines.standby.homeOffline", { home: homeName })
      : copies === undefined
        ? webT("settings.machines.standby.updateNeeded", { machine: machines[0]?.status.machine.name ?? "" })
        : feed.status === "unavailable"
          ? webT("settings.machines.standby.homeOffline", { home: homeName })
          : null;
  const chosen = feed.settings?.hubStandbyMachines ?? [];
  const members = new Set([...overview.voterNodeIds, ...overview.learnerNodeIds]);
  const candidates = machines.filter((m) => m !== home && members.has(m.status.machine.nodeId));
  const nameOf = (id: string) => machines.find((m) => m.status.machine.nodeId === id)?.status.machine.name ?? id;
  const online = candidates.filter((m) => machineOnline(m.status)).map((m) => m.status.machine.nodeId);
  const status = standbyStatus({ live, chosen, online, copies: copies ?? [] });
  const pick = choosing || chosen.length > 0;
  const disabled = saving || blocked !== null || feed.status !== "live";

  const save = async (patch: StandbySettings) => {
    if (client === null || disabled) return;
    setSaving(true);
    setError(null);
    setAsked(false);
    setIgnored(false);
    const result = await client.updateSettings(local ? patch : { ...patch, machine: homeRef });
    setSaving(false);
    if (!result.ok) {
      setError(result.error?.message ?? "");
      return;
    }
    if (patch.hubStandbyReplication === true) setAsked(true);
  };

  const statusText =
    status.kind === "ready"
      ? webT("settings.machines.standby.statusReady", { machines: status.nodeIds.map(nameOf).join(", ") })
      : status.kind === "copying"
        ? webT("settings.machines.standby.statusCopying")
        : status.kind === "no_machine"
          ? webT("settings.machines.standby.statusNoMachine")
          : status.kind === "chosen_offline"
            ? webT("settings.machines.standby.statusChosenOffline")
            : webT("settings.machines.status.reconnecting");
  const title = webT("settings.machines.standby.title");

  return (
    <section
      id="machines-standby"
      aria-labelledby={titleId}
      data-hub-standby={on ? "on" : "off"}
      style={{ display: "flex", flexDirection: "column", gap: 8 }}
    >
      <h2 id={titleId} style={{ margin: 0, ...mText(13, 18, INK, 600) }}>
        {webT("settings.machines.standby.section")}
      </h2>
      <div style={{ borderRadius: 12, boxShadow: "var(--goat2-border) 0px 0px 0px 1px inset", overflow: "clip" }}>
        <Row
          title={title}
          line={blocked ?? webT(on ? "settings.machines.standby.lineOn" : "settings.machines.standby.lineOff", { home: homeName })}
          last={!on}
          control={
            <MachineSwitch
              on={on}
              label={title}
              disabled={disabled}
              testId="hub-standby"
              onChange={(next) => void save({ hubStandbyReplication: next })}
            />
          }
        />
        {on ? (
          <>
            <Row
              title={webT("settings.machines.standby.targetLabel")}
              line={webT(pick ? "settings.machines.standby.targetChooseLine" : "settings.machines.standby.targetAutoLine")}
              control={
                <select
                  id={selectId}
                  aria-label={webT("settings.machines.standby.targetLabel")}
                  data-hub-standby-mode=""
                  disabled={disabled}
                  value={pick ? "choose" : "auto"}
                  onChange={(event) => {
                    const choose = event.target.value === "choose";
                    setChoosing(choose);
                    if (!choose && chosen.length > 0) void save({ hubStandbyMachines: [] });
                  }}
                  style={{
                    backgroundColor: "transparent",
                    border: 0,
                    cursor: disabled ? "default" : "pointer",
                    flexShrink: 0,
                    fontFamily: "inherit",
                    maxWidth: 220,
                    ...mText(13, 18, INK, 500),
                  }}
                >
                  <option value="auto">{webT("settings.machines.standby.targetAuto")}</option>
                  <option value="choose">{webT("settings.machines.standby.targetChoose")}</option>
                </select>
              }
            />
            {pick ? (
              <fieldset
                aria-label={webT("settings.machines.standby.targetChoose")}
                style={{ border: 0, margin: 0, minWidth: 0, paddingBlock: 6, paddingInline: 0 }}
              >
                {candidates.map((machine) => {
                  const ref = machine.status.machine;
                  const checked = chosen.includes(ref.nodeId);
                  // An empty list means automatic, so the last chosen machine stays until another one is added.
                  const last = checked && chosen.length === 1;
                  return (
                    <label
                      key={ref.nodeId}
                      data-hub-standby-machine={ref.nodeId}
                      style={{
                        alignItems: "center",
                        cursor: disabled || last ? "default" : "pointer",
                        display: "flex",
                        gap: 10,
                        paddingBlock: 7,
                        paddingInline: 14,
                      }}
                    >
                      <input
                        type="checkbox"
                        checked={checked}
                        disabled={disabled || last}
                        title={last ? webT("settings.machines.standby.keepOne") : undefined}
                        onChange={() =>
                          void save({
                            hubStandbyMachines: checked ? chosen.filter((id) => id !== ref.nodeId) : [...chosen, ref.nodeId],
                          })
                        }
                        style={{ accentColor: INK, flexShrink: 0, height: 16, margin: 0, width: 16 }}
                      />
                      <span style={{ ...mText(13, 18, INK, 500), flex: "1 1 0%", minWidth: 0, overflowWrap: "anywhere" }}>{ref.name}</span>
                      <span style={mText(12, 16, online.includes(ref.nodeId) ? MUTED : FAINT)}>
                        {[
                          webT(online.includes(ref.nodeId) ? "settings.machines.status.online" : "settings.machines.status.offline"),
                          webT(
                            overview.voterNodeIds.includes(ref.nodeId)
                              ? "settings.machines.home.voterBadge"
                              : "settings.machines.home.standbyBadge",
                          ),
                        ].join(" · ")}
                      </span>
                    </label>
                  );
                })}
              </fieldset>
            ) : null}
            <div
              role="status"
              data-hub-standby-status={status.kind}
              style={{ borderTop: pick ? "1px solid var(--goat2-line)" : undefined, padding: "12px 14px", ...mText(12, 17, MUTED) }}
            >
              <div style={{ color: INK }}>{statusText}</div>
              {overview.voterNodeIds.length < 3 ? (
                <div data-hub-standby-takeover="">{webT("settings.machines.standby.takeoverNote", { home: homeName })}</div>
              ) : null}
            </div>
          </>
        ) : null}
      </div>
      {ignored && !on && feed.status === "live" ? (
        <p role="alert" data-hub-standby-ignored="" style={{ margin: 0, ...mText(12, 16, MUTED) }}>
          {webT("settings.machines.standby.updateNeeded", { machine: homeName })}
        </p>
      ) : null}
      {error !== null ? (
        <p role="alert" style={{ margin: 0, ...mText(12, 16, INK) }}>
          {webT("settings.machines.standby.saveFailed")} {localizeHostError(error)}
        </p>
      ) : null}
    </section>
  );
}
