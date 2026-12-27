// Bot Home Overview > Primary computer (W2-Pool Step 3): which desktop answers for the Pool's main bot now, and the primary
// computer the owner picks (pool_primary_set) or Auto (the main bot's computer). A pick asks for confirmation, shows
// Switching while the Pool's record takes it, says what it did with a way to switch back, and shows the host's reason
// with Try again when it fails. Drawn only while host_status.poolBrain is present (the Pool switch on, this machine in a
// Pool), so with the Pool off the Overview is unchanged.
import { useId, useState } from "react";
import type { FleetSnapshot, PoolBrainStatus } from "@goat2/contracts-rs";
import { summarizeFleetHub } from "@goat2/client";
import { useClient } from "../../host/HostProvider.tsx";
import { useFleetFeed } from "../../fleet/useFleetFeed.ts";
import { ChevronRightIcon } from "../../bot-home/BotChromeChips.tsx";
import { fillCopy } from "../../bot-home/copy.ts";
import { poolMachineName, poolMachinesFromFleet, poolPrimaryChoices, type PoolPrimaryChoice, type PoolPrimaryOutcome } from "@goat2/client/pool-brain";
import { setPoolPrimary, usePoolBrainSnapshot } from "../../bot-home/poolBrain.ts";
import { usePoolCopy, type PoolCopy } from "../../bot-home/poolCopy.ts";
import { HintTooltip } from "../../HintTooltip.tsx";
import { ChevronDownIcon } from "../../components/solar";
import "../../bot-home/botHome.css";

const AUTO = "";

type Phase =
  | { readonly kind: "idle" }
  | { readonly kind: "confirm"; readonly target: string | null }
  | { readonly kind: "pending"; readonly target: string | null; readonly previous: string | null }
  // seen: the primary host_status named when the answer came; a later change by another client ends this phase.
  | { readonly kind: "done"; readonly target: string | null; readonly previous: string | null; readonly seen: string | null }
  | { readonly kind: "error"; readonly target: string | null; readonly previous: string | null; readonly message: string | null };

const TEXT = { color: "var(--goat2-ink)", fontSize: 13, lineHeight: "18px" } as const;
const MUTED = { color: "var(--goat2-muted)", fontSize: 12, lineHeight: "16px" } as const;

function choiceLabel(choice: PoolPrimaryChoice, copy: PoolCopy): string {
  if (choice.local) return fillCopy(copy.thisComputer, { name: choice.name });
  return choice.online ? choice.name : fillCopy(copy.asleep, { name: choice.name });
}

export interface PoolPrimaryCardProps {
  readonly brain: PoolBrainStatus;
  readonly choices: readonly PoolPrimaryChoice[];
  readonly nameOf: (nodeId: string) => string;
  readonly onSet: (machine: string | null) => Promise<PoolPrimaryOutcome>;
  readonly automaticHub?: boolean | undefined;
  readonly onOpenMachines?: (() => void) | undefined;
}

