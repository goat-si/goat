// Machine setting controls and live diagnostics disclosure for Settings › Machines.
import { useEffect, useRef, useState, type CSSProperties, type KeyboardEvent, type ReactNode } from "react";
import type { DirectMode, FleetMachine } from "@goat2/contracts-rs";
import { directModeNotes } from "@goat2/client";
import { writeClipboardText } from "../../bot-home/useCopyFeedback.ts";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import type { FleetControlSyncResult, FleetFallbackNotice } from "../../fleet/fleetControlClient.ts";
import { readHostDrainStates, type HostDrainState } from "../../fleet/fleetControlMeta.ts";
import { useLanConnections } from "./lanConnectionsStore.ts";
import { PenImplLabsRow, usePenImplStatus } from "./PenImplLabsRow.tsx";
import { hostHttpBase } from "../../host/hostHttpBase.ts";
import { isHostedWeb } from "../../hosted/hostedHttp.ts";
import { isHostedBrowserOrigin } from "../../hosted/hostedRuntime.ts";
import { useWebLocale, useWebT } from "../../i18n/index.ts";

export const FONT = "var(--font-sans, system-ui, -apple-system, sans-serif)";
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
        strokeWidth="1.75"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      <path d="M2 18.5h20" fill="none" stroke={color} strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

export function Plus({ color = INK }: { readonly color?: string }) {
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path d="M12 5v14M5 12h14" fill="none" stroke={color} strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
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
      <path d="m9 6 6 6-6 6" fill="none" stroke={color} strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" />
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
          <div style={{ alignItems: "center", display: "flex", gap: 8 }}>
            <div style={mText(13, 18, INK, 500)}>{title}</div>
          </div>
          <div style={mText(12, 16, MUTED)}>{line}</div>
        </div>
        {extra}
      </div>
      {control}
    </div>
  );
}

type LanClient = NonNullable<ReturnType<typeof useOptionalHostClient>>;
type LanState = NonNullable<ReturnType<typeof useLanConnections>>;

/** Settings › Machines › On this computer: "Connections on this network" (docs/design/pen-lan-off.md, owner decision
 * 2026-12-07): other machines and phones on this network connect to this one directly, off until the person turns it
 * on, never on Windows (relay only). Shown only on a host that reports host_status.lanConnections. */
function LanConnectionsSwitchRow({ client, lan }: { readonly client: LanClient; readonly lan: LanState }) {
  const webT = useWebT();
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const on = !lan.relayOnly && (lan.setting ?? lan.enabled);
  const change = async (next: boolean) => {
    setSaving(true);
    setSaveError(null);
    const result = await client.updateSettings({ lanConnections: next });
    setSaving(false);
    if (!result.ok) setSaveError(webT("settings.machines.lan.saveFailed", { message: result.error?.message ?? "" }));
  };
  const notes: string[] = [];
  if (lan.relayOnly) {
    notes.push(webT("settings.machines.lan.relayOnly"));
  } else {
    if (on && lan.reason === "relayless") notes.push(webT("settings.machines.lan.relayless"));
    if (!on && lan.leased) notes.push(webT("settings.machines.lan.leased"));
    if (lan.direct === "failed") notes.push(webT("settings.machines.lan.failed", { message: lan.directError ?? "" }));
  }
  if (saveError !== null) notes.push(saveError);
  const title = webT("settings.machines.lan.title");
  return (
    <Row
      title={title}
      line={webT("settings.machines.lan.line")}
      last
      control={
        <MachineSwitch
          on={on}
          label={title}
          disabled={saving || lan.relayOnly === true}
          testId="lan-connections"
          onChange={(next) => void change(next)}
        />
      }
      extra={
        notes.length === 0 ? undefined : (
          <div data-lan-connections-notes="" style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            {notes.map((note) => (
              <div key={note} role="status" style={mText(12, 16, FAINT)}>
                {note}
              </div>
            ))}
          </div>
        )
      }
    />
  );
}

const DIRECT_MODES: readonly DirectMode[] = ["off", "tailnet", "lan"];

