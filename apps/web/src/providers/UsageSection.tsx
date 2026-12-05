// Settings > Providers: an instance's live limits. With the same account on other machines (lane
// goat2_p6_fleet_usage), each window shows the freshest reading wherever it was read, and the machines that use it.
import { READING_STALE_AFTER_MS, type FleetLimitRow } from "@goat2/usage-model";
import type { ServerProviderEntry } from "./wire.ts";
import { ago } from "./view.ts";
import { FAINT, INK, MUTED, Row, Section, text } from "./ui.tsx";

/** The fleet view's age rule for this machine's own reading: ended session, or older than five minutes. */
function localStale(usage: NonNullable<ServerProviderEntry["usage"]>, observedAt: string | undefined, now: number): boolean {
  if (usage.status === "stale") return true;
  const at = Date.parse(observedAt ?? usage.checkedAt);
  return !Number.isFinite(at) || now - at > READING_STALE_AFTER_MS;
}

function validIsoTime(value: string | undefined): string | null {
  return typeof value === "string" && Number.isFinite(Date.parse(value)) ? value : null;
}

function formatResetCountdown(deltaMs: number): string {
  if (deltaMs < 60_000) return "Resets momentarily";
  const totalMins = Math.round(deltaMs / 60_000);
  if (totalMins < 60) return `Resets in ${totalMins}m`;
  const totalHours = Math.floor(totalMins / 60);
  const mins = totalMins % 60;
  if (totalHours < 24) return mins > 0 ? `Resets in ${totalHours}h ${mins}m` : `Resets in ${totalHours}h`;
  const days = Math.floor(totalHours / 24);
  const hours = totalHours % 24;
  return hours > 0 ? `Resets in ${days}d ${hours}h` : `Resets in ${days}d`;
}

function formatUsageResetNote(resetMs: number | null, now: number, stale: boolean): string | null {
  if (resetMs === null) return stale ? "Stale" : null;
  const resetText = resetMs <= now ? "Resetting" : formatResetCountdown(resetMs - now);
  return stale ? `Stale · ${resetText}` : resetText;
}

/** The same account on other machines (lane goat2_p6_fleet_usage): its merged row and this machine's node id. */
export interface UsageFleet {
  readonly row: FleetLimitRow;
  readonly localNodeId: string | null;
}

interface UsageWindowView {
  readonly id: string;
  readonly label: string;
  readonly usedPercent: number;
  readonly resetsAt: string | undefined;
  /** Where a reading from another machine came from, and how old it is. */
  readonly from: string | null;
  readonly stale: boolean;
}

export function UsageSection({ e, now, fleet = null }: { e: ServerProviderEntry; now: number; fleet?: UsageFleet | null }) {
  const usage = e.usage;
  if (!usage) return null;
  const checkedAt = validIsoTime(usage.checkedAt);

  if (usage.status === "unavailable" && (fleet === null || fleet.row.windows.length === 0)) {
    return (
      <Section title="Usage">
        <Row label="Limits">
          <span style={text(13, MUTED)}>Usage limits unavailable</span>
        </Row>
        {checkedAt ? <div style={text(12, FAINT)}>As of {clockTime(checkedAt)}</div> : null}
      </Section>
    );
  }

  const localNodeId = fleet?.localNodeId ?? null;
  // One account on several machines: the freshest reading of each window, wherever it was read.
  const windows: ReadonlyArray<UsageWindowView> = fleet
    ? fleet.row.windows.map((w) => ({
        id: w.id,
        label: w.window.label,
        usedPercent: w.usedPercent,
        resetsAt: w.window.resetsAt,
        from: w.source.nodeId === localNodeId ? null : `${w.source.name} · ${ago(w.observedAt, now)}`,
        stale: w.stale,
      }))
    : Array.isArray(usage.windows)
      ? usage.windows.map((w) => ({ id: w.id, label: w.label, usedPercent: w.usedPercent, resetsAt: w.resetsAt, from: null, stale: localStale(usage, w.observedAt, now) }))
      : [];
  if (windows.length === 0) return null;

  return (
    <Section title="Usage">
      {windows.map((w) => {
        const clampedUsed = Number.isFinite(w.usedPercent) ? Math.max(0, Math.min(100, w.usedPercent)) : 0;
        const leftPercent = Math.max(0, Math.min(100, Math.round(100 - clampedUsed)));
        const resetsAt = validIsoTime(w.resetsAt);
        const resetMs = resetsAt !== null ? Date.parse(resetsAt) : null;
        const resetPassed = resetMs !== null && resetMs <= now;
        const dimmed = w.stale || resetPassed;
        const resetNote = formatUsageResetNote(resetMs, now, w.stale);
        return (
          <Row key={w.id} label={w.label}>
            <div data-usage-window={w.id} style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <div style={{ alignItems: "baseline", display: "flex", gap: 8, justifyContent: "space-between" }}>
                <span style={text(13, dimmed ? MUTED : INK, 500)}>{leftPercent}% left</span>
                {resetNote || w.from ? (
                  <span style={text(12, FAINT)}>{[w.from ? `From ${w.from}` : null, resetNote].filter(Boolean).join(" · ")}</span>
                ) : null}
              </div>
              <div
                role="progressbar"
                aria-label={`${w.label} remaining`}
                aria-valuenow={leftPercent}
                aria-valuemin={0}
                aria-valuemax={100}
                style={{ backgroundColor: "var(--goat2-input-bg, #EDEDED)", borderRadius: 99, height: 4, width: "100%" }}
              >
                <div
                  style={{
                    backgroundColor: dimmed ? "var(--goat2-status-idle, #B4B4B4)" : leftPercent < 20 ? "var(--goat2-danger, #D83A3A)" : INK,
                    borderRadius: 99,
                    height: 4,
                    width: `${leftPercent}%`,
                  }}
                />
              </div>
            </div>
          </Row>
        );
      })}
      {checkedAt && !fleet ? <div style={text(12, FAINT)}>As of {clockTime(checkedAt)}</div> : null}
      {fleet ? (
        <div data-usage-fleet-machines="" style={text(12, FAINT)}>
          Same account on {fleet.row.machines.length} machines:{" "}
          {[...fleet.row.machines]
            .sort((a, b) => Number(b.nodeId === localNodeId) - Number(a.nodeId === localNodeId))
            .map((m) => `${m.nodeId === localNodeId ? `${m.name} (this machine)` : m.name} · ${m.status === "unavailable" ? "could not read limits" : ago(m.checkedAt, now)}`)
            .join(", ")}
        </div>
      ) : null}
    </Section>
  );
}

function clockTime(iso: string) {
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? iso : d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
}
