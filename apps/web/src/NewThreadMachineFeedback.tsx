import type { MachineRef } from "@goat2/contracts-rs";
import type { WebTranslationKey, WebTranslationVars } from "./i18n/index.ts";
import type { NewThreadMachineRow } from "./newThreadMachines.ts";

type Translate = (key: WebTranslationKey, vars?: WebTranslationVars) => string;

export function resolveChosenMachineRow(rows: readonly [NewThreadMachineRow, ...NewThreadMachineRow[]], machine: MachineRef | null): NewThreadMachineRow {
  if (!machine) return rows[0];
  return rows.find((row) => row.key === machine.nodeId) ?? {
    ...rows[0], key: machine.nodeId, machine, name: machine.name || machine.nodeId,
    state: "offline", available: false, needsConnect: false, linkConnecting: false, running: 0, attention: 0, held: 0, health: "ok",
  };
}

export function MachineOptionsFeedback({
  chosen, chosenStatusText, chosenConfirmedOffline, hasMachine, hasRemoteProviders, error, retryingReason, slowLoading,
  onLocal, onRetry, t,
}: {
  readonly chosen: NewThreadMachineRow;
  readonly chosenStatusText: string | null;
  readonly chosenConfirmedOffline: boolean;
  readonly hasMachine: boolean;
  readonly hasRemoteProviders: boolean;
  readonly error: string | null;
  readonly retryingReason: string | null;
  readonly slowLoading: boolean;
  readonly onLocal: () => void;
  readonly onRetry: () => void;
  readonly t: Translate;
}) {
  const retryBtn = <button type="button" onClick={onRetry} className="underline">{t("status.action.retry")}</button>;
  return <>
    {chosenStatusText ? (
      <span role="status" data-machine-offline-notice="">
        {chosen.name}: {chosenStatusText}{" "}
        <button type="button" onClick={onLocal} className="underline">{t("newThread.thisMachine")}</button>
      </span>
    ) : null}
    {hasMachine && !chosenConfirmedOffline && error ? <span role="alert" data-machine-options-error="">{error} {retryBtn}</span> : null}
    {hasMachine && !chosenConfirmedOffline && !error && !hasRemoteProviders ? (
      retryingReason ? (
        <span role="status" data-machine-options-retrying="">{t("newThread.machineOptionsRetrying", { reason: retryingReason })} {retryBtn}</span>
      ) : slowLoading ? (
        <span role="status" data-machine-options-slow="">{t("newThread.machineOptionsSlow", { machine: chosen.name })} {retryBtn}</span>
      ) : (
        <span>{t("newThread.machineOptionsLoading")}</span>
      )
    ) : null}
  </>;
}