const DIRECT_MODE_LABEL = {
  off: "settings.machines.direct.off",
  tailnet: "settings.machines.direct.tailnet",
  lan: "settings.machines.direct.lan",
} as const satisfies Record<DirectMode, string>;

const DIRECT_MODE_HINT = {
  off: "settings.machines.direct.offHint",
  tailnet: "settings.machines.direct.tailnetHint",
  lan: "settings.machines.direct.lanHint",
} as const satisfies Record<DirectMode, string>;


/** Settings › Machines › On this computer: direct connections in three modes (TS-1 HostSettings.directMode, Pen op
 * direct.set mode; docs/design/pen-lan-off.md "Tailscale and Pen 2 coexistence"). Off is relay only; Tailnet direct
 * listens on this machine's Tailscale addresses only (no LAN discovery, no Local Network prompt); LAN + Tailnet listens
 * on every interface. Shown on a host that reports host_status.lanConnections.mode; Windows is fixed to Off. */
function DirectModeRow({ client, lan, mode }: { readonly client: LanClient; readonly lan: LanState; readonly mode: DirectMode }) {
  const webT = useWebT();
  const [pending, setPending] = useState<DirectMode | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  const optionRefs = useRef<Partial<Record<DirectMode, HTMLButtonElement | null>>>({});
  // Only the latest save's answer counts: an older one answering late must not clear a newer choice.
  const saveSeq = useRef(0);
  // Windows (relayOnly) unlocks Off and Tailnet direct (via tailscale serve); LAN stays disabled.
  const current: DirectMode = lan.relayOnly === true ? (mode === "tailnet" ? "tailnet" : "off") : mode;
  // The choice shows at once and stays until the host reports it (no flicker back while the status frame is on its way).
  if (pending !== null && pending === current) setPending(null);
  const shown = pending ?? current;
  const isOptionLocked = (option: DirectMode) => lan.relayOnly === true && option === "lan";

  const choose = async (next: DirectMode) => {
    if (isOptionLocked(next) || next === shown) return;
    setPending(next);
    setSaveError(null);
    const seq = ++saveSeq.current;
    const result = await client.updateSettings({ directMode: next });
    if (seq !== saveSeq.current) return;
    if (!result.ok) {
      setPending(null);
      setSaveError(webT("settings.machines.lan.saveFailed", { message: result.error?.message ?? "" }));
    }
  };
  const onKeyDown = (event: KeyboardEvent<HTMLButtonElement>, from: DirectMode) => {
    const step = event.key === "ArrowRight" || event.key === "ArrowDown" ? 1 : event.key === "ArrowLeft" || event.key === "ArrowUp" ? -1 : 0;
    if (step === 0) return;
    const selectable = DIRECT_MODES.filter((opt) => !isOptionLocked(opt));
    if (selectable.length <= 1) return;
    event.preventDefault();
    const index = selectable.indexOf(from);
    const next = selectable[(Math.max(0, index) + step + selectable.length) % selectable.length];
    if (next === undefined) return;
    optionRefs.current[next]?.focus();
    void choose(next);
  };

  // The shared note model (@goat2/client directModeNotes) the phone's machine settings show too.
  const notes: Array<{ readonly key: string; readonly text: string }> = directModeNotes(lan, current).map((note, idx) => {
    switch (note.kind) {
      case "relay-only":
        return { key: `${note.kind}:${idx}`, text: webT("settings.machines.lan.relayOnly") };
      case "relayless":
        return { key: `${note.kind}:${idx}`, text: webT("settings.machines.lan.relayless") };
      case "leased":
        return { key: `${note.kind}:${idx}`, text: webT("settings.machines.lan.leased") };
      case "failed":
        return { key: `${note.kind}:${idx}`, text: webT("settings.machines.direct.failed", { message: note.message }) };
      case "listening":
        return { key: `${note.kind}:${idx}`, text: webT("settings.machines.direct.listening", { address: note.address }) };
    }
  });
  if (saveError !== null) notes.push({ key: "save-error", text: saveError });
  const title = webT("settings.machines.direct.title");

  return (
    <Row
      title={title}
      line={webT("settings.machines.direct.line")}
      last
      control={null}
      extra={
        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <div
            role="radiogroup"
            aria-label={title}
            data-machine-control="direct-mode"
            data-direct-mode={shown}
            style={{
              backgroundColor: "var(--goat2-surface-muted)",
              borderRadius: 8,
              boxShadow: "var(--goat2-border) 0px 0px 0px 1px inset",
              boxSizing: "border-box",
              display: "flex",
              gap: 2,
              padding: 2,
            }}
          >
            {DIRECT_MODES.map((option) => {
              const selected = option === shown;
              const optionLocked = isOptionLocked(option);
              return (
                <button
                  key={option}
                  ref={(node) => {
                    optionRefs.current[option] = node;
                  }}
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  tabIndex={selected ? 0 : -1}
                  // On Windows (relayOnly), only LAN stays disabled; Off and Tailnet remain selectable.
                  aria-disabled={optionLocked || undefined}
                  data-direct-mode-option={option}
                  onClick={() => void choose(option)}
                  onKeyDown={(event) => onKeyDown(event, option)}
                  style={{
                    all: "unset",
                    ...mText(12, 16, selected ? INK : MUTED, selected ? 600 : 500),
                    backgroundColor: selected ? "var(--goat2-surface)" : undefined,
                    borderRadius: 6,
                    boxShadow: selected ? "var(--goat2-border) 0px 0px 0px 1px inset" : undefined,
                    cursor: optionLocked ? "default" : "pointer",
                    flex: "1 1 0%",
                    minWidth: 0,
                    opacity: optionLocked && !selected ? 0.6 : 1,
                    overflow: "hidden",
                    paddingBlock: 6,
                    paddingInline: 8,
                    textAlign: "center",
                    textOverflow: "ellipsis",
                    whiteSpace: "nowrap",
                  }}
                >
                  {webT(DIRECT_MODE_LABEL[option])}
                </button>
              );
            })}
          </div>
          {/* While an Add a machine lease holds the listener on LAN, Off and Tailnet's "nothing listens" is not true
              now; the leased note says why. */}
          {lan.leased && shown !== "lan" ? null : (
            <div data-direct-mode-hint={shown} style={mText(12, 16, MUTED)}>
              {webT(DIRECT_MODE_HINT[shown])}
            </div>
          )}
          {notes.length === 0 ? null : (
            <div data-lan-connections-notes="" style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              {notes.map((note) => (
                <div key={note.key} role="status" style={mText(12, 16, FAINT)}>
                  {note.text}
                </div>
              ))}
            </div>
          )}
        </div>
      }
    />
  );
}

