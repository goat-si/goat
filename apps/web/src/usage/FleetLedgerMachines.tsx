// Tokens & cost for All machines: each machine the merged ledger covers, with its own tokens and cost for the range,
// and the machines that did not answer with the reason. A row opens that machine's own Tokens & cost.
import type { UsageLedgerAggregate, UsageLedgerMachineReport, UsageLedgerScopeReport } from "@goat2/contracts-rs";
import type { UsageLedgerRange } from "@goat2/usage-model";
import { useWebT } from "../i18n/index.ts";
import { formatCount, formatUsd } from "./usageNumberFormat";
import { formatTokens } from "@goat2/client/runtime/shared/formatTokens";

export interface FleetLedgerMachinesProps {
  readonly report: UsageLedgerScopeReport;
  readonly range: UsageLedgerRange;
  readonly metric: "tokens" | "cost";
  readonly onSelectMachine?: ((nodeId: string) => void) | undefined;
}

/** The machine's totals for the range, or null when it did not report (or has no such window). */
export function machineRangeTotals(machine: UsageLedgerMachineReport, range: UsageLedgerRange): UsageLedgerAggregate | null {
  const totals = machine.totals;
  if (machine.status !== "reporting" || totals === undefined) return null;
  switch (range) {
    case "today":
      return totals.today;
    case "7d":
      return totals.week7d;
    case "30d":
      return totals.month30d;
    case "90d":
      return totals.quarter90d ?? null;
    case "all":
      return totals.all;
  }
}

export function FleetLedgerMachines({ report, range, metric, onSelectMachine }: FleetLedgerMachinesProps) {
  const t = useWebT();
  const rows = report.machines.map((machine) => ({ machine, totals: machineRangeTotals(machine, range) }));
  const valueOf = (totals: UsageLedgerAggregate | null) =>
    totals === null ? 0 : metric === "cost" ? totals.effectiveCostUsd : totals.totalTokens;
  const peak = rows.reduce((max, row) => Math.max(max, valueOf(row.totals)), 0);
  const statusText = (machine: UsageLedgerMachineReport) =>
    machine.status === "unsupported" ? t("usage.fleet.statusUnsupported") : t("usage.fleet.statusUnreachable");

  return (
    <section aria-label={t("usage.fleet.byMachineAria")} data-usage-fleet-machines="" className="flex flex-col gap-2">
      <h2 className="px-1 text-xs font-medium text-muted-foreground">{t("usage.fleet.byMachine")}</h2>
      <ul className="flex flex-col gap-0.5 rounded-(--radius-card) bg-(--surface-card) p-1.5">
        {rows.map(({ machine, totals }) => {
          const value = valueOf(totals);
          const width = peak > 0 && value > 0 ? Math.max(2, Math.round((value / peak) * 100)) : 0;
          const content = (
            <>
              <span className="min-w-0 flex-1 truncate text-sm text-foreground">{machine.machine.name}</span>
              {totals === null ? (
                <span className="truncate text-xs text-muted-foreground">
                  {statusText(machine)}
                  {machine.detail ? ` · ${machine.detail}` : ""}
                </span>
              ) : (
                <span className="flex shrink-0 items-center gap-3 tabular-nums">
                  <span aria-hidden className="hidden h-1 w-24 overflow-hidden rounded-full bg-muted/70 sm:block">
                    <span className="block h-full rounded-full bg-foreground/35" style={{ width: `${width}%` }} />
                  </span>
                  <span className="min-w-16 text-right text-sm font-medium text-foreground">
                    {metric === "cost" ? formatUsd(totals.effectiveCostUsd) : formatTokens(totals.totalTokens)}
                  </span>
                  <span className="min-w-16 text-right text-xs text-muted-foreground">
                    {metric === "cost" ? formatTokens(totals.totalTokens) : formatUsd(totals.effectiveCostUsd)}
                  </span>
                </span>
              )}
            </>
          );
          return (
            <li key={machine.machine.nodeId} className="list-none" data-usage-fleet-machine={machine.machine.nodeId} data-status={machine.status}>
              {onSelectMachine ? (
                <button
                  type="button"
                  onClick={() => onSelectMachine(machine.machine.nodeId)}
                  className="flex w-full items-center gap-3 rounded-lg px-2.5 py-1.5 text-left hover:bg-accent/55 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                >
                  {content}
                </button>
              ) : (
                <div className="flex w-full items-center gap-3 px-2.5 py-1.5">{content}</div>
              )}
            </li>
          );
        })}
      </ul>
      {report.omittedMachines > 0 ? (
        <p className="text-xs text-muted-foreground">{t("usage.fleet.omittedMachines", { count: formatCount(report.omittedMachines) })}</p>
      ) : null}
    </section>
  );
}
