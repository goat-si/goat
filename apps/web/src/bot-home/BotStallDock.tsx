// The one-time "looks stuck" line (PRD part7/index done-condition 5, part7/work "watchdog"; host half goat2_p7_host_events
// S2, GOAT 1 apps/server/src/channels/channelWorkerStall.ts:6-43 @ 916b5ccc1b2): when a worker the bot started has made no
// progress for 20 minutes, the host writes one notice on the bot's thread (user.notified, source watchdog, stall). The
// conversation shows it as a quiet line (projectThread.ts); this dock above the composer offers Open task and Keep
// waiting (work_stall_wait) while that same quiet stretch lasts: the host's work ledger still has the worker at
// no_progress since the notice's lastActivityAt and the worker is still on that run. Only from a host that says it runs
// the watchdog (host_status.botStallAlerts). Stop goes through work_stall_stop (goat2_p7_host_events S2b,
// host_status.botStallStop): the host stops the worker only if that exact run and quiet stretch is still stalled and
// still the active run, so a Stop from this line can never end a newer run (review P1). A host without it gets Open task
// instead (Work Peek), never an unfenced stop_thread from here.
import { useState, type ReactNode } from "react";
import type { BotWorkRow, LogLine, WorkStall } from "@goat2/contracts-rs";
import { shallowEqual, useClient, useHostContext, useHostSelector } from "../host/HostProvider.tsx";
import { useHostCapability } from "../host/hostCapabilityHook.ts";
import type { ThreadCard } from "../host/wire.ts";
import { useWebT } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { shortTime } from "../lib/format.ts";
import { Button, INK, MUTED, text } from "../providers/ui.tsx";

export interface CurrentStall {
  readonly key: string;
  /** The host's notice (the conversation shows it; the dock names the work instead of repeating it). */
  readonly text: string;
  /** The ledger's title for the work. */
  readonly title: string;
  readonly stall: WorkStall;
}

const sameInstant = (a: string, b: string) => {
  const x = Date.parse(a), y = Date.parse(b);
  return Number.isFinite(x) && x === y;
};

/** The workers the watchdog's notices name: the only cards this dock reads. */
function stalledThreadIds(lines: readonly LogLine[] | undefined): readonly string[] {
  const ids = new Set<string>();
  for (const line of lines ?? []) if (line.type === "user.notified" && line.source === "watchdog" && line.stall) ids.add(line.stall.threadId);
  return [...ids];
}

/** The watchdog's notices whose quiet stretch still lasts: the latest notice per worker, kept while the ledger row for
 * that worker is no_progress since the notice's lastActivityAt and the worker's card (when here) is still on that run. */
export function currentStalls(
  lines: readonly LogLine[] | undefined,
  rows: ReadonlyArray<BotWorkRow> | undefined,
  cards: Readonly<Record<string, ThreadCard>>,
): CurrentStall[] {
  const latest = new Map<string, CurrentStall>();
  for (const line of lines ?? []) {
    if (line.type !== "user.notified" || line.source !== "watchdog" || !line.stall) continue;
    const s = line.stall;
    latest.set(s.threadId, { key: s.threadId + ":" + s.runId + ":" + s.lastActivityAt, text: line.text, title: "", stall: s });
  }
  const out: CurrentStall[] = [];
  for (const current of latest.values()) {
    const { stall } = current;
    const row = rows?.find((r) => r.threadId === stall.threadId);
    if (!row || row.state !== "no_progress" || !sameInstant(row.since, stall.lastActivityAt)) continue;
    const card = cards[stall.threadId];
    // An archived worker's stall is not the person's to look at (#5893).
    if (card?.archivedAt) continue;
    if (card?.activeRunId && card.activeRunId !== stall.runId) continue;
    out.push({ ...current, title: row.title });
  }
  return out;
}