/** Settings › Machines › On this computer: the switches this host serves (direct connections, and the Labs choice of
 * Pen implementation where the host reports host_status.penImpl), absent on a host that serves none. A host that
 * reports the person's direct mode gets the three modes; one that does not (before TS-1, or before its first start
 * after the update decided the setting) keeps the on/off switch. */
export function OnThisMachineSection() {
  const webT = useWebT();
  const client = useOptionalHostClient();
  const lan = useLanConnections(client);
  const pen = usePenImplStatus(client);
  if (client === null || (lan === null && pen === null)) return null;

  return (
    <>
      {lan === null ? null : (
        <MachineSection title={webT("settings.machines.onThisMac")}>
          {lan.mode !== undefined ? (
            <DirectModeRow client={client} lan={lan} mode={lan.mode} />
          ) : (
            <LanConnectionsSwitchRow client={client} lan={lan} />
          )}
        </MachineSection>
      )}
      {pen === null ? null : (
        <MachineSection id="machines-labs" title={webT("settings.machines.penImpl.labs")}>
          <PenImplLabsRow source={pen.source} />
        </MachineSection>
      )}
    </>
  );
}

function MachineSection({ id, title, children }: { readonly id?: string; readonly title: string; readonly children: ReactNode }) {
  return (
    <section id={id} aria-label={title} style={{ display: "flex", flexDirection: "column", gap: 8 }}>
      <div style={{ alignItems: "center", display: "flex", height: 24 }}>
        <div style={mText(13, 18, INK, 600)}>{title}</div>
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
        {children}
      </div>
    </section>
  );
}