export function PoolPrimaryCard({ brain, choices, nameOf, onSet, automaticHub = false, onOpenMachines }: PoolPrimaryCardProps) {
  const copy = usePoolCopy();
  const titleId = useId();
  const selectId = useId();
  const [shownPhase, setPhase] = useState<Phase>({ kind: "idle" });
  const current = brain.primarySet ?? null;
  // Another client changed the primary after this one's answer: show what host_status says, not the old result.
  const phase: Phase =
    shownPhase.kind === "done" && current !== shownPhase.seen && current !== shownPhase.target ? { kind: "idle" } : shownPhase;
  if (shownPhase.kind === "done" && phase.kind === "idle") setPhase(phase);
  else if (shownPhase.kind === "done" && current === shownPhase.target && current !== shownPhase.seen) setPhase({ ...shownPhase, seen: current });
  const pending = phase.kind === "pending";
  const nameOrAuto = (target: string | null) => (target === null ? copy.auto : nameOf(target));

  const run = (target: string | null, previous: string | null) => {
    setPhase({ kind: "pending", target, previous });
    void onSet(target).then((outcome) =>
      setPhase(
        outcome.ok
          ? { kind: "done", target: outcome.primarySet, previous, seen: current }
          : { kind: "error", target, previous, message: outcome.message },
      ),
    );
  };

  // The pick shows while it is asked, sent, refused or just done (host_status catches up a moment later).
  const selected = phase.kind === "idle" ? current : phase.target;
  const answering = brain.answering ? nameOf(brain.answering) : null;

  if (automaticHub) {
    const hubNodeId = brain.primary ?? brain.answering ?? null;
    const hubLabel =
      hubNodeId === null
        ? copy.answeringNobody
        : hubNodeId === brain.machine
          ? fillCopy(copy.thisComputer, { name: nameOf(hubNodeId) })
          : nameOf(hubNodeId);
    return (
      <section aria-labelledby={titleId} data-pool-primary="" data-pool-mode="auto-hub" className="bh-inspector-section">
        <div className="bh-section-header">
          <h3 id={titleId} className="bh-section-label">
            {copy.title}
          </h3>
        </div>
        <div className="bh-group-card">
          <div className="bh-group-row bh-pool-primary-row" style={{ gap: 8, minHeight: 36, padding: "7px 12px" }}>
            <span className="bh-pool-primary-row-label" style={{ ...MUTED, flex: "0 0 auto" }}>{copy.answeringNow}</span>
            <HintTooltip label={answering ?? copy.answeringNobody}>
              <span className="bh-pool-primary-row-value" data-pool-answering={brain.answering ?? ""} style={{ ...TEXT, flex: "1 1 0%", minWidth: 0, textAlign: "end", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                {answering ?? copy.answeringNobody}
              </span>
            </HintTooltip>
          </div>
          <div className="bh-group-row bh-pool-primary-row" data-divider="true" style={{ gap: 8, minHeight: 36, padding: "7px 12px" }}>
            <span className="bh-pool-primary-row-label" style={{ ...MUTED, flex: "0 0 auto" }}>{copy.autoHubLabel}</span>
            <HintTooltip label={hubLabel}>
              <span className="bh-pool-primary-row-value" data-pool-auto-hub={hubNodeId ?? ""} style={{ ...TEXT, flex: "1 1 0%", minWidth: 0, textAlign: "end", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                {hubLabel}
              </span>
            </HintTooltip>
          </div>
          <div className="bh-group-item" data-divider="true" data-pool-auto-hub-guidance="" style={MUTED}>
            {copy.autoHubHint}
          </div>
          {onOpenMachines ? (
            <button type="button" className="bh-group-row" data-divider="true" data-pool-open-machines="" onClick={onOpenMachines}>
              <span className="bh-settings-row-label">{copy.autoHubOpenMachines}</span>
              <span className="bh-row-chevron" aria-hidden="true">
                <ChevronRightIcon size={13} />
              </span>
            </button>
          ) : null}
        </div>
      </section>
    );
  }

  return (
    <section aria-labelledby={titleId} data-pool-primary="" data-pool-mode="manual" className="bh-inspector-section">
      <div className="bh-section-header">
        <h3 id={titleId} className="bh-section-label">
          {copy.title}
        </h3>
      </div>
      <div className="bh-group-card" aria-busy={pending || undefined}>
        <div className="bh-group-row bh-pool-primary-row" style={{ gap: 8, minHeight: 36, padding: "7px 12px" }}>
          <span className="bh-pool-primary-row-label" style={{ ...MUTED, flex: "0 0 auto" }}>{copy.answeringNow}</span>
          <HintTooltip label={answering ?? copy.answeringNobody}>
            <span className="bh-pool-primary-row-value" data-pool-answering={brain.answering ?? ""} style={{ ...TEXT, flex: "1 1 0%", minWidth: 0, textAlign: "end", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
              {answering ?? copy.answeringNobody}
            </span>
          </HintTooltip>
        </div>
        <div className="bh-group-row bh-pool-primary-row" data-divider="true" style={{ gap: 8, minHeight: 36, padding: "7px 12px" }}>
          <label className="bh-pool-primary-row-label" htmlFor={selectId} style={{ ...MUTED, flex: "0 0 auto" }}>
            {copy.primaryLabel}
          </label>
          <div className="bh-pool-primary-select-wrap">
            <HintTooltip label={selected === null ? copy.auto : nameOf(selected)}>
              <select
                id={selectId}
                className="bh-pool-primary-row-value"
                data-pool-primary-select=""
                aria-label={copy.selectLabel}
                value={selected ?? AUTO}
                disabled={pending}
                onChange={(event) => {
                  const target = event.target.value === AUTO ? null : event.target.value;
                  setPhase(target === current ? { kind: "idle" } : { kind: "confirm", target });
                }}
                style={{ ...TEXT, background: "transparent", border: 0, fontFamily: "inherit", width: "100%" }}
              >
                <option value={AUTO}>{brain.primary && current === null ? fillCopy(copy.autoNamed, { name: nameOf(brain.primary) }) : copy.auto}</option>
                {choices.map((choice) => (
                  <option key={choice.nodeId} value={choice.nodeId}>
                    {choiceLabel(choice, copy)}
                  </option>
                ))}
              </select>
            </HintTooltip>
            <span className="bh-pool-select-chevron" aria-hidden="true"><ChevronDownIcon size={12} /></span>
          </div>
        </div>
        {phase.kind === "confirm" ? (
          <div className="bh-group-status-bar" data-pool-primary-confirm="" role="group" style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 8 }}>
            <span style={{ ...TEXT, flex: "1 1 100%" }}>
              {phase.target === null ? copy.confirmAuto : fillCopy(copy.confirmNamed, { name: nameOf(phase.target) })}
            </span>
            <button type="button" className="bh-button" data-pool-primary-confirm-yes="" onClick={() => run(phase.target, current)}>
              {copy.confirm}
            </button>
            <button type="button" className="bh-button" data-variant="quiet" data-pool-primary-cancel="" onClick={() => setPhase({ kind: "idle" })}>
              {copy.cancel}
            </button>
          </div>
        ) : null}
        {phase.kind === "pending" ? (
          <div className="bh-group-status-bar" data-pool-primary-pending="" role="status">
            {copy.pending}
          </div>
        ) : null}
        {phase.kind === "done" ? (
          <div className="bh-group-status-bar" data-pool-primary-done="" role="status" style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 8 }}>
            <span style={{ ...TEXT, flex: "1 1 100%" }}>
              {phase.target === null ? copy.doneAuto : fillCopy(copy.done, { name: nameOf(phase.target) })}
            </span>
            {phase.previous !== phase.target ? (
              <button type="button" className="bh-button" data-variant="outline" data-pool-primary-switch-back="" onClick={() => run(phase.previous, phase.target)}>
                {phase.previous === null ? copy.switchBackAuto : fillCopy(copy.switchBack, { name: nameOrAuto(phase.previous) })}
              </button>
            ) : null}
          </div>
        ) : null}
        {phase.kind === "error" ? (
          <div className="bh-group-status-bar" data-pool-primary-error="" role="alert" style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 8 }}>
            <span style={{ ...TEXT, flex: "1 1 100%" }}>
              {phase.message ? fillCopy(copy.failed, { reason: phase.message }) : copy.failedNoReason}
            </span>
            <button type="button" className="bh-button" data-pool-primary-retry="" onClick={() => run(phase.target, phase.previous)}>
              {copy.retry}
            </button>
            <button type="button" className="bh-button" data-variant="quiet" data-pool-primary-cancel="" onClick={() => setPhase({ kind: "idle" })}>
              {copy.cancel}
            </button>
          </div>
        ) : null}
        <div className="bh-group-status-bar" style={MUTED}>
          {copy.hint}
        </div>
      </div>
    </section>
  );
}