export function BotStallDock({ botId, lines, onOpenTask }: {
  readonly botId: string;
  readonly lines: readonly LogLine[] | undefined;
  /** Opens a worker in the right panel (Work Peek), by its store key; the watchdog only tracks this machine's workers. */
  readonly onOpenTask: (threadKey: string) => void;
}): ReactNode {
  const tr = useWebT();
  const client = useClient();
  const { now } = useHostContext();
  const supported = useHostCapability(client, "botStallAlerts") === true;
  const fencedStop = useHostCapability(client, "botStallStop") === true;
  const rows = useHostSelector((s) => s.state.botWork?.[botId], Object.is);
  // Only the named workers' cards: another thread's card change never re-renders the bot chat around this dock.
  const stalledIds = stalledThreadIds(lines);
  const cards = useHostSelector((s) => {
    const picked: Record<string, ThreadCard> = {};
    for (const id of stalledIds) {
      const card = s.state.cards[id];
      if (card) picked[id] = card;
    }
    return picked;
  }, shallowEqual);
  const [handled, setHandled] = useState<ReadonlySet<string>>(() => new Set());
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<{ readonly key: string; readonly message: string } | null>(null);
  if (!supported) return null;
  const stalls = currentStalls(lines, rows, cards).filter((s) => !handled.has(s.key));
  if (stalls.length === 0) return null;

  const act = async (s: CurrentStall, kind: "stop" | "wait") => {
    if (busy) return;
    setBusy(s.key);
    setError(null);
    try {
      const tuple = { threadId: s.stall.threadId, runId: s.stall.runId, lastActivityAt: s.stall.lastActivityAt };
      const r = await client.command(kind === "stop" ? { type: "work_stall_stop", ...tuple } : { type: "work_stall_wait", ...tuple });
      // not_found: the host no longer tracks this stall (the worker moved on or ended); nothing is left to decide.
      if (r.ok || r.error?.code === "not_found") setHandled((h) => new Set(h).add(s.key));
      else setError({ key: s.key, message: r.error?.message ? localizeHostError(r.error.message) : tr("botHome.stall.failed") });
    } catch (e) {
      // Inline cleanup as finally did, also when reporting the error throws (React Compiler cannot lower finally).
      try { setError({ key: s.key, message: e instanceof Error && e.message ? localizeHostError(e.message) : tr("botHome.stall.failed") }); }
      catch (reportError) { setBusy(null); throw reportError; }
    }
    setBusy(null);
  };

  return (
    <div data-bot-stall-dock="" role="group" aria-label={tr("botHome.stall.label")} style={{ display: "flex", flexDirection: "column", gap: 6, margin: "0 24px 8px", maxWidth: 652, width: "calc(100% - 48px)" }}>
      {stalls.map((s) => (
        <div key={s.key} data-bot-stall={s.stall.threadId} aria-busy={busy === s.key ? "true" : undefined}
          style={{ alignItems: "center", backgroundColor: "var(--surface-code-well, var(--goat2-surface-subtle, #F7F7F8))", border: "1px solid var(--border-subtle, var(--goat2-border, #ECECEE))", borderRadius: "var(--radius-card)", boxSizing: "border-box", display: "flex", flexWrap: "wrap", gap: 10, justifyContent: "space-between", padding: "10px 14px" }}>
          <div style={{ display: "flex", flex: "1 1 220px", flexDirection: "column", gap: 2, minWidth: 0 }}>
            <div style={text(13, INK)}>{tr("botHome.stall.line", { title: s.title, time: shortTime(s.stall.lastActivityAt, now()).toLowerCase() })}</div>
            {error?.key === s.key ? <div role="alert" style={text(12, MUTED)}>{error.message}</div> : null}
          </div>
          <div style={{ alignItems: "center", display: "flex", gap: 6 }}>
            {fencedStop
              ? <Button onClick={() => void act(s, "stop")} disabled={busy !== null}>{tr("botHome.stall.stop")}</Button>
              : <Button onClick={() => onOpenTask(s.stall.threadId)}>{tr("botHome.stall.openTask")}</Button>}
            <Button primary onClick={() => void act(s, "wait")} disabled={busy !== null}>{tr("botHome.stall.wait")}</Button>
          </div>
        </div>
      ))}
    </div>
  );
}