type SchedulingAction = "cordon" | "uncordon" | "drain" | "finish";

/** What each host drain state offers (crates/goat2-fleet admission DrainState): uncordon is also how a drain is
 * cancelled and a drained machine resumed; finishing is for a draining machine only. */
const SCHEDULING_ACTIONS = {
  active: ["cordon", "drain"],
  cordoned: ["uncordon", "drain"],
  draining: ["finish", "uncordon"],
  drained: ["uncordon"],
} as const satisfies Record<HostDrainState, readonly SchedulingAction[]>;

const SCHEDULING_STATE = {
  active: { title: "settings.machines.scheduling.active", line: "settings.machines.scheduling.activeLine" },
  cordoned: { title: "fleet.controls.cordonedTag", line: "settings.machines.scheduling.cordonedLine" },
  draining: { title: "fleet.controls.drainingTag", line: "settings.machines.scheduling.drainingLine" },
  drained: { title: "fleet.controls.drainedTag", line: "settings.machines.scheduling.drainedLine" },
} as const satisfies Record<HostDrainState, { readonly title: string; readonly line: string }>;

const FALLBACK_NOTICE = {
  older: "fleet.visibility.older",
  unreachable: "fleet.visibility.unreachable",
  local_resume: "fleet.visibility.localResume",
  local_kept: "fleet.visibility.localKept",
} as const satisfies Record<FleetFallbackNotice, string>;

/** Settings › Machines: whether new runs start on this machine (Track C-2), with the host's cordon and drain
 * (machine.cordon / uncordon / drain / complete_drain, POST /api/fleet/*) as Fleet offers them. The state is the host's
 * (GET /api/fleet/drain-state, read again after every change, so a drain with nothing running shows Drained); each
 * action waits for the host and shows its reason when refused. No action is offered until the host's first answer, and
 * one change at a time (the caller keys the section by node, so a pending change never spills onto another machine).
 * Absent on a host without that control surface. */
