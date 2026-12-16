// Why a machine's update check said what it said (goat2-contracts FleetHostErrorReason, #4264), in the person's
// language, with what to do; a machine without a known reason keeps the host's own text.
import type { FleetHostError, FleetUpdateCheckResult } from "../host/fleetUpdateRpc.ts";
import { localizeHostError } from "../i18n/hostErrors";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { Button } from "../components/ui/button";
import { fleetMachineName } from "./updateEverything.logic.ts";

const REASON_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  host_too_old: "fleetUpdates.machine.hostTooOld",
  relay_slow: "fleetUpdates.machine.relaySlow",
  no_answer: "fleetUpdates.machine.noAnswer",
  still_checking: "fleetUpdates.machine.stillChecking",
  unreachable: "fleetUpdates.machine.unreachable",
  update_on_machine: "fleetUpdates.machine.updateOnMachine",
  hub_unreachable: "fleetUpdates.machine.hubUnreachable",
  hub_too_old: "fleetUpdates.machine.hubTooOld",
};

/** Reasons a person can act on by checking that machine again. */
const RETRY_REASONS = new Set(["host_too_old", "relay_slow", "no_answer", "unreachable", "hub_unreachable", "hub_too_old"]);

/** Words one machine's check problem: by its reason when this client knows it, else the host's text. */
export function useFleetHostNotice(): (entry: FleetHostError, machine: string) => string {
  const t = useWebT();
  return (entry, machine) => {
    const key = entry.reason !== undefined && Object.hasOwn(REASON_KEYS, entry.reason) ? REASON_KEYS[entry.reason] : undefined;
    return key ? t(key, { machine }) : localizeHostError(entry.error);
  };
}

/**
 * The App & servers tab's line per machine that could not be checked in full: a machine that did not answer (with
 * Retry, as before), and one whose host named why (an older GOAT 2, no Pen route, still checking, update it there).
 */
export function MachineCheckNotices({
  check,
  disabled,
  onRetry,
}: {
  readonly check: FleetUpdateCheckResult;
  readonly disabled: boolean;
  readonly onRetry: (host: string) => void;
}) {
  const t = useWebT();
  const notice = useFleetHostNotice();
  const timedOut = check.timedOutHosts ?? [];
  const errors = check.errors ?? [];
  const reasoned = errors.filter(
    (entry, index) =>
      !timedOut.includes(entry.host) &&
      entry.reason !== undefined &&
      Object.hasOwn(REASON_KEYS, entry.reason) &&
      errors.findIndex((other) => other.host === entry.host && other.reason === entry.reason) === index,
  );
  return (
    <>
      {timedOut.map((host) => {
        const entry = errors.find((candidate) => candidate.host === host);
        return (
          <div key={host} role="alert" data-fleet-timeout={host} className="flex items-center justify-between gap-3 rounded-lg border border-warning/40 bg-warning-surface px-3 py-2 text-xs text-warning-foreground">
            <span>{entry ? notice(entry, fleetMachineName(check, host)) : host + ": " + t("fleetUpdates.dialog.checkError")}</span>
            <Button type="button" size="xs" variant="outline" disabled={disabled} onClick={() => onRetry(host)}>
              {t("fleetUpdates.dialog.retry")}
            </Button>
          </div>
        );
      })}
      {reasoned.map((entry) => (
        <div
          key={entry.host + ":" + entry.reason}
          role="status"
          data-fleet-host-notice={entry.host}
          data-fleet-host-reason={entry.reason}
          className="flex items-center justify-between gap-3 rounded-lg border border-border/75 bg-muted/35 px-3 py-2 text-xs text-muted-foreground"
        >
          <span>{notice(entry, fleetMachineName(check, entry.host))}</span>
          {entry.reason !== undefined && RETRY_REASONS.has(entry.reason) ? (
            <Button type="button" size="xs" variant="outline" disabled={disabled} onClick={() => onRetry(entry.host)}>
              {t("fleetUpdates.dialog.retry")}
            </Button>
          ) : null}
        </div>
      ))}
    </>
  );
}