function HostPoolPrimaryCardBody({
  brain,
  automaticHub,
  onOpenMachines,
}: {
  readonly brain: PoolBrainStatus;
  readonly automaticHub: boolean;
  readonly onOpenMachines?: (() => void) | undefined;
}) {
  const client = useClient();
  const feed = useFleetFeed();
  const snapshot: FleetSnapshot | null = feed.snapshot;
  const machines = poolMachinesFromFleet(snapshot);
  const coordinated = summarizeFleetHub(snapshot, true).coordinated;
  return (
    <PoolPrimaryCard
      brain={brain}
      choices={poolPrimaryChoices(brain, machines)}
      nameOf={(nodeId) => poolMachineName(machines, nodeId)}
      onSet={(machine) => setPoolPrimary(client, machine)}
      automaticHub={automaticHub || coordinated}
      onOpenMachines={onOpenMachines}
    />
  );
}

export interface HostPoolPrimaryCardProps {
  readonly onOpenMachines?: (() => void) | undefined;
}

/** The card on the live host: nothing until the host sends host_status.poolBrain (the Pool off draws nothing). */
export function HostPoolPrimaryCard({ onOpenMachines }: HostPoolPrimaryCardProps) {
  const { brain, automaticHub } = usePoolBrainSnapshot(useClient());
  return brain ? <HostPoolPrimaryCardBody brain={brain} automaticHub={automaticHub} onOpenMachines={onOpenMachines} /> : null;
}

export default HostPoolPrimaryCard;