export function MachineSchedulingSection({
  machine,
  control,
}: {
  readonly machine: FleetMachine;
  readonly control: FleetControlSyncResult;
}) {
  const webT = useWebT();
  const [pending, setPending] = useState<SchedulingAction | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Set synchronously: a second click before the disabled render must not send a second change.
  const inFlight = useRef(false);
  const { onCordonMachine, onDrainMachine, onCompleteDrain } = control;
  if (onCordonMachine === undefined || onDrainMachine === undefined || onCompleteDrain === undefined) return null;
  const nodeId = machine.status.machine.nodeId;
  const label = machine.status.machine.name.trim() || nodeId;
  const state: HostDrainState = readHostDrainStates(control.snapshot).get(nodeId) ?? "active";
  const known = control.drainStatesKnown;
  const notice = control.fallbackNotices[nodeId];
  const actionLabel = {
    cordon: webT("fleet.controls.cordon"),
    uncordon:
      state === "draining"
        ? webT("fleet.controls.cancelDrain")
        : state === "drained"
          ? webT("fleet.controls.resumeHost")
          : webT("fleet.controls.uncordon"),
    drain: webT("fleet.controls.drain"),
    finish: webT("fleet.controls.finishDrain"),
  } satisfies Record<SchedulingAction, string>;
  const run = async (action: SchedulingAction) => {
    if (inFlight.current) return;
    inFlight.current = true;
    setPending(action);
    setError(null);
    try {
      if (action === "cordon" || action === "uncordon") await onCordonMachine(nodeId, action === "cordon");
      else if (action === "drain") await onDrainMachine(nodeId, true);
      else await onCompleteDrain(nodeId);
    } catch (err: unknown) {
      const reason = err instanceof Error ? err.message : String(err);
      setError(webT(action === "finish" ? "fleet.controls.errorFinishDrain" : "fleet.controls.errorMutation", { label, reason }));
    }
    inFlight.current = false;
    setPending(null);
  };
  const title = webT("settings.machines.scheduling.title");
  return (
    <section aria-label={title} data-machine-scheduling={known ? state : "reading"} style={{ display: "flex", flexDirection: "column", gap: 8 }}>
      <div style={{ alignItems: "center", display: "flex", height: 24 }}>
        <div style={mText(13, 18, INK, 600)}>{title}</div>
      </div>
      <div
        style={{
          borderRadius: 12,
          boxShadow: "var(--goat2-border) 0px 0px 0px 1px inset",
          display: "flex",
          flexDirection: "column",
          overflow: "clip",
        }}
      >
        <Row
          title={known ? webT(SCHEDULING_STATE[state].title) : webT("settings.machines.reading")}
          line={known ? webT(SCHEDULING_STATE[state].line) : ""}
          last
          control={
            <div style={{ display: "flex", flexShrink: 0, gap: 6 }}>
              {(known ? SCHEDULING_ACTIONS[state] : []).map((action) => (
                <button
                  key={action}
                  type="button"
                  data-machine-scheduling-action={action}
                  disabled={pending !== null}
                  onClick={() => void run(action)}
                  style={{
                    all: "unset",
                    ...mText(12, 16, INK, 500),
                    backgroundColor: "var(--goat2-surface)",
                    borderRadius: 8,
                    boxShadow: "var(--goat2-input-border) 0px 0px 0px 1px inset",
                    cursor: pending !== null ? "default" : "pointer",
                    opacity: pending !== null && pending !== action ? 0.6 : 1,
                    paddingBlock: 6,
                    paddingInline: 10,
                    whiteSpace: "nowrap",
                  }}
                >
                  {actionLabel[action]}
                </button>
              ))}
            </div>
          }
          extra={
            error === null && notice === undefined ? undefined : (
              <div data-machine-scheduling-notes="" style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                {notice === undefined ? null : (
                  <div role="status" style={mText(12, 16, FAINT)}>
                    {webT(FALLBACK_NOTICE[notice], { name: label })}
                  </div>
                )}
                {error === null ? null : (
                  <div role="alert" style={mText(12, 16, "var(--goat2-danger-text, #B42318)")}>
                    {error}
                  </div>
                )}
              </div>
            )
          }
        />
      </div>
    </section>
  );
}

type DetailsField = "nodeId" | "mcpUrl";

