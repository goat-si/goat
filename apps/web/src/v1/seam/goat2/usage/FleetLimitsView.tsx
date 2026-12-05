// Every machine's provider limits, one row per account (lane goat2_p6_fleet_usage): readings with the same
// host-computed account key are one row listing the machines that use it; a reading of an unknown account is its own
// row under its machine. Each window shows the freshest reading, its age and the machine it came from; a reading older
// than five minutes (or from an ended session) is greyed, never hidden.
import type { TimestampFormat } from "@goat/contracts";
import {
  driverDisplayLabel,
  quotaWindowItemFromWire,
  type FleetLimitRow,
  type FleetLimitSection,
  type FleetLimitWindow,
} from "@goat2/usage-model";
import { ProviderInstanceIcon } from "../../../components/chat/ProviderInstanceIcon";
import { Badge } from "../../../components/ui/badge";
import { cn } from "../../../lib/utils";
import { QuotaWindowRow } from "./QuotaWindowRow";
import { asV1DriverKind } from "./usageData";

/** "just now", "4 min ago", "3 h ago", "2 d ago". */
export function formatReadingAge(ageMs: number | null): string {
  if (ageMs === null) return "time unknown";
  const minutes = Math.floor(ageMs / 60_000);
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 48) return `${hours} h ago`;
  return `${Math.floor(hours / 24)} d ago`;
}

function machineNote(machine: FleetLimitRow["machines"][number], localNodeId: string | null): string {
  const parts = [machine.nodeId === localNodeId ? `${machine.name} (this machine)` : machine.name];
  if (machine.status === "unavailable") parts.push("could not read limits");
  else parts.push(formatReadingAge(machine.ageMs));
  if (machine.state !== "online") parts.push(machine.state === "goat_off" ? "GOAT off" : machine.state.replace("_", " "));
  return parts.join(" · ");
}

function newest(row: FleetLimitRow): FleetLimitWindow | null {
  return row.windows.reduce<FleetLimitWindow | null>((best, w) => (best === null || w.ageMs < best.ageMs ? w : best), null);
}

function FleetAccountRow({
  row,
  now,
  timestampFormat,
  localNodeId,
}: {
  readonly row: FleetLimitRow;
  readonly now: number;
  readonly timestampFormat: TimestampFormat;
  readonly localNodeId: string | null;
}) {
  const latest = newest(row);
  const unknown = row.accountKey === null;
  const only = row.machines[0];
  const title = unknown ? `Account unknown · ${only?.name ?? "a machine"}` : (row.accountLabel ?? "Signed-in account");
  const exhausted = row.windows.some((w) => !w.stale && quotaWindowItemFromWire(w.window, now)?.exhausted === true);
  return (
    <div data-usage-fleet-row={row.key} data-stale={row.stale ? "" : undefined} className="flex flex-col gap-1.5 py-3 first:pt-0">
      <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span className={cn("truncate text-sm font-medium", unknown ? "text-muted-foreground" : "text-foreground")}>{title}</span>
          {exhausted ? (
            <Badge variant="error" size="sm">
              Limit reached
            </Badge>
          ) : row.stale ? (
            <Badge variant="warning" size="sm">
              Stale
            </Badge>
          ) : null}
        </div>
        {latest ? (
          <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
            Updated {formatReadingAge(latest.ageMs)} · {latest.source.name}
          </span>
        ) : null}
      </div>
      {row.windows.length > 0 ? (
        <div className="flex flex-col">
          {row.windows.map((w) => {
            const item = quotaWindowItemFromWire(w.window, now);
            if (item === null) return null;
            const elsewhere = latest !== null && w.source.nodeId !== latest.source.nodeId;
            return (
              <div key={w.id} data-usage-fleet-window={w.id} data-stale={w.stale ? "" : undefined} className={cn(w.stale && "opacity-55")}>
                <QuotaWindowRow driver={row.driver} item={item} now={now} timestampFormat={timestampFormat} />
                {w.stale || elsewhere ? (
                  <div className="-mt-0.5 pb-1 text-[11px] text-muted-foreground">
                    As of {formatReadingAge(w.ageMs)} · {w.source.name}
                  </div>
                ) : null}
              </div>
            );
          })}
        </div>
      ) : (
        <div className="text-xs text-muted-foreground">No limits reported by any machine yet.</div>
      )}
      <div data-usage-fleet-machines="" className="flex flex-wrap gap-x-1.5 gap-y-0.5 text-xs text-muted-foreground">
        <span>{unknown ? "On" : row.machines.length === 1 ? "Used on" : `Used on ${row.machines.length} machines:`}</span>
        {[...row.machines]
          .sort((a, b) => Number(b.nodeId === localNodeId) - Number(a.nodeId === localNodeId))
          .map((machine, index) => (
          <span key={`${machine.nodeId}:${machine.instanceId}`} data-usage-fleet-machine={machine.nodeId} className={cn(machine.stale && "opacity-70")}>
            {index > 0 ? <span aria-hidden>· </span> : null}
            {machineNote(machine, localNodeId)}
          </span>
        ))}
      </div>
    </div>
  );
}

export function FleetLimitsView({
  sections,
  now,
  timestampFormat,
  localNodeId,
}: {
  readonly sections: ReadonlyArray<FleetLimitSection>;
  readonly now: number;
  readonly timestampFormat: TimestampFormat;
  readonly localNodeId: string | null;
}) {
  return (
    <div data-usage-fleet="" className="flex flex-col divide-y divide-border/60">
      {sections.map((section) => {
        const label = driverDisplayLabel(section.driver);
        return (
          <section key={section.driver} data-usage-fleet-section={section.driver} className="flex flex-col gap-2 py-5 first:pt-0">
            <div className="flex items-center gap-2.5">
              <ProviderInstanceIcon
                driverKind={asV1DriverKind(section.driver)}
                displayName={label}
                indicatorBackground="var(--background)"
                className="size-6 shrink-0"
                iconClassName="size-4 text-foreground/85"
              />
              <h2 className="text-sm font-medium text-foreground">{label}</h2>
              <span className="text-xs text-muted-foreground">
                {section.rows.length === 1 ? "1 account" : `${section.rows.length} accounts`}
              </span>
            </div>
            <div className="flex flex-col divide-y divide-border/40 pl-8.5">
              {section.rows.map((row) => (
                <FleetAccountRow key={row.key} row={row} now={now} timestampFormat={timestampFormat} localNodeId={localNodeId} />
              ))}
            </div>
          </section>
        );
      })}
    </div>
  );
}

