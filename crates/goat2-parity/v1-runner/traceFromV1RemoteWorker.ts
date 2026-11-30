const mapped = new Set(["task.created", "task.dispatch.claimed", "task.brief.frozen", "task.worker.bound", "task.cancelled"]);

// The ledger snapshot is complete only when every encountered event kind is understood.
export function mapLedger(rows: ReadonlyArray<{ type: string }>, thread: string) {
  const events: Array<{ kind: string; thread: string; event: string }> = [];
  let incomplete: string | undefined;
  for (const row of rows) {
    if (!mapped.has(row.type)) incomplete ??= "unmapped v1 channel event " + row.type;
    else events.push({ kind: "ledger.event", thread, event: row.type });
  }
  return { events, incomplete };
}