export function MachineDetailsDisclosure({
  machine,
  current,
}: {
  readonly machine: FleetMachine;
  readonly current: boolean;
}) {
  const webT = useWebT();
  const locale = useWebLocale();
  const [open, setOpen] = useState(false);
  // Keyed by machine: this section stays mounted while another machine is selected.
  const [copyResult, setCopyResult] = useState<{ readonly nodeId: string; readonly field: DetailsField; readonly ok: boolean } | null>(null);
  const copyAttemptRef = useRef(0);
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
  const liveHttpBase = hostHttpBase();
  const hostedSession = (isHostedWeb() || isHostedBrowserOrigin()) && liveHttpBase === null;
  const endpoint = current
    ? hostedSession
      ? null
      : liveHttpBase || (typeof window !== "undefined" ? window.location.origin : "http://127.0.0.1:8787")
    : null;
  const mcpUrl = endpoint !== null ? `${endpoint.replace(/\/$/, "")}/mcp` : null;

  const routeLabel = current
    ? webT(hostedSession ? "hosted.pathRelayE2ee" : "settings.machines.detailsRouteLocal")
    : machine.status.path === "relay"
      ? webT("settings.machines.detailsRouteRelay")
      : machine.status.directRoute === "lan"
        ? webT("settings.machines.detailsRouteLan")
        : machine.status.directRoute === "tailscale"
          ? webT("settings.machines.detailsRouteDirectMesh")
          : machine.status.path != null
            ? webT("settings.machines.detailsRouteConnected")
            : "—";

  const clearCopiedTimer = () => {
    if (copiedTimerRef.current === null) return;
    window.clearTimeout(copiedTimerRef.current);
    copiedTimerRef.current = null;
  };
  const handleCopy = (field: DetailsField, value: string) => {
    const attempt = ++copyAttemptRef.current;
    const settle = (ok: boolean) => {
      if (attempt !== copyAttemptRef.current) return;
      setCopyResult({ nodeId, field, ok });
      if (!ok) return;
      copiedTimerRef.current = window.setTimeout(() => {
        setCopyResult(null);
        copiedTimerRef.current = null;
      }, 1800);
    };
    clearCopiedTimer();
    setCopyResult(null);
    writeClipboardText(value).then(() => settle(true), () => settle(false));
  };
  const copyOf = (field: DetailsField) =>
    copyResult?.nodeId === nodeId && copyResult.field === field ? (copyResult.ok ? "copied" : "failed") : "idle";
  const copyFailure = (field: DetailsField) =>
    copyOf(field) === "failed" ? (
      <div role="alert" data-machine-copy-failed={field} style={{ ...mText(12, 16, "var(--goat2-danger-text, #B42318)"), flexBasis: "100%" }}>
        {webT("settings.machines.detailsCopyFailed")}
      </div>
    ) : null;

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
          <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8, justifyContent: "space-between", minWidth: 0 }}>
            <code style={{ ...mText(12, 18, INK), flex: "1 1 0%", fontFamily: MONO, overflowWrap: "anywhere" }}>{nodeId}</code>
            <button
              type="button"
              data-machine-copy="nodeId"
              onClick={() => handleCopy("nodeId", nodeId)}
              style={{
                all: "unset",
                borderRadius: 6,
                boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                cursor: "pointer",
                flexShrink: 0,
                paddingBlock: 3,
                paddingInline: 8,
                ...mText(12, 16, INK, 500),
              }}
            >
              {copyOf("nodeId") === "copied" ? webT("settings.machines.detailsCopied") : webT("settings.machines.detailsCopy")}
            </button>
            {copyFailure("nodeId")}
          </div>

          <span style={mText(12, 18, FAINT)}>{webT("settings.machines.detailsVersion")}</span>
          <span style={{ ...mText(12, 18, INK), fontVariantNumeric: "tabular-nums" }}>
            {machine.status.version ? `GOAT ${machine.status.version}` : "—"}
          </span>

          <span style={mText(12, 18, FAINT)}>{webT("settings.machines.detailsRoute")}</span>
          <span style={mText(12, 18, INK)}>{routeLabel}</span>

          <span style={mText(12, 18, FAINT)}>{webT("settings.machines.detailsLastSeen")}</span>
          <span style={{ ...mText(12, 18, INK), fontVariantNumeric: "tabular-nums" }}>
            {(() => {
              const raw = machine.status.lastSeenAt;
              if (raw) {
                const parsed = Date.parse(raw);
                return Number.isNaN(parsed)
                  ? raw
                  : new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short" }).format(parsed);
              }
              return current && machine.status.state === "online" ? webT("settings.machines.detailsNow") : "—";
            })()}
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
              <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8, justifyContent: "space-between", minWidth: 0 }}>
                <code style={{ ...mText(12, 18, INK), flex: "1 1 0%", fontFamily: MONO, overflowWrap: "anywhere" }}>{mcpUrl}</code>
                <button
                  type="button"
                  data-machine-copy="mcpUrl"
                  onClick={() => handleCopy("mcpUrl", mcpUrl)}
                  style={{
                    all: "unset",
                    borderRadius: 6,
                    boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                    cursor: "pointer",
                    flexShrink: 0,
                    paddingBlock: 3,
                    paddingInline: 8,
                    ...mText(12, 16, INK, 500),
                  }}
                >
                  {copyOf("mcpUrl") === "copied" ? webT("settings.machines.detailsCopied") : webT("settings.machines.detailsCopy")}
                </button>
                {copyFailure("mcpUrl")}
              </div>
            </>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
